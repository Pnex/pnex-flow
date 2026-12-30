//! Node credentials: port of Node-RED `runtime/lib/nodes/credentials.js` (v5.0.12).
//!
//! AES-256-CTR comes from `aws-lc-rs`, the crypto library of pnex-rust.
//!
//! The store keeps the credentials of each node by node id. `load` reads the content of the
//! credentials file, which can be encrypted with AES-256-CTR (`{"$": "<iv hex><data base64>"}`).
//! The key is the SHA-256 of `credentialSecret` from the settings, or of a key generated once and
//! kept as `_credentialSecret` in the runtime settings. `credentialSecret: false` turns off the
//! encryption. `extract` takes the `credentials` property out of a deployed node and merges it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aws_lc_rs::cipher::{
    AES_256, DecryptingKey, DecryptionContext, EncryptingKey, EncryptionContext, UnboundCipherKey,
};
use aws_lc_rs::iv::FixedLength;
use base64::Engine as _;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// The value the editor sends for a password that did not change.
pub const UNCHANGED_PASSWORD: &str = "__PWRD__";

/// The credential fields of a node type, as `registerType(type, ctor, {credentials: ...})` gives them.
/// A node crate submits one with `inventory::submit!`. `kind` is `"text"` or `"password"`.
pub struct CredentialsDefinition {
    pub type_name: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
}

inventory::collect!(CredentialsDefinition);

/// The runtime settings that keep the keys (upstream `runtime.settings`).
pub trait CredentialSettings: Send + Sync {
    /// `Ok(None)` when the key is not set. `Err` when the settings are not available.
    fn get(&self, key: &str) -> Result<Option<Value>, String>;
    fn set(&self, key: &str, value: Value) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialsError {
    /// Upstream error code `credentials_load_failed`.
    #[error("Failed to decrypt credentials")]
    LoadFailed,
    #[error("{0}")]
    Settings(String),
}

impl CredentialsError {
    pub fn code(&self) -> &'static str {
        match self {
            CredentialsError::LoadFailed => "credentials_load_failed",
            CredentialsError::Settings(_) => "settings_unavailable",
        }
    }
}

type WarnFn = Box<dyn Fn(&str) + Send + Sync>;
type IsNodeTypeFn = Box<dyn Fn(&str) -> bool + Send + Sync>;

pub struct Credentials {
    settings: Arc<dyn CredentialSettings>,
    /// Upstream `typeof runtime.nodes.getType(type) === 'function'`: the type is a node, not a
    /// subflow module.
    is_node_type: IsNodeTypeFn,
    warn: WarnFn,
    cache: Map<String, Value>,
    definitions: HashMap<String, Map<String, Value>>,
    encrypted: Option<Value>,
    dirty: bool,
    remove_default_key: bool,
    encryption_enabled: Option<bool>,
    key_type: &'static str,
    key: Option<[u8; 32]>,
    project_key: Option<Option<String>>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the credentials or the key.
        f.debug_struct("Credentials").field("nodes", &self.cache.len()).field("key_type", &self.key_type).finish()
    }
}

fn sha256(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

/// Node-RED's `!value`: no key when it is not set, empty, or not a string.
fn non_empty_str(value: Option<Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn decrypt(key: &[u8; 32], credentials: &Value) -> Result<Value, String> {
    let text = credentials.get("$").and_then(Value::as_str).ok_or("no encrypted data")?;
    let iv: [u8; 16] = hex::decode(text.get(..32).ok_or("short data")?)
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "bad initialisation vector")?;
    let mut data = base64::engine::general_purpose::STANDARD.decode(&text[32..]).map_err(|e| e.to_string())?;
    let key = DecryptingKey::ctr(UnboundCipherKey::new(&AES_256, key).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let data = key.decrypt(&mut data, DecryptionContext::Iv128(FixedLength::from(iv))).map_err(|e| e.to_string())?;
    serde_json::from_str(&String::from_utf8_lossy(data)).map_err(|e| e.to_string())
}

fn encrypt(key: &[u8; 32], credentials: &Map<String, Value>) -> Value {
    let iv: [u8; 16] = rand::random();
    let mut data = serde_json::to_vec(credentials).expect("JSON map serializes");
    let key = UnboundCipherKey::new(&AES_256, key).and_then(EncryptingKey::ctr).expect("32-byte AES key");
    key.less_safe_encrypt(&mut data, EncryptionContext::Iv128(FixedLength::from(iv))).expect("CTR takes any length");
    let text = hex::encode(iv) + &base64::engine::general_purpose::STANDARD.encode(data);
    serde_json::json!({ "$": text })
}

/// `0 === value.length || /^\s*$/.test(value)`: an empty value deletes the credential.
fn is_blank(value: &Value) -> bool {
    match value {
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn same_json(a: Option<&Value>, b: &Value) -> bool {
    a.is_some_and(|a| serde_json::to_string(a).ok() == serde_json::to_string(b).ok())
}

fn is_subflow_type(node_type: &str) -> bool {
    node_type == "subflow" || node_type.starts_with("subflow:")
}

/// The type of a node in the credential requests of the editor.
pub(crate) fn editor_type(node_type: &str) -> String {
    if node_type.starts_with("subflow:") { "subflow".to_owned() } else { dashed(node_type) }
}

/// Upstream `isUnsafeKey`: a node id or a credential name that Node-RED cannot use as a key.
fn is_unsafe_key(key: &str) -> bool {
    matches!(key, "__proto__" | "constructor" | "prototype")
}

fn dashed(node_type: &str) -> String {
    node_type.split_whitespace().collect::<Vec<_>>().join("-")
}

impl Credentials {
    /// Upstream `init`. The definitions submitted by the node crates are registered.
    pub fn new(settings: Arc<dyn CredentialSettings>) -> Self {
        let mut store = Credentials {
            settings,
            is_node_type: Box::new(|_| true),
            warn: Box::new(|text| log::warn!("{text}")),
            cache: Map::new(),
            definitions: HashMap::new(),
            encrypted: None,
            dirty: false,
            remove_default_key: false,
            encryption_enabled: None,
            key_type: "",
            key: None,
            project_key: None,
        };
        for def in inventory::iter::<CredentialsDefinition> {
            let fields =
                def.fields.iter().map(|(name, kind)| ((*name).to_owned(), serde_json::json!({ "type": kind })));
            store.register(def.type_name, fields.collect());
        }
        store
    }

    /// The key of the active project (upstream `activeProject.credentialSecret`): `None` without a
    /// project, `Some(None)` for a project without encryption. It replaces the keys of the settings.
    pub fn set_project_key(&mut self, key: Option<Option<String>>) {
        self.project_key = key;
    }

    pub fn with_node_type_check(mut self, f: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        self.is_node_type = Box::new(f);
        self
    }

    pub fn with_warn(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.warn = Box::new(f);
        self
    }

    /// Set the credentials from storage: decrypt them, and choose or make the key.
    pub fn load(&mut self, credentials: Value) -> Result<(), CredentialsError> {
        self.dirty = false;
        let mut credentials = credentials;
        let encrypted = credentials.get("$").is_some() && credentials.as_object().is_some_and(|o| o.len() == 1);
        self.key_type = "";

        // Case 1 of upstream: the key of the active project, `None` for no encryption.
        if let Some(project_key) = self.project_key.clone() {
            match project_key {
                Some(key) => {
                    self.key_type = "project";
                    self.key = Some(sha256(&key));
                    self.encryption_enabled = Some(true);
                }
                None => {
                    self.key_type = "disabled";
                    self.key = None;
                    self.encryption_enabled = Some(false);
                }
            }
        } else {
            let default_key = non_empty_str(self.settings.get("_credentialSecret").ok().flatten()).map(|k| sha256(&k));
            if default_key.is_some() {
                self.key_type = "system";
            }
            // A setting that cannot be read is `false`: no encryption.
            let user_key = self.settings.get("credentialSecret").unwrap_or(Some(Value::Bool(false)));

            let migrate = |store: &mut Self, credentials: &mut Value| -> Result<(), CredentialsError> {
                if let Some(default_key) = default_key {
                    if encrypted {
                        *credentials = decrypt(&default_key, credentials).map_err(|e| {
                            (store.warn)(&format!("Error loading credentials: {e}"));
                            CredentialsError::LoadFailed
                        })?;
                    }
                    store.dirty = true;
                    store.remove_default_key = true;
                }
                Ok(())
            };

            match user_key {
                Some(Value::Bool(false)) => {
                    self.key_type = "disabled";
                    self.encryption_enabled = Some(false);
                    migrate(self, &mut credentials)?;
                }
                Some(Value::String(user_key)) => {
                    self.key_type = "user";
                    self.key = Some(sha256(&user_key));
                    self.encryption_enabled = Some(true);
                    migrate(self, &mut credentials)?;
                }
                _ => {
                    self.key_type = "system";
                    self.key = default_key;
                    self.encryption_enabled = Some(true);
                    if self.key.is_none() {
                        let generated = hex::encode(rand::random::<[u8; 32]>());
                        match self.settings.set("_credentialSecret", Value::String(generated.clone())) {
                            Ok(()) => self.key = Some(sha256(&generated)),
                            Err(_) => {
                                // Settings not available: no encryption.
                                self.encryption_enabled = Some(false);
                                self.key = None;
                            }
                        }
                        self.dirty = true;
                    }
                }
            }
        }

        // Credentials that are not encrypted yet: `export` must encrypt them.
        self.encrypted =
            (self.encryption_enabled == Some(true) && !self.dirty && encrypted).then(|| credentials.clone());
        if self.key_type == "system" {
            (self.warn)(
                "Your flow credentials file is encrypted using a system-generated key. Set your own key with the 'credentialSecret' setting.",
            );
        }

        // After a migration, `credentials` is the decrypted object.
        if credentials.get("$").is_some() {
            let Some(key) = self.key.filter(|_| self.encryption_enabled != Some(false)) else {
                return Err(CredentialsError::LoadFailed);
            };
            match decrypt(&key, &credentials) {
                Ok(Value::Object(map)) => self.cache = map,
                Ok(_) | Err(_) => {
                    self.cache = Map::new();
                    self.dirty = true;
                    (self.warn)("Error loading credentials: bad key or data");
                    return Err(CredentialsError::LoadFailed);
                }
            }
        } else {
            (self.warn)(if self.encryption_enabled == Some(true) {
                "Encrypted credentials not found"
            } else {
                "Using unencrypted credentials"
            });
            self.cache = match credentials {
                Value::Object(map) => map,
                _ => Map::new(),
            };
        }
        Ok(())
    }

    pub fn add(&mut self, id: &str, creds: Value) {
        if is_unsafe_key(id) {
            return;
        }
        if !same_json(self.cache.get(id), &creds) {
            self.cache.insert(id.to_owned(), creds);
            self.dirty = true;
        }
    }

    pub fn get(&self, id: &str) -> Option<&Value> {
        self.cache.get(id)
    }

    /// The secret values of all the nodes: all but the user names, which are often common words.
    #[cfg(feature = "executions")]
    pub(crate) fn secrets(&self) -> Vec<String> {
        fn collect(values: &Map<String, Value>, found: &mut Vec<String>) {
            for (name, value) in values {
                match value {
                    Value::String(text) if !text.is_empty() && !matches!(name.as_str(), "user" | "username") => {
                        found.push(text.clone())
                    }
                    Value::Object(values) => collect(values, found),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        self.cache.values().filter_map(Value::as_object).for_each(|values| collect(values, &mut found));
        found
    }

    /// The id in the store of a node. The store keeps the ids as the flows file writes them.
    #[cfg(feature = "nodes_connectors")]
    pub(crate) fn key_of(&self, id: &crate::runtime::model::ElementId) -> Option<String> {
        let same = |key: &&String| crate::runtime::model::json::deser::parse_red_id_str(key).as_ref() == Some(id);
        self.cache.keys().find(same).cloned()
    }

    pub fn delete(&mut self, id: &str) {
        self.cache.shift_remove(id);
        self.dirty = true;
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.dirty = true;
    }

    /// Extract the credentials of the deployed nodes, then forget the nodes that are gone.
    pub fn clean(&mut self, config: &mut [Value]) {
        let mut existing = HashSet::new();
        for node in config.iter_mut() {
            if let Some(id) = node.get("id").and_then(Value::as_str) {
                existing.insert(id.to_owned());
            }
            if node.get("credentials").is_some_and(|c| !c.is_null()) {
                self.extract(node);
            }
        }
        let before = self.cache.len();
        self.cache.retain(|id, _| existing.contains(id));
        if self.cache.len() != before {
            self.dirty = true;
        }
    }

    pub fn register(&mut self, node_type: &str, definition: Map<String, Value>) {
        self.definitions.insert(dashed(node_type), definition);
    }

    pub fn get_definition(&self, node_type: &str) -> Option<&Map<String, Value>> {
        self.definitions.get(node_type)
    }

    /// Take `credentials` out of a deployed node and merge it with the saved ones. `__PWRD__`
    /// keeps a saved password, an empty value deletes the credential. Nothing is saved here.
    pub fn extract(&mut self, node: &mut Value) {
        let Some(obj) = node.as_object_mut() else { return };
        let new_creds = match obj.shift_remove("credentials") {
            Some(Value::Object(c)) => c,
            _ => return,
        };
        let id = obj.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        if is_unsafe_key(&id) {
            (self.warn)(&format!("Ignoring credentials for node with invalid id '{id}'"));
            return;
        }
        let node_type = obj.get("type").and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut saved = match self.cache.get(&id) {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };

        if is_subflow_type(&node_type) || !(self.is_node_type)(&node_type) {
            for (cred, value) in &new_creds {
                if value.as_str() == Some(UNCHANGED_PASSWORD) || is_unsafe_key(cred) {
                    continue;
                }
                if is_blank(value) {
                    saved.shift_remove(cred);
                    self.dirty = true;
                    continue;
                }
                if !same_json(saved.get(cred), value) {
                    saved.insert(cred.clone(), value.clone());
                    self.dirty = true;
                }
            }
            if is_subflow_type(&node_type) {
                let before = saved.len();
                saved.retain(|cred, _| new_creds.contains_key(cred));
                if saved.len() != before {
                    self.dirty = true;
                }
            }
        } else if node_type == "global-config" {
            let mut map = match saved.shift_remove("map") {
                Some(Value::Object(m)) => m,
                _ => Map::new(),
            };
            let new_map = new_creds.get("map").and_then(Value::as_object).cloned().unwrap_or_default();
            let truthy = |v: Option<&Value>| match v {
                None | Some(Value::Null) | Some(Value::Bool(false)) => false,
                Some(Value::String(s)) => !s.is_empty(),
                Some(Value::Number(n)) => n.as_f64() != Some(0.0),
                _ => true,
            };
            for key in map.keys().cloned().collect::<Vec<_>>() {
                if !truthy(new_map.get(&key)) {
                    map.shift_remove(&key);
                    map.shift_remove(&format!("has_{key}"));
                    self.dirty = true;
                }
            }
            for (key, value) in &new_map {
                if key.starts_with("has_") {
                    continue;
                }
                if !truthy(map.get(key)) || value.as_str() != Some(UNCHANGED_PASSWORD) {
                    map.insert(key.clone(), value.clone());
                    let has = format!("has_{key}");
                    map.insert(has.clone(), new_map.get(&has).cloned().unwrap_or(Value::Null));
                    self.dirty = true;
                }
            }
            saved.insert("map".into(), Value::Object(map));
        } else {
            let Some(definition) = self.definitions.get(&dashed(&node_type)) else {
                (self.warn)(&format!("Credential type '{node_type}' is not registered"));
                return;
            };
            for (cred, def) in definition {
                let Some(value) = new_creds.get(cred) else { continue };
                let password = def.get("type").and_then(Value::as_str) == Some("password");
                if password && value.as_str() == Some(UNCHANGED_PASSWORD) {
                    continue;
                }
                if is_blank(value) {
                    saved.shift_remove(cred);
                    self.dirty = true;
                    continue;
                }
                if !same_json(saved.get(cred), value) {
                    saved.insert(cred.clone(), value.clone());
                    self.dirty = true;
                }
            }
        }
        // Upstream keeps an empty entry for a node without credentials (node-red#6142).
        if saved.is_empty() {
            self.dirty |= self.cache.shift_remove(&id).is_some();
        } else {
            self.cache.insert(id, Value::Object(saved));
        }
    }

    /// The credentials must go to the storage again (a write failed).
    pub fn set_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// `disabled`, `system`, `user` or `project`.
    pub fn key_type(&self) -> &'static str {
        self.key_type
    }

    /// Upstream `setKey`: the key of the active project, or `None` for no encryption.
    pub fn set_key(&mut self, key: Option<&str>) {
        self.dirty = true;
        match key.filter(|k| !k.is_empty()) {
            Some(key) => {
                self.key = Some(sha256(key));
                self.encryption_enabled = Some(true);
                self.key_type = "project";
            }
            None => {
                self.key = None;
                self.encryption_enabled = Some(false);
                self.key_type = "disabled";
            }
        }
    }

    /// The content to write to the credentials file. Clears the dirty flag.
    pub fn export(&mut self) -> Result<Value, CredentialsError> {
        let mut result = Value::Object(self.cache.clone());
        if self.encryption_enabled == Some(true) {
            match (&self.encrypted, &self.key) {
                (Some(encrypted), _) if !self.dirty => result = encrypted.clone(),
                (_, Some(key)) => {
                    result = encrypt(key, &self.cache);
                    self.encrypted = Some(result.clone());
                }
                _ => {}
            }
        }
        self.dirty = false;
        if self.remove_default_key {
            self.settings.delete("_credentialSecret").map_err(CredentialsError::Settings)?;
            self.remove_default_key = false;
        }
        Ok(result)
    }
}

/// The settings of a running engine: `credentialSecret` from the configuration (a string, or
/// `false` for no encryption), and the generated `_credentialSecret`, kept in
/// `<home_dir>/.config.runtime.json` as Node-RED does. Without `home_dir` that key cannot be kept,
/// so the credentials stay unencrypted, as upstream does when its settings are not available.
pub struct RuntimeSettings {
    credential_secret: Option<Value>,
    settings: crate::runtime::settings::Settings,
}

impl RuntimeSettings {
    pub fn from_config(cfg: Option<&config::Config>) -> Self {
        let credential_secret = cfg.and_then(|cfg| cfg.get::<Value>("credentialSecret").ok());
        let settings = crate::runtime::settings::Settings::new(Map::new());
        if let Some(dir) = cfg.and_then(|cfg| cfg.get_string("home_dir").ok()) {
            let storage = Arc::new(crate::runtime::settings::LocalSettingsStorage::new(dir));
            if let Err(e) = settings.load(storage) {
                log::error!("{e}");
            }
        }
        RuntimeSettings { credential_secret, settings }
    }
}

impl CredentialSettings for RuntimeSettings {
    fn get(&self, key: &str) -> Result<Option<Value>, String> {
        if key == "credentialSecret" {
            return Ok(self.credential_secret.clone());
        }
        self.settings.get(key).map_err(|e| e.to_string())
    }

    fn set(&self, key: &str, value: Value) -> Result<(), String> {
        self.settings.set(key, value).map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.settings.delete(key).map_err(|e| e.to_string())
    }
}

/// Node-RED's credentials file of a flows file: `flows.json` gives `flows_cred.json`.
pub fn credentials_file_path(flows_path: &std::path::Path) -> std::path::PathBuf {
    let stem = flows_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match flows_path.extension() {
        Some(ext) => format!("{stem}_cred.{}", ext.to_string_lossy()),
        None => format!("{stem}_cred"),
    };
    flows_path.with_file_name(name)
}

impl Credentials {
    /// What `GET /credentials/:type/:id` returns: text values, and `has_<name>` for passwords.
    pub fn for_editor(&self, node_type: &str, id: &str) -> Value {
        let Some(Value::Object(creds)) = self.get(id) else {
            return Value::Object(Map::new());
        };
        let set = |v: Option<&Value>| v.is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
        let mut out = Map::new();
        if is_subflow_type(node_type) || node_type == "tab" || node_type == "group" {
            for (cred, value) in creds {
                out.insert(format!("has_{cred}"), Value::Bool(set(Some(value))));
            }
        } else if let Some(definition) = self.get_definition(node_type) {
            for (cred, def) in definition {
                if def.get("type").and_then(Value::as_str) == Some("password") {
                    out.insert(format!("has_{cred}"), Value::Bool(set(creds.get(cred))));
                } else {
                    let value = creds.get(cred).filter(|v| set(Some(v))).cloned();
                    out.insert(cred.clone(), value.unwrap_or_else(|| Value::String(String::new())));
                }
            }
        }
        Value::Object(out)
    }

    /// Deploy step: take the credentials out of the nodes (`clean`), then give each node its
    /// merged credentials back as `credentials`, for the node builders only. Returns the flows
    /// without credentials, which is what the flows file and `GET /flows` must hold.
    pub fn apply_to_flows(&mut self, flows: &mut Value) -> Value {
        let nodes = match flows {
            Value::Array(nodes) => nodes,
            Value::Object(o) => match o.get_mut("flows") {
                Some(Value::Array(nodes)) => nodes,
                _ => return flows.clone(),
            },
            _ => return flows.clone(),
        };
        self.clean(nodes);
        let stripped = Value::Array(nodes.clone());
        for node in nodes.iter_mut() {
            let id = node.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
            let node_type = node.get("type").and_then(Value::as_str).unwrap_or_default().to_owned();
            let creds = match self.get(&id) {
                Some(creds) => Some(creds.clone()),
                None => self.get_definition(&dashed(&node_type)).map(|_| Value::Object(Map::new())),
            };
            if let (Some(creds), Some(obj)) = (creds, node.as_object_mut()) {
                obj.insert("credentials".into(), creds);
            }
        }
        stripped
    }
}

/// Remove `credentials` from every node, for a flows file or a `GET /flows` answer.
pub fn strip_credentials(flows: &mut Value) {
    let nodes = match flows {
        Value::Array(nodes) => nodes,
        Value::Object(o) => match o.get_mut("flows") {
            Some(Value::Array(nodes)) => nodes,
            _ => return,
        },
        _ => return,
    };
    for node in nodes {
        if let Some(obj) = node.as_object_mut() {
            obj.shift_remove("credentials");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemSettings(Mutex<HashMap<String, Value>>);

    impl CredentialSettings for MemSettings {
        fn get(&self, key: &str) -> Result<Option<Value>, String> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: Value) -> Result<(), String> {
            self.0.lock().unwrap().insert(key.into(), value);
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn names_the_credentials_file_as_node_red() {
        let path = credentials_file_path(std::path::Path::new("/a/flows.json"));
        assert_eq!(path, std::path::PathBuf::from("/a/flows_cred.json"));
    }

    #[test]
    fn decrypts_node_red_data() {
        // From credentials_spec.js: {"node":{user1:"abc",password1:"123"}} with this key.
        let key = sha256("e3a36f47f005bf2aaa51ce3fc6fcaafd79da8d03f2b1a9281f8fb0a285e6255a");
        let data = serde_json::json!({"$":"5b89d8209b5158a3c313675561b1a5b5phN1gDBe81Zv98KqS/hVDmc9EKvaKqRIvcyXYvBlFNzzzJtvN7qfw06i"});
        assert_eq!(decrypt(&key, &data).unwrap(), serde_json::json!({"node":{"user1":"abc","password1":"123"}}));
    }

    #[test]
    fn round_trips_with_a_generated_key() {
        let settings = Arc::new(MemSettings::default());
        let mut store = Credentials::new(settings.clone());
        store.load(serde_json::json!({"n": {"user": "u"}})).unwrap();
        assert_eq!(settings.get("_credentialSecret").unwrap().unwrap().as_str().unwrap().len(), 64);
        let exported = store.export().unwrap();
        assert!(exported.get("$").is_some());
        let mut again = Credentials::new(settings);
        again.load(exported).unwrap();
        assert_eq!(again.get("n"), Some(&serde_json::json!({"user": "u"})));
    }
}
