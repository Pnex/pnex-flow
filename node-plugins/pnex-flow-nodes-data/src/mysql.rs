//! `mysql-server` and `mysql`, for MySQL and MariaDB.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};
use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{ClientIdentity, Column, Conn, Opts, OptsBuilder, Params as SqlParams, SslOpts, Value};
use pnex_flow_core::Result;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_macro::*;
use tokio_util::sync::CancellationToken;

use crate::common::*;

/// The `character set` of the columns that hold bytes and not a text.
const BINARY: u16 = 63;

#[global_node("mysql-server", red_name = "mysql", module = "pnex-flow-nodes-data")]
pub struct MysqlServerNode {
    base: BaseGlobalNodeState,
    server: Server,
    database: String,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "mysql-server",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl MysqlServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let server = Server::parse(engine.downgrade(), &config.rest, 3306)?;
        if server.user.is_none() {
            return Err(invalid("mysql-server: the user name is missing"));
        }
        let database = text(&config.rest, "database");
        Ok(Box::new(Self { base: global_state(engine, config, "mysql-server"), server, database }))
    }

    fn options(&self) -> Result<Opts> {
        let mut options = OptsBuilder::default()
            .ip_or_hostname(&self.server.host)
            .tcp_port(self.server.port)
            .user(self.server.user.as_deref())
            .pass(self.server.password.as_deref())
            .db_name(Some(&self.database).filter(|name| !name.is_empty()))
            // Without this, the client leaves TCP for the Unix socket of a local server.
            .prefer_socket(false)
            .tcp_keepalive(Some(Duration::from_secs(60)))
            // A TIMESTAMP is a moment: the session reads and writes it in UTC.
            .setup(vec!["SET time_zone = '+00:00'"]);
        if let Some(tls) = self.server.pem_tls()? {
            let insecure = tls.reject_unauthorized == Some(false);
            let mut ssl = SslOpts::default()
                .with_danger_accept_invalid_certs(insecure)
                .with_danger_skip_domain_validation(insecure)
                .with_danger_tls_hostname_override(tls.servername);
            if let Some(ca) = tls.ca {
                ssl = ssl.with_root_certs(vec![ca.into()]).with_disable_built_in_roots(true);
            }
            if let (Some(cert), Some(key)) = (tls.cert, tls.key) {
                ssl = ssl.with_client_identity(Some(ClientIdentity::new(cert.into(), key.into())));
            }
            options = options.ssl_opts(ssl);
        }
        Ok(options.into())
    }
}

#[async_trait]
impl GlobalNodeBehavior for MysqlServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }
}

#[flow_node("mysql", red_name = "mysql", module = "pnex-flow-nodes-data")]
struct MysqlNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    query: String,
    params: Params,
    output: Output,
    limit: Limit,
}

impl MysqlNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let query = text(rest, "query");
        if query.is_empty() {
            return Err(invalid("mysql: no SQL query"));
        }
        Ok(Box::new(Self {
            base,
            server: config_node::<MysqlServerNode>(flow, rest, "server")?,
            query,
            params: Params::parse(rest, "params")?,
            output: Output::parse(rest)?,
            limit: Limit::parse(rest)?,
        }))
    }

    fn options(&self) -> Result<Opts> {
        self.server.as_any().downcast_ref::<MysqlServerNode>().expect("checked by config_node").options()
    }
}

impl Operate for MysqlNode {
    type Conn = Conn;

    async fn connect(&self) -> Result<Conn> {
        Ok(Conn::new(self.options()?).await?)
    }

    async fn check(&self, conn: &mut Conn) -> Result<()> {
        Ok(conn.ping().await?)
    }

    async fn operate(&self, conn: &mut Conn, msg: &MsgHandle, stop: &CancellationToken) -> Result<()> {
        let values = self.params.read_list(self, msg).await?.iter().map(param).collect::<Result<Vec<_>>>()?;
        // The connection keeps the statement. The server refuses a text with more than one statement.
        let statement = self.limit.wait(conn.prep(self.query.as_str())).await?;
        if values.len() != statement.num_params() as usize {
            return Err(invalid(format!(
                "the query has {} parameters, the message gives {}",
                statement.num_params(),
                values.len()
            )));
        }
        unique_names(
            statement.columns().iter().map(|column| column.name_str()).collect::<Vec<_>>().iter().map(|n| &**n),
        )?;
        let values = if values.is_empty() { SqlParams::Empty } else { SqlParams::Positional(values) };
        let mut result = self.limit.wait(conn.exec_iter(&statement, values)).await?;
        let mut rows = Rows::new(self, msg, &self.output, stop);
        // A statement without a result set has no columns.
        let columns = result.columns_ref().len();
        if columns > 0 {
            while let Some(row) = self.limit.wait(result.next()).await? {
                let columns = row.columns();
                let mut object = VariantObjectMap::with_capacity(columns.len());
                for (column, value) in columns.iter().zip(row.unwrap()) {
                    object.insert(column.name_str().into_owned(), column_value(column, value)?);
                }
                rows.push(Variant::Object(object)).await?;
            }
            if !result.columns_ref().is_empty() {
                return Err(Broken("the procedure gives more than one result set".to_owned()).into());
            }
        }
        let count = if columns > 0 { rows.count() } else { result.affected_rows() };
        let mut properties = vec![("rowCount", integer(count))];
        if let Some(id) = result.last_insert_id().filter(|id| *id > 0) {
            properties.push(("insertId", integer(id)));
        }
        drop(result);
        rows.finish(properties).await
    }

    async fn cancel(&self, conn: Conn) {
        // `KILL` takes no bound parameter. The id is a number that the server gave.
        let kill = async {
            let mut other = Conn::new(self.options()?).await?;
            other.query_drop(format!("KILL {}", conn.id())).await?;
            Ok::<_, anyhow::Error>(other.disconnect().await?)
        };
        if let Err(error) = kill.await {
            log::warn!("[mysql:{}] the query was not cancelled: {error}", self.name());
        }
    }

    async fn close(&self, conn: Conn) {
        let _ = conn.disconnect().await;
    }
}

#[async_trait]
impl FlowNodeBehavior for MysqlNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        operate_forever(self.as_ref(), &stop).await;
    }
}

fn param(value: &Variant) -> Result<Value> {
    Ok(match value {
        Variant::Null => Value::NULL,
        Variant::String(value) => Value::from(value.as_str()),
        Variant::Bytes(value) => Value::Bytes(value.clone()),
        Variant::Bool(value) => Value::from(*value),
        Variant::Number(number) => match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(number), ..) => Value::Int(number),
            (_, Some(number), _) => Value::UInt(number),
            (.., number) => Value::Double(number.unwrap_or_default()),
        },
        Variant::Date(value) => {
            let date = DateTime::<Utc>::from(*value);
            let year = u16::try_from(date.year()).map_err(|_| invalid("a date is out of range"))?;
            Value::Date(
                year,
                date.month() as u8,
                date.day() as u8,
                date.hour() as u8,
                date.minute() as u8,
                date.second() as u8,
                date.timestamp_subsec_micros(),
            )
        }
        Variant::Object(_) | Variant::Array(_) => Value::Bytes(serde_json::to_vec(value)?),
        _ => return Err(invalid("this type of value cannot be a parameter")),
    })
}

fn column_value(column: &Column, value: Value) -> Result<Variant> {
    use ColumnType::*;
    let kind = column.column_type();
    Ok(match value {
        Value::NULL => Variant::Null,
        Value::Int(value) => integer(value),
        Value::UInt(value) => integer(value),
        // Through the text: `0.1` must not become `0.10000000149011612`.
        Value::Float(value) => Variant::from(value.to_string().parse::<f64>()?),
        Value::Double(value) => Variant::from(value),
        Value::Bytes(value) => match kind {
            MYSQL_TYPE_JSON => Variant::from_json_str(std::str::from_utf8(&value)?)?,
            MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY => Variant::Bytes(value),
            MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => Variant::String(String::from_utf8(value)?),
            _ if column.character_set() == BINARY && column.flags().contains(ColumnFlags::BINARY_FLAG) => {
                Variant::Bytes(value)
            }
            _ => Variant::String(String::from_utf8(value)?),
        },
        Value::Date(year, month, day, hour, minute, second, micros) => {
            let moment = NaiveDate::from_ymd_opt(year.into(), month.into(), day.into())
                .and_then(|date| date.and_hms_micro_opt(hour.into(), minute.into(), second.into(), micros));
            match (kind, moment) {
                (MYSQL_TYPE_TIMESTAMP, Some(moment)) => Variant::Date(moment.and_utc().into()),
                // MySQL has dates that do not exist, for example `0000-00-00`: they stay as they are.
                (MYSQL_TYPE_DATE, _) => Variant::String(format!("{year:04}-{month:02}-{day:02}")),
                _ => {
                    let date = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
                    Variant::String(date + &fraction(micros))
                }
            }
        }
        Value::Time(negative, days, hours, minutes, seconds, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = u32::from(hours) + days * 24;
            Variant::String(format!("{sign}{hours:02}:{minutes:02}:{seconds:02}{}", fraction(micros)))
        }
    })
}

fn fraction(micros: u32) -> String {
    if micros == 0 { String::new() } else { format!(".{micros:06}") }
}
