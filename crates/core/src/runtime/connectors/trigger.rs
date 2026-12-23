//! The source node of a Connector: it starts a flow when something happens in the service
//! (`docs/architecture/connectors.md` §3.6).
//!
//! An event goes to the file of the node first ([`State`]), then the service gets its answer, then
//! the flow gets the event. The event leaves the file when the next node took it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::account::AccountNode;
use super::executor::{Executor, Refused, fill_object, template_path};
use super::manifest::{
    Cursor, Field, Hmac, MAX_LONG_POLL, Manifest, Part, Poll, Recover, Register, Request, TimeCursor, Trigger, Verify,
    Webhook, is_loopback, lookup,
};
use super::node::{Source, check_fields, convert, find_account, flow_element};
use super::state::{Event, Hook, Progress, State};
use super::{error, unix_now};
use crate::PnexFlowError;
use crate::runtime::context::Context;
use crate::runtime::flow::Flow;
use crate::runtime::http_node::{NodeRequest, NodeRouteGuard, RoutePattern, api_max_length, node_root, web_settings};
use crate::runtime::model::json::RedFlowNodeConfig;
use crate::runtime::model::{
    ContextHolder, ElementId, Envelope, FlowsElement, MsgHandle, RedPropertyType, Variant, VariantObjectMap,
};
use crate::runtime::nodes::plugin_support::{Link, show};
use crate::runtime::nodes::{BaseFlowNodeState, FlowNodeBehavior, StatusFill, StatusObject, StatusShape};
use crate::web::basic_auth::BasicAuth;

/// The setting of the `[web]` table with the public address of `httpNodeRoot`.
const PUBLIC_URL: &str = "connectorPublicUrl";
/// The wait after an error: it doubles up to [`MAX_BACKOFF`].
const BACKOFF: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(5) };
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// The new events that one request of a poll gives at most, for a service with pages.
const BATCH: usize = 500;
/// The events that a webhook keeps for a slow flow. The service gets HTTP 503 for the next ones.
const MAX_PENDING: usize = 100;
/// The time for the body of a webhook request.
const BODY_TIME: Duration = Duration::from_secs(10);
/// The time to remove a webhook: a deploy waits for it.
const REMOVE_TIME: Duration = Duration::from_secs(10);
/// The time in which the next node can still take an event when the flow stops.
const STOP_GRACE: Duration = Duration::from_millis(200);
/// The deliveries that the runtime reads to find the lost ones.
const MAX_DELIVERIES: usize = 1000;

inventory::submit! {
    crate::runtime::settings::NodeSettingsDefinition {
        type_name: "connector",
        settings: &[(PUBLIC_URL, None, true)],
    }
}

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    account: String,
    #[serde(default)]
    trigger: String,
    #[serde(default)]
    fields: Map<String, Value>,
    /// The seconds between two polls, or an empty text for the value of the Manifest.
    #[serde(default)]
    interval: Value,
}

pub(super) struct TriggerNode {
    base: BaseFlowNodeState,
    manifest: Arc<Manifest>,
    /// The index of the trigger in the Manifest.
    trigger: usize,
    account: ElementId,
    /// The values of the fields.
    values: Map<String, Value>,
    interval: u64,
    /// The secret of the form. A `handshake` puts it in the credentials store only.
    secret: String,
    /// The public address of this webhook, when the settings have one.
    url: String,
    max_length: usize,
    path: PathBuf,
    state: tokio::sync::Mutex<State>,
    claim: Mutex<Option<Claim>>,
    /// The file has a new event.
    wake: Notify,
    /// The service got an error for an event.
    refused: Notify,
    connected: AtomicBool,
}

flow_element!(TriggerNode);

/// The only receiver of the events of a token in this process.
struct Claim(String);

fn claims() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static CLAIMS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    CLAIMS.get_or_init(Default::default).lock().expect("trigger claims lock")
}

impl Drop for Claim {
    fn drop(&mut self) {
        claims().remove(&self.0);
    }
}

fn answer(status: StatusCode, text: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text.to_owned()).into_response()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// A text, or a number as text.
fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn part(part: &Part, headers: &HeaderMap, body: &Value) -> Option<String> {
    match part {
        Part::Header(name) => header(headers, name).filter(|v| !v.is_empty()).map(str::to_owned),
        Part::Body(path) => lookup(body, path).and_then(as_text),
    }
}

/// Whether the service signed the request. Each comparison takes a constant time.
pub(super) fn is_signed(verify: &Verify, secret: &str, headers: &HeaderMap, body: &[u8], now: u64) -> bool {
    use aws_lc_rs::{constant_time, hmac};
    match verify {
        Verify::Token { header: name } => header(headers, name)
            .is_some_and(|v| constant_time::verify_slices_are_equal(v.as_bytes(), secret.as_bytes()).is_ok()),
        Verify::Hmac(Hmac { header: name, prefix, timestamp }) => {
            let signature = header(headers, name).and_then(|v| hex::decode(v.strip_prefix(prefix.as_str())?).ok());
            let Some(signature) = signature else { return false };
            let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
            let Some(timestamp) = timestamp else { return hmac::verify(&key, body, &signature).is_ok() };
            let Some(time) = header(headers, &timestamp.header) else { return false };
            if !time.parse::<u64>().is_ok_and(|t| t.abs_diff(now) <= timestamp.tolerance) {
                return false;
            }
            let signed = [timestamp.before.as_bytes(), time.as_bytes(), b":", body].concat();
            hmac::verify(&key, &signed, &signature).is_ok()
        }
    }
}

/// The public address of the node routes, without its last `/`.
fn public_url(web: &Value) -> crate::Result<Option<String>> {
    let text = match web.get(PUBLIC_URL) {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value.as_str().unwrap_or_default(),
    };
    let url = url::Url::parse(text).map_err(|e| error(format!("`web.{PUBLIC_URL}`: {e}")))?;
    let plain =
        url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none();
    if !plain || !(url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url))) {
        return Err(error(format!(
            "`web.{PUBLIC_URL}` must be an `https://` address without user, query and fragment"
        )));
    }
    Ok(Some(url.as_str().trim_end_matches('/').to_owned()))
}

fn parse_interval(interval: &Value, trigger: &Trigger) -> crate::Result<u64> {
    let text = match interval {
        Value::String(text) => text.trim().to_owned(),
        Value::Null => String::new(),
        value => value.to_string(),
    };
    let Some(poll) = &trigger.poll else {
        return if text.is_empty() { Ok(0) } else { Err(error("a webhook has no `interval`")) };
    };
    if text.is_empty() {
        return Ok(poll.interval);
    }
    let max = if poll.long { MAX_LONG_POLL } else { 24 * 3600 };
    match text.parse() {
        Ok(seconds) if (1..=max).contains(&seconds) => Ok(seconds),
        _ => Err(error(format!("`interval` must be a number of seconds from 1 to {max}, not `{text}`"))),
    }
}

/// The value of a field: there is no message, so only a constant or an environment variable.
fn value_of(field: &Field, source: Source, base: &BaseFlowNodeState) -> crate::Result<Option<Value>> {
    match source {
        Source::Constant(value) => Ok(Some(value)),
        Source::Runtime(RedPropertyType::Env, name) => {
            Ok(base.envs.evalute_env(&name).map(|value| convert(field, value)).transpose()?.flatten())
        }
        Source::Runtime(kind, _) => {
            Err(PnexFlowError::NotSupported(format!("field `{}`: the type {kind:?} in a trigger", field.name)).into())
        }
    }
}

impl TriggerNode {
    pub fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        options: Option<&config::Config>,
    ) -> crate::Result<Box<dyn FlowNodeBehavior>> {
        let engine = flow.engine().ok_or(PnexFlowError::TaskCancelled)?;
        let manifest = super::manifest_of(&engine, base.type_str)?;
        let wrong = |e: anyhow::Error| error(format!("{} trigger {}: {e}", manifest.name, base.red_id));
        if flow.is_subflow() {
            // The id of a node in a subflow changes at each load: its address and its file too.
            return Err(PnexFlowError::NotSupported(format!("{}: a trigger in a subflow", manifest.name)).into());
        }
        let Config { account, trigger: id, mut fields, interval } = Config::deserialize(&config.rest)?;
        let index = manifest.triggers.iter().position(|t| t.id == id);
        let index = index.ok_or_else(|| wrong(error(format!("unknown trigger `{id}`"))))?;
        let trigger = &manifest.triggers[index];
        let account = find_account(&engine, &account, &manifest).map_err(wrong)?;
        let mut values = Map::new();
        for (i, source) in check_fields(&trigger.fields, &mut fields).map_err(wrong)? {
            let field = &trigger.fields[i];
            match value_of(field, source, &base).map_err(wrong)? {
                Some(value) => drop(values.insert(field.name.clone(), value)),
                None if field.required => return Err(wrong(error(format!("the field `{}` has no value", field.name)))),
                None => {}
            }
        }
        let interval = parse_interval(&interval, trigger).map_err(wrong)?;
        let home = options.and_then(|o| o.get_string("home_dir").ok());
        let home = home.ok_or_else(|| wrong(error("a trigger needs a user directory (`home_dir`) for its state")))?;
        let secret = config.rest.get("credentials").and_then(|c| c.get("secret")).and_then(Value::as_str);
        let secret = secret.unwrap_or_default().trim().to_owned();
        let web = web_settings(options)?;
        let mut url = String::new();
        if let Some(webhook) = &trigger.webhook {
            if node_root(&web).is_none() {
                return Err(wrong(error("a webhook needs the node routes, but `httpNodeRoot` is `false`")));
            }
            if BasicAuth::from_settings(&web, "httpNodeAuth", Some("httpAuth"))?.is_some() {
                let text = "a webhook with `httpNodeAuth`: the service has no user and no password";
                return Err(PnexFlowError::NotSupported(format!("{}: {text}", manifest.name)).into());
            }
            if webhook.secret.is_some() && webhook.handshake.is_none() && secret.is_empty() {
                return Err(wrong(error("the secret of the webhook is empty")));
            }
            match public_url(&web)? {
                Some(public) => url = format!("{public}{}", Self::route(&base.red_id)),
                None if webhook.register.is_some() => {
                    return Err(wrong(error(format!("set `web.{PUBLIC_URL}`: the service must know this address"))));
                }
                None => {}
            }
            RoutePattern::parse(&Self::route(&base.red_id))?;
        }
        Ok(Box::new(TriggerNode {
            trigger: index,
            account,
            values,
            interval,
            secret,
            url,
            max_length: api_max_length(&web),
            path: PathBuf::from(home).join("connectors-state").join(format!("{}.json", base.id)),
            state: Default::default(),
            claim: Default::default(),
            wake: Notify::new(),
            refused: Notify::new(),
            connected: AtomicBool::new(false),
            base,
            manifest,
        }))
    }

    fn route(id: &str) -> String {
        format!("/connectors/webhook/{id}")
    }

    fn trigger(&self) -> &Trigger {
        &self.manifest.triggers[self.trigger]
    }

    fn with_account<T>(&self, f: impl FnOnce(&AccountNode) -> T) -> crate::Result<T> {
        let engine = self.engine().ok_or(PnexFlowError::TaskCancelled)?;
        let node = engine.find_global_node_by_id(&self.account);
        let account = node.as_ref().and_then(|n| n.as_any().downcast_ref::<AccountNode>());
        account.map(f).ok_or_else(|| error("the Account is not here"))
    }

    async fn status(&self, fill: StatusFill, text: String, stop: &CancellationToken) {
        self.connected.store(false, Ordering::Relaxed);
        let status =
            StatusObject { fill: Some(fill), shape: Some(StatusShape::Ring), text: Some(text), ..Default::default() };
        self.report_status(status, stop.clone()).await;
    }

    async fn ready(&self, stop: &CancellationToken) {
        if !self.connected.swap(true, Ordering::Relaxed) {
            show(self, Link::Connected, stop).await;
        }
    }

    /// Repeat `work` until `stop`, with a longer wait after each error.
    async fn forever<'a>(&self, stop: &CancellationToken, work: impl Fn() -> BoxFuture<'a, crate::Result<()>>) {
        let mut wait = BACKOFF;
        let mut reported = String::new();
        while !stop.is_cancelled() {
            let result = work().await;
            if stop.is_cancelled() {
                return;
            }
            let Err(error) = result else {
                wait = BACKOFF;
                reported.clear();
                continue;
            };
            let error = error.to_string();
            self.status(StatusFill::Red, error.chars().take(60).collect(), stop).await;
            // One report for each new error: a service that stays down must not flood the catch nodes.
            if error != reported {
                self.report_error_text(error.clone(), stop.clone()).await;
                reported = error;
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(wait) => {}
            }
            wait = (wait * 2).min(MAX_BACKOFF);
        }
    }

    /// One request of the trigger. A stop ends it: the runtime does not use its result then.
    async fn call(
        &self,
        request: &Request,
        values: &Map<String, Value>,
        limit: Option<usize>,
        stop: &CancellationToken,
    ) -> crate::Result<Value> {
        let account = self.with_account(AccountNode::clone)?;
        let on_wait = |seconds| -> BoxFuture<'_, ()> {
            Box::pin(self.status(StatusFill::Yellow, format!("rate limit, wait {seconds} s"), stop))
        };
        let operation = request.operation();
        let executor = Executor { account: &account, operation: &operation, stop, on_wait: &on_wait };
        tokio::select! {
            _ = stop.cancelled() => Err(PnexFlowError::TaskCancelled.into()),
            result = executor.run_template(request, values, limit) => result,
        }
    }

    /// Two receivers of one token take the events of each other, so the second one gets an error.
    fn claim(&self) -> crate::Result<()> {
        let mut claim = self.claim.lock().expect("trigger claim lock");
        if !self.trigger().exclusive || claim.is_some() {
            return Ok(());
        }
        let key = self.with_account(|account| account.webhook_secret(""))??;
        if !claims().insert(key.clone()) {
            return Err(error(format!("{}: another trigger has this Account, use one only", self.manifest.name)));
        }
        *claim = Some(Claim(key));
        Ok(())
    }

    // ---- From the file to the flow

    /// Give the events of the file to the flow, in order.
    async fn deliver(&self, stop: &CancellationToken) -> crate::Result<()> {
        loop {
            let Some(event) = self.state.lock().await.pending.front().cloned() else { return Ok(()) };
            if stop.is_cancelled() {
                return Ok(());
            }
            let msg = VariantObjectMap::from_iter([
                ("_msgid".to_owned(), Variant::String(ElementId::new().to_string())),
                ("topic".to_owned(), Variant::String(event.topic)),
                ("payload".to_owned(), Variant::from(event.payload)),
                ("eventId".to_owned(), Variant::String(event.id)),
            ]);
            let envelope = Envelope { port: 0, msg: MsgHandle::with_properties(msg) };
            self.fan_out_one(envelope, stop.clone()).await?;
            if !self.is_taken(stop).await {
                // The flow stops, or a deploy replaced the next node with its queue.
                continue;
            }
            let mut state = self.state.lock().await;
            state.pending.pop_front();
            state.dirty = true;
            if state.pending.is_empty() || state.is_old() {
                state.save().await?;
            }
        }
    }

    async fn deliver_and_wait(&self, stop: &CancellationToken) -> crate::Result<()> {
        self.deliver(stop).await?;
        tokio::select! {
            _ = stop.cancelled() => {}
            _ = self.wake.notified() => {}
        }
        Ok(())
    }

    /// Wait until the next nodes took the message out of their queues. The queue of a node is in
    /// memory only, and it is lost when the node stops.
    async fn is_taken(&self, stop: &CancellationToken) -> bool {
        let Some(port) = self.base.ports.first() else { return true };
        for wire in port.wires().iter() {
            let queue = &wire.msg_sender;
            loop {
                // All the places of the queue are free: the message is not in it any more.
                let empty = queue.reserve_many(queue.max_capacity());
                tokio::select! {
                    biased;
                    result = empty => match result {
                        Ok(_) => break,
                        Err(_) => return false,
                    },
                    _ = async { stop.cancelled().await; tokio::time::sleep(STOP_GRACE).await } => return false,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if !port.wires().iter().any(|w| w.msg_sender.same_channel(queue)) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    // ---- Webhook

    fn add_route(self: &Arc<Self>, stop: &CancellationToken) -> Option<NodeRouteGuard> {
        let engine = self.engine()?;
        let (node, stop) = (self.clone(), stop.clone());
        let handler = Arc::new(move |request: NodeRequest| -> BoxFuture<'static, Response> {
            let (node, stop) = (node.clone(), stop.clone());
            // A task of its own: a client that goes away must not stop the write of an event.
            let task = tokio::spawn(async move { node.receive(request, &stop).await });
            Box::pin(async move {
                task.await.unwrap_or_else(|_| answer(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error"))
            })
        });
        let pattern = RoutePattern::parse(&Self::route(&self.base.red_id)).expect("checked at the deploy");
        Some(engine.http_node_routes().add(Method::POST, pattern, handler))
    }

    /// The secret of the signature. It is empty before a `handshake`.
    fn secret(&self, webhook: &Webhook) -> crate::Result<String> {
        if webhook.register.is_some() {
            return self.with_account(|account| account.webhook_secret(&self.base.red_id))?;
        }
        if !self.secret.is_empty() {
            return Ok(self.secret.clone());
        }
        let engine = self.engine().ok_or(PnexFlowError::TaskCancelled)?;
        let stored = engine.node_credentials(&self.base.red_id);
        let secret = stored.as_ref().and_then(|c| c.get("secret")).and_then(Value::as_str);
        Ok(secret.unwrap_or_default().to_owned())
    }

    async fn receive(&self, request: NodeRequest, stop: &CancellationToken) -> Response {
        let webhook = self.trigger().webhook.as_ref().expect("a route of a webhook");
        let (parts, body) = request.request.into_parts();
        let body = match tokio::time::timeout(BODY_TIME, axum::body::to_bytes(body, self.max_length)).await {
            Ok(Ok(body)) => body,
            Ok(Err(_)) => return answer(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large"),
            Err(_) => return answer(StatusCode::REQUEST_TIMEOUT, "Request Timeout"),
        };
        let Ok(secret) = self.secret(webhook) else {
            return answer(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        };
        if secret.is_empty() {
            return self.handshake(webhook, &body, stop).await;
        }
        if !is_signed(&webhook.verify, &secret, &parts.headers, &body, unix_now()) {
            // Not in the log: a stranger could fill it.
            self.status(StatusFill::Yellow, "a request without a valid signature".to_owned(), stop).await;
            return answer(StatusCode::UNAUTHORIZED, "Unauthorized");
        }
        let Ok(json) = serde_json::from_slice::<Value>(&body) else {
            return answer(StatusCode::BAD_REQUEST, "Bad Request");
        };
        self.ready(stop).await;
        if let Some(challenge) = &webhook.challenge
            && lookup(&json, &challenge.when.path).and_then(Value::as_str) == Some(&challenge.when.is)
        {
            let reply = lookup(&json, &challenge.reply).and_then(Value::as_str).unwrap_or_default();
            return answer(StatusCode::OK, reply);
        }
        let topic = webhook.topic.as_ref().and_then(|t| part(t, &parts.headers, &json));
        if topic.as_ref().is_some_and(|t| webhook.ignore.contains(t)) {
            return answer(StatusCode::OK, "");
        }
        let id = part(&webhook.id, &parts.headers, &json);
        let payload = webhook.result.as_ref().map_or(Some(&json), |path| lookup(&json, path)).cloned();
        let (Some(id), Some(payload)) = (id, payload) else {
            // For example, a service that says that it dropped events. A repeat would not help.
            let kind = lookup(&json, "type").and_then(Value::as_str).unwrap_or("no type");
            let text = format!("{}: a webhook request without an event ({kind})", self.manifest.name);
            self.report_error_text(text, stop.clone()).await;
            return answer(StatusCode::OK, "");
        };
        self.accept(Event { id, topic: topic.unwrap_or_else(|| self.trigger().id.clone()), payload }, stop).await
    }

    /// Write the event in the file. The service gets HTTP 200 only after the write.
    async fn accept(&self, event: Event, stop: &CancellationToken) -> Response {
        let mut state = self.state.lock().await;
        if state.progress.seen.contains(&event.id) {
            return answer(StatusCode::OK, "");
        }
        if state.closed || state.pending.len() >= MAX_PENDING {
            self.refused.notify_one();
            return answer(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        }
        let seen = state.progress.seen.clone();
        state.remember(event.id.clone());
        state.pending.push_back(event);
        if let Err(e) = state.save().await {
            state.progress.seen = seen;
            state.pending.pop_back();
            drop(state);
            self.refused.notify_one();
            self.report_error_text(e.to_string(), stop.clone()).await;
            return answer(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        }
        self.wake.notify_one();
        answer(StatusCode::OK, "")
    }

    /// The first request of a service that makes the secret itself. The user confirms it in the
    /// service, so the credentials keep it and the editor shows it.
    async fn handshake(&self, webhook: &Webhook, body: &[u8], stop: &CancellationToken) -> Response {
        let json: Value = serde_json::from_slice(body).unwrap_or_default();
        let secret = webhook.handshake.as_ref().and_then(|path| lookup(&json, path)?.as_str());
        let (Some(secret), Some(engine)) = (secret.filter(|s| !s.is_empty() && s.len() <= 512), self.engine()) else {
            return answer(StatusCode::UNAUTHORIZED, "Unauthorized");
        };
        // One request at a time: the first secret stays.
        let _state = self.state.lock().await;
        if !self.secret(webhook).is_ok_and(|secret| secret.is_empty()) {
            return answer(StatusCode::UNAUTHORIZED, "Unauthorized");
        }
        let changes = Map::from_iter([("secret".to_owned(), json!(secret))]);
        let key = self.base.red_id.clone();
        let saved = tokio::task::spawn_blocking(move || engine.update_node_credentials(&key, changes)).await;
        match saved.map_err(anyhow::Error::from).and_then(|saved| saved) {
            Ok(()) => {
                let text = "open this node and copy the secret to the service".to_owned();
                self.status(StatusFill::Yellow, text, stop).await;
                answer(StatusCode::OK, "")
            }
            Err(e) => {
                self.report_error_text(format!("cannot save the secret of the webhook: {e}"), stop.clone()).await;
                answer(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable")
            }
        }
    }

    /// Keep the webhook of the service in order until `stop`.
    async fn manage(&self, webhook: &Webhook, stop: &CancellationToken) -> crate::Result<()> {
        self.leave_old_hook(stop).await?;
        let Some(register) = &webhook.register else {
            if self.secret(webhook)?.is_empty() {
                self.status(StatusFill::Yellow, "wait for the first request of the service".to_owned(), stop).await;
            } else {
                self.ready(stop).await;
            }
            stop.cancelled().await;
            return Ok(());
        };
        self.claim()?;
        // `None`: a new webhook has no lost delivery.
        let mut lost_in = self.register(register, stop).await?;
        self.ready(stop).await;
        let Some(recover) = &register.recover else {
            stop.cancelled().await;
            return Ok(());
        };
        loop {
            if let Some(hook) = &lost_in {
                tokio::select! {
                    _ = stop.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_secs(recover.delay)) => {}
                }
                self.recover(recover, hook, stop).await?;
            }
            tokio::select! {
                _ = stop.cancelled() => return Ok(()),
                _ = self.refused.notified() => {}
            }
            lost_in = self.find_hook(register, &self.values, &self.url, stop).await?;
        }
    }

    /// The webhook with the address `url`: its id, or an empty text for a service without ids.
    async fn find_hook(
        &self,
        register: &Register,
        values: &Map<String, Value>,
        url: &str,
        stop: &CancellationToken,
    ) -> crate::Result<Option<String>> {
        let hooks = match self.call(&register.find, values, None, stop).await? {
            Value::Array(hooks) => hooks,
            hook => vec![hook],
        };
        let hook = hooks.iter().find(|hook| lookup(hook, &register.url).and_then(Value::as_str) == Some(url));
        let id = |hook| register.id.as_ref().map_or(Some(String::new()), |id| lookup(hook, id).and_then(as_text));
        hook.map(|hook| id(hook).ok_or_else(|| error(format!("{}: a webhook without an id", self.manifest.name))))
            .transpose()
    }

    /// Make the webhook, or change it when the form, the address or the secret changed. Give the
    /// id of a webhook that existed.
    async fn register(&self, register: &Register, stop: &CancellationToken) -> crate::Result<Option<String>> {
        let (old, started) = {
            let state = self.state.lock().await;
            (state.hook.clone(), state.progress.started)
        };
        let secret = self.with_account(|account| account.webhook_secret(&self.base.red_id))??;
        let mut values = self.values.clone();
        values.extend([
            ("url".to_owned(), json!(self.url)),
            ("secret".to_owned(), json!(secret)),
            ("first".to_owned(), json!(false)),
        ]);
        let wanted = json!([
            fill_object(&register.create.body, &values),
            register.update.as_ref().map(|update| fill_object(&update.body, &values)),
        ]);
        let hash = hex::encode(Sha256::digest(wanted.to_string()));
        let old_url = old.as_ref().map_or(&self.url, |hook| &hook.url);
        let mut found = self.find_hook(register, &self.values, old_url, stop).await?;
        if found.is_none() && *old_url != self.url {
            found = self.find_hook(register, &self.values, &self.url, stop).await?;
        }
        if found.is_some() && old.is_some_and(|hook| hook.hash == hash) {
            return Ok(found);
        }
        match &found {
            Some(id) => {
                values.insert("hook".to_owned(), json!(id));
                self.call(register.update.as_ref().unwrap_or(&register.create), &values, None, stop).await?;
            }
            None => {
                values.insert("first".to_owned(), json!(!started));
                self.call(&register.create, &values, None, stop).await?;
            }
        }
        let hook =
            Hook { trigger: self.trigger().id.clone(), values: self.values.clone(), url: self.url.clone(), hash };
        let mut state = self.state.lock().await;
        state.hook = Some(hook);
        state.progress.started = true;
        state.save().await?;
        Ok(found)
    }

    /// Remove the webhook of another trigger or of another place, for example another repository.
    async fn leave_old_hook(&self, stop: &CancellationToken) -> crate::Result<()> {
        let Some(hook) = self.state.lock().await.hook.clone() else { return Ok(()) };
        if let Some(register) = self.trigger().webhook.as_ref().and_then(|w| w.register.as_ref())
            && hook.trigger == self.trigger().id
            && template_path(&register.find.path, &hook.values)? == template_path(&register.find.path, &self.values)?
        {
            return Ok(());
        }
        if let Err(e) = self.remove_hook(&hook, stop).await {
            // The service does not permit it, also not later. Another error can go away.
            if !matches!(e.downcast_ref(), Some(Refused(400..=499))) {
                return Err(e);
            }
            self.report_error_text(format!("the webhook {} stays in the service: {e}", hook.url), stop.clone()).await;
        }
        let mut state = self.state.lock().await;
        state.hook = None;
        state.save().await
    }

    async fn remove_hook(&self, hook: &Hook, stop: &CancellationToken) -> crate::Result<()> {
        let trigger = self.manifest.triggers.iter().find(|t| t.id == hook.trigger);
        let register = trigger.and_then(|t| t.webhook.as_ref()?.register.as_ref());
        let register = register.ok_or_else(|| error(format!("the trigger `{}` is not here", hook.trigger)))?;
        if let Some(id) = self.find_hook(register, &hook.values, &hook.url, stop).await? {
            let mut values = hook.values.clone();
            values.insert("hook".to_owned(), json!(id));
            self.call(&register.remove, &values, None, stop).await?;
        }
        Ok(())
    }

    /// Ask the service to send the events again that this node did not get.
    async fn recover(&self, recover: &Recover, hook: &str, stop: &CancellationToken) -> crate::Result<()> {
        let mut values = self.values.clone();
        values.insert("hook".to_owned(), json!(hook));
        let list = self.call(&recover.list, &values, Some(MAX_DELIVERIES), stop).await?;
        let deliveries = list.as_array().map(Vec::as_slice).unwrap_or_default();
        let mut events: HashMap<String, bool> = HashMap::new();
        for delivery in deliveries {
            let Some(event) = lookup(delivery, &recover.event).and_then(as_text) else { continue };
            let success = lookup(delivery, &recover.success.path).and_then(Value::as_str) == Some(&recover.success.is);
            *events.entry(event).or_default() |= success;
        }
        for id in &self.state.lock().await.progress.seen {
            events.remove(id);
        }
        // The oldest one first.
        for delivery in deliveries.iter().rev() {
            let event = lookup(delivery, &recover.event).and_then(as_text);
            let id = lookup(delivery, &recover.delivery);
            if let (Some(false), Some(id)) = (event.and_then(|event| events.remove(&event)), id) {
                values.insert("delivery".to_owned(), id.clone());
                if let Err(e) = self.call(&recover.again, &values, None, stop).await {
                    if stop.is_cancelled() {
                        return Ok(());
                    }
                    let text = format!("an event is lost, the service does not send it again: {e}");
                    self.report_error_text(text, stop.clone()).await;
                }
            }
        }
        Ok(())
    }

    // ---- Poll

    async fn poll(&self, poll: &Poll, stop: &CancellationToken) -> crate::Result<()> {
        self.leave_old_hook(stop).await?;
        self.claim()?;
        // The events of the last run, or of a delivery that failed.
        self.deliver(stop).await?;
        if stop.is_cancelled() {
            return Ok(());
        }
        let again = self.fetch(poll, stop).await?;
        self.ready(stop).await;
        self.deliver(stop).await?;
        if !again {
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = tokio::time::sleep(Duration::from_secs(self.interval)) => {}
            }
        }
        Ok(())
    }

    /// Read the new events into the file. `true`: read again now.
    async fn fetch(&self, poll: &Poll, stop: &CancellationToken) -> crate::Result<bool> {
        let old = self.state.lock().await.progress.clone();
        let mut new = Progress { started: true, ..old.clone() };
        let (events, again) = match &poll.cursor {
            Cursor::Offset(path) => self.fetch_offset(poll, path, &mut new, old.started, stop).await?,
            Cursor::Time(time) => self.fetch_time(poll, time, &mut new, old.started, stop).await?,
            Cursor::Count(path) => self.fetch_count(poll, path, &mut new, old.started, stop).await?,
        };
        let event = |(id, payload)| Event { id, topic: self.trigger().id.clone(), payload };
        let changed = !events.is_empty() || !old.started || new.cursor != old.cursor;
        let mut state = self.state.lock().await;
        let count = state.pending.len();
        state.progress = new;
        state.pending.extend(events.into_iter().map(event));
        if changed && let Err(e) = state.save().await {
            // The flow gets an event only after the write, else a restart could give it again.
            state.progress = old;
            state.pending.truncate(count);
            return Err(e);
        }
        Ok(again)
    }

    async fn fetch_list(
        &self,
        poll: &Poll,
        cursor: Value,
        wait: u64,
        limit: Option<usize>,
        stop: &CancellationToken,
    ) -> crate::Result<Vec<Value>> {
        let mut values = self.values.clone();
        values.extend([("cursor".to_owned(), cursor), ("wait".to_owned(), json!(wait))]);
        match self.call(&poll.request, &values, limit, stop).await? {
            Value::Array(items) => Ok(items),
            _ => Err(error(format!("{}: the result is not a list", self.manifest.name))),
        }
    }

    async fn fetch_offset(
        &self,
        poll: &Poll,
        path: &str,
        new: &mut Progress,
        started: bool,
        stop: &CancellationToken,
    ) -> crate::Result<(Vec<(String, Value)>, bool)> {
        // The first request must not wait: it would take the first new event.
        let (cursor, wait) = if started { (new.cursor.clone(), self.interval) } else { (json!(-1), 0) };
        let items = self.fetch_list(poll, cursor, wait, None, stop).await?;
        let mut last = None;
        let mut events = Vec::with_capacity(items.len());
        for item in items {
            let id = lookup(&item, path).and_then(Value::as_i64);
            let id = id.ok_or_else(|| error(format!("{}: an event without `{path}`", self.manifest.name)))?;
            last = last.max(Some(id));
            events.push((id.to_string(), item));
        }
        // After an empty answer the service has no event before the cursor. The cursor goes: the
        // service can start again with lower ids, and a high cursor would then drop them.
        new.cursor = last.map(|id| id + 1).into();
        let again = poll.long || !events.is_empty();
        Ok((if started { events } else { Vec::new() }, again))
    }

    async fn fetch_time(
        &self,
        poll: &Poll,
        time: &TimeCursor,
        new: &mut Progress,
        started: bool,
        stop: &CancellationToken,
    ) -> crate::Result<(Vec<(String, Value)>, bool)> {
        let parse = |value: Option<&Value>| {
            let time = value.and_then(Value::as_str).and_then(|t| DateTime::parse_from_rfc3339(t).ok());
            time.map(|t| t.with_timezone(&Utc))
        };
        let format = if time.seconds { SecondsFormat::Secs } else { SecondsFormat::Millis };
        let text = |time: DateTime<Utc>| time.to_rfc3339_opts(format, true);
        let bad = |path: &str| error(format!("{}: an event without `{path}`", self.manifest.name));
        let now = Utc::now();
        let mut cursor = parse(Some(&new.cursor)).unwrap_or(now);
        let since = cursor - TimeDelta::seconds(time.overlap as i64);
        // The list starts with the events that the node has, so this limit always gives new ones.
        let limit = started.then_some(new.seen.len() + BATCH);
        let items = self.fetch_list(poll, json!(text(since)), 0, limit, stop).await?;
        let full = Some(items.len()) == limit;
        let known: HashSet<&String> = new.seen.iter().collect();
        let mut seen: Vec<String> = Vec::with_capacity(items.len());
        let mut events = Vec::new();
        for item in items {
            let at = parse(lookup(&item, &time.path)).ok_or_else(|| bad(&time.path))?;
            if time.delay > 0 && at > now - TimeDelta::seconds(time.delay as i64) {
                break;
            }
            let parts = time.id.iter().map(|path| lookup(&item, path).and_then(as_text).ok_or_else(|| bad(path)));
            let id = parts.collect::<crate::Result<Vec<_>>>()?.join("@");
            cursor = cursor.max(at);
            if started && !known.contains(&id) {
                events.push((id.clone(), item));
            }
            seen.push(id);
        }
        // A complete list has all that the next one can repeat.
        if full {
            let listed: HashSet<&String> = seen.iter().collect();
            let rest: Vec<String> = new.seen.iter().filter(|id| !listed.contains(id)).cloned().collect();
            seen.extend(rest);
        }
        new.seen = seen.into();
        new.cursor = json!(text(cursor));
        let again = full && !events.is_empty();
        Ok((events, again))
    }

    // shortcut: each poll reads all the rows, read only the end of the sheet when a flow follows a
    // sheet with some ten thousand rows.
    async fn fetch_count(
        &self,
        poll: &Poll,
        path: &str,
        new: &mut Progress,
        started: bool,
        stop: &CancellationToken,
    ) -> crate::Result<(Vec<(String, Value)>, bool)> {
        let mut reply = self.call(&poll.request, &self.values, None, stop).await?;
        let rows = match reply.get_mut(path).map(Value::take) {
            Some(Value::Array(rows)) => rows,
            None if reply.is_object() => Vec::new(),
            _ => return Err(error(format!("{}: `{path}` is not a list", self.manifest.name))),
        };
        // Fewer rows than before: somebody deleted some, and the next row is new again.
        let known = if started { new.cursor.as_u64().unwrap_or_default() as usize } else { rows.len() };
        new.cursor = json!(rows.len());
        let is_blank = |row: &Value| row.as_array().is_some_and(|cells| cells.iter().all(|c| c == ""));
        let rows = rows.into_iter().enumerate().skip(known).filter(|(_, row)| !is_blank(row));
        Ok((rows.map(|(i, row)| ((i + 1).to_string(), row)).collect(), false))
    }

    /// What the progress belongs to. Another source is a first start.
    fn source(&self) -> String {
        let fields = match self.trigger().poll.as_ref().map(|poll| &poll.cursor) {
            Some(Cursor::Time(_) | Cursor::Count(_)) => Some(&self.values),
            _ => None,
        };
        let mut source = vec![json!(self.trigger().id), json!(self.account.to_string()), json!(fields)];
        // Another server or another site has other events.
        if !self.manifest.settings.is_empty() {
            source.push(self.with_account(|account| account.manifest.base_url.clone()).unwrap_or_default().into());
        }
        Value::Array(source).to_string()
    }

    /// The end of the node: keep the state, or forget it when a deploy removes the node.
    async fn close(&self) {
        let mut state = self.state.lock().await;
        state.closed = true;
        if !self.engine().is_some_and(|engine| engine.is_node_removed(&self.base.id)) {
            if state.dirty
                && let Err(e) = state.save().await
            {
                self.publish_node_log("ERROR", e.to_string());
            }
            return;
        }
        if let Some(hook) = &state.hook {
            let removed = tokio::time::timeout(REMOVE_TIME, self.remove_hook(hook, &CancellationToken::new())).await;
            if let Err(e) = removed.unwrap_or_else(|_| Err(error("no answer of the service"))) {
                self.publish_node_log("ERROR", format!("the webhook {} stays in the service: {e}", hook.url));
            }
        }
        state.delete_file();
    }
}

#[async_trait::async_trait]
impl FlowNodeBehavior for TriggerNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        let (mut state, problem) = State::load(self.path.clone());
        if let Some(problem) = problem {
            self.report_error_text(problem, stop.clone()).await;
        }
        let source = self.source();
        if state.progress.source != source {
            state.progress = Progress { source, ..Default::default() };
        }
        *self.state.lock().await = state;
        let trigger = self.trigger();
        if let Some(webhook) = &trigger.webhook {
            let _route = self.add_route(&stop);
            if !self.url.is_empty() {
                self.publish_node_log("INFO", format!("webhook: {}", self.url));
            }
            let deliver = self.forever(&stop, || Box::pin(self.deliver_and_wait(&stop)));
            tokio::join!(deliver, self.forever(&stop, || Box::pin(self.manage(webhook, &stop))));
        } else if let Some(poll) = &trigger.poll {
            self.forever(&stop, || Box::pin(self.poll(poll, &stop))).await;
        }
        self.close().await;
        self.claim.lock().expect("trigger claim lock").take();
    }
}
