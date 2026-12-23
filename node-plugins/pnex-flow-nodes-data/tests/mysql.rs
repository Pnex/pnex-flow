//! The `mysql` node against MySQL and MariaDB: see `tests/servers.sh`.
#![cfg(feature = "mysql")]

mod support;

use pnex_flow_core::runtime::model::{Msg, Variant};
use serde_json::{Value, json};
use support::*;

fn addresses() -> Vec<String> {
    ["MYSQL", "MARIADB"].into_iter().filter_map(setting).collect()
}

fn flow(address: &str, more: Value) -> Vec<Value> {
    vec![server("mysql-server", address, json!({"database": "test"})), node("mysql", more)]
}

async fn query(address: &str, sql: &str, params: Value) -> Msg {
    run(flow(address, json!({"query": sql})), vec![msg(json!({"params": params}))], 1).await.remove(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn each_type_goes_in_and_comes_back() {
    for address in addresses() {
        let table = unique("types");
        let sql = format!(
            "CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, i BIGINT, u BIGINT UNSIGNED, f FLOAT, d DOUBLE,
             n DECIMAL(20,4), b BOOL, t VARCHAR(50) CHARACTER SET utf8mb4, bin VARBINARY(10), j JSON, dt DATETIME(3),
             ts TIMESTAMP(3) NULL, day DATE, tm TIME(6), bits BIT(8), nil INT)"
        );
        get(&query(&address, &sql, json!([])).await, "payload");
        let mut input = msg(json!({}));
        let params = vec![
            Variant::from(-5),
            Variant::from("18446744073709551615"),
            Variant::from(0.1),
            Variant::from(2.5),
            Variant::from("12345678901234.5000"),
            Variant::from(true),
            Variant::from("a'b\"\\ é 😀"),
            Variant::Bytes(vec![0, 1, 255]),
            Variant::from(json!({"k": [1, "'"]})),
            Variant::from("2026-02-03 04:05:06.5"),
            date(1_700_000_000_123),
            Variant::from("2026-02-03"),
            Variant::from("-30:01:02.5"),
            Variant::Bytes(vec![5]),
            Variant::Null,
        ];
        input.set("params".into(), Variant::Array(params));
        let insert = format!("INSERT INTO {table} VALUES (NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)");
        let result = run(flow(&address, json!({"query": insert})), vec![input], 1).await.remove(0);
        assert_eq!((get(&result, "rowCount"), get(&result, "insertId")), (json!(1), json!(1)));
        let result = query(&address, &format!("SELECT * FROM {table} WHERE id = ?"), json!([1])).await;
        get(&result, "payload");
        let row = result.get_nav("payload[0]").unwrap().as_object().unwrap();
        assert_eq!(row["bin"], Variant::Bytes(vec![0, 1, 255]));
        assert_eq!(row["bits"], Variant::Bytes(vec![5]));
        assert_eq!(millis(&row["ts"]), 1_700_000_000_123);
        // MariaDB has no JSON type: its `JSON` is a text.
        if address.ends_with('6') {
            assert_eq!(row["j"], Variant::from(json!({"k": [1, "'"]})));
        } else {
            assert_eq!(row["j"], Variant::from(r#"{"k":[1,"'"]}"#));
        }
        let mut row = serde_json::to_value(row).unwrap();
        for name in ["bin", "bits", "ts", "j"] {
            row.as_object_mut().unwrap().remove(name);
        }
        let expected = json!({"id": 1, "i": -5, "u": "18446744073709551615", "f": 0.1, "d": 2.5,
            "n": "12345678901234.5000", "b": 1, "t": "a'b\"\\ é 😀", "dt": "2026-02-03T04:05:06.500000",
            "day": "2026-02-03", "tm": "-30:01:02.500000", "nil": null});
        assert_eq!(row, expected);
        query(&address, &format!("DROP TABLE {table}"), json!([])).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_value_never_becomes_sql() {
    for address in addresses() {
        let table = unique("inject");
        query(&address, &format!("CREATE TABLE {table} (name VARCHAR(100) CHARACTER SET utf8mb4)"), json!([])).await;
        for attack in ["'); DROP TABLE x; -- ", "' OR '1'='1", "?", "\\'; SELECT 1", ":name", "\u{bf}' OR 1=1 #"] {
            let insert = query(&address, &format!("INSERT INTO {table} VALUES (?)"), json!([attack])).await;
            assert_eq!((get(&insert, "rowCount"), get(&insert, "payload")), (json!(1), json!([])));
            let found = query(&address, &format!("SELECT name FROM {table} WHERE name = ?"), json!([attack])).await;
            assert_eq!(get(&found, "payload"), json!([{"name": attack}]));
        }
        let result = query(&address, "SELECT 1 AS n; DROP TABLE x", json!([])).await;
        assert!(error(&result).contains("1064"), "{}", error(&result));
        query(&address, &format!("DROP TABLE {table}"), json!([])).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_result_has_a_limit_or_comes_in_groups() {
    for address in addresses() {
        let sql = "WITH RECURSIVE s AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM s WHERE n < 900) SELECT n FROM s";
        let result = run(flow(&address, json!({"query": sql, "rows": 899})), vec![msg(json!({}))], 1).await;
        assert!(error(&result[0]).contains("more than 899 rows"));
        let result = run(flow(&address, json!({"query": sql, "rows": 900})), vec![msg(json!({}))], 1).await;
        assert_eq!(get(&result[0], "rowCount"), 900);
        let nodes = flow(&address, json!({"query": sql, "output": "batch", "rows": 400}));
        let result = run(nodes, vec![msg(json!({}))], 3).await;
        let sizes: Vec<usize> = result.iter().map(|msg| get(msg, "payload").as_array().unwrap().len()).collect();
        assert_eq!(sizes, [400, 400, 100]);
        assert_eq!(get(&result[2], "parts")["count"], 3);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_go_to_the_catch_node_and_the_node_goes_on() {
    for address in addresses() {
        for (sql, params, expected) in [
            ("SELEC 1", json!([]), "1064"),
            ("SELECT ? AS n", json!([]), "has 1 parameters, the message gives 0"),
            ("SELECT 1 AS n, 2 AS n", json!([]), "two columns have the name 'n'"),
        ] {
            let result = query(&address, sql, params).await;
            assert!(error(&result).contains(expected), "{sql}: {}", error(&result));
        }
        let engine = build(flow(&address, json!({"query": "SELECT CAST(? AS JSON) AS n"}))).unwrap();
        if address.ends_with('6') {
            engine.start().await.unwrap();
            assert!(error(&send(&engine, msg(json!({"params": ["{"]}))).await).contains("Invalid JSON"));
            assert_eq!(get(&send(&engine, msg(json!({"params": ["[2]"]}))).await, "payload"), json!([{"n": [2]}]));
            engine.stop().await.unwrap();
        }
        let sql = "SELECT SLEEP(20) AS slow_query";
        let result = run(flow(&address, json!({"query": sql, "timeout": 1})), vec![msg(json!({}))], 1).await;
        assert!(error(&result[0]).contains("no answer of the server in 1 s"));
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let sql = "SELECT COUNT(*) AS n FROM information_schema.processlist WHERE info LIKE 'SELECT SLEEP(20)%'";
        assert_eq!(get(&query(&address, sql, json!([])).await, "payload"), json!([{"n": 0}]));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_procedure_gives_one_result_set() {
    use mysql_async::prelude::Queryable;
    for address in addresses() {
        let name = unique("proc");
        // The server does not prepare CREATE PROCEDURE, so the node cannot run it.
        let created = query(&address, &format!("CREATE PROCEDURE {name}() SELECT 1 AS n"), json!([])).await;
        if address.ends_with('6') {
            assert!(error(&created).contains("prepared statement"), "{}", error(&created));
        }
        let url = format!("mysql://pnex:secret@{address}/test");
        let mut admin = mysql_async::Conn::from_url(url).await.unwrap();
        for (body, count) in [("SELECT 1 AS n", 1), ("BEGIN SELECT 1 AS n; SELECT 2 AS n; END", 2)] {
            admin.query_drop(format!("DROP PROCEDURE IF EXISTS {name}")).await.unwrap();
            admin.query_drop(format!("CREATE PROCEDURE {name}() {body}")).await.unwrap();
            let result = query(&address, &format!("CALL {name}()"), json!([])).await;
            if count == 1 {
                assert_eq!(get(&result, "payload"), json!([{"n": 1}]));
            } else {
                assert!(error(&result).contains("more than one result set"), "{}", error(&result));
            }
        }
        admin.query_drop(format!("DROP PROCEDURE {name}")).await.unwrap();
        admin.disconnect().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_checks_the_certificate() {
    let (Some(address), Some(ca)) = (setting("MYSQL"), setting("CA")) else { return };
    let with = |tls: Value| {
        let server = server("mysql-server", &address, json!({"database": "test", "usetls": true, "tls": "9"}));
        vec![tls, server, node("mysql", json!({"query": "SHOW STATUS LIKE 'Ssl_version'"}))]
    };
    let result = run(with(tls(&ca)), vec![msg(json!({}))], 1).await;
    assert!(get(&result[0], "payload")[0]["Value"].as_str().unwrap().starts_with("TLSv1."));
    let unknown = json!({"id": "9", "type": "tls-config", "verifyservercert": true});
    let result = run(with(unknown), vec![], 1).await;
    assert!(error(&result[0]).contains("certificate"), "{}", error(&result[0]));
}
