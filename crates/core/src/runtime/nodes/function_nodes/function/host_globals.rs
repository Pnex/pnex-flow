//! The timers and the `console` object of a script.
//!
//! From `rquickjs-extra` 0.2.1 (<https://github.com/rquickjs/rquickjs-extra>), by Emile Fugulin,
//! under the Apache License, Version 2.0. Changed: one file, for `rquickjs` 0.12.
//! `console` puts a comma between the properties of an object and prints the errors.

use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

use rquickjs::class::Trace;
use rquickjs::function::{Func, Opt, Rest};
use rquickjs::{Class, Ctx, Error, Function, JsLifetime, Object, Result, Type, Value};
use tokio::sync::Notify;

const CONSOLE_DEPTH: usize = 3;

#[derive(Trace, JsLifetime)]
#[rquickjs::class]
struct Timeout {
    #[qjs(skip_trace)]
    abort: Arc<Notify>,
}

fn clear_timeout(timeout: Class<Timeout>) {
    timeout.borrow().abort.notify_one();
}

fn start_timer<'js>(
    ctx: Ctx<'js>,
    callback: Function<'js>,
    msec: Option<u64>,
    repeat: bool,
) -> Result<Class<'js, Timeout>> {
    let period = Duration::from_millis(msec.unwrap_or(0).max(4));
    let abort = Arc::new(Notify::new());
    let aborted = abort.clone();
    ctx.spawn(async move {
        loop {
            tokio::select! {
                _ = aborted.notified() => break,
                _ = tokio::time::sleep(period) => {}
            }
            if let Err(err) = callback.call::<(), ()>(()) {
                log::error!(target: "timers", "Failed to call timeout/interval callback: {err}");
                break;
            }
            if !repeat {
                break;
            }
        }
    });
    Class::instance(ctx, Timeout { abort })
}

fn set_timeout<'js>(ctx: Ctx<'js>, callback: Function<'js>, msec: Opt<u64>) -> Result<Class<'js, Timeout>> {
    start_timer(ctx, callback, msec.0, false)
}

fn set_interval<'js>(ctx: Ctx<'js>, callback: Function<'js>, msec: Opt<u64>) -> Result<Class<'js, Timeout>> {
    start_timer(ctx, callback, msec.0, true)
}

fn set_immediate(callback: Function) -> Result<()> {
    callback.defer::<()>(())
}

fn print(level: log::Level, values: Rest<Value<'_>>) -> Result<()> {
    let mut line = String::new();
    for (index, value) in values.0.into_iter().enumerate() {
        if index > 0 {
            line.push_str(", ");
        }
        format_value(&mut line, value, false, 0)?;
    }
    log::log!(target: "console", level, "{line}");
    Ok(())
}

/// Close to `util.inspect` of Node.js. `is_key`: the value is the key of a property.
fn format_value(out: &mut String, value: Value<'_>, is_key: bool, depth: usize) -> Result<()> {
    let text = |out: &mut String, args: std::fmt::Arguments<'_>| out.write_fmt(args).map_err(|_| Error::Unknown);
    match value.type_of() {
        Type::String => out.push_str(&value.get::<String>()?),
        Type::Int => text(out, format_args!("{}", value.get::<i32>()?))?,
        Type::Float => text(out, format_args!("{}", value.get::<f64>()?))?,
        Type::Bool => text(out, format_args!("{}", value.get::<bool>()?))?,
        Type::BigInt => text(out, format_args!("{}n", value.get::<rquickjs::BigInt>()?.to_i64()?))?,
        Type::Null => out.push_str("null"),
        Type::Undefined => out.push_str("undefined"),
        Type::Symbol => {
            let description = value.get::<rquickjs::Symbol>()?.description()?;
            let description = description.as_string().map(|text| text.to_string()).transpose()?.unwrap_or_default();
            text(out, format_args!("Symbol({description})"))?;
        }
        Type::Function | Type::Constructor => match value.get::<Object>()?.get::<_, String>("name") {
            Ok(name) if !name.is_empty() => text(out, format_args!("[Function: {name}]"))?,
            _ => out.push_str("[Function (anonymous)]"),
        },
        Type::Array if depth > CONSOLE_DEPTH => out.push_str("[Array]"),
        Type::Array => {
            out.push_str(if is_key { "" } else { "[ " });
            for (index, element) in value.get::<rquickjs::Array>()?.iter::<Value>().enumerate() {
                if index > 0 {
                    out.push_str(if is_key { "," } else { ", " });
                }
                format_value(out, element?, is_key, depth + 1)?;
            }
            out.push_str(if is_key { "" } else { " ]" });
        }
        Type::Object if depth > CONSOLE_DEPTH => out.push_str("[Object]"),
        Type::Object if is_key => out.push_str("[object Object]"),
        Type::Object => {
            out.push_str("{ ");
            for (index, entry) in value.get::<Object>()?.props::<Value, Value>().enumerate() {
                let (key, value) = entry?;
                if index > 0 {
                    out.push_str(", ");
                }
                format_value(out, key, true, depth + 1)?;
                out.push_str(": ");
                format_value(out, value, false, depth + 1)?;
            }
            out.push_str(" }");
        }
        Type::Exception => text(out, format_args!("{}", value.get::<rquickjs::Exception>()?))?,
        _ => {}
    }
    Ok(())
}

pub(super) fn init(ctx: &Ctx<'_>) -> Result<()> {
    let globals = ctx.globals();
    globals.set("setTimeout", Func::from(set_timeout))?;
    globals.set("clearTimeout", Func::from(clear_timeout))?;
    globals.set("setInterval", Func::from(set_interval))?;
    globals.set("clearInterval", Func::from(clear_timeout))?;
    globals.set("setImmediate", Func::from(set_immediate))?;

    let console = Object::new(ctx.clone())?;
    console.set("debug", Func::from(|values: Rest<Value<'_>>| print(log::Level::Debug, values)))?;
    console.set("log", Func::from(|values: Rest<Value<'_>>| print(log::Level::Info, values)))?;
    console.set("warn", Func::from(|values: Rest<Value<'_>>| print(log::Level::Warn, values)))?;
    console.set("error", Func::from(|values: Rest<Value<'_>>| print(log::Level::Error, values)))?;
    globals.set("console", console)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rquickjs::{AsyncContext, AsyncRuntime, Context, Promise, Runtime};

    #[test]
    fn console_text() {
        let runtime = Runtime::new().unwrap();
        Context::full(&runtime).unwrap().with(|ctx| {
            for (script, expected) in [
                ("'a'", "a"),
                ("1.5", "1.5"),
                ("12n", "12n"),
                ("null", "null"),
                ("Symbol('a')", "Symbol(a)"),
                ("(function f() {})", "[Function: f]"),
                ("(() => {})", "[Function (anonymous)]"),
                ("[1, [true, undefined]]", "[ 1, [ true, undefined ] ]"),
                ("({ a: 1, b: { c: ['d'] } })", "{ a: 1, b: { c: [ d ] } }"),
                ("[[[[[1]]]]]", "[ [ [ [ [Array] ] ] ] ]"),
                ("new Error('bad')", "Error: bad"),
            ] {
                let mut out = String::new();
                format_value(&mut out, ctx.eval(script).unwrap(), false, 0).unwrap();
                assert!(out == expected || (script.starts_with("new") && out.contains("bad")), "{script}: {out}");
            }
        });
    }

    #[tokio::test]
    async fn timers_run_repeat_and_stop() {
        let runtime = AsyncRuntime::new().unwrap();
        let context = AsyncContext::full(&runtime).await.unwrap();
        let count = context
            .async_with(async |ctx| {
                init(&ctx).unwrap();
                let script = "new Promise(resolve => {
                let count = 0;
                const cleared = setTimeout(() => { count += 100; }, 5);
                clearTimeout(cleared);
                const id = setInterval(() => {
                    if (++count === 3) { clearInterval(id); setTimeout(() => resolve(count), 30); }
                }, 5);
            })";
                ctx.eval::<Promise, _>(script).unwrap().into_future::<i32>().await.unwrap()
            })
            .await;
        assert_eq!(count.unwrap(), 3);
    }

    /// The time limit of a script stops the engine at any point. Two versions of QuickJS then
    /// freed an element two times, which crashed the process later.
    #[test]
    fn a_stopped_array_search_keeps_its_elements() {
        let runtime = Runtime::new().unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || stopped.load(std::sync::atomic::Ordering::Relaxed))));
        Context::full(&runtime).unwrap().with(|ctx| {
            ctx.eval::<(), _>("globalThis.a = Array.from({ length: 50000 }, (_, i) => ({ v: 'x' + i }))").unwrap();
            for method in ["find", "findIndex", "findLast", "findLastIndex"] {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                assert!(ctx.eval::<(), _>(format!("a.{method}(isNaN.bind(null, 1))")).is_err(), "{method}");
                stop.store(false, std::sync::atomic::Ordering::Relaxed);
                ctx.catch();
            }
            let check =
                "const b = a.map((_, i) => ({ v: 'y' + i })); a.every((e, i) => e.v === 'x' + i) && b.length > 0";
            assert!(ctx.eval::<bool, _>(check).unwrap());
        });
    }
}
