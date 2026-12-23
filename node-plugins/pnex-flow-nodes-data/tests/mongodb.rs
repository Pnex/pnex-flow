//! The `mongodb` node against a real server: see `tests/servers.sh`.
#![cfg(feature = "mongodb")]

mod support;

use pnex_flow_core::runtime::model::{Msg, Variant};
use serde_json::{Value, json};
use support::*;

fn flow(address: &str, collection: &str, more: Value) -> Vec<Value> {
    let node = node("mongodb", merge(json!({"collection": collection}), more));
    vec![server("mongodb-server", address, json!({"database": "test"})), node]
}

async fn call(address: &str, collection: &str, operation: &str, params: Value) -> Msg {
    let nodes = flow(address, collection, json!({"operation": operation}));
    run(nodes, vec![msg(json!({"payload": params}))], 1).await.remove(0)
}

async fn drop_all(address: &str, collection: &str) {
    get(&call(address, collection, "deleteMany", json!({"filter": {}})).await, "payload");
}

#[tokio::test(flavor = "multi_thread")]
async fn documents_go_in_change_and_go_out() {
    let Some(address) = setting("MONGODB") else { return };
    let name = &unique("crud");
    let documents = json!({"documents": [{"n": 1, "t": "a"}, {"n": 2, "t": "b"}, {"_id": "mine", "n": 3}]});
    let inserted = get(&call(&address, name, "insertMany", documents).await, "payload");
    assert_eq!((&inserted["insertedCount"], &inserted["insertedIds"][2]), (&json!(3), &json!("mine")));
    let id = &inserted["insertedIds"][0];
    assert!(id["$oid"].is_string());
    // The id that comes out is a valid filter.
    let found = call(&address, name, "find", json!({"filter": {"_id": id}, "projection": {"_id": 0}})).await;
    assert_eq!((get(&found, "payload"), get(&found, "rowCount")), (json!([{"n": 1, "t": "a"}]), json!(1)));
    let options = json!({"sort": {"n": -1}, "skip": 1, "limit": 1, "projection": {"n": 1, "_id": 0}});
    assert_eq!(get(&call(&address, name, "find", options).await, "payload"), json!([{"n": 2}]));
    let update = json!({"filter": {"n": {"$gte": 2}}, "update": {"$inc": {"n": 10}}});
    let updated = get(&call(&address, name, "updateMany", update).await, "payload");
    assert_eq!((&updated["matchedCount"], &updated["modifiedCount"]), (&json!(2), &json!(2)));
    let upsert = json!({"filter": {"_id": "new"}, "update": {"$set": {"n": 7}}, "upsert": true});
    assert_eq!(get(&call(&address, name, "updateOne", upsert).await, "payload")["upsertedId"], "new");
    let pipeline = json!({"pipeline": [{"$group": {"_id": null, "sum": {"$sum": "$n"}}}]});
    assert_eq!(get(&call(&address, name, "aggregate", pipeline).await, "payload"), json!([{"_id": null, "sum": 33}]));
    let deleted = get(&call(&address, name, "deleteOne", json!({"filter": {"n": {"$gt": 0}}})).await, "payload");
    assert_eq!(deleted["deletedCount"], 1);
    let deleted = get(&call(&address, name, "deleteMany", json!({"filter": {}})).await, "payload");
    assert_eq!(deleted["deletedCount"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_date_and_a_buffer_keep_their_type() {
    let Some(address) = setting("MONGODB") else { return };
    let name = &unique("types");
    let document = Variant::from([
        ("_id", Variant::from(1)),
        ("at", date(1_700_000_000_123)),
        ("bin", Variant::Bytes(vec![0, 255])),
        ("big", Variant::from(json!({"$numberLong": "9223372036854775807"}))),
        ("price", Variant::from(json!({"$numberDecimal": "1.10"}))),
        ("f", Variant::from(2.5)),
    ]);
    let mut input = msg(json!({}));
    input.set("payload".into(), Variant::from([("documents", Variant::Array(vec![document.clone()]))]));
    get(&run(flow(&address, name, json!({"operation": "insertMany"})), vec![input], 1).await[0], "payload");
    let found = call(&address, name, "find", json!({})).await;
    assert_eq!(*found.get("payload").unwrap(), Variant::Array(vec![document]));
    drop_all(&address, name).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_parameter_does_not_reach_the_server() {
    let Some(address) = setting("MONGODB") else { return };
    let name = &unique("inject");
    get(&call(&address, name, "insertMany", json!({"documents": [{"user": "a"}, {"user": "b"}]})).await, "payload");
    for (operation, params, expected) in [
        ("deleteMany", json!({}), "'filter' is missing"),
        ("deleteMany", json!({"filter": null}), "must be an object"),
        ("deleteMany", json!({"filters": {}}), "unknown parameter 'filters'"),
        ("find", json!({"filter": {"$where": "sleep(1000)"}}), "JavaScript"),
        ("find", json!({"limit": -1}), "wrong type"),
        ("find", json!([]), "must be an object"),
        ("insertMany", json!({"documents": {}}), "array of objects"),
        ("aggregate", json!({"pipeline": [{"$match": {"$expr": {"$function": {"body": "1"}}}}]}), "JavaScript"),
    ] {
        let result = call(&address, name, operation, params).await;
        assert!(error(&result).contains(expected), "{}", error(&result));
    }
    // The pattern of the doc: with `$eq`, an object of the request is a value and not an operator.
    let params = r#"{"filter": {"user": {"$eq": payload.user}}, "projection": {"_id": 0}}"#;
    let nodes = || flow(&address, name, json!({"params": params, "paramsType": "jsonata"}));
    let attack = run(nodes(), vec![msg(json!({"payload": {"user": {"$ne": null}}}))], 1).await;
    assert_eq!(get(&attack[0], "payload"), json!([]));
    let usual = run(nodes(), vec![msg(json!({"payload": {"user": "a"}}))], 1).await;
    assert_eq!(get(&usual[0], "payload"), json!([{"user": "a"}]));
    drop_all(&address, name).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_result_has_a_limit_or_comes_in_groups() {
    let Some(address) = setting("MONGODB") else { return };
    let name = &unique("large");
    let documents: Vec<Value> = (0..250).map(|i| json!({"_id": i})).collect();
    get(&call(&address, name, "insertMany", json!({"documents": documents})).await, "payload");
    let result = run(flow(&address, name, json!({"rows": 249})), vec![msg(json!({"payload": {}}))], 1).await;
    assert!(error(&result[0]).contains("more than 249 rows"));
    let nodes = flow(&address, name, json!({"output": "batch", "rows": 100}));
    let result = run(nodes, vec![msg(json!({"payload": {"sort": {"_id": 1}}}))], 3).await;
    let sizes: Vec<usize> = result.iter().map(|msg| get(msg, "payload").as_array().unwrap().len()).collect();
    assert_eq!(sizes, [100, 100, 50]);
    drop_all(&address, name).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_error_goes_to_the_catch_node() {
    let Some(address) = setting("MONGODB") else { return };
    let name = &unique("errors");
    let same = json!({"documents": [{"_id": 1}, {"_id": 1}]});
    assert!(error(&call(&address, name, "insertMany", same).await).contains("duplicate key"));
    assert!(error(&call(&address, name, "find", json!({"filter": {"a": {"$bad": 1}}})).await).contains("$bad"));
    drop_all(&address, name).await;
    let wrong = json!({"database": "test", "credentials": {"user": "pnex", "password": "wrong"}});
    let nodes = vec![server("mongodb-server", &address, wrong), node("mongodb", json!({"collection": "a"}))];
    assert!(error(&run(nodes, vec![], 1).await[0]).contains("uthentication"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_checks_the_certificate() {
    let (Some(address), Some(ca)) = (setting("MONGODB"), setting("CA")) else { return };
    let with = |tls: Value| {
        let server = server("mongodb-server", &address, json!({"database": "test", "usetls": true, "tls": "9"}));
        vec![tls, server, node("mongodb", json!({"collection": "none"}))]
    };
    let result = run(with(tls(&ca)), vec![msg(json!({"payload": {}}))], 1).await;
    assert_eq!(get(&result[0], "payload"), json!([]));
    let unknown = json!({"id": "9", "type": "tls-config", "verifyservercert": true});
    let result = run(with(unknown), vec![], 1).await;
    assert!(error(&result[0]).contains("certificate"), "{}", error(&result[0]));
}
