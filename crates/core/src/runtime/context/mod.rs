use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

use async_trait::async_trait;
use dashmap::DashMap;
use nom::Parser;
use propex::PropexSegment;
use serde;

use crate::*;
use runtime::model::*;

mod localfs;
mod memory;
#[cfg(feature = "pymod")]
pub mod recording;

pub const GLOBAL_CONTEXT_NAME: &str = "global";
pub const DEFAULT_STORE_NAME: &str = "default";
pub const DEFAULT_STORE_NAME_ALIAS: &str = "_";

type StoreFactoryFn = fn(name: String, options: Option<&ContextStoreOptions>) -> crate::Result<Box<dyn ContextStore>>;

#[derive(Debug, Clone, Copy)]
pub struct ProviderMetadata {
    pub type_: &'static str,
    pub factory: StoreFactoryFn,
}

inventory::collect!(ProviderMetadata);

/// The `runtime.context` table, Node-RED `contextStorage`.
///
/// `default` names the default store. Without it, a store named `default` is the default, else
/// the only store. A store named `_` is ignored: the name is reserved, as in Node-RED.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ContextStorageSettings {
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub stores: indexmap::IndexMap<String, ContextStoreOptions>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ContextStoreOptions {
    /// The registered `ProviderMetadata::type_` of the store to construct.
    pub provider: String,

    /// Every other key of the store's configuration table, handed to the provider's factory.
    ///
    /// [`ContextManagerBuilder::with_config`] adds a `settings` entry holding the runtime's
    /// top-level settings (`{"userDir": <home dir>}`), which is what Node-RED copies into every
    /// store's config before constructing it.
    #[serde(flatten, default)]
    pub options: HashMap<String, config::Value>,
}

impl ContextStoreOptions {
    /// Name the provider and its options directly, as the Python bridge and the tests do,
    /// instead of reading them out of the configuration files.
    ///
    /// `options` is a plain JSON object; `null` means "no options at all".
    pub fn from_json_options(provider: &str, options: serde_json::Value) -> crate::Result<Self> {
        let options = match options {
            serde_json::Value::Null => config::Map::default(),
            serde_json::Value::Object(object) => object
                .into_iter()
                .map(|(key, value)| {
                    let value = serde::Deserialize::deserialize(value)
                        .map_err(|e| anyhow::anyhow!("Invalid option '{key}': {e}"))?;
                    Ok((key, value))
                })
                .collect::<crate::Result<config::Map<String, config::Value>>>()?,
            other => {
                return Err(PnexFlowError::BadArgument("options"))
                    .with_context(|| format!("The store options must be an object, but got: {other}"));
            }
        };
        Ok(Self { provider: provider.to_owned(), options: options.into_iter().collect() })
    }

    /// Deserialise the provider-specific options that follow `provider` into a typed struct.
    ///
    /// The options arrive as one `config::Value` per key because they come from a flat TOML
    /// table, so they are re-assembled into a table first to let the provider's own `serde`
    /// type pick out the keys it knows.
    pub fn deserialize_options<T: serde::de::DeserializeOwned>(&self) -> crate::Result<T> {
        let table: config::Map<String, config::Value> = self.options.clone().into_iter().collect();
        let value = config::Value::new(None, config::ValueKind::Table(table));
        value.try_deserialize::<T>().map_err(|e| anyhow::anyhow!("{e}"))
    }
}

/// Build one context store from a provider name and its options.
///
/// This is the entry point the compiler's `inventory` registry is resolved through, exposed so
/// that the Python bridge can construct a store without a whole engine around it.
pub fn create_context_store(name: &str, options: &ContextStoreOptions) -> crate::Result<Box<dyn ContextStore>> {
    let metadata = inventory::iter::<ProviderMetadata>
        .into_iter()
        .find(|x| x.type_ == options.provider)
        .ok_or(PnexFlowError::Configuration)
        .with_context(|| format!("Unknown context store provider: '{}'", options.provider))?;
    (metadata.factory)(name.to_owned(), Some(options))
}

#[derive(Debug, Clone, Copy)]
pub struct ContextKey<'a> {
    pub store: Option<&'a str>,
    pub key: &'a str,
}

/// The API trait for a context storage plug-in
#[async_trait]
pub trait ContextStore: Send + Sync {
    async fn name(&self) -> &str;

    async fn open(&self) -> Result<()>;
    async fn close(&self) -> Result<()>;

    async fn get_one(&self, scope: &str, path: &[PropexSegment]) -> Result<Variant>;
    async fn get_many(&self, scope: &str, keys: &[&str]) -> Result<Vec<Variant>>;
    async fn get_keys(&self, scope: &str) -> Result<Vec<String>>;

    async fn set_one(&self, scope: &str, path: &[PropexSegment], value: Variant) -> Result<()>;
    async fn set_many(&self, scope: &str, pairs: Vec<(String, Variant)>) -> Result<()>;

    async fn remove_one(&self, scope: &str, path: &[PropexSegment]) -> Result<Variant>;

    async fn delete(&self, scope: &str) -> Result<()>;
    async fn clean(&self, active_nodes: &[ElementId]) -> Result<()>;

    /// A store that gives only asynchronous access: a `get` or `keys` without callback throws.
    fn async_only(&self) -> bool {
        false
    }
}

/// A context instance, allowed to bind to a flows element
#[derive(Debug, Clone)]
pub struct Context {
    inner: Arc<InnerContext>,
}

#[derive(Debug, Clone)]
pub struct WeakContext {
    inner: Weak<InnerContext>,
}

impl WeakContext {
    pub fn upgrade(&self) -> Option<Context> {
        Weak::upgrade(&self.inner).map(|x| Context { inner: x })
    }
}

#[derive(Debug)]
struct InnerContext {
    /// What `$parent` names: the context of the parent flow of a flow context. `None` for a node,
    /// the global context and a flow at the top level (Node-RED's root context).
    parent: Option<WeakContext>,
    scope: String,
    manager: Weak<ContextManager>,
}

pub type ContextStoreHandle = Arc<dyn ContextStore>;

pub struct ContextManager {
    default_store: ContextStoreHandle,
    default_name: String,
    stores: indexmap::IndexMap<String, ContextStoreHandle>,
    /// `contextStorage` was set: Node-RED then never deletes a node or flow context.
    has_configured_store: bool,
    /// `functionGlobalContext`: what the global context reads when its store has no value.
    seed: Option<Variant>,
    export_global_context_keys: bool,
    unknown_stores: std::sync::Mutex<HashSet<String>>,
    contexts: DashMap<String, Context>,
}

pub struct ContextManagerBuilder {
    stores: indexmap::IndexMap<String, ContextStoreHandle>,
    default_store: String,
    has_configured_store: bool,
    seed: Option<Variant>,
    export_global_context_keys: bool,
}

fn invalid_key() -> anyhow::Error {
    PnexFlowError::InvalidOperation("Invalid context key".to_owned()).into()
}

fn is_missing(err: &anyhow::Error) -> bool {
    matches!(err.downcast_ref::<PnexFlowError>(), Some(PnexFlowError::OutOfRange))
}

/// `values` for each key of a multiple `set`, as Node-RED `memory.js`: a missing value is `null`,
/// a `None` (JavaScript `undefined`) deletes the key.
fn value_for(values: &[Option<Variant>], index: usize) -> Option<Variant> {
    match values.get(index) {
        Some(value) => value.clone(),
        None => Some(Variant::Null),
    }
}

impl Context {
    pub fn downgrade(&self) -> WeakContext {
        WeakContext { inner: Arc::downgrade(&self.inner) }
    }

    pub fn manager(&self) -> Option<Arc<ContextManager>> {
        self.inner.manager.upgrade()
    }

    /// The scope of this context in the stores: `global`, a flow id, or `<node id>:<flow id>`.
    pub fn scope(&self) -> &str {
        &self.inner.scope
    }

    /// The context that `$parent` names: the context of the parent flow, for a flow context.
    pub fn parent(&self) -> Option<Context> {
        self.inner.parent.as_ref().and_then(WeakContext::upgrade)
    }

    /// `functionGlobalContext`, for the global context only.
    pub fn seed(&self) -> Option<Variant> {
        if self.is_global() { self.inner.manager.upgrade().and_then(|m| m.seed.clone()) } else { None }
    }

    fn is_global(&self) -> bool {
        self.inner.scope == GLOBAL_CONTEXT_NAME
    }

    fn manager_or_err(&self) -> Result<Arc<ContextManager>> {
        self.inner.manager.upgrade().ok_or_else(|| PnexFlowError::InvalidOperation("No context manager".into()).into())
    }

    /// Node-RED `followParentContext`: `Some` when the key names a parent context. The context is
    /// `None` and the key empty when there is no value to read or write.
    fn follow_parent<'a>(&self, key: &'a str) -> Option<(Option<Context>, &'a str)> {
        if key == "$parent" {
            return Some((None, ""));
        }
        let mut rest = key.strip_prefix("$parent.")?;
        let mut ctx = self.parent();
        while let (Some(current), Some(next)) = (&ctx, rest.strip_prefix("$parent.")) {
            ctx = current.parent();
            rest = next;
        }
        if rest == "$parent" { Some((None, "")) } else { Some((ctx, rest)) }
    }

    /// The value of one key, as Node-RED `context.get(key, store)`. `None` is `undefined`.
    pub async fn get_value(
        &self,
        key: &str,
        store: Option<&str>,
        eval_env: &[PropexEnv<'_>],
    ) -> Result<Option<Variant>> {
        if key.is_empty() {
            return Err(invalid_key());
        }
        let parsed = evaluate_key(key)?;
        let store = store.filter(|s| !s.is_empty()).or(parsed.store);
        match self.follow_parent(parsed.key) {
            Some((Some(ctx), key)) => ctx.lookup(key, store, eval_env).await,
            Some((None, _)) => Ok(None),
            None => self.lookup(parsed.key, store, eval_env).await,
        }
    }

    /// The values of several keys, as Node-RED `context.get([keys], store)`.
    pub async fn get_values(&self, keys: &[String], store: Option<&str>) -> Result<Vec<Option<Variant>>> {
        if keys.is_empty() || keys.iter().any(String::is_empty) {
            return Err(invalid_key());
        }
        let mut values = Vec::with_capacity(keys.len());
        for key in keys {
            values.push(self.lookup(key, store, &[]).await?);
        }
        Ok(values)
    }

    async fn lookup(&self, key: &str, store: Option<&str>, eval_env: &[PropexEnv<'_>]) -> Result<Option<Variant>> {
        let manager = self.manager_or_err()?;
        let handle = manager.store_for(store, &self.inner.scope);
        let mut path = propex::parse(key)?;
        expand_propex_segments(&mut path, eval_env)?;
        let value = match handle.get_one(&self.inner.scope, &path).await {
            Ok(value) => Some(value),
            Err(err) if is_missing(&err) => None,
            Err(err) => return Err(err),
        };
        // The global context reads `functionGlobalContext` when its store has no value.
        if value.is_none()
            && self.is_global()
            && let Some(seed) = &manager.seed
            // A flow that wrote `foo` replaced it: `foo.old` must not come back (node-red#4106).
            && (path.len() < 2
                || handle.get_one(&self.inner.scope, &path[..1]).await.as_ref().is_err_and(is_missing))
        {
            return Ok(seed.get_segs(&path).cloned());
        }
        Ok(value)
    }

    /// Set (or, with `None`, delete) one key, as Node-RED `context.set(key, value, store)`.
    pub async fn set_value(
        &self,
        key: &str,
        value: Option<Variant>,
        store: Option<&str>,
        eval_env: &[PropexEnv<'_>],
    ) -> Result<()> {
        if key.is_empty() {
            return Err(invalid_key());
        }
        let parsed = evaluate_key(key)?;
        let store = store.filter(|s| !s.is_empty()).or(parsed.store);
        match self.follow_parent(parsed.key) {
            Some((Some(ctx), key)) => ctx.store_value(key, value, store, eval_env).await,
            Some((None, _)) => Ok(()),
            None => self.store_value(parsed.key, value, store, eval_env).await,
        }
    }

    /// Set several keys, as Node-RED `context.set([keys], [values], store)`.
    pub async fn set_values(&self, keys: &[String], values: &[Option<Variant>], store: Option<&str>) -> Result<()> {
        if keys.is_empty() || keys.iter().any(String::is_empty) {
            return Err(invalid_key());
        }
        for (index, key) in keys.iter().enumerate() {
            self.store_value(key, value_for(values, index), store, &[]).await?;
        }
        Ok(())
    }

    async fn store_value(
        &self,
        key: &str,
        value: Option<Variant>,
        store: Option<&str>,
        eval_env: &[PropexEnv<'_>],
    ) -> Result<()> {
        let manager = self.manager_or_err()?;
        let handle = manager.store_for(store, &self.inner.scope);
        let mut path = propex::parse(key)?;
        expand_propex_segments(&mut path, eval_env)?;
        match value {
            Some(value) => handle.set_one(&self.inner.scope, &path, value).await,
            None => match handle.remove_one(&self.inner.scope, &path).await {
                Err(err) if !is_missing(&err) => Err(err),
                _ => Ok(()),
            },
        }
    }

    /// The store of `key` (or of `store`, which wins) gives only asynchronous access.
    pub fn async_only(&self, key: Option<&str>, store: Option<&str>) -> bool {
        let key_store = key.and_then(|key| evaluate_key(key).ok()).and_then(|parsed| parsed.store);
        let store = store.filter(|s| !s.is_empty()).or(key_store);
        self.manager_or_err().is_ok_and(|manager| manager.store_for(store, &self.inner.scope).async_only())
    }

    /// The keys of this context, as Node-RED `context.keys(store)`. The global context lists the
    /// `functionGlobalContext` keys first, unless `exportGlobalContextKeys` is `false`.
    pub async fn keys_of(&self, store: Option<&str>) -> Result<Vec<String>> {
        let manager = self.manager_or_err()?;
        let keys = manager.store_for(store, &self.inner.scope).get_keys(&self.inner.scope).await?;
        match (&manager.seed, self.is_global() && manager.export_global_context_keys) {
            (Some(seed), true) => {
                let mut all: Vec<String> = seed.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
                for key in keys {
                    if !all.contains(&key) {
                        all.push(key);
                    }
                }
                Ok(all)
            }
            _ => Ok(keys),
        }
    }

    pub async fn get_one(&self, storage: Option<&str>, key: &str, eval_env: &[PropexEnv<'_>]) -> Option<Variant> {
        self.get_value(key, storage, eval_env).await.ok().flatten()
    }

    pub async fn keys(&self, store: Option<&str>) -> Option<Vec<String>> {
        self.keys_of(store).await.ok()
    }

    pub async fn set_one(
        &self,
        storage: Option<&str>,
        key: &str,
        value: Option<Variant>,
        eval_env: &[PropexEnv<'_>],
    ) -> Result<()> {
        self.set_value(key, value, storage, eval_env).await
    }
}

impl Default for ContextManager {
    fn default() -> Self {
        let x = inventory::iter::<ProviderMetadata>;
        let memory_metadata = x.into_iter().find(|x| x.type_ == "memory").unwrap();
        let memory_store =
            (memory_metadata.factory)("memory".into(), None).expect("Create memory storage cannot go wrong.");
        let mut stores: indexmap::IndexMap<std::string::String, ContextStoreHandle> =
            indexmap::IndexMap::with_capacity(1);
        stores.insert("memory".to_owned(), Arc::from(memory_store));
        Self {
            default_store: stores["memory"].clone(),
            default_name: "memory".to_owned(),
            has_configured_store: false,
            seed: None,
            export_global_context_keys: true,
            unknown_stores: Default::default(),
            contexts: DashMap::new(),
            stores,
        }
    }
}

impl Default for ContextManagerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextManagerBuilder {
    pub fn new() -> Self {
        let stores = indexmap::IndexMap::with_capacity(inventory::iter::<ProviderMetadata>.into_iter().count());
        Self {
            stores,
            default_store: "memory".into(),
            has_configured_store: false,
            seed: None,
            export_global_context_keys: true,
        }
    }

    pub fn load_default(&mut self) -> &mut Self {
        let memory_metadata = inventory::iter::<ProviderMetadata>.into_iter().find(|x| x.type_ == "memory").unwrap();
        let memory_store =
            (memory_metadata.factory)("memory".into(), None).expect("Create memory storage cannot go wrong.");
        self.stores.clear();
        self.stores.insert("memory".to_owned(), Arc::from(memory_store));
        self.default_store = "memory".to_owned();
        self.has_configured_store = false;
        self
    }

    /// Read `runtime.context` (Node-RED `contextStorage`), `functionGlobalContext` and
    /// `exportGlobalContextKeys`, with the checks of Node-RED's context `load()`.
    pub fn with_config(&mut self, config: &config::Config) -> crate::Result<&mut Self> {
        use anyhow::Context;
        self.seed = match config.get::<serde_json::Value>("functionGlobalContext") {
            Ok(value) => Some(<Variant as serde::Deserialize>::deserialize(value)?),
            Err(config::ConfigError::NotFound(_)) => None,
            Err(e) => return Err(e.into()),
        };
        self.export_global_context_keys = match config.get_bool("exportGlobalContextKeys") {
            Ok(value) => value,
            Err(config::ConfigError::NotFound(_)) => true,
            Err(e) => return Err(e.into()),
        };
        let mut settings: ContextStorageSettings = match config.get("runtime.context") {
            Ok(settings) => settings,
            Err(config::ConfigError::NotFound(_)) => {
                self.load_default();
                return Ok(self);
            }
            Err(e) => return Err(e).context("Invalid context storage settings"),
        };
        // "_" is a reserved name: Node-RED does not allow it to be overridden.
        settings.stores.shift_remove(DEFAULT_STORE_NAME_ALIAS);
        if let Some(name) = settings.stores.keys().find(|n| !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            return Err(PnexFlowError::Configuration).with_context(|| format!("Invalid context store name: '{name}'"));
        }
        let default = match settings.default.clone() {
            Some(default) if settings.stores.contains_key(&default) => default,
            Some(default) => {
                return Err(PnexFlowError::Configuration)
                    .with_context(|| format!("Invalid default context store: '{default}'"));
            }
            None if settings.stores.contains_key(DEFAULT_STORE_NAME) => DEFAULT_STORE_NAME.to_owned(),
            // Node-RED: without a `default` store, the first store of `contextStorage`.
            None if !settings.stores.is_empty() => settings.stores.keys().next().cloned().unwrap_or_default(),
            None => {
                self.load_default();
                self.has_configured_store = true;
                return Ok(self);
            }
        };

        // Node-RED's context loader copies the top-level `userDir` setting into every store's
        // config before constructing it; a store that has no directory of its own (`localfilesystem`
        // without `dir`) resolves its storage under it.
        match config.get_string("home_dir") {
            Ok(home_dir) => {
                let user_dir = config::Value::new(None, config::ValueKind::String(home_dir));
                for store_options in settings.stores.values_mut() {
                    store_options.options.entry("settings".to_owned()).or_insert_with(|| {
                        config::Value::new(
                            None,
                            config::ValueKind::Table(config::Map::from([("userDir".to_owned(), user_dir.clone())])),
                        )
                    });
                }
            }
            Err(config::ConfigError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }

        self.stores.clear();
        for (store_name, store_options) in settings.stores.iter() {
            log::debug!(
                "[CONTEXT_MANAGER_BUILDER] Initializing context store: name='{}', provider='{}' ...",
                store_name,
                store_options.provider
            );
            let store = create_context_store(store_name, store_options).with_context(|| {
                format!("Cannot initialize the context store '{store_name}' of {}", store_options.provider)
            })?;
            self.stores.insert(store_name.clone(), Arc::from(store));
        }

        self.default_store = default;
        self.has_configured_store = true;
        Ok(self)
    }

    pub fn default_store(&mut self, default: String) -> &mut Self {
        self.default_store = default;
        self
    }

    pub fn build(&self) -> crate::Result<Arc<ContextManager>> {
        let default_store = self
            .stores
            .get(&self.default_store)
            .ok_or(PnexFlowError::Configuration)
            .with_context(|| format!("Cannot found the default context store '{}'", self.default_store))?
            .clone();
        let cm = ContextManager {
            default_store,
            default_name: self.default_store.clone(),
            stores: self.stores.clone(),
            has_configured_store: self.has_configured_store,
            seed: self.seed.clone(),
            export_global_context_keys: self.export_global_context_keys,
            unknown_stores: Default::default(),
            contexts: DashMap::new(),
        };
        Ok(Arc::new(cm))
    }
}

impl ContextManager {
    /// A node or flow context. `parent` is what `$parent` names: the context of the parent flow,
    /// for the flow of a subflow instance.
    pub fn new_context(self: &Arc<Self>, parent: Option<&Context>, scope: String) -> Context {
        let inner = InnerContext {
            parent: parent.map(Context::downgrade),
            manager: Arc::downgrade(self),
            scope: scope.clone(),
        };
        let c = Context { inner: Arc::new(inner) };
        self.contexts.insert(scope, c.clone());
        c
    }

    pub fn new_global_context(self: &Arc<Self>) -> Context {
        let inner =
            InnerContext { parent: None, manager: Arc::downgrade(self), scope: GLOBAL_CONTEXT_NAME.to_string() };
        let c = Context { inner: Arc::new(inner) };
        self.contexts.insert(GLOBAL_CONTEXT_NAME.to_string(), c.clone());
        c
    }

    /// A context made before, by its scope.
    pub fn get_context(&self, scope: &str) -> Option<Context> {
        self.contexts.get(scope).map(|c| c.value().clone())
    }

    /// Node-RED `getContextStorage`: an unknown store name is the default store, with a warning
    /// the first time.
    pub fn store_or_default(&self, name: Option<&str>) -> &ContextStoreHandle {
        self.store_for(name, GLOBAL_CONTEXT_NAME)
    }

    /// `scope` has the id of the node or of the flow that reads the store (node-red#3490).
    fn store_for(&self, name: Option<&str>, scope: &str) -> &ContextStoreHandle {
        match name {
            None | Some("") | Some(DEFAULT_STORE_NAME_ALIAS) => &self.default_store,
            Some(name) => self.stores.get(name).unwrap_or_else(|| {
                if name != self.default_name
                    && name != DEFAULT_STORE_NAME
                    && self.unknown_stores.lock().expect("unknown stores lock").insert(name.to_owned())
                {
                    log::warn!(
                        "Unknown context store '{name}' specified in the context '{scope}'. Using default store."
                    );
                }
                &self.default_store
            }),
        }
    }

    /// Node-RED `listStores`: the name of the default store and the names of all stores.
    pub fn list_stores(&self) -> (String, Vec<String>) {
        // The order of `contextStorage`, as Node-RED.
        (self.default_name.clone(), self.stores.keys().cloned().collect())
    }

    /// Node-RED `deleteContext`: the global context is deleted from every store. A node or flow
    /// context is deleted only when no context storage is configured.
    pub async fn delete_context(&self, scope: &str) -> crate::Result<()> {
        if scope == GLOBAL_CONTEXT_NAME {
            for store in self.stores.values() {
                store.delete(GLOBAL_CONTEXT_NAME).await?;
            }
            Ok(())
        } else if !self.has_configured_store {
            self.contexts.remove(scope);
            self.default_store.delete(scope).await
        } else {
            Ok(())
        }
    }

    /// Node-RED `clear`: delete every node and flow context, then the global context.
    pub async fn clear(&self) -> crate::Result<()> {
        self.clean_all(&[]).await?;
        self.delete_context(GLOBAL_CONTEXT_NAME).await
    }

    /// Open every configured store, the way Node-RED's context loader does on startup.
    ///
    /// A store that persists its scopes (`localfilesystem`) loads them here, so this has to
    /// happen before any flow runs and after the configured stores are known.
    pub async fn open_all(&self) -> crate::Result<()> {
        for (name, store) in self.stores.iter() {
            store.open().await.with_context(|| format!("Cannot open the context store '{name}'"))?;
        }
        Ok(())
    }

    /// Close every configured store, flushing whatever the persistent ones still hold.
    pub async fn close_all(&self) -> crate::Result<()> {
        let mut result = Ok(());
        for (name, store) in self.stores.iter() {
            let closed = store.close().await.with_context(|| format!("Cannot close the context store '{name}'"));
            result = result.and(closed);
        }
        result
    }

    /// Drop the scopes that no longer belong to a deployed node or flow.
    pub async fn clean_all(&self, active_nodes: &[ElementId]) -> crate::Result<()> {
        let active: HashSet<String> = active_nodes.iter().map(ElementId::to_string).collect();
        self.contexts.retain(|scope, _| {
            scope == GLOBAL_CONTEXT_NAME || active.contains(scope.split(':').next().unwrap_or(scope))
        });
        for (name, store) in self.stores.iter() {
            store.clean(active_nodes).await.with_context(|| format!("Cannot clean the context store '{name}'"))?;
        }
        Ok(())
    }
}

fn parse_store_expr(input: &str) -> nom::IResult<&str, &str, nom::error::Error<&str>> {
    use crate::text::nom_parsers::*;
    use nom::{
        bytes::complete::tag,
        character::complete::{char, multispace0},
        sequence::delimited,
    };

    let (input, _) = tag("#:").parse(input)?;
    let (input, store) =
        delimited(char('('), delimited(multispace0, identifier, multispace0), char(')')).parse(input)?;
    let (input, _) = tag("::").parse(input)?;
    Ok((input, store))
}

fn context_store_parser(input: &str) -> nom::IResult<&str, ContextKey<'_>, nom::error::Error<&str>> {
    // use crate::text::nom_parsers::*;
    use nom::combinator::{opt, rest};

    let (input, store) = opt(parse_store_expr).parse(input)?;
    let (input, key) = rest(input)?;

    Ok((input, ContextKey { store, key }))
}

/// Parses a context property string, as generated by the TypedInput, to extract
/// the store name if present.
///
/// # Examples
/// For example, `#:(file)::foo.bar` results in ` ContextKey { store: Some("file"), key: "foo.bar" }`.
/// ```
/// use pnex_flow_core::runtime::context::evaluate_key;
///
/// let res = evaluate_key("#:(file)::foo.bar").unwrap();
/// assert_eq!(Some("file"), res.store);
/// assert_eq!("foo.bar", res.key);
/// ```
pub fn evaluate_key(key: &str) -> crate::Result<ContextKey<'_>> {
    match context_store_parser(key) {
        Ok(res) => Ok(res.1),
        Err(e) => Err(PnexFlowError::BadArgument("key")).with_context(|| format!("Can not parse the key: '{e}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_context_store() {
        let res = evaluate_key("#:(file1)::foo.bar").unwrap();
        assert_eq!(Some("file1"), res.store);
        assert_eq!("foo.bar", res.key);

        let res = evaluate_key("#:(memory1)::payload").unwrap();
        assert_eq!(Some("memory1"), res.store);
        assert_eq!("payload", res.key);

        let res = evaluate_key("foo.bar").unwrap();
        assert_eq!(None, res.store);
        assert_eq!("foo.bar", res.key);
    }

    #[tokio::test]
    async fn test_context_manager_can_load_default_config() {
        let ctxman = ContextManagerBuilder::new().load_default().build().unwrap();
        let global = ctxman.new_global_context();
        global.set_one(None, "foo", Some(Variant::from("bar")), &[]).await.unwrap();

        let foo = global.get_one(None, "foo", &[]).await.unwrap();
        assert_eq!(foo, "bar".into());
    }

    #[test]
    fn stores_keep_the_order_of_the_settings_and_the_first_is_default() {
        let toml = "[runtime.context.stores.zeta]\nprovider = \"memory\"\n[runtime.context.stores.alpha]\nprovider = \"memory\"\n";
        let cfg = config::Config::builder()
            .add_source(config::File::from_str(toml, config::FileFormat::Toml))
            .build()
            .unwrap();
        let manager = ContextManagerBuilder::new().with_config(&cfg).unwrap().build().unwrap();
        assert_eq!(manager.list_stores(), ("zeta".to_owned(), vec!["zeta".to_owned(), "alpha".to_owned()]));
    }
}
