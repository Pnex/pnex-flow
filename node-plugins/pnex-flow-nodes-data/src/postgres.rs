//! `postgres-server` and `postgres`.

use std::error::Error as StdError;
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::{BufMut, BytesMut};
use chrono::{DateTime, NaiveDate, NaiveTime, TimeDelta, Utc};
use futures_util::StreamExt;
use pnex_flow_core::Result;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::nodes::network_nodes::tls_client_config;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use tokio::task::JoinHandle;
use tokio_postgres::config::SslMode;
use tokio_postgres::tls::{MakeTlsConnect, NoTls};
use tokio_postgres::types::{Format, FromSql, IsNull, Kind, ToSql, Type, to_sql_checked};
use tokio_postgres::{Client, Config, Row, Socket, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;
use tokio_util::sync::CancellationToken;

use crate::common::*;

type BoxError = Box<dyn StdError + Sync + Send>;

#[global_node("postgres-server", red_name = "postgres", module = "pnex-flow-nodes-data")]
pub struct PostgresServerNode {
    base: BaseGlobalNodeState,
    server: Server,
    database: String,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "postgres-server",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl PostgresServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let server = Server::parse(engine.downgrade(), &config.rest, 5432)?;
        let database = text(&config.rest, "database");
        if server.user.is_none() || database.is_empty() {
            return Err(invalid("postgres-server: the user name or the database is missing"));
        }
        Ok(Box::new(Self { base: global_state(engine, config, "postgres-server"), server, database }))
    }

    async fn connect(&self) -> Result<Connection> {
        let mut config = Config::new();
        config
            .application_name("pnex-flow")
            .host(&self.server.host)
            .port(self.server.port)
            .dbname(&self.database)
            .user(self.server.user.as_deref().unwrap_or_default())
            .keepalives_idle(Duration::from_secs(60));
        if let Some(password) = &self.server.password {
            config.password(password);
        }
        let tls = match self.server.tls()? {
            Some(options) => {
                config.ssl_mode(SslMode::Require);
                Some(Tls {
                    connect: MakeRustlsConnect::new((*tls_client_config(&options)?).clone()),
                    servername: options.servername,
                })
            }
            None => {
                config.ssl_mode(SslMode::Disable);
                None
            }
        };
        let (client, task) = match &tls {
            Some(tls) => {
                let (client, connection) = config.connect(tls.clone()).await.map_err(readable)?;
                (client, tokio::spawn(async move { drop(connection.await) }))
            }
            None => {
                let (client, connection) = config.connect(NoTls).await.map_err(readable)?;
                (client, tokio::spawn(async move { drop(connection.await) }))
            }
        };
        Ok(Connection { client, task, tls, statement: None })
    }
}

#[async_trait]
impl GlobalNodeBehavior for PostgresServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

/// The `servername` of the `tls-config` node replaces the host name.
#[derive(Clone)]
struct Tls {
    connect: MakeRustlsConnect,
    servername: Option<String>,
}

impl MakeTlsConnect<Socket> for Tls {
    type Stream = <MakeRustlsConnect as MakeTlsConnect<Socket>>::Stream;
    type TlsConnect = <MakeRustlsConnect as MakeTlsConnect<Socket>>::TlsConnect;
    type Error = <MakeRustlsConnect as MakeTlsConnect<Socket>>::Error;

    fn make_tls_connect(&mut self, host: &str) -> std::result::Result<Self::TlsConnect, Self::Error> {
        let host = self.servername.as_deref().unwrap_or(host);
        <MakeRustlsConnect as MakeTlsConnect<Socket>>::make_tls_connect(&mut self.connect, host)
    }
}

/// `tokio_postgres` prints only `db error`: add what the server says.
fn readable(error: tokio_postgres::Error) -> anyhow::Error {
    if let Some(db) = error.as_db_error() {
        let mut text = format!("{} (SQLSTATE {})", db.message(), db.code().code());
        for more in [db.detail(), db.hint()].into_iter().flatten() {
            let _ = write!(text, ": {more}");
        }
        return invalid(text);
    }
    match error.source() {
        Some(source) => invalid(format!("{error}: {source}")),
        None => error.into(),
    }
}

struct Connection {
    client: Client,
    task: JoinHandle<()>,
    tls: Option<Tls>,
    statement: Option<Statement>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[flow_node("postgres", red_name = "postgres", module = "pnex-flow-nodes-data")]
struct PostgresNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    query: String,
    params: Params,
    output: Output,
    limit: Limit,
}

impl PostgresNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let query = text(rest, "query");
        if query.is_empty() {
            return Err(invalid("postgres: no SQL query"));
        }
        Ok(Box::new(Self {
            base,
            server: config_node::<PostgresServerNode>(flow, rest, "server")?,
            query,
            params: Params::parse(rest, "params")?,
            output: Output::parse(rest)?,
            limit: Limit::parse(rest)?,
        }))
    }

    /// The statement of this connection. The server refuses a text with more than one statement.
    async fn prepare(&self, conn: &mut Connection) -> Result<Statement> {
        if let Some(statement) = &conn.statement {
            return Ok(statement.clone());
        }
        let prepare = async { conn.client.prepare(&self.query).await.map_err(readable) };
        let statement = self.limit.wait(prepare).await?;
        // Before the server runs it: a result that the node cannot give must not change the data.
        unique_names(statement.columns().iter().map(|column| column.name()))?;
        for column in statement.columns() {
            if !is_readable(column.type_()) {
                return Err(invalid(format!(
                    "the column '{}' has the type {}: use a cast, for example {}::text",
                    column.name(),
                    column.type_(),
                    column.name()
                )));
            }
        }
        Ok(conn.statement.insert(statement).clone())
    }

    async fn query(&self, conn: &mut Connection, msg: &MsgHandle, stop: &CancellationToken) -> Result<()> {
        let values = self.params.read_list(self, msg).await?;
        let statement = self.prepare(conn).await?;
        if values.len() != statement.params().len() {
            return Err(invalid(format!(
                "the query has {} parameters, the message gives {}",
                statement.params().len(),
                values.len()
            )));
        }
        let run = async { conn.client.query_raw(&statement, values.iter().map(Param)).await.map_err(readable) };
        let mut stream = std::pin::pin!(self.limit.wait(run).await?);
        let mut rows = Rows::new(self, msg, &self.output, stop);
        let next = async |stream: &mut std::pin::Pin<&mut tokio_postgres::RowStream>| {
            self.limit.wait(async { stream.next().await.transpose().map_err(readable) }).await
        };
        while let Some(row) = next(&mut stream).await? {
            rows.push(object(&row)?).await?;
        }
        let count = stream.rows_affected().unwrap_or(rows.count());
        rows.finish(vec![("rowCount", integer(count))]).await
    }
}

impl Operate for PostgresNode {
    type Conn = Connection;

    async fn connect(&self) -> Result<Connection> {
        self.server.as_any().downcast_ref::<PostgresServerNode>().expect("checked by config_node").connect().await
    }

    async fn check(&self, conn: &mut Connection) -> Result<()> {
        conn.client.check_connection().await.map_err(readable)
    }

    async fn operate(&self, conn: &mut Connection, msg: &MsgHandle, stop: &CancellationToken) -> Result<()> {
        let result = self.query(conn, msg, stop).await;
        if result.is_err() {
            // The tables can be different now: prepare the statement again.
            conn.statement = None;
        }
        result
    }

    async fn cancel(&self, conn: Connection) {
        let token = conn.client.cancel_token();
        let result = match conn.tls.clone() {
            Some(tls) => token.cancel_query(tls).await,
            None => token.cancel_query(NoTls).await,
        };
        if let Err(error) = result {
            log::warn!("[postgres:{}] the query was not cancelled: {error}", self.name());
        }
    }

    async fn close(&self, mut conn: Connection) {
        // The task sends `Terminate` when its client is gone, then it ends.
        let task = std::mem::replace(&mut conn.task, tokio::spawn(std::future::ready(())));
        drop(conn);
        let _ = task.await;
    }
}

#[async_trait]
impl FlowNodeBehavior for PostgresNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        operate_forever(self.as_ref(), &stop).await;
    }
}

/// A bound parameter. It goes as text, and the server reads it with the type that it expects: that
/// covers all the types, also `numeric`, `uuid` and the types of an extension.
#[derive(Debug)]
struct Param<'a>(&'a Variant);

impl ToSql for Param<'_> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> std::result::Result<IsNull, BoxError> {
        match self.0 {
            Variant::Null => return Ok(IsNull::Yes),
            Variant::Bytes(data) if *ty == Type::BYTEA => out.put_slice(data),
            Variant::Array(items) if matches!(ty.kind(), Kind::Array(_)) => {
                out.put_slice(array_text(items)?.as_bytes())
            }
            value => out.put_slice(param_text(value)?.as_bytes()),
        }
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, ty: &Type) -> Format {
        if matches!(self.0, Variant::Bytes(_)) && *ty == Type::BYTEA { Format::Binary } else { Format::Text }
    }

    to_sql_checked!();
}

fn param_text(value: &Variant) -> std::result::Result<String, BoxError> {
    Ok(match value {
        Variant::String(value) => value.clone(),
        Variant::Number(value) => value.to_string(),
        Variant::NonFinite(value) if value.is_nan() => "NaN".to_owned(),
        Variant::NonFinite(value) => if *value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned(),
        Variant::Bool(value) => value.to_string(),
        Variant::Date(value) => DateTime::<Utc>::from(*value).to_rfc3339(),
        Variant::Object(_) | Variant::Array(_) => serde_json::to_string(value)?,
        Variant::Bytes(_) => return Err("a Buffer goes only to a bytea parameter".into()),
        _ => return Err("this type of value cannot be a parameter".into()),
    })
}

/// The text of a PostgreSQL array. Each element is between quotes, so it cannot end the array.
fn array_text(items: &[Variant]) -> std::result::Result<String, BoxError> {
    let mut text = String::from("{");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        match item {
            Variant::Null => text.push_str("NULL"),
            Variant::Array(items) => text.push_str(&array_text(items)?),
            item => {
                let item = param_text(item)?.replace('\\', "\\\\").replace('"', "\\\"");
                let _ = write!(text, "\"{item}\"");
            }
        }
    }
    text.push('}');
    Ok(text)
}

fn object(row: &Row) -> Result<Variant> {
    let mut object = VariantObjectMap::with_capacity(row.len());
    for (i, column) in row.columns().iter().enumerate() {
        let value: Column = row.try_get(i).map_err(readable)?;
        object.insert(column.name().to_owned(), value.0);
    }
    Ok(Variant::Object(object))
}

fn is_readable(ty: &Type) -> bool {
    match ty.kind() {
        Kind::Array(item) => is_readable(item),
        Kind::Domain(base) => is_readable(base),
        Kind::Enum(_) => true,
        _ => is_text(ty) || READABLE.contains(ty),
    }
}

fn is_text(ty: &Type) -> bool {
    <&str as FromSql>::accepts(ty)
}

const READABLE: &[Type] = &[
    Type::BOOL,
    Type::INT2,
    Type::INT4,
    Type::INT8,
    Type::OID,
    Type::FLOAT4,
    Type::FLOAT8,
    Type::NUMERIC,
    Type::JSON,
    Type::JSONB,
    Type::BYTEA,
    Type::UUID,
    Type::DATE,
    Type::TIME,
    Type::TIMESTAMP,
    Type::TIMESTAMPTZ,
    Type::VOID,
];

/// The value of a column.
struct Column(Variant);

impl<'a> FromSql<'a> for Column {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> std::result::Result<Self, BoxError> {
        if let Kind::Domain(base) = ty.kind() {
            return Self::from_sql(base, raw);
        }
        if let Kind::Array(_) = ty.kind() {
            return array(ty, raw).map(Self);
        }
        Ok(Self(match *ty {
            Type::BOOL => Variant::from(bool::from_sql(ty, raw)?),
            Type::INT2 => integer(i16::from_sql(ty, raw)?),
            Type::INT4 => integer(i32::from_sql(ty, raw)?),
            Type::INT8 => integer(i64::from_sql(ty, raw)?),
            Type::OID => integer(u32::from_sql(ty, raw)?),
            // Through the text: `0.1` must not become `0.10000000149011612`.
            Type::FLOAT4 => Variant::from(f32::from_sql(ty, raw)?.to_string().parse::<f64>()?),
            Type::FLOAT8 => Variant::from(f64::from_sql(ty, raw)?),
            Type::NUMERIC => Variant::String(numeric(raw)?),
            Type::JSON => Variant::from_json_str(std::str::from_utf8(raw)?)?,
            Type::JSONB => match raw.split_first() {
                Some((1, raw)) => Variant::from_json_str(std::str::from_utf8(raw)?)?,
                _ => return Err("unknown version of jsonb".into()),
            },
            Type::BYTEA => Variant::Bytes(raw.to_vec()),
            Type::UUID => Variant::String(uuid::Uuid::from_slice(raw)?.to_string()),
            Type::DATE => match i32::from_be_bytes(raw.try_into()?) {
                i32::MAX => Variant::from("infinity"),
                i32::MIN => Variant::from("-infinity"),
                days => Variant::String(epoch_day(days)?.to_string()),
            },
            Type::TIME => {
                let micros = i64::from_be_bytes(raw.try_into()?);
                let midnight = NaiveTime::MIN.overflowing_add_signed(TimeDelta::microseconds(micros));
                // PostgreSQL has the time `24:00:00`.
                Variant::String(if midnight.1 > 0 { "24:00:00".to_owned() } else { midnight.0.to_string() })
            }
            Type::TIMESTAMP | Type::TIMESTAMPTZ => match i64::from_be_bytes(raw.try_into()?) {
                i64::MAX => Variant::from("infinity"),
                i64::MIN => Variant::from("-infinity"),
                micros => {
                    let date = epoch_day(0)?.and_time(NaiveTime::MIN);
                    let date = date
                        .checked_add_signed(TimeDelta::microseconds(micros))
                        .ok_or("this date is out of range: use a cast to text")?;
                    if *ty == Type::TIMESTAMPTZ {
                        Variant::Date(date.and_utc().into())
                    } else {
                        Variant::String(date.format("%Y-%m-%dT%H:%M:%S%.f").to_string())
                    }
                }
            },
            Type::VOID => Variant::Null,
            _ => Variant::String(std::str::from_utf8(raw)?.to_owned()),
        }))
    }

    fn from_sql_null(_: &Type) -> std::result::Result<Self, BoxError> {
        Ok(Self(Variant::Null))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

/// The dates of PostgreSQL start on 2000-01-01.
fn epoch_day(days: i32) -> std::result::Result<NaiveDate, BoxError> {
    NaiveDate::from_ymd_opt(2000, 1, 1)
        .and_then(|day| day.checked_add_signed(TimeDelta::days(days.into())))
        .ok_or_else(|| "this date is out of range: use a cast to text".into())
}

/// Take `N` bytes from `raw`.
fn take<const N: usize>(raw: &mut &[u8]) -> std::result::Result<[u8; N], BoxError> {
    let (head, rest) = raw.split_first_chunk().ok_or("the value is too short")?;
    *raw = rest;
    Ok(*head)
}

/// An array: the number of dimensions, a flag, the element type, the size of each dimension with its
/// lower bound, then each element with its length.
fn array(ty: &Type, mut raw: &[u8]) -> std::result::Result<Variant, BoxError> {
    fn level(item: &Type, sizes: &[usize], raw: &mut &[u8]) -> std::result::Result<Variant, BoxError> {
        let Some((size, sizes)) = sizes.split_first() else {
            let length = i32::from_be_bytes(take(raw)?);
            if length < 0 {
                return Ok(Variant::Null);
            }
            let (value, rest) = raw.split_at_checked(length as usize).ok_or("the value is too short")?;
            *raw = rest;
            return Ok(Column::from_sql(item, value)?.0);
        };
        (0..*size).map(|_| level(item, sizes, raw)).collect::<std::result::Result<Vec<_>, _>>().map(Variant::Array)
    }
    let Kind::Array(item) = ty.kind() else { return Err("not an array".into()) };
    let dimensions = i32::from_be_bytes(take(&mut raw)?);
    take::<8>(&mut raw)?;
    let mut sizes = Vec::new();
    for _ in 0..dimensions {
        sizes.push(i32::from_be_bytes(take(&mut raw)?).try_into()?);
        take::<4>(&mut raw)?;
    }
    if sizes.is_empty() {
        return Ok(Variant::empty_array());
    }
    level(item, &sizes, &mut raw)
}

/// The exact text of a `numeric`: groups of four digits, the weight of the first group, the sign and
/// the number of digits after the point.
fn numeric(mut raw: &[u8]) -> std::result::Result<String, BoxError> {
    let groups = i16::from_be_bytes(take(&mut raw)?);
    let weight = i16::from_be_bytes(take(&mut raw)?);
    let sign = u16::from_be_bytes(take(&mut raw)?);
    let scale = u16::from_be_bytes(take(&mut raw)?) as usize;
    let mut text = match sign {
        0x0000 => String::new(),
        0x4000 => "-".to_owned(),
        0xC000 => return Ok("NaN".to_owned()),
        0xD000 => return Ok("Infinity".to_owned()),
        0xF000 => return Ok("-Infinity".to_owned()),
        _ => return Err("unknown sign of a numeric".into()),
    };
    let digits = (0..groups).map(|_| Ok(i16::from_be_bytes(take(&mut raw)?))).collect::<Result<Vec<_>, BoxError>>()?;
    let group = |i: i32| usize::try_from(i).ok().and_then(|i| digits.get(i)).copied().unwrap_or(0);
    let weight = i32::from(weight);
    if weight < 0 {
        text.push('0');
    }
    for i in 0..=weight {
        let _ = if i == 0 { write!(text, "{}", group(i)) } else { write!(text, "{:04}", group(i)) };
    }
    if scale > 0 {
        let mut fraction = String::with_capacity(scale + 4);
        let mut i = weight + 1;
        while fraction.len() < scale {
            let _ = write!(fraction, "{:04}", group(i));
            i += 1;
        }
        fraction.truncate(scale);
        text.push('.');
        text.push_str(&fraction);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_element_cannot_leave_its_array() {
        let items = [Variant::from("a\"},{\"b\\"), Variant::Null, Variant::from(1), Variant::Array(vec![true.into()])];
        assert_eq!(array_text(&items).unwrap(), r#"{"a\"},{\"b\\",NULL,"1",{"true"}}"#);
    }

    #[test]
    fn a_short_value_is_an_error() {
        assert!(numeric(&[0, 2, 0, 0, 0, 0, 0, 0, 0, 1]).is_err());
        assert!(array(&Type::INT4_ARRAY, &[0, 0, 0, 1]).is_err());
    }
}
