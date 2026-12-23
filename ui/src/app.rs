//! Routes of the application UI. Static routes only, as in pnex-rust.

// The `Routable` derive emits code after an infallible parse; rustc flags it.
#![allow(unreachable_code)]

use crate::pages::{Editor, Executions, Flows, Nodes, NotFound, shell::Shell};
use dioxus::prelude::*;

#[derive(Clone, Debug, PartialEq, Routable)]
#[rustfmt::skip]
pub enum Route {
    #[layout(Shell)]
        #[route("/")]
        Flows {},

        #[route("/nodes")]
        Nodes {},

        #[route("/executions?:id&:flow&:status")]
        Executions { id: String, flow: String, status: String },
    #[end_layout]

    // Full page, without the Shell.
    #[route("/editor?:flow")]
    Editor { flow: String },

    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}
