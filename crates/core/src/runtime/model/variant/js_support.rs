use super::*;

#[cfg(feature = "js")]
mod js {
    pub use rquickjs::*;
}

#[cfg(feature = "js")]
impl<'js> js::FromJs<'js> for Variant {
    fn from_js(ctx: &js::Ctx<'js>, jv: js::Value<'js>) -> js::Result<Variant> {
        from_js_in(ctx, jv, &mut Vec::new())
    }
}

/// `ancestors` are the arrays and objects that contain `jv`: a message is a tree (D24), so a value
/// that contains itself is an error, not an endless recursion.
#[cfg(feature = "js")]
fn from_js_in<'js>(ctx: &js::Ctx<'js>, jv: js::Value<'js>, ancestors: &mut Vec<js::Value<'js>>) -> js::Result<Variant> {
    let container = matches!(jv.type_of(), js::Type::Array | js::Type::Object | js::Type::Exception);
    if container {
        if ancestors.contains(&jv) {
            return Err(js::Error::FromJs {
                from: "JS object",
                to: "Variant",
                message: Some("a circular reference cannot leave the JavaScript sandbox".to_owned()),
            });
        }
        ancestors.push(jv.clone());
    }
    let result = from_js_value(ctx, jv, ancestors);
    if container {
        ancestors.pop();
    }
    result
}

/// `{}` and the like: its prototype is the end of the chain (`Object.prototype`), so it is no
/// `Date`, `RegExp`, `Error` or typed array. This saves their lookup for most of the objects.
#[cfg(feature = "js")]
fn is_plain_object(obj: &js::Object<'_>) -> bool {
    obj.get_prototype().is_none_or(|prototype| prototype.get_prototype().is_none())
}

/// An `ArrayBuffer` or a `Uint8Array`. The test of an `ArrayBuffer` builds and drops a `TypeError`
/// for any other object, so a plain object does not reach it.
#[cfg(feature = "js")]
pub(crate) fn is_binary(obj: &js::Object<'_>) -> bool {
    !is_plain_object(obj) && (obj.is_typed_array::<u8>() || obj.is_array_buffer())
}

#[cfg(feature = "js")]
fn from_js_props<'js>(
    ctx: &js::Ctx<'js>,
    obj: &js::Object<'js>,
    ancestors: &mut Vec<js::Value<'js>>,
) -> js::Result<Variant> {
    let mut map = VariantObjectMap::new();
    for result in obj.props::<String, js::Value>() {
        let (k, v) = result?;
        // `JSON.stringify` leaves out a property whose value is `undefined`: the
        // message then has no such property, as in Node-RED.
        if v.is_undefined() {
            continue;
        }
        map.insert(k, from_js_in(ctx, v, ancestors)?);
    }
    Ok(Variant::Object(map))
}

#[cfg(feature = "js")]
fn from_js_value<'js>(
    _ctx: &js::Ctx<'js>,
    jv: js::Value<'js>,
    ancestors: &mut Vec<js::Value<'js>>,
) -> js::Result<Variant> {
    match jv.type_of() {
        js::Type::Undefined => Ok(Variant::Null),

        js::Type::Null => Ok(Variant::Null),

        js::Type::Bool => Ok(Variant::Bool(jv.get()?)),

        js::Type::Int => Ok(Variant::from(jv.get::<i64>()?)),

        // `NaN` and `Infinity` too: `Variant::NonFinite`.
        js::Type::Float => Ok(Variant::from(jv.get::<f64>()?)),

        js::Type::String => Ok(Variant::String(jv.get()?)),

        js::Type::Symbol => Ok(Variant::String(jv.get()?)),

        js::Type::Array => {
            if let Some(arr) = jv.as_array() {
                if let Some(buf) = arr.as_typed_array::<u8>() {
                    // SAFETY: the bytes are copied at once; no JavaScript runs while they are borrowed.
                    match unsafe { buf.as_bytes() } {
                        Some(bytes) => Ok(Variant::Bytes(bytes.to_vec())),
                        None => Err(js::Error::FromJs { from: "TypedArray<u8>", to: "Variant::Bytes", message: None }),
                    }
                } else {
                    let mut vec: Vec<Variant> = Vec::with_capacity(arr.len());
                    for item in arr.iter() {
                        vec.push(from_js_in(_ctx, item?, ancestors)?);
                    }
                    Ok(Variant::Array(vec))
                }
            } else {
                Ok(Variant::Null)
            }
        }

        // QuickJS types an `Error` instance as an exception.
        js::Type::Object | js::Type::Exception => {
            if let Some(jo) = jv.as_object() {
                if is_plain_object(jo) {
                    return from_js_props(_ctx, jo, ancestors);
                }
                let global = _ctx.globals();
                let date_ctor: Constructor = global.get("Date")?;
                let regexp_ctor: Constructor = global.get("RegExp")?;
                let error_ctor: Constructor = global.get("Error")?;
                if jo.is_instance_of(date_ctor) {
                    let st = jv.get::<SystemTime>()?;
                    Ok(Variant::Date(st))
                } else if jo.is_instance_of(regexp_ctor) {
                    let to_string_fn: js::Function = jo.get("toString")?;
                    let re_str: String = to_string_fn.call((js::function::This(jv),))?;
                    match Regex::new(re_str.as_str()) {
                        Ok(re) => Ok(Variant::Regexp(re)),
                        Err(_) => Err(js::Error::FromJs {
                            from: "JS object",
                            to: "Variant::Regexp",
                            message: Some(format!("Failed to create Regex from: '{re_str}'")),
                        }),
                    }
                } else if jo.is_instance_of(error_ctor) {
                    let text = |key: &str| -> js::Result<Option<String>> {
                        let value: js::Value = jo.get(key)?;
                        Ok(if value.is_undefined() || value.is_null() {
                            None
                        } else {
                            Some(value.get::<js::Coerced<String>>()?.0)
                        })
                    };
                    Ok(Variant::Error(VariantError {
                        name: text("name")?.unwrap_or_else(|| "Error".to_owned()),
                        message: text("message")?.unwrap_or_default(),
                        stack: text("stack")?,
                    }))
                } else if let Some(arr) = jo.as_typed_array::<u8>() {
                    // A Uint8Array (Node.js `Buffer` is one): QuickJS types it as an object.
                    // SAFETY: the bytes are copied at once; no JavaScript runs while they are borrowed.
                    match unsafe { arr.as_bytes() } {
                        Some(bytes) => Ok(Variant::Bytes(bytes.to_vec())),
                        None => Err(js::Error::FromJs { from: "Uint8Array", to: "Variant::Bytes", message: None }),
                    }
                } else if let Some(buf) = jo.as_array_buffer() {
                    // SAFETY: the bytes are copied at once; no JavaScript runs while they are borrowed.
                    match unsafe { buf.as_bytes() } {
                        Some(bytes) => Ok(Variant::Bytes(bytes.to_vec())),
                        None => Err(js::Error::FromJs { from: "ArrayBuffer", to: "Variant::Bytes", message: None }),
                    }
                } else {
                    from_js_props(_ctx, jo, ancestors)
                }
            } else {
                Err(js::Error::FromJs { from: "JS object", to: "Variant::Object", message: None })
            }
        }

        _ => Err(js::Error::FromJs { from: "Unknown JS type", to: "", message: None }),
    }
}

#[cfg(feature = "js")]
impl<'js> js::IntoJs<'js> for Variant {
    fn into_js(self, ctx: &js::Ctx<'js>) -> js::Result<js::Value<'js>> {
        (&self).into_js(ctx)
    }
}

/// By reference: the maps of a message are shared, and taking their entries would copy them first.
#[cfg(feature = "js")]
impl<'js> js::IntoJs<'js> for &Variant {
    fn into_js(self, ctx: &js::Ctx<'js>) -> js::Result<js::Value<'js>> {
        self.to_js(ctx, &mut Keys::default())
    }
}

/// The property names of one conversion. QuickJS hashes a name to find its atom, and the objects of
/// an array have the same names.
#[cfg(feature = "js")]
#[derive(Default)]
struct Keys<'a, 'js> {
    atoms: Vec<(&'a str, js::Atom<'js>)>,
    /// The name after the last one that was found: objects with the same shape read in order.
    next: usize,
}

#[cfg(feature = "js")]
impl<'a, 'js> Keys<'a, 'js> {
    /// Above this number, a scan costs more than the hash.
    const MAX: usize = 32;

    fn atom(&mut self, ctx: &js::Ctx<'js>, key: &'a str) -> js::Result<js::Atom<'js>> {
        let found = match self.atoms.get(self.next) {
            Some((name, _)) if *name == key => Some(self.next),
            _ => self.atoms.iter().position(|(name, _)| *name == key),
        };
        if let Some(index) = found {
            self.next = index + 1;
            return Ok(self.atoms[index].1.clone());
        }
        let atom = js::Atom::from_str(ctx.clone(), key)?;
        if self.atoms.len() < Self::MAX {
            self.atoms.push((key, atom.clone()));
            self.next = self.atoms.len();
        }
        Ok(atom)
    }
}

#[cfg(feature = "js")]
impl Variant {
    fn to_js<'a, 'js>(&'a self, ctx: &js::Ctx<'js>, keys: &mut Keys<'a, 'js>) -> js::Result<js::Value<'js>> {
        use js::IntoJs;
        use js::function::Constructor;

        match self {
            Variant::Array(arr) => {
                let array = js::Array::new(ctx.clone())?;
                for (index, value) in arr.iter().enumerate() {
                    array.set(index, value.to_js(ctx, keys)?)?;
                }
                Ok(array.into_value())
            }

            Variant::Bool(b) => b.into_js(ctx),

            // Node-RED gives a `Buffer`, which is a Uint8Array.
            Variant::Bytes(bytes) => Ok(js::TypedArray::<u8>::new_copy(ctx.clone(), bytes)?.into_value()),

            Variant::Number(num) => {
                // Integers must be tested before floats: `serde_json::Number::as_f64` also answers
                // for integers, and going through f64 silently rounds anything above 2^53 (ids).
                if let Some(i) = num.as_i64() {
                    i.into_js(ctx)
                } else if let Some(u) = num.as_u64() {
                    u.into_js(ctx)
                } else if let Some(f) = num.as_f64() {
                    f.into_js(ctx)
                } else {
                    Err(js::Error::IntoJs {
                        from: "Variant::Number",
                        to: "js::Value",
                        message: Some("The number cannot be represented as i64, u64 or f64".to_owned()),
                    })
                }
            }

            Variant::Null => Ok(js::Value::new_null(ctx.clone())),

            Variant::Object(map) => {
                // Set the keys one by one, in order, so the JS object sees the same key order.
                let obj = js::Object::new(ctx.clone())?;
                for (key, value) in map {
                    let value = value.to_js(ctx, keys)?;
                    if key == "__proto__" {
                        // As `JSON.parse`: an ordinary name. An assignment would change the prototype.
                        obj.prop(
                            key.as_str(),
                            js::object::Property::from(value).writable().enumerable().configurable(),
                        )?;
                    } else {
                        obj.set(keys.atom(ctx, key)?, value)?;
                    }
                }
                Ok(obj.into_value())
            }

            Variant::String(s) => s.as_str().into_js(ctx),

            Variant::Date(t) => t.into_js(ctx),

            Variant::Regexp(re) => {
                let global = ctx.globals();
                let regexp_ctor: Constructor = global.get("RegExp")?;
                regexp_ctor.construct((re.as_str(),))
            }

            Variant::NonFinite(f) => f.into_js(ctx),

            Variant::Error(e) => {
                // `TypeError` and the other built-in errors have their own constructor.
                let globals = ctx.globals();
                let (error_ctor, own_name) = match globals.get::<_, Constructor>(e.name.as_str()) {
                    Ok(ctor) if e.name.ends_with("Error") => (ctor, false),
                    _ => (globals.get::<_, Constructor>("Error")?, true),
                };
                let error: js::Object = error_ctor.construct((e.message.as_str(),))?;
                // Not enumerable, as on a JavaScript `Error`.
                if own_name {
                    error.prop("name", js::object::Property::from(e.name.as_str()).writable().configurable())?;
                }
                if let Some(stack) = &e.stack {
                    error.prop("stack", js::object::Property::from(stack.as_str()).writable().configurable())?;
                }
                Ok(error.into_value())
            }
        }
    }
}

#[cfg(feature = "js")]
impl<'js> js::IntoJs<'js> for UndefinableVariant {
    fn into_js(self, ctx: &js::Ctx<'js>) -> js::Result<js::Value<'js>> {
        match self.0 {
            Some(var) => var.into_js(ctx),
            None => Ok(js::Value::new_undefined(ctx.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use js::{FromJs, IntoJs};
    use serde_json::*;

    use super::*;

    #[test]
    fn variant_into_js() {
        let js_rt = js::Runtime::new().unwrap();
        let ctx = js::Context::full(&js_rt).unwrap();

        let foo = Variant::from(json!({
            "intValue": 123,
            "strValue": "hello",
            "arrayValue": [1, 2, 3],
        }));

        ctx.with(|ctx| {
            let globs = ctx.globals();
            globs.set("foo", foo.into_js(&ctx).unwrap()).unwrap();

            let v: i64 = ctx.eval("foo.intValue").unwrap();
            assert_eq!(v, 123);

            let v: std::string::String = ctx.eval("foo.strValue").unwrap();
            assert_eq!(v, "hello".to_owned());

            let v: Vec<i32> = ctx.eval("foo.arrayValue").unwrap();
            assert_eq!(v, vec![1, 2, 3]);

            let v: Vec<Variant> = ctx.eval("foo.arrayValue").unwrap();
            assert_eq!(v, vec![Variant::from(1), Variant::from(2), Variant::from(3)]);
        });
    }

    /// The cache of names: objects with other names, in another order, and with more names than the cache.
    #[test]
    fn objects_keep_their_names_and_order() {
        let many: serde_json::Map<_, _> = (0..40).map(|i| (format!("k{i}"), json!(i))).collect();
        let value = Variant::from(
            json!([{"a": 1, "b": {"a": 2}}, {"b": 3, "a": 4}, many, {"c": 5}, many, {"a": {"c": 6}, "__proto__": 7}]),
        );
        let js_rt = js::Runtime::new().unwrap();
        let ctx = js::Context::full(&js_rt).unwrap();
        ctx.with(|ctx| {
            let text = ctx.json_stringify((&value).into_js(&ctx).unwrap()).unwrap().unwrap().to_string().unwrap();
            assert_eq!(text, serde_json::to_string(&value).unwrap());
        });
    }

    /// A21: a cyclic message and a throwing getter give an error, not a crash.
    #[test]
    fn cyclic_message_and_throwing_getter_are_errors() {
        let js_rt = js::Runtime::new().unwrap();
        let ctx = js::Context::full(&js_rt).unwrap();
        ctx.with(|ctx| {
            let cyclic: js::Value = ctx.eval("var m = {payload: 1}; m.self = m; m").unwrap();
            assert!(crate::runtime::model::Msg::from_js(&ctx, cyclic).is_err());
            let getter: js::Value = ctx
                .eval("Object.defineProperty({}, 'x', {enumerable: true, get() { throw new Error('boom') }})")
                .unwrap();
            assert!(crate::runtime::model::Msg::from_js(&ctx, getter).is_err());
        });
    }
}
