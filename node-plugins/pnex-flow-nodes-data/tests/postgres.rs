//! The `postgres` node against a real server: see `tests/servers.sh`.
#![cfg(feature = "postgres")]

mod support;

use pnex_flow_core::runtime::model::{Msg, Variant};
use serde_json::{Value, json};
use support::*;

fn flow(address: &str, more: Value) -> Vec<Value> {
    vec![server("postgres-server", address, json!({"database": "test"})), node("postgres", more)]
}

async fn query(address: &str, sql: &str, params: Value) -> Msg {
    run(flow(address, json!({"query": sql})), vec![msg(json!({"params": params}))], 1).await.remove(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn each_type_has_its_value() {
    let Some(address) = setting("POSTGRES") else { return };
    let sql = "SELECT true AS b, 1::int2 AS i2, -2::int4 AS i4, 9007199254740991 AS i8, 9007199254740993 AS big,
        0.1::float4 AS f4, 2.5::float8 AS f8, 1234567890.0500::numeric AS n, -0.00012::numeric AS small,
        100000000::numeric AS round, 'NaN'::numeric AS nan, 'é'::text AS t, 'ab'::char(3) AS c, 'x'::name AS name,
        '{\"a\": [1]}'::json AS j, '{\"a\": [1]}'::jsonb AS jb, '\\x00ff'::bytea AS bin,
        '64b7f0c2-a1b2-c3d4-e5f6-0718293a4b5c'::uuid AS u, '2026-02-03'::date AS d, '04:05:06.5'::time AS time,
        '24:00'::time AS midnight, '1999-12-31 23:59:59.25'::timestamp AS ts, 'infinity'::date AS inf,
        ARRAY[[1,2],[3,NULL]] AS matrix, ARRAY[]::text[] AS none, ARRAY[1.5]::numeric[] AS nums, NULL::int AS nil";
    let result = query(&address, sql, json!(null)).await;
    assert_eq!(get(&result, "rowCount"), 1);
    let mut row = get(&result, "payload")[0].clone();
    row.as_object_mut().unwrap().remove("bin");
    let expected = json!({
        "b": true, "i2": 1, "i4": -2, "i8": 9_007_199_254_740_991_i64, "big": "9007199254740993",
        "f4": 0.1, "f8": 2.5, "n": "1234567890.0500", "small": "-0.00012", "round": "100000000", "nan": "NaN",
        "t": "é", "c": "ab ", "name": "x", "j": {"a": [1]}, "jb": {"a": [1]},
        "u": "64b7f0c2-a1b2-c3d4-e5f6-0718293a4b5c", "d": "2026-02-03", "time": "04:05:06.500",
        "midnight": "24:00:00", "ts": "1999-12-31T23:59:59.250", "inf": "infinity",
        "matrix": [[1, 2], [3, null]], "none": [], "nums": ["1.5"], "nil": null,
    });
    assert_eq!(row, expected);
    let bytes = result.get_nav("payload[0].bin").unwrap();
    assert_eq!(*bytes, Variant::Bytes(vec![0, 255]));
}

#[tokio::test(flavor = "multi_thread")]
async fn each_type_of_parameter_goes_in_and_comes_back() {
    let Some(address) = setting("POSTGRES") else { return };
    let sql = "SELECT $1::int8 AS i, $2::numeric::text AS n, $3::bool AS b, $4::text AS t, $5::jsonb AS o,
        $6::text[] AS a, $7::bytea AS bin, $8::timestamptz AS at, $9::uuid AS u, $10::int AS nil, $11::float8 AS f,
        $12::jsonb AS list";
    let mut input = msg(json!({}));
    let params = vec![
        Variant::from(42),
        Variant::from("12345678901234567890.5"),
        Variant::from(true),
        Variant::from("a'b\"\\ é"),
        Variant::from(json!({"k": "'\"\\"})),
        Variant::from(json!(["a,b", "c\"}", "\\", null, ""])),
        Variant::Bytes(vec![0, 1, 255]),
        date(1_700_000_000_123),
        Variant::from("64b7f0c2-a1b2-c3d4-e5f6-0718293a4b5c"),
        Variant::Null,
        Variant::NonFinite(f64::INFINITY),
        Variant::from(json!([1, "x"])),
    ];
    input.set("params".into(), Variant::Array(params.clone()));
    let result = run(flow(&address, json!({"query": sql})), vec![input], 1).await.remove(0);
    get(&result, "payload");
    let row = result.get_nav("payload[0]").unwrap().as_object().unwrap();
    assert_eq!(row.values().cloned().collect::<Vec<_>>(), params);
    assert_eq!(millis(&row["at"]), 1_700_000_000_123);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_value_never_becomes_sql() {
    let Some(address) = setting("POSTGRES") else { return };
    let table = unique("inject");
    query(&address, &format!("CREATE TABLE {table} (id serial, name text)"), json!([])).await;
    let attacks = ["'); DROP TABLE x; --", "' OR '1'='1", "$1", "\\'; SELECT 1", "${name}", "\u{ff07} OR 1=1"];
    for attack in attacks {
        let insert = query(&address, &format!("INSERT INTO {table} (name) VALUES ($1)"), json!([attack])).await;
        assert_eq!((get(&insert, "rowCount"), get(&insert, "payload")), (json!(1), json!([])));
        let found = query(&address, &format!("SELECT name FROM {table} WHERE name = $1"), json!([attack])).await;
        assert_eq!(get(&found, "payload"), json!([{"name": attack}]));
    }
    let array =
        query(&address, &format!("SELECT count(*) AS n FROM {table} WHERE name = ANY($1)"), json!([attacks])).await;
    assert_eq!(get(&array, "payload"), json!([{"n": attacks.len()}]));
    // The text of the message is a value, also when the SQL has the same name in it.
    let result = query(&address, "SELECT 1 AS n; DROP TABLE x", json!([])).await;
    assert!(error(&result).contains("multiple commands"), "{}", error(&result));
    query(&address, &format!("DROP TABLE {table}"), json!([])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_result_has_a_limit_or_comes_in_groups() {
    let Some(address) = setting("POSTGRES") else { return };
    let sql = "SELECT generate_series(1, 2500) AS n";
    let nodes = flow(&address, json!({"query": sql, "rows": "2499"}));
    let result = run(nodes, vec![msg(json!({}))], 1).await;
    assert!(error(&result[0]).contains("more than 2499 rows"));
    let nodes = flow(&address, json!({"query": sql, "output": "batch", "rows": 1000}));
    let result = run(nodes, vec![msg(json!({"parts": {"id": "outer"}}))], 3).await;
    let sizes: Vec<usize> = result.iter().map(|msg| get(msg, "payload").as_array().unwrap().len()).collect();
    assert_eq!(sizes, [1000, 1000, 500]);
    assert!(get(&result[0], "parts").get("count").is_none());
    let parts = get(&result[2], "parts");
    assert_eq!((&parts["index"], &parts["count"], &parts["parts"]), (&json!(2), &json!(3), &json!({"id": "outer"})));
    assert_eq!(get(&result[2], "rowCount"), 2500);
    // No rows: one message, so the flow knows that the query ended.
    let nodes = flow(&address, json!({"query": "SELECT 1 AS n WHERE false", "output": "batch"}));
    let result = run(nodes, vec![msg(json!({}))], 1).await;
    assert_eq!((get(&result[0], "payload"), get(&result[0], "parts")["count"].clone()), (json!([]), json!(1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_go_to_the_catch_node_and_the_node_goes_on() {
    let Some(address) = setting("POSTGRES") else { return };
    for (sql, params, expected) in [
        ("SELEC 1", json!([]), "SQLSTATE 42601"),
        ("SELECT $1::int AS n", json!([]), "has 1 parameters, the message gives 0"),
        ("SELECT $1::int AS n", json!("1"), "must be an array"),
        ("SELECT $1::int AS n", json!(["x"]), "SQLSTATE 22P02"),
        ("SELECT 1 AS n, 2 AS n", json!([]), "two columns have the name 'n'"),
        ("SELECT '1 day'::interval AS i", json!([]), "i::text"),
    ] {
        let result = query(&address, sql, params).await;
        assert!(error(&result).contains(expected), "{sql}: {}", error(&result));
    }
    let engine = build(flow(&address, json!({"query": "SELECT 10 / $1::int AS n"}))).unwrap();
    engine.start().await.unwrap();
    assert!(error(&send(&engine, msg(json!({"params": [0]}))).await).contains("division by zero"));
    assert_eq!(get(&send(&engine, msg(json!({"params": [5]}))).await, "payload"), json!([{"n": 2}]));
    engine.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_query_that_is_too_slow_stops_on_the_server_too() {
    let Some(address) = setting("POSTGRES") else { return };
    let mark = unique("slow");
    let sql = format!("SELECT pg_sleep(20)::text AS {mark}");
    let result = run(flow(&address, json!({"query": sql, "timeout": 1})), vec![msg(json!({}))], 1).await;
    assert!(error(&result[0]).contains("no answer of the server in 1 s"));
    let sql = "SELECT count(*) AS n FROM pg_stat_activity WHERE query LIKE $1 AND state = 'active' AND pid <> pg_backend_pid()";
    let active = query(&address, sql, json!([format!("%{mark}%")])).await;
    assert_eq!(get(&active, "payload"), json!([{"n": 0}]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_slow_query() {
    let Some(address) = setting("POSTGRES") else { return };
    let engine = build(flow(&address, json!({"query": "SELECT pg_sleep(60)::text AS s"}))).unwrap();
    engine.start().await.unwrap();
    engine
        .inject_msg(
            &"2".parse().unwrap(),
            pnex_flow_core::runtime::model::MsgHandle::new(msg(json!({}))),
            Default::default(),
        )
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let start = std::time::Instant::now();
    engine.stop().await.unwrap();
    assert!(start.elapsed().as_secs() < 14, "{:?}", start.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_checks_the_certificate() {
    let (Some(address), Some(ca)) = (setting("POSTGRES"), setting("CA")) else { return };
    let sql = json!({"query": "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()"});
    let with = |tls: Value, more: Value| {
        vec![
            tls,
            server("postgres-server", &address, merge(json!({"database": "test", "usetls": true, "tls": "9"}), more)),
            node("postgres", sql.clone()),
        ]
    };
    let result = run(with(tls(&ca), json!({})), vec![msg(json!({}))], 1).await;
    assert_eq!(get(&result[0], "payload"), json!([{"ssl": true}]));
    let unknown = json!({"id": "9", "type": "tls-config", "verifyservercert": true});
    let result = run(with(unknown, json!({})), vec![], 1).await;
    assert!(error(&result[0]).contains("certificate"), "{}", error(&result[0]));
    let other = merge(tls(&ca), json!({"servername": "other.example"}));
    let result = run(with(other, json!({})), vec![], 1).await;
    assert!(error(&result[0]).contains("certificate"), "{}", error(&result[0]));
}

/// The example of `docs/architecture/ai.md`. The server needs the extension pgvector.
#[tokio::test]
async fn a_vector_is_stored_and_searched() {
    let Some(address) = setting("PGVECTOR") else { return };
    let table = unique("vectors");
    query(&address, "CREATE EXTENSION IF NOT EXISTS vector", json!([])).await;
    query(&address, &format!("CREATE TABLE {table} (body text, embedding vector(3))"), json!([])).await;
    // The JSONata parameters of the example: a vector is one parameter.
    let ask = async |sql: String, params: &str, properties: Value| {
        let more = json!({"query": sql, "params": params, "paramsType": "jsonata"});
        get(&run(flow(&address, more), vec![msg(properties)], 1).await.remove(0), "payload")
    };
    let insert = format!("INSERT INTO {table} (body, embedding) VALUES ($1, $2::text::vector)");
    for (body, vector) in [("cat", json!([1, 0.5, 1e-7])), ("car", json!([-1, 0.25, 0]))] {
        let stored = ask(insert.clone(), "[body, [payload]]", json!({"body": body, "payload": vector})).await;
        assert_eq!(stored, json!([]));
    }
    let search = format!("SELECT body FROM {table} ORDER BY embedding <=> $1::text::vector LIMIT 1");
    let found = ask(search, "[[payload]]", json!({"payload": [0.9, 0.5, 0]})).await;
    assert_eq!(found, json!([{"body": "cat"}]));
    query(&address, &format!("DROP TABLE {table}"), json!([])).await;
}
