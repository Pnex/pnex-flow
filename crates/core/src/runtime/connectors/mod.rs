//! The Connectors: SaaS nodes from Manifests (`docs/architecture/connectors.md`).
//!
//! A Manifest gives one node set of the module `pnex-flow-connectors`: the flow node
//! `connector-<id>` and its Account, the config node `connector-<id>-account`. One Executor runs
//! the Operations of all the Manifests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value, json};

use crate::runtime::engine::Engine;
use crate::runtime::nodes::{MetaNode, NodeFactory, NodeKind};

mod account;
mod editor;
mod executor;
mod manifest;
mod node;
mod oauth2;
#[cfg(test)]
mod tests;

pub(crate) use editor::editor_html;
pub use manifest::{Manifest, scan_dir};

pub const MODULE: &str = "pnex-flow-connectors";

/// The node set of a Connector.
pub(crate) fn set_id(manifest: &Manifest) -> String {
    format!("{MODULE}/{}", manifest.id)
}

/// The node types of a Connector. The registry needs `'static` data: each id is made once.
pub(crate) fn meta_nodes(manifest: &Manifest) -> [&'static MetaNode; 2] {
    static METAS: OnceLock<Mutex<HashMap<String, [&'static MetaNode; 2]>>> = OnceLock::new();
    let mut metas = METAS.get_or_init(Default::default).lock().expect("connector types lock");
    *metas.entry(manifest.id.clone()).or_insert_with(|| {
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
        [
            meta(NodeKind::Flow, leak(manifest.node_type()), NodeFactory::Flow(node::ConnectorNode::build)),
            meta(NodeKind::Global, leak(manifest.account_type()), NodeFactory::Global(account::AccountNode::build)),
        ]
    })
}

/// The credentials of an Account. The editor sets the first three, the OAuth2 login the others.
pub(crate) fn credential_fields() -> Map<String, Value> {
    [
        ("token", "password"),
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

/// The Manifest of a node type.
fn manifest_of(engine: &Engine, node_type: &str) -> crate::Result<Arc<Manifest>> {
    let mut connectors = engine.registry().connectors().iter();
    connectors.find(|m| m.node_type() == node_type || m.account_type() == node_type).cloned().ok_or_else(|| {
        crate::PnexFlowError::InvalidOperation(format!("no Manifest for the node type `{node_type}`")).into()
    })
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn error(text: impl Into<String>) -> anyhow::Error {
    crate::PnexFlowError::InvalidOperation(text.into()).into()
}
