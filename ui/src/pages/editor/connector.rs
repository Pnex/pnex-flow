//! The form of a Connector: its Node, its trigger Node and its Account.

use super::{CredentialFields, Cx, PropertyField};
use crate::api;
use crate::components::ui;
use crate::connector::{self, Connector, Input, Seen};
use crate::flow::{self, Field, FieldKind};
use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Map, Value, json};
use std::rc::Rc;

/// The properties that this form shows in its own way.
const OWN: [&str; 8] = ["account", "operation", "trigger", "fields", "limit", "interval", "auth", "settings"];

type Change = Box<dyn FnOnce(&mut Map<String, Value>)>;

/// The form shows `text`, the draft of the Inspector, and changes it.
#[component]
pub fn ConnectorForm(
    cx: Cx,
    id: ReadSignal<String>,
    /// The type of the node.
    kind: String,
    connector: Rc<Connector>,
    fields: Vec<(Value, Field)>,
    mut text: Signal<String>,
    changed: ReadSignal<bool>,
    credentials: Signal<Map<String, Value>>,
    locked: bool,
) -> Element {
    let draft: Map<String, Value> = serde_json::from_str(&text.read()).unwrap_or_default();
    let value = |key: &str| fields.iter().find(|(_, f)| f.key == key).map(|(v, _)| v.clone()).unwrap_or_default();
    let edit = use_callback(move |change: Change| {
        let draft = serde_json::from_str::<Map<String, Value>>(&text.peek());
        if let Ok(mut draft) = draft {
            change(&mut draft);
            text.set(serde_json::to_string_pretty(&draft).unwrap_or_default());
        }
    });
    let set = move |key: String, value: Value| edit(Box::new(move |draft| _ = draft.insert(key, value)));
    // The draft of an old node can be without the property that selects.
    let mut chosen = draft.clone();
    for (value, field) in &fields {
        chosen.entry(field.key.clone()).or_insert(value.clone());
    }
    let is_account = connector.is_account();
    let is_trigger = connector.select == "trigger";
    let item = connector.item(&chosen).cloned();
    let (select, select_label, choices) = if is_account {
        let logins = connector.logins.iter().map(|l| (l.kind.clone(), l.label.clone()));
        ("auth".to_owned(), t!("editor-connector-login"), logins.collect::<Vec<_>>())
    } else {
        let label = if is_trigger { t!("editor-connector-trigger") } else { t!("editor-connector-operation") };
        let items = connector.items.iter().map(|i| (i.id.clone(), i.name.clone()));
        (connector.select.clone(), label, items.collect())
    };
    let own_fields = value("fields");
    let settings = value("settings");
    let limit = item
        .as_ref()
        .filter(|i| i.list && !is_trigger)
        .map(|_| ("limit", t!("editor-connector-limit"), t!("editor-connector-limit-empty")));
    let interval = item.as_ref().and_then(|i| i.interval).filter(|_| is_trigger);
    let interval = interval.map(|s| ("interval", t!("editor-connector-interval"), s.to_string()));
    let is_webhook = is_trigger && item.is_some() && interval.is_none();
    let has_login = is_account && connector.login(&chosen).is_some_and(|l| l.kind == "oauth2");
    let deployed = flow::is_deployed(&cx.flows.read(), &cx.deployed.read(), &id.read());
    let secrets = connector.credentials(&chosen).into_iter().map(|(key, label)| {
        let label = label.unwrap_or_else(|| match key {
            "clientId" => t!("editor-connector-client-id"),
            "clientSecret" => t!("editor-connector-client-secret"),
            _ => t!("editor-connector-token"),
        });
        (key.to_owned(), label)
    });
    rsx! {
        for (value, field) in fields.iter().filter(|(_, f)| f.key == "account").cloned() {
            PropertyField {
                cx,
                node: id(),
                name: field.key.clone(),
                label: "{t!(\"editor-connector-account\")} *",
                kind: field.kind.clone(),
                value,
                locked,
                on_change: move |value| set("account".into(), value),
            }
        }
        div {
            PropertyField {
                cx,
                node: id(),
                name: select.clone(),
                label: select_label,
                kind: FieldKind::Choice(choices),
                value: chosen.get(&select).cloned().unwrap_or_default(),
                locked,
                on_change: {
                    let select = select.clone();
                    move |value| set(select.clone(), value)
                },
            }
            if let Some(info) = item.as_ref().map(|i| i.info.replace('`', "")).filter(|info| !info.is_empty()) {
                p { class: "{ui::FIELD_HELP} whitespace-pre-line", "{info}" }
            }
        }
        if let Some(item) = item {
            for input in item.fields.clone() {
                TypedField {
                    // Another item has other fields, also with the same name.
                    key: "{item.id}-{input.name}",
                    id: "{id}-field-{input.name}",
                    types: connector.types(&input),
                    current: input.value(&own_fields),
                    locked,
                    on_change: {
                        let name = input.name.clone();
                        move |(kind, value): (String, String)| {
                            let name = name.clone();
                            edit(Box::new(move |draft| connector::set_input(draft, &name, &kind, &value)))
                        }
                    },
                    input,
                }
            }
        }
        for (key, label, placeholder) in limit.into_iter().chain(interval) {
            div { key: "{key}",
                label { class: ui::FIELD_LABEL, r#for: "{id}-{key}", "{label}" }
                input {
                    id: "{id}-{key}",
                    class: ui::INPUT,
                    r#type: "number",
                    min: "1",
                    placeholder,
                    readonly: locked,
                    value: value(key).as_str().map_or_else(|| value(key).to_string(), str::to_owned),
                    // A text, as the Editor writes it.
                    oninput: move |e| set(key.into(), e.value().into()),
                }
            }
        }
        for setting in connector.settings.clone() {
            {
                let id = format!("{id}-setting-{}", setting.name);
                let current = setting.value(&settings);
                let required = if setting.default.is_empty() { " *" } else { "" };
                let on_input = {
                    let name = setting.name.clone();
                    move |e: FormEvent| {
                        let name = name.clone();
                        edit(Box::new(move |draft| connector::set_part(draft, "settings", &name, json!(e.value()))))
                    }
                };
                rsx! {
                    div { key: "{setting.name}",
                        label { class: ui::FIELD_LABEL, r#for: "{id}", "{setting.label}{required}" }
                        if setting.options.is_empty() {
                            input {
                                id: "{id}",
                                class: ui::INPUT,
                                r#type: "text",
                                placeholder: if setting.default.is_empty() { setting.placeholder } else { setting.default },
                                readonly: locked,
                                value: "{current}",
                                oninput: on_input,
                            }
                        } else {
                            select { id: "{id}", class: ui::INPUT, disabled: locked, onchange: on_input,
                                if !setting.options.contains(&current) {
                                    option { value: "{current}", selected: true, "{current}" }
                                }
                                for choice in setting.options {
                                    option { key: "{choice}", value: "{choice}", selected: choice == current, "{choice}" }
                                }
                            }
                        }
                    }
                }
            }
        }
        if is_webhook {
            WebhookAddress { id }
        }
        // The other properties, such as the name.
        for (value, field) in fields.iter().filter(|(_, f)| !OWN.contains(&f.key.as_str())).cloned() {
            PropertyField {
                cx,
                key: "{field.key}",
                node: id(),
                name: field.key.clone(),
                of: kind.clone(),
                label: (field.key == "name").then(|| t!("editor-row-name")),
                kind: field.kind.clone(),
                value,
                locked,
                on_change: move |value| set(field.key.clone(), value),
            }
        }
        CredentialFields { cx, id, kind: kind.clone(), locked, new: credentials, only: secrets.collect::<Vec<_>>() }
        if has_login {
            OAuth2Login { cx, id, kind, ready: deployed && !changed() }
        }
    }
}

fn type_label(kind: &str, input: &Input) -> String {
    match kind {
        "msg" | "flow" | "global" => format!("{kind}."),
        "jsonata" => t!("editor-type-jsonata"),
        "env" => t!("editor-type-env"),
        _ if !input.choices().is_empty() => t!("editor-type-choice"),
        "num" => t!("editor-type-num"),
        "json" => "JSON".to_owned(),
        _ => t!("editor-type-str"),
    }
}

/// A value with its property type: a constant, or a place where the runtime reads it.
#[component]
fn TypedField(
    id: String,
    input: Input,
    types: Vec<&'static str>,
    /// The type and the value.
    current: (String, String),
    locked: bool,
    on_change: EventHandler<(String, String)>,
) -> Element {
    let mut seen = use_signal(Seen::new);
    let (kind, value) = current;
    let choices = input.choices();
    let is_choice = kind == input.constant() && !choices.is_empty();
    let required = if input.required { " *" } else { "" };
    let label = format!("{}{required}", input.label);
    let known = types.contains(&kind.as_str());
    let change = {
        let kind = kind.clone();
        move |e: FormEvent| on_change.call((kind.clone(), e.value()))
    };
    rsx! {
        div {
            label { class: ui::FIELD_LABEL, r#for: "{id}", title: "{input.name}", "{label}" }
            div { class: "flex items-start gap-2",
                select {
                    class: "{ui::INPUT} w-28! shrink-0",
                    aria_label: t!("editor-typed", label : input.label.clone()),
                    disabled: locked,
                    onchange: {
                        let (input, kind, value) = (input.clone(), kind.clone(), value.clone());
                        move |e| {
                            let new = e.value();
                            let value = connector::change_type(&input, &mut seen.write(), (&kind, &value), &new);
                            on_change.call((new, value));
                        }
                    },
                    if !known {
                        option { value: "{kind}", selected: true, "{kind}" }
                    }
                    for t in types {
                        option { key: "{t}", value: "{t}", selected: t == kind, {type_label(t, &input)} }
                    }
                }
                if is_choice {
                    select { id: "{id}", class: "{ui::INPUT} min-w-0 flex-1", disabled: locked, onchange: change,
                        if !choices.contains(&value) {
                            option { value: "{value}", selected: true, "{value}" }
                        }
                        for choice in choices {
                            option { key: "{choice}", value: "{choice}", selected: choice == value,
                                if choice.is_empty() { "-" } else { "{choice}" }
                            }
                        }
                    }
                } else if kind == "json" {
                    textarea {
                        id: "{id}",
                        class: "{ui::INPUT} h-24 min-w-0 flex-1 resize-y font-mono text-xs",
                        spellcheck: "false",
                        placeholder: "{input.placeholder}",
                        readonly: locked,
                        value: "{value}",
                        oninput: change,
                    }
                } else {
                    input {
                        id: "{id}",
                        class: "{ui::INPUT} min-w-0 flex-1",
                        r#type: "text",
                        placeholder: "{input.placeholder}",
                        readonly: locked,
                        value: "{value}",
                        oninput: change,
                    }
                }
            }
            if !connector::is_valid(&kind, &value) {
                p { class: ui::FIELD_ERROR, role: "alert",
                    if kind == "json" { {t!("editor-type-json-bad")} } else { {t!("editor-type-num-bad")} }
                }
            }
        }
    }
}

/// A value that the user copies into the settings of the service.
#[component]
fn CopyField(id: String, label: String, value: String, help: String) -> Element {
    rsx! {
        div {
            label { class: ui::FIELD_LABEL, r#for: "{id}", "{label}" }
            input {
                id: "{id}",
                class: "{ui::INPUT} font-mono text-xs",
                r#type: "text",
                readonly: true,
                value: "{value}",
            }
            p { class: ui::FIELD_HELP, "{help}" }
        }
    }
}

#[component]
fn WebhookAddress(id: ReadSignal<String>) -> Element {
    let settings = use_resource(api::settings);
    match &*settings.read() {
        None => rsx! {},
        Some(Err(e)) => rsx! {
            p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-connector-address-failed", detail : e.clone())} }
        },
        Some(Ok(settings)) => rsx! {
            CopyField {
                id: "{id}-webhook",
                label: t!("editor-connector-address"),
                value: connector::webhook_address(settings, &api::origin(), &id.read()),
                help: t!("editor-connector-address-help"),
            }
        },
    }
}

/// A new page of the browser. It must open in the click, else the browser blocks it. The desktop
/// application opens the browser of the system, when it has the address.
struct Page(#[cfg(target_arch = "wasm32")] web_sys::Window);

impl Page {
    fn open() -> Option<Self> {
        #[cfg(target_arch = "wasm32")]
        {
            web_sys::window()?.open_with_url_and_target("", "_blank").ok()?.map(Self)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some(Self())
    }

    fn go(self, url: &str) -> Result<(), String> {
        #[cfg(target_arch = "wasm32")]
        {
            // The service must not control the page of the App.
            let _ = self.0.set_opener(&web_sys::wasm_bindgen::JsValue::NULL);
            let _ = self.0.location().set_href(url);
            Ok(())
        }
        #[cfg(not(target_arch = "wasm32"))]
        crate::native::open_url(url)
    }

    fn close(self) {
        #[cfg(target_arch = "wasm32")]
        let _ = self.0.close();
    }
}

/// The redirect URL, the button that logs in at the service, and its state.
#[component]
fn OAuth2Login(
    cx: Cx,
    id: ReadSignal<String>,
    kind: ReadSignal<String>,
    /// The runtime has the client id and the client secret of the form.
    ready: bool,
) -> Element {
    let mut error = use_signal(|| None::<String>);
    let mut saved = use_resource(move || async move {
        cx.rev.read();
        api::credentials(&kind(), &id()).await
    });
    // The user comes back from the page of the service.
    use_future(move || async move {
        const FOCUS: &str =
            "await new Promise((done) => addEventListener('focus', done, { once: true })); return true;";
        while document::eval(FOCUS).await.is_ok() {
            saved.restart();
        }
    });
    let logged_in =
        matches!(&*saved.read(), Some(Ok(saved)) if saved.get("has_accessToken").is_some_and(|v| *v == true));
    let redirect = api::url("/connectors/oauth2/callback");
    let login = {
        let redirect = redirect.clone();
        move |_| {
            let (page, redirect, blocked) = (Page::open(), redirect.clone(), t!("editor-connector-popup"));
            error.set(None);
            spawn(async move {
                match (api::oauth2_login(&id.peek(), &redirect).await, page) {
                    (Ok(url), Some(page)) => error.set(page.go(&url).err()),
                    (Ok(_), None) => error.set(Some(blocked)),
                    (Err(e), page) => {
                        if let Some(page) = page {
                            page.close();
                        }
                        error.set(Some(e));
                    }
                }
            });
        }
    };
    rsx! {
        CopyField {
            id: "{id}-redirect",
            label: t!("editor-connector-redirect"),
            value: redirect,
            help: t!("editor-connector-redirect-help"),
        }
        div {
            div { class: "flex flex-wrap items-center gap-3",
                button { class: ui::BTN_SECONDARY_SM, r#type: "button", disabled: !ready, onclick: login,
                    {t!("editor-connector-log-in")}
                }
                span { role: "status",
                    if logged_in {
                        ui::StateMark { state: ui::State::Ok, label: t!("editor-connector-logged-in") }
                    } else {
                        ui::StateMark { state: ui::State::Never, label: t!("editor-connector-logged-out") }
                    }
                }
            }
            if !ready {
                p { class: ui::FIELD_HELP, {t!("editor-connector-deploy-first")} }
            }
            if let Some(detail) = error() {
                p { class: ui::FIELD_ERROR, role: "alert", {t!("editor-connector-login-failed", detail : detail)} }
            }
        }
    }
}
