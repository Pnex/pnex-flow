//! The editor HTML of a Connector: the form comes from its Manifest.

use serde_json::json;

use super::manifest::Manifest;

pub(super) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The node set in the format of the Node-RED editor: templates, help and `registerType`.
pub(crate) fn editor_html(manifest: &Manifest) -> String {
    let secret = super::trigger_credential_fields(manifest);
    let secret = secret["secret"]["type"].as_str().unwrap_or_default();
    let user = super::credential_fields(manifest);
    let user = user["user"]["type"].as_str().unwrap_or_default();
    let data = json!({
        "type": manifest.node_type(),
        "accountType": manifest.account_type(),
        "name": manifest.name,
        "color": manifest.color,
        "icon": manifest.icon,
        "logins": manifest.logins.iter().map(|l| json!({
            "kind": l.kind(), "label": l.label(), "user": l.user_label(), "extra": l.extra_label(),
        })).collect::<Vec<_>>(),
        "settings": manifest.settings,
        "userType": user,
        "operations": manifest.operations.iter().map(|o| json!({
            "id": o.id, "name": o.name, "info": o.info, "list": o.pagination.is_some(), "fields": o.fields,
        })).collect::<Vec<_>>(),
        "triggerType": manifest.trigger_type(),
        "secretType": secret,
        "triggers": manifest.triggers.iter().map(|t| json!({
            "id": t.id, "name": t.name, "info": t.info, "fields": t.fields,
            "interval": t.poll.as_ref().map(|p| p.interval),
            "secret": t.webhook.as_ref().and_then(|w| w.secret.as_ref()),
        })).collect::<Vec<_>>(),
    });
    let operations: String = manifest.operations.iter().map(|o| format!("- {}\n", o.name)).collect();
    let help = format!(
        "{}\n\nThe result is in `msg.payload`. The other properties of the message do not change. \
         An error goes to a `catch` node.\n\n### Operations\n\n{operations}",
        manifest.info
    );
    let triggers: String = manifest.triggers.iter().map(|t| format!("#### {}\n\n{}\n\n", t.name, t.info)).collect();
    let trigger_help = format!(
        "Starts a flow when something happens in {}.\n\nThe event is in `msg.payload`, its unique id in \
         `msg.eventId`. After a crash, the flow can get an event a second time.\n\n### Triggers\n\n{triggers}",
        manifest.name
    );
    let trigger = if manifest.triggers.is_empty() { "" } else { include_str!("trigger.html") };
    include_str!("editor.html")
        .replace("__TRIGGER__", trigger)
        // `<` cannot end the script.
        .replace("__DATA__", &data.to_string().replace('<', "\\u003c"))
        .replace("__TRIGGER_HELP__", &escape_html(&trigger_help))
        .replace("__TRIGGER_TYPE__", &manifest.trigger_type())
        .replace("__SECRET_INPUT__", secret)
        .replace("__USER_INPUT__", user)
        .replace("__HELP__", &escape_html(&help))
        .replace("__ACCOUNT__", &manifest.account_type())
        .replace("__TYPE__", &manifest.node_type())
}
