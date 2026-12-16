//! Large values of a message that a script can leave unread.
//!
//! The conversion of a message to JavaScript and back costs much more than most scripts. A large
//! property thus becomes an accessor: the first read converts it. A property that the script did
//! not read goes back to the message without any conversion.

use std::mem::MaybeUninit;

use rquickjs::class::{ClassKind, JsCell, JsClass, Trace, Tracer, Writable};
use rquickjs::function::{Constructor, Params};
use rquickjs::object::Property;
use rquickjs::{Class, Ctx, IntoJs, JsLifetime, Object, Result, Value, qjs};

use super::Variant;

/// The getter and the setter of one property. The getter has no argument, the setter has one.
pub(crate) struct LazyValue<'js> {
    key: String,
    variant: Variant,
    /// The converted value: each read must give the same object.
    read: Option<Value<'js>>,
}

// SAFETY: the only `'js` value is `read`, and it changes with the lifetime.
unsafe impl<'js> JsLifetime<'js> for LazyValue<'js> {
    type Changed<'to> = LazyValue<'to>;
}

impl<'js> Trace<'js> for LazyValue<'js> {
    fn trace<'a>(&self, tracer: Tracer<'a, 'js>) {
        self.read.trace(tracer);
    }
}

impl<'js> JsClass<'js> for LazyValue<'js> {
    const NAME: &'static str = "LazyValue";
    const KIND: ClassKind = ClassKind::Callable;
    type Mutable = Writable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }

    fn call<'a>(this: &JsCell<'js, Self>, params: Params<'a, 'js>) -> Result<Value<'js>> {
        let ctx = params.ctx();
        if let Some(value) = params.arg(0) {
            // An assignment: from now on, an ordinary property.
            let key = this.borrow().key.clone();
            if let Some(object) = params.this().as_object() {
                object.prop(key, Property::from(value).writable().enumerable().configurable())?;
            }
            return Ok(Value::new_undefined(ctx.clone()));
        }
        if let Some(value) = &this.borrow().read {
            return Ok(value.clone());
        }
        // No borrow during the conversion: it can start the garbage collector, which calls `trace`.
        let variant = this.borrow().variant.clone();
        let value = variant.into_js(ctx)?;
        this.borrow_mut().read = Some(value.clone());
        Ok(value)
    }
}

/// Whether the conversion of `value` costs more than an accessor: 8 values or more.
fn is_large(value: &Variant) -> bool {
    fn spend(value: &Variant, budget: &mut usize) -> bool {
        *budget = budget.saturating_sub(1);
        *budget == 0
            || match value {
                Variant::Object(map) => map.values().any(|value| spend(value, budget)),
                Variant::Array(items) => items.iter().any(|value| spend(value, budget)),
                _ => false,
            }
    }
    spend(value, &mut 8)
}

/// `object[key] = value`, with an accessor when `value` is large.
pub(crate) fn set_lazy<'js>(object: &Object<'js>, key: &str, value: &Variant) -> Result<()> {
    if !is_large(value) {
        return object.set(key, value);
    }
    let ctx = object.ctx();
    let lazy = Class::instance(ctx.clone(), LazyValue { key: key.to_owned(), variant: value.clone(), read: None })?
        .into_value();
    let flags = (qjs::JS_PROP_CONFIGURABLE | qjs::JS_PROP_ENUMERABLE) as qjs::c_int;
    // SAFETY: `object` and `lazy` are live values of `ctx`. The definition takes one reference for
    // the getter and one for the setter, and the atom is freed once.
    let status = unsafe {
        let raw = ctx.as_raw().as_ptr();
        let atom = qjs::JS_NewAtomLen(raw, key.as_ptr().cast(), key.len() as _);
        let getter = qjs::JS_DupValue(raw, lazy.as_raw());
        let setter = qjs::JS_DupValue(raw, lazy.as_raw());
        let status = qjs::JS_DefinePropertyGetSet(raw, object.as_raw(), atom, getter, setter, flags);
        qjs::JS_FreeAtom(raw, atom);
        status
    };
    if status < 0 { Err(rquickjs::Error::Exception) } else { Ok(()) }
}

/// The value of `object[key]` when it is an accessor of [`set_lazy`] that the script did not read.
pub(crate) fn unread<'js>(object: &Object<'js>, key: &str) -> Option<Variant> {
    let ctx = object.ctx();
    let mut descriptor = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    // SAFETY: `object` is a live value of `ctx`. The result 1 means that `descriptor` is filled; its
    // three values are owned, and `from_raw` frees them.
    let getter = unsafe {
        let raw = ctx.as_raw().as_ptr();
        let atom = qjs::JS_NewAtomLen(raw, key.as_ptr().cast(), key.len() as _);
        let found = qjs::JS_GetOwnProperty(raw, descriptor.as_mut_ptr(), object.as_raw(), atom);
        qjs::JS_FreeAtom(raw, atom);
        if found < 0 {
            // A proxy that throws: the ordinary read reports it.
            ctx.catch();
        }
        if found != 1 {
            return None;
        }
        let descriptor = descriptor.assume_init();
        drop(Value::from_raw(ctx.clone(), descriptor.value));
        drop(Value::from_raw(ctx.clone(), descriptor.setter));
        Value::from_raw(ctx.clone(), descriptor.getter)
    };
    let lazy = getter.as_object()?.as_class::<LazyValue>()?.borrow();
    lazy.read.is_none().then(|| lazy.variant.clone())
}

#[cfg(test)]
mod tests {
    use rquickjs::FromJs;
    use serde::Deserialize;
    use serde_json::json;

    use super::*;
    use crate::runtime::model::Msg;

    /// Runs a script on `msg` and gives its result as a message.
    fn run(script: &str) -> serde_json::Value {
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        context.with(|ctx| {
            let msg = json!({"payload": {"list": [1, 2, 3, 4, 5, 6, 7, 8, 9], "o": {"a": 1}}, "topic": "t"});
            ctx.globals().set("msg", Msg::deserialize(msg).unwrap()).unwrap();
            let unread = |ctx: &Ctx<'_>| unread(&ctx.globals().get("msg").unwrap(), "payload").is_some();
            assert!(unread(&ctx), "the payload is large");
            let result: Value = ctx.eval(script).unwrap();
            let msg = Msg::from_js(&ctx, result).unwrap();
            // The collector must see the converted value through the accessor.
            ctx.run_gc();
            let again: Value = ctx.eval("msg").unwrap();
            Msg::from_js(&ctx, again).unwrap();
            serde_json::to_value(&msg).unwrap()
        })
    }

    #[test]
    fn a_large_value_behaves_as_an_ordinary_property() {
        let list = json!([1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let whole = json!({"payload": {"list": list, "o": {"a": 1}}, "topic": "t"});
        assert_eq!(run("msg"), whole);
        assert_eq!(run("JSON.parse(JSON.stringify(msg))"), whole);
        assert_eq!(run("({...msg})"), whole);
        assert_eq!(run("Object.assign({}, msg)"), whole);
        assert_eq!(run("({same: msg.payload === msg.payload, keys: Object.keys(msg)})")["same"], json!(true));
        assert_eq!(run("msg.payload.o.a = 2; msg")["payload"]["o"]["a"], json!(2));
        assert_eq!(run("msg.payload.list.push(10); msg")["payload"]["list"][9], json!(10));
        assert_eq!(run("msg.payload = 5; msg"), json!({"payload": 5, "topic": "t"}));
        assert_eq!(run("'use strict'; msg.payload = undefined; msg"), json!({"payload": null, "topic": "t"}));
        assert_eq!(run("delete msg.payload; msg"), json!({"topic": "t"}));
        assert_eq!(run("msg.copy = msg.payload; msg.copy.o.a = 3; msg")["payload"]["o"]["a"], json!(3));
        assert_eq!(run("let {payload, ...rest} = msg; rest"), json!({"topic": "t"}));
    }
}
