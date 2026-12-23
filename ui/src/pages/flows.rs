//! Flows page: the tabs and subflows deployed on the runtime, with the
//! revision and the runtime state.

use super::editor::{KEPT, discard};
use super::{LoadState, PageHeader};
use crate::api;
use crate::app::Route;
use crate::components::{icons, ui};
use crate::flow;
use dioxus::prelude::*;
use dioxus_i18n::t;

#[component]
pub fn Flows() -> Element {
    let mut data = use_resource(|| async {
        Ok::<_, String>((api::flows().await?, api::flows_state().await?, api::can_set_flows_state().await?))
    });
    let mut setting = use_signal(|| false);
    let mut state_error = use_signal(|| None::<String>);
    let refresh = move |_| data.restart();
    rsx! {
        PageHeader { title: t!("flows-title"), subtitle: t!("flows-subtitle"),
            button { class: ui::BTN_SECONDARY_SM, onclick: refresh,
                icons::RefreshCw { class: "h-4 w-4" }
                {t!("action-refresh")}
            }
            a { class: ui::BTN_SECONDARY_SM, href: "{api::root()}/",
                icons::ExternalLink { class: "h-4 w-4" }
                {t!("nav-editor")}
            }
            Link { class: ui::BTN_PRIMARY_SM, to: Route::Editor { flow: flow::NEW_FLOW.to_owned() },
                icons::Plus { class: "h-4 w-4" }
                {t!("editor-new-flow")}
            }
        }
        if let Some(kept) = &*KEPT.read() {
            div { class: "mb-4 flex flex-wrap items-center gap-3", role: "status",
                ui::StateMark { state: ui::State::Warn, label: t!("editor-leave") }
                Link { class: ui::BTN_SECONDARY_SM, to: Route::Editor { flow: kept.flow.clone() }, {t!("editor-stay")} }
                button { class: ui::BTN_DANGER, onclick: move |_| discard(), {t!("editor-discard")} }
            }
        }
        match &*data.read() {
            None => rsx! {
                LoadState { error: None, on_retry: move |_| data.restart() }
            },
            Some(Err(e)) => rsx! {
                LoadState { error: Some(e.clone()), on_retry: move |_| data.restart() }
            },
            Some(Ok((flows, state, can_set))) => {
                let (tabs, config) = api::summarize(&flows.flows);
                let started = state.state == "start";
                rsx! {
                    div { class: "mb-4 flex flex-wrap items-center gap-6 text-sm",
                        span { class: "text-slate",
                            {t!("flows-state")}
                            ": "
                        }
                        ui::StateMark {
                            state: if started { ui::State::Ok } else { ui::State::Idle },
                            label: if started { t!("flows-state-start") } else { t!("flows-state-stop") },
                        }
                        if *can_set {
                            button {
                                class: ui::BTN_SECONDARY_SM,
                                disabled: setting(),
                                onclick: move |_| async move {
                                    setting.set(true);
                                    state_error.set(api::set_flows_state(if started { "stop" } else { "start" }).await.err());
                                    setting.set(false);
                                    data.restart();
                                },
                                if started {
                                    icons::Pause { class: "h-4 w-4" }
                                    {t!("flows-stop")}
                                } else {
                                    icons::Play { class: "h-4 w-4" }
                                    {t!("flows-start")}
                                }
                            }
                        }
                        if let Some(detail) = state_error() {
                            ui::StateMark { state: ui::State::Alarm, label: t!("flows-state-failed", detail : detail) }
                        }
                        span { class: "text-slate",
                            {t!("flows-rev")}
                            ": "
                            code { class: "font-mono text-xs text-ink", "{short_rev(&flows.rev)}" }
                        }
                        span { class: "text-slate", {t!("flows-config-nodes", count : config)} }
                    }
                    if tabs.is_empty() {
                        div { class: "{ui::PANEL} p-6 text-sm text-slate", {t!("flows-empty")} }
                    } else {
                        div { class: "{ui::PANEL} overflow-hidden",
                            table { class: "w-full text-sm",
                                thead { class: "border-b border-line text-left text-slate",
                                    tr {
                                        th { class: "px-4 py-2 font-medium", {t!("flows-col-name")} }
                                        th { class: "px-4 py-2 font-medium", {t!("flows-col-kind")} }
                                        th { class: "px-4 py-2 font-medium text-right", {t!("flows-col-nodes")} }
                                        th { class: "px-4 py-2 font-medium", {t!("flows-col-status")} }
                                        th { class: "px-4 py-2" }
                                    }
                                }
                                tbody {
                                    for f in tabs {
                                        tr { key: "{f.id}", class: "border-b border-line last:border-0",
                                            td { class: "px-4 py-2 font-medium text-ink", "{f.name}" }
                                            td { class: "px-4 py-2 text-slate",
                                                if f.subflow {
                                                    {t!("flows-kind-subflow")}
                                                } else {
                                                    {t!("flows-kind-tab")}
                                                }
                                            }
                                            td { class: "px-4 py-2 text-right tabular-nums", "{f.nodes}" }
                                            td { class: "px-4 py-2",
                                                ui::StateMark {
                                                    state: if f.disabled { ui::State::Idle } else { ui::State::Ok },
                                                    label: if f.disabled { t!("flows-disabled") } else { t!("flows-enabled") },
                                                }
                                            }
                                            td { class: "px-4 py-2 text-right",
                                                Link {
                                                    class: ui::BTN_GHOST,
                                                    to: Route::Editor { flow: f.id.clone() },
                                                    {t!("flows-edit")}
                                                }
                                                a {
                                                    class: ui::BTN_GHOST,
                                                    href: "{api::root()}/#flow/{f.id}",
                                                    {t!("flows-open")}
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The first 8 characters of a revision hash are enough to compare two deploys.
fn short_rev(rev: &str) -> &str {
    rev.get(..8).unwrap_or(rev)
}
