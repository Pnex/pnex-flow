pub mod editor;
pub mod executions;
pub mod flows;
pub mod nodes;
pub mod shell;

pub use editor::Editor;
pub use executions::Executions;
pub use flows::Flows;
pub use nodes::Nodes;

use crate::app::Route;
use crate::auth;
use crate::components::ui;
use dioxus::prelude::*;
use dioxus_i18n::t;

/// Page title and subtitle, the same on every page.
#[component]
pub fn PageHeader(title: String, subtitle: String, children: Element) -> Element {
    rsx! {
        header { class: "mb-6 flex items-end justify-between gap-4",
            div {
                h1 { class: "text-2xl font-semibold text-ink", "{title}" }
                p { class: "mt-1 text-sm text-slate", "{subtitle}" }
            }
            div { class: "flex items-center gap-2", {children} }
        }
    }
}

/// A link to the Node-RED editor, at one flow. It is out of the App: the runtime serves it at the
/// root. The desktop application opens it in a window of its own.
#[component]
pub fn EditorLink(class: String, flow: Option<String>, title: Option<String>, children: Element) -> Element {
    let href = format!("{}{}", crate::api::root(), editor_path(flow.as_deref()));
    #[cfg(not(feature = "desktop"))]
    return rsx! {
        a { class, href, title, {children} }
    };
    #[cfg(feature = "desktop")]
    rsx! {
        a {
            class,
            href,
            title,
            onclick: move |e| {
                e.prevent_default();
                crate::desktop::open_editor(flow.as_deref());
            },
            {children}
        }
    }
}

/// The path of the Node-RED editor, under the root of the runtime.
pub fn editor_path(flow: Option<&str>) -> String {
    flow.map_or_else(|| "/?editor".to_owned(), |flow| format!("/?editor#flow/{flow}"))
}

/// Loading and error states of a page that reads the runtime.
#[component]
pub fn LoadState(error: Option<String>, on_retry: EventHandler<()>) -> Element {
    // A login repairs a page that did not load.
    let mut session = use_signal(|| *auth::SESSION.peek());
    use_effect(move || {
        let now = auth::SESSION();
        if now != *session.peek() {
            session.set(now);
            on_retry.call(());
        }
    });
    rsx! {
        div { class: "{ui::PANEL} p-6 text-sm",
            match error {
                Some(detail) => rsx! {
                    ui::StateMark { state: ui::State::Alarm, label: t!("state-error", detail : detail) }
                    button { class: "mt-4 {ui::BTN_SECONDARY_SM}", onclick: move |_| on_retry.call(()), {t!("action-retry")} }
                },
                None => rsx! {
                    ui::StateMark { state: ui::State::Idle, label: t!("state-loading") }
                },
            }
        }
    }
}

#[component]
pub fn NotFound(segments: Vec<String>) -> Element {
    let _ = segments;
    rsx! {
        div { class: "flex min-h-screen flex-col items-center justify-center gap-4 bg-ground text-ink",
            h1 { class: "text-2xl font-semibold", {t!("not-found-title")} }
            Link { class: ui::BTN_SECONDARY, to: Route::Flows {}, {t!("not-found-back")} }
        }
    }
}
