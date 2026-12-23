//! PNeX Flow application UI: Dioxus CSR web, served by the `pnex-flow`
//! binary under `/app`, next to the Node-RED editor at `/`. With the feature
//! `desktop`, the same components are the desktop application (`desktop.rs`).
//!
//! Style and primitives come from the pnex-rust frontend
//! (`crates/pnex-frontend`: `style/`, `components/ui.rs`, `components/icons.rs`).

// No console window behind the desktop application.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod app;
mod auth;
mod comms;
mod components;
mod connector;
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
mod engine;
mod flow;
mod i18n;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod pages;
mod theme;

use crate::app::Route;
use dioxus::prelude::*;

fn main() {
    // The runtime can serve the App under another root than the one of the build.
    #[cfg(target_arch = "wasm32")]
    dioxus::LaunchBuilder::new()
        .with_cfg(
            dioxus::web::Config::new()
                .history(std::rc::Rc::new(dioxus::web::WebHistory::new(Some(format!("{}/app", api::root())), true))),
        )
        .launch(App);
    #[cfg(feature = "desktop")]
    desktop::launch(App);
    #[cfg(not(any(target_arch = "wasm32", feature = "desktop")))]
    dioxus::launch(App);
}

#[cfg(not(feature = "desktop"))]
const LOGO: Asset = asset!("/assets/logo-mark.svg");
#[cfg(not(feature = "desktop"))]
const CSS: Asset = asset!("/assets/tailwind.css");

#[component]
fn App() -> Element {
    i18n::init();
    use_hook(|| theme::apply(theme::stored()));
    // The desktop application has its style sheet and its icon in the program.
    #[cfg(feature = "desktop")]
    return rsx! {
        desktop::Desktop { Pages {} }
    };
    #[cfg(not(feature = "desktop"))]
    {
        let root = use_hook(api::root);
        rsx! {
            document::Link { rel: "icon", r#type: "image/svg+xml", href: "{root}{LOGO}" }
            document::Stylesheet { href: "{root}{CSS}" }
            Pages {}
        }
    }
}

#[component]
fn Pages() -> Element {
    rsx! {
        // No focus goes under the login form. `inert="false"` is inert too, so the attribute must go.
        for page in [auth::PAGE()] {
            div { key: "{page}", inert: auth::ASKED().then_some(true), Router::<Route> {} }
        }
        if auth::ASKED() {
            auth::Login {}
        }
    }
}
