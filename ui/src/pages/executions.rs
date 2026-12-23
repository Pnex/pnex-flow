//! Executions page: the history of the runtime (`GET /executions`), the details of one execution
//! and its new run. Node-RED does not have these routes: without them, the page says it and the
//! rest of the App does not change (docs/architecture/executions.md).

use super::{LoadState, PageHeader};
use crate::api;
use crate::app::Route;
use crate::components::{icons, ui};
use dioxus::prelude::*;
use dioxus_i18n::prelude::i18n;
use dioxus_i18n::t;
use serde::Deserialize;
use serde_json::Value;

/// The executions that the page asks for.
const LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Running,
    Success,
    Error,
    Stopped,
}

const STATUSES: [(&str, Status); 4] = [
    ("error", Status::Error),
    ("success", Status::Success),
    ("running", Status::Running),
    ("stopped", Status::Stopped),
];

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Step {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    count: u64,
    /// Microseconds after the start.
    start: u64,
    end: Option<u64>,
    error: Option<String>,
    #[serde(default)]
    caught: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct StartNode {
    #[serde(rename = "type")]
    kind: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Execution {
    id: String,
    flow: String,
    flow_label: String,
    node: StartNode,
    /// Milliseconds since 1970.
    start: u64,
    end: Option<u64>,
    status: Status,
    error: Option<String>,
    blocked: Option<String>,
    rerun_of: Option<String>,
    #[serde(default)]
    nodes: Vec<Step>,
    msg: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Answer {
    executions: Vec<Execution>,
    dropped: u64,
}

/// `None`: HTTP 404, the runtime does not have it.
async fn read<T: for<'de> Deserialize<'de>>(path: String) -> Result<Option<T>, String> {
    let response = api::send(api::client().get(api::url(&path))).await.map_err(|e| e.to_string())?;
    match response.status() {
        reqwest::StatusCode::NOT_FOUND => Ok(None),
        status if !status.is_success() => Err(format!("HTTP {status}")),
        _ => response.json().await.map(Some).map_err(|e| e.to_string()),
    }
}

/// Runs an execution again and returns the id of the new one, or the code and the text of the error.
async fn run_again(id: &str) -> Result<String, (String, String)> {
    let failed = |e: reqwest::Error| (String::new(), e.to_string());
    let request = api::client().post(api::url(&format!("/executions/{id}/run")));
    let response = api::send(request).await.map_err(failed)?;
    let status = response.status();
    let body: Value = serde_json::from_str(&response.text().await.map_err(failed)?).unwrap_or_default();
    let text = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
    match body["id"].as_str() {
        Some(id) if status.is_success() => Ok(id.to_owned()),
        _ => Err((text("code"), format!("HTTP {status} {}", text("message")))),
    }
}

fn path(flow: &str, status: &str) -> String {
    let mut path = format!("/executions?limit={LIMIT}");
    for (name, value) in [("flow", flow), ("status", status)] {
        // A hand-written id can have any character: it is not in the history.
        let value: String = value.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).collect();
        if !value.is_empty() {
            path += &format!("&{name}={value}");
        }
    }
    path
}

async fn wait_a_second() {
    let _ = document::eval("await new Promise((done) => setTimeout(done, 1000));").await;
}

#[component]
pub fn Executions(id: String, flow: String, status: String) -> Element {
    if id.is_empty() {
        rsx! { ExecutionList { flow, status } }
    } else {
        rsx! { Details { id, flow, status } }
    }
}

#[component]
fn ExecutionList(flow: ReadSignal<String>, status: ReadSignal<String>) -> Element {
    // The filter shows no flow when their list does not load: the history does not need it.
    let flows = use_resource(|| async { api::flows().await.map(|f| api::summarize(&f.flows).0).unwrap_or_default() });
    let mut data = use_resource(move || read::<Answer>(path(&flow(), &status())));
    rsx! {
        PageHeader { title: t!("executions-title"), subtitle: t!("executions-subtitle"),
            button { class: ui::BTN_SECONDARY_SM, onclick: move |_| data.restart(),
                icons::RefreshCw { class: "h-4 w-4" }
                {t!("action-refresh")}
            }
        }
        match &*data.read() {
            None => rsx! {
                LoadState { error: None, on_retry: move |_| data.restart() }
            },
            Some(Err(e)) => rsx! {
                LoadState { error: Some(e.clone()), on_retry: move |_| data.restart() }
            },
            Some(Ok(None)) => rsx! {
                div { class: "{ui::PANEL} p-6 text-sm text-slate",
                    p { class: "font-medium text-ink", {t!("executions-off")} }
                    p { class: "mt-1", {t!("executions-off-help")} }
                    pre { class: "mt-3 overflow-x-auto rounded-md bg-ground p-3 font-mono text-xs text-ink",
                        "[runtime.executions]\nenabled = true"
                    }
                }
            },
            Some(Ok(Some(found))) => rsx! {
                div { class: "mb-4 flex flex-wrap items-center gap-3",
                    select {
                        class: "{ui::INPUT} max-w-64 truncate",
                        aria_label: t!("executions-filter-flow"),
                        onchange: move |e| {
                            navigator().replace(Route::Executions { id: String::new(), flow: e.value(), status: status() });
                        },
                        option { value: "", selected: flow.read().is_empty(), {t!("executions-all-flows")} }
                        for f in flows.read().iter().flatten().filter(|f| !f.subflow) {
                            option { key: "{f.id}", value: "{f.id}", selected: f.id == *flow.read(), "{f.name}" }
                        }
                    }
                    select {
                        class: "{ui::INPUT} max-w-48",
                        aria_label: t!("executions-filter-status"),
                        onchange: move |e| {
                            navigator().replace(Route::Executions { id: String::new(), flow: flow(), status: e.value() });
                        },
                        option { value: "", selected: status.read().is_empty(), {t!("executions-all-statuses")} }
                        for (value , known) in STATUSES {
                            option { key: "{value}", value, selected: *status.read() == value, {status_text(known)} }
                        }
                    }
                    span { class: "text-sm text-slate",
                        if found.executions.len() < LIMIT {
                            {t!("executions-count", count : found.executions.len())}
                        } else {
                            {t!("executions-last", count : LIMIT)}
                        }
                    }
                }
                if found.dropped > 0 {
                    p { class: "mb-4 text-sm text-warn-text", role: "status", {t!("executions-dropped", count : found.dropped)} }
                }
                if found.executions.is_empty() {
                    div { class: "{ui::PANEL} p-6 text-sm text-slate",
                        if flow.read().is_empty() && status.read().is_empty() {
                            {t!("executions-empty")}
                        } else {
                            {t!("executions-no-match")}
                        }
                    }
                } else {
                    div { class: "{ui::PANEL} overflow-x-auto",
                        table { class: "w-full text-sm",
                            thead { class: "border-b border-line text-left text-slate",
                                tr {
                                    th { class: "px-4 py-2 font-medium", {t!("executions-col-start")} }
                                    th { class: "px-4 py-2 font-medium", {t!("flows-col-status")} }
                                    th { class: "px-4 py-2 font-medium", {t!("executions-col-flow")} }
                                    th { class: "hidden px-4 py-2 font-medium md:table-cell", {t!("executions-col-node")} }
                                    th { class: "hidden px-4 py-2 text-right font-medium sm:table-cell", {t!("executions-col-time")} }
                                }
                            }
                            tbody {
                                for x in found.executions.iter() {
                                    tr { key: "{x.id}", class: "border-b border-line last:border-0",
                                        td { class: "whitespace-nowrap px-4 py-2 tabular-nums",
                                            Link {
                                                class: "font-medium text-signal hover:underline focus-visible:outline-2 focus-visible:outline-signal",
                                                to: Route::Executions { id: x.id.clone(), flow: flow(), status: status() },
                                                {date(x.start)}
                                            }
                                        }
                                        td { class: "px-4 py-2", StatusMark { status: x.status } }
                                        td { class: "max-w-48 truncate px-4 py-2 text-ink", title: "{x.flow_label}", {flow_name(x)} }
                                        td { class: "hidden max-w-48 truncate px-4 py-2 text-slate md:table-cell", title: "{node_name(&x.node.name, &x.node.kind)}",
                                            {node_name(&x.node.name, &x.node.kind)}
                                        }
                                        td { class: "hidden whitespace-nowrap px-4 py-2 text-right tabular-nums text-slate sm:table-cell",
                                            {x.end.map(|end| duration(end.saturating_sub(x.start) * 1000)).unwrap_or_default()}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}

#[component]
fn Details(id: ReadSignal<String>, flow: String, status: String) -> Element {
    // The page stays for the new run: only its id changes.
    let mut data = use_resource(move || read::<Execution>(format!("/executions/{id}")));
    let mut asking = use_signal(|| false);
    // An execution that runs changes: read it again.
    use_effect(move || {
        if matches!(&*data.read(), Some(Ok(Some(x))) if x.status == Status::Running) {
            spawn(async move {
                wait_a_second().await;
                data.restart();
            });
        }
    });
    let back = Route::Executions { id: String::new(), flow: flow.clone(), status: status.clone() };
    rsx! {
        Link { class: "mb-3 inline-flex items-center gap-1.5 text-sm font-medium text-slate hover:text-ink", to: back,
            icons::ArrowLeft { class: "h-4 w-4" }
            {t!("executions-back")}
        }
        match &*data.read() {
            None => rsx! {
                LoadState { error: None, on_retry: move |_| data.restart() }
            },
            Some(Err(e)) => rsx! {
                LoadState { error: Some(e.clone()), on_retry: move |_| data.restart() }
            },
            Some(Ok(None)) => rsx! {
                div { class: "{ui::PANEL} p-6 text-sm text-slate", {t!("executions-gone")} }
            },
            Some(Ok(Some(x))) => {
                let start = node_name(&x.node.name, &x.node.kind);
                let refused = refused(x);
                rsx! {
                    header { class: "mb-4 flex flex-wrap items-start justify-between gap-4",
                        div { class: "min-w-0",
                            h1 { class: "line-clamp-3 text-2xl font-semibold text-ink [overflow-wrap:anywhere]", title: flow_name(x), {flow_name(x)} }
                            div { class: "mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 text-sm text-slate",
                                StatusMark { status: x.status }
                                span { class: "tabular-nums", {date(x.start)} }
                                if let Some(end) = x.end {
                                    span { class: "tabular-nums", {duration(end.saturating_sub(x.start) * 1000)} }
                                }
                                if let Some(first) = &x.rerun_of {
                                    Link {
                                        class: "text-signal hover:underline",
                                        to: Route::Executions { id: first.clone(), flow, status },
                                        {t!("executions-rerun-of")}
                                    }
                                }
                            }
                        }
                        button {
                            class: ui::BTN_PRIMARY_SM,
                            disabled: refused.is_some(),
                            onclick: move |_| asking.set(true),
                            icons::Play { class: "h-4 w-4" }
                            {t!("executions-run")}
                        }
                    }
                    if let Some(reason) = &refused {
                        p { class: "mb-4 text-sm text-slate", "{reason}" }
                    }
                    if let Some(error) = &x.error {
                        div { class: "{ui::PANEL} mb-4 p-4 text-sm text-alarm [overflow-wrap:anywhere]", "{error}" }
                    }
                    h2 { class: "mb-2 text-base font-semibold text-ink", {t!("executions-nodes")} }
                    div { class: "{ui::PANEL} mb-6 overflow-x-auto",
                        table { class: "w-full text-sm",
                            thead { class: "border-b border-line text-left text-slate",
                                tr {
                                    th { class: "px-4 py-2 font-medium", {t!("executions-col-name")} }
                                    th { class: "px-4 py-2 font-medium", {t!("flows-col-status")} }
                                    th { class: "hidden px-4 py-2 text-right font-medium sm:table-cell", {t!("executions-col-count")} }
                                    th { class: "hidden px-4 py-2 text-right font-medium sm:table-cell", {t!("executions-col-after")} }
                                    th { class: "px-4 py-2 text-right font-medium", {t!("executions-col-time")} }
                                }
                            }
                            tbody {
                                for n in x.nodes.iter() {
                                    tr { key: "{n.id}", class: "border-b border-line align-top last:border-0",
                                        td { class: "px-4 py-2",
                                            div { class: "text-ink [overflow-wrap:anywhere]", {node_name(&n.name, &n.kind)} }
                                            div { class: "font-mono text-xs text-slate", "{n.kind}" }
                                            if let Some(error) = &n.error {
                                                div { class: "mt-1 text-xs text-alarm [overflow-wrap:anywhere]", "{error}" }
                                            }
                                            if n.caught {
                                                div { class: "mt-1 text-xs text-slate", {t!("executions-caught")} }
                                            }
                                        }
                                        td { class: "px-4 py-2", StatusMark { status: step_status(n, x.status) } }
                                        td { class: "hidden px-4 py-2 text-right tabular-nums text-slate sm:table-cell", "{n.count}" }
                                        td { class: "hidden whitespace-nowrap px-4 py-2 text-right tabular-nums text-slate sm:table-cell", {duration(n.start)} }
                                        td { class: "whitespace-nowrap px-4 py-2 text-right tabular-nums text-slate",
                                            {n.end.map(|end| duration(end.saturating_sub(n.start))).unwrap_or_default()}
                                        }
                                    }
                                }
                            }
                        }
                    }
                    h2 { class: "mb-2 text-base font-semibold text-ink", {t!("executions-msg")} }
                    if let Some(msg) = &x.msg {
                        pre { class: "{ui::PANEL} max-h-96 overflow-auto p-4 font-mono text-xs text-ink", tabindex: "0",
                            {serde_json::to_string_pretty(msg).unwrap_or_default()}
                        }
                    } else {
                        div { class: "{ui::PANEL} p-4 text-sm text-slate", {t!("executions-no-msg")} }
                    }
                    if asking() {
                        Confirm { id: x.id.clone(), start, on_close: move |_| asking.set(false) }
                    }
                }
            }
        }
    }
}

/// The question before a new run: its effects happen again.
#[component]
fn Confirm(id: String, start: String, on_close: EventHandler<()>) -> Element {
    let mut sending = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let run = move |e: FormEvent| {
        e.prevent_default();
        let id = id.clone();
        async move {
            if sending() {
                return;
            }
            sending.set(true);
            match run_again(&id).await {
                Ok(id) => {
                    on_close.call(());
                    navigator().push(Route::Executions { id, flow: String::new(), status: String::new() });
                }
                Err((code, detail)) => {
                    error.set(Some(match code.as_str() {
                        "no_node" => t!("executions-no-node"),
                        "stopped" => t!("executions-flows-stopped"),
                        "not_recorded" => t!("executions-not-recorded"),
                        "not_found" => t!("executions-gone"),
                        _ => t!("state-error", detail : detail),
                    }));
                    sending.set(false);
                }
            }
        }
    };
    rsx! {
        div { class: "fixed inset-0 z-40 flex items-center justify-center bg-ground/80 p-4",
            form {
                class: "{ui::PANEL} flex w-full max-w-md flex-col gap-4 p-6 shadow-xl",
                role: "alertdialog",
                aria_modal: "true",
                aria_labelledby: "run-title",
                aria_describedby: "run-text",
                onsubmit: run,
                onkeydown: move |e| {
                    if e.key() == Key::Named(NamedKey::Escape) {
                        on_close.call(());
                    }
                },
                h2 { id: "run-title", class: "text-lg font-semibold", {t!("executions-run-title")} }
                div { id: "run-text", class: "flex flex-col gap-2 text-sm text-slate [overflow-wrap:anywhere]",
                    p { {t!("executions-run-text", node : start)} }
                    p { class: "font-medium text-warn-text", {t!("executions-run-effects")} }
                }
                if let Some(error) = error() {
                    p { class: ui::FIELD_ERROR, role: "alert", "{error}" }
                }
                div { class: "flex flex-wrap justify-end gap-2",
                    button {
                        class: ui::BTN_SECONDARY,
                        r#type: "button",
                        onmounted: move |e| async move {
                            let _ = e.set_focus(true).await;
                        },
                        onclick: move |_| on_close.call(()),
                        {t!("executions-cancel")}
                    }
                    button { class: ui::BTN_PRIMARY, r#type: "submit", disabled: sending(), {t!("executions-run")} }
                }
            }
        }
    }
}

#[component]
fn StatusMark(status: Status) -> Element {
    let state = match status {
        Status::Running => ui::State::Never,
        Status::Success => ui::State::Ok,
        Status::Error => ui::State::Alarm,
        Status::Stopped => ui::State::Warn,
    };
    rsx! { ui::StateMark { state, label: status_text(status) } }
}

fn status_text(status: Status) -> String {
    match status {
        Status::Running => t!("executions-running"),
        Status::Success => t!("executions-success"),
        Status::Error => t!("executions-error"),
        Status::Stopped => t!("executions-stopped"),
    }
}

/// A node that did not finish has the state of the execution, but not its error.
fn step_status(step: &Step, execution: Status) -> Status {
    match (&step.error, step.end, execution) {
        (Some(_), ..) => Status::Error,
        (None, None, Status::Running | Status::Stopped) => execution,
        _ => Status::Success,
    }
}

/// Why the button does nothing.
fn refused(x: &Execution) -> Option<String> {
    if x.status == Status::Running {
        return Some(t!("executions-blocked-running"));
    }
    Some(match x.blocked.as_deref()? {
        "size" => t!("executions-blocked-size"),
        "request" => t!("executions-blocked-request"),
        "redacted" => t!("executions-blocked-redacted"),
        "credential" => t!("executions-blocked-credential"),
        _ => t!("executions-blocked-type"),
    })
}

fn flow_name(x: &Execution) -> String {
    if x.flow_label.is_empty() { x.flow.clone() } else { x.flow_label.clone() }
}

fn node_name(name: &str, kind: &str) -> String {
    if name.is_empty() { kind.to_owned() } else { name.to_owned() }
}

/// A time in the language of the App, and in the time zone of the browser.
fn date(ms: u64) -> String {
    let language = i18n().language().to_string();
    #[cfg(target_arch = "wasm32")]
    {
        let date = js_sys::Date::new(&(ms as f64).into());
        String::from(date.to_locale_string(&language, &js_sys::Object::new()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use chrono::TimeZone;
        let date = chrono::Local.timestamp_millis_opt(ms as i64).single();
        date.map(|date| crate::native::date_text(date, &language)).unwrap_or_default()
    }
}

/// Whole numbers only: a decimal separator depends on the language.
fn duration(us: u64) -> String {
    match us {
        0..1_000 => "< 1 ms".to_owned(),
        1_000..10_000_000 => format!("{} ms", us / 1_000),
        10_000_000..600_000_000 => format!("{} s", us / 1_000_000),
        600_000_000..36_000_000_000 => format!("{} min", us / 60_000_000),
        _ => format!("{} h", us / 3_600_000_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_an_execution_of_the_runtime() {
        let x: Execution = serde_json::from_value(json!({
            "id": "a1", "flow": "f1", "flowLabel": "", "node": {"id": "n1", "type": "inject", "name": ""}, "port": 0,
            "start": 1000, "end": 1002, "status": "error", "error": "no", "blocked": "size",
            "nodes": [{"id": "n2", "type": "function", "name": "work", "count": 1, "start": 5, "end": 900, "error": "no"},
                      {"id": "n3", "type": "debug", "name": "", "count": 1, "start": 5}]
        }))
        .unwrap();
        assert_eq!((flow_name(&x), node_name(&x.node.name, &x.node.kind)), ("f1".to_owned(), "inject".to_owned()));
        assert_eq!((x.blocked.as_deref(), x.msg.is_none(), x.nodes[0].caught), (Some("size"), true, false));
        assert_eq!(step_status(&x.nodes[0], x.status), Status::Error);
        assert_eq!(step_status(&x.nodes[1], x.status), Status::Success);
        assert_eq!(step_status(&x.nodes[1], Status::Stopped), Status::Stopped);
    }

    #[test]
    fn makes_the_path_of_the_filters() {
        assert_eq!(path("", ""), "/executions?limit=100");
        assert_eq!(path("a1.b", "error"), "/executions?limit=100&flow=a1.b&status=error");
        assert_eq!(path("a&limit=1", ""), "/executions?limit=100&flow=alimit1");
    }

    #[test]
    fn writes_durations() {
        let all = [10, 2_500, 9_999_999, 12_000_000, 700_000_000, 40_000_000_000].map(duration);
        assert_eq!(all, ["< 1 ms", "2 ms", "9999 ms", "12 s", "11 min", "11 h"]);
    }
}
