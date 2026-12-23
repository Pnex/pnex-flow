//! The Connectors: SaaS nodes from Manifests (`docs/architecture/connectors.md`).
//!
//! A Manifest gives one node set of the module `pnex-flow-connectors`: the flow node
//! `connector-<id>`, its Account, the config node `connector-<id>-account`, and the source node
//! `connector-<id>-trigger` when the service has triggers. One Executor runs the Operations of all
//! the Manifests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value, json};

use crate::runtime::engine::Engine;
use crate::runtime::nodes::{MetaNode, NodeFactory, NodeKind};

mod account;
mod aws;
#[cfg(test)]
mod catalog_tests;
mod editor;
mod executor;
#[cfg(test)]
mod format_tests;
mod manifest;
mod node;
mod oauth2;
mod state;
#[cfg(test)]
mod tests;
mod trigger;
#[cfg(test)]
mod trigger_tests;

pub(crate) use editor::editor_html;
pub use manifest::{Manifest, scan_dir};

pub const MODULE: &str = "pnex-flow-connectors";

/// The node set of a Connector.
pub(crate) fn set_id(manifest: &Manifest) -> String {
    format!("{MODULE}/{}", manifest.id)
}

/// The node types of a Connector: the node, the Account, then the trigger. The registry needs
/// `'static` data: each id is made once.
pub(crate) fn meta_nodes(manifest: &Manifest) -> &'static [&'static MetaNode] {
    static METAS: OnceLock<Mutex<HashMap<String, &'static [&'static MetaNode; 3]>>> = OnceLock::new();
    let mut metas = METAS.get_or_init(Default::default).lock().expect("connector types lock");
    let metas = *metas.entry(manifest.id.clone()).or_insert_with(|| {
        let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
        let (red_id, red_name) = (leak(set_id(manifest)), leak(manifest.id.clone()));
        let meta = |kind, type_, factory| -> &'static MetaNode {
            Box::leak(Box::new(MetaNode {
                kind,
                type_,
                factory,
                red_id,
                red_name,
                module: MODULE,
                version: env!("CARGO_PKG_VERSION"),
                local: false,
                user: false,
            }))
        };
        Box::leak(Box::new([
            meta(NodeKind::Flow, leak(manifest.node_type()), NodeFactory::Flow(node::ConnectorNode::build)),
            meta(NodeKind::Global, leak(manifest.account_type()), NodeFactory::Global(account::AccountNode::build)),
            meta(NodeKind::Flow, leak(manifest.trigger_type()), NodeFactory::Flow(trigger::TriggerNode::build)),
        ]))
    });
    if manifest.triggers.is_empty() { &metas[..2] } else { metas }
}

/// The credentials of an Account. The editor sets the first four, the OAuth2 login the others. The
/// editor shows the user of a `basic` login. For another login it is a second secret.
pub(crate) fn credential_fields(manifest: &Manifest) -> Map<String, Value> {
    let is_name = manifest.logins.iter().any(|l| matches!(l, manifest::Login::Basic(_)) && l.user_label().is_some());
    [
        ("token", "password"),
        ("user", if is_name { "text" } else { "password" }),
        ("clientId", "text"),
        ("clientSecret", "password"),
        ("accessToken", "password"),
        ("refreshToken", "password"),
        ("expiresAt", "text"),
    ]
    .into_iter()
    .map(|(name, kind)| (name.to_owned(), json!({ "type": kind })))
    .collect()
}

/// The credentials of a trigger node: the secret of its webhook. The user must read the one that
/// the service sent (`handshake`), so the editor shows it.
pub(crate) fn trigger_credential_fields(manifest: &Manifest) -> Map<String, Value> {
    let shown = manifest.triggers.iter().any(|t| t.webhook.as_ref().is_some_and(|w| w.handshake.is_some()));
    Map::from_iter([("secret".to_owned(), json!({ "type": if shown { "text" } else { "password" } }))])
}

/// The Manifest of a node type.
fn manifest_of(engine: &Engine, node_type: &str) -> crate::Result<Arc<Manifest>> {
    let mut connectors = engine.registry().connectors().iter();
    let types = |m: &Manifest| [m.node_type(), m.account_type(), m.trigger_type()];
    connectors.find(|m| types(m).iter().any(|t| t == node_type)).cloned().ok_or_else(|| {
        crate::PnexFlowError::InvalidOperation(format!("no Manifest for the node type `{node_type}`")).into()
    })
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn error(text: impl Into<String>) -> anyhow::Error {
    crate::PnexFlowError::InvalidOperation(text.into()).into()
}
