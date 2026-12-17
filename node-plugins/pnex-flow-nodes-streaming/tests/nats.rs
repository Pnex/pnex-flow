//! The NATS nodes against a real server with JetStream. The tests do nothing without it:
//! `docker run --rm -p 4222:4222 nats:2.12-alpine -js`, then
//! `PNEX_FLOW_TEST_NATS=127.0.0.1:4222 cargo test -p pnex-flow-nodes-streaming`.
#![cfg(feature = "nats")]

use std::time::Duration;

use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::model::{Msg, Variant};
use pnex_flow_core::runtime::registry::RegistryBuilder;
use pnex_flow_nodes_streaming as _;
use serde_json::{Value, json};

const LIMIT: Duration = Duration::from_secs(20);

fn address() -> Option<String> {
    let address = std::env::var("PNEX_FLOW_TEST_NATS").ok();
    if address.is_none() {
        eprintln!("PNEX_FLOW_TEST_NATS is not set: test not run");
    }
    address
}

fn engine(address: &str, nodes: Value) -> Engine {
    let mut flows = vec![
        json!({"id": "0", "type": "tab"}),
        json!({"id": "1", "type": "nats-server", "servers": address}),
        json!({"id": "f", "type": "test-once", "z": "0"}),
    ];
    flows.extend(nodes.as_array().unwrap().clone());
    Engine::with_json(&RegistryBuilder::default().build().unwrap(), Value::Array(flows), None).unwrap()
}

fn messages(count: u64) -> Vec<(pnex_flow_core::runtime::model::ElementId, Msg)> {
    (0..count)
        .map(|i| {
            let mut msg = Msg::default();
            msg.set("payload".into(), Variant::from(json!(i)));
            msg.set("headers".into(), Variant::from(json!({"h": "v"})));
            ("3".parse().unwrap(), msg)
        })
        .collect()
}

fn payloads(received: &[Msg]) -> Vec<u64> {
    received.iter().map(|msg| msg.get("payload").unwrap().as_u64().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn core_messages_keep_their_order_and_headers() {
    let Some(address) = address() else { return };
    let subject = format!("pnex.{}", Msg::generate_id());
    let receiver = engine(
        &address,
        json!([{"id": "2", "type": "nats in", "z": "0", "server": "1", "topic": "pnex.*", "wires": [["f"]]}]),
    );
    let receive = tokio::spawn(async move { receiver.run_once_with_inject(2000, LIMIT, vec![]).await.unwrap() });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let sender = engine(
        &address,
        json!([
            {"id": "3", "type": "nats out", "z": "0", "server": "1", "topic": subject, "wires": []},
            {"id": "4", "type": "complete", "z": "0", "scope": ["3"], "wires": [["f"]]},
        ]),
    );
    sender.run_once_with_inject(2000, LIMIT, messages(2000)).await.unwrap();
    let received = receive.await.unwrap();
    assert_eq!(payloads(&received), (0..2000).collect::<Vec<_>>());
    assert_eq!(received[0].get("topic").unwrap().as_str(), Some(subject.as_str()));
    assert_eq!(serde_json::to_value(received[0].get("headers")).unwrap(), json!({"h": "v"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_durable_consumer_continues_after_a_restart() {
    let Some(address) = address() else { return };
    let id = Msg::generate_id().to_string();
    let client = async_nats::connect(&address).await.unwrap();
    async_nats::jetstream::new(client)
        .create_stream(async_nats::jetstream::stream::Config {
            name: id.clone(),
            subjects: vec![format!("js.{id}.>")],
            ..Default::default()
        })
        .await
        .unwrap();
    let sender = || {
        engine(
            &address,
            json!([
                {"id": "3", "type": "nats out", "z": "0", "server": "1", "mode": "jetstream", "topic": format!("js.{id}.a"), "wires": []},
                {"id": "4", "type": "complete", "z": "0", "scope": ["3"], "wires": [["f"]]},
            ]),
        )
    };
    let receiver = || {
        engine(
            &address,
            json!([{"id": "2", "type": "nats in", "z": "0", "server": "1", "mode": "jetstream", "stream": id,
                    "durable": "d", "deliver": "all", "wires": [["f"]]}]),
        )
    };
    for _ in 0..2 {
        sender().run_once_with_inject(50, LIMIT, messages(50)).await.unwrap();
        let received = receiver().run_once_with_inject(50, LIMIT, vec![]).await.unwrap();
        assert_eq!(payloads(&received), (0..50).collect::<Vec<_>>());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_go_to_the_catch_node() {
    let catch = json!({"id": "4", "type": "catch", "z": "0", "scope": ["3"], "wires": [["f"]]});
    let dead = json!([{"id": "3", "type": "nats out", "z": "0", "server": "1", "topic": "a", "wires": []}, catch]);
    let received = engine("127.0.0.1:1", dead).run_once_with_inject(1, LIMIT, messages(1)).await.unwrap();
    assert!(received[0].get("error").is_some());
    let Some(address) = address() else { return };
    let no_stream = json!([
        {"id": "3", "type": "nats out", "z": "0", "server": "1", "mode": "jetstream", "topic": "no.stream", "wires": []},
        catch,
    ]);
    let received = engine(&address, no_stream).run_once_with_inject(1, LIMIT, messages(1)).await.unwrap();
    assert!(received[0].get("error").is_some());
}

#[test]
fn a_bad_configuration_is_a_deploy_error() {
    let registry = RegistryBuilder::default().build().unwrap();
    let server = json!({"id": "1", "type": "nats-server", "servers": "localhost"});
    for nodes in [
        vec![json!({"id": "1", "type": "nats-server"})],
        vec![json!({"id": "1", "type": "nats-server", "servers": "localhost", "auth": "token"})],
        vec![server.clone(), json!({"id": "2", "type": "nats in", "z": "0", "server": "1", "wires": [[]]})],
        vec![
            server,
            json!({"id": "2", "type": "nats in", "z": "0", "server": "1", "mode": "jetstream", "wires": [[]]}),
        ],
    ] {
        let mut flows = vec![json!({"id": "0", "type": "tab"})];
        flows.extend(nodes.clone());
        assert!(Engine::with_json(&registry, Value::Array(flows), None).is_err(), "{nodes:?}");
    }
}
