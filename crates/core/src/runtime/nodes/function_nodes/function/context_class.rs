use rquickjs::{Array, Ctx, Exception, IntoJs, Value, class::Trace, prelude::*};

use crate::runtime::context::Context as RedContext;
use crate::utils::async_util::SyncWaitableFuture;

use super::{UndefinableVariant, Variant};

/// The native side of a context object. The prelude wraps it in the object of Node-RED's
/// `createContext` (argument forms, callbacks, key checks), which user code sees.
#[derive(Clone, Trace)]
#[rquickjs::class(frozen)]
pub(super) struct ContextClass {
    #[qjs(skip_trace)]
    pub red_ctx: RedContext,
}

unsafe impl<'js> rquickjs::JsLifetime<'js> for ContextClass {
    type Changed<'to> = ContextClass;
}

fn store_name(store: Opt<Value<'_>>) -> rquickjs::Result<Option<String>> {
    match store.0 {
        Some(value) if value.is_string() => Ok(Some(value.get()?)),
        _ => Ok(None),
    }
}

fn throw(ctx: &Ctx<'_>, err: anyhow::Error) -> rquickjs::Error {
    Exception::throw_message(ctx, &err.to_string())
}

/// A JavaScript value to store: `undefined` is `None`, which deletes the key.
fn to_value(value: Value<'_>) -> rquickjs::Result<Option<Variant>> {
    if value.is_undefined() { Ok(None) } else { Ok(Some(value.get()?)) }
}

#[allow(non_snake_case)]
#[rquickjs::methods]
impl ContextClass {
    #[qjs(skip)]
    pub fn new(red_ctx: RedContext) -> Self {
        ContextClass { red_ctx }
    }

    /// `get(key)` or `get([keys])`, in one store. Throws on a store error, and on a call without
    /// callback (`sync`) to a store with only asynchronous access.
    #[qjs(rename = "__get")]
    pub fn get<'js>(
        self,
        keys: Value<'js>,
        store: Opt<Value<'js>>,
        sync: Opt<bool>,
        ctx: Ctx<'js>,
    ) -> rquickjs::Result<Value<'js>> {
        let store = store_name(store)?;
        if sync.0 == Some(true)
            && self.red_ctx.async_only(keys.as_string().and_then(|k| k.to_string().ok()).as_deref(), store.as_deref())
        {
            return Err(Exception::throw_message(
                &ctx,
                "File Store cache disabled - only asynchronous access supported",
            ));
        }
        if keys.is_array() {
            let keys: Vec<String> = keys.get()?;
            let values = async move { self.red_ctx.get_values(&keys, store.as_deref()).await }
                .wait()
                .map_err(|e| throw(&ctx, e))?;
            let array = Array::new(ctx.clone())?;
            for (index, value) in values.into_iter().enumerate() {
                array.set(index, UndefinableVariant(value).into_js(&ctx)?)?;
            }
            Ok(array.into_value())
        } else {
            let key: String = keys.get()?;
            let value = async move { self.red_ctx.get_value(&key, store.as_deref(), &[]).await }
                .wait()
                .map_err(|e| throw(&ctx, e))?;
            UndefinableVariant(value).into_js(&ctx)
        }
    }

    /// `set(key, value)` or `set([keys], [values])`, in one store. Throws on a store error.
    #[qjs(rename = "__set")]
    pub fn set<'js>(
        self,
        keys: Value<'js>,
        value: Value<'js>,
        store: Opt<Value<'js>>,
        sync: Opt<bool>,
        ctx: Ctx<'js>,
    ) -> rquickjs::Result<()> {
        let store = store_name(store)?;
        // Upstream: a store with only asynchronous access reports a `set` error to the callback
        // alone, so a call without callback does not throw.
        let key = keys.as_string().and_then(|k| k.to_string().ok());
        let report_only = sync.0 == Some(true) && self.red_ctx.async_only(key.as_deref(), store.as_deref());
        let throw = |e: anyhow::Error| {
            if report_only {
                log::error!("Context store error: {e}");
                Ok(())
            } else {
                Err(throw(&ctx, e))
            }
        };
        if keys.is_array() {
            let keys: Vec<String> = keys.get()?;
            // Node-RED `memory.js`: a value that is not an array is the value of the first key.
            let values = match value.as_array() {
                Some(array) => array.iter::<Value>().map(|v| to_value(v?)).collect::<rquickjs::Result<Vec<_>>>()?,
                None => vec![to_value(value)?],
            };
            async move { self.red_ctx.set_values(&keys, &values, store.as_deref()).await }.wait().or_else(throw)
        } else {
            let key: String = keys.get()?;
            let value = to_value(value)?;
            async move { self.red_ctx.set_value(&key, value, store.as_deref(), &[]).await }.wait().or_else(throw)
        }
    }

    /// `keys()`, in one store. Throws on a store error.
    #[qjs(rename = "__keys")]
    pub fn keys<'js>(self, store: Opt<Value<'js>>, sync: Opt<bool>, ctx: Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        let store = store_name(store)?;
        if sync.0 == Some(true) && self.red_ctx.async_only(None, store.as_deref()) {
            return Err(Exception::throw_message(&ctx, "Callback must be a function"));
        }
        let keys = async move { self.red_ctx.keys_of(store.as_deref()).await }.wait().map_err(|e| throw(&ctx, e))?;
        keys.into_js(&ctx)
    }

    /// Whether the store of this call has only asynchronous access.
    #[qjs(rename = "__asyncOnly")]
    pub fn async_only<'js>(self, keys: Value<'js>, store: Opt<Value<'js>>) -> rquickjs::Result<bool> {
        let store = store_name(store)?;
        let key = keys.as_string().and_then(|k| k.to_string().ok());
        Ok(self.red_ctx.async_only(key.as_deref(), store.as_deref()))
    }

    /// Logs the error that a callback threw (upstream `context.localfilesystem.error-callback`).
    #[qjs(rename = "__callbackError")]
    pub fn callback_error(self, message: String) {
        crate::runtime::red_log::error(format!("Error in context callback: {message}"));
    }

    /// `functionGlobalContext`, for the global context.
    #[qjs(rename = "__seed")]
    pub fn seed<'js>(self, ctx: Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        UndefinableVariant(self.red_ctx.seed()).into_js(&ctx)
    }
}
