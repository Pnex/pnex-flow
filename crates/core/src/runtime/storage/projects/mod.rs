//! The Projects feature (upstream `storage/localfilesystem/projects/index.js`): the flows of the
//! runtime come from the active project, a git repository in `<userDir>/projects/<name>`. Without
//! an active project they come from the flows file of the settings (`flowFile`).
//!
//! The feature needs `editorTheme.projects.enabled` and the `git` program; without `git` it is
//! disabled at start, with a warning, as upstream.

pub mod auth;
pub mod git;
pub mod project;
pub mod ssh;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use serde_json::{Value, json};

use self::git::{Git, GitUser};
use self::project::{Project, create_default_project, settings_username, truthy};
use super::util::{backup_filename, credentials_filename, node_join, read_file, to_json_pretty, write_file};
use super::{SResult, StorageError};
use crate::runtime::red_log;
use crate::runtime::settings::Settings;

/// What the Projects feature asks of the runtime (upstream `runtime.nodes` and `events`).
pub trait ProjectsRuntime: Send + Sync {
    /// Upstream `reloadActiveProject`: stop the flows, clear the context when asked, then load the
    /// flows of the storage and start them.
    fn reload_flows(&self, clear_context: bool) -> SResult<()>;
    /// Upstream `runtime.nodes.setCredentialSecret(key)`: encrypt the credentials with this key.
    fn set_credential_secret(&self, key: Option<&str>);
    /// Upstream `runtime.nodes.clearCredentials()`.
    fn clear_credentials(&self);
    /// Upstream `runtime.nodes.exportCredentials()`: the credentials as the file keeps them.
    fn export_credentials(&self) -> SResult<Value>;
    /// Upstream `events.emit("runtime-event", {id, payload, retain})`.
    fn emit(&self, id: &str, payload: Option<Value>, retain: bool);
}

/// The runtime events of the projects. Before a runtime is attached they wait in a queue.
#[derive(Default)]
pub struct Events {
    runtime: RwLock<Option<Arc<dyn ProjectsRuntime>>>,
    pending: Mutex<Vec<(String, Option<Value>, bool)>>,
}

impl Events {
    pub fn emit(&self, id: &str, payload: Option<Value>, retain: bool) {
        match self.runtime.read().expect("events").as_ref() {
            Some(runtime) => runtime.emit(id, payload, retain),
            None => self.pending.lock().expect("events").push((id.to_owned(), payload, retain)),
        }
    }

    fn runtime(&self) -> Option<Arc<dyn ProjectsRuntime>> {
        self.runtime.read().expect("events").clone()
    }

    fn attach(&self, runtime: Arc<dyn ProjectsRuntime>) {
        *self.runtime.write().expect("events") = Some(runtime.clone());
        for (id, payload, retain) in self.pending.lock().expect("events").drain(..) {
            runtime.emit(&id, payload, retain);
        }
    }
}

/// What a project needs: the settings, git, the credentials of the remotes, the SSH keys and the
/// events.
pub struct Tools {
    settings: Arc<Settings>,
    pub git: Git,
    pub auth: auth::AuthCache,
    pub ssh: Option<ssh::Ssh>,
    pub events: Events,
    workflow_mode: Mutex<String>,
}

impl Tools {
    pub fn new(settings: Arc<Settings>, git: Git, ssh: Option<ssh::Ssh>) -> Arc<Tools> {
        Arc::new(Tools {
            settings,
            git,
            auth: Default::default(),
            ssh,
            events: Default::default(),
            workflow_mode: Mutex::new("manual".into()),
        })
    }

    fn local(&self, key: &str) -> Option<Value> {
        self.settings.local().get(key).cloned()
    }

    /// The `projects` global settings, with a `projects` object.
    pub fn global_projects(&self) -> Value {
        let mut projects =
            self.settings.get("projects").ok().flatten().filter(Value::is_object).unwrap_or_else(|| json!({}));
        if !projects["projects"].is_object() {
            projects["projects"] = json!({});
        }
        projects
    }

    pub fn set_global_projects(&self, projects: Value) -> SResult<()> {
        self.settings.set("projects", projects).map_err(|e| StorageError::new(e.to_string()))
    }

    fn user_git_settings(&self, user: Option<&str>) -> Option<Value> {
        self.settings.get_user_settings(settings_username(user)).ok().flatten()?.get("git").cloned()
    }

    /// The git user of the settings of a user (upstream `getGitUser`).
    pub fn git_user(&self, user: Option<&str>) -> Option<GitUser> {
        GitUser::of_settings(self.user_git_settings(user).as_ref())
    }

    /// `manual` or `auto`: the workflow of the user, else of `editorTheme.projects.workflow`.
    pub fn workflow_mode(&self, user: Option<&str>) -> String {
        self.user_git_settings(user)
            .and_then(|g| g.get("workflow")?.get("mode")?.as_str().map(str::to_owned))
            .unwrap_or_else(|| self.workflow_mode.lock().expect("workflow").clone())
    }

    pub fn flow_file_pretty(&self) -> bool {
        self.local("flowFilePretty") == Some(Value::Bool(true))
    }
}

struct State {
    log_messages: Vec<String>,
    projects_dir: PathBuf,
    active_name: Option<String>,
    active: Option<Project>,
    global_git_user: Option<GitUser>,
    using_host_name: bool,
    flows_full_path: PathBuf,
    flows_backup: PathBuf,
    credentials_file: PathBuf,
    credentials_backup: PathBuf,
    flows_file_exists: bool,
    initial_load_complete: bool,
}

/// The flows store and the Projects feature of the `localfilesystem` storage.
pub struct Projects {
    tools: Arc<Tools>,
    user_dir: PathBuf,
    read_only: bool,
    /// Outside the lock: each request reads it, and a git command holds the lock while it runs.
    enabled: bool,
    state: Mutex<State>,
}

fn local_bool(settings: &serde_json::Map<String, Value>, key: &str) -> Option<bool> {
    settings.get(key).and_then(Value::as_bool)
}

/// The host name, for the default flows file `flows_<hostname>.json`.
pub fn hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; the name is NUL-terminated on success.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            return String::from_utf8_lossy(&buf[..end]).into_owned();
        }
        String::new()
    }
    #[cfg(not(unix))]
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

impl Projects {
    /// Upstream `projects.init(settings, runtime)`: the flows file, then the Projects feature when
    /// it is enabled and `git` can run.
    pub fn init(settings: Arc<Settings>, user_dir: &Path, git: Git, keygen: ssh::Keygen) -> SResult<Projects> {
        let local = settings.local();
        let read_only = local_bool(&local, "readOnly") == Some(true);
        let theme_projects = local.get("editorTheme").and_then(|t| t.get("projects"));
        let mut log_messages = Vec::new();
        let mut enabled = false;
        match theme_projects.and_then(|p| p.get("enabled")) {
            Some(Value::Bool(true)) => enabled = true,
            Some(Value::Bool(false)) => {
                log_messages.push("Projects disabled : editorTheme.projects.enabled=false".to_owned())
            }
            _ => log_messages.push("Projects disabled : set editorTheme.projects.enabled=true to enable".to_owned()),
        }

        // Upstream: an absolute name, `./name` in the current directory, a name found in the
        // current directory, else a name in the user directory.
        let flow_file = local.get("flowFile").and_then(Value::as_str).filter(|f| !f.is_empty()).map(str::to_owned);
        let (flows_full_path, using_host_name) = match &flow_file {
            Some(file) if Path::new(file).is_absolute() => (PathBuf::from(file), false),
            Some(file) => {
                let cwd = std::env::current_dir()?;
                if file.starts_with("./") || cwd.join(file).exists() {
                    (node_join(&cwd, file), false)
                } else {
                    (node_join(user_dir, file), false)
                }
            }
            None => (user_dir.join(format!("flows_{}.json", hostname())), true),
        };
        // A credentials file of the old place (the user directory) is kept.
        let stem = flows_full_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = flows_full_path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let mut credentials_file = user_dir.join(format!("{stem}_cred{ext}"));
        if !credentials_file.exists() {
            credentials_file = credentials_filename(&flows_full_path);
        }

        let mut ssh_tools = None;
        let mut projects_dir = std::path::absolute(user_dir.join("projects"))?;
        let mut global_git_user = None;
        let mut active_name = None;
        let mut workflow = "manual".to_owned();
        if enabled {
            ssh_tools = Some(ssh::Ssh::init(user_dir, keygen)?);
            match git.init() {
                Some(config) if !config.version.starts_with("1.") => {
                    workflow = theme_projects
                        .and_then(|p| p.get("workflow")?.get("mode")?.as_str().map(str::to_owned))
                        .unwrap_or(workflow);
                    global_git_user = config.user;
                    if let Some(path) = theme_projects.and_then(|p| p.get("path")).and_then(Value::as_str) {
                        projects_dir = PathBuf::from(path);
                    }
                }
                other => {
                    log_messages.push(match other {
                        None => "Projects disabled : git command not found".to_owned(),
                        Some(config) => {
                            format!("Projects disabled : git {} not supported. Requires 2.x", config.version)
                        }
                    });
                    enabled = false;
                }
            }
        }
        let tools = Tools::new(settings.clone(), git, ssh_tools);
        *tools.workflow_mode.lock().expect("workflow") = workflow;
        if enabled && !read_only {
            std::fs::create_dir_all(&projects_dir)?;
            let mut global = tools.settings.get("projects").ok().flatten().filter(Value::is_object);
            let mut save = global.is_none();
            let mut global_projects = global.take().unwrap_or_else(|| json!({"projects": {}}));
            active_name = global_projects.get("activeProject").and_then(Value::as_str).map(str::to_owned);
            if !global_projects["projects"].is_object() {
                global_projects["projects"] = json!({});
                save = true;
            }
            if let Some(file) = &flow_file {
                if global_projects["projects"].get(file).is_some() {
                    active_name = Some(file.clone());
                    global_projects["activeProject"] = json!(file);
                    save = true;
                } else if node_join(&projects_dir, file).is_dir() && !file.contains('/') {
                    active_name = Some(file.clone());
                    global_projects["activeProject"] = json!(file);
                    if let Some(secret) = local.get("credentialSecret") {
                        global_projects["projects"][file] = json!({"credentialSecret": secret});
                        save = true;
                    }
                }
            }
            if active_name.is_none() {
                log_messages.push("No active project : using default flows file".to_owned());
            }
            if save {
                tools.set_global_projects(global_projects)?;
            }
        }
        Ok(Projects {
            tools,
            user_dir: user_dir.to_owned(),
            read_only,
            enabled,
            state: Mutex::new(State {
                log_messages,
                projects_dir,
                active_name,
                active: None,
                global_git_user,
                using_host_name,
                flows_backup: backup_filename(&flows_full_path),
                flows_full_path,
                credentials_backup: backup_filename(&credentials_file),
                credentials_file,
                flows_file_exists: false,
                initial_load_complete: false,
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The feature is enabled (and `git` can run).
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn tools(&self) -> &Arc<Tools> {
        &self.tools
    }

    /// The SSH keys of the users, when the feature is enabled.
    pub fn ssh(&self) -> Option<&ssh::Ssh> {
        self.tools.ssh.as_ref().filter(|_| self.enabled())
    }

    /// Attach the runtime: the events wait until then.
    pub fn set_runtime(&self, runtime: Arc<dyn ProjectsRuntime>) {
        self.tools.events.attach(runtime);
    }

    pub fn emit(&self, id: &str, payload: Option<Value>, retain: bool) {
        self.tools.events.emit(id, payload, retain);
    }

    fn runtime(&self) -> SResult<Arc<dyn ProjectsRuntime>> {
        self.tools.events.runtime().ok_or_else(|| StorageError::new("The runtime is not attached to the projects"))
    }

    /// Upstream `listProjects()`: the directories of the projects directory, sorted without case.
    pub fn list_projects(&self) -> SResult<Vec<String>> {
        let dir = self.state().projects_dir.clone();
        let mut names: Vec<String> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    /// The name of the active project.
    pub fn active_project_name(&self) -> Option<String> {
        let state = self.state();
        state.active.as_ref().map(|p| p.name.clone()).or(state.active_name.clone())
    }

    /// The active project as the admin API sends it.
    pub fn active_project(&self) -> Option<Value> {
        let state = self.state();
        match &state.active {
            Some(project) => Some(project.export()),
            None => state.active_name.as_ref().map(|name| json!({"name": name})),
        }
    }

    /// The key of the credentials of the active project: `None` without an active project,
    /// `Some(None)` for a project without encryption.
    pub fn active_credential_key(&self) -> Option<Option<String>> {
        self.state().active.as_ref().map(Project::credential_key)
    }

    /// Mark the key of the active project as wrong (or right) after a credentials load.
    pub fn set_credential_secret_invalid(&self, invalid: bool) {
        if let Some(project) = self.state().active.as_mut() {
            project.credential_secret_invalid = invalid;
        }
    }

    pub fn flow_file_exists(&self) -> bool {
        self.state().flows_file_exists
    }

    pub fn flow_filename(&self) -> Option<String> {
        self.state().flows_full_path.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    pub fn credentials_filename(&self) -> Option<String> {
        self.state().credentials_file.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    pub fn global_git_user(&self) -> Value {
        match &self.state().global_git_user {
            Some(user) => json!({"name": user.name, "email": user.email}),
            None => json!(false),
        }
    }

    /// The path of the flows file in use.
    pub fn flows_path(&self) -> PathBuf {
        self.state().flows_full_path.clone()
    }

    fn project_path(state: &State, name: &str) -> SResult<PathBuf> {
        let full = node_join(&state.projects_dir, name);
        if !is_valid_project_name(name) || !is_valid_project_path(&state.projects_dir, &full) {
            return Err(invalid_project_name());
        }
        Ok(full)
    }

    /// Upstream `loadProject(name)`: the project becomes the active one, its files the flows files.
    fn load_project(&self, state: &mut State, name: &str) -> SResult<()> {
        let path = Self::project_path(state, name)?;
        let project = load(&self.tools, &state.projects_dir, &path)?;
        if let Some(flow) = project.flow_file() {
            state.flows_backup = backup_filename(&flow);
            state.flows_full_path = flow;
        }
        if let Some(creds) = project.credentials_file() {
            state.credentials_backup = backup_filename(&creds);
            state.credentials_file = creds;
        }
        state.active_name = Some(project.name.clone());
        state.active = Some(project);
        Ok(())
    }

    fn check_active<'a>(state: &'a mut State, name: &str) -> SResult<&'a mut Project> {
        let current = state.active.as_ref().map(|p| p.name.clone());
        match state.active.as_mut() {
            Some(project) if project.name == name => Ok(project),
            _ => Err(StorageError::new(format!(
                "Cannot operate on inactive project wanted:{name} current:{}",
                current.unwrap_or_else(|| "undefined".into())
            ))),
        }
    }

    /// Run `f` on the active project `name`.
    fn with_active<T>(&self, name: &str, f: impl FnOnce(&mut Project) -> SResult<T>) -> SResult<T> {
        let mut state = self.state();
        f(Self::check_active(&mut state, name)?)
    }

    fn refresh_paths(state: &mut State) {
        if let Some(project) = &state.active {
            if let Some(flow) = project.flow_file() {
                state.flows_backup = backup_filename(&flow);
                state.flows_full_path = flow;
            }
            if let Some(creds) = project.credentials_file() {
                state.credentials_backup = backup_filename(&creds);
                state.credentials_file = creds;
            }
        }
    }

    /// Upstream `reloadActiveProject(action, clearContext)`: reload the flows, then tell the editors
    /// (also when the load fails).
    fn reload_active_project(&self, action: &str, clear_context: bool) -> SResult<()> {
        let runtime = self.runtime()?;
        let result = runtime.reload_flows(clear_context);
        let project = self.active_project_name();
        self.emit("project-update", Some(json!({"project": project, "action": action})), false);
        result
    }

    /// Upstream `getProject(user, name)`: the active project, exported.
    pub fn get_project(&self, name: &str) -> SResult<Value> {
        let mut state = self.state();
        Ok(Self::check_active(&mut state, name)?.export())
    }

    pub fn delete_project(&self, user: Option<&str>, name: &str) -> SResult<()> {
        let _ = user;
        let state = self.state();
        if state.active.as_ref().is_some_and(|p| p.name == name) {
            return Err(StorageError::coded("cannot_delete_active_project", "NLS: Can't delete the active project"));
        }
        let path = Self::project_path(&state, name)?;
        check_project_exists(&path)?;
        std::fs::remove_dir_all(&path)?;
        let mut projects = self.tools.global_projects();
        if let Some(p) = projects["projects"].as_object_mut() {
            p.remove(name);
        }
        self.tools.set_global_projects(projects)
    }

    pub fn get_files(&self, name: &str) -> SResult<Value> {
        self.with_active(name, |p| p.get_files())
    }

    pub fn stage_file(&self, name: &str, files: &[String]) -> SResult<()> {
        self.with_active(name, |p| p.stage_file(files))
    }

    pub fn unstage_file(&self, name: &str, file: Option<&str>) -> SResult<()> {
        self.with_active(name, |p| p.unstage_file(file))
    }

    /// Upstream `commit`: a commit that ends a merge reloads the flows.
    pub fn commit(&self, user: Option<&str>, name: &str, message: &str) -> SResult<()> {
        let merge_complete = self.with_active(name, |p| {
            let was_merging = p.is_merging();
            p.commit(user, message)?;
            Ok(was_merging && !p.is_merging())
        })?;
        if merge_complete {
            self.reload_active_project("merge-complete", false)?;
        }
        Ok(())
    }

    pub fn get_file_diff(&self, name: &str, file: &str, kind: &str) -> SResult<String> {
        self.with_active(name, |p| p.get_file_diff(file, kind))
    }

    pub fn get_commits(&self, name: &str, limit: Option<&Value>, before: Option<&str>) -> SResult<Value> {
        self.with_active(name, |p| p.get_commits(limit, before))
    }

    pub fn get_commit(&self, name: &str, sha: &str) -> SResult<String> {
        self.with_active(name, |p| p.get_commit(sha))
    }

    pub fn get_file(&self, name: &str, file: &str, treeish: &str) -> SResult<String> {
        self.with_active(name, |p| p.get_file(file, treeish))
    }

    pub fn revert_file(&self, name: &str, file: &str) -> SResult<()> {
        self.with_active(name, |p| p.revert_file(file))?;
        self.reload_active_project("revert", false)
    }

    pub fn push(&self, user: Option<&str>, name: &str, remote_branch: Option<&str>, set_remote: bool) -> SResult<()> {
        self.with_active(name, |p| p.push(user, remote_branch, set_remote))
    }

    pub fn pull(
        &self,
        user: Option<&str>,
        name: &str,
        remote_branch: Option<&str>,
        set_remote: bool,
        allow_unrelated: bool,
    ) -> SResult<()> {
        self.with_active(name, |p| p.pull(user, remote_branch, set_remote, allow_unrelated))?;
        self.reload_active_project("pull", false)
    }

    pub fn get_status(&self, user: Option<&str>, name: &str, include_remote: bool) -> SResult<Value> {
        self.with_active(name, |p| p.status(user, include_remote))
    }

    pub fn resolve_merge(&self, name: &str, file: &str, resolution: &Value) -> SResult<()> {
        self.with_active(name, |p| p.resolve_merge(file, resolution))
    }

    pub fn abort_merge(&self, name: &str) -> SResult<()> {
        self.with_active(name, |p| p.abort_merge())?;
        self.reload_active_project("merge-abort", false)
    }

    pub fn get_branches(&self, user: Option<&str>, name: &str, remote: bool) -> SResult<Value> {
        self.with_active(name, |p| p.get_branches(user, remote))
    }

    pub fn delete_branch(&self, name: &str, branch: &str, remote: bool, force: bool) -> SResult<()> {
        self.with_active(name, |p| p.delete_branch(branch, remote, force))
    }

    pub fn set_branch(&self, name: &str, branch: &str, create: bool) -> SResult<()> {
        self.with_active(name, |p| p.set_branch(branch, create))?;
        Self::refresh_paths(&mut self.state());
        self.reload_active_project("change-branch", false)
    }

    pub fn get_branch_status(&self, name: &str, branch: &str) -> SResult<Value> {
        self.with_active(name, |p| p.get_branch_status(branch))
    }

    pub fn get_remotes(&self, name: &str) -> SResult<Value> {
        self.with_active(name, |p| p.get_remotes())
    }

    pub fn add_remote(&self, name: &str, remote: &Value) -> SResult<()> {
        let remote_name = remote.get("name").and_then(Value::as_str).unwrap_or_default();
        let url = remote.get("url").and_then(Value::as_str).unwrap_or_default();
        self.with_active(name, |p| p.add_remote(remote_name, url))
    }

    pub fn remove_remote(&self, name: &str, remote: &str) -> SResult<()> {
        self.with_active(name, |p| p.remove_remote(remote))
    }

    pub fn update_remote(&self, user: Option<&str>, name: &str, remote: &str, body: &Value) -> SResult<()> {
        self.with_active(name, |p| p.update_remote(user, remote, body))
    }

    /// Upstream `createProject(user, metadata)`: clone the `origin` remote of `metadata.git`, or
    /// make a new project (with the current flows files when `migrateFiles` is set). The new
    /// project becomes the active one.
    pub fn create_project(&self, user: Option<&str>, metadata: &Value) -> SResult<Value> {
        let mut metadata = metadata.clone();
        let name = metadata.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_owned);
        let Some(name) = name else { return Err(StorageError::new("Project missing name property")) };
        let mut migrated_credentials = None;
        let path = {
            let state = self.state();
            if metadata.get("files").is_some_and(truthy) && metadata.get("migrateFiles").is_some_and(truthy) {
                if state.active.is_some() {
                    return Err(StorageError::new("Cannot migrate as there is an active project"));
                }
                let current_key = self
                    .tools
                    .settings
                    .get("credentialSecret")
                    .ok()
                    .flatten()
                    .or_else(|| self.tools.settings.get("_credentialSecret").ok().flatten());
                if metadata.get("credentialSecret").is_none() {
                    metadata["credentialSecret"] = current_key.clone().unwrap_or(Value::Null);
                }
                let files = &mut metadata["files"];
                if files.get("flow").is_none_or(|f| !truthy(f)) {
                    files["flow"] = json!(state.flows_full_path.file_name().map(|n| n.to_string_lossy()));
                }
                if files.get("credentials").is_none_or(|f| !truthy(f)) {
                    files["credentials"] = json!(state.credentials_file.file_name().map(|n| n.to_string_lossy()));
                }
                files["oldFlow"] = json!(state.flows_full_path.to_string_lossy());
                files["oldCredentials"] = json!(state.credentials_file.to_string_lossy());
            }
            Self::project_path(&state, &name)?
        };
        // Before the credentials of the runtime get the key of the new project.
        if path.exists() {
            return Err(StorageError::coded("project_exists", "NLS: Project already exists"));
        }
        if metadata.get("migrateFiles").is_some_and(truthy) {
            // The credentials of the runtime, encrypted with the key of the new project.
            let runtime = self.runtime()?;
            runtime.set_credential_secret(
                metadata.get("credentialSecret").and_then(Value::as_str).filter(|s| !s.is_empty()),
            );
            migrated_credentials = Some(runtime.export_credentials()?);
        }
        self.create(user, &name, &path, &mut metadata, migrated_credentials)?;
        self.set_active_project(user, &name, false)?;
        self.get_project(&name)
    }

    fn create(
        &self,
        user: Option<&str>,
        name: &str,
        path: &Path,
        metadata: &mut Value,
        credentials: Option<Value>,
    ) -> SResult<()> {
        let username = settings_username(user).to_owned();
        let result = (|| {
            std::fs::create_dir_all(path)?;
            let mut projects = self.tools.global_projects();
            projects["projects"][name] = json!({});
            if let Some(secret) = metadata.get("credentialSecret") {
                let secret = if secret == &json!("") { json!(false) } else { secret.clone() };
                projects["projects"][name]["credentialSecret"] = secret;
            }
            self.tools.set_global_projects(projects)?;
            let origin = metadata.get("git").and_then(|g| g.get("remotes")).and_then(|r| r.get("origin")).cloned();
            match origin {
                Some(origin) => {
                    let url = origin.get("url").and_then(Value::as_str).unwrap_or_default().to_owned();
                    let mut auth = None;
                    if origin.get("username").is_some() && origin.get("password").is_some() {
                        let a = auth::Auth::from_request(
                            &json!({"username": origin["username"], "password": origin["password"]}),
                            |_| None,
                        );
                        self.tools.auth.set(name, &url, &username, a.clone());
                        auth = Some(a);
                    } else if let (Some(key_file), Some(_)) =
                        (origin.get("keyFile").and_then(Value::as_str), origin.get("passphrase"))
                    {
                        let key_user = user.unwrap_or("__default");
                        let key_path = self.tools.ssh.as_ref().and_then(|s| s.get_private_key_path(key_user, key_file));
                        let a = auth::Auth {
                            key_path: key_path.map(|k| k.to_string_lossy().into_owned()),
                            passphrase: origin.get("passphrase").and_then(Value::as_str).map(str::to_owned),
                            ..Default::default()
                        };
                        self.tools.auth.set(name, &url, &username, a.clone());
                        auth = Some(a);
                    }
                    let remote_name = origin.get("name").and_then(Value::as_str);
                    let branch = origin.get("branch").and_then(Value::as_str);
                    self.tools.git.clone_repo(&url, remote_name, branch, auth.as_ref(), path).map(|_| ())
                }
                None => create_default_project(&self.tools, user, path, metadata, credentials),
            }
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_dir_all(path);
            return Err(e);
        }
        let projects_dir = self.state().projects_dir.clone();
        load(&self.tools, &projects_dir, path).map(|_| ())
    }

    /// Upstream `setActiveProject(user, name, clearContext)`: load the project, keep its name in the
    /// settings, then reload the flows.
    pub fn set_active_project(&self, user: Option<&str>, name: &str, clear_context: bool) -> SResult<()> {
        let _ = user;
        {
            let mut state = self.state();
            self.load_project(&mut state, name)?;
            let mut projects = self.tools.global_projects();
            projects["activeProject"] = json!(name);
            self.tools.set_global_projects(projects)?;
            red_log::info(format!("Setting active project : {name}"));
            red_log::info(format!("Flows file     : {}", state.flows_full_path.display()));
        }
        self.reload_active_project("loaded", clear_context)
    }

    /// Upstream `initialiseProject(user, name, data)`: the default files of an empty project.
    pub fn initialise_project(&self, user: Option<&str>, name: &str, data: &Value) -> SResult<()> {
        let key = {
            let mut state = self.state();
            let project = match state.active.as_mut() {
                Some(project) if project.name == name => project,
                _ => return Err(StorageError::new("Cannot initialise inactive project")),
            };
            project.initialise(user, data)?;
            let key = project.credential_key();
            Self::refresh_paths(&mut state);
            key
        };
        self.runtime()?.set_credential_secret(key.as_deref());
        self.reload_active_project("updated", false)
    }

    /// Upstream `updateProject(user, name, data)`: new flow files reload the flows; a new key of
    /// the credentials encrypts them again.
    pub fn update_project(&self, user: Option<&str>, name: &str, data: &Value) -> SResult<()> {
        let is_reset = data.get("resetCredentialSecret").is_some_and(truthy);
        let (result, was_invalid, key) = {
            let mut state = self.state();
            let project = match state.active.as_mut() {
                Some(project) if project.name == name => project,
                _ => return Err(StorageError::new("Cannot update inactive project")),
            };
            let was_invalid = project.credential_secret_invalid;
            let result = project.update(user, data)?;
            let key = project.credential_key();
            Self::refresh_paths(&mut state);
            (result, was_invalid, key)
        };
        if result.flow_files_changed {
            return self.reload_active_project("updated", false);
        }
        if result.credential_secret_changed {
            if is_reset || !was_invalid {
                let runtime = self.runtime()?;
                if is_reset {
                    runtime.clear_credentials();
                }
                runtime.set_credential_secret(key.as_deref());
                let credentials = runtime.export_credentials()?;
                self.save_credentials(&credentials)?;
                if was_invalid {
                    return self.reload_active_project("updated", false);
                }
            } else {
                return self.reload_active_project("updated", false);
            }
        }
        Ok(())
    }

    /// Upstream `getFlows()`: the flows of the active project, or of the flows file.
    pub fn get_flows(&self) -> SResult<Value> {
        let mut state = self.state();
        if !state.initial_load_complete {
            state.initial_load_complete = true;
            red_log::info(format!("User directory : {}", self.user_dir.display()));
            if self.enabled {
                red_log::info(format!("Projects directory: {}", state.projects_dir.display()));
            }
            if let Some(name) = state.active_name.clone() {
                if state.active.is_none()
                    && let Err(mut e) = self.load_project(&mut state, &name)
                {
                    if e.code.as_deref() == Some("project_not_found") {
                        e.project = Some(name);
                    }
                    return Err(e);
                }
                red_log::info(format!("Active project : {name}"));
                red_log::info(format!("Flows file     : {}", state.flows_full_path.display()));
            } else {
                if self.enabled {
                    red_log::warn("No active project : using default flows file");
                } else {
                    for message in &state.log_messages {
                        red_log::warn(message.clone());
                    }
                }
                if state.using_host_name {
                    red_log::warn("Flows file name not set. Generating name using hostname.");
                }
                red_log::info(format!("Flows file     : {}", state.flows_full_path.display()));
            }
        }
        if let Some(project) = &state.active {
            let fail = |code: &str, message: &str| {
                red_log::warn(message.to_owned());
                Err(StorageError::coded(code, message))
            };
            if project.is_empty() {
                return fail("project_empty", "Project repository is empty");
            }
            if project.missing_files.iter().any(|f| f == "package.json") {
                return fail("missing_package_file", "Project missing package.json");
            }
            if project.flow_file().is_none() {
                return fail("missing_flow_file", "Project has no flow file");
            }
            if project.is_merging() {
                red_log::warn("Project has unmerged changes");
                return Err(StorageError::coded(
                    "git_merge_conflict",
                    "Project has unmerged changes. Cannot load flows",
                ));
            }
        }
        Self::check_project_files(&state, [&state.flows_full_path, &state.flows_backup])?;
        let result = read_file(&state.flows_full_path, &state.flows_backup, Value::Null, "flow");
        state.flows_file_exists = !result.is_null();
        Ok(if result.is_null() { json!([]) } else { result })
    }

    /// Upstream `checkActiveProjectFiles`: the files of the active project must be inside it.
    fn check_project_files(state: &State, files: [&PathBuf; 2]) -> SResult<()> {
        let Some(project) = &state.active else { return Ok(()) };
        files.into_iter().try_for_each(|f| project.check_file(f).map(|_| ()))
    }

    fn pretty(&self, state: &State) -> bool {
        let pretty = self.tools.local("flowFilePretty");
        pretty == Some(Value::Bool(true)) || (state.active.is_some() && pretty != Some(Value::Bool(false)))
    }

    /// The active project takes a deploy: it has no unmerged changes.
    pub fn check_deploy(&self) -> SResult<()> {
        if !self.read_only && self.state().active.as_ref().is_some_and(Project::is_merging) {
            return Err(StorageError::coded(
                "git_merge_conflict",
                "Project has unmerged changes. Cannot deploy new flows",
            ));
        }
        Ok(())
    }

    /// Upstream `saveFlows(flows, user)`: write the flows file; in the `auto` workflow, commit the
    /// flow files when they changed.
    pub fn save_flows(&self, flows: &Value, user: Option<&str>) -> SResult<()> {
        if self.read_only {
            return Ok(());
        }
        self.check_deploy()?;
        let mut state = self.state();
        state.flows_file_exists = true;
        let data = if self.pretty(&state) { to_json_pretty(flows) } else { flows.to_string() };
        Self::check_project_files(&state, [&state.flows_full_path, &state.flows_backup])?;
        write_file(&state.flows_full_path, &data, Some(&state.flows_backup))?;
        let files = [
            state.flows_full_path.to_string_lossy().into_owned(),
            state.credentials_file.to_string_lossy().into_owned(),
        ];
        if let Some(project) = state.active.as_mut()
            && self.tools.workflow_mode(user) == "auto"
        {
            project.stage_file(&files)?;
            let status = project.status(user, false)?;
            let modified = status["files"].as_object().is_some_and(|f| f.values().any(|i| i["status"] == json!("M ")));
            if modified {
                project.commit(user, "Update flow files")?;
            }
        }
        Ok(())
    }

    pub fn get_credentials(&self) -> SResult<Value> {
        let state = self.state();
        Self::check_project_files(&state, [&state.credentials_file, &state.credentials_backup])?;
        Ok(read_file(&state.credentials_file, &state.credentials_backup, json!({}), "credentials"))
    }

    pub fn save_credentials(&self, credentials: &Value) -> SResult<()> {
        if self.read_only {
            return Ok(());
        }
        let state = self.state();
        let data = if self.pretty(&state) { to_json_pretty(credentials) } else { credentials.to_string() };
        Self::check_project_files(&state, [&state.credentials_file, &state.credentials_backup])?;
        write_file(&state.credentials_file, &data, Some(&state.credentials_backup))?;
        Ok(())
    }
}

/// Upstream `checkProjectExists`.
fn check_project_exists(path: &Path) -> SResult<()> {
    if !path.exists() {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        return Err(StorageError {
            code: Some("project_not_found".into()),
            message: "Project not found".into(),
            project: name,
            ..Default::default()
        });
    }
    Ok(())
}

/// Upstream `isValidProjectName`: a name can have separators, but no empty or relative segment, no
/// segment that Node-RED cannot use as a key, and no control character.
fn is_valid_project_name(name: &str) -> bool {
    !name.chars().any(|c| c < ' ')
        && name.split(['/', '\\']).all(|s| !matches!(s, "" | "." | ".." | "__proto__" | "constructor" | "prototype"))
}

/// Upstream `isValidProjectPath`: the directory is in the projects directory, with a valid name.
fn is_valid_project_path(projects_dir: &Path, path: &Path) -> bool {
    let (dir, path) = (super::util::normalize(projects_dir), super::util::normalize(path));
    path.strip_prefix(dir).is_ok_and(|name| is_valid_project_name(&name.to_string_lossy()))
}

fn invalid_project_name() -> StorageError {
    StorageError::coded("invalid_project_name", "Invalid project name")
}

/// Upstream `Projects.load(path)`: the project in a directory of the projects directory.
pub fn load(tools: &Arc<Tools>, projects_dir: &Path, path: &Path) -> SResult<Project> {
    if !is_valid_project_path(projects_dir, path) {
        return Err(invalid_project_name());
    }
    check_project_exists(path)?;
    let mut project = Project::new(tools.clone(), path.to_owned());
    project.load()?;
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn projects(dir: &Path) -> Projects {
        std::fs::create_dir_all(dir.join("projects")).unwrap();
        let settings = Arc::new(Settings::new(Default::default()));
        Projects::init(settings, dir, Git::default(), ssh::Keygen::default()).unwrap()
    }

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("pnex-flow-{name}-{}", uuid::Uuid::new_v4().simple()))
    }

    /// A git command holds the lock of the state while it runs, and each request asks `enabled`.
    #[test]
    fn enabled_does_not_wait_for_a_git_command() {
        let dir = temp_dir("projects-lock");
        let projects = Arc::new(projects(&dir));
        let git_command = projects.state();
        let (tx, rx) = std::sync::mpsc::channel();
        let other = projects.clone();
        std::thread::spawn(move || tx.send(other.enabled()));
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(2)), Ok(false));
        drop(git_command);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct KeyRuntime(AtomicBool);

    impl ProjectsRuntime for KeyRuntime {
        fn reload_flows(&self, _clear_context: bool) -> SResult<()> {
            Ok(())
        }
        fn set_credential_secret(&self, _key: Option<&str>) {
            self.0.store(true, Ordering::SeqCst);
        }
        fn clear_credentials(&self) {}
        fn export_credentials(&self) -> SResult<Value> {
            Ok(json!({}))
        }
        fn emit(&self, _id: &str, _payload: Option<Value>, _retain: bool) {}
    }

    #[test]
    fn a_refused_project_does_not_change_the_key_of_the_credentials() {
        let dir = temp_dir("projects-key");
        let projects = projects(&dir);
        let runtime = Arc::new(KeyRuntime::default());
        projects.set_runtime(runtime.clone());
        std::fs::create_dir(dir.join("projects").join("p1")).unwrap();
        let error = projects
            .create_project(None, &json!({"name": "p1", "migrateFiles": true, "credentialSecret": "new"}))
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("project_exists"));
        assert!(!runtime.0.load(Ordering::SeqCst), "the runtime keeps its key");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
