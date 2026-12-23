//! `mongodb-server` and `mongodb`.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bson::spec::BinarySubtype;
use bson::{Binary, Bson, DateTime, Document, doc};
use mongodb::options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions};
use mongodb::{Client, Collection, Cursor};
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::common::*;

/// The operators that run JavaScript on the server.
const SCRIPTS: &[&str] = &["$where", "$function", "$accumulator"];

#[global_node("mongodb-server", red_name = "mongodb", module = "pnex-flow-nodes-data")]
pub struct MongodbServerNode {
    base: BaseGlobalNodeState,
    /// The first address, the login and the TLS options.
    server: Server,
    hosts: Vec<ServerAddress>,
    replica_set: String,
    database: String,
    auth_source: String,
    client: Mutex<Option<Client>>,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "mongodb-server",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl MongodbServerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let rest = &config.rest;
        let server = Server::parse(engine.downgrade(), rest, 27017)?;
        let database = text(rest, "database");
        if database.is_empty() {
            return Err(invalid("mongodb-server: the database is missing"));
        }
        if server.host.contains("://") {
            return Err(PnexFlowError::NotSupported(
                "a mongodb:// or mongodb+srv:// address: give the list of the servers, host:port".to_owned(),
            )
            .into());
        }
        let hosts = list(&server.host)
            .iter()
            .map(|host| {
                let mut address = ServerAddress::parse(host)?;
                if let ServerAddress::Tcp { port, .. } = &mut address {
                    port.get_or_insert(server.port);
                }
                Ok(address)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Box::new(Self {
            base: global_state(engine, config, "mongodb-server"),
            server,
            hosts,
            replica_set: text(rest, "replicaset"),
            database,
            auth_source: text(rest, "authsource"),
            client: Mutex::new(None),
        }))
    }

    /// The client, with its connection pool, that all the nodes of this server share.
    async fn client(&self) -> Result<Client> {
        let mut client = self.client.lock().await;
        if let Some(client) = client.as_ref() {
            return Ok(client.clone());
        }
        let some = |value: &String| Some(value.clone()).filter(|value| !value.is_empty());
        let credential = self.server.user.as_ref().map(|user| {
            Credential::builder()
                .username(user.clone())
                .password(self.server.password.clone())
                .source(some(&self.auth_source).unwrap_or("admin".to_owned()))
                .build()
        });
        let mut options = ClientOptions::builder()
            .hosts(self.hosts.clone())
            .app_name("pnex-flow".to_owned())
            .credential(credential)
            .repl_set_name(some(&self.replica_set))
            // One address without a replica set name: use this server, whatever its role is.
            .direct_connection((self.hosts.len() == 1 && self.replica_set.is_empty()).then_some(true))
            .connect_timeout(CONNECT_TIMEOUT)
            .server_selection_timeout(Duration::from_secs(8))
            .build();
        // The driver reads the files when it makes the client. They exist for this time only, and only
        // their owner can read them.
        let mut files = Vec::new();
        let mut file = |parts: &[Vec<u8>]| -> Result<std::path::PathBuf> {
            let mut file = tempfile::NamedTempFile::new()?;
            for part in parts {
                file.write_all(part)?;
                file.write_all(b"\n")?;
            }
            file.flush()?;
            let path = file.path().to_owned();
            files.push(file);
            Ok(path)
        };
        if let Some(tls) = self.server.pem_tls()? {
            if tls.servername.is_some() {
                return Err(
                    PnexFlowError::NotSupported("a server name in the TLS options for MongoDB".to_owned()).into()
                );
            }
            let ca = tls.ca.map(|ca| file(&[ca])).transpose()?;
            let identity = tls.cert.zip(tls.key).map(|(cert, key)| file(&[cert, key])).transpose()?;
            options.tls = Some(Tls::Enabled(
                TlsOptions::builder()
                    .ca_file_path(ca)
                    .cert_key_file_path(identity)
                    .allow_invalid_certificates((tls.reject_unauthorized == Some(false)).then_some(true))
                    .build(),
            ));
        }
        Ok(client.insert(Client::with_options(options)?).clone())
    }
}

#[async_trait]
impl GlobalNodeBehavior for MongodbServerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }

    async fn stop(&self) -> Result<()> {
        if let Some(client) = self.client.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(3), client.shutdown().immediate(true)).await;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Find,
    Aggregate,
    InsertMany,
    UpdateOne,
    UpdateMany,
    DeleteOne,
    DeleteMany,
}

impl Operation {
    fn parse(rest: &serde_json::Value) -> Result<Self> {
        let names = ["find", "aggregate", "insertMany", "updateOne", "updateMany", "deleteOne", "deleteMany"];
        Ok(match choice(rest, "operation", &names)? {
            "aggregate" => Self::Aggregate,
            "insertMany" => Self::InsertMany,
            "updateOne" => Self::UpdateOne,
            "updateMany" => Self::UpdateMany,
            "deleteOne" => Self::DeleteOne,
            "deleteMany" => Self::DeleteMany,
            _ => Self::Find,
        })
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Find => &["filter", "projection", "sort", "skip", "limit"],
            Self::Aggregate => &["pipeline"],
            Self::InsertMany => &["documents"],
            Self::UpdateOne | Self::UpdateMany => &["filter", "update", "upsert"],
            Self::DeleteOne | Self::DeleteMany => &["filter"],
        }
    }
}

/// The parameters of one operation. Each field is checked: a field that has a wrong name or type must
/// not change a filter to "all the documents".
struct Fields(Document);

impl Fields {
    fn parse(operation: Operation, params: Variant) -> Result<Self> {
        let Variant::Object(params) = params else { return Err(invalid("the parameters must be an object")) };
        let mut fields = Document::new();
        for (name, value) in params {
            if !operation.fields().contains(&name.as_str()) {
                return Err(invalid(format!("unknown parameter '{name}', use {:?}", operation.fields())));
            }
            fields.insert(name, to_bson(value)?);
        }
        Ok(Self(fields))
    }

    fn need(&mut self, name: &str) -> Result<Bson> {
        self.0.remove(name).ok_or_else(|| invalid(format!("the parameter '{name}' is missing")))
    }

    fn document(&mut self, name: &str) -> Result<Document> {
        match self.need(name)? {
            Bson::Document(document) => Ok(document),
            _ => Err(invalid(format!("the parameter '{name}' must be an object"))),
        }
    }

    fn documents(&mut self, name: &str) -> Result<Vec<Document>> {
        let error = || invalid(format!("the parameter '{name}' must be an array of objects"));
        let Bson::Array(items) = self.need(name)? else { return Err(error()) };
        items
            .into_iter()
            .map(|item| match item {
                Bson::Document(document) => Ok(document),
                _ => Err(error()),
            })
            .collect()
    }

    fn optional<T>(&mut self, name: &str, read: impl Fn(&Bson) -> Option<T>) -> Result<Option<T>> {
        self.0
            .remove(name)
            .map(|value| read(&value).ok_or_else(|| invalid(format!("the parameter '{name}' has a wrong type"))))
            .transpose()
    }
}

fn whole(value: &Bson) -> Option<i64> {
    value.as_i64().or(value.as_i32().map(i64::from)).filter(|value| *value >= 0)
}

#[flow_node("mongodb", red_name = "mongodb", module = "pnex-flow-nodes-data")]
struct MongodbNode {
    base: BaseFlowNodeState,
    server: Arc<dyn GlobalNodeBehavior>,
    collection: String,
    operation: Operation,
    params: Params,
    output: Output,
    limit: Limit,
}

impl MongodbNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let rest = &config.rest;
        let collection = text(rest, "collection");
        if collection.is_empty() {
            return Err(invalid("mongodb: no collection"));
        }
        Ok(Box::new(Self {
            base,
            server: config_node::<MongodbServerNode>(flow, rest, "server")?,
            collection,
            operation: Operation::parse(rest)?,
            params: Params::parse(rest, "payload")?,
            output: Output::parse(rest)?,
            limit: Limit::parse(rest)?,
        }))
    }

    fn server(&self) -> &MongodbServerNode {
        self.server.as_any().downcast_ref::<MongodbServerNode>().expect("checked by config_node")
    }

    async fn give(&self, mut cursor: Cursor<Document>, msg: &MsgHandle, stop: &CancellationToken) -> Result<()> {
        let mut rows = Rows::new(self, msg, &self.output, stop);
        while self.limit.wait(cursor.advance()).await? {
            rows.push(from_document(cursor.deserialize_current()?)?).await?;
        }
        let count = integer(rows.count());
        rows.finish(vec![("rowCount", count)]).await
    }
}

impl Operate for MongodbNode {
    type Conn = Client;

    async fn connect(&self) -> Result<Client> {
        let mut client = self.server().client().await?;
        self.check(&mut client).await?;
        Ok(client)
    }

    async fn check(&self, client: &mut Client) -> Result<()> {
        client.database(&self.server().database).run_command(doc! {"ping": 1}).await?;
        Ok(())
    }

    async fn operate(&self, client: &mut Client, msg: &MsgHandle, stop: &CancellationToken) -> Result<()> {
        let mut fields = Fields::parse(self.operation, self.params.read(self, msg).await?)?;
        let collection: Collection<Document> = client.database(&self.server().database).collection(&self.collection);
        let result = match self.operation {
            Operation::Find => {
                let mut find =
                    collection.find(fields.optional("filter", |v| v.as_document().cloned())?.unwrap_or_default());
                if let Some(projection) = fields.optional("projection", |v| v.as_document().cloned())? {
                    find = find.projection(projection);
                }
                if let Some(sort) = fields.optional("sort", |v| v.as_document().cloned())? {
                    find = find.sort(sort);
                }
                if let Some(skip) = fields.optional("skip", whole)? {
                    find = find.skip(skip.try_into()?);
                }
                if let Some(limit) = fields.optional("limit", whole)? {
                    find = find.limit(limit);
                }
                if let Some(limit) = self.limit.duration() {
                    find = find.max_time(limit);
                }
                let cursor = self.limit.wait(find).await?;
                return self.give(cursor, msg, stop).await;
            }
            Operation::Aggregate => {
                let mut aggregate = collection.aggregate(fields.documents("pipeline")?);
                if let Some(limit) = self.limit.duration() {
                    aggregate = aggregate.max_time(limit);
                }
                let cursor = self.limit.wait(aggregate).await?;
                return self.give(cursor, msg, stop).await;
            }
            Operation::InsertMany => {
                let documents = fields.documents("documents")?;
                let count = documents.len();
                let result = self.limit.wait(collection.insert_many(documents)).await?;
                let ids = (0..count).map(|i| result.inserted_ids.get(&i).cloned().unwrap_or(Bson::Null));
                doc! {"insertedCount": result.inserted_ids.len() as i64, "insertedIds": ids.collect::<Vec<_>>()}
            }
            Operation::UpdateOne | Operation::UpdateMany => {
                let filter = fields.document("filter")?;
                let update = fields.document("update")?;
                let action = if self.operation == Operation::UpdateOne {
                    collection.update_one(filter, update)
                } else {
                    collection.update_many(filter, update)
                };
                let action = action.upsert(fields.optional("upsert", Bson::as_bool)?.unwrap_or(false));
                let result = self.limit.wait(action).await?;
                doc! {
                    "matchedCount": result.matched_count as i64,
                    "modifiedCount": result.modified_count as i64,
                    "upsertedId": result.upserted_id,
                }
            }
            Operation::DeleteOne | Operation::DeleteMany => {
                let filter = fields.document("filter")?;
                let action = if self.operation == Operation::DeleteOne {
                    collection.delete_one(filter)
                } else {
                    collection.delete_many(filter)
                };
                doc! {"deletedCount": self.limit.wait(action).await?.deleted_count as i64}
            }
        };
        send_payload(self, msg, from_document(result)?, stop).await
    }
}

#[async_trait]
impl FlowNodeBehavior for MongodbNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        operate_forever(self.as_ref(), &stop).await;
    }
}

/// The types that JSON does not have are Extended JSON objects, for example `{"$oid": "..."}`.
const EXTENDED: &[&str] = &[
    "$oid",
    "$numberDecimal",
    "$numberLong",
    "$numberInt",
    "$numberDouble",
    "$binary",
    "$uuid",
    "$date",
    "$timestamp",
    "$regularExpression",
    "$minKey",
    "$maxKey",
];

fn to_bson(value: Variant) -> Result<Bson> {
    Ok(match value {
        Variant::Null => Bson::Null,
        Variant::Bool(value) => Bson::Boolean(value),
        Variant::String(value) => Bson::String(value),
        Variant::NonFinite(value) => Bson::Double(value),
        Variant::Number(number) => match number.as_i64() {
            Some(number) => i32::try_from(number).map_or(Bson::Int64(number), Bson::Int32),
            None => Bson::Double(number.as_f64().ok_or_else(|| invalid("a number is out of range"))?),
        },
        Variant::Date(value) => Bson::DateTime(DateTime::from_system_time(value)),
        Variant::Bytes(bytes) => Bson::Binary(Binary { subtype: BinarySubtype::Generic, bytes }),
        Variant::Array(items) => Bson::Array(items.into_iter().map(to_bson).collect::<Result<_>>()?),
        Variant::Object(object) if object.keys().next().is_some_and(|key| EXTENDED.contains(&key.as_str())) => {
            match Bson::try_from(serde_json::to_value(Variant::Object(object))?)? {
                // Not one of these types: an operator can be next to the first key.
                Bson::Document(_) => return Err(invalid("a wrong Extended JSON value")),
                value => value,
            }
        }
        Variant::Object(object) => {
            let mut document = Document::new();
            for (key, value) in object {
                if SCRIPTS.contains(&key.as_str()) {
                    return Err(PnexFlowError::NotSupported(format!("{key}: JavaScript on the server")).into());
                }
                document.insert(key, to_bson(value)?);
            }
            Bson::Document(document)
        }
        _ => return Err(invalid("MongoDB does not have this type of value")),
    })
}

fn from_document(document: Document) -> Result<Variant> {
    Ok(Variant::Object(
        document.into_iter().map(|(key, value)| Ok((key, from_bson(value)?))).collect::<Result<VariantObjectMap>>()?,
    ))
}

fn from_bson(value: Bson) -> Result<Variant> {
    Ok(match value {
        Bson::Null => Variant::Null,
        Bson::Boolean(value) => Variant::from(value),
        Bson::String(value) => Variant::String(value),
        Bson::Double(value) => Variant::from(value),
        Bson::Int32(value) => Variant::from(value),
        Bson::Int64(number) => match integer(number) {
            Variant::String(text) => Variant::from([("$numberLong", Variant::String(text))]),
            number => number,
        },
        Bson::DateTime(value) => Variant::Date(value.to_system_time()),
        Bson::Binary(Binary { subtype: BinarySubtype::Generic, bytes }) => Variant::Bytes(bytes),
        Bson::Array(items) => Variant::Array(items.into_iter().map(from_bson).collect::<Result<_>>()?),
        Bson::Document(document) => from_document(document)?,
        other => Variant::from(other.into_relaxed_extjson()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(operation: Operation, params: serde_json::Value) -> Result<Fields> {
        Fields::parse(operation, Variant::from(params))
    }

    #[test]
    fn a_missing_filter_never_means_all_the_documents() {
        for params in [json!({}), json!({"filter": null}), json!({"filter": "a"}), json!({"filter": []})] {
            assert!(parse(Operation::DeleteMany, params).unwrap().document("filter").is_err());
        }
        assert!(parse(Operation::DeleteMany, json!({"filtre": {}})).is_err());
        assert!(parse(Operation::DeleteMany, json!(null)).is_err());
    }

    #[test]
    fn javascript_on_the_server_is_refused_at_each_level() {
        assert!(parse(Operation::Find, json!({"filter": {"$where": "1"}})).is_err());
        assert!(parse(Operation::Find, json!({"filter": {"$or": [{"a": 1}, {"$where": "1"}]}})).is_err());
        for key in EXTENDED {
            assert!(parse(Operation::Find, json!({"filter": {*key: "1", "$where": "1"}})).is_err(), "{key}");
        }
        assert!(parse(Operation::Aggregate, json!({"pipeline": [{"$set": {"a": {"$function": {}}}}]})).is_err());
    }

    #[test]
    fn the_types_of_bson_come_back() {
        let id = Variant::from(json!({"$oid": "64b7f0c2a1b2c3d4e5f60718"}));
        assert!(matches!(to_bson(id.clone()).unwrap(), Bson::ObjectId(_)));
        let values = [
            id,
            Variant::from(json!({"$numberDecimal": "1.10"})),
            Variant::from(json!({"$numberLong": "9223372036854775807"})),
            Variant::from(json!({"$binary": {"base64": "AAECAwQFBgcICQoLDA0ODw==", "subType": "04"}})),
            Variant::Bytes(vec![0, 255]),
            Variant::Date(std::time::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            Variant::from(json!({"a": [1, 2.5, "x", null, true, {"b": 4_294_967_296_i64}]})),
        ];
        for value in values {
            assert_eq!(from_bson(to_bson(value.clone()).unwrap()).unwrap(), value);
        }
    }
}
