//! The Account: the config node with the login of a service.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value, json};

use super::manifest::{ClientAuth, Login, Manifest, OAuth2, Session, TokenBody, lookup};
use super::{error, unix_now};
use crate::PnexFlowError;
use crate::runtime::context::Context;
use crate::runtime::engine::{Engine, WeakEngine};
use crate::runtime::model::json::RedGlobalNodeConfig;
use crate::runtime::model::{ContextHolder, ElementId, FlowsElement};
use crate::runtime::nodes::network_nodes::http_request;
use crate::runtime::nodes::{BaseGlobalNodeState, GlobalNodeBehavior};

/// An access token is renewed this long before its end, in seconds.
const MARGIN: u64 = 60;

/// The access token of a `client` or `session` login, and its end in Unix seconds.
type ClientToken = (String, Option<u64>);

/// Without `Debug`: it holds secrets.
#[derive(Clone)]
pub(super) struct AccountNode {
    base: Arc<BaseGlobalNodeState>,
    engine: WeakEngine,
    /// The key in the credentials store, `None` without credentials or in a subflow.
    key: Option<String>,
    /// The one of the registry, or its [`Manifest::resolve`] with the settings of this Account.
    pub manifest: Arc<Manifest>,
    /// The index of the login in the Manifest.
    login: usize,
    /// The credentials of the user, with the `${NAME}` settings replaced.
    token: String,
    user: String,
    /// The third value: `{extra}` of an OAuth2 login, or the session token of AWS.
    extra: String,
    pub client_id: String,
    client_secret: String,
    /// The token of a `client` or `session` login and its end. It is not stored: a new one costs one request.
    client_token: Arc<tokio::sync::Mutex<Option<ClientToken>>>,
}

/// The credentials of one request.
#[derive(Default)]
pub(super) struct Auth {
    pub headers: Vec<(String, String)>,
    pub query: Vec<(String, String)>,
    pub body: Vec<(String, String)>,
}

impl FlowsElement for AccountNode {
    fn id(&self) -> ElementId {
        self.base.id
    }

    fn name(&self) -> &str {
        &self.base.name
    }

    fn type_str(&self) -> &'static str {
        self.base.type_str
    }

    fn ordering(&self) -> usize {
        self.base.ordering
    }

    fn is_disabled(&self) -> bool {
        self.base.disabled
    }

    fn parent_element(&self) -> Option<ElementId> {
        None
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn get_path(&self) -> String {
        self.id().to_string()
    }
}

impl ContextHolder for AccountNode {
    fn context(&self) -> &Context {
        &self.base.context
    }
}

#[async_trait::async_trait]
impl GlobalNodeBehavior for AccountNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

impl AccountNode {
    pub fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn GlobalNodeBehavior>> {
        let manifest = super::manifest_of(engine, &config.type_name)?;
        let auth = config.rest.get("auth").and_then(Value::as_str).unwrap_or_default();
        // An empty `auth` is the first login: a flow that is not from the editor can omit it.
        let login = match auth {
            "" => 0,
            auth => manifest.logins.iter().position(|l| l.kind() == auth).ok_or_else(|| {
                PnexFlowError::NotSupported(format!("{}: unknown login `{auth}` of an Account", manifest.name))
            })?,
        };
        let wrong = |e: String| error(format!("{} Account {}: {e}", manifest.name, config.id));
        let settings = match config.rest.get("settings") {
            None | Some(Value::Null) => Map::new(),
            Some(settings) => settings.as_object().cloned().ok_or_else(|| wrong("bad `settings`".to_owned()))?,
        };
        let manifest = if settings.is_empty() && manifest.settings.is_empty() {
            manifest.clone()
        } else {
            Arc::new(manifest.resolve(&settings).map_err(wrong)?)
        };
        let credential = |name: &str| {
            let value = config.rest.get("credentials").and_then(|c| c.get(name)).and_then(Value::as_str);
            value.unwrap_or_default().trim().to_owned()
        };
        Ok(Box::new(AccountNode {
            base: Arc::new(BaseGlobalNodeState {
                id: config.id,
                name: config.name.clone(),
                type_str: super::meta_nodes(&manifest)[1].type_,
                ordering: config.ordering,
                context: engine.get_context_manager().new_context(None, config.id.to_string()),
                disabled: config.disabled,
            }),
            engine: engine.downgrade(),
            key: engine.credentials_key(&config.id),
            login,
            token: credential("token"),
            user: credential("user"),
            extra: credential("extra"),
            client_id: credential("clientId"),
            client_secret: credential("clientSecret"),
            client_token: Default::default(),
            manifest,
        }))
    }

    pub fn login(&self) -> &Login {
        &self.manifest.logins[self.login]
    }

    /// Whether the runtime gets the token itself, from the credentials of the Account.
    fn is_client(&self) -> bool {
        matches!(self.login(), Login::Client(_) | Login::Session(_))
    }

    fn oauth2(&self) -> Option<&OAuth2> {
        match self.login() {
            Login::Oauth2(oauth2) | Login::Client(oauth2) => Some(oauth2),
            _ => None,
        }
    }

    fn engine(&self) -> crate::Result<Engine> {
        self.engine.upgrade().ok_or_else(|| PnexFlowError::TaskCancelled.into())
    }

    /// A value of the OAuth2 login in the credentials store.
    fn stored(&self, name: &str) -> crate::Result<Option<String>> {
        let engine = self.engine()?;
        let credentials = self.key.as_ref().and_then(|key| engine.node_credentials(key));
        let value = credentials.as_ref().and_then(|c| c.get(name)).and_then(Value::as_str);
        Ok(value.filter(|v| !v.is_empty()).map(str::to_owned))
    }

    /// The token for a request. An OAuth2 token that ends soon is renewed first.
    pub async fn token(&self) -> crate::Result<String> {
        if matches!(self.login(), Login::None { .. }) {
            return Ok(String::new());
        }
        if self.oauth2().is_none() {
            if self.token.is_empty() {
                return Err(error(format!("{}: the Account has no token", self.manifest.name)));
            }
            if self.user.is_empty()
                && let Some(label) = self.login().user_label()
            {
                return Err(error(format!("{}: the Account has no value for `{label}`", self.manifest.name)));
            }
            return match self.login() {
                Login::Jwt(jwt) => signed_jwt(&self.token, &jwt.audience, unix_now()).ok_or_else(|| {
                    error(format!("{}: the token is not `id:secret` with a hexadecimal secret", self.manifest.name))
                }),
                Login::Session(_) => self.client_token("").await,
                _ => Ok(self.token.clone()),
            };
        }
        if self.extra.is_empty()
            && let Some(label) = self.login().extra_label()
        {
            return Err(error(format!("{}: the Account has no value for `{label}`", self.manifest.name)));
        }
        if self.is_client() {
            return self.client_token("").await;
        }
        let Some(token) = self.stored("accessToken")? else {
            return Err(error(format!(
                "{}: the Account is not logged in. Log in from the editor. An Account in a subflow cannot use OAuth2",
                self.manifest.name
            )));
        };
        let ends = self.stored("expiresAt")?.and_then(|t| t.parse::<u64>().ok());
        if ends.is_some_and(|ends| ends <= unix_now() + MARGIN) && self.can_refresh() {
            return self.refresh(&token).await;
        }
        Ok(token)
    }

    /// The token of a `client` or `session` login: a new one instead of `old`, or when it ends soon. The requests
    /// that wait at the same time share it.
    async fn client_token(&self, old: &str) -> crate::Result<String> {
        if self.oauth2().is_some() && (self.client_id.is_empty() || self.client_secret.is_empty()) {
            return Err(error(format!("{}: the Account has no client id or no client secret", self.manifest.name)));
        }
        let mut cached = self.client_token.lock().await;
        if let Some((token, ends)) = cached.as_ref()
            && token != old
            && ends.is_none_or(|ends| ends > unix_now() + MARGIN)
        {
            return Ok(token.clone());
        }
        if let Login::Session(session) = self.login() {
            let token = self.open_session(session).await?;
            *cached = Some((token.clone(), jwt_end(&token)));
            return Ok(token);
        }
        let oauth2 = self.oauth2().expect("a client login");
        let scope = oauth2.scopes.join(&oauth2.scope_separator);
        let mut fields = vec![("grant_type", "client_credentials")];
        fields.retain(|(name, _)| !oauth2.token_params.contains_key(*name));
        fields.extend(oauth2.token_params.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        fields.extend((!scope.is_empty()).then_some(("scope", scope.as_str())));
        let (_, access_token, ends) = self.request_token(&fields).await?;
        *cached = Some((access_token.clone(), ends));
        Ok(access_token)
    }

    /// The first request of a `session` login: it gives the token of the next ones.
    async fn open_session(&self, session: &Session) -> crate::Result<String> {
        let name = &self.manifest.name;
        let fill = |text: &String| text.replace("{user}", &self.user).replace("{token}", &self.token);
        let body: Map<String, Value> = session.body.iter().map(|(k, v)| (k.clone(), json!(fill(v)))).collect();
        let body = Value::Object(body).to_string();
        let headers = [
            ("Accept", "application/json".to_owned()),
            ("User-Agent", super::executor::USER_AGENT.to_owned()),
            ("Content-Type", "application/json".to_owned()),
            ("Content-Length", body.len().to_string()),
        ];
        let headers = headers.map(|(name, value)| (name.to_owned(), value));
        let url = url::Url::parse(&session.url)?;
        // No redirect here: the password goes to the URL of the Manifest only.
        let response = http_request::exchange("POST", &url, &headers, Some(body.as_bytes()), super::executor::TIMEOUT)
            .await
            .map_err(|e| error(format!("{name}: login: {e}")))?;
        let reply: Value = serde_json::from_slice(&response.body).unwrap_or_default();
        let token = lookup(&reply, &session.token).and_then(Value::as_str).filter(|token| !token.is_empty());
        token.filter(|_| (200..300).contains(&response.status)).map(str::to_owned).ok_or_else(|| {
            let message = self.manifest.errors.message.as_ref().and_then(|path| lookup(&reply, path)?.as_str());
            let message = self.redact(message.unwrap_or("no token in the response"), "");
            let message: String = message.chars().take(200).collect();
            error(format!("{name}: login refused (HTTP {}): {message}", response.status))
        })
    }

    pub fn can_refresh(&self) -> bool {
        self.is_client() || self.oauth2().is_some() && matches!(self.stored("refreshToken"), Ok(Some(_)))
    }

    /// Renew the access token `old`, and give the new one. The requests that wait at the same time
    /// share one refresh: a service can accept a refresh token only once.
    pub async fn refresh(&self, old: &str) -> crate::Result<String> {
        if self.is_client() {
            return self.client_token(old).await;
        }
        let (account, old) = (self.clone(), old.to_owned());
        // A task of its own: a node that stops must not lose the new refresh token.
        let task = tokio::spawn(async move {
            let lock = refresh_lock(&account.id());
            let _one_at_a_time = lock.lock().await;
            if let Some(token) = account.stored("accessToken")?.filter(|token| *token != old) {
                return Ok(token);
            }
            let refresh_token = account.stored("refreshToken")?.unwrap_or_default();
            let fields = [("grant_type", "refresh_token"), ("refresh_token", refresh_token.as_str())];
            account.save_token(&fields).await
        });
        task.await.map_err(|e| error(e.to_string()))?
    }

    /// Exchange the code of the login for the tokens.
    pub async fn exchange_code(&self, code: &str, redirect_uri: &str, verifier: Option<&str>) -> crate::Result<()> {
        let mut fields = vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri)];
        fields.extend(verifier.map(|v| ("code_verifier", v)));
        let lock = refresh_lock(&self.id());
        let _one_at_a_time = lock.lock().await;
        self.save_token(&fields).await.map(drop)
    }

    /// One request to the token URL (RFC 6749 §3.2): the reply, the access token and its end.
    async fn request_token(&self, fields: &[(&str, &str)]) -> crate::Result<(Value, String, Option<u64>)> {
        let name = &self.manifest.name;
        let oauth2 = self.oauth2().ok_or_else(|| error(format!("{name}: the Account does not use OAuth2")))?;
        let mut fields: Vec<(&str, &str)> = fields.to_vec();
        let mut headers = vec![
            ("Accept".to_owned(), "application/json".to_owned()),
            ("User-Agent".to_owned(), super::executor::USER_AGENT.to_owned()),
        ];
        match oauth2.client_auth {
            ClientAuth::Body => {
                fields.extend([("client_id", self.client_id.as_str()), ("client_secret", self.client_secret.as_str())]);
            }
            ClientAuth::Basic => {
                // RFC 6749 §2.3.1: the id and the secret are form-encoded first.
                let encode = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
                let pair = format!("{}:{}", encode(&self.client_id), encode(&self.client_secret));
                headers.push(("Authorization".to_owned(), format!("Basic {}", base64(&pair))));
            }
        }
        let (kind, body) = match oauth2.token_body {
            TokenBody::Form => (
                "application/x-www-form-urlencoded",
                url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&fields).finish(),
            ),
            TokenBody::Json => {
                let object: Map<String, Value> = fields.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect();
                ("application/json", Value::Object(object).to_string())
            }
        };
        headers.push(("Content-Type".to_owned(), kind.to_owned()));
        headers.push(("Content-Length".to_owned(), body.len().to_string()));
        let url = url::Url::parse(&oauth2.token_url)?;
        // No redirect here: the client secret goes to the URL of the Manifest only.
        let response = http_request::exchange("POST", &url, &headers, Some(body.as_bytes()), super::executor::TIMEOUT)
            .await
            .map_err(|e| error(format!("{name}: OAuth2 token request: {e}")))?;
        let reply: Value = serde_json::from_slice(&response.body).unwrap_or_default();
        let text = |key: &str| reply.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
        let Some(access_token) = text("access_token").filter(|_| (200..300).contains(&response.status)) else {
            // The `error` code only: a description can repeat a value of the request.
            let code: String = text("error").unwrap_or("no access token in the response").chars().take(100).collect();
            return Err(error(format!(
                "{name}: OAuth2 login refused (HTTP {}): {code}. Log in again",
                response.status
            )));
        };
        let access_token = access_token.to_owned();
        let ends = reply.get("expires_in").and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
        Ok((reply, access_token, ends.map(|seconds| unix_now() + seconds)))
    }

    /// Get the tokens of an `oauth2` login and save them. The result is the access token.
    async fn save_token(&self, fields: &[(&str, &str)]) -> crate::Result<String> {
        let name = &self.manifest.name;
        let (reply, access_token, ends) = self.request_token(fields).await?;
        let mut changes = Map::new();
        changes.insert("accessToken".to_owned(), json!(access_token));
        // A service without rotation does not send the refresh token again.
        if let Some(refresh_token) = reply.get("refresh_token").and_then(Value::as_str).filter(|v| !v.is_empty()) {
            changes.insert("refreshToken".to_owned(), json!(refresh_token));
        }
        changes.insert("expiresAt".to_owned(), json!(ends.map(|ends| ends.to_string()).unwrap_or_default()));
        let (engine, key) = (self.engine()?, self.key.clone().unwrap_or_default());
        let saved = tokio::task::spawn_blocking(move || engine.update_node_credentials(&key, changes)).await?;
        if let Err(e) = saved {
            // The token is in memory, so the flow continues.
            crate::runtime::red_log::error(format!("{name}: cannot save the new OAuth2 token: {e}"));
        }
        Ok(access_token)
    }

    /// The secret of the webhook of the node `node`, for a service that takes it from the runtime.
    /// It comes from the credentials with a one-way function, so nothing more is stored.
    pub fn webhook_secret(&self, node: &str) -> crate::Result<String> {
        let own = if self.oauth2().is_some() { &self.client_secret } else { &self.token };
        if own.is_empty() {
            return Err(error(format!("{}: the Account has no token", self.manifest.name)));
        }
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, own.as_bytes());
        Ok(hex::encode(aws_lc_rs::hmac::sign(&key, format!("pnex-flow webhook {node}").as_bytes())))
    }

    /// The headers and the parameters that carry the credentials. A `path` login has none.
    pub fn auth(&self, token: &str) -> crate::Result<Auth> {
        let fill = |template: &str| {
            let text = template.replace("{user}", &self.user).replace("{clientId}", &self.client_id);
            text.replace("{extra}", &self.extra).replace("{token}", token)
        };
        let fill_all = |values: &indexmap::IndexMap<String, String>| -> Vec<(String, String)> {
            values.iter().map(|(name, template)| (name.clone(), fill(template))).collect()
        };
        let mut auth = match self.login() {
            Login::None { .. } | Login::Path { .. } => Auth::default(),
            // `sign` makes the other ones, from the full request.
            Login::Aws(_) if self.extra.is_empty() => Auth::default(),
            Login::Aws(_) => {
                Auth { headers: vec![("X-Amz-Security-Token".to_owned(), self.extra.clone())], ..Default::default() }
            }
            Login::Session(session) => Auth { headers: fill_all(&session.values), ..Default::default() },
            Login::Header(placed) => Auth { headers: fill_all(&placed.values), ..Default::default() },
            Login::Query(placed) => Auth { query: fill_all(&placed.values), ..Default::default() },
            Login::Body(placed) => Auth { body: fill_all(&placed.values), ..Default::default() },
            Login::Basic(basic) => {
                let user = fill(&basic.user);
                // RFC 7617 §2: the first `:` ends the user name.
                if user.contains(':') {
                    return Err(error(format!("{}: the user name has a `:`", self.manifest.name)));
                }
                let pair = format!("{user}:{}", fill(&basic.password));
                Auth {
                    headers: vec![("Authorization".to_owned(), format!("Basic {}", base64(&pair)))],
                    ..Default::default()
                }
            }
            Login::Client(OAuth2 { token_header: Some(name), .. }) => {
                Auth { headers: vec![(name.clone(), token.to_owned())], ..Default::default() }
            }
            Login::Jwt(jwt) => Auth {
                headers: vec![("Authorization".to_owned(), format!("{} {token}", jwt.scheme))],
                ..Default::default()
            },
            Login::Bearer { .. } | Login::Oauth2(_) | Login::Client(_) => {
                Auth { headers: vec![("Authorization".to_owned(), format!("Bearer {token}"))], ..Default::default() }
            }
        };
        if let Some(oauth2) = self.oauth2() {
            auth.headers.extend(fill_all(&oauth2.headers));
        }
        if !auth.headers.iter().all(|(_, value)| value.bytes().all(|b| matches!(b, b' '..=b'~'))) {
            return Err(error(format!("{}: the token has a character that is not permitted", self.manifest.name)));
        }
        Ok(auth)
    }

    /// Sign a request to `url` for an `aws` login. The query gets the text of the signature.
    pub fn sign(&self, method: &str, url: &mut url::Url, headers: &mut Vec<(String, String)>, body: &[u8]) {
        let Login::Aws(aws) = self.login() else { return };
        let query = super::aws::canonical_query(url.query_pairs().into_owned());
        url.set_query((!query.is_empty()).then_some(&query));
        let host = url.host_str().unwrap_or_default();
        let host = url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
        headers.push(("X-Amz-Date".to_owned(), chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string()));
        if aws.service == super::aws::S3 {
            headers.push(("X-Amz-Content-Sha256".to_owned(), super::aws::hash(body)));
        }
        let is_signed = |name: &str| name == "content-type" || name.starts_with("x-amz-");
        let mut signed: Vec<_> =
            headers.iter().filter(|(name, _)| is_signed(&name.to_ascii_lowercase())).cloned().collect();
        signed.push(("Host".to_owned(), host));
        let scope =
            super::aws::Scope { key_id: &self.user, secret: &self.token, region: &aws.region, service: &aws.service };
        let header = super::aws::authorization(&scope, method, url.path(), &query, &signed, body);
        headers.push(("Authorization".to_owned(), header));
    }

    /// `baseUrl` with the credentials that it has a place for.
    pub fn base_url(&self, token: &str) -> String {
        let encode = |text| super::executor::encode(text, ":");
        self.manifest.base_url.replace("{token}", &encode(token)).replace("{user}", &encode(&self.user))
    }

    /// `text` without the credentials of the Account: a service can repeat them in an error.
    pub fn redact(&self, text: &str, token: &str) -> String {
        let mut secrets: Vec<String> = [token, &self.token, &self.client_secret, &self.extra].map(str::to_owned).into();
        // The JWT hides the secret, but a service can repeat the parts of the value of the user.
        if matches!(self.login(), Login::Jwt(_)) {
            secrets.extend(self.token.split_once(':').map(|(_, secret)| secret.to_owned()));
        }
        // The user name of a `basic` login is not a secret, but the header of the login is.
        match self.login() {
            Login::Basic(_) => {
                let headers = self.auth(token).map(|auth| auth.headers).unwrap_or_default();
                secrets.extend(headers.iter().filter_map(|(_, value)| value.strip_prefix("Basic ").map(str::to_owned)));
            }
            Login::Session(_) => {}
            _ => secrets.push(self.user.clone()),
        }
        let encoded: Vec<String> = secrets.iter().map(|s| super::executor::encode(s, "")).collect();
        // The longest one first: one secret can be a part of another one.
        secrets.extend(encoded);
        secrets.retain(|s| !s.is_empty());
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        secrets.iter().fold(text.to_owned(), |text, s| text.replace(s.as_str(), "***"))
    }
}

/// The life of a JWT in seconds.
const JWT_LIFE: u64 = 300;

/// The JWT of a `jwt` login (RFC 7519, RFC 7515) for `id:secret`.
fn signed_jwt(token: &str, audience: &str, now: u64) -> Option<String> {
    let (id, secret) = token.split_once(':')?;
    let secret = hex::decode(secret).ok().filter(|secret| !secret.is_empty() && !id.is_empty())?;
    let header = json!({"alg": "HS256", "typ": "JWT", "kid": id});
    Some(sign_jwt(
        &header.to_string(),
        &json!({"iat": now, "exp": now + JWT_LIFE, "aud": audience}).to_string(),
        &secret,
    ))
}

/// The end of a token that is a JWT (RFC 7519 §4.1.4).
fn jwt_end(token: &str) -> Option<u64> {
    use base64::Engine as _;
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Value>(&claims).ok()?.get("exp")?.as_u64()
}

fn sign_jwt(header: &str, claims: &str, secret: &[u8]) -> String {
    use base64::Engine as _;
    let encode = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let text = format!("{}.{}", encode(header.as_bytes()), encode(claims.as_bytes()));
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret);
    format!("{text}.{}", encode(aws_lc_rs::hmac::sign(&key, text.as_bytes()).as_ref()))
}

fn base64(text: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// The lock of the token requests of an Account. A deploy makes a new node for the same Account,
/// so the lock is not in the node.
fn refresh_lock(id: &ElementId) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<ElementId, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().expect("refresh locks");
    locks.entry(*id).or_default().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7515, appendix A.1.
    #[test]
    fn a_jwt_has_the_signature_of_the_rfc() {
        use base64::Engine as _;
        let key = "AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ-EstJQLr_T-1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow";
        let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(key).unwrap();
        let header = "{\"typ\":\"JWT\",\r\n \"alg\":\"HS256\"}";
        let claims = "{\"iss\":\"joe\",\r\n \"exp\":1300819380,\r\n \"http://example.com/is_root\":true}";
        assert_eq!(
            sign_jwt(header, claims, &key),
            "eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
        );
    }
}
