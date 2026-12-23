//! `redis-server`, `redis` and `redis in`. The protocol is RESP3: Redis 6 or later, or Valkey.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;
use redis::aio::MultiplexedConnection;
use redis::{
    AsyncConnectionConfig, Client, ClientTlsConfig, Cmd, ConnectionAddr, IntoConnectionInfo, ProtocolVersion, PushInfo,
    PushKind, RedisConnectionInfo, TlsCertificates, Value,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::common::*;

/// Messages of a subscription that wait for the flow. After that, the node drops them.
const SUBSCRIPTION_CAPACITY: usize = 8192;
/// How often a `redis in` node checks its connection.
const PING_INTERVAL: Duration = Duration::from_secs(10);

/// Commands that change the state of the connection, or that give more than one reply.
const REFUSED: &[&str] = &[
    "AUTH",
    "DISCARD",
    "EXEC",
    "HELLO",
    "MONITOR",
    "MULTI",
    "PSUBSCRIBE",
    "PSYNC",
    "PUNSUBSCRIBE",
    "QUIT",
    "RESET",
    "SELECT",
    "SSUBSCRIBE",
    "SUBSCRIBE",
    "SUNSUBSCRIBE",
    "SYNC",
    "UNSUBSCRIBE",
    "UNWATCH",
    "WATCH",
];

#[global_node("redis-server", red_name = "redis", module = "pnex-flow-nodes-data")]
pub struct RedisServerNode {
    base: BaseGlobalNodeState,
    server: Server,
    database: i64,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "redis-server",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl RedisServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        Ok(Box::new(Self {
            base: global_state(engine, config, "redis-server"),
            server: Server::parse(engine.downgrade(), &config.rest, 6379)?,
            database: number(&config.rest, "database", 0, 0)?.try_into()?,
        }))
    }

    async fn connect(&self, options: AsyncConnectionConfig) -> Result<MultiplexedConnection> {
        let (host, port) = (self.server.host.clone(), self.server.port);
        let mut login = RedisConnectionInfo::default().set_protocol(ProtocolVersion::RESP3).set_db(self.database);
        if let Some(user) = &self.server.user {
            login = login.set_username(user);
        }
        if let Some(password) = &self.server.password {
            login = login.set_password(password);
        }
        let client = match self.server.pem_tls()? {
            None => Client::open(ConnectionAddr::Tcp(host, port).into_connection_info()?.set_redis_settings(login))?,
            Some(tls) if tls.servername.is_some() => {
                return Err(PnexFlowError::NotSupported("a server name in the TLS options for Redis".to_owned()).into());
            }
            Some(tls) => {
                let insecure = tls.reject_unauthorized == Some(false);
                let address = ConnectionAddr::TcpTls { host, port, insecure, tls_params: None };
                let client_tls = tls.cert.zip(tls.key);
                Client::build_with_tls(
                    address.into_connection_info()?.set_redis_settings(login),
                    TlsCertificates {
                        client_tls: client_tls
                            .map(|(client_cert, client_key)| ClientTlsConfig { client_cert, client_key }),
                        root_cert: tls.ca,
                    },
                )?
            }
        };
        // The node has its own limits.
        let options = options.set_response_timeout(None).set_connection_timeout(None);
        Ok(client.get_multiplexed_async_connection_with_config(&options).await?)
    }
}

#[async_trait]
impl GlobalNodeBehavior for RedisServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

fn server_of(server: &Arc<dyn GlobalNodeBehavior>) -> &RedisServerNode {
    server.as_any().downcast_ref::<RedisServerNode>().expect("checked by config_node")
}

async fn ping(conn: &mut MultiplexedConnection) -> Result<()> {
    Ok(redis::cmd("PING").query_async(conn).await?)
}

/// How a node gives the bytes of Redis.
#[derive(Clone, Copy)]
enum DataType {
    Utf8,
    Json,
    Buffer,
}

impl DataType {
    fn parse(rest: &serde_json::Value) -> Result<Self> {
        Ok(match choice(rest, "datatype", &["utf8", "json", "buffer"])? {
            "json" => Self::Json,
            "buffer" => Self::Buffer,
            _ => Self::Utf8,
        })
    }

    fn decode(self, data: Vec<u8>) -> Result<Variant> {
        Ok(match self {
            Self::Buffer => Variant::Bytes(data),
            Self::Json => Variant::from_json_str(std::str::from_utf8(&data)?)?,
            Self::Utf8 => match String::from_utf8(data) {
                Ok(text) => Variant::String(text),
                Err(error) => Variant::Bytes(error.into_bytes()),
            },
        })
    }

    fn reply(self, value: Value) -> Result<Variant> {
        let list = |values: Vec<Value>| values.into_iter().map(|value| self.reply(value)).collect::<Result<Vec<_>>>();
        Ok(match value {
            Value::Nil => Variant::Null,
            Value::Int(value) => integer(value),
            Value::BulkString(data) => self.decode(data)?,
            Value::SimpleString(text) | Value::VerbatimString { text, .. } => Variant::String(text),
            Value::Okay => Variant::from("OK"),
            Value::Double(value) => Variant::from(value),
            Value::Boolean(value) => Variant::from(value),
            Value::BigNumber(value) => Variant::String(String::from_utf8(value)?),
            Value::Array(values) | Value::Set(values) => Variant::Array(list(values)?),
            Value::Map(entries) => {
                let mut object = VariantObjectMap::with_capacity(entries.len());
                for (key, value) in entries {
                    let key = match Self::Utf8.reply(key)? {
                        Variant::String(key) => key,
                        Variant::Bytes(_) => return Err(invalid("a key of the reply is not a UTF-8 text")),
                        key => key.to_string()?,
                    };
                    object.insert(key, self.reply(value)?);
                }
                Variant::Object(object)
            }
            Value::Attribute { data, .. } => self.reply(*data)?,
            Value::ServerError(error) => return Err(invalid(format!("{error:?}"))),
            other => return Err(invalid(format!("unknown reply of Redis: {other:?}"))),
        })
    }
}

#[flow_node("redis", red_name = "redis", module = "pnex-flow-nodes-data")]
struct RedisNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    command: Vec<String>,
    params: Params,
    datatype: DataType,
    limit: Limit,
}

impl RedisNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let command: Vec<String> = text(rest, "command").split_whitespace().map(str::to_owned).collect();
        let Some(name) = command.first() else { return Err(invalid("redis: no command")) };
        if REFUSED.contains(&name.to_uppercase().as_str()) {
            return Err(PnexFlowError::NotSupported(format!("the command {name} in a redis node")).into());
        }
        Ok(Box::new(Self {
            base,
            server: config_node::<RedisServerNode>(flow, rest, "server")?,
            command,
            params: Params::parse(rest, "params")?,
            datatype: DataType::parse(rest)?,
            limit: Limit::parse(rest)?,
        }))
    }
}

impl Operate for RedisNode {
    type Conn = MultiplexedConnection;

    async fn connect(&self) -> Result<MultiplexedConnection> {
        server_of(&self.server).connect(AsyncConnectionConfig::new()).await
    }

    async fn check(&self, conn: &mut MultiplexedConnection) -> Result<()> {
        ping(conn).await
    }

    async fn operate(&self, conn: &mut MultiplexedConnection, msg: &MsgHandle, stop: &CancellationToken) -> Result<()> {
        let mut command = Cmd::new();
        // Each value is one argument with its length: it cannot become a second command.
        for word in &self.command {
            command.arg(word);
        }
        for value in self.params.read_list(self, msg).await? {
            match value {
                Variant::Bytes(data) => command.arg(data),
                Variant::String(text) => command.arg(text),
                Variant::Number(number) => command.arg(number.to_string()),
                Variant::Bool(value) => command.arg(value.to_string()),
                Variant::Object(_) | Variant::Array(_) => command.arg(serde_json::to_vec(&value)?),
                _ => return Err(invalid("a parameter is null, or has a type that Redis does not have")),
            };
        }
        let reply: Value = self.limit.wait(command.query_async(conn)).await?;
        send_payload(self, msg, self.datatype.reply(reply)?, stop).await
    }
}

#[async_trait]
impl FlowNodeBehavior for RedisNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        operate_forever(self.as_ref(), &stop).await;
    }
}

#[flow_node("redis in", red_name = "redis", module = "pnex-flow-nodes-data")]
struct RedisInNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    channels: Vec<String>,
    pattern: bool,
    datatype: DataType,
}

impl RedisInNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let channels = list(&text(rest, "topic"));
        if channels.is_empty() {
            return Err(invalid("redis in: no channel"));
        }
        Ok(Box::new(Self {
            base,
            server: config_node::<RedisServerNode>(flow, rest, "server")?,
            channels,
            pattern: choice(rest, "mode", &["channel", "pattern"])? == "pattern",
            datatype: DataType::parse(rest)?,
        }))
    }

    async fn consume(&self, stop: &CancellationToken) -> Result<()> {
        let (sender, mut messages) = mpsc::channel::<PushInfo>(SUBSCRIPTION_CAPACITY);
        let dropped = AtomicU64::new(0);
        let name = self.name().to_owned();
        // The client calls this for each message and must not wait: a full queue drops the message.
        let push = move |info: PushInfo| {
            if let Err(mpsc::error::TrySendError::Full(_)) = sender.try_send(info) {
                let count = dropped.fetch_add(1, Ordering::Relaxed) + 1;
                if count == 1 || count.is_multiple_of(1000) {
                    log::error!("[redis in:{name}] the flow is too slow: {count} messages dropped");
                }
            }
            Ok::<_, redis::aio::SendError>(())
        };
        let open = async {
            let options = AsyncConnectionConfig::new().set_push_sender(push);
            let mut conn = server_of(&self.server).connect(options).await?;
            if self.pattern {
                conn.psubscribe(&self.channels).await?;
            } else {
                conn.subscribe(&self.channels).await?;
            }
            Ok::<_, anyhow::Error>(conn)
        };
        let mut conn = tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            conn = tokio::time::timeout(CONNECT_TIMEOUT, open) => {
                conn.map_err(|_| invalid("no connection to the server"))??
            }
        };
        show(self, Link::Connected, stop).await;
        loop {
            let info = tokio::select! {
                _ = stop.cancelled() => return Ok(()),
                info = messages.recv() => info,
                _ = tokio::time::sleep(PING_INTERVAL) => {
                    tokio::time::timeout(CONNECT_TIMEOUT, ping(&mut conn))
                        .await
                        .map_err(|_| invalid("no answer of the server"))??;
                    continue;
                }
            };
            let Some(PushInfo { kind, data, .. }) = info else { return Err(invalid("the subscription ended")) };
            // `message` has the channel and the data. `pmessage` has the pattern before them.
            let mut data = data.into_iter();
            match kind {
                PushKind::Disconnection => return Err(invalid("the connection to the server is lost")),
                PushKind::Message => {}
                PushKind::PMessage => drop(data.next()),
                _ => continue,
            }
            let (Some(Value::BulkString(channel)), Some(Value::BulkString(payload))) = (data.next(), data.next())
            else {
                continue;
            };
            let channel = String::from_utf8_lossy(&channel).into_owned();
            match self.datatype.decode(payload) {
                Ok(payload) => {
                    let mut msg = Msg::default();
                    msg.set("payload".to_owned(), payload);
                    msg.set("topic".to_owned(), Variant::String(channel));
                    let _ = send_one(self, Envelope { port: 0, msg: MsgHandle::new(msg) }, stop).await;
                }
                Err(error) => self.report_error_text(format!("{channel}: {error}"), stop.clone()).await,
            }
        }
    }
}

#[async_trait]
impl FlowNodeBehavior for RedisInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        consume_forever(self.as_ref(), &stop, || self.consume(&stop)).await;
    }
}
