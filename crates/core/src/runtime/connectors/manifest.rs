//! The Manifest: the JSON file that describes one Connector (`docs/architecture/connectors.md` §3.3).
//! It is data without code. An unknown property or a bad value refuses the whole Manifest.

use std::collections::HashSet;
use std::path::Path;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The `format` of the Manifests that this build reads.
const FORMAT: u32 = 1;

/// The Manifests in the binary.
const BUILTINS: [&str; 5] = [
    include_str!("../../../connectors/github.json"),
    include_str!("../../../connectors/google-sheets.json"),
    include_str!("../../../connectors/notion.json"),
    include_str!("../../../connectors/slack.json"),
    include_str!("../../../connectors/telegram.json"),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Manifest {
    format: u32,
    /// The node set, and the node types `connector-<id>` and `connector-<id>-account`.
    pub id: String,
    pub name: String,
    /// Markdown for the help of the node.
    #[serde(default)]
    pub info: String,
    /// Where the content comes from, with its license or its terms.
    source: Vec<Source>,
    /// The hosts that can get the credentials: `host`, or `host:port` for another port.
    hosts: Vec<String>,
    /// `{token}` is the place of the token of a `path` login.
    pub base_url: String,
    #[serde(default)]
    pub headers: IndexMap<String, String>,
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    pub logins: Vec<Login>,
    #[serde(default)]
    pub errors: Errors,
    pub operations: Vec<Operation>,
}

fn default_color() -> String {
    "#a6bbcf".to_owned()
}

fn default_icon() -> String {
    "white-globe.svg".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    url: String,
    license: String,
}

/// A way to log in. An Account selects one with its `auth` property.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", deny_unknown_fields, rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum Login {
    /// `Authorization: Bearer <token>`.
    Bearer { label: String },
    /// The token is in the path of `baseUrl`.
    Path { label: String },
    /// The authorization code grant (RFC 6749 §4.1).
    Oauth2(OAuth2),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OAuth2 {
    pub label: String,
    pub authorize_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    #[serde(default = "default_separator")]
    pub scope_separator: String,
    /// More parameters of the authorization request.
    #[serde(default)]
    pub authorize_params: IndexMap<String, String>,
    /// PKCE with `S256` (RFC 7636).
    #[serde(default)]
    pub pkce: bool,
    #[serde(default)]
    pub client_auth: ClientAuth,
    #[serde(default)]
    pub token_body: TokenBody,
}

fn default_separator() -> String {
    " ".to_owned()
}

/// How the token request carries the client id and the client secret.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientAuth {
    #[default]
    Body,
    Basic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenBody {
    #[default]
    Form,
    Json,
}

impl Login {
    /// The `type` in the Manifest, and the `auth` of an Account.
    pub fn kind(&self) -> &'static str {
        match self {
            Login::Bearer { .. } => "bearer",
            Login::Path { .. } => "path",
            Login::Oauth2(_) => "oauth2",
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Login::Bearer { label } | Login::Path { label } | Login::Oauth2(OAuth2 { label, .. }) => label,
        }
    }
}

/// The errors in the JSON of a response. A path has dots: `error.message`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Errors {
    /// A boolean of the response: `false` is an error, also with HTTP 200.
    pub flag: Option<String>,
    pub message: Option<String>,
    /// The seconds to wait after HTTP 429, for a service without the `Retry-After` header.
    pub retry_after: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Operation {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub info: String,
    pub method: String,
    /// `{name}` is the place of a `path` field.
    pub path: String,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// The path of `msg.payload` in the response. Without it, the payload is the whole response.
    pub result: Option<String>,
    pub pagination: Option<Pagination>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    pub label: String,
    #[serde(rename = "in")]
    pub place: Place,
    /// The name in the request, when it is not `name`. In a body, dots make objects: `a.b`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Kind,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// The first value in the form. The Executor does not use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub placeholder: String,
    /// The value goes out as Base64.
    #[serde(default)]
    pub base64: bool,
    /// A `path` value can have `/`.
    #[serde(default)]
    pub slashes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Path,
    Query,
    Body,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    String,
    Number,
    Boolean,
    /// Any JSON value, in a body only.
    Json,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Pagination {
    pub next: Next,
    /// The parameter for the number of elements of one page, and its maximum.
    pub size_param: String,
    pub max_size: usize,
}

/// Where the next page is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
pub enum Next {
    /// `param` gets the text at `path` of the response. The parameters are in the body when the
    /// method has one, else in the query.
    Cursor { param: String, path: String },
    /// The `rel="next"` URL of the `Link` header (RFC 8288). The value must be `true`.
    Link(bool),
}

impl Field {
    pub fn key(&self) -> &str {
        self.key.as_deref().unwrap_or(&self.name)
    }
}

impl Operation {
    pub fn has_body(&self) -> bool {
        self.method != "GET"
    }
}

/// `value.a.b` for the path `a.b`.
pub fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |value, key| value.get(key))
}

/// Set `body.a.b` for the path `a.b`.
pub fn insert(body: &mut Map<String, Value>, path: &str, value: Value) {
    match path.split_once('.') {
        None => drop(body.insert(path.to_owned(), value)),
        Some((first, rest)) => {
            let inner = body.entry(first.to_owned()).or_insert_with(|| Value::Object(Map::new()));
            if !inner.is_object() {
                *inner = Value::Object(Map::new());
            }
            insert(inner.as_object_mut().expect("an object"), rest, value);
        }
    }
}

fn is_name(text: &str, more: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

/// The names between braces in `path`.
fn placeholders(path: &str) -> Vec<&str> {
    path.split('{').skip(1).filter_map(|part| part.split_once('}').map(|(name, _)| name)).collect()
}

fn is_loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

impl Manifest {
    /// Read a Manifest. The error names the first problem.
    pub fn parse(text: &str) -> Result<Self, String> {
        let manifest: Manifest = serde_json::from_str(text).map_err(|e| e.to_string())?;
        manifest.check().map_err(|e| format!("{}: {e}", manifest.id))?;
        Ok(manifest)
    }

    pub fn builtins() -> impl Iterator<Item = Self> {
        BUILTINS.into_iter().map(|text| Self::parse(text).expect("a Manifest of the binary is valid"))
    }

    pub fn node_type(&self) -> String {
        format!("connector-{}", self.id)
    }

    pub fn account_type(&self) -> String {
        format!("connector-{}-account", self.id)
    }

    pub fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|o| o.id == id)
    }

    /// Whether the credentials can go to `url`: HTTPS (or this machine) and a host of the Manifest.
    pub fn allows(&self, url: &url::Url) -> bool {
        let secure = url.scheme() == "https" || (url.scheme() == "http" && is_loopback(url));
        let Some(host) = url.host_str().filter(|_| secure) else { return false };
        let host = url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
        self.hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(&host))
    }

    fn check_url(&self, what: &str, text: &str) -> Result<(), String> {
        let url = url::Url::parse(text).map_err(|e| format!("{what}: {e}"))?;
        if !self.allows(&url) {
            return Err(format!("{what}: not HTTPS, or its host is not in `hosts`"));
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(format!("{what}: a user, a query or a fragment is not permitted"));
        }
        Ok(())
    }

    fn check(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!("format {} is not supported, this build reads format {FORMAT}", self.format));
        }
        if !is_name(&self.id, "-") || self.id.ends_with("-account") {
            return Err("`id` must have letters, digits and `-`, without `-account` at its end".to_owned());
        }
        if self.source.is_empty() || self.source.iter().any(|s| s.url.is_empty() || s.license.is_empty()) {
            return Err("`source` must give a `url` and a `license`".to_owned());
        }
        if !is_name(&self.icon, "-_./") || !is_name(&self.color, "#") {
            return Err("bad `icon` or `color`".to_owned());
        }
        self.check_url("baseUrl", &self.base_url.replace("{token}", "token"))?;
        for (name, value) in &self.headers {
            let reserved = ["authorization", "host", "cookie", "content-length", "content-type", "connection"];
            if !is_name(name, "-") || value.contains(['\r', '\n']) || reserved.contains(&&*name.to_ascii_lowercase()) {
                return Err(format!("header `{name}` is not permitted"));
            }
        }
        self.check_logins()?;
        if self.operations.is_empty() {
            return Err("no operation".to_owned());
        }
        let mut ids = HashSet::new();
        for operation in &self.operations {
            if !is_name(&operation.id, "-_.") || !ids.insert(&operation.id) {
                return Err(format!("operation `{}`: bad or double id", operation.id));
            }
            operation.check().map_err(|e| format!("operation `{}`: {e}", operation.id))?;
        }
        Ok(())
    }

    fn check_logins(&self) -> Result<(), String> {
        let mut kinds = HashSet::new();
        for login in &self.logins {
            if !kinds.insert(std::mem::discriminant(login)) {
                return Err("two logins have the same type".to_owned());
            }
            if let Login::Oauth2(oauth2) = login {
                self.check_url("authorizeUrl", &oauth2.authorize_url)?;
                self.check_url("tokenUrl", &oauth2.token_url)?;
            }
        }
        // A token in the path is in each URL, so the other logins cannot share `baseUrl` with it.
        let in_path = self.logins.iter().any(|l| matches!(l, Login::Path { .. }));
        if self.logins.is_empty() || (in_path && self.logins.len() > 1) || in_path != self.base_url.contains("{token}")
        {
            return Err("`logins` is empty, or `{token}` in `baseUrl` and the `path` login do not agree".to_owned());
        }
        Ok(())
    }
}

impl Operation {
    fn check(&self) -> Result<(), String> {
        if !matches!(self.method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
            return Err(format!("method `{}` is not supported", self.method));
        }
        if !self.path.starts_with('/') || self.path.contains(['?', '#']) {
            return Err("`path` must start with `/`, without a query".to_owned());
        }
        let mut names = HashSet::new();
        for field in &self.fields {
            let error = |text: &str| Err(format!("field `{}`: {text}", field.name));
            if !is_name(&field.name, "_") || !names.insert(&field.name) {
                return error("bad or double name");
            }
            if field.place == Place::Body && !self.has_body() {
                return error("a GET request has no body");
            }
            if field.kind == Kind::Json && field.place != Place::Body {
                return error("a JSON value must be in the body");
            }
            if field.kind != Kind::String && (field.base64 || !field.options.is_empty()) {
                return error("only a string can have `options` or `base64`");
            }
            if field.place == Place::Path && !field.required {
                return error("a value in the path must be required");
            }
        }
        let mut in_path: Vec<&str> =
            self.fields.iter().filter(|f| f.place == Place::Path).map(|f| f.name.as_str()).collect();
        let mut wanted = placeholders(&self.path);
        in_path.sort_unstable();
        wanted.sort_unstable();
        if in_path != wanted {
            return Err("the `path` fields and the names in `path` are not the same".to_owned());
        }
        if let Some(pagination) = &self.pagination {
            if pagination.max_size == 0 || matches!(pagination.next, Next::Link(false)) {
                return Err("bad pagination".to_owned());
            }
            let cursor = match &pagination.next {
                Next::Cursor { param, .. } => Some(param),
                Next::Link(_) => None,
            };
            let own = [Some(&pagination.size_param), cursor];
            if self.fields.iter().any(|f| own.contains(&Some(&f.key().to_owned()))) {
                return Err("a field has the name of a pagination parameter".to_owned());
            }
        }
        Ok(())
    }
}

/// The Manifests of a directory (`<userDir>/connectors`). A file that is not valid is in the
/// Node-RED log, and its node types are missing types for the flows.
pub fn scan_dir(dir: &Path) -> Vec<Manifest> {
    let mut paths: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    paths.retain(|p| p.extension().is_some_and(|e| e == "json"));
    paths.sort();
    let mut manifests = Vec::new();
    for path in paths {
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| Manifest::parse(&text)) {
            Ok(manifest) => manifests.push(manifest),
            Err(e) => crate::runtime::red_log::error(format!("Connector {} not loaded: {e}", path.display())),
        }
    }
    manifests
}
