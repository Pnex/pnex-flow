//! The mail nodes against Dovecot (IMAP) and Mailpit (SMTP): see `tests/servers.sh`.
#![cfg(feature = "mail")]

mod support;

use std::time::Duration;

use futures_util::TryStreamExt;
use pnex_flow_core::runtime::model::Variant;
use serde_json::{Value, json};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

type Session = async_imap::Session<TcpStream>;

/// The Dovecot image accepts each user name, with one password: each test has its own mailbox.
async fn imap(address: &str, user: &str) -> Session {
    let mut client = async_imap::Client::new(TcpStream::connect(address).await.unwrap());
    client.read_response().await.unwrap();
    client.login(user, "secret").await.map_err(|(error, _)| error).unwrap()
}

async fn append(session: &mut Session, subject: &str, body: &str) {
    let mail = format!("From: A <a@example.com>\r\nTo: b@example.com\r\nSubject: {subject}\r\n\r\n{body}\r\n");
    session.append("INBOX", None, None, mail).await.unwrap();
}

async fn unread(session: &mut Session) -> usize {
    session.select("INBOX").await.unwrap();
    session.uid_search("UNSEEN").await.unwrap().len()
}

fn reader(address: &str, user: &str, more: Value) -> Vec<Value> {
    let login = json!({"security": "none", "credentials": {"user": user, "password": "secret"}});
    let input = json!({"id": "3", "type": "mail in", "z": "0", "server": "1", "wires": [["f"]]});
    vec![server("imap-server", address, login), merge(input, more)]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_is_read_when_the_flow_took_it() {
    let Some(address) = setting("IMAP") else { return };
    let user = unique("reader");
    let mut session = imap(&address, &user).await;
    for i in 0..3 {
        append(&mut session, &format!("mail {i}"), "text").await;
    }
    let received = run(reader(&address, &user, json!({})), vec![], 3).await;
    let topics: Vec<Value> = received.iter().map(|msg| get(msg, "topic")).collect();
    assert_eq!(topics, ["mail 0", "mail 1", "mail 2"]);
    assert_eq!(get(&received[0], "from"), json!([{"name": "A", "address": "a@example.com"}]));
    // A mail that comes while the node is stopped waits on the server. The others do not come again.
    append(&mut session, "later", "text").await;
    let received = run(reader(&address, &user, json!({})), vec![], 1).await;
    assert_eq!(get(&received[0], "topic"), "later");
    assert_eq!(unread(&mut session).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_mail_comes_at_once() {
    let Some(address) = setting("IMAP") else { return };
    let user = unique("idle");
    let mut session = imap(&address, &user).await;
    // The interval is longer than the limit of the test: only IDLE can tell that a mail is here.
    let receive = tokio::spawn(run_reader(reader(&address, &user, json!({"interval": 600}))));
    tokio::time::sleep(Duration::from_secs(2)).await;
    append(&mut session, "now", "text").await;
    assert_eq!(get(&receive.await.unwrap()[0], "topic"), "now");
}

async fn run_reader(nodes: Vec<Value>) -> Vec<pnex_flow_core::runtime::model::Msg> {
    run(nodes, vec![], 1).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_mail_stays_unread_and_the_others_come() {
    let Some(address) = setting("IMAP") else { return };
    let user = unique("large");
    let mut session = imap(&address, &user).await;
    append(&mut session, "large", &"0123456789\r\n".repeat(100_000)).await;
    append(&mut session, "small", "text").await;
    let received = run(reader(&address, &user, json!({"maxsize": 1})), vec![], 2).await;
    assert!(error(&received[0]).contains("it stays unread"), "{}", error(&received[0]));
    assert_eq!(get(&received[1], "topic"), "small");
    assert_eq!(unread(&mut session).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_parts_of_a_mail_have_their_property() {
    let Some(address) = setting("IMAP") else { return };
    let user = unique("parts");
    let mut session = imap(&address, &user).await;
    let mail = "From: =?utf-8?q?Zo=C3=A9?= <z@example.com>\r\nTo: b@example.com, C <c@example.com>\r\nCc: d@example.com\r\n\
        Subject: =?iso-8859-1?q?=E9t=E9?=\r\nDate: Tue, 14 Nov 2023 23:13:20 +0100\r\nMessage-ID: <1@example.com>\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n\
        --m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n\
        --a\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\ncaf=E9\r\n\
        --a\r\nContent-Type: text/html\r\n\r\n<b>x</b>\r\n--a--\r\n\
        --m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"f.pdf\"\r\n\
        Content-Transfer-Encoding: base64\r\n\r\nAAH/\r\n--m--\r\n";
    session.append("INBOX", None, None, mail).await.unwrap();
    let msg = run(reader(&address, &user, json!({})), vec![], 1).await.remove(0);
    assert_eq!((get(&msg, "topic"), get(&msg, "html")), (json!("été"), json!("<b>x</b>")));
    assert_eq!(get(&msg, "payload").as_str().unwrap().trim(), "café");
    assert_eq!(get(&msg, "from"), json!([{"name": "Zoé", "address": "z@example.com"}]));
    assert_eq!(get(&msg, "to")[1], json!({"name": "C", "address": "c@example.com"}));
    assert_eq!(get(&msg, "cc")[0]["address"], "d@example.com");
    assert_eq!(get(&msg, "messageId"), "1@example.com");
    assert_eq!(millis(msg.get("date").unwrap()), 1_700_000_000_000);
    let file = msg.get_nav("attachments[0]").unwrap().as_object().unwrap();
    assert_eq!((file["filename"].as_str(), file["contentType"].as_str()), (Some("f.pdf"), Some("application/pdf")));
    assert_eq!(file["content"], Variant::Bytes(vec![0, 1, 255]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_error_goes_to_the_catch_node() {
    let Some(address) = setting("IMAP") else { return };
    let login = json!({"security": "none", "credentials": {"user": "u", "password": "wrong"}});
    let nodes = vec![
        server("imap-server", &address, login),
        json!({"id": "3", "type": "mail in", "z": "0", "server": "1", "wires": [["f"]]}),
    ];
    assert!(error(&run(nodes, vec![], 1).await[0]).contains("login"));
}

#[tokio::test(flavor = "multi_thread")]
async fn imap_with_tls_checks_the_certificate() {
    let (Some(plain), Some(tls_address), Some(ca)) = (setting("IMAP"), setting("IMAPS"), setting("CA")) else { return };
    for (security, address) in [("tls", &tls_address), ("starttls", &plain)] {
        let user = unique(security);
        append(&mut imap(&plain, &user).await, security, "text").await;
        let nodes = |config: Value| {
            let login = json!({"security": security, "tls": "9", "credentials": {"user": user, "password": "secret"}});
            let input = json!({"id": "3", "type": "mail in", "z": "0", "server": "1", "wires": [["f"]]});
            vec![config, server("imap-server", address, login), input]
        };
        let unknown = json!({"id": "9", "type": "tls-config", "verifyservercert": true});
        let result = run(nodes(unknown), vec![], 1).await;
        assert!(error(&result[0]).contains("certificate"), "{}", error(&result[0]));
        assert_eq!(get(&run(nodes(tls(&ca)), vec![], 1).await[0], "topic"), security);
    }
}

/// The flow of a `mail out` node. A `complete` node tells that the server took the mail.
fn sender(address: &str, config: Value, more: Value) -> Vec<Value> {
    vec![
        server("smtp-server", address, merge(json!({"security": "none"}), config)),
        merge(node("mail out", json!({"from": "Node <node@example.com>", "wires": []})), more),
        json!({"id": "4", "type": "complete", "z": "0", "scope": ["2"], "wires": [["f"]]}),
    ]
}

/// The HTTP API of Mailpit. A new HTTP client for the tests only is not worth its size.
async fn mailpit(path: &str) -> Vec<u8> {
    let address = setting("MAILPIT").unwrap();
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let start = answer.windows(4).position(|part| part == b"\r\n\r\n").unwrap() + 4;
    answer.split_off(start)
}

async fn sent_to(address: &str) -> Value {
    let list: Value =
        serde_json::from_slice(&mailpit(&format!("/api/v1/search?query=to:%22{address}%22")).await).unwrap();
    assert_eq!(list["messages_count"], 1, "{list}");
    let id = list["messages"][0]["ID"].as_str().unwrap().to_owned();
    serde_json::from_slice(&mailpit(&format!("/api/v1/message/{id}")).await).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_has_all_its_parts() {
    let Some(address) = setting("SMTP") else { return };
    let to = format!("{}@example.com", unique("to"));
    let mut input = msg(json!({"to": [to, "Zoé <z@example.com>"], "cc": "c@example.com", "bcc": "b@example.com",
        "replyTo": "r@example.com", "topic": "été", "payload": "café\n.\nend", "html": "<b>é</b>",
        "from": "attacker@example.com"}));
    let file = [
        ("filename", "é.bin".into()),
        ("content", Variant::Bytes(vec![0, 1, 255])),
        ("contentType", "image/png".into()),
    ];
    input.set("attachments".into(), Variant::Array(vec![Variant::from(file)]));
    get(&run(sender(&address, json!({}), json!({})), vec![input], 1).await[0], "topic");
    let mail = sent_to(&to).await;
    assert_eq!(mail["From"], json!({"Name": "Node", "Address": "node@example.com"}));
    assert_eq!(mail["To"][1], json!({"Name": "Zoé", "Address": "z@example.com"}));
    assert_eq!(
        (&mail["Cc"][0]["Address"], &mail["ReplyTo"][0]["Address"]),
        (&json!("c@example.com"), &json!("r@example.com"))
    );
    assert_eq!((&mail["Subject"], mail["HTML"].as_str().unwrap().trim()), (&json!("été"), "<b>é</b>"));
    assert_eq!(mail["Text"].as_str().unwrap().replace("\r\n", "\n").trim(), "café\n.\nend");
    assert_eq!((&mail["Attachments"][0]["FileName"], &mail["Attachments"][0]["Size"]), (&json!("é.bin"), &json!(3)));
    // The server knows the hidden recipient from the envelope. The mail must not name it.
    let raw = mailpit(&format!("/api/v1/message/{}/raw", mail["ID"].as_str().unwrap())).await;
    let raw = String::from_utf8_lossy(&raw);
    assert!(!raw.contains("\nBcc:") && raw.contains("\nMessage-ID: <") && raw.contains("\nDate: "), "{raw}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_value_never_becomes_a_header_or_a_recipient() {
    let Some(address) = setting("SMTP") else { return };
    let to = format!("{}@example.com", unique("inject"));
    for bad in [
        json!({"to": to, "topic": "a\r\nBcc: victim@example.com"}),
        json!({"to": format!("{to}\r\nRCPT TO:<victim@example.com>")}),
        json!({"to": to, "replyTo": "a@example.com\r\nBcc: victim@example.com"}),
        json!({"to": "not an address"}),
        json!({}),
        json!({"to": to, "payload": "x", "attachments": [{"content": "a"}]}),
        json!({"to": to, "attachments": [{"filename": "a", "content": "a", "contentType": "bad"}]}),
    ] {
        let result = run(sender(&address, json!({}), json!({})), vec![msg(bad.clone())], 1).await;
        assert!(!error(&result[0]).is_empty(), "{bad}");
    }
    let name = json!({"to": to, "payload": "x", "attachments": [{"filename": "a\"\r\nX-Evil: 1", "content": "a"}]});
    run(sender(&address, json!({}), json!({})), vec![msg(name)], 1).await;
    // The addresses of the node have priority over those of the message.
    let fixed = format!("{}@example.com", unique("fixed"));
    let nodes = sender(&address, json!({}), json!({"to": fixed}));
    get(&run(nodes, vec![msg(json!({"to": "other@example.com", "payload": 1}))], 1).await[0], "payload");
    assert_eq!(sent_to(&fixed).await["To"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn smtp_errors_go_to_the_catch_node() {
    let (Some(address), Some(ca)) = (setting("SMTP"), setting("CA")) else { return };
    let mail = || vec![msg(json!({"to": format!("{}@example.com", unique("tls")), "payload": "x"}))];
    let wrong = json!({"credentials": {"user": "pnex", "password": "wrong"}});
    assert!(error(&run(sender(&address, wrong, json!({})), vec![], 1).await[0]).contains("535"));
    let secure = |config: Value| {
        let mut nodes = sender(&address, json!({"security": "starttls", "tls": "9"}), json!({}));
        nodes.push(config);
        nodes
    };
    get(&run(secure(tls(&ca)), mail(), 1).await[0], "payload");
    let unknown = json!({"id": "9", "type": "tls-config", "verifyservercert": true});
    assert!(error(&run(secure(unknown), vec![], 1).await[0]).contains("certificate"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_that_another_client_removes_is_not_an_error() {
    let Some(address) = setting("IMAP") else { return };
    let user = unique("gone");
    let mut session = imap(&address, &user).await;
    append(&mut session, "gone", "text").await;
    session.select("INBOX").await.unwrap();
    session.store("1", "+FLAGS (\\Deleted)").await.unwrap().try_collect::<Vec<_>>().await.unwrap();
    session.expunge().await.unwrap().try_collect::<Vec<_>>().await.unwrap();
    append(&mut session, "here", "text").await;
    assert_eq!(get(&run(reader(&address, &user, json!({})), vec![], 1).await[0], "topic"), "here");
}
