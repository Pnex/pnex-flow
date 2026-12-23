//! Application shell, after pnex-rust's `pages/shell.rs`: a rail on the left
//! (logo, navigation, theme), the page on the right. The active entry carries
//! the logo's vermilion cross, the "you are here" mark of the design system.

use crate::api;
use crate::app::Route;
use crate::auth;
use crate::components::{icons, ui};
use crate::theme::Theme;
use dioxus::prelude::*;
use dioxus_i18n::t;

#[component]
pub fn Shell() -> Element {
    let mut rail = use_signal(|| false);
    let route = use_route::<Route>();
    let mut theme = use_signal(crate::theme::stored);
    let mut logout_error = use_signal(|| None::<String>);
    let logged_in = auth::SESSION.with(|_| auth::token().is_some());
    let theme_label = match theme() {
        Theme::Auto => t!("theme-auto"),
        Theme::Light => t!("theme-light"),
        Theme::Dark => t!("theme-dark"),
    };
    rsx! {
        div { class: "min-h-screen bg-ground text-ink font-sans",
            aside { class: if rail() { "fixed inset-y-0 left-0 flex w-16 flex-col border-r border-line bg-rail" } else { "fixed inset-y-0 left-0 flex w-64 flex-col border-r border-line bg-rail" },
                div { class: "flex h-14 items-center gap-2 px-3",
                    Logo {}
                    if !rail() {
                        span { class: "flex-1 truncate text-base font-semibold", {t!("app-name")} }
                    }
                    button {
                        class: "rounded-md p-1.5 text-slate hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                        title: if rail() { t!("nav-expand") } else { t!("nav-collapse") },
                        aria_label: if rail() { t!("nav-expand") } else { t!("nav-collapse") },
                        onclick: move |_| rail.toggle(),
                        if rail() {
                            icons::PanelLeftOpen { class: "h-5 w-5" }
                        } else {
                            icons::PanelLeftClose { class: "h-5 w-5" }
                        }
                    }
                }
                nav { class: "flex flex-1 flex-col gap-0.5 px-2 py-2",
                    NavItem {
                        to: Route::Flows {},
                        active: matches!(route, Route::Flows {}),
                        label: t!("nav-flows"),
                        rail: rail(),
                        icons::Workflow { class: "h-5 w-5 shrink-0" }
                    }
                    NavItem {
                        to: Route::Executions { id: String::new(), flow: String::new(), status: String::new() },
                        active: matches!(route, Route::Executions { .. }),
                        label: t!("nav-executions"),
                        rail: rail(),
                        icons::History { class: "h-5 w-5 shrink-0" }
                    }
                    NavItem {
                        to: Route::Nodes {},
                        active: matches!(route, Route::Nodes {}),
                        label: t!("nav-nodes"),
                        rail: rail(),
                        icons::Puzzle { class: "h-5 w-5 shrink-0" }
                    }
                    // The Node-RED editor is served at the root, outside this app.
                    a {
                        class: "flex items-center gap-3 rounded-md px-3 py-2 text-sm font-medium text-slate hover:bg-surface hover:text-ink",
                        href: "{api::root()}/?editor",
                        title: t!("nav-editor"),
                        icons::Pencil { class: "h-5 w-5 shrink-0" }
                        if !rail() {
                            span { class: "flex-1 truncate", {t!("nav-editor")} }
                            icons::ExternalLink { class: "h-4 w-4 text-slate" }
                        }
                    }
                }
                div { class: "border-t border-line px-2 py-2",
                    if logged_in {
                        button {
                            class: "flex w-full items-center gap-3 rounded-md px-3 py-2 text-sm font-medium text-slate hover:bg-surface hover:text-ink",
                            title: t!("logout"),
                            aria_label: t!("logout"),
                            onclick: move |_| async move { logout_error.set(auth::logout().await.err()) },
                            icons::LogOut { class: "h-5 w-5 shrink-0" }
                            if !rail() {
                                span { {t!("logout")} }
                            }
                        }
                        if let Some(detail) = logout_error() {
                            p { class: ui::FIELD_ERROR, role: "alert", {t!("state-error", detail : detail)} }
                        }
                    }
                    button {
                        class: "flex w-full items-center gap-3 rounded-md px-3 py-2 text-sm font-medium text-slate hover:bg-surface hover:text-ink",
                        title: "{theme_label}",
                        aria_label: "{theme_label}",
                        onclick: move |_| {
                            theme.set(theme().next());
                            crate::theme::apply(theme());
                        },
                        match theme() {
                            Theme::Auto => rsx! { icons::Monitor { class: "h-5 w-5 shrink-0" } },
                            Theme::Light => rsx! { icons::Sun { class: "h-5 w-5 shrink-0" } },
                            Theme::Dark => rsx! { icons::Moon { class: "h-5 w-5 shrink-0" } },
                        }
                        if !rail() {
                            span { "{theme_label}" }
                        }
                    }
                }
            }
            main { class: if rail() { "pl-16" } else { "pl-64" },
                div { class: "mx-auto max-w-6xl px-6 py-6", Outlet::<Route> {} }
            }
        }
    }
}

/// Navigation entry. Active: surface fill and the vermilion cross.
#[component]
fn NavItem(to: Route, active: bool, label: String, rail: bool, children: Element) -> Element {
    let class = if active {
        "relative flex items-center gap-3 rounded-md bg-surface px-3 py-2 text-sm font-semibold text-ink"
    } else {
        "relative flex items-center gap-3 rounded-md px-3 py-2 text-sm font-medium text-slate hover:bg-surface hover:text-ink"
    };
    rsx! {
        Link { class, to, title: label.clone(), aria_current: if active { "page" } else { "false" },
            {children}
            if !rail {
                span { class: "flex-1 truncate", "{label}" }
            }
            if active && !rail {
                MarkCross {}
            }
        }
    }
}

/// The logo's cross: marks where the user is, nothing else.
#[component]
fn MarkCross() -> Element {
    rsx! {
        svg {
            class: "h-3 w-3 shrink-0",
            view_box: "0 0 12 12",
            "aria-hidden": "true",
            stroke: "var(--color-mark)",
            "stroke-width": "2.5",
            line { x1: "2", y1: "2", x2: "10", y2: "10" }
            line { x1: "10", y1: "2", x2: "2", y2: "10" }
        }
    }
}

/// The PNeX Flow mark (`assets/logo.svg`), inline so that its colours follow
/// the theme: nodes in ink, wires in signal, the PNeX cross in mark.
#[component]
fn Logo() -> Element {
    rsx! {
        svg {
            class: "h-8 w-8 shrink-0",
            view_box: "0 0 128 128",
            "aria-hidden": "true",
            g {
                fill: "none",
                stroke: "var(--color-signal)",
                "stroke-width": "8",
                "stroke-linecap": "round",
                path { d: "M30 40 C52 40 44 64 64 64" }
                path { d: "M64 64 C84 64 76 88 98 88" }
            }
            rect { x: "8", y: "28", width: "26", height: "24", rx: "6", fill: "var(--color-ink)" }
            rect { x: "94", y: "76", width: "26", height: "24", rx: "6", fill: "var(--color-ink)" }
            rect { x: "44", y: "44", width: "40", height: "40", rx: "9", fill: "var(--color-ink)" }
            g { stroke: "var(--color-mark)", "stroke-width": "8",
                line { x1: "53", y1: "53", x2: "75", y2: "75" }
                line { x1: "75", y1: "53", x2: "53", y2: "75" }
            }
        }
    }
}
