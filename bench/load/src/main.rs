//! Load generator for the benchmarks: it sends numbered messages to a flow and checks what comes back.
//!
//!   pnex-flow-load mqtt --server 127.0.0.1:1883 --publish in --subscribe out --rate 5000
//!
//! `--rate 0` is the Closed load: at most `--window` messages without an answer. Another rate is the
//! Open load: the latency counts from the time when the message was due, not from the real send.
//! With the same topic for `--publish` and `--subscribe`, it measures the broker and itself.
//! It prints one JSON line.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use clap::{Parser, ValueEnum};
use futures::{StreamExt, future::BoxFuture};
use hdrhistogram::Histogram;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, Semaphore};

mod fleet;

#[derive(Clone, Copy, ValueEnum, PartialEq, Debug)]
enum Protocol {
    Http,
    Mqtt,
    Kafka,
    Nats,
    Jetstream,
}

#[derive(Parser, Clone)]
struct Args {
    protocol: Protocol,
    /// host:port
    #[arg(long)]
    server: String,
    /// The topic, the subject or the HTTP path that the flow reads.
    #[arg(long)]
    publish: String,
    /// The topic or the subject that the flow writes. Not for HTTP.
    #[arg(long, default_value = "")]
    subscribe: String,
    /// Bytes of each message.
    #[arg(long, default_value_t = 100)]
    size: usize,
    /// Messages each second, for all the connections. 0: Closed load.
    #[arg(long, default_value_t = 0)]
    rate: u64,
    /// Messages without an answer, for all the connections (Closed load). HTTP: one for each connection.
    #[arg(long, default_value_t = 1000)]
    window: usize,
    #[arg(long, default_value_t = 1)]
    connections: usize,
    /// Simulate sites with their devices and vehicles (`fleet.rs`), one connection for each site.
    #[arg(long)]
    fleet: bool,
    /// MQTT QoS, of the two sides.
    #[arg(long, default_value_t = 0)]
    qos: u8,
    #[arg(long, default_value_t = 5)]
    warmup: u64,
    #[arg(long, default_value_t = 10)]
    duration: u64,
    /// Seconds to wait for the last messages.
    #[arg(long, default_value_t = 10)]
    drain: u64,
    /// Create the topics or the stream first. The flow needs them before it starts.
    #[arg(long)]
    setup: bool,
}

/// What one connection sent, and what came back.
#[derive(Default)]
struct Sender {
    sent: AtomicU64,
    /// One entry for each number: how many times it came back.
    seen: Mutex<(Vec<u8>, u64)>,
}

struct Run {
    args: Args,
    created: Instant,
    /// When all the clients are connected, in µs after `created`. 0: not yet.
    started: AtomicU64,
    senders: Vec<Sender>,
    fleet: Option<fleet::Fleet>,
    bytes: AtomicU64,
    window: Semaphore,
    latency: Mutex<Histogram<u64>>,
    measured: AtomicU64,
    received: AtomicU64,
    duplicates: AtomicU64,
    reordered: AtomicU64,
    foreign: AtomicU64,
    errors: AtomicU64,
    stalls: AtomicU64,
    /// JetStream: sent, but the broker did not confirm it. It can be in `lost`, and the flow never saw it.
    unconfirmed: AtomicU64,
    /// JetStream: the publishes that wait for their confirmation.
    waiting: AtomicU64,
    last_error: Mutex<String>,
    stop: AtomicBool,
    progress: Notify,
}

impl Run {
    fn now(&self) -> u64 {
        (self.created.elapsed().as_micros() as u64).saturating_sub(self.started.load(Relaxed))
    }

    fn measuring(&self, at: u64) -> bool {
        let (from, to) = (self.args.warmup * 1_000_000, (self.args.warmup + self.args.duration) * 1_000_000);
        (from..to).contains(&at)
    }

    /// `p<connection>:<number>:<time due, µs>:xxxx`. The first letter keeps it out of the JSON detection.
    fn message(&self, connection: usize, number: u64, due: u64) -> Bytes {
        if let Some(fleet) = &self.fleet {
            let id = format!("p{}:{number}:{due}:", self.lane(connection, number));
            return fleet.message(connection, number, &id);
        }
        let mut text = format!("p{connection}:{number}:{due}:");
        let padding = self.args.size.saturating_sub(text.len());
        text.extend(std::iter::repeat_n('x', padding));
        text.into()
    }

    /// The counter of a message. The flow keeps the order of the messages of one kind only.
    fn lane(&self, connection: usize, number: u64) -> usize {
        if self.fleet.is_some() { connection * 3 + fleet::Kind::of(number) as usize } else { connection }
    }

    /// The topic of a message: `<publish>/<site>/<kind>/<source>` in a fleet.
    fn topic(&self, connection: usize, number: u64) -> String {
        match (&self.fleet, self.args.protocol) {
            (None, _) => self.args.publish.clone(),
            (Some(_), Protocol::Kafka) => format!("{}.{connection}", self.args.publish),
            (Some(_), protocol) => {
                let separator = if protocol == Protocol::Mqtt { "/" } else { "." };
                let (kind, source) = fleet::source(connection, number);
                [&self.args.publish, &connection.to_string(), kind, &source].join(separator)
            }
        }
    }

    fn receive(&self, payload: &[u8]) {
        let now = self.now();
        let Some((connection, number, due)) = parse(payload).filter(|(c, ..)| *c < self.senders.len()) else {
            self.foreign.fetch_add(1, Relaxed);
            return;
        };
        {
            let mut seen = self.senders[connection].seen.lock().unwrap();
            let index = number as usize;
            if seen.0.len() <= index {
                seen.0.resize((index + 1).next_power_of_two(), 0);
            }
            seen.0[index] = seen.0[index].saturating_add(1);
            if seen.0[index] > 1 {
                self.duplicates.fetch_add(1, Relaxed);
                return;
            }
            if number < seen.1 {
                self.reordered.fetch_add(1, Relaxed);
            }
            seen.1 = seen.1.max(number);
        }
        self.received.fetch_add(1, Relaxed);
        self.window.add_permits(1);
        if self.measuring(now) {
            self.measured.fetch_add(1, Relaxed);
        }
        if self.measuring(due) {
            self.latency.lock().unwrap().saturating_record(now.saturating_sub(due).max(1));
        }
        self.progress.notify_one();
    }

    fn error(&self, error: impl std::fmt::Display) {
        self.errors.fetch_add(1, Relaxed);
        *self.last_error.lock().unwrap() = error.to_string();
    }

    /// Send until the end of the measurement: `send` gives one message to the client.
    async fn produce<F>(self: Arc<Self>, connection: usize, mut send: F)
    where
        F: FnMut(String, Bytes) -> BoxFuture<'static, Result<()>> + Send,
    {
        let end = (self.args.warmup + self.args.duration) * 1_000_000;
        let gap = (self.args.rate > 0).then(|| self.args.connections as f64 * 1e6 / self.args.rate as f64);
        while self.started.load(Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let mut number = 0;
        loop {
            let due = match gap {
                Some(gap) => {
                    let due = (number as f64 * gap) as u64;
                    if due >= end {
                        return;
                    }
                    let wait = due.saturating_sub(self.now());
                    if wait > 0 {
                        tokio::time::sleep(Duration::from_micros(wait)).await;
                    }
                    due
                }
                None => {
                    // A lost message keeps its place in the window: after 5 s without one, go on.
                    match tokio::time::timeout(Duration::from_secs(5), self.window.acquire()).await {
                        Ok(permit) => permit.expect("never closed").forget(),
                        Err(_) => drop(self.stalls.fetch_add(1, Relaxed)),
                    }
                    self.now()
                }
            };
            if due >= end {
                return;
            }
            let message = self.message(connection, number, due);
            let size = message.len() as u64;
            match send(self.topic(connection, number), message).await {
                Ok(()) => {
                    self.senders[self.lane(connection, number)].sent.fetch_add(1, Relaxed);
                    self.bytes.fetch_add(size, Relaxed);
                }
                Err(error) => {
                    self.error(error);
                    self.window.add_permits(1);
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
            number += 1;
        }
    }

    fn sent(&self) -> u64 {
        self.senders.iter().map(|sender| sender.sent.load(Relaxed)).sum()
    }
}

fn parse(payload: &[u8]) -> Option<(usize, u64, u64)> {
    // The flow of a fleet sends an object with the id of the message.
    let key = b"\"id\":\"";
    let payload = match payload.first() {
        Some(b'{') => &payload[payload.windows(key.len()).position(|w| w == key)? + key.len()..],
        _ => payload,
    };
    // A flow that sends JSON text puts the payload between quotes.
    let payload = payload.strip_prefix(b"\"").unwrap_or(payload).strip_prefix(b"p")?;
    let mut fields = payload.splitn(4, |byte| *byte == b':').map(|field| std::str::from_utf8(field).ok()?.parse().ok());
    Some((fields.next()?? as usize, fields.next()??, fields.next()??))
}

/// The clients of one protocol: the receiver is ready when this returns.
async fn connect(run: &Arc<Run>) -> Result<Vec<tokio::task::JoinHandle<()>>> {
    let args = &run.args;
    let mut senders = Vec::new();
    match args.protocol {
        Protocol::Http => {
            // All the connections are open before the load, 100 at a time: a burst of SYN fills the queue
            // of the server, and the retries of the kernel (1 s, 2 s, ...) then hide its latency.
            let streams: Vec<_> =
                futures::stream::iter(0..args.connections).map(|_| open(&args.server)).buffered(100).collect().await;
            for (connection, stream) in streams.into_iter().enumerate() {
                senders.push(tokio::spawn(http(run.clone(), connection, stream?)));
            }
        }
        Protocol::Mqtt => {
            let qos = rumqttc::qos(args.qos).context("qos")?;
            let (subscriber, ready) = mqtt(run, "sub", true)?;
            tokio::time::timeout(Duration::from_secs(10), ready.notified()).await.context("no MQTT SUBACK")?;
            for connection in 0..args.connections {
                let (client, _) = mqtt(run, &format!("pub{connection}"), false)?;
                let run = run.clone();
                let _keep = subscriber.clone();
                senders.push(tokio::spawn(async move {
                    let _keep = _keep;
                    run.produce(connection, |topic, message| {
                        let client = client.clone();
                        Box::pin(async move { Ok(client.publish_bytes(topic, qos, false, message).await?) })
                    })
                    .await;
                }));
            }
        }
        Protocol::Kafka => {
            let kafka = krafka::Kafka::builder(&args.server).client_id("pnex-flow-load").connect().await?;
            let consumer = kafka
                .consumer_without_group()
                .auto_offset_reset(krafka::consumer::AutoOffsetReset::Latest)
                .build()
                .await?;
            consumer.subscribe([&args.subscribe]).await?;
            // `latest` is the end of the log at the first poll.
            consumer.poll(Duration::from_secs(2)).await?;
            let receiver = run.clone();
            tokio::spawn(async move {
                while !receiver.stop.load(Relaxed) {
                    match consumer.poll(Duration::from_millis(500)).await {
                        Ok(records) => {
                            records.iter().filter_map(|r| r.value.as_deref()).for_each(|value| receiver.receive(value))
                        }
                        Err(error) => {
                            receiver.error(error);
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
            });
            // Not the connection of the consumer: its fetch, which waits for records, blocks the sends.
            let kafka = krafka::Kafka::builder(&args.server).client_id("pnex-flow-load").connect().await?;
            for connection in 0..args.connections {
                let producer = Arc::new(
                    // The default batch (16 KB) holds one message of 10 KB: the round trips are then the limit.
                    kafka.producer().batch_size(128 << 10).build().await?,
                );
                let run = run.clone();
                senders.push(tokio::spawn(async move {
                    let client = producer.clone();
                    run.produce(connection, move |topic, message| {
                        // The key keeps the records of one connection in one partition, in order.
                        let record = krafka::Record::new(topic, message).key(connection.to_string());
                        let producer = client.clone();
                        Box::pin(async move {
                            drop(producer.enqueue(record).await?);
                            Ok(())
                        })
                    })
                    .await;
                    let _ = producer.close().await;
                }));
            }
        }
        Protocol::Jetstream => {
            use async_nats::jetstream::{self, consumer::DeliverPolicy, consumer::pull::OrderedConfig};
            let stream = jetstream::new(async_nats::connect(&args.server).await?).get_stream(stream_name(args)).await?;
            // An ordered consumer goes on at the right message after the broker restarts.
            let config = OrderedConfig {
                filter_subject: args.subscribe.clone(),
                deliver_policy: DeliverPolicy::New,
                ..Default::default()
            };
            let mut messages = stream.create_consumer(config).await?.messages().await?;
            let receiver = run.clone();
            tokio::spawn(async move {
                while let Some(message) = messages.next().await {
                    match message {
                        Ok(message) => receiver.receive(&message.payload),
                        Err(error) => receiver.error(error),
                    }
                }
            });
            for connection in 0..args.connections {
                let context = jetstream::new(async_nats::connect(&args.server).await?);
                let run = run.clone();
                let (target, all) = (run.clone(), run.clone());
                senders.push(tokio::spawn(async move {
                    let publisher = context.clone();
                    run.produce(connection, move |subject, message| {
                        let (context, run) = (publisher.clone(), target.clone());
                        Box::pin(async move {
                            let ack = context.publish(subject, message).await?;
                            run.waiting.fetch_add(1, Relaxed);
                            tokio::spawn(async move {
                                if ack.await.is_err() {
                                    run.unconfirmed.fetch_add(1, Relaxed);
                                }
                                run.waiting.fetch_sub(1, Relaxed);
                            });
                            Ok(())
                        })
                    })
                    .await;
                    // Each confirmation has a limit of 5 s. A connection that closes before loses messages.
                    while all.waiting.load(Relaxed) > 0 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    drop(context);
                }));
            }
        }
        Protocol::Nats => {
            let options = || async_nats::ConnectOptions::new().subscription_capacity(1 << 20);
            let client = options().connect(&args.server).await?;
            let mut messages = client.subscribe(args.subscribe.clone()).await?;
            client.flush().await?;
            let receiver = run.clone();
            tokio::spawn(async move {
                while let Some(message) = messages.next().await {
                    receiver.receive(&message.payload);
                }
            });
            for connection in 0..args.connections {
                let client = options().connect(&args.server).await?;
                let run = run.clone();
                senders.push(tokio::spawn(async move {
                    let publisher = client.clone();
                    run.produce(connection, move |subject, message| {
                        let client = publisher.clone();
                        Box::pin(async move { Ok(client.publish(subject, message).await?) })
                    })
                    .await;
                    let _ = client.flush().await;
                }));
            }
        }
    }
    Ok(senders)
}

fn mqtt(run: &Arc<Run>, name: &str, receive: bool) -> Result<(rumqttc::AsyncClient, Arc<Notify>)> {
    let (host, port) = run.args.server.rsplit_once(':').context("server: host:port")?;
    let id = format!("load-{}-{name}", std::process::id());
    let mut options = rumqttc::MqttOptions::new(id, host, port.parse()?);
    options.set_max_packet_size(16 << 20, 16 << 20).set_inflight(1000).set_keep_alive(Duration::from_secs(30));
    let (client, mut events) = rumqttc::AsyncClient::new(options, 1000);
    let subscriber = receive.then(|| (client.clone(), run.args.subscribe.clone()));
    let qos = rumqttc::qos(run.args.qos).context("qos")?;
    let ready = Arc::new(Notify::new());
    let (run, subscribed) = (run.clone(), ready.clone());
    tokio::spawn(async move {
        loop {
            match events.poll().await {
                // At each connection: the broker forgets the subscription when it restarts.
                Ok(rumqttc::Event::Incoming(rumqttc::Packet::ConnAck(_))) => {
                    if let Some((client, topic)) = &subscriber
                        && let Err(error) = client.try_subscribe(topic, qos)
                    {
                        run.error(error);
                    }
                }
                Ok(rumqttc::Event::Incoming(rumqttc::Packet::SubAck(_))) => subscribed.notify_one(),
                Ok(rumqttc::Event::Incoming(rumqttc::Packet::Publish(message))) if receive => {
                    run.receive(&message.payload)
                }
                Ok(_) => {}
                Err(rumqttc::ConnectionError::RequestsDone) => return,
                Err(error) => {
                    run.error(error);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    });
    Ok((client, ready))
}

/// One keep-alive connection: the flow must answer with the body that it got.
async fn http(run: Arc<Run>, connection: usize, stream: tokio::net::TcpStream) {
    let stream = Arc::new(tokio::sync::Mutex::new(Some(stream)));
    let target = run.clone();
    run.produce(connection, move |_, message| {
        let (run, stream) = (target.clone(), stream.clone());
        Box::pin(async move {
            let mut stream = stream.lock().await;
            match exchange(&mut stream, &run.args, &message).await {
                Ok(body) => {
                    run.receive(&body);
                    Ok(())
                }
                Err(error) => {
                    *stream = None;
                    Err(error)
                }
            }
        })
    })
    .await;
}

async fn open(server: &str) -> Result<tokio::net::TcpStream> {
    let stream = tokio::net::TcpStream::connect(server).await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

async fn exchange(slot: &mut Option<tokio::net::TcpStream>, args: &Args, message: &[u8]) -> Result<Vec<u8>> {
    if slot.is_none() {
        *slot = Some(open(&args.server).await?);
    }
    let stream = slot.as_mut().expect("just set");
    let mut request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
        args.publish,
        args.server,
        message.len()
    )
    .into_bytes();
    request.extend_from_slice(message);
    stream.write_all(&request).await?;
    let mut data = Vec::with_capacity(message.len() + 512);
    loop {
        if stream.read_buf(&mut data).await? == 0 {
            bail!("the server closed the connection");
        }
        let Some(head_end) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = std::str::from_utf8(&data[..head_end])?.to_ascii_lowercase();
        if !head.starts_with("http/1.1 200") {
            bail!("{}", head.lines().next().unwrap_or_default());
        }
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .context("no Content-Length")?
            .trim()
            .parse()?;
        while data.len() < head_end + 4 + length {
            if stream.read_buf(&mut data).await? == 0 {
                bail!("the server closed the connection");
            }
        }
        return Ok(data.split_off(head_end + 4));
    }
}

fn stream_name(args: &Args) -> String {
    args.publish.replace('.', "_")
}

/// Topics and streams that a flow needs before it starts.
async fn setup(args: &Args) -> Result<()> {
    match args.protocol {
        Protocol::Kafka => {
            use krafka::admin::{CreateTopicsOptions, NewTopic};
            let admin = krafka::Kafka::builder(&args.server).connect().await?.admin();
            let mut topics = vec![NewTopic::new(&args.subscribe, 1, 1)?];
            if args.fleet {
                for site in 0..args.connections {
                    topics.push(NewTopic::new(format!("{}.{site}", args.publish), 1, 1)?);
                }
            } else {
                topics.push(NewTopic::new(&args.publish, 1, 1)?);
            }
            for (name, result) in admin.create_topics(topics, CreateTopicsOptions::default()).await? {
                result.with_context(|| name)?;
            }
        }
        Protocol::Jetstream => {
            let context = async_nats::jetstream::new(async_nats::connect(&args.server).await?);
            context
                .create_stream(async_nats::jetstream::stream::Config {
                    name: stream_name(args),
                    subjects: vec![args.publish.clone(), args.subscribe.clone()],
                    storage: async_nats::jetstream::stream::StorageType::File,
                    max_bytes: 1 << 30,
                    ..Default::default()
                })
                .await?;
        }
        _ => {}
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if args.setup {
        return setup(&args).await;
    }
    if args.protocol != Protocol::Http && args.subscribe.is_empty() {
        bail!("--subscribe is missing");
    }
    let window = if args.protocol == Protocol::Http { args.connections } else { args.window };
    let run = Run {
        created: Instant::now(),
        started: AtomicU64::new(0),
        senders: (0..args.connections * if args.fleet { 3 } else { 1 }).map(|_| Sender::default()).collect(),
        fleet: args.fleet.then(fleet::Fleet::new),
        bytes: AtomicU64::new(0),
        window: Semaphore::new(window),
        latency: Mutex::new(Histogram::new_with_max(120_000_000, 3)?),
        measured: AtomicU64::new(0),
        received: AtomicU64::new(0),
        duplicates: AtomicU64::new(0),
        reordered: AtomicU64::new(0),
        foreign: AtomicU64::new(0),
        errors: AtomicU64::new(0),
        stalls: AtomicU64::new(0),
        unconfirmed: AtomicU64::new(0),
        waiting: AtomicU64::new(0),
        last_error: Mutex::default(),
        stop: AtomicBool::new(false),
        progress: Notify::new(),
        args,
    };
    let run = Arc::new(run);
    let senders = connect(&run).await?;
    run.started.store(run.created.elapsed().as_micros() as u64, Relaxed);
    for sender in senders {
        sender.await?;
    }
    let sent = run.sent();
    let end = Instant::now() + Duration::from_secs(run.args.drain);
    while run.received.load(Relaxed) < sent && Instant::now() < end {
        let _ = tokio::time::timeout(Duration::from_millis(100), run.progress.notified()).await;
    }
    run.stop.store(true, Relaxed);
    let latency = run.latency.lock().unwrap();
    let ms = |quantile: f64| latency.value_at_quantile(quantile) as f64 / 1000.0;
    let received = run.received.load(Relaxed);
    println!(
        "{}",
        serde_json::json!({
            "rate": run.measured.load(Relaxed) as f64 / run.args.duration as f64,
            "mb_s": run.bytes.load(Relaxed) as f64 / 1e6 / (run.args.warmup + run.args.duration) as f64,
            "sent": sent, "received": received, "lost": sent.saturating_sub(received),
            "duplicates": run.duplicates.load(Relaxed), "reordered": run.reordered.load(Relaxed),
            "foreign": run.foreign.load(Relaxed),
            "errors": run.errors.load(Relaxed), "stalls": run.stalls.load(Relaxed),
            "unconfirmed": run.unconfirmed.load(Relaxed),
            "last_error": *run.last_error.lock().unwrap(),
            "p50_ms": ms(0.5), "p95_ms": ms(0.95), "p99_ms": ms(0.99), "p999_ms": ms(0.999),
            "max_ms": latency.max() as f64 / 1000.0,
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn a_message_is_read_with_or_without_json_quotes() {
        assert_eq!(parse(b"p2:7:1234:xxx"), Some((2, 7, 1234)));
        assert_eq!(parse(b"\"p2:7:1234:xxx\""), Some((2, 7, 1234)));
        assert_eq!(parse(br#"{"site":1,"id":"p2:7:1234:","avg":1.5}"#), Some((2, 7, 1234)));
        assert_eq!(parse(br#"{"site":1}"#), None);
        assert_eq!(parse(b"hello"), None);
        assert_eq!(parse(b"p1:x:2:"), None);
    }
}
