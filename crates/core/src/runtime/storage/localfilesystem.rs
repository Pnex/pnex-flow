//! Upstream `storage/localfilesystem/index.js` and `sessions.js`: the default storage module, the
//! files of the user directory.
//!
//! | Data | File |
//! |---|---|
//! | flows | `flowFile` (default `flows_<hostname>.json`), or the flow file of the active project |
//! | credentials | `<flows>_cred.json` beside the flows file |
//! | global settings | `.config.<section>.json` ([`crate::runtime::settings::LocalSettingsStorage`]) |
//! | sessions | `.sessions.json` |
//! | library | `lib/<type>/` |
//!
//! Each write goes through [`super::util::write_file`]: a backup copy, a temporary file, `fsync`
//! and a rename.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value, json};

use super::library::Library;
use super::projects::{Projects, git::Git, ssh::Keygen};
use super::util::{parse_json, write_file};
use super::{SResult, StorageError, StorageModule};
use crate::runtime::red_log;
use crate::runtime::settings::{LocalSettingsStorage, Settings, SettingsStorage};

struct Inner {
    user_dir: PathBuf,
    library: Library,
    projects: Projects,
    settings_storage: LocalSettingsStorage,
}

/// The `localfilesystem` storage module.
pub struct LocalFileSystem {
    settings: Arc<Settings>,
    git: Git,
    keygen: Keygen,
    inner: OnceLock<Inner>,
}

fn has_config_file(dir: &Path) -> bool {
    dir.join(".config.json").exists() || dir.join(".config.nodes.json").exists()
}

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// Upstream: the user directory when the settings have no `userDir`. `NODE_RED_HOME` or
/// `HOMEPATH/.node-red` when they hold a configuration file, else `HOME/.node-red` (or
/// `USERPROFILE`, `HOMEPATH`, `NODE_RED_HOME`).
pub fn default_user_dir() -> PathBuf {
    if let Some(home) = env("NODE_RED_HOME").filter(|h| has_config_file(Path::new(h))) {
        return PathBuf::from(home);
    }
    if let Some(dir) = env("HOMEPATH").map(|h| Path::new(&h).join(".node-red")).filter(|d| has_config_file(d)) {
        return dir;
    }
    let base = ["HOME", "USERPROFILE", "HOMEPATH", "NODE_RED_HOME"].iter().find_map(|k| env(k)).unwrap_or_default();
    Path::new(&base).join(".node-red")
}

impl LocalFileSystem {
    pub fn new(settings: Arc<Settings>) -> Self {
        LocalFileSystem { settings, git: Git::default(), keygen: Keygen::default(), inner: OnceLock::new() }
    }

    /// The storage with other `git` and `ssh-keygen` programs (test doubles).
    pub fn with_programs(mut self, git: Git, keygen: Keygen) -> Self {
        self.git = git;
        self.keygen = keygen;
        self
    }

    fn inner(&self) -> SResult<&Inner> {
        self.inner.get().ok_or_else(|| StorageError::new("The storage is not initialised"))
    }

    /// The user directory: `userDir`, else [`default_user_dir`].
    pub fn user_dir(&self) -> Option<&Path> {
        self.inner.get().map(|i| i.user_dir.as_path())
    }

    fn read_only(&self) -> bool {
        self.settings.local().get("readOnly") == Some(&Value::Bool(true))
    }
}

impl StorageModule for LocalFileSystem {
    /// Upstream `localfilesystem.init(settings, runtime)`.
    fn init(&self) -> SResult<()> {
        let local = self.settings.local();
        let user_dir = match local.get("userDir").and_then(Value::as_str) {
            Some(dir) => PathBuf::from(dir),
            None => default_user_dir(),
        };
        let read_only = self.read_only();
        if !read_only {
            std::fs::create_dir_all(&user_dir)?;
        }
        let settings_storage = LocalSettingsStorage::new(&user_dir);
        if !read_only {
            settings_storage.migrate().map_err(StorageError::new)?;
        }
        // Settings that cannot load stay unavailable: the routes that need them fail.
        if !self.settings.available()
            && let Err(e) = self.settings.load(Arc::new(LocalSettingsStorage::new(&user_dir)))
        {
            red_log::warn(e.to_string());
        }
        let library = Library::init(&user_dir, read_only, local.get("flowFilePretty") == Some(&Value::Bool(true)))?;
        let projects = Projects::init(self.settings.clone(), &user_dir, self.git.clone(), self.keygen.clone())?;
        self.inner
            .set(Inner { user_dir, library, projects, settings_storage })
            .map_err(|_| StorageError::new("The storage is already initialised"))
    }

    fn get_flows(&self) -> SResult<Value> {
        self.inner()?.projects.get_flows()
    }

    fn save_flows(&self, flows: &Value, user: Option<&str>) -> SResult<()> {
        self.inner()?.projects.save_flows(flows, user)
    }

    fn get_credentials(&self) -> SResult<Value> {
        self.inner()?.projects.get_credentials()
    }

    fn save_credentials(&self, credentials: &Value) -> SResult<()> {
        self.inner()?.projects.save_credentials(credentials)
    }

    fn get_settings(&self) -> Option<SResult<Value>> {
        Some(self.inner().and_then(|i| i.settings_storage.get_settings().map(Value::Object).map_err(StorageError::new)))
    }

    fn save_settings(&self, settings: &Value) -> Option<SResult<()>> {
        if self.read_only() {
            return Some(Ok(()));
        }
        let map = settings.as_object().cloned().unwrap_or_default();
        Some(self.inner().and_then(|i| i.settings_storage.save_settings(&map).map_err(StorageError::new)))
    }

    /// Upstream `sessions.getSessions()`: a missing or corrupt file gives no sessions.
    fn get_sessions(&self) -> Option<SResult<Value>> {
        Some(self.inner().map(|i| {
            let text = std::fs::read_to_string(i.user_dir.join(".sessions.json")).ok();
            text.and_then(|t| {
                parse_json(&t).inspect_err(|_| red_log::trace("Corrupted sessions file - resetting")).ok()
            })
            .unwrap_or_else(|| json!({}))
        }))
    }

    fn save_sessions(&self, sessions: &Value) -> Option<SResult<()>> {
        if self.read_only() {
            return Some(Ok(()));
        }
        Some(
            self.inner().and_then(|i| Ok(write_file(&i.user_dir.join(".sessions.json"), &sessions.to_string(), None)?)),
        )
    }

    fn get_library_entry(&self, kind: &str, path: &str) -> SResult<Value> {
        self.inner()?.library.get_entry(kind, path)
    }

    fn save_library_entry(&self, kind: &str, path: &str, meta: &Map<String, Value>, body: &str) -> SResult<()> {
        self.inner()?.library.save_entry(kind, path, meta, body)
    }

    fn projects(&self) -> Option<&Projects> {
        self.inner.get().map(|i| &i.projects).filter(|p| p.enabled())
    }
}
