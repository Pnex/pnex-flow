//! The history of executions (docs/architecture/executions.md).
//!
//! An execution starts when a node sends a message that does not come from another message. It
//! follows the delivery token of the messages ([`Delivery`]), never a property of a message, and it
//! ends when the last copy of its messages is dropped.
//!
//! The flows only change a record in memory. One thread writes the ended ones to
//! `<userDir>/executions/`, one JSON line each.

mod web;

#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use indexmap::IndexMap;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::credentials::Credentials;
use super::engine::Engine;
use super::model::{Delivery, Envelope, FlowsElement, Msg, MsgHandle, Variant};
use super::nodes::{BaseFlowNodeState, FlowNodeBehavior};
use crate::PnexFlowError;
use crate::runtime::model::ElementId;

/// The executions in memory: the running ones, and the ended ones that are not on the disk yet.
const MAX_RUNNING: usize = 1000;
/// The start messages of these executions, as JSON text.
const MAX_HELD_BYTES: usize = 16 * 1024 * 1024;
const MAX_ERROR_CHARS: usize = 1000;
const REDACTED: &str = "[redacted]";
/// How often the writer deletes what is too old when nothing happens.
const EXPIRE_EVERY: Duration = Duration::from_secs(60);

/// `[runtime.executions]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    /// The ids of the flows to record. Empty: all of them.
    pub flows: Vec<String>,
    pub max_count: usize,
    /// Seconds.
    pub max_age: u64,
    /// Bytes on the disk.
    pub max_size: usize,
    /// Bytes of a start message, as JSON text.
    pub max_msg_size: usize,
    /// The names of the properties whose value is not recorded.
    pub redact: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let redact = "password passwd pass secret clientSecret token accessToken refreshToken idToken apiKey \
                      privateKey authorization cookie setCookie";
        Self {
            enabled: false,
            flows: Vec::new(),
            max_count: 1000,
            max_age: 7 * 24 * 3600,
            max_size: 10 * 1024 * 1024,
            max_msg_size: 64 * 1024,
            redact: redact.split_whitespace().map(str::to_owned).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Running,
    Success,
    Error,
    /// The runtime or a node stopped before the end.
    Stopped,
}

/// Why an execution cannot run again: its start message is not whole in the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Blocked {
    /// More than `max_msg_size`: the message is not in the record.
    Size,
    /// A value that JSON cannot hold: a date, a regular expression, an `Error`, `NaN`.
    Type,
    /// `msg.req` and `msg.res`: the HTTP request is over.
    Request,
    Redacted,
    /// The message had a credential of a node.
    Credential,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeInfo {
    pub id: ElementId,
    #[serde(rename = "type")]
    pub type_: String,
    pub name: String,
}

/// What one node did in an execution. The times are microseconds after the start.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    #[serde(flatten)]
    pub node: NodeInfo,
    /// The messages that the node received.
    pub count: u64,
    /// The first message that it received, and the last one that it finished.
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    /// The first error of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A `catch` node got this error.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub caught: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: ElementId,
    /// The tab, also for a node in a subflow.
    pub flow: ElementId,
    pub flow_label: String,
    /// The start node, and the output port of the start message.
    pub node: NodeInfo,
    pub port: usize,
    /// Milliseconds since 1970.
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    pub status: Status,
    /// The first error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Blocked>,
    /// The execution that this one repeats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerun_of: Option<ElementId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg: Option<Value>,
}

/// A line without its nodes and its message: the list does not keep them in memory.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    id: ElementId,
    flow: ElementId,
    flow_label: String,
    node: NodeInfo,
    port: usize,
    start: u64,
    end: Option<u64>,
    status: Status,
    error: Option<String>,
    blocked: Option<Blocked>,
    rerun_of: Option<ElementId>,
}

impl From<Summary> for Record {
    fn from(s: Summary) -> Self {
        Record {
            id: s.id,
            flow: s.flow,
            flow_label: s.flow_label,
            node: s.node,
            port: s.port,
            start: s.start,
            end: s.end,
            status: s.status,
            error: s.error,
            blocked: s.blocked,
            rerun_of: s.rerun_of,
            nodes: Vec::new(),
            msg: None,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn info(base: &BaseFlowNodeState) -> NodeInfo {
    NodeInfo { id: base.id, type_: base.type_str.to_owned(), name: base.name.clone() }
}

#[derive(Debug)]
struct State {
    record: Record,
    steps: IndexMap<ElementId, Step>,
    msg: Option<String>,
    interrupted: bool,
}

/// One execution, shared by all the copies of its messages.
#[derive(Debug)]
pub struct Execution {
    began: Instant,
    /// The number of stops of the engine before the start.
    epoch: u64,
    recorder: Weak<Recorder>,
    /// `None`: this execution is not recorded. Its messages have a token all the same, so that the
    /// next node does not start another execution.
    state: Option<Mutex<State>>,
}

impl Execution {
    fn change(&self, change: impl FnOnce(&mut State, u64)) {
        if let Some(state) = &self.state {
            let mut state = lock(state);
            if state.record.status == Status::Running {
                change(&mut state, self.began.elapsed().as_micros() as u64);
            }
        }
    }

    fn received(&self, base: &BaseFlowNodeState) {
        self.change(|state, now| {
            let new = || Step { node: info(base), count: 0, start: now, end: None, error: None, caught: false };
            state.steps.entry(base.id).or_insert_with(new).count += 1;
        });
    }

    fn completed(&self, base: &BaseFlowNodeState) {
        self.change(|state, now| {
            if let Some(step) = state.steps.get_mut(&base.id) {
                step.end = Some(now);
            }
        });
    }

    fn failed(&self, base: &BaseFlowNodeState, error: &str, caught: bool) {
        let cancelled = self.recorder.upgrade().is_some_and(|r| r.is_stopping(self.epoch));
        self.change(|state, now| {
            if cancelled {
                state.interrupted = true;
                return;
            }
            let error: String = error.chars().take(MAX_ERROR_CHARS).collect();
            let new = || Step { node: info(base), count: 0, start: now, end: None, error: None, caught: false };
            let step = state.steps.entry(base.id).or_insert_with(new);
            step.end = Some(now);
            if step.error.is_none() {
                step.error = Some(error.clone());
                step.caught = caught;
            }
            state.record.error.get_or_insert(error);
        });
    }

    /// A message of this execution is lost: its node stopped.
    pub(crate) fn interrupt(&self) {
        self.change(|state, _| state.interrupted = true);
    }

    fn finish(self: &Arc<Self>) {
        let Some(recorder) = self.recorder.upgrade() else { return };
        let stopping = recorder.is_stopping(self.epoch);
        let mut ended = false;
        self.change(|state, _| {
            ended = true;
            state.record.end = Some(now_ms());
            state.record.status = match () {
                _ if state.record.error.is_some() => Status::Error,
                _ if state.interrupted || stopping => Status::Stopped,
                _ => Status::Success,
            };
        });
        if ended {
            recorder.send(Job::Write(self.clone()));
        }
    }
}

/// The execution of a message, when the engine of the node records.
async fn of(base: &BaseFlowNodeState, msg: &MsgHandle) -> Option<Arc<Execution>> {
    base.executions.as_ref()?;
    msg.read().await.delivery()?.execution().cloned()
}

pub(crate) async fn received(base: &BaseFlowNodeState, msg: &MsgHandle) {
    if let Some(execution) = of(base, msg).await {
        execution.received(base);
    }
}

pub(crate) async fn completed(base: &BaseFlowNodeState, msg: &MsgHandle) {
    if let Some(execution) = of(base, msg).await {
        execution.completed(base);
    }
}

/// The token that keeps the execution of a failed message open while its `catch` nodes get it.
pub(crate) async fn token(base: &BaseFlowNodeState, msg: Option<&MsgHandle>) -> Option<Delivery> {
    base.executions.as_ref()?;
    match msg {
        Some(msg) => msg.read().await.delivery().cloned(),
        None => Delivery::current(),
    }
}

pub(crate) fn failed(base: &BaseFlowNodeState, token: Option<Delivery>, error: &str, caught: bool) {
    if let Some(execution) = token.as_ref().and_then(Delivery::execution) {
        execution.failed(base, error, caught);
    }
}

/// Start an execution when `envelope` does not come from another message.
pub(crate) async fn begin<B: FlowNodeBehavior + ?Sized>(node: &B, envelope: &Envelope) {
    let base = node.get_base();
    let Some(recorder) = base.executions.as_ref().and_then(Weak::upgrade) else { return };
    if base.ports.get(envelope.port).is_none_or(|port| port.wires().is_empty()) {
        return;
    }
    if envelope.msg.read().await.delivery().is_none_or(|d| d.execution().is_none()) {
        recorder.begin(node, envelope, None).await;
    }
}

enum Job {
    Write(Arc<Execution>),
    Flush(tokio::sync::oneshot::Sender<()>),
}

/// What the flows, the Admin API and the writer share.
#[derive(Debug)]
struct Shared {
    settings: Settings,
    redact: HashSet<String>,
    dir: PathBuf,
    running: Mutex<HashMap<ElementId, Arc<Execution>>>,
    held: AtomicUsize,
    dropped: AtomicU64,
    credentials: Arc<Mutex<Credentials>>,
    /// A rotation must not happen between the two opens of a reader.
    files: Mutex<()>,
}

/// The recorder of one engine.
#[derive(Debug)]
pub struct Recorder {
    shared: Arc<Shared>,
    flows: HashSet<ElementId>,
    stopping: AtomicBool,
    epoch: AtomicU64,
    jobs: Option<mpsc::Sender<Job>>,
    writer: Option<std::thread::JoinHandle<()>>,
}

/// The end of the window where the engine stops nodes.
pub(crate) struct StopWindow(Option<Arc<Recorder>>);

impl Drop for StopWindow {
    fn drop(&mut self) {
        if let Some(recorder) = &self.0 {
            recorder.stopping.store(false, Ordering::SeqCst);
        }
    }
}

impl Recorder {
    /// The recorder of the configuration, or `None` when the history is off.
    pub(crate) fn from_config(
        cfg: Option<&config::Config>,
        credentials: &Arc<Mutex<Credentials>>,
    ) -> crate::Result<Option<Arc<Self>>> {
        let Some(cfg) = cfg else { return Ok(None) };
        let settings = match cfg.get::<Settings>("runtime.executions") {
            Ok(settings) if settings.enabled => settings,
            Ok(_) | Err(config::ConfigError::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let wrong = |text: String| anyhow::Error::from(PnexFlowError::Configuration).context(text);
        if settings.max_count < 2 || settings.max_age == 0 || settings.max_msg_size > settings.max_size / 4 {
            return Err(wrong(
                "`runtime.executions`: `max_count` must be 2 or more, `max_age` more than 0, and `max_msg_size` \
                 a quarter of `max_size` or less"
                    .to_owned(),
            ));
        }
        if cfg.get_bool("web.readOnly").unwrap_or(false) {
            return Err(wrong("`runtime.executions` writes files, so it cannot be on with `readOnly`".to_owned()));
        }
        let home = cfg
            .get_string("home_dir")
            .map_err(|_| wrong("`runtime.executions` needs a user directory (`home_dir`)".to_owned()))?;
        let flows = settings
            .flows
            .iter()
            .map(|id| id.parse().map_err(|_| wrong(format!("`runtime.executions.flows`: `{id}` is not a flow id"))))
            .collect::<Result<_, _>>()?;

        let dir = Path::new(&home).join("executions");
        let log = Log::open(&dir, &settings)
            .with_context(|| format!("`runtime.executions`: cannot open the history in {}", dir.display()))?;
        let shared = Arc::new(Shared {
            redact: settings.redact.iter().map(|name| plain(name)).collect(),
            settings,
            dir,
            running: Default::default(),
            held: Default::default(),
            dropped: Default::default(),
            credentials: credentials.clone(),
            files: Default::default(),
        });
        let (jobs, queue) = mpsc::channel();
        let writer = {
            let shared = shared.clone();
            std::thread::Builder::new().name("executions".to_owned()).spawn(move || write_loop(&shared, log, queue))?
        };
        Ok(Some(Arc::new(Self {
            shared,
            flows,
            stopping: Default::default(),
            epoch: Default::default(),
            jobs: Some(jobs),
            writer: Some(writer),
        })))
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    fn is_stopping(&self, epoch: u64) -> bool {
        self.stopping.load(Ordering::SeqCst) && epoch < self.epoch.load(Ordering::SeqCst)
    }

    /// The engine stops nodes from here: an execution that ends now did not reach its end.
    pub(crate) fn stop_begins(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.stopping.store(true, Ordering::SeqCst);
    }

    /// [`Self::stop_begins`], until the end of a partial deploy.
    pub(crate) fn stop_window(recorder: Option<&Arc<Self>>) -> StopWindow {
        if let Some(recorder) = recorder {
            recorder.stop_begins();
        }
        StopWindow(recorder.cloned())
    }

    pub(crate) fn started(&self) {
        self.stopping.store(false, Ordering::SeqCst);
    }

    /// All the nodes are stopped: end the executions that wait in them.
    fn end_all(&self) {
        let running: Vec<_> = lock(&self.shared.running).values().cloned().collect();
        for execution in running {
            execution.interrupt();
            execution.finish();
        }
    }

    /// End all the executions, then wait until they are in the file.
    pub(crate) async fn stopped(&self) {
        self.end_all();
        let (done, written) = tokio::sync::oneshot::channel();
        self.send(Job::Flush(done));
        let _ = written.await;
    }

    async fn begin<B: FlowNodeBehavior + ?Sized>(
        self: &Arc<Self>,
        node: &B,
        envelope: &Envelope,
        rerun_of: Option<ElementId>,
    ) -> Option<ElementId> {
        let mut msg = envelope.msg.write().await;
        // The same message can go to two ports at the same time.
        if msg.delivery().is_some_and(|d| d.execution().is_some()) {
            return None;
        }
        let state = self.record(node, envelope.port, &msg, rerun_of);
        let id = state.as_ref().map(|s| s.record.id);
        let execution = Arc::new(Execution {
            began: Instant::now(),
            epoch: self.epoch.load(Ordering::SeqCst),
            recorder: Arc::downgrade(self),
            state: state.map(Mutex::new),
        });
        if let Some(id) = id {
            lock(&self.shared.running).insert(id, execution.clone());
        }
        let source = msg.delivery().cloned();
        msg.set_delivery(Delivery::of_execution(execution.clone(), move || {
            execution.finish();
            drop(source);
        }));
        id
    }

    fn record<B: FlowNodeBehavior + ?Sized>(
        &self,
        node: &B,
        port: usize,
        msg: &Msg,
        rerun_of: Option<ElementId>,
    ) -> Option<State> {
        let tab = node.flow()?.get_path();
        let flow: ElementId = tab.split('/').next()?.parse().ok()?;
        if !self.flows.is_empty() && !self.flows.contains(&flow) {
            return None;
        }
        let (text, blocked) = write_msg(msg, self.shared.settings.max_msg_size);
        let size = text.as_ref().map_or(0, String::len);
        if lock(&self.shared.running).len() >= MAX_RUNNING
            || self.shared.held.load(Ordering::Relaxed) + size > MAX_HELD_BYTES
        {
            self.shared.drop_one("too many executions run at the same time");
            return None;
        }
        self.shared.held.fetch_add(size, Ordering::Relaxed);
        let start = info(node.get_base());
        let step = Step { node: start.clone(), count: 1, start: 0, end: Some(0), error: None, caught: false };
        let label = node.engine().and_then(|e| e.get_flow(&flow)).map(|f| f.name().to_owned());
        Some(State {
            record: Record {
                id: Msg::generate_id(),
                flow,
                flow_label: label.unwrap_or_default(),
                node: start,
                port,
                start: now_ms(),
                end: None,
                status: Status::Running,
                error: None,
                blocked,
                rerun_of,
                nodes: Vec::new(),
                msg: None,
            },
            steps: IndexMap::from([(node.id(), step)]),
            msg: text,
            interrupted: false,
        })
    }

    /// The executions that were not recorded or not written since the start.
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// The last executions, the newest first, without their nodes and messages. It reads the files.
    pub fn list(&self, flow: Option<ElementId>, status: Option<Status>, limit: usize) -> crate::Result<Vec<Record>> {
        let mut found: HashMap<ElementId, Record> = HashMap::new();
        let mut keep = |record: Record| {
            if flow.is_none_or(|f| f == record.flow) && status.is_none_or(|s| s == record.status) {
                found.insert(record.id, record);
            }
        };
        // The memory first: an execution that ends meanwhile is then in the file too.
        let secrets = self.shared.secrets();
        let running: Vec<_> = lock(&self.shared.running).values().cloned().collect();
        for record in running.iter().filter_map(|e| self.shared.sealed(e, &secrets)) {
            keep(Record { nodes: Vec::new(), msg: None, ..record });
        }
        self.shared.read_lines(|line| {
            if let Ok(summary) = serde_json::from_slice::<Summary>(line) {
                keep(summary.into());
            }
            true
        })?;
        let mut found: Vec<_> = found.into_values().collect();
        found.sort_by_key(|r| (std::cmp::Reverse(r.start), r.id));
        found.truncate(limit);
        Ok(found)
    }

    /// One execution, with its nodes and its start message. It reads the files.
    pub fn get(&self, id: ElementId) -> crate::Result<Option<Record>> {
        let running = lock(&self.shared.running).get(&id).cloned();
        if let Some(execution) = running {
            return Ok(self.shared.sealed(&execution, &self.shared.secrets()));
        }
        let (mut found, text) = (None, id.to_string());
        self.shared.read_lines(|line| {
            // A cheap test before the parser: the line of another execution can have the id too.
            if line.windows(text.len()).any(|w| w == text.as_bytes()) {
                found = serde_json::from_slice::<Record>(line).ok().filter(|r| r.id == id);
            }
            found.is_none()
        })?;
        Ok(found)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // The engine is gone without a stop. `finish` cannot upgrade its `Weak` any more.
        let running: Vec<_> = lock(&self.shared.running).values().cloned().collect();
        for execution in running {
            let mut ended = false;
            execution.change(|state, _| {
                ended = true;
                state.record.end = Some(now_ms());
                state.record.status = if state.record.error.is_some() { Status::Error } else { Status::Stopped };
            });
            if ended {
                self.send(Job::Write(execution));
            }
        }
        self.jobs = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// `api_key`, `apiKey` and `API-Key` are the same name.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Remove the redacted properties and the credentials.
fn clean(value: &mut Value, names: &HashSet<String>, secrets: &[String], blocked: &mut Option<Blocked>) {
    match value {
        Value::String(text) => {
            if hide(text, secrets) {
                blocked.get_or_insert(Blocked::Credential);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| clean(v, names, secrets, blocked)),
        Value::Object(map) => {
            // A credential can also be the name of a property.
            if map.keys().any(|name| secrets.iter().any(|s| name.contains(s.as_str()))) {
                *value = REDACTED.into();
                blocked.get_or_insert(Blocked::Credential);
                return;
            }
            for (name, value) in map.iter_mut() {
                if names.contains(&plain(name)) && !value.is_null() {
                    *value = REDACTED.into();
                    blocked.get_or_insert(Blocked::Redacted);
                } else {
                    clean(value, names, secrets, blocked);
                }
            }
        }
        _ => {}
    }
}

fn hide(text: &mut String, secrets: &[String]) -> bool {
    let mut found = false;
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        if text.contains(secret.as_str()) {
            *text = text.replace(secret.as_str(), REDACTED);
            found = true;
        }
    }
    found
}

impl Shared {
    fn drop_one(&self, why: &str) {
        if self.dropped.fetch_add(1, Ordering::Relaxed) == 0 {
            crate::runtime::red_log::warn(format!("The history of executions is not complete: {why}"));
        }
    }

    fn secrets(&self) -> Vec<String> {
        lock(&self.credentials).secrets()
    }

    /// The record as the disk and the Admin API get it.
    fn sealed(&self, execution: &Execution, secrets: &[String]) -> Option<Record> {
        let (mut record, msg) = {
            let state = lock(execution.state.as_ref()?);
            let nodes = state.steps.values().cloned().collect();
            (Record { nodes, ..state.record.clone() }, state.msg.clone())
        };
        record.msg = msg.and_then(|text| serde_json::from_str(&text).ok());
        if let Some(msg) = &mut record.msg {
            clean(msg, &self.redact, secrets, &mut record.blocked);
        }
        let errors = record.nodes.iter_mut().filter_map(|n| n.error.as_mut()).chain(record.error.as_mut());
        errors.for_each(|text| {
            hide(text, secrets);
        });
        Some(record)
    }

    /// Give the lines of the two files, the old ones first, until `each` returns `false`. The last
    /// line can be cut (a crash, or a write that is not finished): the parser refuses it.
    fn read_lines(&self, mut each: impl FnMut(&[u8]) -> bool) -> std::io::Result<()> {
        let files = {
            let _no_rotation = lock(&self.files);
            [File::open(self.dir.join(OLD)), File::open(self.dir.join(CURRENT))]
        };
        for file in files {
            let mut file = match file {
                Ok(file) => BufReader::new(file),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let mut line = Vec::new();
            while file.read_until(b'\n', &mut line)? > 0 {
                if !each(&line) {
                    return Ok(());
                }
                line.clear();
            }
        }
        Ok(())
    }
}

const CURRENT: &str = "executions.jsonl";
const OLD: &str = "executions.1.jsonl";

/// Two files. The current one takes half of each limit, then it replaces the old one: the history
/// keeps between a half and all of each limit.
#[derive(Debug)]
struct Log {
    dir: PathBuf,
    file: File,
    size: usize,
    count: usize,
    /// The end of the first execution of each file, in milliseconds since 1970.
    first: Option<u64>,
    old_first: Option<u64>,
    /// The last line has no end: a crash or a full disk cut it.
    cut: bool,
    /// Another engine must not write the same files. The system frees it with the process.
    _lock: File,
}

fn open_private(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    // Windows cannot lock a file that is open only to append.
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn end_of(line: &[u8]) -> Option<u64> {
    serde_json::from_slice::<Summary>(line).ok()?.end
}

impl Log {
    fn open(dir: &Path, settings: &Settings) -> crate::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let lock = open_private(&dir.join("lock"))?;
        lock.try_lock().map_err(|e| anyhow::anyhow!("another Engine uses it ({e})"))?;
        let old_first = match File::open(dir.join(OLD)) {
            Ok(file) => BufReader::new(file).split(b'\n').map_while(Result::ok).find_map(|line| end_of(&line)),
            Err(_) => None,
        };
        let (mut size, mut count, mut first, mut cut) = (0, 0, None, false);
        if let Ok(file) = File::open(dir.join(CURRENT)) {
            let mut file = BufReader::new(file);
            let mut line = Vec::new();
            while file.read_until(b'\n', &mut line)? > 0 {
                size += line.len();
                count += 1;
                first = first.or_else(|| end_of(&line));
                cut = line.last() != Some(&b'\n');
                line.clear();
            }
        }
        let file = open_private(&dir.join(CURRENT))?;
        let mut log = Log { dir: dir.to_owned(), file, size, count, first, old_first, cut, _lock: lock };
        log.expire(settings, &Mutex::new(()))?;
        Ok(log)
    }

    fn write(&mut self, line: &[u8], end: u64, settings: &Settings, files: &Mutex<()>) -> std::io::Result<()> {
        if self.count > 0 && (self.count >= settings.max_count / 2 || self.size + line.len() > settings.max_size / 2) {
            self.rotate(files)?;
        }
        if self.cut {
            self.file.write_all(b"\n")?;
            self.size += 1;
        }
        self.cut = true;
        self.file.write_all(line)?;
        self.cut = false;
        self.size += line.len();
        self.count += 1;
        self.first.get_or_insert(end);
        Ok(())
    }

    fn rotate(&mut self, files: &Mutex<()>) -> std::io::Result<()> {
        let _no_reader = lock(files);
        std::fs::rename(self.dir.join(CURRENT), self.dir.join(OLD))?;
        self.old_first = self.first.take();
        (self.size, self.count, self.cut) = (0, 0, false);
        self.file = open_private(&self.dir.join(CURRENT))?;
        Ok(())
    }

    /// Delete what is older than `max_age`.
    fn expire(&mut self, settings: &Settings, files: &Mutex<()>) -> std::io::Result<()> {
        let older = |first: Option<u64>, seconds: u64| {
            first.is_some_and(|t| now_ms().saturating_sub(t) >= seconds.saturating_mul(1000))
        };
        if older(self.old_first, settings.max_age) {
            let _no_reader = lock(files);
            std::fs::remove_file(self.dir.join(OLD))?;
            self.old_first = None;
        }
        if older(self.first, settings.max_age.div_ceil(2)) {
            self.rotate(files)?;
            // The runtime was off for a long time.
            if older(self.old_first, settings.max_age) {
                std::fs::remove_file(self.dir.join(OLD))?;
                self.old_first = None;
            }
        }
        Ok(())
    }
}

fn write_loop(shared: &Shared, mut log: Log, queue: mpsc::Receiver<Job>) {
    let mut failing = false;
    let mut expired = Instant::now();
    let wait = EXPIRE_EVERY.min(Duration::from_secs(shared.settings.max_age.div_ceil(2)));
    loop {
        let mut result = Ok(());
        match queue.recv_timeout(wait) {
            Ok(Job::Write(execution)) => {
                if let Some(record) = shared.sealed(&execution, &shared.secrets()) {
                    result = write_record(shared, &mut log, &record);
                    if let Some(state) = &execution.state {
                        let size = lock(state).msg.as_ref().map_or(0, String::len);
                        shared.held.fetch_sub(size, Ordering::Relaxed);
                    }
                    lock(&shared.running).remove(&record.id);
                }
            }
            Ok(Job::Flush(done)) => {
                let _ = done.send(());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if expired.elapsed() >= wait {
            expired = Instant::now();
            result = result.and(log.expire(&shared.settings, &shared.files));
        }
        if let Err(e) = &result
            && !failing
        {
            crate::runtime::red_log::error(format!("Cannot write the history in {}: {e}", log.dir.display()));
        }
        failing = result.is_err();
    }
}

fn write_record(shared: &Shared, log: &mut Log, record: &Record) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    let result = if line.len() > shared.settings.max_size / 2 {
        Err(std::io::Error::other("an execution is larger than a half of `max_size`"))
    } else {
        log.write(&line, record.end.unwrap_or_default(), &shared.settings, &shared.files)
    };
    if result.is_err() {
        shared.drop_one("an execution was not written");
    }
    result
}

/// JSON text that stops at a size.
struct Limited(Vec<u8>, usize);

impl Write for Limited {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + data.len() > self.1 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A value of a message. `Variant` reads a Buffer in this form back as a Buffer. `lossy` tells that
/// the text does not give the same value again.
struct Stored<'a> {
    value: &'a Variant,
    lossy: &'a Cell<bool>,
}

impl Serialize for Stored<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let lossy = self.lossy;
        match self.value {
            Variant::Bytes(bytes) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "Buffer")?;
                map.serialize_entry("data", bytes)?;
                map.end()
            }
            Variant::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                items.iter().try_for_each(|value| seq.serialize_element(&Stored { value, lossy }))?;
                seq.end()
            }
            Variant::Object(object) => {
                let mut map = serializer.serialize_map(Some(object.len()))?;
                for (name, value) in object {
                    map.serialize_entry(name, &Stored { value, lossy })?;
                }
                map.end()
            }
            value => {
                if matches!(value, Variant::Date(_) | Variant::Regexp(_) | Variant::NonFinite(_) | Variant::Error(_)) {
                    lossy.set(true);
                }
                value.serialize(serializer)
            }
        }
    }
}

struct StoredMsg<'a>(&'a Msg, &'a Cell<bool>);

impl Serialize for StoredMsg<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        for (name, value) in self.0.as_variant_object() {
            if !is_request(name) {
                map.serialize_entry(name, &Stored { value, lossy: self.1 })?;
            }
        }
        map.end()
    }
}

/// `msg.req` and `msg.res` of an `http in` node.
fn is_request(name: &str) -> bool {
    matches!(name, "req" | "res")
}

fn write_msg(msg: &Msg, limit: usize) -> (Option<String>, Option<Blocked>) {
    let lossy = Cell::new(false);
    let mut text = Limited(Vec::new(), limit);
    let written = serde_json::to_writer(&mut text, &StoredMsg(msg, &lossy)).is_ok();
    let blocked = if msg.as_variant_object().keys().any(|name| is_request(name)) {
        Some(Blocked::Request)
    } else if !written {
        Some(Blocked::Size)
    } else if lossy.get() || msg.link_call_stack.is_some() {
        Some(Blocked::Type)
    } else {
        None
    };
    text.0.shrink_to_fit();
    (written.then(|| String::from_utf8(text.0).ok()).flatten(), blocked)
}

/// Why an execution does not run again.
#[derive(Debug, thiserror::Error)]
pub enum RerunError {
    #[error("this execution is not in the history")]
    NotFound,
    #[error("this execution is not finished")]
    Running,
    #[error("the start message is not complete in the history ({})", serde_json::to_value(.0).unwrap_or_default().as_str().unwrap_or_default())]
    Blocked(Blocked),
    #[error("the start node is not deployed, or it is disabled")]
    NoNode,
    #[error("the flows are stopped")]
    Stopped,
    #[error("the history does not record this flow now, or too many executions run")]
    NotRecorded,
    #[error("the history cannot be read: {0}")]
    Read(String),
}

impl Engine {
    /// Send the start message of an execution again, from its start node, in the flows of now.
    pub async fn rerun_execution(&self, id: ElementId) -> Result<ElementId, RerunError> {
        let recorder = self.executions().cloned().ok_or(RerunError::NotFound)?;
        let reader = recorder.clone();
        let record = tokio::task::spawn_blocking(move || reader.get(id))
            .await
            .map_err(|e| RerunError::Read(e.to_string()))?
            .map_err(|e| RerunError::Read(e.to_string()))?
            .ok_or(RerunError::NotFound)?;
        if record.status == Status::Running {
            return Err(RerunError::Running);
        }
        if let Some(blocked) = record.blocked {
            return Err(RerunError::Blocked(blocked));
        }
        let msg = record.msg.and_then(|msg| Msg::deserialize(msg).ok()).ok_or(RerunError::Blocked(Blocked::Type))?;
        if !self.is_running() {
            return Err(RerunError::Stopped);
        }
        let node = self
            .find_flow_node_by_id(&record.node.id)
            .filter(|n| n.type_str() == record.node.type_ && !n.is_disabled())
            .filter(|n| n.get_base().ports.get(record.port).is_some_and(|port| !port.wires().is_empty()))
            .ok_or(RerunError::NoNode)?;
        let envelope = Envelope { port: record.port, msg: MsgHandle::new(msg) };
        let new_id = recorder.begin(node.as_ref(), &envelope, Some(id)).await.ok_or(RerunError::NotRecorded)?;
        // A task of its own: the client can go away while a full queue makes the send wait.
        let stop = self.stop_token().await;
        tokio::spawn(async move {
            let token = envelope.msg.read().await.delivery().cloned();
            if let Err(e) = node.fan_out_one(envelope, stop).await {
                failed(node.get_base(), token, &e.to_string(), false);
            }
        });
        Ok(new_id)
    }
}
