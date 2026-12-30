//! Upstream `projects/git/index.js`: the `git` command line, run without a shell. Each argument is
//! one element of the argument vector, and a value from the user is checked before it is passed:
//! it cannot start with `-` (an option) and a ref name or a URL must have the expected form.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::auth::{Auth, ResponseServer};
use crate::runtime::red_log;
use crate::runtime::storage::{SResult, StorageError};

fn bad_arg(reason: impl std::fmt::Display) -> StorageError {
    StorageError::coded("git_invalid_argument", format!("Invalid argument passed to git: {reason}"))
}

/// Upstream `assertNotAFlag`.
pub fn assert_not_a_flag(value: &str, label: &str) -> SResult<()> {
    if value.is_empty() {
        return Err(bad_arg(format!("{label} must not be empty")));
    }
    if value.starts_with('-') {
        return Err(bad_arg(format!("{label} must not start with '-'")));
    }
    Ok(())
}

static REFNAME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_@][A-Za-z0-9_./+\-@]*$").unwrap());
static STAGE_TREEISH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:[0-3]$").unwrap());
static REVSPEC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:@|[A-Za-z0-9_@][A-Za-z0-9_./+\-@]*)(?:[~^][0-9]*)*$").unwrap());
static URL_SCHEME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(file://|https?://|ssh://|git://|git\+ssh://)").unwrap());
static SCP_LIKE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.\-]+@[A-Za-z0-9_.\-]+:\S+$").unwrap());

/// Upstream `assertValidRefname`: branch, remote and sha names.
pub fn assert_valid_refname(value: &str, label: &str) -> SResult<()> {
    assert_not_a_flag(value, label)?;
    if !REFNAME_RE.is_match(value) || value.contains("..") || value.contains("@{") || value.ends_with(".lock") {
        return Err(bad_arg(format!("{label} is not a valid git refname")));
    }
    Ok(())
}

/// Upstream `assertValidRemoteName`: a refname that Node-RED can use as a key.
pub fn assert_valid_remote_name(value: &str) -> SResult<()> {
    assert_valid_refname(value, "remote name")?;
    if matches!(value, "__proto__" | "constructor" | "prototype") {
        return Err(bad_arg("remote name is not a valid remote name".to_owned()));
    }
    Ok(())
}

/// Upstream `assertValidTreeish`: an index stage (`:1`) or a limited revision (`sha~1`).
pub fn assert_valid_treeish(value: &str, label: &str) -> SResult<()> {
    if STAGE_TREEISH_RE.is_match(value) {
        return Ok(());
    }
    if !REVSPEC_RE.is_match(value) || value.contains("..") || value.contains("@{") || value.ends_with(".lock") {
        return Err(bad_arg(format!("{label} is not a valid git revision")));
    }
    Ok(())
}

/// Upstream `assertValidRemoteUrl`.
pub fn assert_valid_remote_url(value: &str, label: &str) -> SResult<()> {
    assert_not_a_flag(value, label)?;
    if !URL_SCHEME_RE.is_match(value) && !SCP_LIKE_RE.is_match(value) {
        return Err(bad_arg(format!("{label} must use file://, http(s)://, ssh://, git://, or user@host:path")));
    }
    Ok(())
}

/// Upstream `assertValidGitConfigValue`: no control character in a `-c key=value` value.
fn assert_valid_git_config_value(value: &str, label: &str) -> SResult<()> {
    if value.chars().any(|c| c.is_control()) {
        return Err(bad_arg(format!("{label} must not contain control characters")));
    }
    Ok(())
}

const ALLOWED_GIT_FLAGS: &[&str] = &[
    "-c",
    "-u",
    "-o",
    "-b",
    "-d",
    "-D",
    "-n",
    "-r",
    "-v",
    "-vv",
    "-w",
    "--version",
    "--global",
    "--cached",
    "--count",
    "--porcelain",
    "--no-color",
    "--no-rebase",
    "--allow-unrelated-histories",
    "--others",
    "--exclude-standard",
    "--initial-branch",
    "--set-upstream-to",
    "--abbrev-ref",
    "--symbolic-full-name",
    "--abort",
    LOG_FORMAT,
];

const LOG_FORMAT: &str = "--format=sha: %H%nparents: %p%nrefs: %D%nauthor: %an%ndate: %ct%nsubject: %s%n-----";

/// Upstream `guardArgs`: each argument that starts with `-` must be a known flag.
fn guard_args(args: &[String]) -> SResult<()> {
    static COUNT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-n ?\d+$").unwrap());
    for (i, arg) in args.iter().enumerate() {
        // The text of a commit can start with `-` (node-red#6241).
        if i > 0 && i + 1 == args.len() && args[i - 1] == "commit" && arg.starts_with("--message=") {
            continue;
        }
        if arg.starts_with('-') && arg != "--" && !ALLOWED_GIT_FLAGS.contains(&arg.as_str()) && !COUNT_RE.is_match(arg)
        {
            return Err(bad_arg(format!(
                "argv element at index {i} looks like an option but is not on the allow-list: {arg}"
            )));
        }
    }
    Ok(())
}

/// Upstream `runGitCommand` error mapping: the `code` of a failed command, from its output.
fn error_code(stdout: &str, stderr: &str) -> Option<&'static str> {
    let has = |re: &str, text: &str| Regex::new(&format!("(?i){re}")).unwrap().is_match(text);
    let checks: &[(&str, &str)] = &[
        ("Connection refused", "git_connection_failed"),
        ("Connection timed out", "git_connection_failed"),
        ("Host key verification failed", "git_host_key_verification_failed"),
        ("fatal: could not read", "git_auth_failed"),
        ("HTTP Basic: Access denied", "git_auth_failed"),
        (r"Permission denied \(publickey\)", "git_auth_failed"),
        ("Authentication failed", "git_auth_failed"),
        ("The requested URL returned error: 403", "git_auth_failed"),
        ("commit your changes or stash", "git_local_overwrite"),
    ];
    for (re, code) in checks {
        if has(re, stderr) {
            return Some(code);
        }
    }
    if stdout.contains("CONFLICT") {
        return Some("git_pull_merge_conflict");
    }
    let checks: &[(&str, &str)] = &[
        ("not fully merged", "git_delete_branch_unmerged"),
        ("remote .* already exists", "git_remote_already_exists"),
        ("does not appear to be a git repository", "git_not_a_repository"),
        ("Repository not found", "git_repository_not_found"),
        ("repository '.*' does not exist", "git_repository_not_found"),
        ("refusing to merge unrelated histories", "git_pull_unrelated_history"),
        ("Please tell me who you are", "git_missing_user"),
        ("name consists only of disallowed characters", "git_missing_user"),
    ];
    checks.iter().find(|(re, _)| has(re, stderr)).map(|(_, code)| *code)
}

/// A git user for `-c user.name=... -c user.email=...`.
#[derive(Debug, Clone, Default)]
pub struct GitUser {
    pub name: String,
    pub email: String,
}

impl GitUser {
    pub fn from_value(value: Option<&Value>) -> Option<GitUser> {
        let value = value?;
        let name = value.get("name")?.as_str().filter(|s| !s.is_empty())?;
        let email = value.get("email")?.as_str().filter(|s| !s.is_empty())?;
        Some(GitUser { name: name.to_owned(), email: email.to_owned() })
    }

    fn prepend(&self, args: &mut Vec<String>) -> SResult<()> {
        assert_valid_git_config_value(&self.name, "git user name")?;
        assert_valid_git_config_value(&self.email, "git user email")?;
        let mut head =
            vec!["-c".into(), format!("user.email={}", self.email), "-c".into(), format!("user.name={}", self.name)];
        head.append(args);
        *args = head;
        Ok(())
    }
}

/// The git tools of the Projects feature: the `git` program and its arguments.
#[derive(Debug, Clone)]
pub struct Git {
    command: PathBuf,
}

impl Default for Git {
    fn default() -> Self {
        Git { command: PathBuf::from("git") }
    }
}

/// The result of `git --version` and the global user (upstream `gitTools.init`).
#[derive(Debug, Clone)]
pub struct GitConfig {
    pub version: String,
    pub user: Option<GitUser>,
}

impl Git {
    /// The tools with another `git` program (a test double that records its arguments).
    pub fn with_command(command: impl Into<PathBuf>) -> Self {
        Git { command: command.into() }
    }

    /// Upstream `runGitCommand(args, cwd, env)`: `git -c credential.helper= <args>`, its standard
    /// output on success, a coded error on failure. A failed commit with nothing to commit is a
    /// success.
    pub fn run(&self, args: Vec<String>, cwd: Option<&Path>, env: &[(String, String)]) -> SResult<String> {
        red_log::trace(format!("git{}", Value::from(args.clone())));
        let mut full = vec!["-c".to_owned(), "credential.helper=".to_owned()];
        full.extend(args);
        guard_args(&full)?;
        let mut cmd = Command::new(&self.command);
        cmd.args(&full).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // The messages are matched in English; a prompt never waits on a terminal.
        cmd.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0");
        for (k, v) in env {
            cmd.env(k, v);
        }
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        detach(&mut cmd);
        let output = cmd.output().map_err(|e| {
            let mut err = StorageError::from(e);
            err.message = format!("spawn {}: {}", self.command.display(), err.message);
            err
        })?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            return Ok(stdout);
        }
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if let Some(code) = error_code(&stdout, &stderr) {
            return Err(StorageError {
                code: Some(code.into()),
                message: stderr,
                stdout: Some(stdout),
                ..Default::default()
            });
        }
        if Regex::new(r"(?i)nothing (add )?to commit").unwrap().is_match(&stdout) {
            return Ok(stdout);
        }
        Err(StorageError { message: stderr, stdout: Some(stdout), ..Default::default() })
    }

    fn run_in(&self, args: &[&str], cwd: &Path) -> SResult<String> {
        self.run(args.iter().map(|s| s.to_string()).collect(), Some(cwd), &[])
    }

    /// Upstream `runGitCommandWithAuth` / `runGitCommandWithSSHCommand`: the command with the
    /// credentials served to the `askpass` program through a private socket.
    fn run_with_auth(&self, args: Vec<String>, cwd: &Path, auth: Option<&Auth>) -> SResult<String> {
        let Some(auth) = auth else { return self.run(args, Some(cwd), &[]) };
        let server = ResponseServer::start(auth.clone())?;
        let mut env = server.env();
        if let Some(key_path) = &auth.key_path {
            env.push(("GIT_SSH_COMMAND".into(), format!("ssh -i {} -F /dev/null", shell_quote(key_path))));
        }
        let result = self.run(args, Some(cwd), &env);
        server.close();
        result
    }

    /// Upstream `gitTools.init`: the version of git and the global user, `None` when git cannot run.
    pub fn init(&self) -> Option<GitConfig> {
        let version = self.run(vec!["--version".into()], None, &[]).ok()?;
        let version = Regex::new(r" (\d\S+)").unwrap().captures(&version)?[1].to_owned();
        let global = |key: &str| {
            self.run(vec!["config".into(), "--global".into(), key.into()], None, &[])
                .map(|s| s.trim().to_owned())
                .unwrap_or_default()
        };
        let (name, email) = (global("user.name"), global("user.email"));
        let user = (!name.is_empty() && !email.is_empty()).then_some(GitUser { name, email });
        red_log::trace(format!("git init: {version}"));
        Some(GitConfig { version, user })
    }

    pub fn init_repo(&self, cwd: &Path) -> SResult<String> {
        self.run_in(&["init", "--initial-branch", "main"], cwd).or_else(|_| self.run_in(&["init"], cwd))
    }

    pub fn set_upstream(&self, cwd: &Path, remote_branch: &str) -> SResult<String> {
        assert_valid_refname(remote_branch, "remote branch")?;
        self.run_in(&["branch", "--set-upstream-to", remote_branch], cwd)
    }

    pub fn pull(
        &self,
        cwd: &Path,
        remote: Option<&str>,
        branch: Option<&str>,
        allow_unrelated_histories: bool,
        auth: Option<&Auth>,
        user: Option<&GitUser>,
    ) -> SResult<String> {
        let mut args: Vec<String> = vec![
            // `resolve_merge` and the Editor do not know the base section of `diff3` (node-red#6014).
            "-c".into(),
            "merge.conflictStyle=merge".into(),
            "pull".into(),
            "--no-rebase".into(),
        ];
        if allow_unrelated_histories {
            args.push("--allow-unrelated-histories".into());
        }
        if let (Some(remote), Some(branch)) = (remote, branch) {
            assert_valid_refname(remote, "remote")?;
            assert_valid_refname(branch, "branch")?;
            args.extend(["--".into(), remote.into(), branch.into()]);
        }
        if let Some(user) = user {
            user.prepend(&mut args)?;
        }
        self.run_with_auth(args, cwd, auth)
    }

    pub fn push(
        &self,
        cwd: &Path,
        remote: &str,
        branch: Option<&str>,
        set_upstream: bool,
        auth: Option<&Auth>,
    ) -> SResult<String> {
        assert_valid_refname(remote, "remote")?;
        let mut args: Vec<String> = vec!["push".into()];
        if set_upstream && branch.is_some() {
            args.push("-u".into());
        }
        args.extend(["--porcelain".into(), "--".into(), remote.into()]);
        if let Some(branch) = branch {
            assert_valid_refname(branch, "branch")?;
            args.push(format!("HEAD:{branch}"));
        }
        self.run_with_auth(args, cwd, auth).map_err(|mut e| {
            if e.code.is_none()
                && Regex::new(r"(?m)^!.*non-fast-forward").unwrap().is_match(e.stdout.as_deref().unwrap_or(""))
            {
                e.code = Some("git_push_failed".into());
            }
            e
        })
    }

    pub fn clone_repo(
        &self,
        url: &str,
        name: Option<&str>,
        branch: Option<&str>,
        auth: Option<&Auth>,
        cwd: &Path,
    ) -> SResult<String> {
        assert_valid_remote_url(url, "clone url")?;
        let mut args: Vec<String> = vec!["clone".into()];
        if let Some(name) = name {
            assert_valid_remote_name(name)?;
            args.extend(["-o".into(), name.into()]);
        }
        if let Some(branch) = branch {
            assert_valid_refname(branch, "branch")?;
            args.extend(["-b".into(), branch.into()]);
        }
        args.extend(["--".into(), url.into(), ".".into()]);
        self.run_with_auth(args, cwd, auth)
    }

    /// Upstream `getStatus`: the files of the repository with their status, the commit counts and
    /// the branches.
    pub fn get_status(&self, cwd: &Path) -> SResult<Value> {
        let mut files = Map::new();
        let mut commits = Map::new();
        let mut branches = Map::new();
        match self.run_in(&["rev-list", "HEAD", "--count"], cwd) {
            Ok(count) => {
                commits.insert("total".into(), json!(parse_int(&count)));
            }
            Err(e) if e.message.to_lowercase().contains("ambiguous argument") => {
                commits.insert("total".into(), json!(0));
            }
            Err(e) => return Err(e),
        }
        let listed = self.run_in(&["ls-files", "--cached", "--others", "--exclude-standard"], cwd)?;
        for line in listed.split('\n').filter(|l| !l.is_empty()) {
            let full = clean_filename(line);
            let parts: Vec<&str> = full.split('/').collect();
            for i in 0..parts.len().saturating_sub(1) {
                let dir = format!("{}/", parts[..=i].join("/"));
                files.entry(dir).or_insert_with(|| json!({"type": "d"}));
            }
            files.insert(full.to_owned(), json!({"type": if full.ends_with('/') { "d" } else { "f" }}));
        }
        let status = self.run_in(&["status", "--porcelain", "-b"], cwd)?;
        static BRANCH_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^## (?:(?:No commits yet on )|(?:Initial commit on))?(.+?)(?:$|\.\.\.(.+?)(?:$| \[(?:(?:ahead (\d+)(?:,\s*)?)?(?:behind (\d+))?|(gone))\]))").unwrap()
        });
        let mut unknown_dirs = Vec::new();
        for line in status.split('\n').filter(|l| !l.is_empty()) {
            if line.starts_with('#') {
                if let Some(m) = BRANCH_RE.captures(line) {
                    branches.insert("local".into(), json!(&m[1]));
                    if let Some(remote) = m.get(2) {
                        branches.insert("remote".into(), json!(remote.as_str()));
                        commits.insert("ahead".into(), json!(0));
                        commits.insert("behind".into(), json!(0));
                    }
                    if let Some(ahead) = m.get(3) {
                        commits.insert("ahead".into(), json!(parse_int(ahead.as_str())));
                    }
                    if let Some(behind) = m.get(4) {
                        commits.insert("behind".into(), json!(parse_int(behind.as_str())));
                    }
                    if m.get(5).is_some() {
                        commits.insert("ahead".into(), commits["total"].clone());
                        branches.insert("remoteError".into(), json!({"code": "git_remote_gone"}));
                    }
                }
                continue;
            }
            let status = line.get(..2).unwrap_or_default();
            let rest = line.get(3..).unwrap_or_default();
            let names = if status != "??" { parse_filenames(rest) } else { vec![clean_filename(rest).to_owned()] };
            let Some(first) = names.first() else { continue };
            let mut file_name = names.get(1).unwrap_or(first).clone();
            if file_name.starts_with('"') && file_name.len() > 1 {
                file_name = file_name[1..file_name.len() - 1].to_owned();
            }
            let entry = files.entry(file_name.clone()).or_insert_with(|| json!({"type": "f"}));
            entry["status"] = json!(status);
            if names.len() > 1 {
                entry["oldName"] = json!(first);
            }
            if status == "??" && file_name.ends_with('/') {
                unknown_dirs.push(file_name);
            }
        }
        for (name, entry) in files.iter_mut() {
            if entry.get("status").is_none() && unknown_dirs.iter().any(|d| name.starts_with(d.as_str())) {
                entry["status"] = json!("??");
            }
        }
        Ok(json!({"files": files, "commits": commits, "branches": branches}))
    }

    pub fn get_file(&self, cwd: &Path, file: &str, treeish: &str) -> SResult<String> {
        assert_valid_treeish(treeish, "treeish")?;
        assert_not_a_flag(file, "file path")?;
        self.run(vec!["show".into(), format!("{treeish}:{file}")], Some(cwd), &[])
    }

    pub fn get_files(&self, cwd: &Path) -> SResult<Value> {
        Ok(self.get_status(cwd)?["files"].take())
    }

    pub fn revert_file(&self, cwd: &Path, file: &str) -> SResult<String> {
        assert_not_a_flag(file, "file path")?;
        self.run_in(&["checkout", "--", file], cwd)
    }

    /// Upstream `isUnmerged`: whether the file has unmerged index entries. The `:(literal)`
    /// pathspec stops a name with glob characters from matching other files.
    pub fn is_unmerged(&self, cwd: &Path, file: &str) -> SResult<bool> {
        assert_not_a_flag(file, "file path")?;
        let output =
            self.run(vec!["ls-files".into(), "-u".into(), "--".into(), format!(":(literal){file}")], Some(cwd), &[])?;
        Ok(!output.trim().is_empty())
    }

    pub fn stage_file(&self, cwd: &Path, files: &[String]) -> SResult<String> {
        let mut args: Vec<String> = vec!["add".into(), "--".into()];
        for file in files {
            assert_not_a_flag(file, "file path")?;
            args.push(file.clone());
        }
        self.run(args, Some(cwd), &[])
    }

    pub fn unstage_file(&self, cwd: &Path, file: Option<&str>) -> SResult<String> {
        let mut args: Vec<String> = vec!["reset".into(), "--".into()];
        if let Some(file) = file {
            assert_not_a_flag(file, "file path")?;
            args.push(file.into());
        }
        self.run(args, Some(cwd), &[])
    }

    pub fn commit(&self, cwd: &Path, message: &str, user: Option<&GitUser>) -> SResult<String> {
        let mut args: Vec<String> = vec!["commit".into(), format!("--message={message}")];
        if let Some(user) = user {
            user.prepend(&mut args)?;
        }
        self.run(args, Some(cwd), &[])
    }

    pub fn get_file_diff(&self, cwd: &Path, file: &str, kind: &str) -> SResult<String> {
        assert_not_a_flag(file, "file path")?;
        let mut args: Vec<String> = vec!["diff".into(), "-w".into()];
        if kind == "index" {
            args.push("--cached".into());
        }
        args.extend(["--".into(), file.into()]);
        self.run(args, Some(cwd), &[])
    }

    pub fn fetch(&self, cwd: &Path, remote: &str, auth: Option<&Auth>) -> SResult<String> {
        assert_valid_refname(remote, "remote")?;
        self.run_with_auth(vec!["fetch".into(), "--".into(), remote.into()], cwd, auth)
    }

    /// Upstream `getCommits(cwd, {limit, before})`.
    pub fn get_commits(&self, cwd: &Path, limit: Option<&Value>, before: Option<&str>) -> SResult<Value> {
        let limit = limit
            .and_then(|l| l.as_i64().or_else(|| l.as_str().and_then(|s| s.trim().parse().ok())))
            .filter(|l| *l != 0)
            .unwrap_or(20);
        let mut args: Vec<String> = vec!["log".into(), LOG_FORMAT.into(), "-n".into(), limit.to_string()];
        if let Some(before) = before {
            assert_valid_treeish(before, "before")?;
            args.push(before.into());
        }
        let total = self.run_in(&["rev-list", "HEAD", "--count"], cwd)?;
        let commits = parse_log(&self.run(args, Some(cwd), &[])?);
        Ok(json!({"count": commits.len(), "commits": commits, "before": before, "total": parse_int(&total)}))
    }

    pub fn get_commit(&self, cwd: &Path, sha: &str) -> SResult<String> {
        assert_valid_refname(sha, "sha")?;
        self.run_in(&["show", sha], cwd)
    }

    pub fn abort_merge(&self, cwd: &Path) -> SResult<String> {
        self.run_in(&["merge", "--abort"], cwd)
    }

    /// Upstream `getRemotes`: `{name: {fetch: url, push: url}}`, `None` without remotes.
    pub fn get_remotes(&self, cwd: &Path) -> SResult<Option<Map<String, Value>>> {
        let output = self.run_in(&["remote", "-v"], cwd)?;
        if output.is_empty() {
            return Ok(None);
        }
        let re = Regex::new(r"(?m)^(.+)\t(.+) \((.+)\)$").unwrap();
        let mut result = Map::new();
        for m in re.captures_iter(&output) {
            let entry = result.entry(m[1].to_owned()).or_insert_with(|| json!({}));
            entry[&m[3]] = json!(&m[2]);
        }
        Ok(Some(result))
    }

    pub fn get_remote_branch(&self, cwd: &Path) -> SResult<Option<String>> {
        match self.run_in(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"], cwd) {
            Ok(branch) => Ok(Some(branch.trim().to_owned()).filter(|b| !b.is_empty())),
            Err(e) if e.message.to_lowercase().contains("no upstream configured for branch") => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn get_branches(&self, cwd: &Path, remote: bool) -> SResult<Value> {
        let mut args = vec!["branch", "-vv", "--no-color"];
        if remote {
            args.push("-r");
        }
        static BRANCH_RE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^([ \*] )(\S+) +(\S+)(?: \[(\S+?)(?:: (?:ahead (\d+)(?:, )?)?(?:behind (\d+))?)?\])? (.*)$")
                .unwrap()
        });
        let output = self.run_in(&args, cwd)?;
        let branches: Vec<Value> = output
            .split('\n')
            .filter_map(|line| BRANCH_RE.captures(line))
            .filter(|m| &m[3] != "->")
            .map(|m| {
                let mut branch = json!({
                    "name": &m[2],
                    "status": {
                        "ahead": m.get(5).map(|v| json!(v.as_str())).unwrap_or(json!(0)),
                        "behind": m.get(6).map(|v| json!(v.as_str())).unwrap_or(json!(0)),
                    },
                    "commit": {"sha": &m[3], "subject": &m[7]},
                });
                if let Some(remote) = m.get(4) {
                    branch["remote"] = json!(remote.as_str());
                }
                if &m[1] == "* " {
                    branch["current"] = json!(true);
                }
                branch
            })
            .collect();
        Ok(json!({"branches": branches}))
    }

    pub fn checkout_branch(&self, cwd: &Path, branch: &str, create: bool) -> SResult<String> {
        assert_valid_refname(branch, "branch")?;
        let mut args = vec!["checkout"];
        if create {
            args.push("-b");
        }
        args.push(branch);
        self.run_in(&args, cwd)
    }

    pub fn delete_branch(&self, cwd: &Path, branch: &str, remote: bool, force: bool) -> SResult<String> {
        if remote {
            return Err(StorageError::new("Deleting remote branches not supported"));
        }
        assert_valid_refname(branch, "branch")?;
        self.run_in(&["branch", if force { "-D" } else { "-d" }, "--", branch], cwd)
    }

    pub fn get_branch_status(&self, cwd: &Path, remote_branch: &str) -> SResult<Value> {
        assert_valid_refname(remote_branch, "remote branch")?;
        let ahead = self.run(
            vec!["rev-list".into(), "HEAD".into(), format!("^{remote_branch}"), "--count".into()],
            Some(cwd),
            &[],
        )?;
        let behind = self.run_in(&["rev-list", "^HEAD", remote_branch, "--count"], cwd)?;
        Ok(json!({"commits": {"ahead": parse_int(&ahead), "behind": parse_int(&behind)}}))
    }

    pub fn add_remote(&self, cwd: &Path, name: &str, url: &str) -> SResult<String> {
        assert_valid_remote_name(name)?;
        assert_valid_remote_url(url, "remote url")?;
        self.run_in(&["remote", "add", name, url], cwd)
    }

    pub fn remove_remote(&self, cwd: &Path, name: &str) -> SResult<String> {
        assert_valid_remote_name(name)?;
        self.run_in(&["remote", "remove", name], cwd)
    }
}

/// `parseInt`: the leading digits, `null` when there are none.
fn parse_int(text: &str) -> Value {
    let digits: String = text.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().map(Value::from).unwrap_or(Value::Null)
}

fn clean_filename(name: &str) -> &str {
    if name.starts_with('"') && name.len() > 1 { &name[1..name.len() - 1] } else { name }
}

/// Upstream `parseFilenames`: `name` or `old -> new`, each one quoted or not.
fn parse_filenames(name: &str) -> Vec<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([^ "]+|(".*?"))($| -> ([^ ]+|(".*"))$)"#).unwrap());
    let Some(m) = RE.captures(name) else { return vec![] };
    let mut result = vec![clean_filename(&m[1]).to_owned()];
    if let Some(new) = m.get(4) {
        result.push(clean_filename(new.as_str()).to_owned());
    }
    result
}

/// Upstream `parseLog`: the commits of `git log --format=...`.
fn parse_log(log: &str) -> Vec<Value> {
    let mut commits = Vec::new();
    let mut current = Map::new();
    for line in log.split('\n') {
        if line == "-----" {
            commits.push(Value::Object(std::mem::take(&mut current)));
            continue;
        }
        let Some((key, value)) = line.split_once(": ") else { continue };
        let value = match key {
            "refs" if value != "%D" => json!(value.split(',').map(str::trim).collect::<Vec<_>>()),
            "refs" => json!([]),
            "parents" => json!(value.split(' ').collect::<Vec<_>>()),
            _ => json!(value),
        };
        current.insert(key.to_owned(), value);
    }
    commits
}

/// A string for a POSIX shell, in single quotes.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Run the command in a session of its own (upstream `detached: true`): no prompt can reach the
/// terminal of the runtime.
fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and touches no memory of the parent.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_arguments() {
        assert!(assert_valid_refname("main", "branch").is_ok());
        assert!(assert_valid_refname("--upload-pack=x", "branch").is_err());
        assert!(assert_valid_refname("a..b", "branch").is_err());
        assert!(assert_valid_treeish(":1", "treeish").is_ok());
        assert!(assert_valid_treeish("abc123~1", "treeish").is_ok());
        assert!(assert_valid_remote_url("file:///tmp/x", "url").is_ok());
        assert!(assert_valid_remote_url("ext::sh -c x", "url").is_err());
        assert!(guard_args(&["--upload-pack=x".into()]).is_err());
        assert!(guard_args(&["commit".into(), "--message=- a".into()]).is_ok());
        assert!(guard_args(&["pull".into(), "--message=- a".into()]).is_err());
        assert!(guard_args(&["-n".into(), "20".into(), LOG_FORMAT.into()]).is_ok());
    }

    #[test]
    fn parses_names_and_logs() {
        assert_eq!(parse_filenames("a -> b"), vec!["a", "b"]);
        assert_eq!(parse_filenames("\"a b\""), vec!["a b"]);
        let log = parse_log("sha: 1\nparents: 2 3\nrefs: HEAD -> main, tag\nsubject: x: y\n-----\n");
        assert_eq!(log[0]["parents"], json!(["2", "3"]));
        assert_eq!(log[0]["refs"], json!(["HEAD -> main", "tag"]));
        assert_eq!(log[0]["subject"], json!("x: y"));
        assert_eq!(shell_quote("a'b"), r"'a'\''b'");
    }
}
