//! Client of the PNeX Flow Admin API. The API follows the Node-RED Admin API
//! contract (https://nodered.org/docs/api/admin/), so the UI codes against it.
//! Same origin: the binary serves the UI and the API on one address.

use crate::auth;
use crate::flow::NodeDef;
use serde::Deserialize;
use serde_json::{Map, Value};

/// Node-RED API version 2: `GET /flows` answers `{ rev, flows }`.
const API_VERSION: (&str, &str) = ("Node-RED-API-Version", "v2");

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Flows {
    pub rev: String,
    pub flows: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FlowsState {
    pub state: String,
}

/// One node set of `GET /nodes`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct NodeSet {
    pub id: String,
    #[serde(default)]
    pub module: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

/// A flow tab or a subflow of `flows.json`, with its node count.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowSummary {
    pub id: String,
    pub name: String,
    pub subflow: bool,
    pub disabled: bool,
    pub nodes: usize,
}

/// The `httpAdminRoot` of the runtime without its last `/`: empty for `/`. The runtime writes it in the page.
pub fn root() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.document()?.query_selector("meta[name='pnex-admin-root']").ok()?)
            .and_then(|meta| meta.get_attribute("content"))
            .unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::native::server().root
}

/// URL of a path of the runtime, from its origin. The UI is under
/// `/app`, the API at the root.
pub fn url(path: &str) -> String {
    format!("{}{}{path}", origin(), root())
}

/// The scheme, the host and the port of the runtime: the ones of the page on the web.
pub fn origin() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    format!("http://127.0.0.1:{}", crate::native::server().port)
}

/// The desktop application never sends a request for the local runtime to a proxy.
pub fn client() -> reqwest::Client {
    #[cfg(target_arch = "wasm32")]
    {
        reqwest::Client::new()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static CLIENT: std::sync::LazyLock<reqwest::Client> =
            std::sync::LazyLock::new(|| reqwest::Client::builder().no_proxy().build().expect("HTTP client"));
        CLIENT.clone()
    }
}

/// Sends a request with the token of the session. HTTP 401 opens the login form.
pub async fn send(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let request = match auth::token() {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    let response = request.send().await?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        *auth::ASKED.write() = true;
    }
    Ok(response)
}

async fn get<T: for<'de> Deserialize<'de>>(path: &str) -> Result<T, String> {
    let request = client().get(url(path)).header(API_VERSION.0, API_VERSION.1).header("Accept", "application/json");
    let response = send(request).await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    response.json::<T>().await.map_err(|e| e.to_string())
}

/// Why the runtime refused a login.
pub enum LoginError {
    Refused,
    TooMany,
    Other(String),
}

/// How the user logs in (`GET /auth/login`): `credentials`, or empty for a login that is not a form.
pub async fn login_kind() -> Result<String, String> {
    let answer: Value = get("/auth/login").await?;
    Ok(answer["type"].as_str().unwrap_or_default().to_owned())
}

/// Opens a session (`POST /auth/token`), with the client name of the Editor.
pub async fn login(username: &str, password: &str) -> Result<Value, LoginError> {
    let other = |e: reqwest::Error| LoginError::Other(e.to_string());
    let body = serde_json::json!({
        "client_id": "node-red-editor", "grant_type": "password", "scope": "",
        "username": username, "password": password
    });
    let response = client().post(url("/auth/token")).json(&body).send().await.map_err(other)?;
    match response.status().as_u16() {
        200 => response.json().await.map_err(other),
        401 | 403 => Err(LoginError::Refused),
        429 => Err(LoginError::TooMany),
        status => Err(LoginError::Other(format!("HTTP {status}"))),
    }
}

/// Ends a session (`POST /auth/revoke`) and returns the page to open after it, if there is one.
pub async fn revoke(token: &str) -> Result<Option<String>, String> {
    let request = client().post(url("/auth/revoke")).json(&serde_json::json!({ "token": token }));
    let response = request.bearer_auth(token).send().await.map_err(|e| e.to_string())?;
    // HTTP 401: the session is already over.
    if !response.status().is_success() && response.status() != reqwest::StatusCode::UNAUTHORIZED {
        return Err(format!("HTTP {}", response.status()));
    }
    let answer: Value = serde_json::from_str(&response.text().await.unwrap_or_default()).unwrap_or_default();
    Ok(answer["redirect"].as_str().map(str::to_owned))
}

/// Answer of a deploy that the runtime refused.
#[derive(Clone, Debug, PartialEq)]
pub enum DeployError {
    /// Someone else deployed since the flows were loaded.
    Conflict,
    Other(String),
}

/// Deploys all flows (`POST /flows`, v2) and returns the new revision. `rev` is the revision that
/// the edit started from.
pub async fn deploy(flows: &[Value], rev: &str) -> Result<String, DeployError> {
    let other = |e: reqwest::Error| DeployError::Other(e.to_string());
    let request = client()
        .post(url("/flows"))
        .header(API_VERSION.0, API_VERSION.1)
        .header("Node-RED-Deployment-Type", "full")
        .json(&serde_json::json!({ "flows": flows, "rev": rev }));
    let response = send(request).await.map_err(other)?;
    let status = response.status();
    if status == reqwest::StatusCode::CONFLICT {
        return Err(DeployError::Conflict);
    }
    let body = response.text().await.map_err(other)?;
    let body: Value = serde_json::from_str(&body).unwrap_or(Value::String(body));
    match body.get("rev").and_then(Value::as_str) {
        Some(rev) if status.is_success() => Ok(rev.to_owned()),
        _ => {
            let detail = body.get("message").or(Some(&body)).and_then(Value::as_str).unwrap_or_default();
            Err(DeployError::Other(format!("HTTP {status} {detail}")))
        }
    }
}

/// The node types with their inputs, outputs and default values. The Admin API has them only in
/// the editor files (`GET /nodes` as HTML), as arguments of `RED.nodes.registerType`. This runs
/// their scripts, as the Editor does, with a `RED` that only records these calls.
pub async fn node_defs() -> Result<Vec<NodeDef>, String> {
    #[cfg(target_arch = "wasm32")]
    let script = dioxus::document::eval(&[NODE_FILES_JS, NODE_DEFS_JS].concat());
    #[cfg(not(target_arch = "wasm32"))]
    let script = {
        let mut script = dioxus::document::eval(&[NODE_FILES_NATIVE_JS, NODE_DEFS_JS].concat());
        let text = |path: String, accept: &'static str| async move {
            let response = send(client().get(url(&path)).header("Accept", accept)).await.map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("HTTP {}", response.status()));
            }
            response.text().await.map_err(|e| e.to_string())
        };
        script.send(text("/nodes".to_owned(), "text/html").await?).map_err(|e| e.to_string())?;
        let modules: Vec<String> = script.recv().await.map_err(|e| e.to_string())?;
        let french = crate::native::language().is_some_and(|l| l.to_ascii_lowercase().starts_with("fr"));
        let lang = if french { "fr" } else { "en-US" };
        let mut catalogs = Vec::new();
        for module in modules {
            let catalog = text(format!("/locales/{module}?lng={lang}"), "application/json").await;
            catalogs.push(catalog.ok().and_then(|c| serde_json::from_str(&c).ok()).unwrap_or(serde_json::json!({})));
        }
        script.send(catalogs).map_err(|e| e.to_string())?;
        script
    };
    let json: String = script.join().await.map_err(|e| e.to_string())?;
    serde_json::from_str(&json).map_err(|e| e.to_string())
}

/// The first part of the script on the web: the editor files and their texts, from the runtime.
#[cfg(target_arch = "wasm32")]
const NODE_FILES_JS: &str = r#"
const root = document.querySelector('meta[name="pnex-admin-root"]')?.content ?? '';
const token = JSON.parse(localStorage.getItem('auth-tokens' + root.replace(/\//g, '-')))?.access_token;
const headers = { Accept: 'text/html', ...(token && { Authorization: 'Bearer ' + token }) };
const answer = await fetch(root + '/nodes', { headers });
if (!answer.ok) throw new Error('HTTP ' + answer.status);
const html = await answer.text();
// The words of the forms, in the two languages of the App.
const lang = /^fr\b/i.test(navigator.language) ? 'fr' : 'en-US';
const modules = new Set([...html.matchAll(/\[red-module:([^\/\]]+)/g)].map((m) => m[1]));
const catalogs = await Promise.all([...modules].map(async (name) => {
  try {
    const answer = await fetch(root + '/locales/' + name + '?lng=' + lang, { headers: { ...headers, Accept: 'application/json' } });
    return answer.ok ? await answer.json() : {};
  } catch {
    return {};
  }
}));
"#;

/// The first part of the script on the desktop. The page has another origin than the runtime, so
/// Rust does the requests.
#[cfg(not(target_arch = "wasm32"))]
const NODE_FILES_NATIVE_JS: &str = r#"
const html = await dioxus.recv();
dioxus.send([...new Set([...html.matchAll(/\[red-module:([^\/\]]+)/g)].map((m) => m[1]))]);
const catalogs = await dioxus.recv();
"#;

/// Gets the node types from `html` and `catalogs`.
const NODE_DEFS_JS: &str = r#"
const page = new DOMParser().parseFromString(html, 'text/html');
const say = (key) => {
  const path = key.replace(/^[\w-]+:/, '').split('.');
  for (const catalog of catalogs) {
    const text = path.reduce((all, part) => all?.[part], catalog);
    if (typeof text === 'string') return text;
  }
};
// `RED._` gives the key of a text back, so it is translated here.
const label = (text) => (typeof text !== 'string' ? '' : /^[\w-]+:\S+$/.test(text) ? say(text) ?? '' : text);
const defs = [];
const stub = new Proxy(function () {}, {
  get: (_, key) => (key === Symbol.toPrimitive ? () => '' : key === Symbol.iterator ? undefined : stub),
  apply: () => stub,
  construct: () => stub,
});
const registerType = (type, def) => {
  const defaults = {};
  const config = {};
  for (const [key, property] of Object.entries(def.defaults || {})) {
    let value = property.value;
    if (typeof value === 'function') value = undefined;
    if (value !== undefined) defaults[key] = value;
    if (typeof property.type === 'string') config[key] = property.type;
  }
  // The Editor sets it when it opens the form.
  if (type === 'debug') defaults.targetType ??= 'msg';
  const credentials = {};
  for (const [key, property] of Object.entries(def.credentials || {})) credentials[key] = property.type || 'text';
  defs.push({ type, category: def.category || '', inputs: def.inputs || 0, outputs: def.outputs || 0, defaults, config, credentials, label: label(def.paletteLabel), order: [], labels: {}, choices: {}, placeholders: {}, long: [], words: {}, connector: def.connector });
};
const nodes = new Proxy({ registerType }, { get: (own, key) => own[key] || stub });
const RED = new Proxy({ nodes, _: (key) => key }, { get: (own, key) => own[key] || stub });
for (const script of page.querySelectorAll('script:not([src])')) {
  if (script.type && script.type !== 'text/javascript') continue;
  try {
    new Function('RED', '$', script.textContent)(RED, stub);
  } catch (error) {
    console.error('PNeX Flow: a node definition did not load', error);
  }
}
// The text of an element. The document has no window, so its content cannot run.
const words = (element) => {
  for (const part of [element, ...element.querySelectorAll('[data-i18n]')]) {
    const key = part.dataset.i18n;
    if (key && !key.startsWith('[')) part.innerHTML = say(key) ?? '';
  }
  return element.textContent.replace(/\s+/g, ' ').replace(/ ?: ?$/, '').trim();
};
for (const template of page.querySelectorAll('script[data-template-name]')) {
  const def = defs.find((def) => def.type === template.dataset.templateName);
  if (!def) continue;
  const form = new DOMParser().parseFromString(template.textContent, 'text/html');
  for (const input of form.querySelectorAll('[id^="node-input-"], [id^="node-config-input-"]')) {
    const key = input.id.replace(/^node-(config-)?input-/, '');
    const label = [...form.querySelectorAll('label')].find((label) => label.htmlFor === input.id);
    const text = label && words(label);
    if (text) def.labels[key] = text;
    def.order.push(key);
    const example = input.dataset.i18n?.match(/\[placeholder\]([^;]+)/)?.[1];
    const placeholder = example ? say(example) : input.placeholder;
    if (placeholder) def.placeholders[key] = placeholder;
    if (input.tagName === 'TEXTAREA') def.long.push(key);
    if (key.endsWith('-editor')) def.long.push(key.slice(0, -7));
    // The Editor fills an empty list with a script, so the App does not know its values.
    if (input.tagName === 'SELECT' && input.options.length > 1) {
      def.choices[key] = [...input.options].map((option) => [option.value, words(option) || option.value]);
    }
  }
}
for (const def of defs.filter((def) => def.type === 'switch' || def.type === 'change')) {
  for (const catalog of catalogs) {
    const { label, rules, action, ...own } = catalog[def.type] || {};
    for (const [key, text] of Object.entries({ ...own, ...label, ...rules, ...action })) {
      if (typeof text === 'string') def.words[key] = text;
    }
  }
}
return JSON.stringify(defs);
"#;

/// The credentials of a deployed node: its text values, and `has_<name>` in place of a password.
pub async fn credentials(kind: &str, id: &str) -> Result<Map<String, Value>, String> {
    // The Editor sends the type in this form too.
    let kind = if kind.starts_with("subflow:") { "subflow" } else { kind };
    get(&format!("/credentials/{}/{id}", kind.replace(' ', "-"))).await
}

pub async fn flows() -> Result<Flows, String> {
    get("/flows").await
}

pub async fn flows_state() -> Result<FlowsState, String> {
    get("/flows/state").await
}

/// The settings that the runtime gives to its interfaces.
pub async fn settings() -> Result<Value, String> {
    get("/settings").await
}

/// Starts the OAuth2 login of a deployed Account, and returns the page of the service.
pub async fn oauth2_login(account: &str, redirect: &str) -> Result<String, String> {
    let body = serde_json::json!({ "account": account, "redirectUri": redirect });
    let request = client().post(url("/connectors/oauth2/login")).json(&body);
    let response = send(request).await.map_err(|e| e.to_string())?;
    let status = response.status();
    let answer: Value = serde_json::from_str(&response.text().await.unwrap_or_default()).unwrap_or_default();
    match answer["url"].as_str().filter(|_| status.is_success()) {
        Some(url) => Ok(url.to_owned()),
        None => Err(answer["message"].as_str().map_or_else(|| format!("HTTP {status}"), str::to_owned)),
    }
}

/// Whether the runtime permits to start and stop the flows from its interface (`runtimeState`).
pub async fn can_set_flows_state() -> Result<bool, String> {
    let settings = settings().await?;
    Ok(settings["runtimeState"]["ui"] == true)
}

/// Starts or stops the flows (`POST /flows/state`). `state` is `start` or `stop`.
pub async fn set_flows_state(state: &str) -> Result<(), String> {
    post("/flows/state", serde_json::json!({ "state": state })).await
}

/// Starts an `inject` node, as its button in the Editor does.
pub async fn inject(id: &str) -> Result<(), String> {
    post(&format!("/inject/{id}"), serde_json::json!({})).await
}

async fn post(path: &str, body: Value) -> Result<(), String> {
    let response = send(client().post(url(path)).json(&body)).await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    Ok(())
}

pub async fn nodes() -> Result<Vec<NodeSet>, String> {
    get("/nodes").await
}

/// Tabs and subflows in file order, each with the count of nodes it holds
/// (`z` = its id). Configuration nodes (no `z`) are counted apart.
pub fn summarize(flows: &[Value]) -> (Vec<FlowSummary>, usize) {
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let mut out: Vec<FlowSummary> = flows
        .iter()
        .filter_map(|v| {
            let subflow = match v.get("type").and_then(Value::as_str)? {
                "tab" => false,
                "subflow" => true,
                _ => return None,
            };
            let id = str_of(v, "id");
            let label = if subflow { str_of(v, "name") } else { str_of(v, "label") };
            Some(FlowSummary {
                name: if label.is_empty() { id.clone() } else { label },
                id,
                subflow,
                disabled: v.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                nodes: 0,
            })
        })
        .collect();
    let mut config = 0;
    for v in flows {
        match v.get("type").and_then(Value::as_str) {
            Some("tab" | "subflow") | None => continue,
            _ => {}
        }
        match v.get("z").and_then(Value::as_str).filter(|z| !z.is_empty()) {
            Some(z) => {
                if let Some(f) = out.iter_mut().find(|f| f.id == z) {
                    f.nodes += 1;
                }
            }
            None => config += 1,
        }
    }
    (out, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summarizes_tabs_subflows_and_config_nodes() {
        let flows = json!([
            {"id": "t1", "type": "tab", "label": "Main"},
            {"id": "s1", "type": "subflow", "name": "Filter"},
            {"id": "t2", "type": "tab", "label": "", "disabled": true},
            {"id": "n1", "type": "inject", "z": "t1"},
            {"id": "n2", "type": "debug", "z": "t1"},
            {"id": "n3", "type": "change", "z": "s1"},
            {"id": "b1", "type": "mqtt-broker"}
        ]);
        let (tabs, config) = summarize(flows.as_array().unwrap());
        assert_eq!(config, 1);
        assert_eq!(tabs.len(), 3);
        assert_eq!((tabs[0].name.as_str(), tabs[0].nodes, tabs[0].subflow), ("Main", 2, false));
        assert_eq!((tabs[1].name.as_str(), tabs[1].nodes, tabs[1].subflow), ("Filter", 1, true));
        assert_eq!((tabs[2].name.as_str(), tabs[2].disabled), ("t2", true));
    }

    #[test]
    fn node_set_defaults_to_enabled() {
        let set: NodeSet = serde_json::from_value(json!({"id": "m/s", "types": ["inject"]})).unwrap();
        assert!(set.enabled);
    }
}
