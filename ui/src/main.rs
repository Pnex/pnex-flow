//! PNeX Flow application UI: Dioxus CSR web, served by the `pnex-flow`
//! binary under `/app`, next to the Node-RED editor at `/`.
//!
//! Style and primitives come from the pnex-rust frontend
//! (`crates/pnex-frontend`: `style/`, `components/ui.rs`, `components/icons.rs`).

mod api;
mod app;
mod auth;
mod comms;
mod components;
mod flow;
mod i18n;
mod pages;
mod theme;

use crate::app::Route;
use dioxus::prelude::*;

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    i18n::init();
    use_hook(|| theme::apply(theme::stored()));
    rsx! {
        document::Link { rel: "icon", r#type: "image/svg+xml", href: asset!("/assets/logo-mark.svg") }
        document::Stylesheet { href: asset!("/assets/tailwind.css") }
        // No focus goes under the login form. `inert="false"` is inert too, so the attribute must go.
        div { inert: auth::ASKED().then_some(true), Router::<Route> {} }
        if auth::ASKED() {
            auth::Login {}
        }
    }
}
