use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use propex::PropexSegment;
use tokio::sync::RwLock;

use super::{ElementId, GLOBAL_CONTEXT_NAME, PnexFlowError, Variant};
use crate::Result;
use crate::runtime::context::*;

inventory::submit! {
    ProviderMetadata { type_: "memory", factory: MemoryContextStore::build }
}

/// Most bytes one store may hold, about. Node-RED has no limit, but a function node can write
/// any amount of data here, outside the QuickJS heap limit, and fill the engine's memory.
pub const CONTEXT_STORE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct MemoryContextStore {
    name: String,
    scopes: RwLock<HashMap<String, Variant>>,
    /// Bytes held under each top-level key. Changed only while `scopes` is write-locked.
    usage: std::sync::Mutex<Usage>,
}

#[derive(Default)]
struct Usage {
    per_key: HashMap<String, HashMap<String, usize>>,
    total: usize,
}

impl Usage {
    fn get(&self, scope: &str, key: &str) -> usize {
        self.per_key.get(scope).and_then(|keys| keys.get(key)).copied().unwrap_or(0)
    }

    /// Record the bytes now held under `key`, read from the scope itself.
    fn measure(&mut self, scope: &str, key: &str, scope_map: Option<&Variant>) {
        let bytes = scope_map.and_then(|m| m.as_object()).and_then(|m| m.get(key)).map_or(0, approx_bytes);
        // Most of the writes are to a known key: no new text for them.
        if bytes != 0
            && let Some(slot) = self.per_key.get_mut(scope).and_then(|keys| keys.get_mut(key))
        {
            self.total = self.total - *slot + bytes;
            *slot = bytes;
            return;
        }
        let keys = self.per_key.entry(scope.to_owned()).or_default();
        let old = if bytes == 0 { keys.remove(key) } else { keys.insert(key.to_owned(), bytes) };
        self.total = self.total - old.unwrap_or(0) + bytes;
    }

    fn forget_scope(&mut self, scope: &str) {
        if let Some(keys) = self.per_key.remove(scope) {
            self.total -= keys.values().sum::<usize>();
        }
    }

    fn check(&self, projected: usize) -> Result<()> {
        if projected > CONTEXT_STORE_BUDGET_BYTES {
            return Err(PnexFlowError::InvalidOperation(format!(
                "Context store is full: the write would hold about {projected} bytes, over the {CONTEXT_STORE_BUDGET_BYTES} byte budget"
            ))
            .into());
        }
        Ok(())
    }
}

/// About how many bytes a value takes in memory: its slot plus what its strings and children hold.
fn approx_bytes(value: &Variant) -> usize {
    std::mem::size_of::<Variant>()
        + match value {
            Variant::String(s) => s.len(),
            Variant::Bytes(b) => b.len(),
            Variant::Regexp(r) => r.as_str().len(),
            Variant::Array(items) => items.iter().map(approx_bytes).sum(),
            Variant::Object(map) => map.iter().map(|(k, v)| k.len() + approx_bytes(v)).sum(),
            Variant::Error(e) => e.name.len() + e.message.len() + e.stack.as_ref().map_or(0, String::len),
            Variant::Null | Variant::Number(_) | Variant::NonFinite(_) | Variant::Bool(_) | Variant::Date(_) => 0,
        }
}

/// The top-level key a path writes under.
fn top_key(path: &[PropexSegment]) -> Result<String> {
    match path.first() {
        Some(PropexSegment::Property(key)) => Ok(key.to_string()),
        Some(PropexSegment::Index(index)) => Ok(index.to_string()),
        _ => Err(PnexFlowError::BadArgument("path").into()),
    }
}

impl MemoryContextStore {
    fn build(name: String, _options: Option<&ContextStoreOptions>) -> crate::Result<Box<dyn ContextStore>> {
        Ok(Box::new(Self::create(name)))
    }

    /// Create the store directly, for callers that need the concrete type.
    ///
    /// The local file-system store uses a memory store as its cache, exactly like Node-RED's
    /// `localfilesystem.js` does, and so needs to reach past the `dyn ContextStore` handle.
    pub(super) fn create(name: String) -> Self {
        MemoryContextStore { name, scopes: RwLock::new(HashMap::new()), usage: Default::default() }
    }

    /// Snapshot every scope, used to write the cache back to disk.
    pub(super) async fn export(&self) -> HashMap<String, Variant> {
        self.scopes.read().await.clone()
    }

    /// Replace the whole scope with `values`, used when loading a scope from disk.
    ///
    /// Unlike [`ContextStore::set_one`] this does not interpret the keys as property paths, so
    /// a stored key that happens to contain a `.` survives the round trip.
    ///
    /// Data already on disk is counted but never refused, so a later write may be.
    pub(super) async fn import_scope(&self, scope: &str, values: VariantObjectMap) {
        let mut scopes = self.scopes.write().await;
        let mut usage = self.usage.lock().expect("usage lock");
        usage.forget_scope(scope);
        let keys: Vec<String> = values.keys().cloned().collect();
        let scope_map = Variant::Object(values);
        for key in keys {
            usage.measure(scope, &key, Some(&scope_map));
        }
        scopes.insert(scope.to_string(), scope_map);
    }
}

#[async_trait]
impl ContextStore for MemoryContextStore {
    async fn name(&self) -> &str {
        &self.name
    }

    async fn open(&self) -> Result<()> {
        // No-op for in-memory store
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        // No-op for in-memory store
        Ok(())
    }

    async fn get_one(&self, scope: &str, path: &[PropexSegment]) -> Result<Variant> {
        let scopes = self.scopes.read().await;
        if let Some(scope_map) = scopes.get(scope)
            && let Some(value) = scope_map.get_segs(path)
        {
            return Ok(value.clone());
        }
        Err(PnexFlowError::OutOfRange.into())
    }

    async fn get_many(&self, scope: &str, keys: &[&str]) -> Result<Vec<Variant>> {
        // Parse every key first: like Node-RED's `_getOne`, a bad key fails the whole read.
        let paths = keys.iter().map(|key| propex::parse(key)).collect::<std::result::Result<Vec<_>, _>>()?;
        let scopes = self.scopes.read().await;
        let scope_map = scopes.get(scope);
        // An unset key reads as `undefined`, a JSON null here, and keeps its place in the list.
        Ok(paths
            .iter()
            .map(|path| scope_map.and_then(|m| m.get_segs(path)).cloned().unwrap_or(Variant::Null))
            .collect())
    }

    async fn get_keys(&self, scope: &str) -> Result<Vec<String>> {
        let scopes = self.scopes.read().await;
        // Node-RED answers an unknown scope with an empty list, not an error.
        let Some(map) = scopes.get(scope).and_then(Variant::as_object) else {
            return Ok(Vec::new());
        };
        let keys = map.keys().cloned();
        if scope == GLOBAL_CONTEXT_NAME {
            // `memory.js` hides these names in the global scope: they are the context API itself.
            Ok(keys.filter(|k| !matches!(k.as_str(), "set" | "get" | "keys")).collect())
        } else {
            Ok(keys.collect())
        }
    }

    async fn set_one(&self, scope: &str, path: &[PropexSegment], value: Variant) -> Result<()> {
        let key = top_key(path)?;
        let mut scopes = self.scopes.write().await;
        let mut usage = self.usage.lock().expect("usage lock");
        // A whole key is replaced; a deeper write can at most add the new value to it.
        let freed = if path.len() == 1 { usage.get(scope, &key) } else { 0 };
        usage.check(usage.total - freed + approx_bytes(&value))?;

        if !scopes.contains_key(scope) {
            scopes.insert(scope.to_owned(), Variant::empty_object());
        }
        let scope_map = scopes.get_mut(scope).expect("the scope is there");
        let result = scope_map.set_segs_property(path, value, true);
        usage.measure(scope, &key, Some(scope_map));
        result
    }

    async fn set_many(&self, scope: &str, pairs: Vec<(String, Variant)>) -> Result<()> {
        let mut scopes = self.scopes.write().await;
        let mut usage = self.usage.lock().expect("usage lock");
        let freed: usize = pairs.iter().map(|(key, _)| usage.get(scope, key)).sum();
        let added: usize = pairs.iter().map(|(_, value)| approx_bytes(value)).sum();
        usage.check(usage.total.saturating_sub(freed) + added)?;

        let scope_map = scopes.entry(scope.to_string()).or_insert_with(Variant::empty_object);
        for (key, value) in pairs {
            let _ = scope_map.as_object_mut().unwrap().insert(key.clone(), value);
            usage.measure(scope, &key, Some(scope_map));
        }
        Ok(())
    }

    async fn remove_one(&self, scope: &str, path: &[PropexSegment]) -> Result<Variant> {
        let mut scopes = self.scopes.write().await;
        if let Some(scope_map) = scopes.get_mut(scope) {
            if let Some(value) = scope_map.as_object_mut().and_then(|m| m.remove_segs_property(path)) {
                if let Ok(key) = top_key(path) {
                    self.usage.lock().expect("usage lock").measure(scope, &key, Some(scope_map));
                }
                return Ok(value);
            } else {
                return Err(PnexFlowError::OutOfRange.into());
            }
        }
        Err(PnexFlowError::OutOfRange.into())
    }

    async fn delete(&self, scope: &str) -> Result<()> {
        let mut scopes = self.scopes.write().await;
        scopes.remove(scope);
        self.usage.lock().expect("usage lock").forget_scope(scope);
        Ok(())
    }

    /// Drop every scope that no longer belongs to an active node or flow.
    ///
    /// Mirrors Node-RED's `memory.js`: `global` is never cleaned, and a scope is kept only when
    /// the part before the `:` (the node id of a local scope, or the flow id of a flow scope)
    /// is still active.
    async fn clean(&self, active_nodes: &[ElementId]) -> Result<()> {
        let active: HashSet<String> = active_nodes.iter().map(ElementId::to_string).collect();
        let mut scopes = self.scopes.write().await;
        let mut usage = self.usage.lock().expect("usage lock");
        scopes.retain(|scope, _| {
            let keep = scope == GLOBAL_CONTEXT_NAME || active.contains(scope.split(':').next().unwrap_or(scope));
            if !keep {
                usage.forget_scope(scope);
            }
            keep
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryContextStore;
    use crate::runtime::model::*;
    use serde_json::json;

    #[tokio::test]
    async fn writes_over_the_budget_should_be_refused_and_freed_bytes_reused() {
        use super::{CONTEXT_STORE_BUDGET_BYTES, ContextStore};
        let store = MemoryContextStore::create("memory0".to_owned());
        let big = || Variant::String("x".repeat(CONTEXT_STORE_BUDGET_BYTES / 2));

        // `'k' + Date.now()` keys: the second big value still fits, the third does not.
        store.set_one("nodeX", &propex::parse("k1").unwrap(), big()).await.unwrap();
        store.set_one("nodeX", &propex::parse("k2.deep").unwrap(), "y".into()).await.unwrap();
        assert!(store.set_one("nodeX", &propex::parse("k2.big").unwrap(), big()).await.is_err());
        assert!(store.set_one("nodeX", &propex::parse("k3").unwrap(), big()).await.is_err());
        assert!(store.get_one("nodeX", &propex::parse("k3").unwrap()).await.is_err());

        // Replacing a key frees what it held, so the same value can be written again and again.
        for _ in 0..3 {
            store.set_one("nodeX", &propex::parse("k1").unwrap(), big()).await.unwrap();
        }
        // Removing a key, or the whole scope, frees its bytes for others.
        store.remove_one("nodeX", &propex::parse("k1").unwrap()).await.unwrap();
        store.set_one("global", &propex::parse("g").unwrap(), big()).await.unwrap();
        store.delete("global").await.unwrap();
        store.set_one("nodeY", &propex::parse("k").unwrap(), big()).await.unwrap();
    }

    #[tokio::test]
    async fn test_it_should_store_property() {
        let context = MemoryContextStore::build("memory0".to_owned(), None).unwrap();

        assert!(context.get_one("nodeX", &propex::parse("foo").unwrap()).await.is_err());
        assert!(context.set_one("nodeX", &propex::parse("foo").unwrap(), "test".into()).await.is_ok());
        assert_eq!(context.get_one("nodeX", &propex::parse("foo").unwrap()).await.unwrap(), "test".into());
    }

    #[tokio::test]
    async fn test_it_should_store_property_creates_parent_properties() {
        let context = MemoryContextStore::build("memory0".to_owned(), None).unwrap();

        context.set_one("nodeX", &propex::parse("foo.bar").unwrap(), "test".into()).await.unwrap();

        assert_eq!(
            context.get_one("nodeX", &propex::parse("foo").unwrap()).await.unwrap(),
            json!({"bar": "test"}).into()
        );
    }

    #[tokio::test]
    async fn test_it_should_delete_property() {
        let context = MemoryContextStore::build("memory0".to_owned(), None).unwrap();

        context.set_one("nodeX", &propex::parse("foo.abc.bar1").unwrap(), "test1".into()).await.unwrap();

        context.set_one("nodeX", &propex::parse("foo.abc.bar2").unwrap(), "test2".into()).await.unwrap();

        assert_eq!(
            context.get_one("nodeX", &propex::parse("foo.abc").unwrap()).await.unwrap(),
            json!({"bar1": "test1", "bar2": "test2"}).into()
        );
    }

    #[tokio::test]
    async fn test_it_should_not_shared_context_with_other_scope() {
        let context = MemoryContextStore::build("memory0".to_owned(), None).unwrap();

        assert!(context.get_one("nodeX", &propex::parse("foo").unwrap()).await.is_err());
        assert!(context.get_one("nodeY", &propex::parse("foo").unwrap()).await.is_err());

        context.set_one("nodeX", &propex::parse("foo").unwrap(), "testX".into()).await.unwrap();
        context.set_one("nodeY", &propex::parse("foo").unwrap(), "testY".into()).await.unwrap();

        assert_eq!(context.get_one("nodeX", &propex::parse("foo").unwrap()).await.unwrap(), "testX".into());
        assert_eq!(context.get_one("nodeY", &propex::parse("foo").unwrap()).await.unwrap(), "testY".into());
    }
} // tests
