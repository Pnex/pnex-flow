//! The editor HTML of a Connector: the form comes from its Manifest.

use serde_json::json;

use super::manifest::Manifest;

pub(super) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The node set in the format of the Node-RED editor: templates, help and `registerType`.
pub(crate) fn editor_html(manifest: &Manifest) -> String {
    let data = json!({
        "type": manifest.node_type(),
        "accountType": manifest.account_type(),
        "name": manifest.name,
        "color": manifest.color,
        "icon": manifest.icon,
        "logins": manifest.logins.iter().map(|l| json!({"kind": l.kind(), "label": l.label()})).collect::<Vec<_>>(),
        "operations": manifest.operations.iter().map(|o| json!({
            "id": o.id, "name": o.name, "info": o.info, "list": o.pagination.is_some(), "fields": o.fields,
        })).collect::<Vec<_>>(),
    });
    let operations: String = manifest.operations.iter().map(|o| format!("- {}\n", o.name)).collect();
    let help = format!(
        "{}\n\nThe result is in `msg.payload`. The other properties of the message do not change. \
         An error goes to a `catch` node.\n\n### Operations\n\n{operations}",
        manifest.info
    );
    include_str!("editor.html")
        // `<` cannot end the script.
        .replace("__DATA__", &data.to_string().replace('<', "\\u003c"))
        .replace("__HELP__", &escape_html(&help))
        .replace("__ACCOUNT__", &manifest.account_type())
        .replace("__TYPE__", &manifest.node_type())
}
