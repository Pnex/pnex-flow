use super::*;
use crate::runtime::engine::DeploymentType;
use crate::runtime::registry::RegistryBuilder;
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// A user directory that goes with the test.
struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Home {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("pnex-flow-executions-{}", crate::utils::generate_str_uid()));
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn config(&self, mut executions: Value) -> config::Config {
        executions["enabled"] = json!(executions.get("enabled") != Some(&json!(false)));
        // A JSON scalar or list is TOML too. `Config::try_from` loses an empty list.
        let lines: String = executions.as_object().unwrap().iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        let text = format!("home_dir = {:?}\n[runtime.executions]\n{lines}", self.0);
        config::Config::builder().add_source(config::File::from_str(&text, config::FileFormat::Toml)).build().unwrap()
    }

    fn try_engine(&self, nodes: Value, executions: Value, credentials: Value) -> crate::Result<Engine> {
        let registry = RegistryBuilder::default().build().unwrap();
        Engine::with_json_and_credentials(&registry, tab(nodes), credentials, Some(self.config(executions)))
    }

    async fn start(&self, nodes: Value, executions: Value) -> Engine {
        let engine = self.try_engine(nodes, executions, json!({})).unwrap();
        engine.start().await.unwrap();
        engine
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("executions").join(name)).unwrap_or_default()
    }
}

/// The nodes in the tab 100. A node with a `z` keeps it.
fn tab(nodes: Value) -> Value {
    let mut flows = vec![json!({"id": "100", "type": "tab", "label": "Main"})];
    for mut node in nodes.as_array().unwrap().clone() {
        if node.get("z").is_none() && !matches!(node["type"].as_str(), Some("subflow" | "tab" | "mqtt-broker")) {
            node["z"] = "100".into();
        }
        flows.push(node);
    }
    Value::Array(flows)
}

/// An `inject` node 1 that sends `value` to node 2.
fn inject(value: Value) -> Value {
    json!({"id": "1", "type": "inject", "name": "start", "wires": [["2"]],
           "props": [{"p": "payload", "v": value.to_string(), "vt": "json"}]})
}

fn sink(id: &str) -> Value {
    json!({"id": id, "type": "junction", "wires": [[]]})
}

async fn press(engine: &Engine) {
    let msg = MsgHandle::new(Msg::default());
    engine.inject_msg(&"1".parse().unwrap(), msg, CancellationToken::new()).await.unwrap();
}

fn all(engine: &Engine) -> Vec<Record> {
    let recorder = engine.executions().unwrap();
    let list = recorder.list(None, None, usize::MAX).unwrap();
    list.into_iter().map(|r| recorder.get(r.id).unwrap().unwrap()).collect()
}

/// The executions, once `count` of them are finished and nothing runs.
async fn ended(engine: &Engine, count: usize) -> Vec<Record> {
    for _ in 0..1000 {
        let found = all(engine);
        if found.len() >= count && found.iter().all(|r| r.status != Status::Running) {
            // Nothing more must come.
            tokio::time::sleep(Duration::from_millis(50)).await;
            let found = all(engine);
            assert_eq!(found.len(), count, "{found:#?}");
            return found;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no {count} finished executions: {:#?}", all(engine));
}

async fn one(engine: &Engine) -> Record {
    press(engine).await;
    ended(engine, 1).await.remove(0)
}

fn step<'a>(record: &'a Record, id: &str) -> &'a Step {
    let id: ElementId = id.parse().unwrap();
    record.nodes.iter().find(|n| n.node.id == id).unwrap_or_else(|| panic!("no node {id} in {record:#?}"))
}

#[tokio::test]
async fn split_and_join_are_one_execution() {
    let home = Home::new();
    let nodes = json!([
        inject(json!([1, 2, 3])),
        {"id": "2", "type": "split", "wires": [["3"]]},
        {"id": "3", "type": "junction", "wires": [["4"]]},
        {"id": "4", "type": "join", "wires": [["5"]]},
        sink("5")
    ]);
    let engine = home.start(nodes, json!({})).await;
    let record = one(&engine).await;
    assert_eq!(record.status, Status::Success);
    assert_eq!((record.flow, record.flow_label.as_str()), ("100".parse().unwrap(), "Main"));
    assert_eq!((record.node.type_.as_str(), record.node.name.as_str()), ("inject", "start"));
    assert_eq!(record.msg.as_ref().unwrap()["payload"], json!([1, 2, 3]));
    let counts: Vec<_> = ["2", "3", "4", "5"].iter().map(|id| step(&record, id).count).collect();
    assert_eq!(counts, [1, 3, 3, 1]);
    assert!(record.nodes.iter().all(|n| n.end.is_some() && n.error.is_none()), "{record:#?}");
}

#[tokio::test]
async fn a_message_that_waits_keeps_the_execution_open() {
    let home = Home::new();
    let nodes = json!([
        inject(json!(1)),
        {"id": "2", "type": "delay", "pauseType": "delay", "timeout": "0.3", "timeoutUnits": "seconds", "wires": [["3"]]},
        sink("3")
    ]);
    let engine = home.start(nodes, json!({})).await;
    press(&engine).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let running = all(&engine);
    assert_eq!((running.len(), running[0].status, running[0].end), (1, Status::Running, None));
    assert!(matches!(engine.rerun_execution(running[0].id).await, Err(RerunError::Running)));
    let record = ended(&engine, 1).await.remove(0);
    assert_eq!(record.status, Status::Success);
    assert!(step(&record, "2").end.unwrap() >= 290_000, "{record:#?}");
}

#[tokio::test]
async fn a_fan_out_is_one_execution() {
    let home = Home::new();
    let mut start = inject(json!("x"));
    start["wires"] = json!([["2", "3", "4"]]);
    let engine = home.start(json!([start, sink("2"), sink("3"), sink("4")]), json!({})).await;
    let record = one(&engine).await;
    assert_eq!((record.status, record.nodes.len()), (Status::Success, 4));
}

#[tokio::test]
async fn a_link_call_is_one_execution_in_the_flow_of_its_start() {
    let home = Home::new();
    let nodes = json!([
        inject(json!(1)),
        {"id": "2", "type": "link call", "links": ["11"], "timeout": "5", "wires": [["3"]]},
        sink("3"),
        {"id": "200", "type": "tab", "label": "Other"},
        {"id": "11", "z": "200", "type": "link in", "links": [], "wires": [["12"]]},
        {"id": "12", "z": "200", "type": "link out", "mode": "return", "links": [], "wires": []}
    ]);
    let engine = home.start(nodes, json!({})).await;
    let record = one(&engine).await;
    assert_eq!((record.status, record.flow_label.as_str()), (Status::Success, "Main"));
    for id in ["2", "11", "12", "3"] {
        assert_eq!(step(&record, id).count, 1, "{id}");
    }
}

#[tokio::test]
async fn a_subflow_is_part_of_the_execution() {
    let home = Home::new();
    let nodes = json!([
        {"id": "50", "type": "subflow", "name": "S", "in": [{"wires": [{"id": "51"}]}],
         "out": [{"wires": [{"id": "51", "port": 0}]}]},
        {"id": "51", "z": "50", "type": "junction", "wires": [[]]},
        inject(json!(1)),
        {"id": "2", "type": "subflow:50", "wires": [["3"]]},
        sink("3")
    ]);
    let engine = home.start(nodes, json!({})).await;
    let record = one(&engine).await;
    assert_eq!((record.status, record.nodes.len()), (Status::Success, 4), "{record:#?}");
}

#[cfg(feature = "js")]
fn script(code: &str) -> Value {
    json!({"id": "2", "type": "function", "name": "work", "func": code, "outputs": 1, "wires": [["3"]]})
}

#[cfg(feature = "js")]
#[tokio::test]
async fn an_error_is_recorded_also_when_a_catch_node_gets_it() {
    for caught in [false, true] {
        let home = Home::new();
        let mut nodes = json!([inject(json!(1)), script("throw new Error('no luck');"), sink("3")]);
        if caught {
            nodes.as_array_mut().unwrap().push(json!({"id": "4", "type": "catch", "scope": null, "wires": [["3"]]}));
        }
        let engine = home.start(nodes, json!({})).await;
        let record = one(&engine).await;
        assert_eq!(record.status, Status::Error);
        assert!(record.error.as_ref().unwrap().contains("no luck"));
        let failed = step(&record, "2");
        assert!(failed.error.as_ref().unwrap().contains("no luck"));
        assert_eq!(failed.caught, caught);
        assert_eq!(record.nodes.iter().any(|n| n.node.type_ == "catch"), caught);
    }
}

/// The exit test of the lot: the flow fails, somebody repairs it, the same message runs again.
#[cfg(feature = "js")]
#[tokio::test]
async fn a_failed_execution_runs_again_in_the_repaired_flow() {
    let home = Home::new();
    let failing = json!([inject(json!({"order": 7})), script("throw new Error('no');"), sink("3")]);
    let engine = home.start(failing, json!({})).await;
    let failed = one(&engine).await;
    let registry = RegistryBuilder::default().build().unwrap();
    // The payload of the `inject` node changes too: the recorded one must run.
    let repaired = tab(json!([inject(json!("new")), script("return msg;"), sink("3")]));
    engine.deploy_flows(repaired, &registry, None, DeploymentType::Full).await.unwrap();
    let id = engine.rerun_execution(failed.id).await.unwrap();
    let records = ended(&engine, 2).await;
    let again = records.iter().find(|r| r.id == id).unwrap();
    assert_eq!((again.status, again.rerun_of), (Status::Success, Some(failed.id)));
    assert_eq!(again.msg, failed.msg);
    assert_eq!(step(again, "3").count, 1);

    // The start node goes away.
    engine.deploy_flows(tab(json!([sink("3")])), &registry, None, DeploymentType::Full).await.unwrap();
    assert!(matches!(engine.rerun_execution(failed.id).await, Err(RerunError::NoNode)));
    engine.stop().await.unwrap();
    assert!(matches!(engine.rerun_execution(failed.id).await, Err(RerunError::Stopped)));
    assert!(matches!(engine.rerun_execution(ElementId::new()).await, Err(RerunError::NotFound)));
}

/// The automatic retry of the docs: `catch`, a counter and `delay`, without a line of code in the runtime.
#[cfg(feature = "js")]
#[tokio::test]
async fn catch_and_delay_retry_a_node() {
    let home = Home::new();
    let nodes = json!([
        inject(json!(1)),
        script("const n = (context.get('n') || 0) + 1; context.set('n', n); if (n < 3) throw new Error('try ' + n); return msg;"),
        sink("3"),
        {"id": "4", "type": "catch", "scope": ["2"], "wires": [["5"]]},
        {"id": "5", "type": "function", "func": "msg.tries = (msg.tries || 0) + 1; delete msg.error; return msg.tries <= 3 ? msg : null;",
         "outputs": 1, "wires": [["6"]]},
        {"id": "6", "type": "delay", "pauseType": "delay", "timeout": "10", "timeoutUnits": "milliseconds", "wires": [["2"]]}
    ]);
    let engine = home.start(nodes, json!({})).await;
    let record = one(&engine).await;
    assert_eq!((step(&record, "2").count, step(&record, "3").count), (3, 1));
    assert_eq!((record.status, step(&record, "2").caught), (Status::Error, true));
}

#[tokio::test]
async fn a_stop_ends_what_waits_and_a_restart_keeps_the_history() {
    let home = Home::new();
    let nodes = json!([
        inject(json!(1)),
        {"id": "2", "type": "delay", "pauseType": "delay", "timeout": "60", "timeoutUnits": "seconds", "wires": [["3"]]},
        sink("3")
    ]);
    let engine = home.start(nodes.clone(), json!({})).await;
    press(&engine).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    engine.stop().await.unwrap();
    // The file is complete at the end of the stop.
    assert!(home.file(CURRENT).contains("\"stopped\""));
    let id = ended(&engine, 1).await[0].id;
    engine.start().await.unwrap();
    press(&engine).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // A partial deploy that replaces the node.
    let registry = RegistryBuilder::default().build().unwrap();
    let mut changed = nodes.clone();
    changed[1]["timeout"] = "61".into();
    engine.deploy_flows(tab(changed), &registry, None, DeploymentType::Nodes).await.unwrap();
    let records = ended(&engine, 2).await;
    assert!(records.iter().all(|r| r.status == Status::Stopped), "{records:#?}");

    // An engine that goes away without a stop also writes what runs.
    press(&engine).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(engine);
    let engine = home.start(nodes, json!({})).await;
    assert!(ended(&engine, 3).await.iter().all(|r| r.status == Status::Stopped));
    // The history of the last run can run again.
    let again = engine.rerun_execution(id).await.unwrap();
    assert_eq!(engine.executions().unwrap().get(again).unwrap().unwrap().status, Status::Running);
}

#[tokio::test]
async fn a_cut_line_does_not_hide_the_others() {
    let home = Home::new();
    let nodes = json!([inject(json!(1)), sink("2")]);
    let engine = home.start(nodes.clone(), json!({})).await;
    one(&engine).await;
    engine.stop().await.unwrap();
    drop(engine);
    let path = home.0.join("executions").join(CURRENT);
    open_private(&path).unwrap().write_all(b"{\"id\":\"12\",\"flo").unwrap();
    let engine = home.start(nodes, json!({})).await;
    assert_eq!(all(&engine).len(), 1);
    press(&engine).await;
    ended(&engine, 2).await;
}

#[tokio::test]
async fn the_number_and_the_size_have_a_limit() {
    let home = Home::new();
    let nodes = json!([inject(json!("0123456789".repeat(100))), sink("2")]);
    let engine = home.start(nodes.clone(), json!({"max_count": 6})).await;
    for _ in 0..20 {
        press(&engine).await;
    }
    engine.stop().await.unwrap();
    let kept = all(&engine);
    assert!((3..=6).contains(&kept.len()), "{}", kept.len());
    assert!(kept.is_sorted_by_key(|r| std::cmp::Reverse(r.start)));
    drop(engine);

    let home = Home::new();
    let engine = home.start(nodes, json!({"max_size": 20_000, "max_msg_size": 5000})).await;
    for _ in 0..40 {
        press(&engine).await;
    }
    engine.stop().await.unwrap();
    let size = home.file(CURRENT).len() + home.file(OLD).len();
    assert!((10_000..=20_000).contains(&size), "{size}");
    assert_eq!(engine.executions().unwrap().dropped(), 0);
}

#[test]
fn the_age_has_a_limit() {
    let home = Home::new();
    let settings = Settings { max_age: 100, ..Default::default() };
    let line = |age: u64| {
        let node = NodeInfo { id: ElementId::new(), type_: "inject".into(), name: String::new() };
        let end = now_ms() - age * 1000;
        let record = Record {
            id: ElementId::new(),
            flow: ElementId::new(),
            flow_label: String::new(),
            node,
            port: 0,
            start: end,
            end: Some(end),
            status: Status::Success,
            error: None,
            blocked: None,
            rerun_of: None,
            nodes: Vec::new(),
            msg: None,
        };
        serde_json::to_string(&record).unwrap() + "\n"
    };
    let write = |name: &str, age: u64| std::fs::write(home.0.join(name), line(age)).unwrap();
    // Young enough: nothing changes.
    write(OLD, 90);
    write(CURRENT, 40);
    drop(Log::open(&home.0, &settings).unwrap());
    assert!(home.0.join(OLD).exists());
    // The old file goes, and the current one takes its place.
    write(OLD, 110);
    write(CURRENT, 60);
    let kept = std::fs::read_to_string(home.0.join(CURRENT)).unwrap();
    drop(Log::open(&home.0, &settings).unwrap());
    assert_eq!(std::fs::read_to_string(home.0.join(OLD)).unwrap(), kept);
    assert_eq!(std::fs::metadata(home.0.join(CURRENT)).unwrap().len(), 0);
    // The runtime was off for a long time: the two go.
    write(CURRENT, 500);
    drop(Log::open(&home.0, &settings).unwrap());
    assert!(!home.0.join(OLD).exists());
    assert_eq!(std::fs::metadata(home.0.join(CURRENT)).unwrap().len(), 0);
}

#[tokio::test]
async fn a_message_that_is_not_whole_does_not_run_again() {
    let big = inject(json!("x".repeat(3000)));
    // Not hexadecimal: the random ids of the file can contain `abc`.
    let secret = inject(json!({"user": {"Api-Key": "S3CRET", "name": "Ann"}, "token": null}));
    for (start, limits, blocked) in
        [(big, json!({"max_msg_size": 2000}), Blocked::Size), (secret.clone(), json!({}), Blocked::Redacted)]
    {
        let home = Home::new();
        let engine = home.start(json!([start, sink("2")]), limits).await;
        let record = one(&engine).await;
        assert_eq!(record.blocked, Some(blocked));
        assert!(matches!(engine.rerun_execution(record.id).await, Err(RerunError::Blocked(b)) if b == blocked));
        match blocked {
            Blocked::Size => assert_eq!(record.msg, None),
            _ => {
                let msg = record.msg.unwrap();
                assert_eq!(msg["payload"], json!({"user": {"Api-Key": REDACTED, "name": "Ann"}, "token": null}));
            }
        }
        engine.stop().await.unwrap();
        assert!(!home.file(CURRENT).contains("S3CRET") && !home.file(CURRENT).contains("xxxx"));
    }
    // The user takes the responsibility.
    let home = Home::new();
    let engine = home.start(json!([secret, sink("2")]), json!({"redact": []})).await;
    let record = one(&engine).await;
    assert_eq!(record.blocked, None);
}

#[cfg(feature = "js")]
#[tokio::test]
async fn a_credential_is_never_in_the_history() {
    let home = Home::new();
    let nodes = json!([
        {"id": "9", "type": "mqtt-broker", "broker": "127.0.0.1", "port": "1"},
        inject(json!({"note": "key S3CR\"ET here", "S3CR\"ET": 1})),
        script("throw new Error('refused S3CR\"ET for Ann');"),
        sink("3")
    ]);
    let credentials = json!({"9": {"user": "Ann", "password": "S3CR\"ET"}});
    let engine = home.try_engine(nodes, json!({}), credentials).unwrap();
    engine.start().await.unwrap();
    let record = one(&engine).await;
    assert_eq!(record.blocked, Some(Blocked::Credential));
    assert!(record.error.as_ref().unwrap().contains("refused [redacted] for Ann"), "{record:#?}");
    engine.stop().await.unwrap();
    let file = home.file(CURRENT);
    assert!(!file.contains("S3CR") && file.contains("[redacted]"), "{file}");
}

#[test]
fn a_message_comes_back_as_it_was_or_is_blocked() {
    let write = |msg: &Msg| {
        let (text, blocked) = write_msg(msg, 10_000);
        (text.map(|t| serde_json::from_str::<Value>(&t).unwrap()), blocked)
    };
    let mut msg: Msg = serde_json::from_value(json!({"_msgid": "a1", "payload": {"n": 1.5, "l": [1, null]}})).unwrap();
    msg.set("raw".into(), Variant::Bytes(vec![0, 255]));
    let (stored, blocked) = write(&msg);
    assert_eq!(blocked, None);
    let back = Msg::deserialize(stored.unwrap()).unwrap();
    assert_eq!(back.as_variant(), msg.as_variant());

    let mut dated = msg.clone();
    dated.set("at".into(), Variant::Array(vec![Variant::Date(SystemTime::now())]));
    assert_eq!(write(&dated).1, Some(Blocked::Type));

    msg.set("req".into(), Variant::from(json!({"headers": {"cookie": "c"}})));
    msg.set("res".into(), Variant::from(json!({"_msgid": "a1"})));
    let (stored, blocked) = write(&msg);
    assert_eq!(blocked, Some(Blocked::Request));
    let stored = stored.unwrap();
    assert!(stored.get("req").is_none() && stored.get("res").is_none() && stored.get("payload").is_some());
}

#[tokio::test]
async fn two_engines_do_not_mix() {
    let (a, b) = (Home::new(), Home::new());
    let nodes = json!([inject(json!(1)), sink("2")]);
    let (engine_a, engine_b) = (a.start(nodes.clone(), json!({})).await, b.start(nodes.clone(), json!({})).await);
    let off = Home::new().start(nodes.clone(), json!({"enabled": false})).await;
    press(&off).await;
    press(&engine_a).await;
    press(&engine_a).await;
    press(&engine_b).await;
    ended(&engine_a, 2).await;
    ended(&engine_b, 1).await;
    assert!(off.executions().is_none());
    // The same files for two engines: refused.
    let error = format!("{:#}", a.try_engine(nodes, json!({}), json!({})).unwrap_err());
    assert!(error.contains("another Engine"), "{error}");
}

#[tokio::test]
async fn only_the_listed_flows_are_recorded() {
    let home = Home::new();
    let nodes = json!([
        inject(json!(1)),
        {"id": "2", "type": "link out", "mode": "link", "links": ["11"], "wires": []},
        {"id": "200", "type": "tab", "label": "Other"},
        {"id": "11", "z": "200", "type": "link in", "links": ["2"], "wires": [["12"]]},
        {"id": "12", "z": "200", "type": "junction", "wires": [[]]},
    ]);
    // The flow 200 is recorded, but this execution starts in the flow 100.
    let engine = home.start(nodes, json!({"flows": ["200"]})).await;
    press(&engine).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(all(&engine).is_empty());
}

#[test]
fn a_wrong_configuration_stops_the_start() {
    let home = Home::new();
    let nodes = json!([sink("2")]);
    for (settings, text) in [
        (json!({"max_count": 1}), "max_count"),
        (json!({"max_msg_size": 9_000_000}), "max_msg_size"),
        (json!({"flows": ["not an id"]}), "not a flow id"),
        (json!({"max_cuont": 5}), "max_cuont"),
    ] {
        let error = format!("{:#}", home.try_engine(nodes.clone(), settings, json!({})).unwrap_err());
        assert!(error.contains(text), "{error}");
    }
    let registry = RegistryBuilder::default().build().unwrap();
    for (extra, text) in [
        (json!({}), "home_dir"),
        (json!({"home_dir": home.0.to_str().unwrap(), "web": {"readOnly": true}}), "readOnly"),
    ] {
        let mut settings = extra;
        settings["runtime"] = json!({"executions": {"enabled": true}});
        let config = config::Config::try_from(&settings).unwrap();
        let error = format!("{:#}", Engine::with_json(&registry, tab(nodes.clone()), Some(config)).unwrap_err());
        assert!(error.contains(text), "{error}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn only_the_owner_reads_the_files() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let engine = home.start(json!([inject(json!(1)), sink("2")]), json!({"max_count": 2})).await;
    for count in 1..=3 {
        press(&engine).await;
        ended(&engine, if count == 3 { 2 } else { count }).await;
    }
    engine.stop().await.unwrap();
    for name in [CURRENT, OLD] {
        let mode = std::fs::metadata(home.0.join("executions").join(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}
