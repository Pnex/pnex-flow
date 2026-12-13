//! Upstream `projects/ssh/index.js` and `ssh/keygen.js`: the SSH keys of the users, in
//! `<userDir>/projects/.sshkeys/<username>_<name>` (and `.pub`), made by the `ssh-keygen` program.
//! The keys of `~/.ssh` are listed too, as `system` keys.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::runtime::red_log;
use crate::runtime::storage::util::{is_inside, node_join};
use crate::runtime::storage::{SResult, StorageError};

/// Upstream `isValidKeyName`: letters, digits, `-`, `_` and, after the first character, `.`.
fn is_valid_key_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

fn invalid_key_name() -> StorageError {
    StorageError::coded("invalid_key_name", "Invalid SSH Key name")
}

/// The options of a new key (upstream `keygen.generateKey`).
#[derive(Debug, Clone, Default)]
pub struct KeyOptions {
    pub location: Option<PathBuf>,
    pub comment: Option<String>,
    pub password: Option<String>,
    pub size: Option<i64>,
}

/// The `ssh-keygen` program.
#[derive(Debug, Clone)]
pub struct Keygen {
    command: PathBuf,
}

impl Default for Keygen {
    fn default() -> Self {
        Keygen { command: PathBuf::from("ssh-keygen") }
    }
}

impl Keygen {
    /// The key generator with another program (a test double).
    pub fn with_command(command: impl Into<PathBuf>) -> Self {
        Keygen { command: command.into() }
    }

    /// Upstream `generateKey`: `ssh-keygen -q -t rsa [-b size] [-f location] [-C comment] -N pass`.
    /// A size under 1024 or a passphrase under 5 characters is refused before the program runs.
    pub fn generate_key(&self, options: &KeyOptions) -> SResult<String> {
        let mut args: Vec<String> = vec!["-q".into(), "-t".into(), "rsa".into()];
        if let Some(size) = options.size.filter(|s| *s != 0) {
            if size < 1024 {
                return Err(StorageError::coded("key_length_too_short", "key_length_too_short"));
            }
            args.extend(["-b".into(), size.to_string()]);
        }
        if let Some(location) = &options.location {
            args.extend(["-f".into(), location.to_string_lossy().into_owned()]);
        }
        if let Some(comment) = options.comment.as_ref().filter(|c| !c.is_empty()) {
            args.extend(["-C".into(), comment.clone()]);
        }
        let password = options.password.clone().unwrap_or_default();
        if !password.is_empty() && password.chars().count() < 5 {
            return Err(StorageError::coded("key_passphrase_too_short", "key_passphrase_too_short"));
        }
        args.extend(["-N".into(), password]);
        let output = Command::new(&self.command).args(&args).stdin(Stdio::null()).output().map_err(|e| {
            let mut err = StorageError::from(e);
            if err.code.as_deref() == Some("ENOENT") {
                err.code = Some("command_not_found".into());
            }
            err
        })?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            return Ok(stdout);
        }
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let code = if stderr.contains("short") {
            Some("key_passphrase_too_short")
        } else if stderr.contains("Key must at least be 1024 bits") {
            Some("key_length_too_short")
        } else {
            None
        };
        Err(StorageError { code: code.map(str::to_owned), message: stderr, stdout: Some(stdout), ..Default::default() })
    }
}

/// Upstream `projects/ssh`: the key store of the users.
#[derive(Debug, Clone)]
pub struct Ssh {
    key_dir: PathBuf,
    user_key_dir: PathBuf,
    keygen: Keygen,
}

impl Ssh {
    /// Upstream `ssh.init(settings)`: make `<userDir>/projects/.sshkeys`. The system keys are in
    /// `$HOME/.ssh` (`USERPROFILE`, `HOMEPATH` on Windows).
    pub fn init(user_dir: &Path, keygen: Keygen) -> SResult<Ssh> {
        let key_dir = std::path::absolute(user_dir.join("projects").join(".sshkeys"))?;
        let home = ["HOME", "USERPROFILE", "HOMEPATH"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .unwrap_or_default();
        let user_key_dir = PathBuf::from(home).join(".ssh");
        std::fs::create_dir_all(&key_dir)?;
        Ok(Ssh { key_dir, user_key_dir, keygen })
    }

    /// The private and public files of a key, `None` when the user name leaves the key directory.
    fn key_files(&self, username: &str, name: &str) -> Option<(PathBuf, PathBuf)> {
        let base = node_join(&self.key_dir, &format!("{username}_{name}"));
        let public = PathBuf::from(format!("{}.pub", base.to_str()?));
        is_inside(&self.key_dir, &base).then_some((base, public))
    }

    /// Upstream `listSSHKeys(username)`: the keys of the user, then the system keys. A key is listed
    /// when its private and public files both exist.
    pub fn list_ssh_keys(&self, username: &str) -> SResult<Vec<Value>> {
        let mut keys = list_keys_in_dir(&self.key_dir, &format!("{username}_"))?;
        for mut key in list_keys_in_dir(&self.user_key_dir, "").unwrap_or_default() {
            key["system"] = json!(true);
            keys.push(key);
        }
        Ok(keys)
    }

    /// Upstream `getSSHKey(username, name)`: the public key of the user, or of the system, `None`
    /// when there is none.
    pub fn get_ssh_key(&self, username: &str, name: &str) -> SResult<Option<String>> {
        if !is_valid_key_name(name) {
            return Err(invalid_key_name());
        }
        if let Some((private, public)) = self.key_files(username, name)
            && private.is_file()
            && public.is_file()
        {
            return Ok(Some(std::fs::read_to_string(public)?));
        }
        let private = self.user_key_dir.join(name);
        let public = self.user_key_dir.join(format!("{name}.pub"));
        Ok((private.is_file() && public.is_file()).then(|| std::fs::read_to_string(public).ok()).flatten())
    }

    /// Upstream `generateSSHKey(username, {name, comment, password, size})`: returns the name of
    /// the new key. The private key is readable by its owner only.
    pub fn generate_ssh_key(&self, username: &str, options: &Value) -> SResult<String> {
        let name = options.get("name").and_then(Value::as_str).unwrap_or_default();
        // A new key has no `.` in its name.
        let files = self.key_files(username, name).filter(|_| is_valid_key_name(name) && !name.contains('.'));
        let Some((private, public)) = files else {
            return Err(invalid_key_name());
        };
        if private.exists() && public.exists() {
            return Err(StorageError::coded("key_exists", "SSH Key name exists"));
        }
        let text = |k: &str| options.get(k).and_then(Value::as_str).map(str::to_owned);
        let size = match options.get("size") {
            Some(Value::Number(n)) => n.as_i64(),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        let opts = KeyOptions {
            location: Some(private.clone()),
            comment: text("comment"),
            password: text("password"),
            size: size.or(Some(2048)),
        };
        red_log::trace(format!(
            "ssh-keygen[{name},{},{},hasPassword?{}]",
            private.display(),
            opts.size.unwrap_or(0),
            opts.password.as_ref().is_some_and(|p| !p.is_empty())
        ));
        self.keygen.generate_key(&opts).inspect_err(|e| red_log::info(format!("[SSHKey generation] error: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(name.to_owned())
    }

    /// Upstream `deleteSSHKey(username, name)`: both files of the key. A missing key is an `ENOENT`
    /// error.
    pub fn delete_ssh_key(&self, username: &str, name: &str) -> SResult<()> {
        let Some((private, public)) = self.key_files(username, name).filter(|_| is_valid_key_name(name)) else {
            return Err(invalid_key_name());
        };
        for file in [&private, &public] {
            std::fs::metadata(file).map_err(|e| {
                let mut err = StorageError::from(e);
                err.message = format!("{}, access '{}'", err.message, file.display());
                err
            })?;
        }
        for file in [&private, &public] {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    /// Upstream `getPrivateKeyPath(username, name)`: the private key of the user, else of the
    /// system, `None` when neither can be read.
    pub fn get_private_key_path(&self, username: &str, name: &str) -> Option<PathBuf> {
        if !is_valid_key_name(name) {
            return None;
        }
        if let Some((private, _)) = self.key_files(username, name)
            && std::fs::File::open(&private).is_ok()
        {
            return Some(private);
        }
        let system = self.user_key_dir.join(name);
        std::fs::File::open(&system).is_ok().then_some(system)
    }
}

/// Upstream `listSSHKeysInDir(dir, prefix)`: the names of the key pairs whose files start with the
/// prefix, sorted. A missing directory has no keys; any other error is reported.
fn list_keys_in_dir(dir: &Path, prefix: &str) -> SResult<Vec<Value>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter_map(|n| n.strip_prefix(prefix).map(str::to_owned))
        .collect();
    names.sort();
    let mut private = Vec::new();
    let mut pairs = Vec::new();
    for name in names {
        match name.strip_suffix(".pub") {
            Some(base) if private.contains(&base.to_owned()) => pairs.push(json!({"name": base})),
            Some(_) => {}
            None => private.push(name),
        }
    }
    Ok(pairs)
}
