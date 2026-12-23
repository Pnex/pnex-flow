//! The Manifest: the JSON file that describes one Connector (`docs/architecture/connectors.md` §3.4).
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
    /// The hosts that can get the credentials: `host`, or `host:port` for another port. `{name}` is
    /// a setting of the Account: see [`Manifest::resolve`].
    hosts: Vec<String>,
    /// `{token}` is the place of the token of a `path` login, `{user}` the user of a `basic` one.
    pub base_url: String,
    /// The values that each Account gives, for example the name of its site.
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// How the requests carry their `body` fields.
    #[serde(default)]
    pub body_type: BodyType,
    /// `{date}` is the time of the request (RFC 9110 §5.6.7).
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
    /// The events of the service, for the node `connector-<id>-trigger`.
    #[serde(default)]
    pub triggers: Vec<Trigger>,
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

/// A value of the Account that is not a secret. Its place is `{name}` in `hosts` and in the URLs.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Setting {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub placeholder: String,
    /// The value of an empty setting. Without it, the setting is required.
    #[serde(default)]
    pub default: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// The value is the address of a server of the user: `https://host:port/path`.
    #[serde(default)]
    pub server: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyType {
    #[default]
    Json,
    /// `application/x-www-form-urlencoded`. An object in an object is `a[b]`, a list is `a[0]`.
    Form,
    /// `multipart/form-data`, for a `file` field.
    Multipart,
    /// No body. Without values, the other types send an empty object or an empty form.
    None,
}

/// A way to log in. An Account selects one with its `auth` property.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", deny_unknown_fields, rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum Login {
    /// The service is open: the Account has no credentials.
    None { label: String },
    /// `Authorization: Bearer <token>`.
    Bearer { label: String },
    /// The token is in the path of `baseUrl`.
    Path { label: String },
    /// Headers with the credentials: `{token}` and `{user}` are their places.
    Header(Placed),
    /// Query parameters with the credentials.
    Query(Placed),
    /// Values of the body with the credentials, or of the query for a `GET`.
    Body(Placed),
    /// `Authorization: Basic` (RFC 7617).
    Basic(Basic),
    /// AWS Signature Version 4 of each request.
    Aws(Aws),
    /// A JWT with a short life, which the runtime signs for each request.
    Jwt(Jwt),
    /// The authorization code grant (RFC 6749 §4.1).
    Oauth2(OAuth2),
    /// The client credentials grant (RFC 6749 §4.4): no login in the browser.
    Client(OAuth2),
    /// A first request with the credentials gives a token for the next ones. It is in memory only.
    Session(Session),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Placed {
    pub label: String,
    pub values: IndexMap<String, String>,
    /// The label of the second secret, for a service with two.
    pub user_label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Basic {
    pub label: String,
    /// Without it, the user name does not come from the Account.
    pub user_label: Option<String>,
    #[serde(default = "default_user")]
    pub user: String,
    #[serde(default = "default_password")]
    pub password: String,
}

fn default_user() -> String {
    "{user}".to_owned()
}

fn default_password() -> String {
    "{token}".to_owned()
}

/// The user of the Account is the access key id, the token is the secret access key.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Aws {
    pub label: String,
    pub user_label: String,
    /// The name of the service in the signature.
    pub service: String,
    /// `{name}` is a setting of the Account.
    pub region: String,
}

/// `Authorization: <scheme> <JWT>`, signed with HS256. The token of the Account is `id:secret`, with
/// the secret in hexadecimal.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Jwt {
    pub label: String,
    pub scheme: String,
    pub audience: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Session {
    pub label: String,
    pub user_label: Option<String>,
    /// The first request is a `POST` to this URL.
    pub url: String,
    /// Its JSON body: `{token}` and `{user}` are the credentials of the Account.
    pub body: IndexMap<String, String>,
    /// The path of the token in the response. A new login comes after an HTTP 401, or before the end of
    /// a token that is a JWT.
    pub token: String,
    /// The headers of the next requests: `{token}` is the token of the session.
    pub values: IndexMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OAuth2 {
    pub label: String,
    /// Only for the authorization code grant.
    #[serde(default)]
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
    /// Only for `client`: more parameters of the token request. `grant_type` replaces the standard
    /// one. `{name}` is a setting of the Account.
    #[serde(default)]
    pub token_params: IndexMap<String, String>,
    /// Only for `client`: the header that has the token, in place of `Authorization: Bearer`.
    #[serde(default)]
    pub token_header: Option<String>,
    /// More headers of each request: `{extra}` is the third value of the Account, `{clientId}` its client id.
    #[serde(default)]
    pub headers: IndexMap<String, String>,
    /// The label of the third value.
    pub extra_label: Option<String>,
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
            Login::None { .. } => "none",
            Login::Bearer { .. } => "bearer",
            Login::Path { .. } => "path",
            Login::Header(_) => "header",
            Login::Query(_) => "query",
            Login::Body(_) => "body",
            Login::Basic(_) => "basic",
            Login::Aws(_) => "aws",
            Login::Jwt(_) => "jwt",
            Login::Oauth2(_) => "oauth2",
            Login::Client(_) => "client",
            Login::Session(_) => "session",
        }
    }

    /// The label of the second value of the Account, when the login has one.
    pub fn user_label(&self) -> Option<&str> {
        match self {
            Login::Header(placed) | Login::Query(placed) | Login::Body(placed) => placed.user_label.as_deref(),
            Login::Basic(basic) => basic.user_label.as_deref(),
            Login::Aws(aws) => Some(&aws.user_label),
            Login::Session(session) => session.user_label.as_deref(),
            _ => None,
        }
    }

    /// Whether the second value is the name of a user, which is not a secret.
    pub fn has_user_name(&self) -> bool {
        self.user_label().is_some() && matches!(self, Login::Basic(_) | Login::Session(_))
    }

    /// The label of the third value of the Account. The one of `aws` can be empty: a key of an IAM user has none.
    pub fn extra_label(&self) -> Option<&str> {
        match self {
            Login::Aws(_) => Some("Session token, for a temporary key"),
            Login::Oauth2(oauth2) | Login::Client(oauth2) => oauth2.extra_label.as_deref(),
            _ => None,
        }
    }

    /// The texts with the places of the credentials.
    fn templates(&self) -> Vec<&String> {
        match self {
            Login::Header(placed) | Login::Query(placed) | Login::Body(placed) => placed.values.values().collect(),
            Login::Basic(basic) => vec![&basic.user, &basic.password],
            Login::Session(session) => session.body.values().collect(),
            _ => Vec::new(),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Login::None { label } | Login::Bearer { label } | Login::Path { label } => label,
            Login::Header(placed) | Login::Query(placed) | Login::Body(placed) => &placed.label,
            Login::Basic(basic) => &basic.label,
            Login::Aws(aws) => &aws.label,
            Login::Jwt(jwt) => &jwt.label,
            Login::Oauth2(oauth2) | Login::Client(oauth2) => &oauth2.label,
            Login::Session(session) => &session.label,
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
    /// A list of errors: an element is an error, also with HTTP 200 (GraphQL). Its `message` is the text.
    pub list: Option<String>,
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
    /// Another place of the API than the one of the Manifest.
    pub base_url: Option<String>,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// The constant parts of the request.
    #[serde(default)]
    pub query: IndexMap<String, String>,
    #[serde(default)]
    pub headers: IndexMap<String, String>,
    #[serde(default)]
    pub body: Map<String, Value>,
    pub body_type: Option<BodyType>,
    #[serde(default)]
    pub response: ResponseType,
    /// One more list of errors, as `errors.list`.
    pub error_list: Option<String>,
    /// The path of `msg.payload` in the response. Without it, the payload is the whole response.
    pub result: Option<String>,
    pub pagination: Option<Pagination>,
}

/// What the service sends back, and the type of `msg.payload`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseType {
    #[default]
    Json,
    /// As JSON: the root element is the response, and each value is a text. The rule is the one of the
    /// `xml` node with `explicitArray` and `explicitRoot` off.
    Xml,
    Text,
    /// A file: the payload is a buffer.
    Binary,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    pub label: String,
    /// Required in an Operation. A trigger names its fields in the templates of its requests.
    #[serde(rename = "in", default)]
    pub place: Place,
    /// The name in the request, when it is not `name`. In a body and in a header, dots make objects:
    /// `a.b`.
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    #[default]
    #[serde(skip_deserializing)]
    Unset,
    Path,
    Query,
    Body,
    /// The value is the whole body: any JSON, or the bytes of a file.
    Content,
    /// A header of the request, with the name `headers` in the file.
    #[serde(rename = "headers")]
    Header,
    /// The name of the file of a `multipart` body.
    Filename,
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
    /// The bytes of a buffer or a text, for `content` or a `multipart` body.
    File,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Pagination {
    pub next: Next,
    /// The parameter for the number of elements of one page, and its maximum. A service without
    /// this parameter has none of the two.
    pub size_param: Option<String>,
    #[serde(default)]
    pub max_size: usize,
    /// A boolean of the response: the list ends when it is not `true`, or not `false` for `!path`.
    pub more: Option<String>,
    /// The service omits an empty list: a response without `result` is an empty page, not an error.
    #[serde(default)]
    pub omits_empty: bool,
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
    /// The URL at this path of the response. It can be relative.
    Url(String),
    /// `param` is the number of the page, from `start`. The list ends at an empty page.
    Page { param: String, start: u64 },
    /// `param` is the number of the elements before the page. The list ends at an empty page.
    Offset { param: String },
    /// `param` is the text at `path` of the last element. The list ends at an empty page.
    Last { param: String, path: String },
}

impl Next {
    pub fn param(&self) -> Option<&String> {
        match self {
            Next::Cursor { param, .. }
            | Next::Page { param, .. }
            | Next::Offset { param }
            | Next::Last { param, .. } => Some(param),
            Next::Link(_) | Next::Url(_) => None,
        }
    }
}

/// Something that happens in the service and starts a flow: a `webhook` or a `poll`, not both.
///
/// The requests are templates: a text `{name}` is the value of a field or of the runtime. In a
/// body or a query, a `{name}` without a value is not in the request.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Trigger {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub info: String,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// The service gives its events to one receiver of a token only.
    #[serde(default)]
    pub exclusive: bool,
    pub webhook: Option<Webhook>,
    pub poll: Option<Poll>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub query: Map<String, Value>,
    #[serde(default)]
    pub body: Map<String, Value>,
    pub result: Option<String>,
    pub pagination: Option<Pagination>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Webhook {
    pub verify: Verify,
    /// The label of the secret that the user copies from the service. Without it, the runtime
    /// makes the secret and gives it in `register`.
    pub secret: Option<String>,
    /// The unique id of the event: a delivery with a known id is a duplicate.
    pub id: Part,
    /// `msg.topic`.
    pub topic: Option<Part>,
    /// Topics that are not events of the user, for example a ping.
    #[serde(default)]
    pub ignore: Vec<String>,
    pub challenge: Option<Challenge>,
    /// The body path of the secret, in the first request of a service that sends it unsigned.
    pub handshake: Option<String>,
    /// The body path of `msg.payload`. Without it, the payload is the whole body.
    pub result: Option<String>,
    pub register: Option<Register>,
}

/// How a request proves that it comes from the service.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
pub enum Verify {
    /// The header is `prefix` and the hexadecimal HMAC-SHA256 of the raw body.
    Hmac(Hmac),
    /// The header `header` is the secret itself.
    Token { header: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Hmac {
    pub header: String,
    #[serde(default)]
    pub prefix: String,
    pub timestamp: Option<Timestamp>,
}

/// The time of the request is in the signature: `<before><time>:<body>`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Timestamp {
    pub header: String,
    pub before: String,
    /// The largest difference with the local clock, in seconds.
    pub tolerance: u64,
}

/// A part of a webhook request: a header, or a path in the JSON body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
pub enum Part {
    Header(String),
    Body(String),
}

/// A value of a response or a request that has a meaning: `path` has the text `is`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Test {
    pub path: String,
    pub is: String,
}

/// A signed request that asks for a text of its body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Challenge {
    pub when: Test,
    pub reply: String,
}

/// The API of the webhooks of the service. `{url}`, `{secret}` and `{hook}` are the values of the
/// runtime, `{first}` is `true` when the node has no state yet.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Register {
    /// The webhooks that exist: a list, or one object.
    pub find: Request,
    /// The path of the address, and of the id, in an element of `find`.
    pub url: String,
    pub id: Option<String>,
    pub create: Request,
    /// Without it, `create` also changes a webhook.
    pub update: Option<Request>,
    pub remove: Request,
    pub recover: Option<Recover>,
}

/// Ask again for the deliveries that failed, for a service that does not repeat them itself.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Recover {
    pub list: Request,
    /// The path of the id that all the deliveries of one event share.
    pub event: String,
    /// The path of the id of the delivery: `{delivery}` in `again`.
    pub delivery: String,
    pub success: Test,
    pub again: Request,
    /// The seconds before the service knows that a delivery failed.
    pub delay: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Poll {
    pub request: Request,
    /// The first value in the form, in seconds.
    pub interval: u64,
    /// The service keeps the request open for `{wait}` seconds: no wait between two requests.
    #[serde(default)]
    pub long: bool,
    pub cursor: Cursor,
}

/// How the runtime knows the events that it has.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
pub enum Cursor {
    /// `{cursor}` is the number at this path of the last event, plus 1. It confirms the events
    /// before it. The first request has `-1`: the last event only.
    Offset(String),
    /// `{cursor}` is a time. The events are in the order of their time.
    Time(TimeCursor),
    /// The number of rows of the list at this path. The service omits an empty list.
    Count(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TimeCursor {
    pub path: String,
    /// The paths that make one id for the event.
    pub id: Vec<String>,
    /// The seconds that each request reads again: the service can show an event late.
    pub overlap: u64,
    /// `{cursor}` has no milliseconds, for a service that does not read them.
    #[serde(default)]
    pub seconds: bool,
    /// The age of an event in seconds before the flow gets it, for a time that is not exact.
    #[serde(default)]
    pub delay: u64,
}

impl ResponseType {
    /// Whether the payload is an answer with paths, not a text or a file.
    pub fn is_data(self) -> bool {
        matches!(self, ResponseType::Json | ResponseType::Xml)
    }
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

/// `value.a[0].b` for the path `a.0.b`. A key that is the whole path comes first: `@odata.nextLink`.
pub fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    value.get(path).or_else(|| {
        path.split('.').try_fold(value, |value, key| match value {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?),
            value => value.get(key),
        })
    })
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

/// Whether a Manifest can set this header: not one that the Executor makes.
fn check_header(name: &str, value: &str) -> Result<(), String> {
    let reserved = ["authorization", "host", "cookie", "content-length", "content-type", "connection"];
    if !is_name(name, "-_") || value.contains(['\r', '\n']) || reserved.contains(&&*name.to_ascii_lowercase()) {
        return Err(format!("header `{name}` is not permitted"));
    }
    Ok(())
}

pub fn is_loopback(url: &url::Url) -> bool {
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

    pub fn trigger_type(&self) -> String {
        format!("connector-{}-trigger", self.id)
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

    /// The Manifest of one Account: `settings` are its values. Each `{name}` of `hosts` and of the
    /// URLs gets its value, then the URLs pass the same check as in a Manifest without settings. So
    /// the credentials go to a fixed list of hosts here too: a host of the Manifest where the
    /// Account gives one label or an option, or the one server of the Account.
    ///
    /// The Operations are not in the result: they are the same for all the Accounts.
    pub fn resolve(&self, settings: &Map<String, Value>) -> Result<Self, String> {
        if let Some(name) = settings.keys().find(|name| !self.settings.iter().any(|s| s.name == **name)) {
            return Err(format!("unknown setting `{name}`"));
        }
        let mut manifest = Manifest { operations: Vec::new(), triggers: Vec::new(), ..self.clone() };
        for setting in &self.settings {
            let value = settings.get(&setting.name).and_then(Value::as_str).unwrap_or_default().trim();
            let value = if value.is_empty() { &setting.default } else { value };
            let error = |text: String| format!("setting `{}`: {text}", setting.name);
            if value.is_empty() {
                return Err(error("it has no value".to_owned()));
            }
            let place = format!("{{{}}}", setting.name);
            let (host, value) = if setting.server {
                server(value).map_err(error)?
            } else {
                // A value of a host is one label, so it cannot add a domain, a port or a path.
                let in_host = self.hosts.iter().any(|host| host.contains(&place));
                let listed = setting.options.iter().any(|option| option == value);
                let label = value.len() <= 63 && is_name(value, if in_host { "-" } else { "-_." });
                if !listed && (!setting.options.is_empty() || !label || value.trim_matches('.').is_empty()) {
                    return Err(error(format!("`{value}` is not permitted")));
                }
                (value.to_owned(), value.to_owned())
            };
            let fill = |text: &mut String, value: &str| *text = text.replace(&place, value);
            manifest.hosts.iter_mut().for_each(|text| fill(text, &host));
            fill(&mut manifest.base_url, &value);
            for login in &mut manifest.logins {
                if let Login::Aws(aws) = login {
                    fill(&mut aws.region, &value);
                }
                if let Login::Session(session) = login {
                    fill(&mut session.url, &value);
                }
                if let Login::Oauth2(oauth2) | Login::Client(oauth2) = login {
                    fill(&mut oauth2.authorize_url, &value);
                    fill(&mut oauth2.token_url, &value);
                    oauth2.token_params.values_mut().for_each(|text| fill(text, &value));
                }
            }
        }
        manifest.check_urls()?;
        Ok(manifest)
    }

    fn check_urls(&self) -> Result<(), String> {
        self.check_url("baseUrl", &self.base_url.replace("{token}", "token").replace("{user}", "user"))?;
        for login in &self.logins {
            if let Login::Session(session) = login {
                self.check_url("the `url` of the session", &session.url)?;
            }
            if let Login::Oauth2(oauth2) | Login::Client(oauth2) = login {
                self.check_url("tokenUrl", &oauth2.token_url)?;
                if matches!(login, Login::Oauth2(_)) {
                    self.check_url("authorizeUrl", &oauth2.authorize_url)?;
                }
            }
        }
        Ok(())
    }

    /// The settings, and the URLs with an example of each value.
    fn check_settings(&self) -> Result<(), String> {
        let mut names = HashSet::new();
        for setting in &self.settings {
            let error = |text: &str| Err(format!("setting `{}`: {text}", setting.name));
            if !is_name(&setting.name, "_")
                || ["token", "user"].contains(&&*setting.name)
                || !names.insert(&setting.name)
            {
                return error("bad or double name");
            }
            if setting.server && !setting.options.is_empty() {
                return error("a server has no `options`");
            }
        }
        for host in &self.hosts {
            let used = placeholders(host);
            let Some(setting) = used.first().map(|name| self.settings.iter().find(|s| s.name == *name)) else {
                if host.contains(['{', '}']) {
                    return Err(format!("host `{host}`: bad `{{name}}`"));
                }
                continue;
            };
            let setting = setting.ok_or_else(|| format!("host `{host}`: `{{{}}}` is not a setting", used[0]))?;
            let place = format!("{{{}}}", setting.name);
            // `{name}.example.com`: the domain of the service is in the Manifest.
            let fixed =
                host.strip_prefix(&format!("{place}.")).is_some_and(|rest| is_name(rest, "-.") && rest.contains('.'));
            let whole = setting.server && *host == place;
            if used.len() > 1 || !(whole || (!setting.server && (fixed || !setting.options.is_empty()))) {
                return Err(format!(
                    "host `{host}`: a setting is the first label before a domain, an option, or a server"
                ));
            }
        }
        // Each option and each default is a part of the Manifest, so each one must be good.
        let count = self.settings.iter().map(|s| s.options.len()).max().unwrap_or(0).max(1);
        for i in 0..=count {
            let example = |s: &Setting| match s.options.get(i % s.options.len().max(1)) {
                _ if i == count && !s.default.is_empty() => String::new(),
                Some(option) => option.clone(),
                None if s.server => "https://example.com".to_owned(),
                None => "x".to_owned(),
            };
            let values = self.settings.iter().map(|s| (s.name.clone(), Value::String(example(s))));
            self.resolve(&values.collect())?;
        }
        Ok(())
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
        if !is_name(&self.id, "-") || self.id.ends_with("-account") || self.id.ends_with("-trigger") {
            return Err("`id` must have letters, digits and `-`, without `-account` or `-trigger` at its end".into());
        }
        if self.source.is_empty() || self.source.iter().any(|s| s.url.is_empty() || s.license.is_empty()) {
            return Err("`source` must give a `url` and a `license`".to_owned());
        }
        if !is_name(&self.icon, "-_./") || !is_name(&self.color, "#") {
            return Err("bad `icon` or `color`".to_owned());
        }
        self.check_settings()?;
        self.headers.iter().try_for_each(|(name, value)| check_header(name, value))?;
        self.check_logins()?;
        if self.operations.is_empty() {
            return Err("no operation".to_owned());
        }
        let mut ids = HashSet::new();
        for operation in &self.operations {
            if !is_name(&operation.id, "-_.") || !ids.insert(&operation.id) {
                return Err(format!("operation `{}`: bad or double id", operation.id));
            }
            let error = |e| format!("operation `{}`: {e}", operation.id);
            operation.check(self.body_type).map_err(error)?;
            self.logins.iter().try_for_each(|login| operation.check_login(login)).map_err(error)?;
            if let Some(base_url) = &operation.base_url {
                self.check_url("baseUrl", base_url).map_err(error)?;
            }
        }
        let mut ids = HashSet::new();
        for trigger in &self.triggers {
            if !is_name(&trigger.id, "-_.") || !ids.insert(&trigger.id) {
                return Err(format!("trigger `{}`: bad or double id", trigger.id));
            }
            trigger.check().map_err(|e| format!("trigger `{}`: {e}", trigger.id))?;
        }
        Ok(())
    }

    fn check_logins(&self) -> Result<(), String> {
        let mut kinds = HashSet::new();
        for login in &self.logins {
            if !kinds.insert(std::mem::discriminant(login)) {
                return Err("two logins have the same type".to_owned());
            }
            let used = |place: &str| {
                login.templates().iter().any(|t| t.contains(place))
                    || (matches!(login, Login::Basic(_)) && self.base_url.contains(place))
                    || matches!(login, Login::Aws(_))
            };
            if used("{user}") != login.user_label().is_some() {
                return Err(format!("login `{}`: `userLabel` and `{{user}}` do not agree", login.kind()));
            }
            match login {
                Login::Header(_) | Login::Query(_) | Login::Body(_) | Login::Basic(_) | Login::Session(_)
                    if !used("{token}") =>
                {
                    return Err(format!("login `{}`: `{{token}}` is missing", login.kind()));
                }
                Login::Session(session) if !session.values.values().any(|value| value.contains("{token}")) => {
                    return Err("login `session`: `{token}` is not in `values`".to_owned());
                }
                // The Executor sets the other ones of the request.
                Login::Header(Placed { values, .. }) | Login::Session(Session { values, .. }) => {
                    let names = values.iter().filter(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
                    names.into_iter().try_for_each(|(name, value)| check_header(name, value))?;
                }
                Login::Aws(aws) => {
                    let mut region = aws.region.clone();
                    for setting in &self.settings {
                        region = region.replace(&format!("{{{}}}", setting.name), "x");
                    }
                    if !is_name(&region, "-") || !is_name(&aws.service, "-") {
                        return Err("login `aws`: bad `region` or `service`".to_owned());
                    }
                }
                Login::Jwt(jwt) if !is_name(&jwt.scheme, "-") => return Err("login `jwt`: bad `scheme`".to_owned()),
                Login::Client(oauth2) if !oauth2.authorize_url.is_empty() || oauth2.pkce => {
                    return Err("a `client` login has no `authorizeUrl` and no `pkce`".to_owned());
                }
                Login::Client(oauth2) => {
                    oauth2.token_header.as_ref().map_or(Ok(()), |name| check_header(name, ""))?;
                    for (name, value) in &oauth2.token_params {
                        let known = |place: &&str| self.settings.iter().any(|s| s.name == **place);
                        if ["client_id", "client_secret", "scope"].contains(&&**name)
                            || placeholders(value).iter().any(|place| !known(place))
                        {
                            return Err(format!("bad `tokenParams`: `{name}`"));
                        }
                    }
                }
                Login::Oauth2(oauth2) if oauth2.token_header.is_some() || !oauth2.token_params.is_empty() => {
                    return Err("only a `client` login has a `tokenHeader` or `tokenParams`".to_owned());
                }
                _ => {}
            }
        }
        for login in &self.logins {
            let (Login::Oauth2(oauth2) | Login::Client(oauth2)) = login else { continue };
            oauth2.headers.iter().try_for_each(|(name, value)| check_header(name, value))?;
            let places: Vec<&str> = oauth2.headers.values().flat_map(|value| placeholders(value)).collect();
            if places.iter().any(|place| !["extra", "clientId"].contains(place))
                || places.contains(&"extra") != oauth2.extra_label.is_some()
            {
                return Err(format!("login `{}`: `extraLabel` and `{{extra}}` do not agree", login.kind()));
            }
        }
        // The Account has one place for `{user}`: a name that the editor shows, or a secret.
        let user = |name| self.logins.iter().any(|l| l.user_label().is_some() && l.has_user_name() == name);
        if user(true) && user(false) {
            return Err("a `basic` login and another login cannot both have a `userLabel`".to_owned());
        }
        if self.base_url.contains("{user}") && !matches!(self.logins.as_slice(), [Login::Basic(_)]) {
            return Err("`{user}` in `baseUrl` needs a `basic` login only".to_owned());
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
    fn check_request(&self) -> Result<(), String> {
        if !matches!(self.method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
            return Err(format!("method `{}` is not supported", self.method));
        }
        if !self.path.starts_with('/') || self.path.contains(['?', '#']) {
            return Err("`path` must start with `/`, without a query".to_owned());
        }
        if self.pagination.as_ref().is_some_and(|p| {
            p.size_param.is_some() != (p.max_size > 0)
                || matches!(p.next, Next::Link(false))
                || (p.omits_empty && self.result.is_none())
        }) {
            return Err("bad pagination".to_owned());
        }
        Ok(())
    }

    /// The values of a `body` login need a place that no field can take.
    fn check_login(&self, login: &Login) -> Result<(), String> {
        let Login::Body(placed) = login else { return Ok(()) };
        if self.fields.iter().any(|f| f.place == Place::Content) {
            return Err("a `body` login and a `content` field cannot both be the body".to_owned());
        }
        let names = self.fields.iter().filter(|f| matches!(f.place, Place::Body | Place::Query)).map(|f| f.key());
        let mut names = names.chain(self.body.keys().chain(self.query.keys()).map(String::as_str));
        match names.find(|name| placed.values.contains_key(name.split('.').next().unwrap_or_default())) {
            Some(name) => Err(format!("`{name}` is a value of the login")),
            None => Ok(()),
        }
    }

    fn check(&self, body_type: BodyType) -> Result<(), String> {
        self.check_request()?;
        // The type of a file is a value of the user or of the service. A service can have its own JSON type.
        let is_json = |value: &str| value.ends_with("+json") || value.starts_with("application/x-amz-json-");
        let has_file = self.fields.iter().any(|f| f.place == Place::Content && f.kind == Kind::File);
        let check_header = |name: &str, value: &str| {
            let is_type = name.eq_ignore_ascii_case("content-type") && !value.contains(['\r', '\n']);
            if is_type && (has_file || is_json(value)) { Ok(()) } else { check_header(name, value) }
        };
        self.headers.iter().try_for_each(|(name, value)| check_header(name, value))?;
        let multipart = self.body_type.unwrap_or(body_type) == BodyType::Multipart;
        let count = |place| self.fields.iter().filter(|f| f.place == place).count();
        let files = self.fields.iter().filter(|f| f.place == Place::Body && f.kind == Kind::File).count();
        if (count(Place::Body) > 0 || !self.body.is_empty() || self.body_type.is_some()) && count(Place::Content) > 0 {
            return Err("a `content` field is the whole body".to_owned());
        }
        if count(Place::Content) > 1 || files > 1 || count(Place::Filename) > files || (files == 1 && !multipart) {
            return Err("a request has one file, in a `content` field or in a `multipart` body".to_owned());
        }
        if !self.has_body() && !self.body.is_empty() {
            return Err("a GET request has no body".to_owned());
        }
        if self.body_type == Some(BodyType::None) && (count(Place::Body) > 0 || !self.body.is_empty()) {
            return Err("the `bodyType` is `none`".to_owned());
        }
        if !self.response.is_data() && (self.result.is_some() || self.pagination.is_some()) {
            return Err("only a JSON response or an XML one has a `result` or a `pagination`".to_owned());
        }
        let mut names = HashSet::new();
        for field in &self.fields {
            let error = |text: &str| Err(format!("field `{}`: {text}", field.name));
            if !is_name(&field.name, "_") || !names.insert(&field.name) {
                return error("bad or double name");
            }
            if field.place == Place::Unset {
                return error("`in` is missing");
            }
            if matches!(field.place, Place::Body | Place::Content) && !self.has_body() {
                return error("a GET request has no body");
            }
            if field.kind == Kind::Json && !matches!(field.place, Place::Body | Place::Content) {
                return error("a JSON value must be in the body");
            }
            if field.kind == Kind::File && !matches!(field.place, Place::Body | Place::Content) {
                return error("a file must be in the body");
            }
            if field.place == Place::Content && !matches!(field.kind, Kind::Json | Kind::File) {
                return error("a `content` is a `json` or a `file`");
            }
            if field.place == Place::Header {
                check_header(field.key().split('.').next().unwrap_or_default(), "")
                    .map_err(|e| format!("field `{}`: {e}", field.name))?;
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
            let own = [pagination.size_param.as_ref(), pagination.next.param()];
            if self.fields.iter().any(|f| own.contains(&Some(&f.key().to_owned()))) {
                return Err("a field has the name of a pagination parameter".to_owned());
            }
        }
        Ok(())
    }
}

/// The host and the address of a server of the user, without the last `/`.
fn server(text: &str) -> Result<(String, String), String> {
    let url = url::Url::parse(text).map_err(|e| format!("`{text}`: {e}"))?;
    let host = url.host_str().ok_or("it has no host")?;
    let host = url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
    // A `{` in the path would be a place for a credential.
    if text.contains(['{', '}']) || url.path().contains("//") {
        return Err("its path is not permitted".to_owned());
    }
    Ok((host, url.as_str().trim_end_matches('/').to_owned()))
}

/// The names of the `{name}` texts of a template.
fn template_names<'a>(value: &'a Value, names: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => {
            names.extend(text.strip_prefix('{').and_then(|t| t.strip_suffix('}')).filter(|t| is_name(t, "_")))
        }
        Value::Array(items) => items.iter().for_each(|item| template_names(item, names)),
        Value::Object(items) => items.values().for_each(|item| template_names(item, names)),
        _ => {}
    }
}

impl Request {
    fn check(&self, known: &[&str]) -> Result<(), String> {
        self.operation().check_request()?;
        if self.method == "GET" && !self.body.is_empty() {
            return Err("a GET request has no body".to_owned());
        }
        let mut names = placeholders(&self.path);
        self.query.values().chain(self.body.values()).for_each(|value| template_names(value, &mut names));
        match names.into_iter().find(|name| !known.contains(name)) {
            Some(name) => Err(format!("`{{{name}}}` is not known here")),
            None => Ok(()),
        }
    }

    /// The Operation that the Executor runs. The path and the body come from the template.
    pub fn operation(&self) -> Operation {
        Operation {
            id: String::new(),
            name: String::new(),
            info: String::new(),
            method: self.method.clone(),
            path: self.path.clone(),
            base_url: None,
            fields: Vec::new(),
            query: Default::default(),
            headers: Default::default(),
            body: Map::new(),
            body_type: None,
            response: ResponseType::Json,
            error_list: None,
            result: self.result.clone(),
            pagination: self.pagination.clone(),
        }
    }
}

impl Trigger {
    fn check(&self) -> Result<(), String> {
        const RUNTIME: [&str; 7] = ["url", "secret", "hook", "first", "delivery", "cursor", "wait"];
        let mut names = HashSet::new();
        for field in &self.fields {
            let error = |text: &str| Err(format!("field `{}`: {text}", field.name));
            if !is_name(&field.name, "_") || RUNTIME.contains(&&*field.name) || !names.insert(field.name.as_str()) {
                return error("bad or double name");
            }
            if field.place != Place::Unset || field.key.is_some() || field.base64 || field.slashes {
                return error("a trigger has no `in`, `key`, `base64` or `slashes`");
            }
            if field.kind != Kind::String && !field.options.is_empty() {
                return error("only a string can have `options`");
            }
        }
        let known =
            |more: &[&'static str]| -> Vec<&str> { names.iter().copied().chain(more.iter().copied()).collect() };
        match (&self.webhook, &self.poll) {
            (Some(webhook), None) => {
                if webhook.secret.is_some() == webhook.register.is_some() {
                    return Err("a webhook has a `secret` of the user or a `register`, not both".to_owned());
                }
                if webhook.handshake.is_some() && webhook.secret.is_none() {
                    return Err("a `handshake` needs a `secret`".to_owned());
                }
                let Some(register) = &webhook.register else { return Ok(()) };
                register.find.check(&known(&[]))?;
                register.create.check(&known(&["url", "secret", "first"]))?;
                let mut hook = vec![];
                hook.extend(register.id.is_some().then_some("hook"));
                register.remove.check(&known(&hook))?;
                if let Some(recover) = &register.recover {
                    recover.list.check(&known(&hook))?;
                    recover.again.check(&known(&[hook.as_slice(), &["delivery"]].concat()))?;
                }
                hook.extend(["url", "secret", "first"]);
                register.update.as_ref().map_or(Ok(()), |update| update.check(&known(&hook)))
            }
            (None, Some(poll)) => {
                if poll.interval == 0 || (poll.long && poll.interval > MAX_LONG_POLL) {
                    return Err("bad `interval`".to_owned());
                }
                if matches!(&poll.cursor, Cursor::Time(time) if time.id.is_empty()) {
                    return Err("the cursor has no `id`".to_owned());
                }
                poll.request.check(&known(&["cursor", "wait"]))
            }
            _ => Err("a trigger has a `webhook` or a `poll`".to_owned()),
        }
    }
}

/// The longest wait of a long poll in seconds: shorter than the time limit of an HTTP exchange.
pub const MAX_LONG_POLL: u64 = 50;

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
