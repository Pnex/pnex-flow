//! Upstream `projects/Project.js` and `projects/defaultFileSet.js`: one project, a git repository in
//! `<projectsDir>/<name>` with `package.json`, `README.md`, `.gitignore` and its flow files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::Tools;
use super::auth::Auth;
use super::git::GitUser;
use crate::runtime::red_log;
use crate::runtime::storage::util::{
    backup_filename, credentials_filename, is_inside, node_join, parse_json, to_json_pretty, write_file,
};
use crate::runtime::storage::{SResult, StorageError};

/// The default files of a project, in the order of upstream `defaultFileSet`.
pub const DEFAULT_FILES: [&str; 3] = ["package.json", "README.md", ".gitignore"];

const SUMMARY: &str = "A Node-RED Project";
const README: &str = "### About\n\nThis is your project's README.md file. It helps users understand what your\nproject does, how to use it and anything else they may need to know.";

/// What the default files are made from: the project name, its summary and its flow files.
#[derive(Debug, Clone, Default)]
pub struct FileSetProject {
    pub name: String,
    pub summary: Option<String>,
    pub flow: Option<String>,
    pub credentials: Option<String>,
}

/// Upstream `defaultFileSet[file](project)`.
pub fn default_file(file: &str, project: &FileSetProject) -> String {
    match file {
        "package.json" => {
            let mut settings = Map::new();
            if let Some(flow) = &project.flow {
                settings.insert("flowFile".into(), json!(flow));
                if let Some(credentials) = &project.credentials {
                    settings.insert("credentialsFile".into(), json!(credentials));
                }
            }
            let summary = project.summary.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| SUMMARY.to_owned());
            to_json_pretty(&json!({
                "name": project.name,
                "description": summary,
                "version": "0.0.1",
                "dependencies": {},
                "node-red": {"settings": settings},
            }))
        }
        "README.md" => {
            let mut content = format!("{}\n{}\n\n", project.name, "=".repeat(project.name.chars().count()));
            if let Some(summary) = project.summary.as_ref().filter(|s| !s.is_empty()) {
                content.push_str(&format!("{summary}\n\n"));
            }
            content + README
        }
        _ => "*.backup".to_owned(),
    }
}

/// Node.js `path.join` of two relative paths, as a string.
pub(super) fn rel_join(a: &str, b: &str) -> String {
    let joined = if a.is_empty() { b.to_owned() } else { format!("{a}/{b}") };
    crate::runtime::storage::util::normalize(Path::new(&joined)).to_string_lossy().into_owned()
}

/// The user name of a request: `_` without a user (upstream `getUserGitSettings`).
pub(super) fn settings_username(user: Option<&str>) -> &str {
    user.unwrap_or("_")
}

#[derive(Debug, Clone, Default)]
struct Paths {
    root: String,
    package_json: Option<String>,
    readme: Option<String>,
    flow_file: Option<String>,
    credentials_file: Option<String>,
}

/// The outcome of [`Project::update`].
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateResult {
    pub flow_files_changed: bool,
    pub credential_secret_changed: bool,
}

/// A loaded project (upstream `Project`).
pub struct Project {
    tools: Arc<Tools>,
    pub path: PathBuf,
    pub name: String,
    paths: Paths,
    pub missing_files: Vec<String>,
    /// The key of the credentials: a string, or `false` / absent for no encryption.
    pub credential_secret: Option<Value>,
    pub credential_secret_invalid: bool,
    package: Map<String, Value>,
    description: String,
    remotes: Option<Map<String, Value>>,
    branches: Map<String, Value>,
    current_remote: Option<String>,
    empty: bool,
    merging: bool,
}

impl Project {
    pub(super) fn new(tools: Arc<Tools>, path: PathBuf) -> Project {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Project {
            tools,
            path,
            name,
            paths: Paths::default(),
            missing_files: vec![],
            credential_secret: None,
            credential_secret_invalid: false,
            package: Map::new(),
            description: String::new(),
            remotes: None,
            branches: Map::new(),
            current_remote: None,
            empty: false,
            merging: false,
        }
    }

    /// Upstream `checkFile(path)`: the real path of a file, which must be inside the project.
    pub fn check_file(&self, file: &Path) -> SResult<PathBuf> {
        resolve_project_file(&self.path, file)
    }

    fn read_file(&self, file: &str) -> SResult<String> {
        Ok(std::fs::read_to_string(self.check_file(&node_join(&self.path, file))?)?)
    }

    fn project_settings(&self) -> Value {
        let global = self.tools.global_projects();
        global["projects"].get(&self.name).cloned().filter(|v| !v.is_null()).unwrap_or_else(|| json!({}))
    }

    /// Upstream `getProjectFilePath`: a file of the settings of `package.json`, relative to the
    /// project. A file that is not a string or is outside the project is ignored, with a warning.
    fn package_file(&self, settings: &Value, key: &str, kind: &str) -> Option<String> {
        let value = settings.get(key);
        let file = value
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
            .map(|f| rel_join(&self.paths.root, f))
            .filter(|f| is_strictly_inside(&self.path, &node_join(&self.path, f)));
        if file.is_none() {
            let value = value.map_or("undefined".to_owned(), Value::to_string);
            red_log::warn(format!("Ignoring invalid {kind} file in project {} package.json: {value}", self.name));
        }
        file
    }

    /// Upstream `Project.load()`: read the settings, `package.json`, `README.md` and the remotes.
    pub fn load(&mut self) -> SResult<()> {
        let settings = self.project_settings();
        self.paths.root = settings.get("rootPath").and_then(Value::as_str).unwrap_or_default().to_owned();
        self.credential_secret = settings.get("credentialSecret").cloned();
        self.missing_files = DEFAULT_FILES
            .iter()
            .filter(|f| !node_join(&node_join(&self.path, &self.paths.root), f).exists())
            .map(|f| f.to_string())
            .collect();
        if !self.missing_files.iter().any(|f| f == "package.json") {
            let package = rel_join(&self.paths.root, "package.json");
            self.paths.package_json = Some(package.clone());
            self.package = Map::new();
            if let Ok(content) = self.read_file(&package) {
                match parse_json(&content) {
                    Ok(Value::Object(package)) => {
                        let settings = package.get("node-red").and_then(|n| n.get("settings")).cloned();
                        self.package = package;
                        if let Some(settings) = settings {
                            // `package.json` comes from the repository: its paths can leave the project.
                            self.paths.flow_file = self.package_file(&settings, "flowFile", "flow");
                            self.paths.credentials_file =
                                self.package_file(&settings, "credentialsFile", "credentials");
                        }
                    }
                    // Not valid JSON: a merge may be under way.
                    _ => self.package = Map::new(),
                }
            }
            if !self.missing_files.iter().any(|f| f == "README.md") {
                let readme = rel_join(&self.paths.root, "README.md");
                self.description = self.read_file(&readme).unwrap_or_default();
                self.paths.readme = Some(readme);
            } else {
                self.description = String::new();
            }
        } else {
            self.package = Map::new();
            self.description = String::new();
        }
        let _ = self.load_remotes();
        Ok(())
    }

    /// Upstream `initialise(user, data)`: write the default files that are missing (and the flow
    /// files of `data.files`), then commit them.
    pub fn initialise(&mut self, user: Option<&str>, data: &Value) -> SResult<()> {
        let mut files: Vec<String> = DEFAULT_FILES.iter().map(|f| f.to_string()).collect();
        let mut file_set = FileSetProject { name: self.name.clone(), ..Default::default() };
        let mut flow_files = None;
        if let (Some(flow), Some(creds)) = (
            data.get("files").and_then(|f| f.get("flow")).and_then(Value::as_str),
            data.get("files").and_then(|f| f.get("credentials")).and_then(Value::as_str),
        ) {
            let flow_path = node_join(&self.path, flow);
            if !is_strictly_inside(&self.path, &flow_path) {
                return Err(StorageError::new("Flow file path is outside the project directory"));
            }
            let creds_path = credentials_filename(&flow_path);
            if !is_strictly_inside(&self.path, &creds_path) {
                return Err(StorageError::new("Credentials file path is outside the project directory"));
            }
            // Before anything is written.
            self.check_file(&flow_path)?;
            self.check_file(&creds_path)?;
            files.push(flow.to_owned());
            files.push(creds.to_owned());
            file_set.flow = Some(flow.to_owned());
            file_set.credentials = Some(creds.to_owned());
            flow_files = Some((flow_path, creds_path));
        }
        if let Some(secret) = data.get("credentialSecret") {
            let mut projects = self.tools.global_projects();
            projects["projects"][&self.name]["credentialSecret"] = secret.clone();
            self.tools.set_global_projects(projects)?;
        }
        if let Some((flow_path, creds_path)) = flow_files {
            write_file(&flow_path, "[]", None)?;
            write_file(&creds_path, "{}", None)?;
        }
        for file in DEFAULT_FILES {
            let path = self.path.join(file);
            if !path.exists() {
                write_file(&path, &default_file(file, &file_set), None)?;
            }
        }
        self.tools.git.stage_file(&self.path, &files)?;
        self.tools.git.commit(&self.path, "Create project files", self.tools.git_user(user).as_ref())?;
        self.load()
    }

    /// Upstream `loadRemotes()`: the remotes, the status, and the remote of the current branch.
    pub fn load_remotes(&mut self) -> SResult<()> {
        self.remotes = self.tools.git.get_remotes(&self.path)?;
        self.branches = Map::new();
        self.status(None, false)?;
        if self.remotes.is_some() {
            if let Some(remote) = self.branches.get("remote").and_then(Value::as_str).map(str::to_owned) {
                self.current_remote = self.parse_remote_branch(Some(&remote)).0;
            }
        } else {
            self.current_remote = None;
        }
        Ok(())
    }

    /// Upstream `parseRemoteBranch`: `origin/main` gives the longest remote name that prefixes it,
    /// and the branch after it.
    pub fn parse_remote_branch(&self, remote_branch: Option<&str>) -> (Option<String>, Option<String>) {
        let Some(remote_branch) = remote_branch.filter(|r| !r.is_empty()) else { return (None, None) };
        let matched = self.longest_remote(remote_branch);
        let branch = remote_branch.get(matched.len() + 1..).unwrap_or_default().to_owned();
        (Some(matched), Some(branch))
    }

    fn longest_remote(&self, remote_branch: &str) -> String {
        self.remotes
            .iter()
            .flat_map(|r| r.keys())
            .filter(|r| remote_branch.starts_with(r.as_str()))
            .max_by_key(|r| r.len())
            .cloned()
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.empty
    }

    pub fn is_merging(&self) -> bool {
        self.merging
    }

    fn is_file_inside(&self, file: &str) -> bool {
        let full = node_join(&self.path, file);
        is_strictly_inside(&self.path, &full) && self.check_file(&full).is_ok()
    }

    fn write_settings(&self, settings: Value) -> SResult<()> {
        let mut global = self.tools.global_projects();
        global["projects"][&self.name] = settings;
        self.tools.set_global_projects(global)
    }

    /// Upstream `update(user, data)`: the key of the credentials, the files, the description,
    /// the package fields, the git user and the remotes.
    pub fn update(&mut self, user: Option<&str>, data: &Value) -> SResult<UpdateResult> {
        let username = settings_username(user).to_owned();
        let mut result = UpdateResult::default();
        let mut project_settings = self.project_settings();
        let mut save_settings = self.tools.global_projects()["projects"].get(&self.name).is_none();
        let (mut save_readme, mut save_package, mut reload) = (false, false, false);

        if let Some(secret) = data.get("credentialSecret").filter(|s| truthy(s))
            && Some(secret) != self.credential_secret.as_ref()
        {
            let is_reset = data.get("resetCredentialSecret").is_some_and(truthy);
            let current_set = self.credential_secret.as_ref().is_some_and(truthy);
            if !is_reset
                && current_set
                && !self.credential_secret_invalid
                && self.credential_secret.as_ref() != data.get("currentCredentialSecret")
            {
                return Err(StorageError::coded(
                    "missing_current_credential_key",
                    "Cannot change credentialSecret without current key",
                ));
            }
            self.credential_secret = Some(secret.clone());
            project_settings["credentialSecret"] = secret.clone();
            self.credential_secret_invalid = false;
            save_settings = true;
            result.credential_secret_changed = true;
        }

        if self.missing_files.iter().any(|f| f == "package.json")
            && data.get("files").and_then(|f| f.get("package")).is_none_or(|p| !truthy(p))
        {
            return Err(StorageError::new("Cannot update project with missing package.json"));
        }

        if let Some(files) = data.get("files") {
            let node_red = self.package.entry("node-red").or_insert_with(|| json!({"settings": {}}));
            if node_red.get("settings").is_none() {
                node_red["settings"] = json!({});
            }
            if let Some(package) = files.get("package").and_then(Value::as_str)
                && (package != rel_join(&self.paths.root, "package.json") || self.paths.package_json.is_none())
            {
                if !package.ends_with("package.json") {
                    return Err(StorageError::new(format!("Invalid package file: {package}")));
                }
                if !self.is_file_inside(package) {
                    return Err(StorageError::new(format!("Invalid package file: {package}")));
                }
                let root = package[..package.len() - "package.json".len()].to_owned();
                self.paths.root = root.clone();
                self.paths.package_json = Some(package.to_owned());
                project_settings["rootPath"] = json!(root);
                save_settings = true;
                let full = node_join(&self.path, package);
                if !full.exists() {
                    let file_set = FileSetProject { name: self.name.clone(), ..Default::default() };
                    let content = default_file("package.json", &file_set);
                    write_file(&full, &content, None)?;
                    if let Value::Object(map) = parse_json(&content)? {
                        self.package = map;
                    }
                }
                reload = true;
                result.flow_files_changed = true;
            }
            let root_len = self.paths.root.len();
            let settings_of = |package: &Map<String, Value>, key: &str| {
                package.get("node-red").and_then(|n| n.get("settings")).and_then(|s| s.get(key)).cloned()
            };
            if let Some(flow) = files.get("flow").and_then(Value::as_str)
                && settings_of(&self.package, "flowFile") != Some(json!(flow.get(root_len..).unwrap_or_default()))
            {
                if !self.is_file_inside(flow) {
                    return Err(StorageError::new(format!("Invalid flow file: {flow}")));
                }
                self.paths.flow_file = Some(flow.to_owned());
                self.package_settings()["flowFile"] = json!(flow.get(root_len..).unwrap_or_default());
                save_package = true;
                result.flow_files_changed = true;
            }
            if let Some(creds) = files.get("credentials").and_then(Value::as_str)
                && settings_of(&self.package, "credentialsFile")
                    != Some(json!(creds.get(root_len..).unwrap_or_default()))
            {
                if !self.is_file_inside(creds) {
                    return Err(StorageError::new(format!("Invalid credentials file: {creds}")));
                }
                self.paths.credentials_file = Some(creds.to_owned());
                self.package_settings()["credentialsFile"] = json!(creds.get(root_len..).unwrap_or_default());
                self.credential_secret_invalid = false;
                save_package = true;
                result.flow_files_changed = true;
            }
        }

        if let Some(description) = data.get("description") {
            save_readme = true;
            self.description = description.as_str().map(str::to_owned).unwrap_or_else(|| description.to_string());
        }
        for (key, field) in [("dependencies", "dependencies"), ("summary", "description"), ("version", "version")] {
            if let Some(value) = data.get(key) {
                save_package = true;
                self.package.insert(field.into(), value.clone());
            }
        }

        if let Some(git) = data.get("git") {
            if let Some(git_user) = git.get("user") {
                let entry = json!({"name": git_user.get("name"), "email": git_user.get("email")});
                if project_settings.get("git").is_none_or(|g| !g.is_object()) {
                    project_settings["git"] = json!({});
                }
                if project_settings["git"].get("user").is_none_or(|u| !u.is_object()) {
                    project_settings["git"]["user"] = json!({});
                }
                project_settings["git"]["user"][&username] = entry;
                save_settings = true;
            }
            if let Some(Value::Object(remotes)) = git.get("remotes") {
                let mut changed = false;
                for (name, remote) in remotes {
                    if remote.get("removed").is_some_and(truthy) {
                        changed = true;
                        let _ = self.tools.git.remove_remote(&self.path, name);
                    } else {
                        if let Some(url) = remote.get("url").and_then(Value::as_str).filter(|u| !u.is_empty()) {
                            changed = true;
                            let _ = self.tools.git.add_remote(&self.path, name, url);
                        }
                        if remote.get("username").is_some_and(truthy) && remote.get("password").is_some_and(truthy) {
                            let url = remote
                                .get("url")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .or_else(|| self.remote_url(name));
                            if let Some(url) = url {
                                self.tools.auth.set(&self.name, &url, &username, Auth::from_value(remote));
                            }
                        }
                    }
                }
                if changed {
                    let _ = self.load_remotes();
                }
            }
        }

        if save_settings {
            let _ = self.write_settings(project_settings);
        }
        let mut modified = Vec::new();
        if save_readme {
            let readme = self.paths.readme.clone().unwrap_or_else(|| rel_join(&self.paths.root, "README.md"));
            if let Ok(path) = self.check_file(&node_join(&self.path, &readme)) {
                let _ = write_file(&path, &self.description, None);
            }
            modified.push("README.md");
        }
        if save_package && let Some(package) = self.paths.package_json.clone() {
            if let Ok(full) = self.check_file(&node_join(&self.path, &package))
                && let Ok(content) = std::fs::read_to_string(&full)
            {
                let mut current = match parse_json(&content) {
                    Ok(Value::Object(map)) => map,
                    _ => Map::new(),
                };
                for (k, v) in &self.package {
                    current.insert(k.clone(), v.clone());
                }
                self.package = current;
                let _ = write_file(&full, &to_json_pretty(&Value::Object(self.package.clone())), None);
            }
            modified.push("package.json");
        }
        if self.tools.workflow_mode(user) == "auto" {
            let files: Vec<String> = modified
                .iter()
                .filter_map(|f| match *f {
                    "README.md" => self.paths.readme.clone(),
                    _ => self.paths.package_json.clone(),
                })
                .collect();
            self.stage_file(&files)?;
            self.commit(user, &format!("Update {}", modified.join(", ")))?;
        }
        if reload {
            self.load()?;
        }
        Ok(result)
    }

    fn package_settings(&mut self) -> &mut Value {
        let node_red = self.package.entry("node-red").or_insert_with(|| json!({"settings": {}}));
        if !node_red["settings"].is_object() {
            node_red["settings"] = json!({});
        }
        &mut node_red["settings"]
    }

    fn remote_url(&self, remote: &str) -> Option<String> {
        self.remotes.as_ref()?.get(remote)?.get("fetch")?.as_str().map(str::to_owned)
    }

    fn auth_for(&self, remote: &str, user: Option<&str>) -> Option<Auth> {
        let url = self.remote_url(remote)?;
        self.tools.auth.get(&self.name, &url, settings_username(user))
    }

    /// Upstream `getFiles()`: the files of the repository, `{}` before the first commit.
    pub fn get_files(&self) -> SResult<Value> {
        match self.tools.git.get_files(&self.path) {
            Err(e) if e.message.contains("ambiguous argument") => Ok(json!({})),
            other => other,
        }
    }

    pub fn stage_file(&self, files: &[String]) -> SResult<()> {
        self.tools.git.stage_file(&self.path, files).map(|_| ())
    }

    pub fn unstage_file(&self, file: Option<&str>) -> SResult<()> {
        self.tools.git.unstage_file(&self.path, file).map(|_| ())
    }

    pub fn commit(&mut self, user: Option<&str>, message: &str) -> SResult<()> {
        self.tools.git.commit(&self.path, message, self.tools.git_user(user).as_ref())?;
        self.merging = false;
        Ok(())
    }

    pub fn get_file_diff(&self, file: &str, kind: &str) -> SResult<String> {
        self.tools.git.get_file_diff(&self.path, file, kind)
    }

    /// Upstream `getCommits(options)`: no commits before the first one.
    pub fn get_commits(&self, limit: Option<&Value>, before: Option<&str>) -> SResult<Value> {
        match self.tools.git.get_commits(&self.path, limit, before) {
            Err(e) => {
                let m = e.message.to_lowercase();
                if m.contains("bad default revision")
                    || m.contains("ambiguous argument")
                    || m.contains("does not have any commits yet")
                {
                    Ok(json!({"count": 0, "commits": [], "total": 0}))
                } else {
                    Err(e)
                }
            }
            ok => ok,
        }
    }

    pub fn get_commit(&self, sha: &str) -> SResult<String> {
        self.tools.git.get_commit(&self.path, sha)
    }

    /// Upstream `getFile(path, treeish)`: a file in a tree of git, or in the working tree (`_`).
    pub fn get_file(&self, file: &str, treeish: &str) -> SResult<String> {
        if treeish != "_" {
            return self.tools.git.get_file(&self.path, file, treeish);
        }
        let full = node_join(&self.path, file);
        if !is_inside(&self.path, &full) {
            return Err(StorageError::new("Invalid file name"));
        }
        self.read_file(file)
    }

    pub fn revert_file(&mut self, file: &str) -> SResult<()> {
        self.tools.git.revert_file(&self.path, file)?;
        self.load()
    }

    /// Upstream `status(user, includeRemote)`: the status of the repository; with `includeRemote`,
    /// after a fetch of the remote of the current branch. A failed fetch is in
    /// `branches.remoteError`.
    pub fn status(&mut self, user: Option<&str>, include_remote: bool) -> SResult<Value> {
        let mut fetch_error = None;
        if self.remotes.is_some() && include_remote {
            match self.tools.git.get_remote_branch(&self.path) {
                Ok(Some(remote_branch)) => {
                    let matched = self.longest_remote(&remote_branch);
                    fetch_error = self.fetch(user, Some(&matched)).err();
                }
                Ok(None) => {}
                Err(e) => fetch_error = Some(e),
            }
        }
        let mut result = match self.tools.git.get_status(&self.path) {
            Ok(result) => result,
            Err(e) if e.message.contains("ambiguous argument") => {
                return Ok(json!({"files": {}, "commits": {"total": 0}, "branches": {}}));
            }
            Err(e) => return Err(e),
        };
        if self.path.join(".git").join("MERGE_HEAD").exists() {
            result["merging"] = json!(true);
            if !self.merging {
                self.merging = true;
                self.tools.events.emit(
                    "runtime-state",
                    Some(json!({"type": "warning", "error": "git_merge_conflict", "project": self.name, "text": "notification.warnings.git_merge_conflict"})),
                    true,
                );
            }
        } else {
            self.merging = false;
        }
        for key in ["local", "remote"] {
            match result["branches"].get(key) {
                Some(v) => self.branches.insert(key.into(), v.clone()),
                None => self.branches.remove(key),
            };
        }
        if let Some(e) = fetch_error.filter(|e| !e.message.contains("ambiguous argument")) {
            result["branches"]["remoteError"] = json!({"remote": e.remote, "code": e.code});
        }
        let no_files = result["files"].as_object().is_none_or(|f| f.is_empty());
        if result["commits"]["total"] == json!(0) && no_files {
            if !self.empty {
                self.tools.events.emit(
                    "runtime-state",
                    Some(json!({"type": "warning", "error": "project_empty", "text": "notification.warnings.project_empty"})),
                    true,
                );
            }
            self.empty = true;
        } else {
            if self.empty {
                if self.paths.flow_file.is_some() {
                    self.tools.events.emit("runtime-state", None, true);
                } else {
                    self.tools.events.emit(
                        "runtime-state",
                        Some(json!({"type": "warning", "error": "missing_flow_file", "text": "notification.warnings.missing_flow_file"})),
                        true,
                    );
                }
            }
            self.empty = false;
        }
        Ok(result)
    }

    /// Upstream `push(user, remoteBranchName, setRemote)`.
    pub fn push(&self, user: Option<&str>, remote_branch: Option<&str>, set_remote: bool) -> SResult<()> {
        let current = self.branches.get("remote").and_then(Value::as_str).map(str::to_owned);
        let (remote, branch) = self.parse_remote_branch(remote_branch.filter(|r| !r.is_empty()).or(current.as_deref()));
        let remote = remote.filter(|r| !r.is_empty()).or_else(|| self.current_remote.clone()).unwrap_or_default();
        let auth = self.auth_for(&remote, user);
        self.tools
            .git
            .push(&self.path, &remote, branch.as_deref().filter(|b| !b.is_empty()), set_remote, auth.as_ref())
            .map(|_| ())
    }

    /// Upstream `pull(user, remoteBranchName, setRemote, allowUnrelatedHistories)`.
    pub fn pull(
        &mut self,
        user: Option<&str>,
        remote_branch: Option<&str>,
        set_remote: bool,
        allow_unrelated: bool,
    ) -> SResult<()> {
        let git_user = self.tools.git_user(user);
        if set_remote {
            let remote_branch = remote_branch.unwrap_or_default();
            self.tools.git.set_upstream(&self.path, remote_branch)?;
            self.current_remote = self.parse_remote_branch(Some(remote_branch)).0;
            let auth = self.auth_for(self.current_remote.as_deref().unwrap_or_default(), user);
            self.tools.git.pull(&self.path, None, None, allow_unrelated, auth.as_ref(), git_user.as_ref())?;
        } else {
            let (remote, branch) = self.parse_remote_branch(remote_branch);
            let auth_remote =
                remote.clone().filter(|r| !r.is_empty()).or_else(|| self.current_remote.clone()).unwrap_or_default();
            let auth = self.auth_for(&auth_remote, user);
            let remote = remote.filter(|r| !r.is_empty());
            let branch = branch.filter(|b| !b.is_empty());
            self.tools.git.pull(
                &self.path,
                remote.as_deref(),
                branch.as_deref(),
                allow_unrelated,
                auth.as_ref(),
                git_user.as_ref(),
            )?;
        }
        Ok(())
    }

    /// Upstream `resolveMerge(file, resolutions)`: write the resolved content of a conflicted file
    /// and stage it. `resolutions` is the new content, or the side to keep for each conflict block
    /// (`{line: {selection: "A"|"B", separator, changeEnd}}`). The file must be in the project,
    /// out of any `.git` directory, and in conflict.
    pub fn resolve_merge(&mut self, file: &str, resolutions: &Value) -> SResult<()> {
        let file_path = node_join(&self.path, file);
        let relative = file_path.strip_prefix(&self.path).ok().filter(|_| is_inside(&self.path, &file_path));
        let Some(relative) = relative else { return Err(StorageError::new("Invalid file name")) };
        if relative.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(StorageError::new("Invalid file name"));
        }
        if !self.path.join(".git").join("MERGE_HEAD").exists() {
            self.merging = false;
            return Err(StorageError::coded("git_not_merging", "Project is not in a merge conflict state"));
        }
        if !self.tools.git.is_unmerged(&self.path, file)? {
            return Err(StorageError::coded(
                "git_file_not_unmerged",
                "File does not have an unresolved merge conflict",
            ));
        }
        // The file comes from the repository: it can be a symbolic link.
        self.check_file(&file_path)?;
        let content = match resolutions {
            Value::String(content) => content.clone(),
            Value::Object(blocks) => {
                let text = std::fs::read_to_string(&file_path)?;
                let lines: Vec<&str> = text.split('\n').collect();
                let mut result = Vec::new();
                let mut ignore = false;
                let mut current: Option<&Value> = None;
                for i in 1..=lines.len() {
                    if let Some(block) = blocks.get(&i.to_string()) {
                        current = Some(block);
                        ignore = block.get("selection") != Some(&json!("A"));
                        continue;
                    }
                    if let Some(block) = current {
                        let is = |key: &str| block.get(key).and_then(Value::as_u64) == Some(i as u64);
                        if is("separator") {
                            ignore = block.get("selection") == Some(&json!("A"));
                            continue;
                        } else if is("changeEnd") {
                            current = None;
                            continue;
                        } else if ignore {
                            continue;
                        }
                    }
                    result.push(lines[i - 1]);
                }
                result.join("\n")
            }
            _ => return Err(StorageError::new("Invalid resolutions")),
        };
        write_file(&file_path, &content, None)?;
        self.stage_file(&[file.to_owned()])
    }

    pub fn abort_merge(&mut self) -> SResult<()> {
        self.tools.git.abort_merge(&self.path)?;
        self.merging = false;
        Ok(())
    }

    pub fn get_branches(&self, user: Option<&str>, remote: bool) -> SResult<Value> {
        if remote {
            self.fetch(user, None)?;
        }
        self.tools.git.get_branches(&self.path, remote)
    }

    pub fn delete_branch(&self, branch: &str, remote: bool, force: bool) -> SResult<()> {
        self.tools.git.delete_branch(&self.path, branch, remote, force).map(|_| ())
    }

    /// Upstream `fetch(user, remoteName)`: one remote, or each one in turn. The error names the
    /// remote that failed.
    pub fn fetch(&self, user: Option<&str>, remote: Option<&str>) -> SResult<()> {
        let remotes: Vec<String> = match remote {
            Some(remote) => vec![remote.to_owned()],
            None => self.remotes.iter().flat_map(|r| r.keys().cloned()).collect(),
        };
        for remote in remotes {
            let auth = self.auth_for(&remote, user);
            self.tools.git.fetch(&self.path, &remote, auth.as_ref()).map_err(|mut e| {
                e.remote.get_or_insert(remote.clone());
                e
            })?;
        }
        Ok(())
    }

    pub fn set_branch(&mut self, branch: &str, create: bool) -> SResult<()> {
        self.tools.git.checkout_branch(&self.path, branch, create)?;
        self.load()
    }

    pub fn get_branch_status(&self, branch: &str) -> SResult<Value> {
        self.tools.git.get_branch_status(&self.path, branch)
    }

    /// Upstream `getRemotes()`: `{remotes: [{name, fetch, push}]}`.
    pub fn get_remotes(&self) -> SResult<Value> {
        let remotes = self.tools.git.get_remotes(&self.path)?.unwrap_or_default();
        let list: Vec<Value> = remotes
            .into_iter()
            .map(|(name, mut remote)| {
                remote["name"] = json!(name);
                remote
            })
            .collect();
        Ok(json!({"remotes": list}))
    }

    pub fn add_remote(&mut self, name: &str, url: &str) -> SResult<()> {
        self.tools.git.add_remote(&self.path, name, url)?;
        self.load_remotes()
    }

    /// Upstream `updateRemote(user, remote, options)`: keep the credentials of the remote. A key
    /// file is a key of the user (or of the system).
    pub fn update_remote(&self, user: Option<&str>, remote: &str, options: &Value) -> SResult<()> {
        if let Some(auth) = options.get("auth").filter(|a| a.is_object()) {
            let url = self.remote_url(remote).ok_or_else(|| StorageError::new(format!("Unknown remote: {remote}")))?;
            let auth = Auth::from_request(auth, |key| {
                self.tools.ssh.as_ref()?.get_private_key_path(user.unwrap_or("__default"), key)
            });
            self.tools.auth.set(&self.name, &url, settings_username(user), auth);
        }
        Ok(())
    }

    pub fn remove_remote(&mut self, remote: &str) -> SResult<()> {
        self.tools.git.remove_remote(&self.path, remote)?;
        self.load_remotes()
    }

    pub fn flow_file(&self) -> Option<PathBuf> {
        self.paths.flow_file.as_ref().map(|f| node_join(&self.path, f))
    }

    pub fn flow_file_backup(&self) -> Option<PathBuf> {
        self.flow_file().map(|f| backup_filename(&f))
    }

    pub fn credentials_file(&self) -> Option<PathBuf> {
        self.paths.credentials_file.as_ref().map(|f| node_join(&self.path, f))
    }

    pub fn credentials_file_backup(&self) -> Option<PathBuf> {
        self.credentials_file().map(|f| backup_filename(&f))
    }

    /// The key of the credentials, as the engine takes it: `None` for no encryption.
    pub fn credential_key(&self) -> Option<String> {
        self.credential_secret.as_ref().and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
    }

    /// Upstream `export()`: the project as the admin API sends it.
    pub fn export(&self) -> Value {
        let mut settings = json!({"credentialsEncrypted": self.credential_key().is_some()});
        if self.credential_secret_invalid {
            settings["credentialSecretInvalid"] = json!(true);
        }
        let mut result = json!({
            "name": self.name,
            "description": self.description,
            "dependencies": self.package.get("dependencies").cloned().unwrap_or_else(|| json!({})),
            "settings": settings,
            "files": {},
            "git": {"branches": self.branches},
        });
        for (key, value) in [("summary", self.package.get("description")), ("version", self.package.get("version"))] {
            if let Some(value) = value {
                result[key] = value.clone();
            }
        }
        if self.empty {
            result["empty"] = json!(true);
        }
        for (key, value) in [
            ("package", &self.paths.package_json),
            ("flow", &self.paths.flow_file),
            ("credentials", &self.paths.credentials_file),
        ] {
            if let Some(value) = value {
                result["files"][key] = json!(value);
            }
        }
        if let Some(remotes) = &self.remotes {
            result["git"]["remotes"] = json!(remotes);
        }
        result
    }
}

/// Upstream `isPathInsideProject`: inside the directory, and not the directory itself.
fn is_strictly_inside(dir: &Path, path: &Path) -> bool {
    is_inside(dir, path)
        && crate::runtime::storage::util::normalize(path) != crate::runtime::storage::util::normalize(dir)
}

/// Upstream `resolveProjectFile(projectPath, filePath)`: the real path of a file of a project. The
/// project can come from a remote repository, so its symbolic links can leave it: this is an error, as
/// is a link without a target. For a file that does not exist, the check is on its directory.
pub(super) fn resolve_project_file(project: &Path, file: &Path) -> SResult<PathBuf> {
    let invalid = || StorageError::coded("invalid_file_name", "Invalid file name");
    let root = project.canonicalize()?;
    let full = crate::runtime::storage::util::normalize(&project.join(file));
    let real = match full.canonicalize() {
        Ok(real) => real,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if full.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
                return Err(invalid());
            }
            let (Some(dir), Some(name)) = (full.parent(), full.file_name()) else { return Err(invalid()) };
            resolve_project_file(project, dir)?.join(name)
        }
        Err(e) => return Err(e.into()),
    };
    if real.starts_with(&root) { Ok(real) } else { Err(invalid()) }
}

/// The truth of a JavaScript value.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// Make the skeleton of a new project (upstream `createDefaultProject`): `git init`, the default
/// files and the flow files, then the first commit.
pub(super) fn create_default_project(
    tools: &Tools,
    user: Option<&str>,
    project_path: &Path,
    metadata: &mut Value,
    credentials: Option<Value>,
) -> SResult<()> {
    tools.git.init_repo(project_path)?;
    let mut files: Vec<String> = DEFAULT_FILES.iter().map(|f| f.to_string()).collect();
    let name = metadata["name"].as_str().unwrap_or_default().to_owned();
    let creds_leave = metadata["files"]["credentials"].as_str().is_some_and(|c| c.contains(".."));
    let flow = metadata["files"]["flow"].as_str().filter(|f| !f.is_empty() && !f.contains("..") && !creds_leave);
    let flow = flow.map(str::to_owned);
    if let Some(flow) = flow {
        if metadata.get("migrateFiles").is_some_and(truthy) {
            let old_flow = metadata["files"]["oldFlow"].as_str().map(PathBuf::from);
            let creds_name = metadata["files"]["credentials"].as_str().map(str::to_owned).unwrap_or_else(|| {
                metadata["files"]["oldCredentials"]
                    .as_str()
                    .and_then(|p| Path::new(p).file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            let flow_path = node_join(project_path, &flow);
            let creds_path = node_join(project_path, &creds_name);
            if !is_strictly_inside(project_path, &flow_path) || !is_strictly_inside(project_path, &creds_path) {
                return Err(StorageError::new("Invalid project file name"));
            }
            files.push(flow.clone());
            files.push(creds_name.clone());
            match old_flow.filter(|p| p.exists()) {
                Some(old) => {
                    std::fs::copy(old, &flow_path)?;
                }
                None => write_file(&flow_path, "[]", None)?,
            }
            let creds = credentials.unwrap_or_else(|| json!({}));
            let text = if tools.flow_file_pretty() { to_json_pretty(&creds) } else { creds.to_string() };
            write_file(&creds_path, &text, None)?;
            if let Some(m) = metadata.as_object_mut() {
                m.remove("migrateFiles");
            }
            metadata["files"]["flow"] = json!(flow);
            metadata["files"]["credentials"] = json!(creds_name);
        } else {
            let flow_path = node_join(project_path, &flow);
            let creds_path = credentials_filename(&flow_path);
            if !is_strictly_inside(project_path, &flow_path) {
                return Err(StorageError::new("Flow file path is outside the project directory"));
            }
            let creds = metadata["files"]["credentials"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| credentials_filename(Path::new(&flow)).to_string_lossy().into_owned());
            metadata["files"]["credentials"] = json!(creds);
            files.push(flow.clone());
            files.push(creds);
            write_file(&flow_path, "[]", None)?;
            write_file(&creds_path, "{}", None)?;
        }
    }
    let file_set = FileSetProject {
        name,
        summary: metadata.get("summary").and_then(Value::as_str).map(str::to_owned),
        flow: metadata["files"]["flow"].as_str().map(str::to_owned),
        credentials: metadata["files"]["credentials"].as_str().map(str::to_owned),
    };
    for file in DEFAULT_FILES {
        write_file(&project_path.join(file), &default_file(file, &file_set), None)?;
    }
    tools.git.stage_file(project_path, &files)?;
    tools.git.commit(project_path, "Create project", tools.git_user(user).as_ref())?;
    Ok(())
}

impl GitUser {
    /// The git user of the settings of a user (`git.user`).
    pub(super) fn of_settings(settings: Option<&Value>) -> Option<GitUser> {
        GitUser::from_value(settings?.get("user"))
    }
}
