//! The runtime settings: port of Node-RED `runtime/lib/settings.js` (v5.0.12).
//!
//! Three kinds of settings:
//! - the local settings: the configuration file gives them (upstream `settings.js`). They are
//!   read-only.
//! - the global settings: the runtime keeps them in its storage (`_credentialSecret`,
//!   `telemetryEnabled`, `instanceId`, the user settings). [`LocalSettingsStorage`] keeps them in
//!   the `.config.*.json` files of the user directory, as the upstream `localfilesystem` storage.
//! - the node settings: a node type registers them. The editor gets the exportable ones.
//!
//! The global settings are read from the storage on each access, so two `Settings` on the same
//! user directory (the engine and the web server) never overwrite each other with an old copy.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use serde_json::{Map, Value};

/// The storage of the global settings (upstream `storage.getSettings` / `storage.saveSettings`).
pub trait SettingsStorage: Send + Sync {
    fn get_settings(&self) -> Result<Map<String, Value>, String>;
    fn save_settings(&self, settings: &Map<String, Value>) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SettingsError {
    /// Upstream `settings.not-available`: the global settings are not loaded.
    #[error("Settings not available")]
    NotAvailable,
    /// Upstream `settings.property-read-only`: the property is a local setting.
    #[error("Property '{0}' is read-only")]
    ReadOnly(String),
    /// `users` is only accessible through the user settings functions.
    #[error("Do not access user settings directly. Use settings.{0}")]
    Users(&'static str),
    /// A node setting whose name does not start with the normalised type name.
    #[error("Registered invalid property name '{0}'. Properties for this node must start with '{1}'")]
    InvalidNodeSetting(String, String),
    #[error("{0}")]
    Storage(String),
}

/// The settings that a node type registers (upstream `registerType(type, ctor, {settings})`).
/// A node module submits one with `inventory::submit!`. `value` is JSON text, or `None`.
pub struct NodeSettingsDefinition {
    pub type_name: &'static str,
    /// `(name, value, exportable)`
    pub settings: &'static [(&'static str, Option<&'static str>, bool)],
}

inventory::collect!(NodeSettingsDefinition);

/// Upstream `util.normaliseNodeTypeName`: `"  http--request<> "` gives `httpRequest`.
pub fn normalise_node_type_name(name: &str) -> String {
    let spaced: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect();
    let mut result = String::new();
    for (i, word) in spaced.split_whitespace().enumerate() {
        let mut chars = word.chars();
        if i > 0
            && let Some(first) = chars.next()
        {
            result.extend(first.to_uppercase());
        }
        result.push_str(chars.as_str());
    }
    let mut chars = result.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => result,
    }
}

#[derive(Default)]
struct NodeSettings {
    /// By type, in the order of registration.
    types: Vec<(String, Map<String, Value>)>,
    disabled: HashMap<String, bool>,
}

/// One change of the global settings at a time: a change reads them all, then writes them all, and
/// several `Settings` can have the same user directory.
static CHANGE_LOCK: Mutex<()> = Mutex::new(());

fn change_lock() -> MutexGuard<'static, ()> {
    CHANGE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The storage and the global settings it gave.
type Loaded = (Arc<dyn SettingsStorage>, Map<String, Value>);

pub struct Settings {
    local: RwLock<Map<String, Value>>,
    storage: RwLock<Option<Arc<dyn SettingsStorage>>>,
    nodes: RwLock<NodeSettings>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").field("local", &self.local()).field("available", &self.available()).finish()
    }
}

impl Settings {
    /// Upstream `settings.init(userSettings)`: the local settings, read-only.
    pub fn new(local: Map<String, Value>) -> Self {
        Settings { local: RwLock::new(local), storage: RwLock::new(None), nodes: RwLock::new(NodeSettings::default()) }
    }

    /// Upstream `settings.load(storage)`: the global settings come from `storage`.
    pub fn load(&self, storage: Arc<dyn SettingsStorage>) -> Result<(), SettingsError> {
        storage.get_settings().map_err(SettingsError::Storage)?;
        *self.storage.write().expect("settings lock") = Some(storage);
        Ok(())
    }

    /// The global settings are loaded.
    pub fn available(&self) -> bool {
        self.storage.read().expect("settings lock").is_some()
    }

    /// Upstream `settings.reset()`: forget the local settings and the storage.
    pub fn reset(&self) {
        *self.storage.write().expect("settings lock") = None;
        self.local.write().expect("settings lock").clear();
    }

    /// The local settings.
    pub fn local(&self) -> Map<String, Value> {
        self.local.read().expect("settings lock").clone()
    }

    fn storage(&self) -> Result<Arc<dyn SettingsStorage>, SettingsError> {
        self.storage.read().expect("settings lock").clone().ok_or(SettingsError::NotAvailable)
    }

    fn global(&self) -> Result<Loaded, SettingsError> {
        let storage = self.storage()?;
        let global = storage.get_settings().map_err(SettingsError::Storage)?;
        Ok((storage, global))
    }

    /// Upstream `settings.get(prop)`: a local setting, else a global one.
    pub fn get(&self, prop: &str) -> Result<Option<Value>, SettingsError> {
        if prop == "users" {
            return Err(SettingsError::Users("getUserSettings"));
        }
        if let Some(value) = self.local.read().expect("settings lock").get(prop) {
            return Ok(Some(value.clone()));
        }
        Ok(self.global()?.1.get(prop).cloned())
    }

    /// Upstream `settings.set(prop, value)`: the storage saves only a changed value.
    pub fn set(&self, prop: &str, value: Value) -> Result<(), SettingsError> {
        if prop == "users" {
            return Err(SettingsError::Users("setUserSettings"));
        }
        if self.local.read().expect("settings lock").contains_key(prop) {
            return Err(SettingsError::ReadOnly(prop.to_owned()));
        }
        let _guard = change_lock();
        let (storage, mut global) = self.global()?;
        if global.get(prop) == Some(&value) {
            return Ok(());
        }
        global.insert(prop.to_owned(), value);
        storage.save_settings(&global).map_err(SettingsError::Storage)
    }

    /// Upstream `settings.delete(prop)`.
    pub fn delete(&self, prop: &str) -> Result<(), SettingsError> {
        if self.local.read().expect("settings lock").contains_key(prop) {
            return Err(SettingsError::ReadOnly(prop.to_owned()));
        }
        let _guard = change_lock();
        let (storage, mut global) = self.global()?;
        if global.shift_remove(prop).is_some() {
            storage.save_settings(&global).map_err(SettingsError::Storage)?;
        }
        Ok(())
    }

    /// Upstream `settings.getUserSettings(username)`.
    pub fn get_user_settings(&self, username: &str) -> Result<Option<Value>, SettingsError> {
        Ok(self.global()?.1.get("users").and_then(|u| u.get(username)).cloned())
    }

    /// Upstream `settings.setUserSettings(username, settings)`.
    pub fn set_user_settings(&self, username: &str, settings: Value) -> Result<(), SettingsError> {
        let _guard = change_lock();
        let (storage, mut global) = self.global()?;
        let users = global.entry("users").or_insert_with(|| Value::Object(Map::new()));
        if !users.is_object() {
            *users = Value::Object(Map::new());
        }
        if users.get(username) == Some(&settings) {
            return Ok(());
        }
        users[username] = settings;
        storage.save_settings(&global).map_err(SettingsError::Storage)
    }

    /// Upstream `settings.registerNodeSettings(type, opts)`: each property name must start with
    /// the normalised type name.
    pub fn register_node_settings(&self, node_type: &str, opts: Map<String, Value>) -> Result<(), SettingsError> {
        let normalised = normalise_node_type_name(node_type);
        if let Some(name) = opts.keys().find(|name| !name.starts_with(&normalised)) {
            return Err(SettingsError::InvalidNodeSetting(name.clone(), normalised));
        }
        let mut nodes = self.nodes.write().expect("settings lock");
        match nodes.types.iter_mut().find(|(t, _)| t == node_type) {
            Some((_, existing)) => *existing = opts,
            None => nodes.types.push((node_type.to_owned(), opts)),
        }
        Ok(())
    }

    /// Register the settings that the node modules of the binary declare.
    pub fn register_builtin_node_settings(&self) {
        for def in inventory::iter::<NodeSettingsDefinition> {
            let mut opts = Map::new();
            for (name, value, exportable) in def.settings {
                let mut setting = Map::new();
                if let Some(value) = value.and_then(|v| serde_json::from_str::<Value>(v).ok()) {
                    setting.insert("value".to_owned(), value);
                }
                setting.insert("exportable".to_owned(), Value::Bool(*exportable));
                opts.insert((*name).to_owned(), Value::Object(setting));
            }
            if let Err(e) = self.register_node_settings(def.type_name, opts) {
                log::error!("{e}");
            }
        }
    }

    /// Upstream `settings.exportNodeSettings(safeSettings)`: the exportable node settings of the
    /// enabled types, with the value of the local settings first. An existing property stays.
    pub fn export_node_settings(&self, safe: &mut Map<String, Value>) {
        let nodes = self.nodes.read().expect("settings lock");
        let local = self.local.read().expect("settings lock");
        for (node_type, opts) in &nodes.types {
            if nodes.disabled.get(node_type) == Some(&true) {
                continue;
            }
            for (property, setting) in opts {
                if setting.get("exportable") != Some(&Value::Bool(true)) || safe.contains_key(property) {
                    continue;
                }
                if let Some(value) = local.get(property).or_else(|| setting.get("value")) {
                    safe.insert(property.clone(), value.clone());
                }
            }
        }
    }

    pub fn enable_node_settings<S: AsRef<str>>(&self, types: &[S]) {
        let mut nodes = self.nodes.write().expect("settings lock");
        for t in types {
            nodes.disabled.insert(t.as_ref().to_owned(), false);
        }
    }

    pub fn disable_node_settings<S: AsRef<str>>(&self, types: &[S]) {
        let mut nodes = self.nodes.write().expect("settings lock");
        for t in types {
            nodes.disabled.insert(t.as_ref().to_owned(), true);
        }
    }
}

/// The sections of the global settings with a file of their own (upstream `configSections`).
const CONFIG_SECTIONS: [&str; 4] = ["nodes", "users", "projects", "modules"];

/// The global settings in the user directory, as the upstream `localfilesystem` storage keeps
/// them: `.config.<section>.json` for each section, `.config.runtime.json` for the rest. A file
/// is written only when its content changes.
pub struct LocalSettingsStorage {
    dir: PathBuf,
}

impl LocalSettingsStorage {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        LocalSettingsStorage { dir: dir.into() }
    }

    fn file(&self, section: &str) -> PathBuf {
        self.dir.join(format!(".config.{section}.json"))
    }

    fn read(&self, section: &str) -> Result<Map<String, Value>, String> {
        let path = self.file(section);
        match std::fs::read_to_string(&path) {
            Ok(text) if text.trim().is_empty() => Ok(Map::new()),
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(map)) => Ok(map),
                Ok(_) => Ok(Map::new()),
                Err(e) => Err(format!("{}: {e}", path.display())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn write(&self, section: &str, data: &Map<String, Value>) -> Result<(), String> {
        if &self.read(section).unwrap_or_default() == data && self.file(section).exists() {
            return Ok(());
        }
        let file = self.file(section);
        let text = crate::runtime::storage::util::to_json_pretty(&Value::Object(data.clone()));
        let backup = PathBuf::from(format!("{}.backup", file.display()));
        crate::runtime::storage::util::write_file(&file, &text, Some(&backup)).map_err(|e| e.to_string())
    }

    /// Upstream `migrateToMultipleConfigFiles`: split the `.config.json` of Node-RED before 1.2 into
    /// the files of the sections, unless `.config.nodes.json` is newer. The old file stays.
    pub fn migrate(&self) -> Result<(), String> {
        let global = self.dir.join(".config.json");
        if !global.exists() {
            return Ok(());
        }
        let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        if let (Some(nodes), Some(old)) = (modified(&self.file("nodes")), modified(&global))
            && nodes > old
        {
            return Ok(());
        }
        let backup = self.dir.join(".config.json.backup");
        match crate::runtime::storage::util::read_file(&global, &backup, Value::Object(Map::new()), "settings") {
            Value::Object(data) => self.save_settings(&data),
            _ => Ok(()),
        }
    }
}

impl SettingsStorage for LocalSettingsStorage {
    fn get_settings(&self) -> Result<Map<String, Value>, String> {
        let mut result = self.read("runtime")?;
        for section in CONFIG_SECTIONS {
            let data = self.read(section)?;
            if !data.is_empty() {
                result.insert(section.to_owned(), Value::Object(data));
            }
        }
        Ok(result)
    }

    fn save_settings(&self, settings: &Map<String, Value>) -> Result<(), String> {
        let mut runtime = settings.clone();
        for section in CONFIG_SECTIONS {
            let data = match runtime.shift_remove(section) {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            };
            // A missing section stays missing: no empty file for it.
            if data.is_empty() && !self.file(section).exists() {
                continue;
            }
            self.write(section, &data)?;
        }
        self.write("runtime", &runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalises_type_names() {
        assert_eq!(normalise_node_type_name("  http--request<> "), "httpRequest");
        assert_eq!(normalise_node_type_name("_a_b_1_"), "aB1");
        assert_eq!(normalise_node_type_name("AB2"), "aB2");
        assert_eq!(normalise_node_type_name("mQtT"), "mQtT");
        assert_eq!(normalise_node_type_name("http request"), "httpRequest");
    }

    #[test]
    fn local_storage_splits_sections() {
        let dir = std::env::temp_dir().join(format!("pnex-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let storage = Arc::new(LocalSettingsStorage::new(&dir));
        let settings = Settings::new(Map::new());
        settings.load(storage.clone()).unwrap();
        settings.set("_credentialSecret", json!("abc")).unwrap();
        settings.set_user_settings("_", json!({"a": 1})).unwrap();
        let runtime: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(".config.runtime.json")).unwrap()).unwrap();
        assert_eq!(runtime, json!({"_credentialSecret": "abc"}));
        let users: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(".config.users.json")).unwrap()).unwrap();
        assert_eq!(users, json!({"_": {"a": 1}}));
        assert!(!dir.join(".config.nodes.json").exists());
        assert_eq!(settings.get("_credentialSecret").unwrap(), Some(json!("abc")));
        assert_eq!(settings.get_user_settings("_").unwrap(), Some(json!({"a": 1})));
        settings.delete("_credentialSecret").unwrap();
        assert_eq!(settings.get("_credentialSecret").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine and the web server have their own `Settings` on the same user directory.
    #[test]
    fn changes_at_the_same_time_are_all_kept() {
        let dir = std::env::temp_dir().join(format!("pnex-settings-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let open = || {
            let settings = Settings::new(Map::new());
            settings.load(Arc::new(LocalSettingsStorage::new(&dir))).unwrap();
            settings
        };
        std::thread::scope(|s| {
            for t in 0..4 {
                let settings = open();
                s.spawn(move || {
                    for i in 0..10 {
                        settings.set(&format!("key{t}_{i}"), json!(i)).unwrap();
                    }
                });
            }
        });
        let saved = open().global().unwrap().1;
        assert_eq!(saved.len(), 40, "{saved:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
