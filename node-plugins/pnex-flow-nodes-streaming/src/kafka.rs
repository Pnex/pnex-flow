//! `kafka-broker`, `kafka in` and `kafka out`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use krafka::auth::{AuthConfig, TlsConfig};
use krafka::consumer::{AutoOffsetReset, Consumer};
use krafka::producer::{Acks, Producer};

use krafka::{CloseOptions, Compression, ConsumerRecord, Kafka, Record};
use pnex_flow_core::runtime::engine::{Engine, WeakEngine};
use pnex_flow_core::runtime::nodes::network_nodes::TlsOptions;
use pnex_flow_core::runtime::{context::*, flow::*, model::json::*, model::*, nodes::*};
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::common::*;

/// How often a `kafka in` node saves its offsets. A crash sends again at most this time of records.
const COMMIT_INTERVAL: Duration = Duration::from_secs(1);
/// Records of one poll: all of them are in memory.
const MAX_POLL_RECORDS: i32 = 500;
/// `fetch.max.bytes` and `buffer.memory`: Kafka gives 50 MiB and 32 MiB, too much for D1.
const MAX_BUFFER: usize = 4 * 1024 * 1024;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

#[global_node("kafka-broker", red_name = "kafka", module = "pnex-flow-nodes-streaming")]
pub struct KafkaBrokerNode {
    base: BaseGlobalNodeState,
    engine: WeakEngine,
    brokers: String,
    client_id: String,
    tls: Option<String>,
    sasl: &'static str,
    user: String,
    password: String,
    client: Mutex<Option<Kafka>>,
}

inventory::submit! {
    pnex_flow_core::runtime::credentials::CredentialsDefinition {
        type_name: "kafka-broker",
        fields: &[("user", "text"), ("password", "password")],
    }
}

impl KafkaBrokerNode {
    fn build(
        engine: &Engine,
        config: &RedGlobalNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn GlobalNodeBehavior>> {
        let rest = &config.rest;
        let brokers = list(&text(rest, "brokers")).join(",");
        if brokers.is_empty() {
            return Err(PnexFlowError::invalid_operation("kafka-broker: no broker address"));
        }
        let sasl = choice(rest, "sasl", &["none", "plain", "scram-sha-256", "scram-sha-512"])?;
        let user = credential(rest, "user").unwrap_or_default();
        if sasl != "none" && user.is_empty() {
            return Err(PnexFlowError::invalid_operation("kafka-broker: SASL needs a user name"));
        }
        Ok(Box::new(Self {
            base: global_state(engine, config, "kafka-broker"),
            engine: engine.downgrade(),
            brokers,
            client_id: Some(text(rest, "clientid")).filter(|id| !id.is_empty()).unwrap_or("pnex-flow".to_owned()),
            tls: (rest.get("usetls").and_then(serde_json::Value::as_bool) == Some(true)).then(|| text(rest, "tls")),
            sasl,
            user,
            password: credential(rest, "password").unwrap_or_default(),
            client: Mutex::new(None),
        }))
    }

    /// The connection pool that the `kafka out` nodes share. The first one that needs it opens it.
    async fn client(&self) -> Result<Kafka> {
        let mut client = self.client.lock().await;
        if let Some(client) = client.as_ref() {
            return Ok(client.clone());
        }
        Ok(client.insert(self.connect().await?).clone())
    }

    /// A new connection pool. Each `kafka in` node needs its own: a broker answers the requests of one
    /// connection one after the other, and a fetch waits up to 500 ms for records. On a shared
    /// connection, each send waits for the fetch.
    async fn connect(&self) -> Result<Kafka> {
        let (user, password) = (self.user.as_str(), self.password.as_str());
        let mut auth = match self.sasl {
            "plain" => AuthConfig::sasl_plain(user, password),
            "scram-sha-256" => AuthConfig::sasl_scram_sha256(user, password),
            "scram-sha-512" => AuthConfig::sasl_scram_sha512(user, password),
            _ => AuthConfig::plaintext(),
        };
        if let Some(id) = &self.tls {
            let tls = tls_config(find_tls(&self.engine, id)?)?;
            auth = if self.sasl == "none" { AuthConfig::ssl(tls) } else { auth.with_tls(tls) };
        }
        let kafka = Kafka::builder(&self.brokers)
            .client_id(&self.client_id)
            .security(auth)
            .allow_auto_create_topics(true)
            .connect()
            .await?;
        Ok(kafka)
    }
}

fn tls_config(options: TlsOptions) -> Result<TlsConfig> {
    if options.pfx.is_some() || options.passphrase.is_some() {
        return Err(PnexFlowError::NotSupported("a PKCS#12 file or an encrypted key for Kafka".to_owned()).into());
    }
    let mut tls = if options.reject_unauthorized == Some(false) { TlsConfig::insecure() } else { TlsConfig::new() };
    if let Some(ca) = options.ca {
        tls = tls.with_ca_cert_pem(ca);
    }
    if let (Some(cert), Some(key)) = (options.cert, options.key) {
        tls = tls.with_client_cert_pem(cert, key);
    }
    if let Some(name) = options.servername {
        tls = tls.with_sni_hostname(name);
    }
    Ok(tls)
}

#[async_trait]
impl GlobalNodeBehavior for KafkaBrokerNode {
    fn get_base(&self) -> &BaseGlobalNodeState {
        &self.base
    }

    async fn stop(&self) -> Result<()> {
        self.client.lock().await.take();
        Ok(())
    }
}

fn broker_of(broker: &Arc<dyn GlobalNodeBehavior>) -> &KafkaBrokerNode {
    broker.as_any().downcast_ref::<KafkaBrokerNode>().expect("checked by config_node")
}

#[flow_node("kafka in", red_name = "kafka", module = "pnex-flow-nodes-streaming")]
struct KafkaInNode {
    base: BaseFlowNodeState,
    broker: Arc<dyn GlobalNodeBehavior>,
    topics: Vec<String>,
    group: String,
    reset: AutoOffsetReset,
    datatype: DataType,
}

impl KafkaInNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let topics = list(&text(&config.rest, "topic"));
        if topics.is_empty() {
            return Err(PnexFlowError::invalid_operation("kafka in: no topic"));
        }
        Ok(Box::new(Self {
            base,
            broker: config_node::<KafkaBrokerNode>(flow, &config.rest, "broker")?,
            topics,
            group: text(&config.rest, "group"),
            reset: match choice(&config.rest, "offset", &["latest", "earliest"])? {
                "earliest" => AutoOffsetReset::Earliest,
                _ => AutoOffsetReset::Latest,
            },
            datatype: DataType::parse(&config.rest)?,
        }))
    }

    async fn consume(&self, stop: &CancellationToken) -> Result<()> {
        let consumer = tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            consumer = self.subscribe() => consumer?,
        };
        show(self, Link::Connected, stop).await;
        let result = self.pump(&consumer, stop).await;
        if let Err(error) = consumer.close_with(CloseOptions::new().timeout(CLOSE_TIMEOUT)).await {
            log::warn!("[kafka in:{}] close: {error}", self.name());
        }
        result
    }

    async fn subscribe(&self) -> Result<Consumer> {
        let kafka = broker_of(&self.broker).connect().await?;
        let builder =
            if self.group.is_empty() { kafka.consumer_without_group() } else { kafka.consumer(self.group.as_str()) };
        let consumer = builder
            .auto_offset_reset(self.reset)
            .enable_auto_commit(false)
            .max_poll_records(MAX_POLL_RECORDS)
            .fetch_max_bytes(MAX_BUFFER as i32)
            .build()
            .await?;
        consumer.subscribe(&self.topics).await?;
        Ok(consumer)
    }

    /// At least once: the offsets of a batch are saved after the flow took all its messages.
    async fn pump(&self, consumer: &Consumer, stop: &CancellationToken) -> Result<()> {
        let mut unsaved = false;
        let mut saved_at = Instant::now();
        loop {
            let records = tokio::select! {
                _ = stop.cancelled() => Vec::new(),
                records = consumer.poll(COMMIT_INTERVAL) => records?,
            };
            unsaved |= !records.is_empty();
            for record in records {
                match self.message(&record) {
                    Ok(msg) => {
                        if send_one(self, Envelope { port: 0, msg }, stop).await.is_err() && stop.is_cancelled() {
                            // The rest of the batch is not delivered: do not save its offsets.
                            return Ok(());
                        }
                    }
                    Err(error) => {
                        let (topic, partition, offset) = (&record.topic, record.partition, record.offset);
                        let error = format!("{topic}/{partition}@{offset}: {error}");
                        self.report_error_text(error, stop.clone()).await;
                    }
                }
            }
            let stopped = stop.is_cancelled();
            if unsaved && !self.group.is_empty() && (stopped || saved_at.elapsed() >= COMMIT_INTERVAL) {
                match consumer.commit().await {
                    Ok(()) => unsaved = false,
                    // A rebalance refuses the commit. The next one saves the same positions.
                    Err(error) => log::warn!("[kafka in:{}] commit: {error}", self.name()),
                }
                saved_at = Instant::now();
            }
            if stopped {
                return Ok(());
            }
        }
    }

    fn message(&self, record: &ConsumerRecord) -> Result<MsgHandle> {
        let mut msg = Msg::default();
        let payload = match &record.value {
            Some(value) => self.datatype.decode(value)?,
            None => Variant::Null,
        };
        msg.set("payload".into(), payload);
        msg.set("topic".into(), Variant::String(record.topic.to_string()));
        msg.set("partition".into(), Variant::from(record.partition));
        msg.set("offset".into(), Variant::from(record.offset));
        msg.set("timestamp".into(), Variant::from(record.timestamp));
        msg.set("key".into(), record.key.as_deref().map_or(Variant::Null, string_or_bytes));
        if !record.headers.is_empty() {
            let headers = record
                .headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.as_deref().map_or(Variant::Null, string_or_bytes)))
                .collect();
            msg.set("headers".into(), Variant::Object(headers));
        }
        Ok(MsgHandle::new(msg))
    }
}

#[async_trait]
impl FlowNodeBehavior for KafkaInNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        consume_forever(self.as_ref(), &stop, || self.consume(&stop)).await;
    }
}

#[flow_node("kafka out", red_name = "kafka", module = "pnex-flow-nodes-streaming")]
struct KafkaOutNode {
    base: BaseFlowNodeState,
    broker: Arc<dyn GlobalNodeBehavior>,
    topic: String,
    key: String,
    acks: Acks,
    compression: Compression,
    producer: Mutex<Option<Arc<Producer>>>,
}

impl KafkaOutNode {
    fn build(
        flow: &Flow,
        base: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        Ok(Box::new(Self {
            base,
            broker: config_node::<KafkaBrokerNode>(flow, &config.rest, "broker")?,
            topic: text(&config.rest, "topic"),
            key: text(&config.rest, "key"),
            acks: match choice(&config.rest, "acks", &["all", "1", "0"])? {
                "1" => Acks::Leader,
                "0" => Acks::None,
                _ => Acks::All,
            },
            compression: match choice(&config.rest, "compression", &["none", "gzip", "snappy", "lz4"])? {
                "gzip" => Compression::Gzip,
                "snappy" => Compression::Snappy,
                "lz4" => Compression::Lz4,
                _ => Compression::None,
            },
            producer: Mutex::new(None),
        }))
    }

    async fn producer(&self) -> Result<Arc<Producer>> {
        let mut producer = self.producer.lock().await;
        if let Some(producer) = producer.as_ref() {
            return Ok(producer.clone());
        }
        let built = broker_of(&self.broker)
            .client()
            .await?
            .producer()
            // The default (16 KB) sends messages of 10 KB one at a time. A broker takes 1 MB at most.
            .batch_size(128 << 10)
            .acks(self.acks)
            .idempotent(matches!(self.acks, Acks::All))
            .compression(self.compression)
            .buffer_memory(MAX_BUFFER)
            .build()
            .await?;
        Ok(producer.insert(Arc::new(built)).clone())
    }

    fn record(&self, msg: &Msg) -> Result<Record> {
        let topic = target(&self.topic, msg)?;
        let payload =
            msg.get("payload").ok_or_else(|| PnexFlowError::invalid_operation("the message has no payload"))?;
        let mut record = match payload {
            Variant::Null => Record::new(topic, "").without_value(),
            payload => Record::new(topic, encode(payload)?),
        };
        match msg.get("key") {
            None | Some(Variant::Null) if self.key.is_empty() => {}
            None | Some(Variant::Null) => record = record.key(self.key.clone()),
            Some(key) => record = record.key(encode(key)?),
        }
        // `msg.partition` is not read: `kafka in` sets it, and it names a partition of another topic.
        for (name, value) in headers(msg)? {
            record = record.header(name, value);
        }
        Ok(record)
    }
}

impl Publish for KafkaOutNode {
    type Ack = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

    async fn publish(&self, msg: &MsgHandle) -> Result<Self::Ack> {
        let record = self.record(&*msg.read().await)?;
        let delivery = self.producer().await?.enqueue(record).await?;
        Ok(Box::pin(async move {
            let _ = delivery.await?;
            Ok(())
        }))
    }
}

#[async_trait]
impl FlowNodeBehavior for KafkaOutNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        // Connect before the first message, to show the status. A failure here is not an error of a
        // message: each message tries again and reports its own.
        show(self.as_ref(), Link::Connecting, &stop).await;
        let link = tokio::select! {
            _ = stop.cancelled() => return,
            producer = self.producer() => match producer {
                Ok(_) => Link::Connected,
                Err(error) => {
                    self.publish_node_log("ERROR", error.to_string());
                    Link::Disconnected
                }
            },
        };
        show(self.as_ref(), link, &stop).await;
        publish_forever(self.as_ref(), &stop).await;
        if let Some(producer) = self.producer.lock().await.take()
            && let Err(error) = producer.close_with(CloseOptions::new().timeout(CLOSE_TIMEOUT)).await
        {
            log::warn!("[kafka out:{}] close: {error}", self.name());
        }
    }
}
