//! `nats-server`, `nats in` and `nats out`, with core NATS and JetStream.

use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_nats::connection::State;
use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, DeliverPolicy, pull},
    message::PublishMessage,
};
use async_nats::{Client, ConnectOptions, Event, HeaderMap, HeaderValue};
use async_trait::async_trait;
use futures_util::StreamExt;
use pnex_flow_core::runtime::engine::{Engine, WeakEngine};
use pnex_flow_core::runtime::nodes::network_nodes::tls_client_config;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use crate::common::*;

/// Messages of a JetStream pull, and messages that wait for the flow in memory.
const BATCH: usize = 500;
/// Messages of one core NATS subscription that wait for the flow. After that, NATS drops them.
const SUBSCRIPTION_CAPACITY: usize = 8192;

const ACK_TIMEOUT: Duration = Duration::from_secs(5);

#[global_node("nats-server", red_name = "nats", module = "pnex-flow-nodes-streaming")]
pub struct NatsServerNode {
    base: BaseGlobalNodeState,
    engine: WeakEngine,
    servers: Vec<String>,
    tls: Option<String>,
    auth: Auth,
    client: Mutex<Option<Client>>,
    connected: watch::Sender<bool>,
}

enum Auth {
    None,
    User(String, String),
    Token(String),
    /// The text of a `.creds` file: a JWT and an NKey seed.
    Credentials(String),
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "nats-server",
        fields: &[("user", "text"), ("password", "password"), ("token", "password"), ("creds", "password")],
    }
}

impl NatsServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let rest = &config.rest;
        let servers = list(&text(rest, "servers"));
        if servers.is_empty() {
            return Err(PnexFlowError::invalid_operation("nats-server: no server address"));
        }
        let need = |key: &str| {
            credential(rest, key)
                .ok_or_else(|| PnexFlowError::invalid_operation(&format!("nats-server: the {key} is missing")))
        };
        let auth = match choice(rest, "auth", &["none", "user", "token", "creds"])? {
            "user" => Auth::User(need("user")?, credential(rest, "password").unwrap_or_default()),
            "token" => Auth::Token(need("token")?),
            "creds" => Auth::Credentials(need("creds")?),
            _ => Auth::None,
        };
        Ok(Box::new(Self {
            base: global_state(engine, config, "nats-server"),
            engine: engine.downgrade(),
            servers,
            tls: (rest.get("usetls").and_then(serde_json::Value::as_bool) == Some(true)).then(|| text(rest, "tls")),
            auth,
            client: Mutex::new(None),
            connected: watch::channel(false).0,
        }))
    }

    /// The shared connection. The first node that needs it opens it, then the client reconnects alone.
    async fn client(&self) -> Result<Client> {
        let mut client = self.client.lock().await;
        if let Some(client) = client.as_ref() {
            return Ok(client.clone());
        }
        let connected = self.connected.clone();
        let (name, dropped) = (self.base.name.clone(), Arc::new(AtomicU64::new(0)));
        let mut options = ConnectOptions::new()
            .name("pnex-flow")
            .subscription_capacity(SUBSCRIPTION_CAPACITY)
            .event_callback(move |event| {
                match &event {
                    Event::Connected => drop(connected.send_replace(true)),
                    Event::Disconnected | Event::Closed => drop(connected.send_replace(false)),
                    Event::SlowConsumer(_) => {
                        let count = dropped.fetch_add(1, Ordering::Relaxed) + 1;
                        if count == 1 || count % 1000 == 0 {
                            log::error!("[nats-server:{name}] the flow is too slow: {count} messages dropped");
                        }
                    }
                    other => log::warn!("[nats-server:{name}] {other}"),
                }
                std::future::ready(())
            });
        options = match &self.auth {
            Auth::None => options,
            Auth::User(user, password) => options.user_and_password(user.clone(), password.clone()),
            Auth::Token(token) => options.token(token.clone()),
            Auth::Credentials(creds) => options.credentials(creds)?,
        };
        if let Some(id) = &self.tls {
            let tls = find_tls(&self.engine, id)?;
            options = options.tls_client_config((*tls_client_config(&tls)?).clone());
            if let Some(name) = tls.servername {
                options = options.tls_server_name(name);
            }
        }
        let opened = options.connect(&self.servers).await?;
        self.connected.send_replace(true);
        Ok(client.insert(opened).clone())
    }
}

#[async_trait]
impl GlobalNodeBehavior for NatsServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }

    async fn stop(&self) -> Result<()> {
        if let Some(client) = self.client.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), client.drain()).await;
        }
        Ok(())
    }
}

fn server_of(server: &Arc<dyn GlobalNodeBehavior>) -> &NatsServerNode {
    server.as_any().downcast_ref::<NatsServerNode>().expect("checked by config_node")
}

/// Show each change of the connection, until `stop`.
async fn follow_status<N: FlowNodeBehavior>(node: &N, server: &NatsServerNode, stop: &CancellationToken) {
    let mut connected = server.connected.subscribe();
    loop {
        let link = if *connected.borrow_and_update() { Link::Connected } else { Link::Disconnected };
        show(node, link, stop).await;
        tokio::select! {
            _ = stop.cancelled() => return,
            changed = connected.changed() => if changed.is_err() { return },
        }
    }
}

fn header_map(msg: &Msg) -> Result<HeaderMap> {
    let mut map = HeaderMap::new();
    for (name, value) in headers(msg)? {
        let name: async_nats::HeaderName = name.parse()?;
        let value: HeaderValue = std::str::from_utf8(&value)?.parse()?;
        map.insert(name, value);
    }
    Ok(map)
}

/// The JetStream part of a `nats in` node.
struct Source {
    stream: String,
    durable: String,
    deliver: DeliverPolicy,
}

#[flow_node("nats in", red_name = "nats", module = "pnex-flow-nodes-streaming")]
struct NatsInNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    subject: String,
    queue: String,
    source: Option<Source>,
    datatype: DataType,
}

impl NatsInNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let subject = text(rest, "topic");
        let source = match choice(rest, "mode", &["core", "jetstream"])? {
            "jetstream" => Some(Source {
                stream: text(rest, "stream"),
                durable: text(rest, "durable"),
                deliver: match choice(rest, "deliver", &["new", "all", "last"])? {
                    "all" => DeliverPolicy::All,
                    "last" => DeliverPolicy::Last,
                    _ => DeliverPolicy::New,
                },
            }),
            _ => None,
        };
        match &source {
            Some(source) if source.stream.is_empty() => {
                return Err(PnexFlowError::invalid_operation("nats in: JetStream needs a stream"));
            }
            None if subject.is_empty() => return Err(PnexFlowError::invalid_operation("nats in: no subject")),
            _ => {}
        }
        Ok(Box::new(Self {
            base,
            server: config_node::<NatsServerNode>(flow, rest, "server")?,
            subject,
            queue: text(rest, "queue"),
            source,
            datatype: DataType::parse(rest)?,
        }))
    }

    async fn consume(&self, stop: &CancellationToken) -> Result<()> {
        let server = server_of(&self.server);
        let client = tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            client = server.client() => client?,
        };
        let receive = async {
            match &self.source {
                Some(source) => self.receive_stream(client, source, stop).await,
                None => self.receive_subject(client, stop).await,
            }
        };
        tokio::select! {
            result = receive => result,
            _ = follow_status(self, server, stop) => Ok(()),
        }
    }

    /// Core NATS: at most once.
    async fn receive_subject(&self, client: Client, stop: &CancellationToken) -> Result<()> {
        let mut messages = if self.queue.is_empty() {
            client.subscribe(self.subject.clone()).await?
        } else {
            client.queue_subscribe(self.subject.clone(), self.queue.clone()).await?
        };
        loop {
            let message = tokio::select! {
                _ = stop.cancelled() => break,
                message = messages.next() => message,
            };
            let Some(message) = message else {
                return Err(PnexFlowError::invalid_operation("the NATS subscription ended"));
            };
            self.forward(&message, stop).await;
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), messages.unsubscribe()).await;
        Ok(())
    }

    /// JetStream: at least once. A message is acknowledged after the flow took it.
    async fn receive_stream(&self, client: Client, source: &Source, stop: &CancellationToken) -> Result<()> {
        let stream = jetstream::new(client).get_stream(&source.stream).await?;
        let durable = (!source.durable.is_empty()).then(|| source.durable.clone());
        // `create_consumer` changes a durable consumer that exists, or fails: no option is ignored.
        let consumer = stream
            .create_consumer(pull::Config {
                durable_name: durable,
                filter_subject: self.subject.clone(),
                deliver_policy: source.deliver,
                ack_policy: AckPolicy::Explicit,
                max_ack_pending: 2 * BATCH as i64,
                ..Default::default()
            })
            .await?;
        let mut messages = consumer.stream().max_messages_per_batch(BATCH).messages().await?;
        loop {
            let message = tokio::select! {
                _ = stop.cancelled() => return Ok(()),
                message = messages.next() => message,
            };
            let Some(message) = message else {
                return Err(PnexFlowError::invalid_operation("the JetStream consumer ended"));
            };
            let message = message?;
            if !self.forward(&message, stop).await {
                return Ok(());
            }
            message.ack().await.map_err(|error| PnexFlowError::invalid_operation(&error.to_string()))?;
        }
    }

    /// `false` when the node stopped before the flow took the message.
    async fn forward(&self, message: &async_nats::Message, stop: &CancellationToken) -> bool {
        match self.message(message) {
            Ok(msg) => send_one(self, Envelope { port: 0, msg }, stop).await.is_ok() || !stop.is_cancelled(),
            Err(error) => {
                self.report_error_text(format!("{}: {error}", message.subject), stop.clone()).await;
                true
            }
        }
    }

    fn message(&self, message: &async_nats::Message) -> Result<MsgHandle> {
        let mut msg = Msg::default();
        msg.set("payload".into(), self.datatype.decode(&message.payload)?);
        msg.set("topic".into(), Variant::String(message.subject.to_string()));
        // The reply subject of a JetStream message is its acknowledgement: not for the flow.
        if let (Some(reply), None) = (&message.reply, &self.source) {
            msg.set("reply".into(), Variant::String(reply.to_string()));
        }
        if let Some(headers) = &message.headers {
            let headers = headers
                .iter()
                .filter_map(|(name, values)| Some((name.to_string(), Variant::String(values.last()?.to_string()))))
                .collect();
            msg.set("headers".into(), Variant::Object(headers));
        }
        Ok(MsgHandle::new(msg))
    }
}

#[async_trait]
impl FlowNodeBehavior for NatsInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        consume_forever(self.as_ref(), &stop, || self.consume(&stop)).await;
    }
}

#[flow_node("nats out", red_name = "nats", module = "pnex-flow-nodes-streaming")]
struct NatsOutNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    subject: String,
    jetstream: bool,
    context: Mutex<Option<jetstream::Context>>,
}

impl NatsOutNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        Ok(Box::new(Self {
            base,
            server: config_node::<NatsServerNode>(flow, &config.rest, "server")?,
            subject: text(&config.rest, "topic"),
            jetstream: choice(&config.rest, "mode", &["core", "jetstream"])? == "jetstream",
            context: Mutex::new(None),
        }))
    }

    async fn context(&self, client: &Client) -> jetstream::Context {
        let mut context = self.context.lock().await;
        context
            .get_or_insert_with(|| {
                jetstream::context::ContextBuilder::new()
                    .max_ack_inflight(MAX_IN_FLIGHT)
                    .backpressure_on_inflight(true)
                    .build(client.clone())
            })
            .clone()
    }
}

impl Publish for NatsOutNode {
    type Ack = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

    async fn publish(&self, msg: &MsgHandle) -> Result<Self::Ack> {
        let (subject, payload, headers) = {
            let msg = msg.read().await;
            let payload =
                msg.get("payload").ok_or_else(|| PnexFlowError::invalid_operation("the message has no payload"))?;
            let payload = if matches!(payload, Variant::Null) { Default::default() } else { encode(payload)? };
            (target(&self.subject, &msg)?, payload, header_map(&msg)?)
        };
        let client = server_of(&self.server).client().await?;
        // Without this check, the client keeps the message in memory and nobody knows that it waits.
        if client.connection_state() != State::Connected {
            return Err(PnexFlowError::invalid_operation("not connected to the NATS server"));
        }
        if self.jetstream {
            let publish = PublishMessage::build().payload(payload).headers(headers);
            let ack = self.context(&client).await.send_publish(subject, publish).await?.into_future();
            // The limit starts at the send. The client starts its own at the first poll: after a cut,
            // the lost messages would fail one after the other, each after a full limit.
            let limit = tokio::time::Instant::now() + ACK_TIMEOUT;
            return Ok(Box::pin(async move {
                tokio::time::timeout_at(limit, ack)
                    .await
                    .map_err(|_| PnexFlowError::invalid_operation("no JetStream acknowledgement in time"))??;
                Ok(())
            }));
        }
        if headers.is_empty() {
            client.publish(subject, payload).await?;
        } else {
            client.publish_with_headers(subject, headers, payload).await?;
        }
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

#[async_trait]
impl FlowNodeBehavior for NatsOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        let server = server_of(&self.server);
        show(self.as_ref(), Link::Connecting, &stop).await;
        tokio::select! {
            _ = stop.cancelled() => return,
            client = server.client() => if let Err(error) = client {
                self.publish_node_log("ERROR", error.to_string());
            },
        }
        tokio::join!(publish_forever(self.as_ref(), &stop), follow_status(self.as_ref(), server, &stop));
        self.context.lock().await.take();
    }
}
