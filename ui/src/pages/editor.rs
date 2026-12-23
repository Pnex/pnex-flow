//! Flow editor of the App: the canvas of pnex-rust (`flow_editor/`) on the
//! flows of the Admin API. It edits the nodes of one tab or subflow and deploys all flows.

mod connector;

use super::{EditorLink, LoadState};
use crate::api::{self, DeployError};
use crate::app::Route;
use crate::auth;
use crate::comms::{self, Comms};
use crate::components::graph_style::{self, Family};
use crate::components::{icons, ui};
use crate::flow::{
    self, ColumnKind, ConfigNode, FieldKind, GroupView, History, NodeDef, NodeView, Port, RowMove, Rows,
};
use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Map, Value};
use std::rc::Rc;

const CANVAS: &str = "flow-canvas";

/// Current gesture. Points are screen points of the canvas, `grab` is in graph units.
#[derive(Clone, PartialEq)]
enum Gesture {
    Idle,
    Pan {
        from: (f64, f64),
        pan: (f64, f64),
    },
    Drag {
        id: String,
        grab: (f64, f64),
        moved: bool,
    },
    /// `last` is the graph point of the last step.
    DragGroup {
        id: String,
        last: (f64, f64),
    },
    Wire {
        id: String,
        port: usize,
        at: (f64, f64),
    },
}

/// A wire of the canvas: source, port, target.
type Wire = (String, usize, String);

#[derive(Clone, Copy, PartialEq)]
struct Cx {
    flows: Signal<Vec<Value>>,
    /// The flows on the runtime: the edit is dirty when `flows` differs.
    deployed: Signal<Vec<Value>>,
    rev: Signal<String>,
    history: Signal<History>,
    defs: Signal<Vec<NodeDef>>,
    selected: Signal<Option<String>>,
    /// The configuration node that is open, over the selected node.
    config: Signal<Option<String>>,
    selected_wire: Signal<Option<Wire>>,
    gesture: Signal<Gesture>,
    pan: Signal<(f64, f64)>,
    zoom: Signal<f64>,
    comms: Comms,
    inject_error: Signal<Option<String>>,
    /// The nodes with an open form that has changes to apply.
    unsaved: Signal<Vec<String>>,
    /// The user tried to leave such a form: it asks what to do.
    asked: Signal<bool>,
}

impl Cx {
    /// Whether the open forms can close. A form with changes stays, as the one of the Editor, and asks.
    fn can_close(mut self, forms: &[Option<String>]) -> bool {
        let held = forms.iter().flatten().any(|id| self.unsaved.peek().contains(id));
        if held {
            self.asked.set(true);
        }
        !held
    }

    fn can_close_all(self) -> bool {
        self.can_close(&[self.selected.peek().clone(), self.config.peek().clone()])
    }

    /// Selects a node or a group. `false`: a form with changes stays open.
    fn select(mut self, id: &str) -> bool {
        let same = self.selected.peek().as_deref() == Some(id);
        let node = self.selected.peek().clone().filter(|_| !same);
        if !self.can_close(&[node, self.config.peek().clone()]) {
            return false;
        }
        self.config.set(None);
        self.selected_wire.set(None);
        self.selected.set(Some(id.to_owned()));
        true
    }

    /// Opens a configuration node or a flow over the selected node.
    fn open_config(mut self, id: String) {
        if self.config.peek().as_ref() == Some(&id) || self.can_close(&[self.config.peek().clone()]) {
            self.config.set(Some(id));
        }
    }
}

/// An edit that is not deployed. It stays when the user leaves the page, for example with the
/// Back button of the browser.
#[derive(Clone, PartialEq)]
pub struct Kept {
    pub flow: String,
    flows: Vec<Value>,
    deployed: Vec<Value>,
    rev: String,
}

pub static KEPT: GlobalSignal<Option<Kept>> = Signal::global(|| None);

/// Forgets the edit that is not deployed.
pub fn discard() {
    *KEPT.write() = None;
    ask_before_leaving(false);
}

/// Whether the browser, or the desktop application, asks before the page closes.
fn ask_before_leaving(ask: bool) {
    #[cfg(target_arch = "wasm32")]
    let _ = document::eval(&format!("window.onbeforeunload = {ask} ? (e) => e.preventDefault() : null;"));
    #[cfg(not(target_arch = "wasm32"))]
    {
        *UNSAVED.write() = ask;
    }
}

/// The page has a change that is not applied or not deployed.
#[cfg(not(target_arch = "wasm32"))]
pub static UNSAVED: GlobalSignal<bool> = Signal::global(|| false);

/// Left, top, width and height of the canvas on the screen.
fn canvas_rect() -> Option<(f64, f64, f64, f64)> {
    #[cfg(target_arch = "wasm32")]
    {
        let rect = web_sys::window()?.document()?.get_element_by_id(CANVAS)?.get_bounding_client_rect();
        Some((rect.left(), rect.top(), rect.width(), rect.height()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    *CANVAS_RECT.peek()
}

/// The place of the canvas, from `CANVAS_JS`: Rust cannot read the page at once on the desktop.
#[cfg(not(target_arch = "wasm32"))]
static CANVAS_RECT: GlobalSignal<Option<(f64, f64, f64, f64)>> = Signal::global(|| None);

#[cfg(not(target_arch = "wasm32"))]
const CANVAS_JS: &str = r#"
let canvas;
// The script can start before the page has the element.
while (!(canvas = document.getElementById('flow-canvas'))) await new Promise(requestAnimationFrame);
new ResizeObserver(() => {
  const rect = canvas.getBoundingClientRect();
  if (canvas.isConnected) dioxus.send([rect.left, rect.top, rect.width, rect.height]);
}).observe(canvas);
await new Promise(() => {});
"#;

fn canvas_point(client: dioxus::html::geometry::ClientPoint) -> Option<(f64, f64)> {
    canvas_rect().map(|r| (client.x - r.0, client.y - r.1))
}

/// A node id as Node-RED makes them: 8 random bytes in hexadecimal.
fn new_id() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let mut bytes = [0u8; 8];
        web_sys::window()?.crypto().ok()?.get_random_values_with_u8_array(&mut bytes).ok()?;
        Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::native::random_bytes::<8>().map(|bytes| bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Adds a tab or a subflow to the edit, and returns its id.
fn add_flow(mut cx: Cx, subflow: bool) -> Option<String> {
    let id = new_id()?;
    let prefix = if subflow { t!("flows-kind-subflow") } else { t!("flows-kind-tab") };
    cx.flows.with_mut(|f| flow::add_flow(f, &id, subflow, &prefix));
    Some(id)
}

/// The tone of a node, from its place in the flow.
fn family(has_input: bool, outputs: usize, category: &str) -> Family {
    match (has_input, outputs, category) {
        (false, _, _) => Family::Source,
        (_, _, "storage") => Family::Data,
        (_, _, "network") => Family::Action,
        (_, 0, _) => Family::Display,
        _ => Family::Transform,
    }
}

fn icon(family: Family) -> Element {
    let class = "h-4 w-4";
    match family {
        Family::Source => rsx! { icons::Zap { class } },
        Family::Data => rsx! { icons::Database { class } },
        Family::Action => rsx! { icons::Send { class } },
        Family::Display => rsx! { icons::Monitor { class } },
        Family::Transform | Family::Ai => rsx! { icons::Braces { class } },
    }
}

#[component]
pub fn Editor(flow: ReadSignal<String>) -> Element {
    let mut cx = Cx {
        flows: use_signal(Vec::new),
        deployed: use_signal(Vec::new),
        rev: use_signal(String::new),
        history: use_signal(History::default),
        defs: use_signal(Vec::new),
        selected: use_signal(|| None),
        config: use_signal(|| None),
        selected_wire: use_signal(|| None),
        gesture: use_signal(|| Gesture::Idle),
        pan: use_signal(|| (0.0, 0.0)),
        zoom: use_signal(|| 1.0),
        comms: comms::use_comms(),
        inject_error: use_signal(|| None),
        unsaved: use_signal(Vec::new),
        asked: use_signal(|| false),
    };
    let mut show_debug = use_signal(|| false);
    let debug_count = cx.comms.debug.read().len();
    let mut defs_error = use_signal(|| None::<String>);
    // Again after a login.
    use_resource(move || async move {
        auth::SESSION();
        match api::node_defs().await {
            Ok(defs) => {
                cx.defs.set(defs);
                defs_error.set(None);
            }
            Err(e) => defs_error.set(Some(e)),
        }
    });
    let nav = use_navigator();
    let mut load = use_resource(move || async move {
        let kept = KEPT.peek().clone();
        let (flows, deployed, rev) = match kept {
            Some(kept) => (kept.flows, kept.deployed, kept.rev),
            None => {
                let answer = api::flows().await?;
                (answer.flows.clone(), answer.flows, answer.rev)
            }
        };
        cx.selected.set(None);
        cx.config.set(None);
        cx.selected_wire.set(None);
        cx.history.set(History::new(&deployed));
        cx.deployed.set(deployed);
        cx.flows.set(flows);
        cx.rev.set(rev);
        let edited = *cx.flows.peek() != *cx.deployed.peek();
        if *flow.peek() == flow::NEW_FLOW
            && let Some(id) = add_flow(cx, false)
        {
            nav.replace(Route::Editor { flow: id });
        }
        // The new flow is not an edit that `undo` takes back.
        if !edited {
            cx.history.set(History::new(&cx.flows.peek()));
        }
        Ok::<_, String>(())
    });
    // Another flow opens on the same page, so the changes that are not deployed stay.
    use_effect(move || {
        flow.read();
        cx.selected.set(None);
        cx.config.set(None);
        cx.selected_wire.set(None);
        fit(cx, &flow::nodes(&cx.flows.peek(), &flow.peek(), &[]));
    });
    // A drag is one edit, so it is recorded at its end.
    use_effect(move || {
        let flows = cx.flows.read();
        if !matches!(*cx.gesture.read(), Gesture::Drag { .. } | Gesture::DragGroup { .. }) {
            cx.history.with_mut(|h| h.record(&flows));
        }
    });
    let travel = use_callback(move |undo: bool| {
        if *cx.gesture.peek() != Gesture::Idle || !cx.can_close_all() {
            return;
        }
        let state = cx.history.with_mut(|h| if undo { h.undo() } else { h.redo() });
        let Some(state) = state else { return };
        let next = flow::changed_flow(&cx.flows.peek(), &state, &flow.peek());
        // An open form holds the text from before the undo.
        cx.selected.set(None);
        cx.config.set(None);
        cx.selected_wire.set(None);
        cx.flows.set(state);
        if let Some(next) = next.filter(|id| *id != *flow.peek()) {
            nav.push(Route::Editor { flow: next });
        }
    });
    let dirty = use_memo(move || *cx.flows.read() != *cx.deployed.read());
    // Closing or reloading the page asks first while a change is not applied or not deployed.
    use_effect(move || {
        ask_before_leaving(dirty() || !cx.unsaved.read().is_empty());
    });
    use_effect(move || {
        let kept = dirty().then(|| Kept {
            flow: flow(),
            flows: cx.flows.read().clone(),
            deployed: cx.deployed.read().clone(),
            rev: cx.rev.read().clone(),
        });
        *KEPT.write() = kept;
    });
    use_drop(|| {
        if KEPT.peek().is_none() {
            ask_before_leaving(false);
        }
    });
    let mut deploying = use_signal(|| false);
    let mut deploy_error = use_signal(|| None::<DeployError>);
    let mut leaving = use_signal(|| false);
    let deploy = move |_| async move {
        if deploying() || !cx.can_close_all() {
            return;
        }
        deploying.set(true);
        deploy_error.set(None);
        let sent = cx.flows.peek().clone();
        let rev = cx.rev.peek().clone();
        match api::deploy(&sent, &rev).await {
            Ok(rev) => {
                cx.flows.with_mut(|f| flow::forget_credentials(f, &sent));
                let mut deployed = sent.clone();
                flow::forget_credentials(&mut deployed, &sent);
                cx.history.with_mut(|h| h.deployed(&cx.flows.peek()));
                cx.deployed.set(deployed);
                cx.rev.set(rev);
                leaving.set(false);
            }
            Err(e) => deploy_error.set(Some(e)),
        }
        deploying.set(false);
    };
    let back = move |_| {
        if !cx.can_close_all() {
            return;
        }
        if dirty() {
            leaving.set(true);
        } else {
            navigator().push(Route::Flows {});
        }
    };

    let state = load.read().clone();
    let tab = flow::tab(&cx.flows.read(), &flow.read());
    let (title, locked) = match (&state, tab) {
        (Some(Ok(())), Some(tab)) => tab,
        (Some(Ok(())), None) => {
            return rsx! {
                div { class: "flex min-h-screen flex-col items-center justify-center gap-4 bg-ground text-ink",
                    h1 { class: "text-xl font-semibold", {t!("editor-not-found")} }
                    Link { class: ui::BTN_SECONDARY, to: Route::Flows {}, {t!("not-found-back")} }
                }
            };
        }
        (other, _) => {
            let error = other.as_ref().and_then(|r| r.as_ref().err().cloned());
            return rsx! {
                div { class: "min-h-screen bg-ground p-6", LoadState { error, on_retry: move |_| load.restart() } }
            };
        }
    };
    let nodes = flow::nodes(&cx.flows.read(), &flow.read(), &cx.defs.read());
    let empty = nodes.is_empty();
    let groups = flow::groups(&cx.flows.read(), &flow.read(), &nodes);
    // A port of a subflow has no properties.
    let selected = cx
        .selected
        .read()
        .clone()
        .filter(|id| nodes.iter().any(|n| n.id == *id && n.port.is_none()) || groups.iter().any(|g| g.id == *id));
    let (tabs, _) = api::summarize(&cx.flows.read());
    let subflow = tabs.iter().any(|f| f.subflow && f.id == *flow.read());
    let unsaved = !cx.unsaved.read().is_empty();

    rsx! {
        div { class: "flex h-screen flex-col bg-ground text-ink font-sans",
            div { class: "flex min-h-14 shrink-0 flex-wrap items-center gap-2 border-b border-line bg-surface px-3 py-1.5",
                button { class: ui::BTN_GHOST, onclick: back,
                    icons::ArrowLeft { class: "h-4 w-4" }
                    {t!("editor-back")}
                }
                div { class: "h-5 w-px shrink-0 bg-line" }
                h1 { class: "sr-only", "{title}" }
                select {
                    class: "min-w-0 max-w-64 truncate rounded-md border border-line bg-surface px-2 py-1 text-base font-semibold focus-visible:outline-2 focus-visible:outline-signal",
                    aria_label: t!("editor-flow"),
                    disabled: unsaved,
                    title: if unsaved { t!("editor-unsaved") },
                    onchange: move |e| {
                        navigator().push(Route::Editor { flow: e.value() });
                    },
                    for f in tabs {
                        option { key: "{f.id}", value: "{f.id}", selected: f.id == *flow.read(),
                            if f.subflow {
                                {t!("editor-flow-subflow", name : f.name.clone())}
                            } else {
                                "{f.name}"
                            }
                        }
                    }
                }
                button {
                    class: ui::BTN_SECONDARY_SM,
                    title: t!("editor-flow-edit"),
                    aria_label: t!("editor-flow-edit"),
                    onclick: move |_| cx.open_config(flow()),
                    icons::Pencil { class: "h-4 w-4" }
                }
                for (subflow, label) in [(false, t!("flows-kind-tab")), (true, t!("flows-kind-subflow"))] {
                    button {
                        key: "{subflow}",
                        class: ui::BTN_SECONDARY_SM,
                        title: if subflow { t!("editor-new-subflow") } else { t!("editor-new-flow") },
                        aria_label: if subflow { t!("editor-new-subflow") } else { t!("editor-new-flow") },
                        onclick: move |_| {
                            if cx.can_close_all()
                                && let Some(id) = add_flow(cx, subflow)
                            {
                                nav.push(Route::Editor { flow: id });
                            }
                        },
                        icons::Plus { class: "h-4 w-4" }
                        "{label}"
                    }
                }
                if dirty() {
                    ui::StateMark { state: ui::State::Warn, label: t!("editor-dirty") }
                } else {
                    ui::StateMark { state: ui::State::Ok, label: t!("editor-deployed") }
                }
                div { class: "flex-1" }
                button {
                    class: ui::BTN_SECONDARY_SM,
                    title: t!("editor-undo"),
                    aria_label: t!("editor-undo"),
                    disabled: !cx.history.read().can_undo(),
                    onclick: move |_| travel.call(true),
                    icons::Undo2 { class: "h-4 w-4" }
                }
                button {
                    class: ui::BTN_SECONDARY_SM,
                    title: t!("editor-redo"),
                    aria_label: t!("editor-redo"),
                    disabled: !cx.history.read().can_redo(),
                    onclick: move |_| travel.call(false),
                    icons::Redo2 { class: "h-4 w-4" }
                }
                ConfigList { cx }
                button {
                    class: ui::BTN_SECONDARY_SM,
                    aria_expanded: show_debug(),
                    onclick: move |_| show_debug.toggle(),
                    icons::Monitor { class: "h-4 w-4" }
                    {t!("editor-debug")}
                    if debug_count > 0 {
                        span { class: "tabular-nums text-slate", "{debug_count}" }
                    }
                }
                EditorLink { class: ui::BTN_SECONDARY_SM, flow: flow(),
                    icons::ExternalLink { class: "h-4 w-4" }
                    {t!("nav-editor")}
                }
                button { class: ui::BTN_PRIMARY_SM, disabled: !dirty() || deploying(), onclick: deploy,
                    {t!("editor-deploy")}
                }
            }
            if leaving() && dirty() {
                Banner {
                    ui::StateMark { state: ui::State::Warn, label: t!("editor-leave") }
                    button { class: ui::BTN_SECONDARY_SM, onclick: move |_| leaving.set(false), {t!("editor-stay")} }
                    button {
                        class: ui::BTN_DANGER,
                        onclick: move |_| {
                            discard();
                            navigator().push(Route::Flows {});
                        },
                        {t!("editor-discard")}
                    }
                }
            }
            match deploy_error() {
                Some(DeployError::Conflict) => rsx! {
                    Banner {
                        ui::StateMark { state: ui::State::Alarm, label: t!("editor-conflict") }
                        button {
                            class: ui::BTN_DANGER,
                            onclick: move |_| {
                                deploy_error.set(None);
                                discard();
                                load.restart();
                            },
                            {t!("editor-reload")}
                        }
                    }
                },
                Some(DeployError::Other(detail)) => rsx! {
                    Banner {
                        ui::StateMark { state: ui::State::Alarm, label: t!("editor-deploy-failed", detail : detail) }
                    }
                },
                None => rsx! {},
            }
            if let Some(detail) = defs_error() {
                Banner {
                    ui::StateMark { state: ui::State::Warn, label: t!("editor-defs-failed", detail : detail) }
                }
            }
            if !(cx.comms.connected)() {
                Banner {
                    ui::StateMark { state: ui::State::Warn, label: t!("editor-offline") }
                }
            }
            if let Some(detail) = (cx.inject_error)() {
                Banner {
                    ui::StateMark { state: ui::State::Alarm, label: t!("editor-inject-failed", detail : detail) }
                }
            }
            if locked {
                Banner {
                    ui::StateMark { state: ui::State::Idle, label: t!("editor-locked") }
                }
            }
            div { class: "relative min-h-0 flex-1",
                Canvas { cx, flow, nodes: nodes.clone(), groups, locked, subflow, on_undo: move |undo| travel.call(undo) }
                if empty {
                    div { class: "pointer-events-none absolute inset-0 flex items-center justify-center",
                        p { class: "rounded-lg border border-line bg-surface px-4 py-2 text-sm text-slate", {t!("editor-empty")} }
                    }
                }
                if !locked && !cx.defs.read().is_empty() {
                    Palette { cx, flow }
                }
                if subflow && !locked {
                    PortBar { cx, flow, nodes }
                }
                if let Some(id) = selected {
                    Inspector { key: "{id}", cx, id: id.clone(), locked, open: cx.selected }
                }
                // After the inspector of the node, so over it. The draft of the node stays.
                if let Some(id) = (cx.config)() {
                    Inspector { key: "{id}", cx, id: id.clone(), locked: false, open: cx.config }
                }
            }
            if show_debug() {
                DebugPanel { cx, flow }
            }
        }
    }
}

#[component]
fn Banner(children: Element) -> Element {
    rsx! {
        div { class: "flex shrink-0 flex-wrap items-center gap-3 border-b border-line bg-surface px-4 py-2", role: "status", {children} }
    }
}

/// The last messages of all `debug` nodes, the newest first, as the Editor shows them.
#[component]
fn DebugPanel(mut cx: Cx, flow: ReadSignal<String>) -> Element {
    let debug = cx.comms.debug.read();
    let messages: Vec<_> = debug.iter().rev().cloned().collect();
    let empty = messages.is_empty();
    let names = flow::nodes(&cx.flows.read(), &flow.read(), &[]);
    rsx! {
        section { class: "flex h-64 shrink-0 flex-col border-t border-line bg-surface", aria_label: t!("editor-debug"),
            div { class: "flex items-center justify-between border-b border-line px-4 py-2",
                h2 { class: "text-sm font-semibold", {t!("editor-debug")} }
                button {
                    class: ui::BTN_GHOST,
                    disabled: empty,
                    onclick: move |_| cx.comms.debug.write().clear(),
                    icons::Trash2 { class: "h-4 w-4" }
                    {t!("editor-debug-clear")}
                }
            }
            if empty {
                p { class: "p-4 text-sm text-slate", {t!("editor-debug-empty")} }
            } else {
                ul { class: "min-h-0 flex-1 overflow-y-auto",
                    for m in messages {
                        li { key: "{m.seq}", class: "border-b border-line px-4 py-2 text-xs last:border-0",
                            div { class: "flex flex-wrap items-center gap-3 text-slate",
                                span { class: "tabular-nums", "{m.time}" }
                                // A node of another flow is not on this canvas.
                                if let Some(node) = names.iter().find(|n| n.id == m.id) {
                                    button {
                                        class: "font-medium text-signal hover:underline focus-visible:outline-2 focus-visible:outline-signal",
                                        onclick: {
                                            let id = m.id.clone();
                                            move |_| {
                                                cx.select(&id);
                                            }
                                        },
                                        "{node.name}"
                                    }
                                } else {
                                    span { class: "font-medium", if m.name.is_empty() { "{m.id}" } else { "{m.name}" } }
                                }
                                if !m.property.is_empty() {
                                    code { class: "font-mono", "msg.{m.property}" }
                                }
                                span { "{m.format}" }
                            }
                            pre { class: "mt-1 max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-ink", "{m.text()}" }
                        }
                    }
                }
            }
        }
    }
}

/// Shows all nodes.
fn fit(mut cx: Cx, nodes: &[NodeView]) {
    if let Some((pan, zoom)) = canvas_rect().and_then(|r| flow::fit(nodes, r.2, r.3)) {
        cx.pan.set(pan);
        cx.zoom.set(zoom);
    }
}

#[component]
fn Canvas(
    mut cx: Cx,
    flow: ReadSignal<String>,
    nodes: ReadSignal<Vec<NodeView>>,
    groups: Vec<GroupView>,
    locked: bool,
    subflow: bool,
    /// `true` to undo, `false` to redo.
    on_undo: EventHandler<bool>,
) -> Element {
    let (pan, zoom) = ((cx.pan)(), (cx.zoom)());
    // The first gesture stops the automatic fit.
    let mut touched = use_signal(|| false);
    use_effect(move || {
        if *cx.gesture.read() != Gesture::Idle {
            touched.set(true);
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    use_future(move || async move {
        let mut rects = document::eval(CANVAS_JS);
        while let Ok(rect) = rects.recv().await {
            *CANVAS_RECT.write() = Some(rect);
            if !*touched.peek() {
                fit(cx, &nodes.peek());
            }
        }
    });
    let list = nodes.read();
    // The wires with their two ends, and the wire that the user draws.
    let mut wires: Vec<(Wire, String)> = Vec::new();
    for node in list.iter() {
        for (port, targets) in node.wires.iter().enumerate() {
            for target in targets.iter().filter_map(|t| list.iter().find(|n| n.id == *t)) {
                let path = graph_style::link_h(node.output(port), target.input());
                wires.push(((node.id.clone(), port, target.id.clone()), path));
            }
        }
    }
    let drawn = match &*cx.gesture.read() {
        Gesture::Wire { id, port, at } => list
            .iter()
            .find(|n| n.id == *id)
            .map(|n| graph_style::link_h(n.output(*port), flow::to_graph(*at, pan, zoom))),
        _ => None,
    };
    let on_move = move |e: PointerEvent| {
        let Some(p) = canvas_point(e.client_coordinates()) else { return };
        let gesture = cx.gesture.peek().clone();
        match gesture {
            Gesture::Idle => {}
            Gesture::Pan { from, pan } => cx.pan.set((pan.0 + p.0 - from.0, pan.1 + p.1 - from.1)),
            Gesture::Drag { id, grab, .. } => {
                let g = flow::to_graph(p, pan, zoom);
                let (x, y) = (flow::snap(g.0 - grab.0), flow::snap(g.1 - grab.1));
                // A click without a move must not make the flow dirty.
                if nodes.peek().iter().any(|n| n.id == id && (flow::snap(n.x), flow::snap(n.y)) != (x, y)) {
                    cx.flows.with_mut(|f| flow::move_node(f, &id, x, y));
                    cx.gesture.set(Gesture::Drag { id, grab, moved: true });
                }
            }
            Gesture::DragGroup { id, last } => {
                let g = flow::to_graph(p, pan, zoom);
                let by = (flow::snap(g.0 - last.0), flow::snap(g.1 - last.1));
                if by != (0.0, 0.0) {
                    cx.flows.with_mut(|f| flow::move_group(f, &id, by));
                    cx.gesture.set(Gesture::DragGroup { id, last: (last.0 + by.0, last.1 + by.1) });
                }
            }
            Gesture::Wire { id, port, .. } => cx.gesture.set(Gesture::Wire { id, port, at: p }),
        }
    };
    let on_up = move |_: PointerEvent| {
        let gesture = cx.gesture.replace(Gesture::Idle);
        // As in the Editor, a node that the user drops in a group joins it.
        if let Gesture::Drag { id, moved: true, .. } = &gesture {
            let group = flow::group_to_join(&cx.flows.peek(), &flow.peek(), id);
            if let Some(group) = group {
                cx.flows.with_mut(|f| flow::join_group(f, id, &group));
            }
        }
        if let Gesture::Wire { id, port, at } = gesture {
            let nodes = nodes.peek();
            let target = flow::node_at(&nodes, flow::to_graph(at, pan, zoom)).filter(|n| n.has_input);
            if let Some(target) = target {
                let there = nodes.iter().any(|n| n.id == id && n.wires[port].contains(&target.id));
                if !there {
                    cx.flows.with_mut(|f| flow::toggle_wire(f, &id, port, &target.id));
                }
            }
        }
    };
    let on_wheel = move |e: WheelEvent| {
        e.prevent_default();
        touched.set(true);
        let Some(p) = canvas_point(e.client_coordinates()) else { return };
        let factor = if e.delta().strip_units().y < 0.0 { 1.1 } else { 1.0 / 1.1 };
        let new = (zoom * factor).clamp(flow::ZOOM_MIN, flow::ZOOM_MAX);
        cx.pan.set(flow::zoom_pan(p, pan, zoom, new));
        cx.zoom.set(new);
    };
    let on_key = move |e: KeyboardEvent| match e.key() {
        Key::Named(NamedKey::Escape) if cx.can_close_all() => {
            cx.selected.set(None);
            cx.selected_wire.set(None);
        }
        Key::Character(key) if e.modifiers().ctrl() || e.modifiers().meta() => {
            let undo = match (key.to_lowercase().as_str(), e.modifiers().shift()) {
                ("z", shift) => !shift,
                ("y", _) => false,
                _ => return,
            };
            e.prevent_default();
            on_undo.call(undo);
        }
        Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) if !locked && cx.can_close_all() => {
            if let Some((from, port, to)) = cx.selected_wire.take() {
                cx.flows.with_mut(|f| flow::toggle_wire(f, &from, port, &to));
            } else if let Some(id) = cx.selected.take() {
                cx.flows.with_mut(|f| flow::remove_node(f, &id));
            }
        }
        _ => {}
    };
    rsx! {
        svg {
            id: CANVAS,
            class: "absolute inset-0 h-full w-full touch-none select-none outline-none",
            tabindex: "0",
            // The canvas gets its size when the style sheet is there, which can be after the mount.
            onresize: move |_| {
                if !*touched.peek() {
                    fit(cx, &nodes.peek());
                }
            },
            onpointerdown: move |e| {
                if cx.can_close_all() {
                    cx.config.set(None);
                    cx.selected.set(None);
                    cx.selected_wire.set(None);
                }
                if let Some(from) = canvas_point(e.client_coordinates()) {
                    cx.gesture.set(Gesture::Pan { from, pan });
                }
            },
            onpointermove: on_move,
            onpointerup: on_up,
            onpointerleave: move |_| cx.gesture.set(Gesture::Idle),
            onwheel: on_wheel,
            onkeydown: on_key,
            defs {
                pattern { id: "flow-grid", width: "20", height: "20", "patternUnits": "userSpaceOnUse",
                    circle { cx: "1", cy: "1", r: "1", fill: "var(--color-line-strong)" }
                }
            }
            rect { width: "100%", height: "100%", fill: "url(#flow-grid)" }
            g { transform: "translate({pan.0} {pan.1}) scale({zoom})",
                for group in groups {
                    Group { key: "{group.id}", cx, group: group.clone(), locked }
                }
                for (wire, d) in wires {
                    WirePath { key: "{wire.0}-{wire.1}-{wire.2}", cx, wire: wire.clone(), d }
                }
                if let Some(d) = drawn {
                    path { d, fill: "none", stroke: graph_style::LINK_ACTIVE, "stroke-width": "2", "stroke-dasharray": "6 4", "pointer-events": "none" }
                }
                for node in list.iter() {
                    Node { key: "{node.id}", cx, node: node.clone(), locked, subflow }
                }
            }
        }
        button {
            class: "absolute bottom-3 left-3 {ui::BTN_SECONDARY_SM}",
            onclick: move |_| fit(cx, &nodes.peek()),
            icons::Maximize { class: "h-4 w-4" }
            {t!("editor-fit")}
        }
    }
}

/// The outline of the box that has the keyboard focus.
const FOCUS_RING: &str = "group-focus-visible:stroke-signal group-focus-visible:[stroke-width:3]";

/// Enter or Space opens the node or the group that has the focus.
fn on_open_key(e: KeyboardEvent, cx: Cx, id: &str) {
    if e.key() == Key::Named(NamedKey::Enter) || e.key() == Key::Character(" ".into()) {
        e.prevent_default();
        cx.select(id);
    }
}

/// The box of a group, under its nodes.
#[component]
fn Group(mut cx: Cx, group: GroupView, locked: bool) -> Element {
    let selected = cx.selected.read().as_deref() == Some(group.id.as_str());
    let id = group.id.clone();
    let stroke = group.stroke.clone().unwrap_or_else(|| "var(--color-line-strong)".to_owned());
    rsx! {
        g {
            transform: "translate({group.at.0} {group.at.1})",
            class: "group outline-none",
            role: "button",
            tabindex: "0",
            "aria-label": "{group.name} (group)",
            style: if locked { "cursor: pointer" } else { "cursor: grab" },
            onkeydown: {
                let id = id.clone();
                move |e| on_open_key(e, cx, &id)
            },
            onpointerdown: move |e| {
                e.stop_propagation();
                if !cx.select(&id) {
                    return;
                }
                if let Some(p) = canvas_point(e.client_coordinates()).filter(|_| !locked) {
                    let last = flow::to_graph(p, (cx.pan)(), (cx.zoom)());
                    cx.gesture.set(Gesture::DragGroup { id: id.clone(), last });
                }
            },
            rect {
                class: FOCUS_RING,
                width: "{group.size.0}",
                height: "{group.size.1}",
                rx: "{graph_style::NODE_RADIUS}",
                fill: group.fill.clone().unwrap_or_else(|| "var(--color-surface)".to_owned()),
                "fill-opacity": "0.4",
                stroke: if selected { graph_style::LINK_ACTIVE.to_owned() } else { stroke },
                "stroke-width": if selected { "2" } else { "1" },
            }
            text { x: "12", y: "20", "font-size": "12", "font-weight": "600", fill: "var(--color-slate)", {short(&group.name, (group.size.0 / 8.0) as usize)} }
        }
    }
}

/// A wire: a wide path that takes the click, and the visible one.
#[component]
fn WirePath(mut cx: Cx, wire: Wire, d: String) -> Element {
    let selected = cx.selected_wire.read().as_ref() == Some(&wire);
    rsx! {
        path {
            d: "{d}",
            fill: "none",
            stroke: "transparent",
            "stroke-width": "12",
            "pointer-events": "stroke",
            style: "cursor: pointer",
            onpointerdown: move |e| {
                e.stop_propagation();
                if cx.can_close_all() {
                    cx.config.set(None);
                    cx.selected.set(None);
                    cx.selected_wire.set(Some(wire.clone()));
                }
            },
        }
        path {
            d: "{d}",
            fill: "none",
            stroke: if selected { graph_style::LINK_ACTIVE } else { graph_style::LINK_STROKE },
            "stroke-width": if selected { "2.5" } else { "1.5" },
            "stroke-linecap": "round",
            "pointer-events": "none",
        }
    }
}

/// `text` cut to `max` characters.
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    text.chars().take(max - 1).chain(['…']).collect()
}

#[component]
fn Node(mut cx: Cx, node: NodeView, locked: bool, subflow: bool) -> Element {
    let selected = cx.selected.read().as_deref() == Some(node.id.as_str());
    let height = node.height();
    let category = cx.defs.read().iter().find(|d| d.kind == node.kind).map(|d| d.category.clone()).unwrap_or_default();
    let family = family(node.has_input, node.wires.len(), &category);
    let (id, x, y) = (node.id.clone(), node.x, node.y);
    let ports: Vec<(usize, f64)> = (0..node.wires.len()).map(|p| (p, node.port_y(p))).collect();
    let tile_y = (height - 28.0) / 2.0;
    let status = cx.comms.status.read().get(&node.id).and_then(comms::status);
    let port_name = node.port.map(port_name);
    rsx! {
        g {
            transform: "translate({node.left()} {node.top()})",
            opacity: if node.disabled { "0.5" } else { "1" },
            // The start button is not in it: a button has no button inside.
            g {
            class: "group outline-none",
            role: "button",
            tabindex: "0",
            "aria-label": if let Some(name) = &port_name { "{name}" } else { "{node.name} ({node.title})" },
            style: if locked { "cursor: pointer" } else { "cursor: grab" },
            onkeydown: {
                let id = id.clone();
                move |e| on_open_key(e, cx, &id)
            },
            onpointerdown: move |e| {
                e.stop_propagation();
                if !cx.select(&id) {
                    return;
                }
                if let Some(p) = canvas_point(e.client_coordinates()).filter(|_| !locked) {
                    let g = flow::to_graph(p, (cx.pan)(), (cx.zoom)());
                    cx.gesture.set(Gesture::Drag { id: id.clone(), grab: (g.0 - x, g.1 - y), moved: false });
                }
            },
            title {
                if let Some(name) = &port_name {
                    "{name}"
                } else {
                    "{node.name} ({node.title})"
                }
            }
            rect {
                class: FOCUS_RING,
                width: "{node.width()}",
                height: "{height}",
                rx: "{graph_style::NODE_RADIUS}",
                fill: graph_style::NODE_FILL,
                stroke: if selected { graph_style::LINK_ACTIVE } else { graph_style::NODE_STROKE },
                "stroke-width": if selected { "2" } else { "1" },
            }
            if let Some(name) = &port_name {
                text { x: "{node.width() / 2.0}", y: "{height / 2.0 + 4.0}", "text-anchor": "middle", "font-size": "12", "font-weight": "600", fill: "var(--color-slate)", "{name}" }
            } else {
            rect { x: "10", y: "{tile_y}", width: "28", height: "28", rx: "5", fill: family.soft() }
            svg { x: "16", y: "{tile_y + 6.0}", width: "16", height: "16", style: "color: {family.color()}", {icon(family)} }
            text { x: "46", y: "{height / 2.0 - 3.0}", "font-size": "12", "font-weight": "600", fill: "var(--color-ink)", {short(&node.name, 19)} }
            text { x: "46", y: "{height / 2.0 + 12.0}", "font-size": "10", fill: "var(--color-slate)", {short(&node.title, 22)} }
            }
            if let Some(status) = status {
                if let Some(fill) = status.fill {
                    circle { cx: "10", cy: "{height + 11.0}", r: "3.5", fill: if status.ring { "none" } else { fill }, stroke: fill, "stroke-width": "2" }
                }
                text { x: if status.fill.is_some() { "20" } else { "6" }, y: "{height + 14.5}", "font-size": "10", fill: "var(--color-slate)", {short(&status.text, 30)} }
            }
            if node.has_input {
                circle { cx: "0", cy: "{height / 2.0}", r: "4", fill: graph_style::NODE_FILL, stroke: graph_style::LINK_STROKE, "stroke-width": "1.5" }
            }
            for (port, port_y) in ports {
                // The transparent ring makes the port easier to take.
                circle {
                    key: "{port}",
                    cx: "{node.width()}",
                    cy: "{port_y}",
                    r: "4",
                    fill: family.color(),
                    stroke: "transparent",
                    "stroke-width": "12",
                    "pointer-events": "all",
                    style: "cursor: crosshair",
                    onpointerdown: {
                        let id = node.id.clone();
                        move |e: PointerEvent| {
                            e.stop_propagation();
                            if let Some(at) = canvas_point(e.client_coordinates()).filter(|_| !locked) {
                                cx.gesture.set(Gesture::Wire { id: id.clone(), port, at });
                            }
                        }
                    },
                }
            }
            }
            // The nodes of a subflow run in the nodes that use it, so this one cannot start.
            if node.kind == "inject" && !subflow {
                InjectButton { cx, id: node.id.clone(), disabled: node.disabled, y: (height - 24.0) / 2.0 }
            }
        }
    }
}

fn port_name(port: Port) -> String {
    match port {
        Port::Input => t!("editor-port-input"),
        Port::Output(i) => t!("editor-port-output", number : i + 1),
        Port::Status => t!("editor-port-status"),
    }
}

/// The buttons that add a port to the open subflow, or remove the selected one.
#[component]
fn PortBar(mut cx: Cx, flow: ReadSignal<String>, nodes: Vec<NodeView>) -> Element {
    let has = |port: Port| nodes.iter().any(|n| n.port == Some(port));
    let selected = cx.selected.read().clone().filter(|id| nodes.iter().any(|n| n.id == *id && n.port.is_some()));
    // The input is on the left of the nodes. The others are on the right, one below the other.
    let y = nodes.iter().map(|n| n.y).reduce(f64::min).unwrap_or(100.0);
    let min_x = nodes.iter().map(|n| n.left()).fold(200.0, f64::min) - 100.0;
    let max_x = nodes.iter().map(|n| n.left() + n.width()).fold(200.0, f64::max) + 100.0;
    let column = nodes.iter().find(|n| n.port.is_some_and(|p| p != Port::Input)).map_or(max_x, |n| n.x);
    let (left, right) = (flow::free_place(&nodes, (min_x, y)), flow::free_place(&nodes, (column, y)));
    let mut add = move |port: Port, at: (f64, f64)| cx.flows.with_mut(|f| flow::add_port(f, &flow.peek(), port, at));
    rsx! {
        div { class: "absolute left-20 top-5 flex flex-wrap gap-2",
            button { class: ui::BTN_SECONDARY_SM, disabled: has(Port::Input), onclick: move |_| add(Port::Input, left),
                icons::Plus { class: "h-4 w-4" }
                {t!("editor-port-input")}
            }
            button { class: ui::BTN_SECONDARY_SM, onclick: move |_| add(Port::Output(0), right),
                icons::Plus { class: "h-4 w-4" }
                {t!("editor-port-add-output")}
            }
            button { class: ui::BTN_SECONDARY_SM, disabled: has(Port::Status), onclick: move |_| add(Port::Status, right),
                icons::Plus { class: "h-4 w-4" }
                {t!("editor-port-status")}
            }
            if let Some(id) = selected {
                button {
                    class: ui::BTN_DANGER,
                    onclick: move |_| {
                        cx.selected.set(None);
                        cx.flows.with_mut(|f| flow::remove_node(f, &id));
                    },
                    icons::Trash2 { class: "h-4 w-4" }
                    {t!("editor-port-remove")}
                }
            }
        }
    }
}

/// Starts an `inject` node. As in the Editor, the node must be deployed first.
#[component]
fn InjectButton(mut cx: Cx, id: String, disabled: bool, y: f64) -> Element {
    let ready = !disabled && flow::is_deployed(&cx.flows.read(), &cx.deployed.read(), &id);
    let start = use_callback(move |()| {
        let id = id.clone();
        if ready {
            spawn(async move { cx.inject_error.set(api::inject(&id).await.err()) });
        }
    });
    let label = if ready { t!("editor-inject") } else { t!("editor-inject-deploy") };
    rsx! {
        g {
            class: "group outline-none",
            transform: "translate(-32 {y})",
            role: "button",
            tabindex: "0",
            "aria-label": "{label}",
            "aria-disabled": "{!ready}",
            opacity: if ready { "1" } else { "0.5" },
            style: if ready { "cursor: pointer" } else { "cursor: not-allowed" },
            onpointerdown: move |e| e.stop_propagation(),
            onclick: move |_| start.call(()),
            onkeydown: move |e| {
                if e.key() == Key::Named(NamedKey::Enter) || e.key() == Key::Character(" ".into()) {
                    e.prevent_default();
                    start.call(());
                }
            },
            title { "{label}" }
            rect { class: "group-focus-visible:stroke-2 group-active:opacity-60", width: "24", height: "24", rx: "5", fill: Family::Source.soft(), stroke: Family::Source.color() }
            svg { x: "6", y: "6", width: "12", height: "12", style: "color: {Family::Source.color()}", icons::Play { class: "h-3 w-3" } }
        }
    }
}

/// The `+` button and the list of node types, by category.
#[component]
fn Palette(mut cx: Cx, flow: ReadSignal<String>) -> Element {
    let mut open = use_signal(|| false);
    let mut filter = use_signal(String::new);
    let ghost = use_signal(|| None::<Ghost>);
    // `drop`: the point of the screen where the user drops the item.
    let mut add = move |def: NodeDef, drop: Option<(f64, f64)>| {
        let Some(rect) = canvas_rect() else { return };
        let point = match drop {
            Some(p) => (p.0 - rect.0, p.1 - rect.1),
            // The middle of the visible part of the canvas.
            None => (rect.2 / 2.0, rect.3 / 2.0),
        };
        if !(0.0..=rect.2).contains(&point.0) || !(0.0..=rect.3).contains(&point.1) || !cx.can_close_all() {
            return;
        }
        let Some(id) = new_id() else { return };
        let mut at = flow::to_graph(point, (cx.pan)(), (cx.zoom)());
        if drop.is_some() {
            at = (flow::snap(at.0), flow::snap(at.1));
        } else {
            at = flow::free_place(&flow::nodes(&cx.flows.peek(), &flow.peek(), &[]), at);
        }
        cx.flows.with_mut(|f| {
            flow::add_node(f, &def, id.clone(), &flow.peek(), at);
            if drop.is_some()
                && let Some(group) = flow::group_to_join(f, &flow.peek(), &id)
            {
                flow::join_group(f, &id, &group);
            }
        });
        cx.select(&id);
        open.set(false);
    };
    let needle = filter.read().trim().to_lowercase();
    let mut groups: Vec<(String, Vec<NodeDef>)> = Vec::new();
    let subflows = flow::subflow_defs(&cx.flows.read(), &flow.read());
    for def in subflows.iter().chain(cx.defs.read().iter()) {
        let found = [def.title(), &def.kind].iter().any(|name| name.to_lowercase().contains(&needle));
        // `config` nodes have no place on a flow, and `unknown` stands for a missing type.
        if ["", "config", "unknown"].contains(&def.category.as_str()) || !found {
            continue;
        }
        match groups.iter_mut().find(|(c, _)| *c == def.category) {
            Some((_, defs)) => defs.push(def.clone()),
            None => groups.push((def.category.clone(), vec![def.clone()])),
        }
    }
    rsx! {
        div { class: "absolute left-4 top-4",
            button {
                class: ui::BTN_FAB,
                title: t!("editor-add"),
                aria_label: t!("editor-add"),
                aria_expanded: open(),
                onclick: move |_| open.toggle(),
                icons::Plus { class: "h-5 w-5" }
            }
            if open() {
                div {
                    class: "{ui::PANEL} absolute left-0 top-14 flex max-h-[70vh] w-72 flex-col shadow-xl",
                    // It is over the canvas, so it goes away during a drag. The item in it still gets the events.
                    class: if ghost.read().is_some() { "opacity-0" },
                    onkeydown: move |e| {
                        if e.key() == Key::Named(NamedKey::Escape) {
                            open.set(false);
                        }
                    },
                    div { class: "border-b border-line p-3",
                        input {
                            class: ui::INPUT,
                            r#type: "search",
                            autofocus: true,
                            placeholder: t!("editor-search"),
                            aria_label: t!("editor-search"),
                            value: "{filter}",
                            oninput: move |e| filter.set(e.value()),
                        }
                    }
                    div { class: "overflow-y-auto p-2",
                        for (category, defs) in groups {
                            div { key: "{category}", class: "mb-2",
                                p { class: "px-2 py-1 text-xs font-medium text-slate", "{category}" }
                                for def in defs {
                                    PaletteItem {
                                        key: "{def.kind}",
                                        def: def.clone(),
                                        ghost,
                                        on_add: move |(def, drop)| add(def, drop),
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(ghost) = &*ghost.read() {
                div {
                    class: "{ui::PANEL} pointer-events-none fixed z-20 truncate px-3 py-2 text-sm font-medium shadow-xl",
                    style: "left: {ghost.at.0}px; top: {ghost.at.1}px; width: {flow::NODE_W * (cx.zoom)()}px; transform: translate(-50%, -50%)",
                    "{ghost.name}"
                }
            }
        }
    }
}

/// The item of the palette that the user drags, at a point of the screen.
#[derive(Clone, PartialEq)]
struct Ghost {
    name: String,
    at: (f64, f64),
}

/// The element under the pointer gets all the events of the pointer until its end.
fn capture(_e: &PointerEvent) {
    #[cfg(target_arch = "wasm32")]
    {
        use dioxus::web::WebEventExt;
        use web_sys::wasm_bindgen::JsCast;
        let e = _e.as_web_event();
        if let Some(target) = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
            let _ = target.set_pointer_capture(e.pointer_id());
        }
    }
    // `desktop::HEAD` keeps the element.
    #[cfg(not(target_arch = "wasm32"))]
    let _ = document::eval(&format!("window.pnexPointerTarget?.setPointerCapture({});", _e.pointer_id()));
}

/// A click adds the node in the middle, a drag adds it where the user drops it.
#[component]
fn PaletteItem(
    def: NodeDef,
    mut ghost: Signal<Option<Ghost>>,
    on_add: EventHandler<(NodeDef, Option<(f64, f64)>)>,
) -> Element {
    /// The pixels that make a drag of a click.
    const START: f64 = 8.0;
    let mut from = use_signal(|| None::<(f64, f64)>);
    // The browser sends a click after a drag too.
    let mut dragged = use_signal(|| false);
    let family = family(def.inputs > 0, def.outputs, &def.category);
    let name = def.title().to_owned();
    let point = |e: &PointerEvent| (e.client_coordinates().x, e.client_coordinates().y);
    rsx! {
        button {
            // On a touch screen, a vertical move scrolls the list.
            class: "flex w-full touch-pan-y select-none items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-sm hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal",
            title: "{def.kind}",
            onpointerdown: move |e| {
                dragged.set(false);
                if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                    capture(&e);
                    from.set(Some(point(&e)));
                }
            },
            onpointermove: {
                let name = name.clone();
                move |e| {
                    let (Some(from), at) = (*from.peek(), point(&e)) else { return };
                    if ghost.peek().is_some() || (at.0 - from.0).hypot(at.1 - from.1) > START {
                        ghost.set(Some(Ghost { name: name.clone(), at }));
                    }
                }
            },
            onpointerup: {
                let def = def.clone();
                move |e| {
                    from.set(None);
                    if ghost.take().is_some() {
                        dragged.set(true);
                        on_add.call((def.clone(), Some(point(&e))));
                    }
                }
            },
            onpointercancel: move |_| {
                from.set(None);
                ghost.set(None);
            },
            onclick: move |_| {
                if !dragged.replace(false) {
                    on_add.call((def.clone(), None));
                }
            },
            span { class: "flex h-7 w-7 shrink-0 items-center justify-center rounded-md {family.tile_class()}", {icon(family)} }
            "{name}"
        }
    }
}

/// The name of a type for the user.
fn type_title(defs: &[NodeDef], kind: &str) -> String {
    match defs.iter().find(|d| d.kind == kind) {
        Some(NodeDef { connector: Some(c), .. }) if c.is_account() => {
            t!("editor-connector-account-of", name : c.name.clone())
        }
        Some(def) => def.title().to_owned(),
        None => kind.to_owned(),
    }
}

/// The name of a configuration node. An Account without a name has the name of its service, as in the Editor.
fn config_name(defs: &[NodeDef], node: &ConfigNode) -> String {
    let connector = defs.iter().find(|d| d.kind == node.kind).and_then(|d| d.connector.clone());
    connector.filter(|_| node.name == node.id).map_or_else(|| node.name.clone(), |c| c.name.clone())
}

/// The button and the list of all configuration nodes, also those that no node uses.
#[component]
fn ConfigList(mut cx: Cx) -> Element {
    let mut open = use_signal(|| false);
    let nodes = flow::config_nodes(&cx.flows.read());
    rsx! {
        div {
            class: "relative",
            onkeydown: move |e| {
                if e.key() == Key::Named(NamedKey::Escape) {
                    open.set(false);
                }
            },
            button { class: ui::BTN_SECONDARY_SM, aria_expanded: open(), onclick: move |_| open.toggle(),
                icons::SlidersHorizontal { class: "h-4 w-4" }
                {t!("editor-config")}
            }
            if open() {
                div { class: "{ui::PANEL} absolute right-0 top-10 z-10 max-h-[70vh] w-80 overflow-y-auto p-2 shadow-xl",
                    button {
                        class: "{ui::BTN_SECONDARY_SM} mb-2 w-full",
                        onclick: move |_| {
                            if !cx.can_close(&[cx.config.peek().clone()]) {
                                return;
                            }
                            let old = flow::config_nodes(&cx.flows.peek()).into_iter().find(|n| n.kind == "global-config");
                            let id = match old {
                                Some(node) => node.id,
                                None => {
                                    let def = cx.defs.peek().iter().find(|d| d.kind == "global-config").cloned();
                                    let (Some(def), Some(new)) = (def, new_id()) else { return };
                                    cx.flows.with_mut(|f| flow::add_config_node(f, &def, &new));
                                    new
                                }
                            };
                            cx.config.set(Some(id));
                            open.set(false);
                        },
                        {t!("editor-global-env")}
                    }
                    if nodes.is_empty() {
                        p { class: "p-2 text-sm text-slate", {t!("editor-config-empty")} }
                    }
                    for n in nodes {
                        button {
                            key: "{n.id}",
                            class: "flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-left text-sm hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal",
                            onclick: {
                                let id = n.id.clone();
                                move |_| {
                                    cx.open_config(id.clone());
                                    open.set(false);
                                }
                            },
                            span { class: "min-w-0 flex-1",
                                span { class: "block truncate", {config_name(&cx.defs.read(), &n)} }
                                span { class: "block text-xs text-slate", {type_title(&cx.defs.read(), &n.kind)} }
                            }
                            span { class: "shrink-0 text-xs text-slate", {t!("editor-config-users", count : n.users)} }
                        }
                    }
                }
            }
        }
    }
}

/// The credentials of a node. They are not in the flows, so they have their own request and draft.
#[component]
fn CredentialFields(
    cx: Cx,
    id: ReadSignal<String>,
    kind: ReadSignal<String>,
    locked: bool,
    mut new: Signal<Map<String, Value>>,
    /// The credentials to show, with their labels. `None`: all.
    #[props(default)]
    only: Option<Vec<(String, String)>>,
) -> Element {
    // A deploy changes the revision, and the answer with it.
    let saved = use_resource(move || async move {
        cx.rev.read();
        api::credentials(&kind(), &id()).await
    });
    let fields = flow::credential_fields(cx.defs.read().iter().find(|d| d.kind == *kind.read()));
    let fields: Vec<_> = match only {
        None => fields.into_iter().map(|f| (f, None)).collect(),
        Some(only) => {
            let own =
                |(key, label): (String, String)| Some((fields.iter().find(|f| f.key == key)?.clone(), Some(label)));
            only.into_iter().filter_map(own).collect()
        }
    };
    if fields.is_empty() {
        return rsx! {};
    }
    let saved = match &*saved.read() {
        None => return rsx! {},
        // Without the saved values, an edit is blind.
        Some(Err(e)) => {
            return rsx! {
                p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-credentials-failed", detail : e.clone())} }
            };
        }
        Some(Ok(saved)) => saved.clone(),
    };
    let pending = flow::credentials(&cx.flows.read(), &id.read());
    rsx! {
        h3 { class: "border-t border-line pt-4 text-sm font-semibold", {t!("editor-credentials")} }
        for (field, label) in fields {
            PropertyField {
                cx,
                key: "{field.key}",
                node: id(),
                name: field.key.clone(),
                of: kind(),
                label,
                kind: field.kind.clone(),
                value: {
                    // As in the Editor, this mark stands for a saved password.
                    let mark = saved.get(&format!("has_{}", field.key)).filter(|v| **v == true).map(|_| Value::from(flow::SAVED_SECRET));
                    let new = new.read().get(&field.key).cloned();
                    new.or(pending.get(&field.key).cloned()).or(mark).or(saved.get(&field.key).cloned()).unwrap_or("".into())
                },
                locked,
                on_change: move |value: Value| {
                    new.write().insert(field.key.clone(), value);
                },
            }
        }
        p { class: ui::FIELD_HELP, {t!("editor-credentials-help")} }
    }
}

/// One property of the form. A list or an object is JSON text, checked when the user leaves it.
#[component]
fn PropertyField(
    mut cx: Cx,
    node: String,
    name: String,
    /// The type of the node, for the words of its form.
    #[props(default)]
    of: String,
    /// The label, when it is not the one of the form of the Editor.
    #[props(default)]
    label: Option<String>,
    kind: FieldKind,
    value: Value,
    locked: bool,
    on_change: EventHandler<Value>,
    #[props(default)] on_move_row: EventHandler<RowMove>,
    #[props(default)] secrets: Option<Secrets>,
    /// The JSON text of the field is wrong, so the draft does not have it.
    #[props(default)]
    on_bad: EventHandler<bool>,
) -> Element {
    let mut bad = use_signal(|| None::<String>);
    let id = format!("{node}-{name}");
    let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    let (label, placeholder) = {
        let defs = cx.defs.read();
        let def = defs.iter().find(|d| d.kind == of);
        let label_of = |key: &str| def.and_then(|d| d.labels.get(key)).cloned();
        // The form of the Editor has the type and the value in one field, with one label.
        let typed = || {
            let value = name.strip_suffix("Type").or(name.strip_suffix("type"))?;
            Some(t!("editor-typed", label : label_of(value)?))
        };
        let tools = || matches!(kind, FieldKind::Nodes(_)).then(|| t!("editor-tools"));
        let label = label.or_else(|| label_of(&name)).or_else(typed).or_else(tools);
        (label, def.and_then(|d| d.placeholders.get(&name)).cloned())
    };
    let control = match kind {
        FieldKind::Bool => rsx! {
            input {
                id: "{id}",
                r#type: "checkbox",
                class: "h-4 w-4 accent-signal",
                disabled: locked,
                checked: value == true,
                onchange: move |e| on_change.call(e.checked().into()),
            }
        },
        FieldKind::Number => rsx! {
            input {
                id: "{id}",
                class: ui::INPUT,
                r#type: "number",
                step: "any",
                readonly: locked,
                value: "{text}",
                // An empty field gives an empty string, as in the Editor.
                onchange: move |e| on_change.call(serde_json::from_str(&e.value()).unwrap_or_else(|_| e.value().into())),
            }
        },
        FieldKind::Text => rsx! {
            input { id: "{id}", class: ui::INPUT, r#type: "text", placeholder, readonly: locked, value: "{text}", oninput: move |e| on_change.call(e.value().into()) }
        },
        FieldKind::Password => rsx! {
            input {
                id: "{id}",
                class: ui::INPUT,
                r#type: "password",
                autocomplete: "new-password",
                placeholder,
                readonly: locked,
                value: "{text}",
                oninput: move |e| on_change.call(e.value().into()),
            }
        },
        FieldKind::LongText => rsx! {
            textarea {
                id: "{id}",
                class: "{ui::INPUT} h-40 resize-y font-mono text-xs",
                spellcheck: "false",
                placeholder,
                readonly: locked,
                value: "{text}",
                oninput: move |e| on_change.call(e.value().into()),
            }
        },
        FieldKind::Config { kind, nodes } => {
            let current = value.as_str().unwrap_or_default().to_owned();
            let known = nodes.iter().any(|n| n.id == current);
            let def = cx.defs.read().iter().find(|d| d.kind == kind).cloned();
            let opened = current.clone();
            rsx! {
                div { class: "flex items-center gap-2",
                    select { id: "{id}", class: ui::INPUT, disabled: locked, onchange: move |e| on_change.call(e.value().into()),
                        option { value: "", selected: current.is_empty(), {t!("editor-config-none")} }
                        if !known && !current.is_empty() {
                            option { value: "{current}", selected: true, {t!("editor-config-missing", id : current.clone())} }
                        }
                        for n in nodes {
                            option { key: "{n.id}", value: "{n.id}", selected: n.id == current, {config_name(&cx.defs.read(), &n)} }
                        }
                    }
                    if known {
                        button {
                            class: ui::BTN_SECONDARY_SM,
                            title: t!("editor-config-edit"),
                            aria_label: t!("editor-config-edit"),
                            onclick: move |_| cx.config.set(Some(opened.clone())),
                            icons::Pencil { class: "h-4 w-4" }
                        }
                    }
                    if let Some(def) = def.filter(|_| !locked) {
                        button {
                            class: ui::BTN_SECONDARY_SM,
                            title: t!("editor-config-add"),
                            aria_label: t!("editor-config-add"),
                            onclick: move |_| {
                                let Some(new) = new_id() else { return };
                                cx.flows.with_mut(|f| flow::add_config_node(f, &def, &new));
                                on_change.call(new.clone().into());
                                cx.config.set(Some(new));
                            },
                            icons::Plus { class: "h-4 w-4" }
                        }
                    }
                }
            }
        }
        FieldKind::Choice(choices) => {
            let known = choices.iter().any(|(v, _)| *v == text);
            rsx! {
                select { id: "{id}", class: ui::INPUT, disabled: locked, onchange: move |e| on_change.call(e.value().into()),
                    if !known {
                        option { value: "{text}", selected: true, "{text}" }
                    }
                    for (choice, label) in choices {
                        option { key: "{choice}", value: "{choice}", selected: choice == text, "{label}" }
                    }
                }
            }
        }
        FieldKind::Nodes(nodes) => {
            let ids: Vec<String> = serde_json::from_value(value.clone()).unwrap_or_default();
            rsx! {
                div { id: "{id}", class: "flex flex-col gap-2", role: "group", aria_label: label.clone(),
                    if nodes.is_empty() {
                        p { class: "text-sm text-slate", {t!("editor-tools-empty")} }
                    }
                    for (node, name) in nodes.clone() {
                        label { key: "{node}", class: "flex items-center gap-2 text-sm",
                            input {
                                r#type: "checkbox",
                                class: "h-4 w-4 accent-signal",
                                disabled: locked,
                                checked: ids.contains(&node),
                                onchange: {
                                    let (ids, nodes) = (ids.clone(), nodes.clone());
                                    // The ids in the order of the list, as in the Editor.
                                    move |e: FormEvent| {
                                        let on = |id: &str| if id == node { e.checked() } else { ids.iter().any(|i| i == id) };
                                        let new: Vec<_> = nodes.iter().map(|(id, _)| id.clone()).filter(|id| on(id)).collect();
                                        on_change.call(new.into());
                                    }
                                },
                            }
                            "{name}"
                        }
                    }
                }
            }
        }
        FieldKind::Rows(rows) => rsx! {
            RowsField { cx, id: id.clone(), of: of.clone(), rows, value: value.clone(), locked, on_change, on_move: on_move_row, secrets: secrets.clone(), }
        },
        FieldKind::Json => rsx! {
            textarea {
                id: "{id}",
                class: "{ui::INPUT} h-28 resize-y font-mono text-xs",
                spellcheck: "false",
                readonly: locked,
                initial_value: serde_json::to_string_pretty(&value).unwrap_or_default(),
                onchange: move |e| match serde_json::from_str(&e.value()) {
                    Ok(new) => {
                        bad.set(None);
                        on_bad.call(false);
                        on_change.call(new);
                    }
                    Err(e) => {
                        bad.set(Some(e.to_string()));
                        on_bad.call(true);
                    }
                },
            }
        },
    };
    rsx! {
        div {
            if let Some(label) = label {
                label { class: ui::FIELD_LABEL, r#for: "{id}", title: "{name}", "{label}" }
            } else {
                label { class: "{ui::FIELD_LABEL} font-mono", r#for: "{id}", "{name}" }
            }
            {control}
            if let Some(detail) = bad() {
                p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-properties-bad", detail : detail)} }
            }
        }
    }
}

/// The secrets of the environment variables of a node. They are not in the draft, which is text.
#[derive(Clone, PartialEq)]
struct Secrets {
    /// The names of those that the runtime has.
    saved: Vec<String>,
    /// Those that wait for a deploy.
    pending: Map<String, Value>,
    typed: Signal<Map<String, Value>>,
}

impl Secrets {
    fn new_value(&self, name: &str) -> Option<Value> {
        self.typed.read().get(name).or(self.pending.get(name)).cloned()
    }

    fn shown(&self, name: &str) -> String {
        match self.new_value(name) {
            Some(value) => value.as_str().unwrap_or_default().to_owned(),
            None if self.saved.iter().any(|n| n == name) => flow::SAVED_SECRET.to_owned(),
            None => String::new(),
        }
    }
}

/// A list as a table: the rules of `switch` and `change`, or the environment variables.
#[component]
fn RowsField(
    cx: Cx,
    id: String,
    of: String,
    rows: Rows,
    value: Value,
    locked: bool,
    on_change: EventHandler<Value>,
    on_move: EventHandler<RowMove>,
    secrets: Option<Secrets>,
) -> Element {
    let all = value.as_array().cloned().unwrap_or_default();
    let words = cx.defs.read().iter().find(|d| d.kind == of).map(|d| d.words.clone()).unwrap_or_default();
    let word = move |key: &str| match key {
        "name" => t!("editor-row-name"),
        "type" => t!("editor-row-type"),
        "value" => t!("editor-row-value"),
        _ => words.get(key).cloned().unwrap_or_else(|| key.to_owned()),
    };
    let choice = |key: &str, choice: &str| match (key, choice) {
        ("t", "eq") => "==".to_owned(),
        ("t", "neq") => "!=".to_owned(),
        ("t", "lt") => "<".to_owned(),
        ("t", "lte") => "<=".to_owned(),
        ("t", "gt") => ">".to_owned(),
        ("t", "gte") => ">=".to_owned(),
        ("t", "jsonata_exp") => word("exp"),
        ("t", other) => word(other),
        (_, other) => other.to_owned(),
    };
    let change = {
        let all = all.clone();
        move |row: usize, key: &'static str, value: Value| {
            let mut all = all.clone();
            rows.set(&mut all[row], key, value);
            on_change.call(all.into());
        }
    };
    // The name of the variable when the user starts to change it.
    let mut old_name = use_signal(String::new);
    // A new secret follows the name of its variable, once the name is complete.
    let renamed = {
        let (all, secrets) = (all.clone(), secrets.clone());
        move |row: usize, new: String| {
            let Some(secrets) = &secrets else { return };
            let others = all.iter().enumerate().filter(|(i, _)| *i != row);
            let others: Vec<_> = others.filter_map(|(_, r)| r["name"].as_str()).collect();
            let mut typed = secrets.typed;
            flow::rename_secret(&mut typed.write(), &secrets.pending, &old_name.peek(), &new, &others);
        }
    };
    let remove = {
        let all = all.clone();
        move |row: usize| {
            let mut all = all.clone();
            all.remove(row);
            on_move.call(RowMove::Remove(row));
            on_change.call(all.into());
        }
    };
    let raise = {
        let all = all.clone();
        move |row: usize| {
            let mut all = all.clone();
            all.swap(row - 1, row);
            on_move.call(RowMove::Up(row));
            on_change.call(all.into());
        }
    };
    let add = {
        let all = all.clone();
        move |_| {
            let mut all = all.clone();
            all.push(rows.new_row());
            on_change.call(all.into());
        }
    };
    rsx! {
        ol { id: "{id}", class: "flex flex-col gap-2",
            for (i, row) in all.iter().enumerate() {
                li { key: "{i}", class: "flex items-start gap-2 rounded-md border border-line p-2",
                    span { class: "pt-2 font-mono text-xs text-slate", "{i + 1}" }
                    div { class: "flex min-w-0 flex-1 flex-col gap-2",
                        if let Some(secrets) = secrets.clone().filter(|_| row["type"] == "cred") {
                            {
                                let name = row["name"].as_str().unwrap_or_default().to_owned();
                                let label = format!("{} {}", i + 1, t!("editor-row-value"));
                                rsx! {
                                    input {
                                        // After the name and the type.
                                        class: "{ui::INPUT} order-last",
                                        r#type: "password",
                                        autocomplete: "new-password",
                                        aria_label: "{label}",
                                        placeholder: t!("editor-row-value"),
                                        // The name is the key of the secret.
                                        readonly: locked || name.trim().is_empty(),
                                        value: secrets.shown(&name),
                                        oninput: move |e| {
                                            let mut typed = secrets.typed;
                                            typed.write().insert(name.clone(), e.value().into());
                                        },
                                    }
                                }
                            }
                        }
                        for column in rows.columns(row) {
                            {
                                let change = change.clone();
                                let renamed = renamed.clone();
                                let key = column.key;
                                let cell = row.get(key).cloned().unwrap_or_default();
                                let text = cell.as_str().map_or_else(|| if cell.is_null() { String::new() } else { cell.to_string() }, str::to_owned);
                                let label = if column.word.is_empty() { word("rule") } else { word(column.word) };
                                let label = format!("{} {label}", i + 1);
                                match column.kind {
                                    ColumnKind::Text => rsx! {
                                        input {
                                            key: "{key}",
                                            class: ui::INPUT,
                                            r#type: "text",
                                            aria_label: "{label}",
                                            placeholder: if rows == Rows::Env { word(column.word) },
                                            readonly: locked,
                                            value: "{text}",
                                            onfocus: {
                                                let text = text.clone();
                                                move |_| old_name.set(text.clone())
                                            },
                                            onchange: move |e| if key == "name" { renamed(i, e.value()) },
                                            oninput: move |e| change(i, key, e.value().into()),
                                        }
                                    },
                                    ColumnKind::Flag => rsx! {
                                        label { key: "{key}", class: "flex items-center gap-2 text-sm",
                                            input {
                                                r#type: "checkbox",
                                                class: "h-4 w-4 accent-signal",
                                                disabled: locked,
                                                checked: cell == true,
                                                onchange: move |e| change(i, key, e.checked().into()),
                                            }
                                            {word(column.word)}
                                        }
                                    },
                                    ColumnKind::Choice(values, _) => rsx! {
                                        div { key: "{key}", class: "flex items-center gap-2",
                                            if !matches!(column.word, "" | "rule" | "type") {
                                                span { class: "shrink-0 text-sm text-slate", {word(column.word)} }
                                            }
                                            select {
                                                class: ui::INPUT,
                                                aria_label: "{label}",
                                                disabled: locked,
                                                onchange: move |e| change(i, key, e.value().into()),
                                                if !values.contains(&text.as_str()) {
                                                    option { value: "{text}", selected: true, "{text}" }
                                                }
                                                for value in values.iter().copied() {
                                                    option { key: "{value}", value: "{value}", selected: value == text, {choice(key, value)} }
                                                }
                                            }
                                        }
                                    },
                                }
                            }
                        }
                    }
                    if !locked && i > 0 {
                        button {
                            class: "rounded-md p-1.5 text-slate hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                            r#type: "button",
                            title: t!("editor-row-up"),
                            aria_label: t!("editor-row-up"),
                            onclick: {
                                let raise = raise.clone();
                                move |_| raise(i)
                            },
                            icons::ChevronUp { class: "h-4 w-4" }
                        }
                    }
                    if !locked {
                        button {
                            class: "rounded-md p-1.5 text-slate hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                            r#type: "button",
                            title: t!("editor-row-remove"),
                            aria_label: t!("editor-row-remove"),
                            onclick: {
                                let remove = remove.clone();
                                move |_| remove(i)
                            },
                            icons::Trash2 { class: "h-4 w-4" }
                        }
                    }
                }
            }
        }
        if !locked {
            button { class: "{ui::BTN_SECONDARY_SM} mt-2", r#type: "button", onclick: add,
                icons::Plus { class: "h-4 w-4" }
                {t!("editor-row-add")}
            }
        }
    }
}

/// The properties of the selected node, as a form or as JSON. The JSON text is the draft of both.
#[component]
fn Inspector(mut cx: Cx, id: ReadSignal<String>, locked: bool, mut open: Signal<Option<String>>) -> Element {
    let mut text = use_signal(|| flow::properties(&cx.flows.peek(), &id.peek()));
    let mut error = use_signal(|| None::<String>);
    let mut as_json = use_signal(|| false);
    let draft = serde_json::from_str::<Map<String, Value>>(&text.read());
    let fields = {
        let flows = cx.flows.read();
        let kind = flows.iter().find(|v| v["id"] == **id.read()).and_then(|v| v["type"].as_str()).unwrap_or_default();
        let defs = cx.defs.read();
        let def = defs.iter().find(|d| d.kind == kind);
        let default = |key: &str| def.and_then(|d| d.defaults.get(key)).cloned().unwrap_or_default();
        let fields = flow::fields(&flows, &id.read(), def);
        draft.as_ref().ok().map(|draft| {
            let value = |key: &str| draft.get(key).cloned().unwrap_or_else(|| default(key));
            fields.into_iter().map(|f| (value(&f.key), f)).collect::<Vec<_>>()
        })
    };
    let mut new_credentials = use_signal(Map::<String, Value>::new);
    // The rows that the draft moved or lost: the wires of a `switch` go with them.
    let mut moves = use_signal(Vec::<RowMove>::new);
    let mut typed = use_signal(Map::<String, Value>::new);
    let saved_secrets = use_resource(move || async move {
        cx.rev.read();
        let kind =
            cx.flows.peek().iter().find(|v| v["id"] == **id.read()).and_then(|v| v["type"].as_str().map(str::to_owned));
        match kind.filter(|k| flow::has_env(k)) {
            Some(kind) => api::credentials(&kind, &id()).await.map(|answer| flow::saved_secrets(&kind, &answer)),
            None => Ok(Vec::new()),
        }
    });
    let secrets = match &*saved_secrets.read() {
        Some(Ok(saved)) => {
            Some(Secrets { saved: saved.clone(), pending: flow::env_secrets(&cx.flows.read(), &id.read()), typed })
        }
        _ => None,
    };
    // The fields with a wrong JSON text.
    let mut bad_fields = use_signal(Vec::<String>::new);
    let changed = use_memo(move || {
        *text.read() != flow::properties(&cx.flows.read(), &id.read())
            || !new_credentials.read().is_empty()
            || !typed.read().is_empty()
            || !bad_fields.read().is_empty()
    });
    let own = use_hook(|| id.peek().clone());
    use_effect({
        let own = own.clone();
        move || {
            let changed = changed() && !locked;
            cx.unsaved.with_mut(|all| {
                all.retain(|id| *id != own);
                if changed {
                    all.push(own.clone());
                }
            });
            if cx.unsaved.peek().is_empty() {
                cx.asked.set(false);
            }
        }
    });
    // The page can be gone too, and its signals with it.
    use_drop(move || {
        if let Ok(mut all) = cx.unsaved.try_write() {
            all.retain(|id| *id != own);
        }
        if let Ok(mut asked) = cx.asked.try_write() {
            *asked = false;
        }
    });
    let mut close = move || {
        if cx.can_close(&[Some(id())]) {
            open.set(None);
        }
    };
    // The runtime refuses a node that refers to a missing configuration node.
    let users = flow::users(&cx.flows.read(), &id.read());
    // Another flow opens when this one goes. The last flow and a locked one stay.
    let is_flow = flow::tab(&cx.flows.read(), &id.read());
    let next = api::summarize(&cx.flows.read()).0.into_iter().map(|f| f.id).find(|f| *f != *id.read());
    let blocked = if users > 0 {
        Some(t!("editor-config-used", count : users))
    } else if is_flow.as_ref().is_some_and(|f| f.1) {
        Some(t!("editor-locked"))
    } else if is_flow.is_some() && next.is_none() {
        Some(t!("editor-last-flow"))
    } else {
        None
    };
    let is_flow = is_flow.is_some();
    let is_group = cx.flows.read().iter().any(|v| v["id"] == **id.read() && v["type"] == "group");
    // `None`: this one cannot be in a group.
    let group = flow::group_of(&cx.flows.read(), &id.read());
    let title = cx
        .flows
        .read()
        .iter()
        .find(|v| v["id"] == **id.read())
        .and_then(|v| v["type"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let is_switch = title == "switch";
    let connector: Option<Rc<_>> = cx.defs.read().iter().find(|d| d.kind == title).and_then(|d| d.connector.clone());
    // The form of a Connector makes its properties at its end, as in the Editor.
    let finish = use_callback({
        let connector = connector.clone();
        move |()| {
            let draft = serde_json::from_str::<Map<String, Value>>(&text.peek());
            if let (Some(connector), Ok(mut draft)) = (&connector, draft)
                && !*as_json.peek()
                && *changed.peek()
            {
                connector.finish(&mut draft);
                text.set(serde_json::to_string_pretty(&draft).unwrap_or_default());
            }
        }
    });
    let shown = type_title(&cx.defs.read(), &title);
    rsx! {
        aside {
            class: "absolute inset-y-0 right-0 flex w-full flex-col border-l border-line bg-surface shadow-xl sm:w-96",
            aria_label: "{shown}",
            onkeydown: move |e| {
                if e.key() == Key::Named(NamedKey::Escape) {
                    close();
                }
            },
            div { class: "flex items-center gap-2 border-b border-line px-4 py-3",
                div { class: "min-w-0 flex-1",
                    h2 { class: "truncate text-base font-semibold", title: "{title}", "{shown}" }
                    code { class: "font-mono text-xs text-slate", "{id}" }
                }
                if let Some(group) = group.filter(|_| !locked) {
                    button {
                        class: ui::BTN_SECONDARY_SM,
                        onclick: {
                            let leave = group.is_some();
                            move |_| {
                                if leave {
                                    cx.flows.with_mut(|f| flow::leave_group(f, &id.peek()));
                                } else if let Some(new) = new_id() {
                                    cx.flows.with_mut(|f| flow::add_group(f, &new, &id.peek()));
                                }
                            }
                        },
                        if group.is_some() {
                            {t!("editor-group-leave")}
                        } else {
                            {t!("editor-group-add")}
                        }
                    }
                }
                button {
                    class: "rounded-md p-1.5 text-slate hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                    title: t!("editor-close"),
                    aria_label: t!("editor-close"),
                    onclick: move |_| close(),
                    icons::X { class: "h-4 w-4" }
                }
            }
            div { class: "{ui::TAB_BAR} px-4", role: "tablist",
                for (json, label) in [(false, t!("editor-form")), (true, t!("editor-json"))] {
                    button {
                        key: "{json}",
                        class: if as_json() == json { ui::TAB_ACTIVE } else { ui::TAB },
                        role: "tab",
                        aria_selected: as_json() == json,
                        // The wrong text is only in its field.
                        disabled: !bad_fields.read().is_empty(),
                        onclick: move |_| {
                            finish(());
                            as_json.set(json);
                        },
                        "{label}"
                    }
                }
            }
            if !as_json() {
                div { class: "flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4",
                    if let (Some(fields), Some(connector)) = (&fields, connector.clone()) {
                        connector::ConnectorForm {
                            cx,
                            id,
                            kind: title.clone(),
                            connector,
                            fields: fields.clone(),
                            text,
                            changed,
                            credentials: new_credentials,
                            locked,
                        }
                    } else if let Some(fields) = fields {
                        for (value, field) in fields {
                            PropertyField {
                                cx,
                                key: "{field.key}",
                                node: id(),
                                name: field.key.clone(),
                                of: title.clone(),
                                kind: field.kind.clone(),
                                value,
                                locked,
                                on_bad: {
                                    let key = field.key.clone();
                                    move |bad| {
                                        bad_fields.with_mut(|all| {
                                            all.retain(|k| *k != key);
                                            if bad {
                                                all.push(key.clone());
                                            }
                                        })
                                    }
                                },
                                on_move_row: move |row| moves.write().push(row),
                                secrets: secrets.clone(),
                                on_change: {
                                    let kind = title.clone();
                                    move |value: Value| {
                                    error.set(None);
                                    let draft = serde_json::from_str::<Map<String, Value>>(&text.peek());
                                    if let Ok(mut draft) = draft {
                                        flow::set_field(&mut draft, &kind, &field.key, value);
                                        text.set(serde_json::to_string_pretty(&draft).unwrap_or_default());
                                    }
                                }
                                },
                            }
                        }
                    } else {
                        p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-form-bad")} }
                    }
                    if connector.is_none() {
                        CredentialFields { cx, id, kind: title.clone(), locked, new: new_credentials }
                    }
                    if let Some(detail) = error() {
                        p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-properties-bad", detail : detail)} }
                    }
                }
            } else {
            div { class: "flex min-h-0 flex-1 flex-col p-4",
                label { class: ui::FIELD_LABEL, r#for: "{id}-json", {t!("editor-properties")} }
                textarea {
                    id: "{id}-json",
                    class: "{ui::INPUT} min-h-0 flex-1 resize-none font-mono text-xs",
                    spellcheck: "false",
                    readonly: locked,
                    value: "{text}",
                    oninput: move |e| {
                        error.set(None);
                        text.set(e.value());
                    },
                }
                if let Some(detail) = error() {
                    p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-properties-bad", detail : detail)} }
                }
                p { class: ui::FIELD_HELP, {t!("editor-properties-help")} }
            }
            }
            if changed() && !locked && (cx.asked)() {
                div { class: "flex flex-wrap items-center gap-3 border-t border-line px-4 py-3", role: "alert",
                    ui::StateMark { state: ui::State::Warn, label: t!("editor-unsaved") }
                    button { class: ui::BTN_SECONDARY_SM, onclick: move |_| open.set(None), {t!("editor-discard")} }
                }
            }
            if !locked {
                div { class: "flex items-center justify-between border-t border-line px-4 py-3",
                    button {
                        class: ui::BTN_DANGER,
                        disabled: blocked.is_some(),
                        title: blocked,
                        onclick: move |_| {
                            let id = id();
                            open.set(None);
                            match next.clone().filter(|_| is_flow) {
                                Some(next) => {
                                    cx.flows.with_mut(|f| flow::remove_flow(f, &id));
                                    navigator().replace(Route::Editor { flow: next });
                                }
                                None => cx.flows.with_mut(|f| flow::remove_node(f, &id)),
                            }
                        },
                        icons::Trash2 { class: "h-4 w-4" }
                        if is_flow {
                            {t!("editor-flow-delete")}
                        } else if is_group {
                            {t!("editor-ungroup")}
                        } else {
                            {t!("editor-delete")}
                        }
                    }
                    button {
                        class: ui::BTN_PRIMARY_SM,
                        disabled: !changed() || !bad_fields.read().is_empty(),
                        onclick: move |_| {
                            finish(());
                            let saved = match &*saved_secrets.peek() {
                                Some(Ok(saved)) => saved.clone(),
                                // Without the saved names, a deploy can delete a secret.
                                other if flow::has_secret(&cx.flows.peek(), &id.peek(), &text.peek()) => {
                                    let detail = other.as_ref().and_then(|r| r.as_ref().err()).cloned().unwrap_or_default();
                                    error.set(Some(t!("editor-credentials-failed", detail : detail)));
                                    return;
                                }
                                _ => Vec::new(),
                            };
                            let done = cx.flows.with_mut(|f| {
                                let mut new = f.clone();
                                for row in moves.peek().iter().filter(|_| is_switch) {
                                    flow::move_output(&mut new, &id.peek(), *row);
                                }
                                flow::set_properties(&mut new, &id.peek(), &text.peek())?;
                                flow::set_env_secrets(&mut new, &id.peek(), &saved, &typed.peek());
                                *f = new;
                                Ok::<_, String>(())
                            });
                            match done {
                                Ok(()) => {
                                    moves.write().clear();
                                    typed.write().clear();
                                    let new = new_credentials.take();
                                    cx.flows.with_mut(|f| flow::set_credentials(f, &id.peek(), new));
                                    text.set(flow::properties(&cx.flows.peek(), &id.peek()));
                                }
                                Err(e) => error.set(Some(e)),
                            }
                        },
                        {t!("editor-apply")}
                    }
                }
            }
        }
    }
}
