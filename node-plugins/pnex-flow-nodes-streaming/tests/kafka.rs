//! The Kafka nodes against the in-process broker of krafka, or against a real one:
//! `PNEX_FLOW_TEST_KAFKA=127.0.0.1:9092 cargo test -p pnex-flow-nodes-streaming`.
#![cfg(feature = "kafka")]

use std::time::Duration;

use krafka::testing::FakeBroker;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::model::{Msg, Variant};
use pnex_flow_core::runtime::registry::RegistryBuilder;
use pnex_flow_nodes_streaming as _;
use serde_json::{Value, json};

const LIMIT: Duration = Duration::from_secs(30);

/// The address of the broker, and a topic of this test only.
async fn broker(partitions: i32) -> (Option<FakeBroker>, String, String) {
    let topic = format!("pnex-{}", Msg::generate_id());
    if let Ok(address) = std::env::var("PNEX_FLOW_TEST_KAFKA") {
        return (None, address, topic);
    }
    let broker = FakeBroker::start().await.unwrap();
    broker.create_topic(&topic, partitions);
    let address = broker.bootstrap_servers();
    (Some(broker), address, topic)
}

fn engine(address: &str, nodes: Value) -> Engine {
    let mut flows = vec![
        json!({"id": "0", "type": "tab"}),
        json!({"id": "1", "type": "kafka-broker", "brokers": address}),
        json!({"id": "f", "type": "test-once", "z": "0"}),
    ];
    flows.extend(nodes.as_array().unwrap().clone());
    Engine::with_json(&RegistryBuilder::default().build().unwrap(), Value::Array(flows), None).unwrap()
}

fn message(value: Value) -> Msg {
    let mut msg = Msg::default();
    for (key, value) in value.as_object().unwrap() {
        msg.set(key.clone(), Variant::from(value.clone()));
    }
    msg
}

fn kafka_in(topic: &str, group: &str) -> Value {
    json!({"id": "2", "type": "kafka in", "z": "0", "broker": "1", "topic": topic, "group": group,
           "offset": "earliest", "wires": [["f"]]})
}

async fn send(address: &str, topic: &str, messages: Vec<Msg>) {
    let count = messages.len();
    let nodes = json!([
        {"id": "3", "type": "kafka out", "z": "0", "broker": "1", "topic": topic, "wires": []},
        {"id": "4", "type": "complete", "z": "0", "scope": ["3"], "wires": [["f"]]},
    ]);
    let inject = messages.into_iter().map(|msg| ("3".parse().unwrap(), msg)).collect();
    let done = engine(address, nodes).run_once_with_inject(count, LIMIT, inject).await.unwrap();
    assert_eq!(done.len(), count, "each message completes after its acknowledgement");
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_go_through_kafka_in_order() {
    let (_broker, address, topic) = broker(1).await;
    let sent = (0..2000).map(|i| message(json!({"payload": i}))).collect();
    send(&address, &topic, sent).await;
    let received =
        engine(&address, json!([kafka_in(&topic, "")])).run_once_with_inject(2000, LIMIT, vec![]).await.unwrap();
    let values: Vec<_> = received.iter().map(|msg| msg.get("payload").unwrap().as_u64().unwrap()).collect();
    assert_eq!(values, (0..2000).collect::<Vec<u64>>());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_keeps_its_key_headers_and_tombstone() {
    let (_broker, address, topic) = broker(1).await;
    let sent = vec![
        message(json!({"payload": {"a": 1}, "key": "k", "headers": {"h": "v"}})),
        message(json!({"payload": null, "key": "k"})),
    ];
    send(&address, &topic, sent).await;
    let received =
        engine(&address, json!([kafka_in(&topic, "")])).run_once_with_inject(2, LIMIT, vec![]).await.unwrap();
    let get = |index: usize, key: &str| serde_json::to_value(received[index].get(key)).unwrap();
    assert_eq!(get(0, "payload"), json!({"a": 1}));
    assert_eq!(get(0, "key"), json!("k"));
    assert_eq!(get(0, "headers"), json!({"h": "v"}));
    assert_eq!(get(0, "topic"), json!(topic));
    assert_eq!(get(0, "offset"), json!(0));
    assert_eq!(get(1, "payload"), Value::Null);
    assert_eq!(get(1, "offset"), json!(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_continues_after_a_restart() {
    let (_broker, address, topic) = broker(1).await;
    let group = format!("group-{topic}");
    for value in 0..3 {
        send(&address, &topic, vec![message(json!({"payload": value}))]).await;
        // Each engine is a new member: without the saved offset it starts again at 0.
        let received =
            engine(&address, json!([kafka_in(&topic, &group)])).run_once_with_inject(1, LIMIT, vec![]).await.unwrap();
        assert_eq!(received[0].get("payload").unwrap().as_u64(), Some(value));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_broker_gives_an_error_to_the_catch_node() {
    let nodes = json!([
        {"id": "3", "type": "kafka out", "z": "0", "broker": "1", "topic": "t", "wires": []},
        {"id": "4", "type": "catch", "z": "0", "scope": ["3"], "wires": [["f"]]},
    ]);
    let inject = vec![("3".parse().unwrap(), message(json!({"payload": "x"})))];
    let received = engine("127.0.0.1:1", nodes).run_once_with_inject(1, LIMIT, inject).await.unwrap();
    assert_eq!(received[0].get("payload").unwrap().as_str(), Some("x"));
    assert!(received[0].get("error").is_some());
}

#[test]
fn a_bad_configuration_is_a_deploy_error() {
    let registry = RegistryBuilder::default().build().unwrap();
    let broker = json!({"id": "1", "type": "kafka-broker", "brokers": "localhost:9092"});
    for nodes in [
        vec![json!({"id": "1", "type": "kafka-broker", "brokers": ""})],
        vec![json!({"id": "1", "type": "kafka-broker", "brokers": "a:1", "sasl": "gssapi"})],
        vec![json!({"id": "1", "type": "kafka-broker", "brokers": "a:1", "sasl": "plain"})],
        vec![json!({"id": "2", "type": "kafka in", "z": "0", "broker": "1", "topic": "t", "wires": [[]]})],
        vec![broker.clone(), json!({"id": "2", "type": "kafka in", "z": "0", "broker": "1", "wires": [[]]})],
        vec![
            broker,
            json!({"id": "2", "type": "kafka out", "z": "0", "broker": "1", "compression": "zstd", "wires": []}),
        ],
    ] {
        let mut flows = vec![json!({"id": "0", "type": "tab"})];
        flows.extend(nodes.clone());
        assert!(Engine::with_json(&registry, Value::Array(flows), None).is_err(), "{nodes:?}");
    }
}
