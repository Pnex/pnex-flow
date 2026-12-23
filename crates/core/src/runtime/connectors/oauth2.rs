//! The OAuth2 login from the editor (RFC 6749 §4.1, PKCE of RFC 7636).
//!
//! `POST /connectors/oauth2/login` gives the URL of the service. The browser of the user opens it
//! and comes back on `GET /connectors/oauth2/callback`. That route has no login of its own: its
//! `state` is random, for one use, and it ends after [`LIFETIME`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::Query;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::account::AccountNode;
use super::editor::escape_html;
use super::error;
use super::manifest::Login;
use crate::runtime::engine::Engine;
use crate::runtime::model::ElementId;
use crate::runtime::model::json::deser::parse_red_id_str;
use crate::web::StaticWebHandler;
use crate::web::web_state_trait::WebStateCore;

const CALLBACK: &str = "/connectors/oauth2/callback";
pub(super) const LIFETIME: Duration = Duration::from_secs(600);
/// The logins that wait at the same time. The oldest one goes first.
const MAX_PENDING: usize = 100;

struct Pending {
    account: ElementId,
    redirect_uri: String,
    verifier: Option<String>,
    started: Instant,
}

fn pending() -> std::sync::MutexGuard<'static, HashMap<String, Pending>> {
    static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    PENDING.get_or_init(Default::default).lock().expect("pending logins lock")
}

fn random() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

fn with_account<T>(engine: &Engine, id: &ElementId, f: impl FnOnce(&AccountNode) -> T) -> crate::Result<T> {
    let node = engine.find_global_node_by_id(id);
    node.as_ref()
        .and_then(|n| n.as_any().downcast_ref::<AccountNode>())
        .map(f)
        .ok_or_else(|| error("Deploy the Account first. An Account in a subflow cannot use the OAuth2 login"))
}

/// The authorization URL for an Account, with a new `state`.
pub(super) fn start(engine: &Engine, account: &str, redirect_uri: &str) -> crate::Result<String> {
    let id = parse_red_id_str(account).ok_or_else(|| error("bad Account id"))?;
    let redirect = url::Url::parse(redirect_uri).map_err(|e| error(format!("redirect URL: {e}")))?;
    if !matches!(redirect.scheme(), "http" | "https") || !redirect.path().ends_with(CALLBACK) {
        return Err(error("bad redirect URL"));
    }
    let verifier = random();
    let state = random();
    let (url, pkce) = with_account(engine, &id, |account| {
        let Login::Oauth2(oauth2) = account.login() else { return Err(error("the Account does not use OAuth2")) };
        if account.client_id.is_empty() {
            return Err(error("Enter the client id, then deploy"));
        }
        let mut url = url::Url::parse(&oauth2.authorize_url)?;
        let mut query = url.query_pairs_mut();
        query.append_pair("response_type", "code").append_pair("client_id", &account.client_id);
        query.append_pair("redirect_uri", redirect_uri).append_pair("state", &state);
        if !oauth2.scopes.is_empty() {
            query.append_pair("scope", &oauth2.scopes.join(&oauth2.scope_separator));
        }
        query.extend_pairs(&oauth2.authorize_params);
        if oauth2.pkce {
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            query.append_pair("code_challenge", &challenge).append_pair("code_challenge_method", "S256");
        }
        drop(query);
        Ok((url, oauth2.pkce))
    })??;
    let mut pending = pending();
    pending.retain(|_, p| p.started.elapsed() < LIFETIME);
    if pending.len() >= MAX_PENDING
        && let Some(oldest) = pending.iter().min_by_key(|(_, p)| p.started).map(|(state, _)| state.clone())
    {
        pending.remove(&oldest);
    }
    let verifier = pkce.then_some(verifier);
    pending.insert(
        state,
        Pending { account: id, redirect_uri: redirect_uri.to_owned(), verifier, started: Instant::now() },
    );
    Ok(url.into())
}

#[derive(Deserialize, Default)]
pub(super) struct Callback {
    #[serde(default)]
    pub state: String,
    pub code: Option<String>,
    pub error: Option<String>,
}

/// The end of a login. The `state` is used up before all other checks.
pub(super) async fn finish(engine: &Engine, callback: Callback) -> crate::Result<String> {
    let login = pending().remove(&callback.state).filter(|p| p.started.elapsed() < LIFETIME);
    let login = login.ok_or_else(|| error("This login is unknown, used or too old. Start again from the editor"))?;
    if let Some(e) = callback.error {
        let e: String = e.chars().take(100).collect();
        return Err(error(format!("The service refused the login: {e}")));
    }
    let code = callback.code.filter(|c| !c.is_empty()).ok_or_else(|| error("The service gave no code"))?;
    let account = with_account(engine, &login.account, AccountNode::clone)?;
    account.exchange_code(&code, &login.redirect_uri, login.verifier.as_deref()).await?;
    Ok(account.manifest.name.clone())
}

/// Make a login older.
#[cfg(test)]
pub(super) fn age(state: &str, by: Duration) {
    let mut pending = pending();
    let login = pending.get_mut(state).expect("a pending login");
    login.started = login.started.checked_sub(by).expect("the clock is old enough");
}

type State = Extension<Arc<dyn WebStateCore + Send + Sync>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequest {
    account: String,
    redirect_uri: String,
}

async fn login_handler(Extension(state): State, axum::Json(request): axum::Json<LoginRequest>) -> Response {
    let Some(engine) = state.engine().read().await.clone() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match start(&engine, &request.account, &request.redirect_uri) {
        Ok(url) => axum::Json(serde_json::json!({ "url": url })).into_response(),
        Err(e) => {
            (StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({ "message": e.to_string() }))).into_response()
        }
    }
}

async fn callback_handler(Extension(state): State, Query(callback): Query<Callback>) -> Response {
    let engine = state.engine().read().await.clone();
    let result = match engine {
        Some(engine) => finish(&engine, callback).await,
        None => Err(error("The flows do not run")),
    };
    let (status, text) = match result {
        Ok(name) => (StatusCode::OK, format!("{name}: logged in. You can close this page.")),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()),
    };
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
    ];
    let page = format!("<!DOCTYPE html><title>PNeX Flow</title><p>{}</p>", escape_html(&text));
    (status, headers, page).into_response()
}

fn login_router() -> axum::routing::MethodRouter {
    axum::routing::post(login_handler)
}

fn callback_router() -> axum::routing::MethodRouter {
    axum::routing::get(callback_handler)
}

inventory::submit! {
    StaticWebHandler { type_: "/connectors/oauth2/login", router: login_router, permission: "flows.write" }
}
inventory::submit! {
    // `auth.rs` of the web crate opens this route: the browser comes from the service.
    StaticWebHandler { type_: "/connectors/oauth2/callback", router: callback_router, permission: "" }
}
