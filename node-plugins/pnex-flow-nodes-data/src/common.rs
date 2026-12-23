//! What the nodes of this plug-in share: the address and the TLS options of a server, the parameters of
//! an operation, the rows that it gives, and the loop of an operation node.

use std::fmt;
use std::future::{Future, IntoFuture};
use std::time::Duration;

use pnex_flow_core::runtime::engine::WeakEngine;
use pnex_flow_core::runtime::eval::evaluate_raw_node_property;
use pnex_flow_core::runtime::nodes::network_nodes::TlsOptions;
pub use pnex_flow_core::runtime::nodes::plugin_support::*;
use pnex_flow_core::runtime::{model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The longest time to open a connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a stopped node waits for its operation. Less than `node_close_timeout`.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a node takes to close its connection, or to cancel an operation on the server.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
/// The largest integer that a JavaScript number holds exactly.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

pub fn invalid(text: impl AsRef<str>) -> anyhow::Error {
    PnexFlowError::invalid_operation(text.as_ref())
}

/// The operation did not end: the state of the connection is not known, so the node opens a new one.
#[derive(Debug)]
pub struct Broken(pub String);

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Broken {}

/// The address of a server, its `tls-config` node and its login.
pub struct Server {
    engine: WeakEngine,
    pub host: String,
    pub port: u16,
    tls: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
}

impl Server {
    pub fn parse(engine: WeakEngine, rest: &Value, default_port: u16) -> Result<Self> {
        let host = text(rest, "host");
        if host.is_empty() {
            return Err(invalid("no server address"));
        }
        Ok(Self {
            engine,
            host,
            port: port(&text(rest, "port"), default_port)?,
            tls: (rest.get("usetls").and_then(Value::as_bool) == Some(true)).then(|| text(rest, "tls")),
            user: credential(rest, "user"),
            password: credential(rest, "password"),
        })
    }

    /// `None`: the connection does not use TLS.
    pub fn tls(&self) -> Result<Option<TlsOptions>> {
        self.tls.as_deref().map(|id| find_tls(&self.engine, id)).transpose()
    }

    /// The TLS options for a client that takes PEM data and not a rustls configuration.
    pub fn pem_tls(&self) -> Result<Option<TlsOptions>> {
        let tls = self.tls()?;
        if tls.as_ref().is_some_and(|tls| tls.pfx.is_some() || tls.passphrase.is_some() || tls.alpn_protocol.is_some())
        {
            return Err(PnexFlowError::NotSupported(
                "a PKCS#12 file, an encrypted key or an ALPN protocol for this server".to_owned(),
            )
            .into());
        }
        Ok(tls)
    }
}

pub fn port(value: &str, default: u16) -> Result<u16> {
    match value {
        "" => Ok(default),
        value => value.parse().ok().filter(|port| *port > 0).ok_or_else(|| invalid(format!("bad port '{value}'"))),
    }
}

/// A whole number of the configuration, that is at least `min`.
pub fn number(config: &Value, key: &str, default: u64, min: u64) -> Result<u64> {
    match text(config, key).as_str() {
        "" => Ok(default),
        value => {
            value.parse().ok().filter(|n| *n >= min).ok_or_else(|| invalid(format!("{key} '{value}' is not valid")))
        }
    }
}

/// The typed property `params`: the values of an operation. They come from here only, never from a
/// change of the text of the operation.
pub struct Params {
    value: String,
    kind: RedPropertyType,
}

impl Params {
    pub fn parse(rest: &Value, default: &str) -> Result<Self> {
        let kind = match text(rest, "paramsType").as_str() {
            "" => RedPropertyType::Msg,
            kind => RedPropertyType::deserialize(Value::String(kind.to_owned()))
                .map_err(|_| PnexFlowError::NotSupported(format!("paramsType '{kind}'")))?,
        };
        let value = Some(text(rest, "params")).filter(|value| !value.is_empty()).unwrap_or(default.to_owned());
        if matches!(kind, RedPropertyType::Json) {
            serde_json::from_str::<Value>(&value).map_err(|error| invalid(format!("params: {error}")))?;
        }
        Ok(Self { value, kind })
    }

    /// A property of the message that does not exist is `null`.
    pub async fn read<N: FlowNodeBehavior>(&self, node: &N, msg: &MsgHandle) -> Result<Variant> {
        let msg = msg.read().await;
        if matches!(self.kind, RedPropertyType::Msg) {
            return Ok(msg.get_nav_stripped(&self.value).cloned().unwrap_or(Variant::Null));
        }
        let flow = node.flow();
        evaluate_raw_node_property(&self.value, self.kind, Some(node), flow.as_ref(), Some(&msg)).await
    }

    pub async fn read_list<N: FlowNodeBehavior>(&self, node: &N, msg: &MsgHandle) -> Result<Vec<Variant>> {
        match self.read(node, msg).await? {
            Variant::Null => Ok(Vec::new()),
            Variant::Array(values) => Ok(values),
            _ => Err(invalid("the parameters must be an array")),
        }
    }
}

/// The property `timeout`: the longest time that a node waits for one answer of the server.
#[derive(Clone, Copy)]
pub struct Limit(Option<Duration>);

impl Limit {
    pub fn parse(rest: &Value) -> Result<Self> {
        let seconds = number(rest, "timeout", 30, 0)?;
        Ok(Self((seconds > 0).then(|| Duration::from_secs(seconds))))
    }

    pub async fn wait<T, E>(self, answer: impl IntoFuture<Output = Result<T, E>>) -> Result<T>
    where
        E: Into<anyhow::Error>,
    {
        match self.0 {
            None => answer.await.map_err(Into::into),
            Some(limit) => tokio::time::timeout(limit, answer.into_future())
                .await
                .map_err(|_| Broken(format!("no answer of the server in {} s", limit.as_secs())))?
                .map_err(Into::into),
        }
    }

    pub fn duration(self) -> Option<Duration> {
        self.0
    }
}

/// An integer that a JavaScript number does not hold exactly is a text.
pub fn integer<T: TryInto<i64> + Copy + ToString>(value: T) -> Variant {
    match value.try_into() {
        Ok(number) if number.unsigned_abs() <= MAX_SAFE_INTEGER => Variant::from(number),
        _ => Variant::String(value.to_string()),
    }
}

/// How a node gives the rows: one message, or one message for each group of rows.
pub struct Output {
    batch: bool,
    rows: usize,
}

impl Output {
    pub fn parse(rest: &Value) -> Result<Self> {
        let batch = choice(rest, "output", &["all", "batch"])? == "batch";
        Ok(Self { batch, rows: number(rest, "rows", if batch { 1000 } else { 10_000 }, 1)? as usize })
    }
}

/// The rows of one operation. At most `rows` of them are in memory.
pub struct Rows<'a, N: FlowNodeBehavior> {
    node: &'a N,
    msg: &'a MsgHandle,
    output: &'a Output,
    stop: &'a CancellationToken,
    rows: Vec<Variant>,
    id: ElementId,
    sent: usize,
    count: u64,
}

impl<'a, N: FlowNodeBehavior> Rows<'a, N> {
    pub fn new(node: &'a N, msg: &'a MsgHandle, output: &'a Output, stop: &'a CancellationToken) -> Self {
        Self { node, msg, output, stop, rows: Vec::new(), id: Msg::generate_id(), sent: 0, count: 0 }
    }

    pub async fn push(&mut self, row: Variant) -> Result<()> {
        if self.rows.len() == self.output.rows {
            if !self.output.batch {
                return Err(Broken(format!("the result has more than {} rows", self.output.rows)).into());
            }
            self.send(false, Vec::new()).await?;
        }
        self.rows.push(row);
        self.count += 1;
        Ok(())
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// Send the last message, with `properties` next to its payload.
    pub async fn finish(mut self, properties: Vec<(&str, Variant)>) -> Result<()> {
        self.send(true, properties).await
    }

    async fn send(&mut self, last: bool, properties: Vec<(&str, Variant)>) -> Result<()> {
        let rows = std::mem::take(&mut self.rows);
        let mut msg = self.msg.read().await.clone();
        if self.output.batch {
            let mut parts = VariantObjectMap::from([
                ("id".to_owned(), Variant::String(self.id.to_string())),
                ("type".to_owned(), Variant::from("array")),
                ("len".to_owned(), Variant::from(self.output.rows as u64)),
                ("index".to_owned(), Variant::from(self.sent as u64)),
            ]);
            self.sent += 1;
            if last {
                parts.insert("count".to_owned(), Variant::from(self.sent as u64));
            }
            if let Some(outer) = msg.remove("parts") {
                parts.insert("parts".to_owned(), outer);
            }
            msg.set("parts".to_owned(), Variant::Object(parts));
        }
        msg.set("payload".to_owned(), Variant::Array(rows));
        for (name, value) in properties {
            msg.set(name.to_owned(), value);
        }
        send_one(self.node, Envelope { port: 0, msg: MsgHandle::new(msg) }, self.stop).await
    }
}

/// Send one message: `msg` with a new payload.
pub async fn send_payload<N: FlowNodeBehavior>(
    node: &N,
    msg: &MsgHandle,
    payload: Variant,
    stop: &CancellationToken,
) -> Result<()> {
    let mut msg = msg.read().await.clone();
    msg.set("payload".to_owned(), payload);
    send_one(node, Envelope { port: 0, msg: MsgHandle::new(msg) }, stop).await
}

/// Two columns with one name would give one property: the first value would be lost.
pub fn unique_names<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for name in names {
        if !seen.insert(name) {
            return Err(invalid(format!("two columns have the name '{name}': rename one with AS")));
        }
    }
    Ok(())
}

/// A node that does one operation for each message, on a connection of its own.
pub trait Operate: FlowNodeBehavior + Sized {
    type Conn: Send;
    /// How often the node checks a connection that it does not use.
    const IDLE_CHECK: Duration = Duration::from_secs(10);

    fn connect(&self) -> impl Future<Output = Result<Self::Conn>> + Send;
    fn check(&self, conn: &mut Self::Conn) -> impl Future<Output = Result<()>> + Send;
    /// Do the operation and send its result.
    fn operate(
        &self,
        conn: &mut Self::Conn,
        msg: &MsgHandle,
        stop: &CancellationToken,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Stop an operation that did not end, on the server too.
    fn cancel(&self, conn: Self::Conn) -> impl Future<Output = ()> + Send {
        drop(conn);
        std::future::ready(())
    }
    fn close(&self, conn: Self::Conn) -> impl Future<Output = ()> + Send {
        drop(conn);
        std::future::ready(())
    }
}

async fn within<T>(limit: Duration, what: &str, action: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(limit, action)
        .await
        .unwrap_or_else(|_| Err(invalid(format!("{what} in {} s", limit.as_secs()))))
}

struct Session<'a, N: Operate> {
    node: &'a N,
    stop: &'a CancellationToken,
    conn: Option<N::Conn>,
    used: Instant,
    /// The last operation failed: the reason can be the connection.
    suspect: bool,
    link: Link,
    reported: String,
}

impl<N: Operate> Session<'_, N> {
    async fn show(&mut self, link: Link) {
        if self.link != link {
            self.link = link;
            show(self.node, link, self.stop).await;
        }
    }

    /// Check the connection if it was idle for `idle`, and open one if there is none.
    async fn ready(&mut self, idle: Duration) -> Result<()> {
        if let Some(conn) = &mut self.conn
            && (self.suspect || self.used.elapsed() >= idle)
        {
            match within(CONNECT_TIMEOUT, "no answer of the server", self.node.check(conn)).await {
                Ok(()) => self.used = Instant::now(),
                Err(error) => {
                    log::warn!("[{}:{}] {error}", self.node.type_str(), self.node.name());
                    self.conn = None;
                }
            }
        }
        self.suspect = false;
        if self.conn.is_none() {
            match within(CONNECT_TIMEOUT, "no connection to the server", self.node.connect()).await {
                Ok(conn) => {
                    self.conn = Some(conn);
                    self.used = Instant::now();
                    self.reported.clear();
                }
                Err(error) => {
                    self.show(Link::Disconnected).await;
                    return Err(error);
                }
            }
        }
        self.show(Link::Connected).await;
        Ok(())
    }

    /// Between two messages: a failure has no message, so the node reports it one time.
    async fn idle(&mut self) {
        let stop = self.stop;
        let result = tokio::select! {
            result = self.ready(N::IDLE_CHECK) => result,
            _ = stop.cancelled() => return,
        };
        if let Err(error) = result {
            let error = error.to_string();
            if error != self.reported {
                self.node.report_error_text(error.clone(), stop.clone()).await;
                self.reported = error;
            }
        }
    }

    async fn handle(&mut self, msg: MsgHandle) {
        let stop = self.stop;
        let node = self.node;
        let operation = async {
            // A connection that was just in use is not checked again: a check costs one round trip.
            self.ready(N::IDLE_CHECK / 10).await?;
            let conn = self.conn.as_mut().expect("ready gives a connection");
            let result = node.operate(conn, &msg, stop).await;
            self.used = Instant::now();
            result
        };
        let result = tokio::select! {
            result = operation => result,
            _ = async { stop.cancelled().await; tokio::time::sleep(DRAIN_TIMEOUT).await } => {
                Err(Broken("the node stopped before the end of the operation".to_owned()).into())
            }
        };
        if let Err(error) = &result {
            if error.is::<Broken>()
                && let Some(conn) = self.conn.take()
            {
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, node.cancel(conn)).await;
            }
            self.suspect = true;
        }
        finish_uow(node, msg, result, stop.child_token()).await;
        if self.suspect {
            // The status must tell a lost connection now, not at the next message.
            tokio::select! {
                _ = self.ready(N::IDLE_CHECK) => {}
                _ = stop.cancelled() => {}
            }
        }
    }
}

/// The loop of an operation node. An operation that failed is never sent again: the server can have
/// done it.
pub async fn operate_forever<N: Operate>(node: &N, stop: &CancellationToken) {
    show(node, Link::Connecting, stop).await;
    let mut session = Session {
        node,
        stop,
        conn: None,
        used: Instant::now(),
        suspect: false,
        link: Link::Connecting,
        reported: String::new(),
    };
    session.idle().await;
    while !stop.is_cancelled() {
        // `recv` lives across the checks: a message that is on its way in must not get lost.
        let mut recv = std::pin::pin!(recv_one(node, stop));
        let msg = loop {
            let pause = if session.conn.is_some() { N::IDLE_CHECK } else { RETRY_DELAY };
            tokio::select! {
                msg = &mut recv => break msg,
                _ = tokio::time::sleep(pause) => session.idle().await,
            }
        };
        match msg {
            Ok(msg) => session.handle(msg).await,
            Err(error) if !stop.is_cancelled() => log::warn!("[{}:{}] {error}", node.type_str(), node.name()),
            Err(_) => break,
        }
    }
    if let Some(conn) = session.conn.take() {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, node.close(conn)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_large_integer_is_a_text() {
        assert_eq!(integer(9_007_199_254_740_991_i64), Variant::from(9_007_199_254_740_991_i64));
        assert_eq!(integer(-9_007_199_254_740_992_i64), Variant::from("-9007199254740992"));
        assert_eq!(integer(u64::MAX), Variant::from("18446744073709551615"));
    }

    #[test]
    fn a_bad_property_is_an_error() {
        assert!(port("0", 1).is_err() && port("70000", 1).is_err() && port("a", 1).is_err());
        assert_eq!(port("", 5432).unwrap(), 5432);
        assert!(Output::parse(&json!({"rows": 0})).is_err());
        assert!(Output::parse(&json!({"output": "stream"})).is_err());
        assert!(Limit::parse(&json!({"timeout": "-1"})).is_err());
        assert!(Params::parse(&json!({"params": "[1", "paramsType": "json"}), "").is_err());
        assert!(Params::parse(&json!({"params": "x", "paramsType": "sql"}), "").is_err());
    }
}
