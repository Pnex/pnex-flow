//! The Account: the config node with the login of a service.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value, json};

use super::manifest::{ClientAuth, Login, Manifest, OAuth2, TokenBody};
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

/// Without `Debug`: it holds secrets.
#[derive(Clone)]
pub(super) struct AccountNode {
    base: Arc<BaseGlobalNodeState>,
    engine: WeakEngine,
    /// The key in the credentials store, `None` without credentials or in a subflow.
    key: Option<String>,
    pub manifest: Arc<Manifest>,
    /// The index of the login in the Manifest.
    login: usize,
    /// The credentials of the user, with the `${NAME}` settings replaced.
    token: String,
    pub client_id: String,
    client_secret: String,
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
            client_id: credential("clientId"),
            client_secret: credential("clientSecret"),
            manifest,
        }))
    }

    pub fn login(&self) -> &Login {
        &self.manifest.logins[self.login]
    }

    fn oauth2(&self) -> Option<&OAuth2> {
        match self.login() {
            Login::Oauth2(oauth2) => Some(oauth2),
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
        if self.oauth2().is_none() {
            if self.token.is_empty() {
                return Err(error(format!("{}: the Account has no token", self.manifest.name)));
            }
            return Ok(self.token.clone());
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

    pub fn can_refresh(&self) -> bool {
        self.oauth2().is_some() && matches!(self.stored("refreshToken"), Ok(Some(_)))
    }

    /// Renew the access token `old`, and give the new one. The requests that wait at the same time
    /// share one refresh: a service can accept a refresh token only once.
    pub async fn refresh(&self, old: &str) -> crate::Result<String> {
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
            account.request_token(&fields).await
        });
        task.await.map_err(|e| error(e.to_string()))?
    }

    /// Exchange the code of the login for the tokens.
    pub async fn exchange_code(&self, code: &str, redirect_uri: &str, verifier: Option<&str>) -> crate::Result<()> {
        let mut fields = vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri)];
        fields.extend(verifier.map(|v| ("code_verifier", v)));
        let lock = refresh_lock(&self.id());
        let _one_at_a_time = lock.lock().await;
        self.request_token(&fields).await.map(drop)
    }

    /// One request to the token URL (RFC 6749 §3.2). It saves the tokens and gives the access token.
    async fn request_token(&self, fields: &[(&str, &str)]) -> crate::Result<String> {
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
                use base64::Engine as _;
                // RFC 6749 §2.3.1: the id and the secret are form-encoded first.
                let encode = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
                let pair = format!("{}:{}", encode(&self.client_id), encode(&self.client_secret));
                let basic = base64::engine::general_purpose::STANDARD.encode(pair);
                headers.push(("Authorization".to_owned(), format!("Basic {basic}")));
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
        let mut changes = Map::new();
        changes.insert("accessToken".to_owned(), json!(access_token));
        // A service without rotation does not send the refresh token again.
        if let Some(refresh_token) = text("refresh_token") {
            changes.insert("refreshToken".to_owned(), json!(refresh_token));
        }
        let ends = reply.get("expires_in").and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
        changes.insert("expiresAt".to_owned(), json!(ends.map(|s| (unix_now() + s).to_string()).unwrap_or_default()));
        let (engine, key, access_token) =
            (self.engine()?, self.key.clone().unwrap_or_default(), access_token.to_owned());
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

    /// `text` without the credentials of the Account: a service can repeat them in an error.
    pub fn redact(&self, text: &str, token: &str) -> String {
        let secrets = [token, self.token.as_str(), self.client_secret.as_str()];
        secrets.into_iter().filter(|s| !s.is_empty()).fold(text.to_owned(), |text, s| text.replace(s, "***"))
    }
}

/// The lock of the token requests of an Account. A deploy makes a new node for the same Account,
/// so the lock is not in the node.
fn refresh_lock(id: &ElementId) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<ElementId, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().expect("refresh locks");
    locks.entry(*id).or_default().clone()
}
