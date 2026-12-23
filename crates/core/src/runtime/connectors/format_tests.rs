//! The parts of the Manifest format that the catalog needs: settings, logins, bodies, pages.

use std::time::Duration;

use serde_json::{Value, json};

use super::Manifest;
use super::tests::{Mock, engine_with, flows, msg, run};

/// A Manifest of one operation `x` on `https://api.example.com`, with `more` at its top.
fn manifest(operation: Value, more: Value) -> Value {
    let mut item = json!({"id": "x", "name": "X", "method": "GET", "path": "/items"});
    item.as_object_mut().unwrap().extend(operation.as_object().cloned().unwrap());
    let mut manifest = json!({
        "format": 1, "id": "example", "name": "Example", "source": [{"url": "https://example.com/docs", "license": "MIT"}],
        "hosts": ["api.example.com"], "baseUrl": "https://api.example.com/v1",
        "logins": [{"type": "bearer", "label": "Token"}], "operations": [item]
    });
    manifest.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
    manifest
}

/// A flow with the operation `x`, its fields, and the parts of the Account.
struct Case {
    manifest: Value,
    fields: Value,
    settings: Value,
    auth: &'static str,
    credentials: Value,
}

impl Case {
    fn new(operation: Value, more: Value) -> Self {
        let credentials = json!({"token": "SECRET-1", "user": "ann@example.com"});
        Case { manifest: manifest(operation, more), fields: json!({}), settings: json!({}), auth: "", credentials }
    }

    fn engine(&self, mock: &Mock) -> crate::Result<crate::runtime::engine::Engine> {
        let mut nodes = flows("example", "x", self.fields.clone(), json!({}));
        nodes[1]["settings"] = self.settings.clone();
        nodes[1]["auth"] = json!(self.auth);
        engine_with(mock.redirect(&self.manifest.to_string()), nodes, self.credentials.clone())
    }

    async fn run(&self, mock: &Mock) -> Result<Value, String> {
        mock.calls().clear();
        run(&self.engine(mock).unwrap(), json!({"payload": 0})).await
    }
}

/// Read the first call. Two `mock.calls()` in one expression would wait for each other.
fn first<T>(mock: &Mock, read: impl FnOnce(&super::tests::Call) -> T) -> T {
    read(&mock.calls()[0])
}

fn refused(manifest: Value) -> String {
    Manifest::parse(&manifest.to_string()).map(drop).unwrap_err()
}

// ---- A host of the Account

fn site(host: &str, base: &str) -> Value {
    manifest(json!({}), json!({"hosts": [host], "baseUrl": base, "settings": [{"name": "site", "label": "Site"}]}))
}

fn resolve(manifest: &Value, settings: Value) -> Result<Manifest, String> {
    Manifest::parse(&manifest.to_string()).unwrap().resolve(settings.as_object().unwrap())
}

#[test]
fn a_setting_gives_one_label_of_a_host_of_the_manifest() {
    let good = site("{site}.example.com", "https://{site}.example.com/v1");
    let resolved = resolve(&good, json!({"site": " acme-1 "})).unwrap();
    assert_eq!(resolved.base_url, "https://acme-1.example.com/v1");
    let allows = |url: &str| resolved.allows(&url::Url::parse(url).unwrap());
    assert!(allows("https://acme-1.example.com/x"));
    // Not the site of another customer, not the domain, not another port, not HTTP.
    for url in [
        "https://other.example.com/",
        "https://example.com/",
        "https://a.acme-1.example.com/",
        "https://acme-1.example.com:8443/",
        "http://acme-1.example.com/",
        "https://acme-1.example.com.evil.example/",
    ] {
        assert!(!allows(url), "{url}");
    }
    let long = "a".repeat(64);
    for value in
        ["evil.com/", "evil.com#", "a.b", "a:1", "a@b", "a/b", "a?b", "a\\b", "{token}", "é", "..", &long, "", " "]
    {
        let error = resolve(&good, json!({"site": value})).unwrap_err();
        assert!(error.contains("setting `site`"), "{value}: {error}");
    }
    assert!(resolve(&good, json!({})).unwrap_err().contains("no value"));
    assert!(resolve(&good, json!({"site": "a", "sites": "b"})).unwrap_err().contains("unknown setting"));

    // The domain of the service must be in the Manifest.
    for host in [
        "{site}",
        "{site}.com",
        "api.{site}",
        "{site}{site}.example.com",
        "{site}.{site}.example.com",
        "{other}.example.com",
        "{site.example.com",
    ] {
        assert!(refused(site(host, "https://api.example.com")).contains("host"), "{host}");
    }
    assert!(refused(site("{site}.example.com", "https://{site}.evil.example/v1")).contains("hosts"));
    assert!(refused(site("{site}.example.com", "http://{site}.example.com/v1")).contains("HTTPS"));
}

#[test]
fn an_option_can_be_a_domain_and_each_one_is_checked() {
    let with = |settings: Value| {
        manifest(json!({}), json!({"hosts": ["api.{site}"], "baseUrl": "https://api.{site}/v1", "settings": settings}))
    };
    let good = with(
        json!([{"name": "site", "label": "Site", "options": ["example.com", "example.eu"], "default": "example.eu"}]),
    );
    assert_eq!(resolve(&good, json!({})).unwrap().base_url, "https://api.example.eu/v1");
    assert_eq!(resolve(&good, json!({"site": "example.com"})).unwrap().base_url, "https://api.example.com/v1");
    assert!(resolve(&good, json!({"site": "example.org"})).is_err());
    assert!(
        refused(with(json!([{"name": "site", "label": "Site", "options": ["example.com", "a b"]}])))
            .contains("baseUrl")
    );
    let other = json!([{"name": "site", "label": "Site", "options": ["example.com"], "default": "example.org"}]);
    assert!(refused(with(other)).contains("not permitted"));
    // A value of the path only.
    let path = manifest(
        json!({}),
        json!({"baseUrl": "https://api.example.com/{org}", "settings": [{"name": "org", "label": "Org"}]}),
    );
    assert_eq!(resolve(&path, json!({"org": "a.b_c"})).unwrap().base_url, "https://api.example.com/a.b_c");
    for value in ["..", ".", "a/b", "a%2Fb"] {
        assert!(resolve(&path, json!({"org": value})).is_err(), "{value}");
    }
}

fn own_server() -> Value {
    let server = json!([{"name": "server", "label": "Server", "server": true}]);
    manifest(json!({}), json!({"hosts": ["{server}"], "baseUrl": "{server}/api", "settings": server}))
}

#[test]
fn a_server_of_the_account_is_one_host() {
    let good = own_server();
    let resolved = resolve(&good, json!({"server": "https://Git.example.org:8443/sub/"})).unwrap();
    assert_eq!(resolved.base_url, "https://git.example.org:8443/sub/api");
    let allows = |url: &str| resolved.allows(&url::Url::parse(url).unwrap());
    assert!(allows("https://git.example.org:8443/"));
    assert!(
        !allows("https://git.example.org/")
            && !allows("https://example.org:8443/")
            && !allows("http://git.example.org:8443/")
    );
    // This machine is the only one without HTTPS.
    assert!(resolve(&good, json!({"server": "http://127.0.0.1:3000"})).is_ok());
    for value in [
        "http://git.example.org",
        "git.example.org",
        "https://u:p@git.example.org",
        "https://git.example.org/?a=1",
        "https://git.example.org/#a",
        "ftp://git.example.org",
        "https://git.example.org/{token}",
        "file:///etc",
    ] {
        assert!(resolve(&good, json!({"server": value})).is_err(), "{value}");
    }
    let mut both = good.clone();
    both["settings"][0]["options"] = json!(["https://a.example.com"]);
    assert!(refused(both).contains("no `options`"));
    for name in ["token", "user", "a-b", ""] {
        let mut wrong = good.clone();
        wrong["settings"][0]["name"] = json!(name);
        assert!(refused(wrong).contains("name"), "{name}");
    }
}

#[tokio::test]
async fn the_credentials_stay_on_the_server_of_the_account() {
    let (mock, other) = (Mock::start().await, Mock::start().await);
    let mut case = Case { manifest: own_server(), ..Case::new(json!({}), json!({})) };
    case.settings = json!({"server": mock.url("")});
    assert_eq!(case.run(&mock).await.unwrap(), json!({}));
    assert_eq!(
        first(&mock, |call| (call.target.clone(), call.auth().to_owned())),
        ("/api/items".into(), "Bearer SECRET-1".into())
    );
    mock.reply(302, vec![("location", other.url("/steal"))], json!({}));
    assert!(case.run(&mock).await.unwrap_err().contains("not in the Manifest"));
    case.manifest["operations"][0]["pagination"] = json!({"next": {"url": "next"}});
    case.manifest["operations"][0]["result"] = json!("items");
    mock.reply(200, vec![], json!({"items": [1], "next": other.url("/steal")}));
    assert!(case.run(&mock).await.unwrap_err().contains("not in the Manifest"));
    assert_eq!(other.calls().len(), 0);

    // The deploy refuses an Account without its setting.
    case.settings = json!({});
    assert!(format!("{:#}", case.engine(&mock).unwrap_err()).contains("setting `server`"));
}

// ---- Logins

#[tokio::test]
async fn each_login_puts_the_credentials_at_its_place() {
    let mock = Mock::start().await;
    let logins = json!([
        {"type": "header", "label": "Key", "values": {"X-Api-Key": "{token}", "Authorization": "Key {token}"}},
        {"type": "query", "label": "Key", "values": {"key": "{token}"}},
        {"type": "basic", "label": "Email and token", "userLabel": "Email", "user": "{user}/token"},
    ]);
    let mut case = Case::new(json!({}), json!({"logins": logins}));
    case.run(&mock).await.unwrap();
    assert_eq!(first(&mock, |call| call.auth().to_owned()), "Key SECRET-1");
    assert_eq!(first(&mock, |call| call.headers["x-api-key"].clone()), "SECRET-1");
    case.auth = "query";
    // The service can repeat the key in the URL of the next page, or not.
    case.manifest["operations"][0]["pagination"] = json!({"next": {"link": true}});
    let next = |path: &str| vec![("link", format!("<{}>; rel=\"next\"", mock.url(path)))];
    mock.reply(200, next("/v1/items?page=2"), json!([1])).reply(200, next("/v1/items?key=SECRET-1&page=3"), json!([2]));
    mock.reply(200, vec![], json!([3]));
    assert_eq!(case.run(&mock).await.unwrap(), json!([1, 2, 3]));
    let targets: Vec<String> = mock.calls().iter().map(|c| c.target.clone()).collect();
    assert_eq!(targets, ["/v1/items?key=SECRET-1", "/v1/items?page=2&key=SECRET-1", "/v1/items?key=SECRET-1&page=3"]);
    assert_eq!(mock.calls()[0].auth(), "");

    case.auth = "basic";
    case.manifest["operations"][0]["pagination"] = Value::Null;
    // `ann@example.com/token:SECRET-1`. The error of the service repeats all its forms.
    let basic = "YW5uQGV4YW1wbGUuY29tL3Rva2VuOlNFQ1JFVC0x";
    mock.reply(401, vec![], json!({"m": format!("bad SECRET-1 {basic}")}));
    let error = case.run(&mock).await.unwrap_err();
    assert_eq!(error, "Example: HTTP 401: {\"m\":\"bad *** ***\"}");
    assert_eq!(mock.calls()[0].auth(), format!("Basic {basic}"));
    case.credentials["user"] = json!("a:b");
    assert!(case.run(&mock).await.unwrap_err().contains("`:`"));
    case.credentials["user"] = json!("");
    assert!(case.run(&mock).await.unwrap_err().contains("no value for `Email`"));
    assert_eq!(mock.calls().len(), 0);

    let refused = |login: Value| refused(manifest(json!({}), json!({"logins": login})));
    assert!(
        refused(json!([{"type": "header", "label": "K", "values": {"X-Key": "abc"}}])).contains("`{token}` is missing")
    );
    assert!(refused(json!([{"type": "header", "label": "K", "values": {"Host": "{token}"}}])).contains("`Host`"));
    assert!(refused(json!([{"type": "header", "label": "K", "values": {"A": "{token}{user}"}}])).contains("userLabel"));
    assert!(refused(json!([{"type": "basic", "label": "K"}])).contains("userLabel"));
    assert!(
        refused(json!([{"type": "client", "label": "K", "tokenUrl": "https://evil.example/t", "scopes": []}]))
            .contains("tokenUrl")
    );
    assert!(
        refused(json!([{"type": "oauth2", "label": "K", "tokenUrl": "https://api.example.com/t", "scopes": []}]))
            .contains("authorizeUrl")
    );
    let client = json!([{"type": "client", "label": "K", "tokenUrl": "https://api.example.com/t", "scopes": [], "tokenHeader": "Authorization"}]);
    assert!(refused(client).contains("`Authorization`"));
}

#[tokio::test]
async fn a_login_can_be_in_the_body() {
    let mock = Mock::start().await;
    let login =
        json!([{"type": "body", "label": "Key", "userLabel": "Id", "values": {"key": "{token}", "id": "{user}"}}]);
    let fields = json!([{"name": "to", "label": "To", "in": "body"}]);
    let mut case = Case::new(json!({"method": "POST", "fields": fields}), json!({"logins": login}));
    case.fields = json!({"to": text("é")});
    case.credentials = json!({"token": "SECRET-1", "user": "ID/1"});
    // The error of the service repeats the two secrets, also as they are in a form.
    mock.reply(400, vec![], json!({"m": "SECRET-1 ID/1 ID%2F1"}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 400: {\"m\":\"*** *** ***\"}");
    assert_eq!(
        first(&mock, |call| (call.json(), call.target.clone())),
        (json!({"to": "é", "key": "SECRET-1", "id": "ID/1"}), "/v1/items".into())
    );
    case.manifest["operations"][0]["bodyType"] = json!("form");
    case.run(&mock).await.unwrap();
    assert_eq!(first(&mock, |call| call.body.clone()), "to=%C3%A9&key=SECRET-1&id=ID%2F1");
    // Another host does not get the body.
    let other = Mock::start().await;
    mock.reply(307, vec![("location", other.url("/steal"))], json!({}));
    assert!(case.run(&mock).await.unwrap_err().contains("not in the Manifest"));
    assert_eq!(other.calls().len(), 0);

    // A GET has no body.
    let mut get = Case::new(json!({}), json!({"logins": login}));
    get.credentials = case.credentials.clone();
    get.run(&mock).await.unwrap();
    assert_eq!(
        first(&mock, |call| (call.target.clone(), call.body.clone())),
        ("/v1/items?key=SECRET-1&id=ID%2F1".into(), "".into())
    );

    // An Operation cannot replace a value of the login.
    let field =
        |place: &str, kind: &str, key: &str| json!({"name": "f", "label": "F", "in": place, "type": kind, "key": key});
    for (operation, wanted) in [
        (json!({"method": "POST", "fields": [field("body", "string", "key.a")]}), "value of the login"),
        (json!({"fields": [field("query", "string", "id")]}), "value of the login"),
        (json!({"method": "POST", "body": {"key": "x"}}), "value of the login"),
        (json!({"method": "POST", "fields": [field("content", "json", "f")]}), "`content`"),
    ] {
        assert!(refused(manifest(operation, json!({"logins": login}))).contains(wanted), "{wanted}");
    }
}

#[tokio::test]
async fn a_client_token_can_be_in_its_own_header() {
    let mock = Mock::start().await;
    let login = json!([{"type": "client", "label": "App", "tokenUrl": "https://api.example.com/token", "scopes": [], "tokenHeader": "X-Token"}]);
    let mut case = Case::new(json!({}), json!({"logins": login}));
    case.auth = "client";
    case.credentials = json!({"clientId": "ID", "clientSecret": "SECRET-2"});
    mock.reply(200, vec![], json!({"access_token": "T1", "expires_in": 3600})).reply(200, vec![], json!({}));
    case.run(&mock).await.unwrap();
    let calls = mock.calls();
    assert_eq!((calls[1].auth(), calls[1].headers["x-token"].to_str().unwrap()), ("", "T1"));
}

#[tokio::test]
async fn a_client_login_gets_one_token_and_a_new_one_after_a_401() {
    let mock = Mock::start().await;
    let login = json!([{"type": "client", "label": "App", "tokenUrl": "https://api.example.com/token", "scopes": ["a", "b"], "clientAuth": "basic"}]);
    let mut case = Case::new(json!({}), json!({"logins": login}));
    case.auth = "client";
    case.credentials = json!({"clientId": "ID", "clientSecret": "SECRET-2"});
    let engine = case.engine(&mock).unwrap();
    let token = |name: &str, seconds: u64| json!({"access_token": name, "expires_in": seconds});
    // The first token ends soon, so the second message gets a new one. The fourth request is refused.
    mock.reply(200, vec![], token("T1", 10)).reply(200, vec![], json!({})).reply(200, vec![], token("T2", 3600));
    mock.reply(200, vec![], json!({})).reply(200, vec![], json!({})).reply(401, vec![], json!({}));
    mock.reply(200, vec![], token("T3", 3600));
    let messages = (0..4).map(|_| msg(json!({"payload": 0}))).collect();
    let out = engine.run_once_with_inject(4, Duration::from_secs(10), messages).await.unwrap();
    assert!(out.iter().all(|msg| serde_json::to_value(msg).unwrap().get("error").is_none()));
    let calls: Vec<String> = mock.calls().iter().map(|c| format!("{} {}", c.target, c.auth())).collect();
    let basic = "/token Basic SUQ6U0VDUkVULTI=";
    let item = |token: &str| format!("/v1/items Bearer {token}");
    assert_eq!(calls, [basic, &item("T1"), basic, &item("T2"), &item("T2"), &item("T2"), basic, &item("T3")]);
    assert_eq!(first(&mock, |call| call.body.clone()), "grant_type=client_credentials&scope=a+b");
    // The token is in memory only.
    assert!(!engine.node_credentials("a1").unwrap().to_string().contains("T3"));
    case.credentials = json!({"clientId": "ID"});
    assert!(case.run(&mock).await.unwrap_err().contains("no client id or no client secret"));
}

#[tokio::test]
async fn a_client_login_can_have_another_grant_and_a_setting() {
    let mock = Mock::start().await;
    let login = json!([{
        "type": "client", "label": "App", "tokenUrl": "https://api.example.com/token", "scopes": [], "clientAuth": "basic",
        "tokenParams": {"grant_type": "account_credentials", "account_id": "{account}"}
    }]);
    let more = json!({"logins": login, "settings": [{"name": "account", "label": "Account id"}]});
    let mut case = Case::new(json!({}), more.clone());
    case.credentials = json!({"clientId": "ID", "clientSecret": "SECRET-2"});
    case.auth = "client";
    case.settings = json!({"account": "a-B_1"});
    mock.reply(200, vec![], json!({"access_token": "T1", "expires_in": 3600})).reply(200, vec![], json!({}));
    case.run(&mock).await.unwrap();
    {
        let calls = mock.calls();
        assert_eq!(calls[0].body, "grant_type=account_credentials&account_id=a-B_1");
        assert_eq!((calls[0].auth(), calls[1].auth()), ("Basic SUQ6U0VDUkVULTI=", "Bearer T1"));
    }
    // The value of a setting cannot add a parameter.
    case.settings = json!({"account": "a&scope=x"});
    assert!(format!("{:#}", case.engine(&mock).unwrap_err()).contains("not permitted"));

    for (name, value) in [("client_secret", "x"), ("scope", "x"), ("account_id", "{other}"), ("account_id", "{token}")]
    {
        let mut wrong = more.clone();
        wrong["logins"][0]["tokenParams"] = json!({name: value});
        assert!(refused(manifest(json!({}), wrong)).contains("bad `tokenParams`"), "{name}");
    }
    let mut wrong = more;
    wrong["logins"][0]["type"] = json!("oauth2");
    wrong["logins"][0]["authorizeUrl"] = json!("https://api.example.com/login");
    assert!(refused(manifest(json!({}), wrong)).contains("only a `client` login"));
}

#[tokio::test]
async fn an_aws_login_signs_each_request() {
    let mock = Mock::start().await;
    let login = json!([{"type": "aws", "label": "Access key", "userLabel": "Access key id", "service": "lambda", "region": "{region}"}]);
    let settings = json!([{"name": "region", "label": "Region", "options": ["eu-west-3", "us-east-1"]}]);
    let more = json!({"logins": login, "settings": settings});
    let fields = json!([
        {"name": "arn", "label": "A", "in": "path", "required": true},
        {"name": "tag", "label": "T", "in": "query"},
    ]);
    let operation = json!({
        "method": "POST", "path": "/f/{arn}", "fields": fields, "query": {"Z": "1"}, "body": {"a": 1},
        "headers": {"Content-Type": "application/x-amz-json-1.0", "X-Amz-Target": "Example.Do"}
    });
    let mut case = Case::new(operation.clone(), more.clone());
    case.fields = json!({"arn": text("a:b c"), "tag": text("x y+z")});
    case.settings = json!({"region": "eu-west-3"});
    case.credentials = json!({"token": "SECRET-1", "user": "KEY-ID"});
    // The signature is for one URL, so the second one has its own.
    mock.reply(307, vec![("location", "/other".to_owned())], json!({})).reply(200, vec![], json!({}));
    case.run(&mock).await.unwrap();
    {
        let calls = mock.calls();
        assert_eq!(
            (calls[0].target.as_str(), calls[1].target.as_str()),
            ("/v1/f/a%3Ab%20c?Z=1&tag=x%20y%2Bz", "/other")
        );
        for (call, path, query) in [(&calls[0], "/v1/f/a%3Ab%20c", "Z=1&tag=x%20y%2Bz"), (&calls[1], "/other", "")] {
            let header = |name: &str| (name.to_owned(), call.headers[name].to_str().unwrap().to_owned());
            let scope =
                super::aws::Scope { key_id: "KEY-ID", secret: "SECRET-1", region: "eu-west-3", service: "lambda" };
            let signed = ["host", "x-amz-date", "content-type", "x-amz-target"].map(header);
            let wanted = super::aws::authorization(&scope, "POST", path, query, &signed, call.body.as_bytes());
            assert_eq!(call.headers.get_all("authorization").iter().collect::<Vec<_>>(), [wanted.as_str()]);
        }
    }
    mock.reply(403, vec![], json!({"message": "KEY-ID SECRET-1"}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 403: {\"message\":\"*** ***\"}");

    let mut wrong = more;
    wrong["logins"][0]["region"] = json!("{other}");
    assert!(refused(manifest(operation, wrong)).contains("bad `region`"));
}

#[tokio::test]
async fn a_jwt_login_signs_a_token_for_each_request() {
    use base64::Engine as _;
    let mock = Mock::start().await;
    let login = json!([{"type": "jwt", "label": "Admin key", "scheme": "Ghost", "audience": "/admin/"}]);
    let mut case = Case::new(json!({}), json!({"logins": login}));
    case.credentials = json!({"token": "key1:5ec4e7"});
    let now = super::unix_now();
    case.run(&mock).await.unwrap();
    let token = first(&mock, |call| call.auth().strip_prefix("Ghost ").unwrap().to_owned());
    let part = |i: usize| -> Value {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token.split('.').nth(i).unwrap()).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    assert_eq!(part(0), json!({"alg": "HS256", "typ": "JWT", "kid": "key1"}));
    let (issued, ends) = (part(1)["iat"].as_u64().unwrap(), part(1)["exp"].as_u64().unwrap());
    assert!((now..now + 10).contains(&issued) && ends == issued + 300 && part(1)["aud"] == "/admin/");
    mock.reply(401, vec![], json!({"m": "secret 5ec4e7"}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 401: {\"m\":\"secret ***\"}");
    // The error of a bad key does not show it.
    for key in ["5ec4e7", "key1:xyz", "key1:", ":5ec4e7"] {
        case.credentials = json!({"token": key});
        let error = case.run(&mock).await.unwrap_err();
        assert_eq!(error, "Example: the token is not `id:secret` with a hexadecimal secret", "{key}");
    }
    assert_eq!(mock.calls().len(), 0);
    let bad = json!([{"type": "jwt", "label": "K", "scheme": "A\r\nB", "audience": "x"}]);
    assert!(refused(manifest(json!({}), json!({"logins": bad}))).contains("`scheme`"));
}

fn s3() -> Case {
    let login = json!([{"type": "aws", "label": "Secret", "userLabel": "Id", "service": "s3", "region": "eu-west-3"}]);
    let fields = json!([
        {"name": "key", "label": "K", "in": "path", "required": true, "slashes": true},
        {"name": "file", "label": "F", "in": "content", "type": "file"},
    ]);
    let operation = json!({"method": "PUT", "path": "/b/{key}", "fields": fields, "response": "xml"});
    let mut case = Case::new(operation, json!({"logins": login, "errors": {"message": "Message"}}));
    case.credentials = json!({"token": "SECRET-1", "user": "KEY-ID", "extra": "SESSION-1"});
    case.fields = json!({"key": text("a b/é+(1).txt"), "file": text("hello")});
    case
}

#[tokio::test]
async fn an_s3_request_has_one_encoding_the_hash_of_the_body_and_the_session_token() {
    let mock = Mock::start().await;
    let mut case = s3();
    mock.reply_xml(200, "");
    assert_eq!(case.run(&mock).await.unwrap(), Value::Null);
    let path = "/v1/b/a%20b/%C3%A9%2B%281%29.txt";
    let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    first(&mock, |call| {
        assert_eq!((call.target.as_str(), call.body.as_str()), (path, "hello"));
        assert_eq!(call.headers["x-amz-content-sha256"], hash);
        assert_eq!(call.headers["x-amz-security-token"], "SESSION-1");
        let header = |name: &str| (name.to_owned(), call.headers[name].to_str().unwrap().to_owned());
        let names = ["host", "x-amz-date", "content-type", "x-amz-content-sha256", "x-amz-security-token"];
        let scope = super::aws::Scope { key_id: "KEY-ID", secret: "SECRET-1", region: "eu-west-3", service: "s3" };
        let wanted = super::aws::authorization(&scope, "PUT", path, "", &names.map(header), b"hello");
        assert_eq!(call.auth(), wanted);
    });
    // The error of a file is XML too, and it does not show the three secrets.
    let error = "<?xml version=\"1.0\"?><Error><Message>no KEY-ID SECRET-1 SESSION-1</Message></Error>";
    for response in ["xml", "binary"] {
        case.manifest["operations"][0]["response"] = json!(response);
        mock.reply_xml(403, error);
        assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 403: no *** *** ***");
    }
    // A key of an IAM user has no session token.
    case.credentials = json!({"token": "SECRET-1", "user": "KEY-ID"});
    case.run(&mock).await.unwrap();
    assert!(first(&mock, |call| !call.headers.contains_key("x-amz-security-token")));
    case.credentials = json!({"token": "SECRET-1", "user": "KEY-ID", "extra": "a\r\nX: 1"});
    assert!(case.run(&mock).await.unwrap_err().contains("not permitted"));
}

fn session() -> Value {
    json!({"hosts": ["api.example.com", "login.example.com"], "logins": [{
        "type": "session", "label": "Password", "userLabel": "User", "url": "https://login.example.com/session",
        "body": {"id": "{user}", "password": "{token}"}, "token": "data.jwt", "values": {"X-Session": "S {token}"}
    }], "errors": {"message": "message"}})
}

#[tokio::test]
async fn a_session_login_gets_one_token_for_many_requests() {
    let mock = Mock::start().await;
    let mut case = Case::new(json!({}), session());
    let token = |token: &str| json!({"data": {"jwt": token}});
    let seen = || -> Vec<String> {
        let read = |call: &super::tests::Call| match call.headers.get("x-session") {
            Some(value) => value.to_str().unwrap().to_owned(),
            None => format!("{} {} {}", call.method, call.target, call.body),
        };
        std::mem::take(&mut *mock.calls()).iter().map(read).collect()
    };
    let login = r#"POST /session {"id":"ann@example.com","password":"SECRET-1"}"#;
    // The service ends the session before the third message: one new login, then the same request.
    mock.reply(200, vec![], token("T1")).reply(200, vec![], json!({})).reply(200, vec![], json!({}));
    mock.reply(401, vec![], json!({})).reply(200, vec![], token("T2"));
    let messages = (0..3).map(|_| msg(json!({"payload": 0}))).collect();
    let engine = case.engine(&mock).unwrap();
    let out = engine.run_once_with_inject(3, Duration::from_secs(10), messages).await.unwrap();
    assert!(out.iter().all(|msg| serde_json::to_value(msg).unwrap().get("error").is_none()));
    assert_eq!(seen(), [login, "S T1", "S T1", "S T1", login, "S T2"]);
    // The token is in memory only.
    assert!(!engine.node_credentials("a1").unwrap().to_string().contains("T2"));
    // The error shows no secret, and the password does not follow a redirect.
    mock.reply(400, vec![], json!({"message": "bad SECRET-1"}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: login refused (HTTP 400): bad ***");
    mock.reply(200, vec![], token("T3")).reply(500, vec![], json!({"message": "T3 SECRET-1"}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 500: *** ***");
    mock.reply(307, vec![("location", mock.url("/other"))], token("T3"));
    let error = case.run(&mock).await.unwrap_err();
    assert_eq!((error.as_str(), seen().len()), ("Example: login refused (HTTP 307): no token in the response", 1));

    // The end of a JWT, for a service that does not answer HTTP 401: the first token ends, the second does not.
    let jwt = |end: u64| {
        use base64::Engine as _;
        let claims = json!({ "exp": end }).to_string();
        format!("e30.{}.x", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims))
    };
    let (old, new) = (jwt(super::unix_now() + 30), jwt(super::unix_now() + 3600));
    mock.reply(200, vec![], token(&old)).reply(200, vec![], json!({})).reply(200, vec![], token(&new));
    let messages = (0..3).map(|_| msg(json!({"payload": 0}))).collect();
    case.engine(&mock).unwrap().run_once_with_inject(3, Duration::from_secs(10), messages).await.unwrap();
    let (old, new) = (format!("S {old}"), format!("S {new}"));
    assert_eq!(seen(), [login, &old, login, &new, &new]);

    case.credentials = json!({"token": "SECRET-1"});
    assert!(case.run(&mock).await.unwrap_err().contains("no value for `User`"));

    let bad = |key: &str, value: Value| {
        let mut wrong = session();
        wrong["logins"][0][key] = value;
        refused(manifest(json!({}), wrong))
    };
    assert!(bad("url", json!("https://evil.example/session")).contains("hosts"));
    assert!(bad("url", json!("http://login.example.com/session")).contains("HTTPS"));
    assert!(bad("body", json!({"id": "{user}"})).contains("`{token}` is missing"));
    assert!(bad("body", json!({"password": "{token}"})).contains("do not agree"));
    assert!(bad("values", json!({"X-Session": "x"})).contains("not in `values`"));
    assert!(bad("values", json!({"Host": "{token}"})).contains("not permitted"));
}

#[tokio::test]
async fn an_oauth2_login_can_have_a_third_value() {
    let mock = Mock::start().await;
    let login = json!([{"type": "client", "label": "App", "tokenUrl": "https://api.example.com/token", "scopes": [],
        "extraLabel": "Developer token", "headers": {"developer-token": "{extra}", "Client-Id": "{clientId}"}}]);
    let mut case = Case::new(json!({}), json!({"logins": login}));
    case.auth = "client";
    case.credentials = json!({"clientId": "ID-1", "clientSecret": "SECRET-2", "extra": "DEV-1"});
    let token = json!({"access_token": "T1"});
    mock.reply(200, vec![], token.clone()).reply(400, vec![], json!({"m": "DEV-1 T1"}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 400: {\"m\":\"*** ***\"}");
    {
        let calls = mock.calls();
        // The third value is for the service, not for the login.
        assert!(!calls[0].headers.contains_key("developer-token") && !calls[0].body.contains("DEV-1"));
        assert_eq!(calls[1].headers["developer-token"], "DEV-1");
        assert_eq!(calls[1].headers["client-id"], "ID-1");
        assert_eq!(calls[1].auth(), "Bearer T1");
    }
    case.credentials = json!({"clientId": "ID-1", "clientSecret": "SECRET-2"});
    assert!(case.run(&mock).await.unwrap_err().contains("no value for `Developer token`"));
    assert_eq!(mock.calls().len(), 0);

    let html = super::editor_html(&Manifest::parse(&case.manifest.to_string()).unwrap());
    assert!(html.contains(r#""extra":"Developer token""#) && html.contains("extra: { type: 'password' }"));
    let parsed = Manifest::parse(&case.manifest.to_string()).unwrap();
    assert_eq!(super::credential_fields(&parsed)["extra"], json!({"type": "password"}));
    for (headers, wanted) in [
        (json!({"developer-token": "x"}), "do not agree"),
        (json!({"a": "{extra}", "b": "{token}"}), "do not agree"),
        (json!({"Authorization": "{extra}"}), "not permitted"),
    ] {
        let mut wrong = login.clone();
        wrong[0]["headers"] = headers;
        assert!(refused(manifest(json!({}), json!({"logins": wrong}))).contains(wanted), "{wanted}");
    }
}

#[tokio::test]
async fn a_service_without_a_login_gets_no_credentials() {
    let mock = Mock::start().await;
    let more = json!({"logins": [{"type": "none", "label": "No login"}], "headers": {"X-Date": "{date}"}});
    let mut case = Case::new(json!({}), more);
    case.credentials = json!({});
    case.run(&mock).await.unwrap();
    first(&mock, |call| {
        assert!(!call.headers.contains_key("authorization") && call.target == "/v1/items");
        assert!(call.headers["user-agent"].to_str().unwrap().starts_with("pnex-flow/"));
        assert!(httpdate::parse_http_date(call.headers["x-date"].to_str().unwrap()).is_ok());
    });
    // A login can give the `User-Agent`, for a service that wants the address of the user.
    let login = json!([{"type": "header", "label": "Contact", "values": {"User-Agent": "pnex-flow ({token})"}}]);
    let mut case = Case::new(json!({}), json!({"logins": login}));
    case.credentials = json!({"token": "https://example.com/me"});
    case.run(&mock).await.unwrap();
    let agents = first(&mock, |call| {
        call.headers.get_all("user-agent").iter().map(|v| v.to_str().unwrap().to_owned()).collect::<Vec<_>>()
    });
    assert_eq!(agents, ["pnex-flow (https://example.com/me)"]);
}

// ---- Bodies and responses

#[tokio::test]
async fn an_xml_response_is_json_and_its_list_is_a_list() {
    let mock = Mock::start().await;
    let pagination = json!({"next": {"cursor": {"param": "after", "path": "Next"}}, "omitsEmpty": true});
    let list = json!({"response": "xml", "result": "Items.Item", "pagination": pagination});
    let mut case = Case::new(list, json!({"errors": {"message": "Error.Message"}}));
    // A page with two elements, a page with one, and a page with none. Azure puts a mark at the start.
    mock.reply_xml(
        200,
        "\u{feff}<?xml version=\"1.0\"?><R><Items><Item><K>a &amp; b</K><N>007</N></Item><Item><K> </K></Item></Items><Next>2</Next></R>",
    );
    mock.reply_xml(200, "<R><Items><Item kind=\"x\"><K><![CDATA[<c>]]></K></Item></Items><Next>3</Next></R>");
    mock.reply_xml(200, "<R><Items/><Next/></R>");
    let wanted = json!([{"K": "a & b", "N": "007"}, {"K": " "}, {"$": {"kind": "x"}, "K": "<c>"}]);
    assert_eq!(case.run(&mock).await.unwrap(), wanted);
    assert_eq!(
        mock.calls().iter().map(|c| c.target.clone()).collect::<Vec<_>>(),
        ["/v1/items", "/v1/items?after=2", "/v1/items?after=3"]
    );

    mock.reply_xml(500, "<?xml version=\"1.0\"?><R><Error><Message>SECRET-1 is bad</Message></Error></R>");
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 500: *** is bad");
    for bad in ["<R><Items></R>", "{}", "<R>&evil;</R>"] {
        mock.reply_xml(200, bad);
        assert!(case.run(&mock).await.unwrap_err().contains("not XML"), "{bad}");
    }
    // Without a list, the root element is the payload.
    let item = case.manifest["operations"][0].as_object_mut().unwrap();
    item.remove("result");
    item.remove("pagination");
    mock.reply_xml(200, "<R><A>1</A><A>2</A><B/></R>");
    assert_eq!(case.run(&mock).await.unwrap(), json!({"A": ["1", "2"], "B": ""}));
}

#[tokio::test]
async fn a_json_content_can_have_another_json_type() {
    let mock = Mock::start().await;
    let fields = json!([{"name": "changes", "label": "C", "in": "content", "type": "json"}]);
    let kind = "application/json-patch+json";
    let mut case =
        Case::new(json!({"method": "PATCH", "fields": fields, "headers": {"Content-Type": kind}}), json!({}));
    case.fields = json!({"changes": typed("json", r#"[{"op":"remove","path":"/a"}]"#)});
    case.run(&mock).await.unwrap();
    first(&mock, |call| {
        assert_eq!(call.headers.get_all("content-type").iter().collect::<Vec<_>>(), [kind]);
        assert_eq!(call.json(), json!([{"op": "remove", "path": "/a"}]));
    });
}

fn text(value: &str) -> Value {
    json!({"type": "str", "value": value})
}

fn typed(kind: &str, value: &str) -> Value {
    json!({"type": kind, "value": value})
}

#[tokio::test]
async fn a_form_a_file_and_a_header_carry_their_values() {
    let mock = Mock::start().await;
    let fields = json!([
        {"name": "amount", "label": "A", "in": "body", "type": "number"},
        {"name": "meta", "label": "M", "in": "body", "type": "json"},
        {"name": "card", "label": "C", "in": "body", "key": "card.name"},
    ]);
    let mut case =
        Case::new(json!({"method": "POST", "fields": fields, "bodyType": "form", "body": {"live": false}}), json!({}));
    case.fields =
        json!({"amount": typed("num", "5"), "meta": typed("json", r#"{"a":[{"b":"x&y"},2]}"#), "card": text("é")});
    case.run(&mock).await.unwrap();
    assert_eq!(
        mock.calls()[0].body,
        "live=false&amount=5&meta%5Ba%5D%5B0%5D%5Bb%5D=x%26y&meta%5Ba%5D%5B1%5D=2&card%5Bname%5D=%C3%A9"
    );

    // The bytes of a buffer go out without a change, in a part and as the whole body.
    let fields = json!([
        {"name": "file", "label": "F", "in": "body", "type": "file"},
        {"name": "name", "label": "N", "in": "filename"},
        {"name": "note", "label": "N", "in": "body"},
    ]);
    let mut case = Case::new(json!({"method": "POST", "fields": fields, "bodyType": "multipart"}), json!({}));
    case.fields =
        json!({"file": typed("jsonata", "$formatBase($length('abc'))"), "name": text("a b.txt"), "note": text("hi")});
    case.run(&mock).await.unwrap();
    {
        let calls = mock.calls();
        assert!(calls[0].headers["content-type"].to_str().unwrap().starts_with("multipart/form-data; boundary="));
        let body = &calls[0].body;
        assert!(
            body.contains("name=\"file\"; filename=\"a b.txt\"\r\nContent-Type: text/plain\r\n\r\n3\r\n"),
            "{body}"
        );
        assert!(body.contains("name=\"note\"\r\n\r\nhi\r\n"), "{body}");
    }
    for name in ["a\"; name=\"x", "a\r\nX: 1"] {
        case.fields["name"] = text(name);
        assert!(case.run(&mock).await.unwrap_err().contains("not permitted"), "{name}");
    }

    let fields = json!([
        {"name": "data", "label": "D", "in": "content", "type": "file", "required": true},
        {"name": "path", "label": "P", "in": "headers", "key": "X-Arg.path"},
        {"name": "tag", "label": "T", "in": "headers", "key": "X-Tag"},
        {"name": "kind", "label": "K", "in": "headers", "key": "Content-Type"},
    ]);
    let mut case = Case::new(
        json!({"method": "POST", "fields": fields, "response": "binary", "query": {"alt": "media"}}),
        json!({}),
    );
    case.fields =
        json!({"data": typed("msg", "file"), "path": text("/é😀"), "tag": text("t"), "kind": text("text/csv")});
    let engine = case.engine(&mock).unwrap();
    mock.reply(200, vec![], json!("raw"));
    let file = json!({"type": "Buffer", "data": [104, 105]});
    mock.calls().clear();
    let reply = run(&engine, json!({"file": file})).await.unwrap();
    // The reply `"raw"` with its quotes, as bytes.
    assert_eq!(reply, json!([34, 114, 97, 119, 34]));
    let calls = mock.calls();
    assert_eq!((calls[0].body.as_str(), calls[0].target.as_str()), ("hi", "/v1/items?alt=media"));
    assert_eq!(calls[0].headers.get_all("content-type").iter().collect::<Vec<_>>(), ["text/csv"]);
    assert_eq!(calls[0].headers["x-arg"], r#"{"path":"/\u00e9\ud83d\ude00"}"#);
    assert_eq!(calls[0].headers["x-tag"], "t");
}

#[tokio::test]
async fn a_header_value_cannot_add_a_header() {
    let mock = Mock::start().await;
    let fields = json!([{"name": "tag", "label": "T", "in": "headers", "key": "X-Tag"}]);
    let mut case = Case::new(json!({"fields": fields}), json!({}));
    for value in ["a\r\nX-Evil: 1", "a\nb", "é"] {
        case.fields = json!({"tag": text(value)});
        assert!(case.run(&mock).await.unwrap_err().contains("not permitted"), "{value:?}");
    }
    assert_eq!(mock.calls().len(), 0);
}

#[tokio::test]
async fn a_delete_without_values_has_no_body_and_a_text_is_a_text() {
    let mock = Mock::start().await;
    let case = Case::new(json!({"method": "DELETE", "response": "text"}), json!({}));
    mock.reply(200, vec![], json!("ok"));
    assert_eq!(case.run(&mock).await.unwrap(), json!("\"ok\""));
    assert!(first(&mock, |call| !call.headers.contains_key("content-type") && call.body.is_empty()));
}

#[tokio::test]
async fn a_request_can_have_no_body() {
    let mock = Mock::start().await;
    let case = Case::new(json!({"method": "PUT", "bodyType": "none"}), json!({}));
    case.run(&mock).await.unwrap();
    first(&mock, |call| {
        assert_eq!((call.body.as_str(), call.headers.get("content-type")), ("", None));
        assert_eq!(call.headers["content-length"], "0");
    });
    let wrong = json!({"method": "PUT", "bodyType": "none", "body": {"a": 1}});
    assert!(refused(manifest(wrong, json!({}))).contains("`none`"));
}

#[tokio::test]
async fn a_list_of_errors_is_an_error_with_http_200() {
    let mock = Mock::start().await;
    let operation = json!({"method": "POST", "errorList": "data.make.userErrors", "result": "data.make.id", "body": {"query": "q"}});
    let case = Case::new(operation, json!({"errors": {"list": "errors"}}));
    mock.reply(200, vec![], json!({"errors": [{"message": "no field `x`"}]}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 200: no field `x`");
    mock.reply(200, vec![], json!({"data": {"make": {"id": null, "userErrors": [{"code": 5}]}}}));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 200: {\"code\":5}");
    mock.reply(200, vec![], json!({"errors": [], "data": {"make": {"id": 7, "userErrors": []}}}));
    assert_eq!(case.run(&mock).await.unwrap(), json!(7));
    // A page for a browser is not a message.
    mock.reply(502, vec![], json!(null));
    assert_eq!(case.run(&mock).await.unwrap_err(), "Example: HTTP 502: null");
}

#[test]
fn a_bad_request_shape_is_refused() {
    let field = |place: &str, kind: &str| json!({"name": "f", "label": "F", "in": place, "type": kind});
    let post = |fields: Value, more: Value| {
        let mut operation = json!({"method": "POST", "fields": fields});
        operation.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        refused(manifest(operation, json!({})))
    };
    assert!(post(json!([field("body", "file")]), json!({})).contains("one file"));
    assert!(post(json!([field("filename", "string")]), json!({})).contains("one file"));
    assert!(post(json!([field("content", "json")]), json!({"body": {"a": 1}})).contains("whole body"));
    assert!(post(json!([field("content", "string")]), json!({})).contains("`json` or a `file`"));
    assert!(post(json!([field("query", "file")]), json!({})).contains("in the body"));
    let mut host = field("headers", "string");
    host["key"] = json!("Host");
    assert!(post(json!([host]), json!({})).contains("not permitted"));
    host["key"] = json!("Content-Type");
    assert!(post(json!([host]), json!({})).contains("not permitted"));
    assert!(post(json!([]), json!({"headers": {"Authorization": "x"}})).contains("not permitted"));
    assert!(post(json!([]), json!({"response": "text", "result": "a"})).contains("JSON response"));
    assert!(post(json!([]), json!({"baseUrl": "https://evil.example"})).contains("hosts"));
    assert!(refused(manifest(json!({"fields": [field("content", "json")]}), json!({}))).contains("no body"));
    assert!(refused(manifest(json!({"body": {"a": 1}}), json!({}))).contains("no body"));
    let page = |page: Value| refused(manifest(json!({"pagination": page}), json!({})));
    assert!(page(json!({"next": {"link": true}, "sizeParam": "n"})).contains("bad pagination"));
    assert!(page(json!({"next": {"link": true}, "maxSize": 5})).contains("bad pagination"));
    assert!(page(json!({"next": {"book": true}})).contains("unknown variant"));
    assert!(page(json!({"next": {"link": true}, "omitsEmpty": true})).contains("bad pagination"));
}

// ---- Pages

async fn pages(pagination: Value, replies: Vec<Value>) -> (Result<Value, String>, Vec<String>) {
    let mock = Mock::start().await;
    let case = Case::new(json!({"result": "items", "pagination": pagination}), json!({}));
    for reply in replies {
        mock.reply(200, vec![], reply);
    }
    let result = tokio::time::timeout(Duration::from_secs(10), case.run(&mock)).await.unwrap();
    let calls = mock.calls().iter().map(|c| c.target.trim_start_matches("/v1/items").to_owned()).collect();
    (result, calls)
}

#[tokio::test]
async fn each_kind_of_page_gives_the_whole_list() {
    let items = |items: Value| json!({"items": items});
    // A short page is not the end: a service can give less than the size.
    let page = json!({"next": {"page": {"param": "page", "start": 1}}, "sizeParam": "size", "maxSize": 2});
    let (result, calls) = pages(page.clone(), vec![items(json!([1, 2])), items(json!([3])), items(json!([]))]).await;
    assert_eq!(
        (result.unwrap(), calls),
        (json!([1, 2, 3]), vec!["?size=2&page=1".into(), "?size=2&page=2".into(), "?size=2&page=3".into()])
    );
    // A service that ignores the parameter must not give copies.
    let (result, _) = pages(page, vec![items(json!([1, 2])), items(json!([1, 2]))]).await;
    assert!(result.unwrap_err().contains("same page"));

    let offset = json!({"next": {"offset": {"param": "skip"}}, "sizeParam": "size", "maxSize": 2, "more": "more"});
    let more = |list: Value, more: bool| json!({"items": list, "more": more});
    let (result, calls) = pages(offset, vec![more(json!([1, 2]), true), more(json!([3]), false)]).await;
    assert_eq!((result.unwrap(), calls), (json!([1, 2, 3]), vec!["?size=2".into(), "?size=2&skip=2".into()]));

    // A full page can be the last one.
    let offset = json!({"next": {"offset": {"param": "skip"}}, "sizeParam": "size", "maxSize": 2, "more": "!last"});
    let last = |list: Value, last: bool| json!({"items": list, "last": last});
    let (result, calls) = pages(offset, vec![last(json!([1, 2]), false), last(json!([3, 4]), true)]).await;
    assert_eq!((result.unwrap(), calls.len()), (json!([1, 2, 3, 4]), 2));

    let last = json!({"next": {"last": {"param": "after", "path": "user.id"}}, "sizeParam": "size", "maxSize": 2});
    let user = |id: u64| json!({"user": {"id": id}});
    let (result, calls) = pages(last, vec![items(json!([user(1), user(2)])), items(json!([]))]).await;
    assert_eq!((result.unwrap(), calls), (json!([user(1), user(2)]), vec!["?size=2".into(), "?size=2&after=2".into()]));

    // The URL of the next page: without a host, and at a key with dots.
    let url = json!({"next": {"url": "@odata.next"}});
    let (result, calls) = pages(
        url,
        vec![json!({"items": [1], "@odata.next": "/v1/items?p=2"}), json!({"items": [2], "@odata.next": null})],
    )
    .await;
    assert_eq!((result.unwrap(), calls), (json!([1, 2]), vec!["".into(), "?p=2".into()]));

    // A cursor that the service gives on its last page too.
    let cursor = json!({"next": {"cursor": {"param": "c", "path": "page.end"}}, "more": "page.has"});
    let end = |list: Value, has: bool| json!({"items": list, "page": {"end": 5, "has": has}});
    let (result, calls) = pages(cursor, vec![end(json!([1]), true), end(json!([2]), false)]).await;
    assert_eq!((result.unwrap(), calls), (json!([1, 2]), vec!["".into(), "?c=5".into()]));
}

#[tokio::test]
async fn a_list_that_the_service_omits_is_empty_only_when_the_manifest_says_it() {
    let cursor = json!({"next": {"cursor": {"param": "c", "path": "end"}}});
    let (result, _) = pages(cursor.clone(), vec![json!({"total": 0})]).await;
    assert!(result.unwrap_err().contains("no `items` in the response"));

    let mut omits = cursor;
    omits["omitsEmpty"] = json!(true);
    let (result, _) = pages(omits.clone(), vec![json!({"total": 0})]).await;
    assert_eq!(result.unwrap(), json!([]));
    // An empty page can be before the last one, and another type is still an error.
    let (result, calls) = pages(omits.clone(), vec![json!({"end": "2"}), json!({"items": [1]})]).await;
    assert_eq!((result.unwrap(), calls), (json!([1]), vec!["".into(), "?c=2".into()]));
    let (result, _) = pages(omits, vec![json!({"items": "no"})]).await;
    assert!(result.unwrap_err().contains("not a list"));
}

#[tokio::test]
async fn the_cursor_of_a_graphql_list_is_in_the_variables() {
    let mock = Mock::start().await;
    let pagination = json!({"next": {"cursor": {"param": "variables.after", "path": "end"}}, "sizeParam": "variables.first", "maxSize": 50});
    let operation = json!({"method": "POST", "body": {"query": "q", "variables": {"team": "t"}}, "result": "items", "pagination": pagination});
    let case = Case::new(operation, json!({}));
    mock.reply(200, vec![], json!({"items": [1], "end": "e1"})).reply(200, vec![], json!({"items": [2]}));
    assert_eq!(case.run(&mock).await.unwrap(), json!([1, 2]));
    assert_eq!(mock.calls()[1].json(), json!({"query": "q", "variables": {"team": "t", "first": 50, "after": "e1"}}));
}

#[test]
fn the_editor_gets_the_settings_and_the_logins() {
    let login =
        |kind: &str| json!([{"type": kind, "label": "L", "userLabel": "Second key", "values": {"a": "{token}{user}"}}]);
    let mut own = own_server();
    own["logins"] = login("query");
    let html = super::editor_html(&Manifest::parse(&own.to_string()).unwrap());
    assert!(html.contains(r#""settings":[{"name":"server","label":"Server""#), "settings");
    // A second secret is a password. The user of a `basic` login is not.
    assert!(
        html.contains(r#"<input type="password" id="node-config-input-user">"#)
            && html.contains(r#""user":"Second key""#)
    );
    let basic = json!([{"type": "basic", "label": "L", "userLabel": "Email"}]);
    let fields = |logins: Value| {
        let manifest = Manifest::parse(&manifest(json!({}), json!({"logins": logins})).to_string()).unwrap();
        super::credential_fields(&manifest)["user"].clone()
    };
    assert_eq!((fields(basic), fields(login("header"))), (json!({"type": "text"}), json!({"type": "password"})));
    let places = ["__TYPE__", "__ACCOUNT__", "__USER_INPUT__", "__DATA__", "__TRIGGER__"];
    assert!(places.iter().all(|place| !html.contains(place)));
}

#[test]
fn the_app_gets_the_data_of_the_form() {
    let trigger = json!({"id": "new", "name": "New", "poll": {
        "request": {"method": "GET", "path": "/items"}, "interval": 60, "cursor": {"count": "items"}}});
    let source = manifest(json!({}), json!({ "triggers": [trigger] }));
    let html = super::editor_html(&Manifest::parse(&source.to_string()).unwrap());
    for select in ["select: 'operation', items: M.operations", "select: 'trigger', items: M.triggers"] {
        assert!(html.contains(select), "{select}");
    }
    assert!(html.contains("logins: M.logins, settings: M.settings"));
    // The names that `ui/src/connector.rs` reads.
    let data = html.split_once("const M = ").unwrap().1.lines().next().unwrap().trim_end_matches(';');
    let data: Value = serde_json::from_str(data).unwrap();
    assert!(data["logins"][0]["kind"].is_string() && data["logins"][0]["label"].is_string());
    assert!(data["operations"][0]["list"].is_boolean() && data["operations"][0]["fields"].is_array());
    assert_eq!((&data["triggers"][0]["interval"], &data["triggers"][0]["secret"]), (&json!(60), &Value::Null));
}
