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
mod connector;
mod flow;
mod i18n;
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
    #[cfg(not(target_arch = "wasm32"))]
    dioxus::launch(App);
}

const LOGO: Asset = asset!("/assets/logo-mark.svg");
const CSS: Asset = asset!("/assets/tailwind.css");

#[component]
fn App() -> Element {
    i18n::init();
    let root = use_hook(api::root);
    use_hook(|| theme::apply(theme::stored()));
    rsx! {
        document::Link { rel: "icon", r#type: "image/svg+xml", href: "{root}{LOGO}" }
        document::Stylesheet { href: "{root}{CSS}" }
        // No focus goes under the login form. `inert="false"` is inert too, so the attribute must go.
        div { inert: auth::ASKED().then_some(true), Router::<Route> {} }
        if auth::ASKED() {
            auth::Login {}
        }
    }
}
