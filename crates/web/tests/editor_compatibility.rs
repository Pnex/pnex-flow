use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use pnex_flow_web::WebServer;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

fn server(editor: &str) -> WebServer {
    let cfg = config::Config::try_from(&json!({"web": {"editorTheme": {"codeEditor": {"lib": editor}}}})).unwrap();
    WebServer::new(concat!(env!("CARGO_MANIFEST_DIR"), "/public"), CancellationToken::new(), &cfg)
}

#[tokio::test]
async fn code_exchange_rejects_unknown_codes() {
    // PNeX Flow has no login strategy, so it never issues an exchange code (upstream `exchangeCodeForToken`).
    let response = server("monaco")
        .router()
        .oneshot(
            Request::post("/auth/token")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("code=expired-or-unknown"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["error"], "Error: Invalid exchange code");
    assert!(body.get("accessToken").is_none());
}

#[tokio::test]
async fn admin_api_does_not_grant_cross_origin_access_by_default() {
    let router = server("monaco").router();
    for method in ["GET", "OPTIONS"] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/settings")
                    .header("origin", "https://unrelated.example")
                    .header("access-control-request-method", "GET")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(!response.headers().contains_key("access-control-allow-origin"));
        if method == "GET" {
            assert_eq!(response.status(), StatusCode::OK);
        }
    }
}

#[tokio::test]
async fn editor_bootstrap_matches_advertised_library() {
    use pnex_flow_core::runtime::{engine::Engine, registry::RegistryBuilder};

    for (requested, effective) in [("monaco", "monaco"), ("ace", "ace"), ("basic", "basic"), ("unknown", "basic")] {
        // Without a runtime the editor page is not served (upstream `ensureRuntimeStarted`).
        let response =
            server(requested).router().oneshot(Request::get("/").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let registry = RegistryBuilder::new().with_builtins().build().unwrap();
        let engine = Engine::with_json(&registry, json!([]), None).unwrap();
        let router = server(requested)
            .with_engine(std::sync::Arc::new(tokio::sync::RwLock::new(engine)), CancellationToken::new())
            .await
            .router();
        let response = router.clone().oneshot(Request::get("/settings").body(Body::empty()).unwrap()).await.unwrap();
        let settings: Value = serde_json::from_slice(&to_bytes(response.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(settings["codeEditor"]["lib"], effective);
        assert_eq!(settings["editorTheme"]["schemes"], json!(["light", "dark"]));

        let response = router.clone().oneshot(Request::get("/theme").body(Body::empty()).unwrap()).await.unwrap();
        let theme: Value = serde_json::from_slice(&to_bytes(response.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(theme["asset"]["vendorMonaco"].as_str().unwrap().is_empty(), effective != "monaco");
        assert_eq!(theme["asset"]["vendorAce"].as_str().unwrap().is_empty(), effective != "ace");

        for path in ["/", "/index.html"] {
            let response = router.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let html = String::from_utf8(to_bytes(response.into_body(), 16384).await.unwrap().to_vec()).unwrap();
            assert_eq!(html.contains("vendor/monaco/monaco-bootstrap.js"), effective == "monaco");
            assert_eq!(html.contains("vendor/ace/ace-bootstrap.js"), effective == "ace");
        }
    }
}

#[tokio::test]
async fn deploy_refuses_a_body_that_is_not_json() {
    // A cross-site page can send text/plain without a CORS preflight: the deploy must refuse it.
    let response = server("monaco")
        .router()
        .oneshot(
            Request::post("/flows").header("content-type", "text/plain").body(Body::from(r#"{"flows":[]}"#)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn file_routes_refuse_path_traversal() {
    let router = server("monaco").router();
    let up = "..%2F".repeat(12);
    for uri in [
        format!("/core/{up}etc%2Fpasswd"),
        format!("/debug/view/{up}etc%2Fpasswd"),
        format!("/icons/{up}etc/passwd"),
        format!("/library/local/flows/{up}etc/passwd"),
        format!("/locales/editor?lng={up}etc"),
    ] {
        let response = router.clone().oneshot(Request::get(&uri).body(Body::empty()).unwrap()).await.unwrap();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("root:"), "{uri} leaked /etc/passwd");
    }
    let response = router
        .oneshot(
            Request::post(format!("/library/local/flows/{up}tmp%2Fpnex-flow-traversal"))
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn deploy_keeps_credentials_out_of_the_flows() {
    use pnex_flow_core::runtime::{engine::Engine, registry::RegistryBuilder};

    let dir = std::env::temp_dir().join(format!("pnex-flow-cred-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let flows_path = dir.join("flows.json");
    let cfg = config::Config::try_from(&json!({
        "home_dir": dir.to_string_lossy(),
        "runtime": {"context": {"default": "memory", "stores": {"memory": {"provider": "memory"}}}}
    }))
    .unwrap();
    let registry = RegistryBuilder::new().with_builtins().build().unwrap();
    let engine = Engine::with_json(&registry, json!([]), Some(cfg.clone())).unwrap();
    let cancel = CancellationToken::new();
    let router = server("monaco")
        .with_registry(registry)
        .await
        .with_flows_file_path(flows_path.clone())
        .await
        .with_engine(std::sync::Arc::new(tokio::sync::RwLock::new(engine)), cancel.clone())
        .await
        .router();

    let flows = json!({"flows": [
        {"id": "100", "type": "tab", "label": "t"},
        {"id": "101", "type": "http request", "z": "100", "url": "http://127.0.0.1:9/", "wires": [],
         "credentials": {"user": "alice", "password": "secret"}}
    ]});
    let deploy = |body: Value| {
        Request::post("/flows")
            .header("content-type", "application/json")
            .header("Node-RED-API-Version", "v2")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let response = router.clone().oneshot(deploy(flows)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let saved = std::fs::read_to_string(&flows_path).unwrap();
    assert!(!saved.contains("secret") && !saved.contains("credentials"), "flows.json holds credentials");
    let cred_file = std::fs::read_to_string(dir.join("flows_cred.json")).unwrap();
    assert!(cred_file.contains("\"$\"") && !cred_file.contains("secret"), "flows_cred.json is not encrypted");

    let response = router.clone().oneshot(Request::get("/flows").body(Body::empty()).unwrap()).await.unwrap();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert!(!String::from_utf8_lossy(&body).contains("secret"));

    let get_creds = || Request::get("/credentials/http-request/101").body(Body::empty()).unwrap();
    let response = router.clone().oneshot(get_creds()).await.unwrap();
    let creds: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(creds, json!({"user": "alice", "has_password": true}));

    // The editor sends `__PWRD__` for a password it did not change.
    let flows = json!({"flows": [
        {"id": "100", "type": "tab", "label": "t"},
        {"id": "101", "type": "http request", "z": "100", "url": "http://127.0.0.1:9/", "wires": [],
         "credentials": {"user": "bob", "password": "__PWRD__"}}
    ]});
    assert_eq!(router.clone().oneshot(deploy(flows)).await.unwrap().status(), StatusCode::OK);
    let response = router.clone().oneshot(get_creds()).await.unwrap();
    let creds: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(creds, json!({"user": "bob", "has_password": true}));

    cancel.cancel();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn app_pages_are_served_and_leave_other_paths_to_the_nodes() {
    let dir = std::env::temp_dir().join(format!("pnex-flow-app-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::write(dir.join("app/index.html"), "the App").unwrap();
    let cfg = config::Config::builder().build().unwrap();
    let router = WebServer::new(&dir, CancellationToken::new(), &cfg).router();
    let mut answers = Vec::new();
    for path in ["/app/", "/app/nodes", "/app/editor?flow=a", "/app/other"] {
        let response = router.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        answers.push(response.status());
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(answers, [StatusCode::OK, StatusCode::OK, StatusCode::OK, StatusCode::NOT_FOUND]);
}

/// The router of a runtime that has started, with its flows in `dir` and the given `[web]` settings.
async fn runtime(dir: &std::path::Path, web: Value) -> axum::Router {
    use pnex_flow_core::runtime::{engine::Engine, registry::RegistryBuilder};

    std::fs::create_dir_all(dir).unwrap();
    let flows_path = dir.join("flows.json");
    std::fs::write(&flows_path, "[]").unwrap();
    let cfg = config::Config::try_from(&json!({
        "home_dir": dir.to_string_lossy(),
        "web": web,
        "runtime": {"context": {"default": "memory", "stores": {"memory": {"provider": "memory"}}}}
    }))
    .unwrap();
    let registry = RegistryBuilder::new().with_builtins().build().unwrap();
    let engine = Engine::with_json(&registry, json!([]), Some(cfg.clone())).unwrap();
    engine.start().await.unwrap();
    WebServer::new(concat!(env!("CARGO_MANIFEST_DIR"), "/public"), CancellationToken::new(), &cfg)
        .with_registry(registry)
        .await
        .with_flows_file_path(flows_path)
        .await
        .with_engine(std::sync::Arc::new(tokio::sync::RwLock::new(engine)), CancellationToken::new())
        .await
        .router()
}

fn deploy(kind: &str, flows: Value) -> Request<Body> {
    Request::post("/flows")
        .header("content-type", "application/json")
        .header("Node-RED-Deployment-Type", kind)
        .body(Body::from(flows.to_string()))
        .unwrap()
}

fn request_flows(user: &str) -> Value {
    json!([
        {"id": "100", "type": "tab", "label": "t"},
        {"id": "101", "type": "http request", "z": "100", "url": "http://127.0.0.1:9/", "wires": [],
         "credentials": {"user": user, "password": "secret"}}
    ])
}

async fn user_of(router: &axum::Router) -> Value {
    let request = Request::get("/credentials/http-request/101").body(Body::empty()).unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let creds: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    creds["user"].clone()
}

#[tokio::test]
async fn deploy_goes_on_when_the_client_disconnects() {
    let dir = std::env::temp_dir().join(format!("pnex-flow-disconnect-{}", std::process::id()));
    let router = runtime(&dir, json!({})).await;
    let mut request = Box::pin(router.oneshot(deploy("full", request_flows("alice"))));
    // The server drops the future of the request when the connection closes.
    assert!(futures_util::poll!(&mut request).is_pending());
    drop(request);
    let saved = || std::fs::read_to_string(dir.join("flows.json")).unwrap().contains("http request");
    for _ in 0..200 {
        if saved() && dir.join("flows_cred.json").exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(saved() && dir.join("flows_cred.json").exists(), "the deploy stopped with its client");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn deploy_keeps_a_backup_and_reload_reads_the_credentials() {
    let dir = std::env::temp_dir().join(format!("pnex-flow-reload-{}", std::process::id()));
    let router = runtime(&dir, json!({})).await;
    let send = |request: Request<Body>| router.clone().oneshot(request);
    assert_eq!(send(deploy("full", request_flows("alice"))).await.unwrap().status(), StatusCode::NO_CONTENT);
    let alice = std::fs::read(dir.join("flows_cred.json")).unwrap();
    let flows = std::fs::read(dir.join("flows.json")).unwrap();
    assert_eq!(send(deploy("full", request_flows("bob"))).await.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(dir.join(".flows_cred.json.backup")).unwrap(), alice);
    assert_eq!(std::fs::read(dir.join(".flows.json.backup")).unwrap(), flows);

    std::fs::write(dir.join("flows_cred.json"), alice).unwrap();
    assert_eq!(user_of(&router).await, "bob");
    assert_eq!(send(deploy("reload", json!(null))).await.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(user_of(&router).await, "alice");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn read_only_and_flow_file_pretty_apply_to_a_deploy() {
    let dir = std::env::temp_dir().join(format!("pnex-flow-readonly-{}", std::process::id()));
    let router = runtime(&dir, json!({"readOnly": true})).await;
    let response = router.clone().oneshot(deploy("full", request_flows("alice"))).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read_to_string(dir.join("flows.json")).unwrap(), "[]");
    assert!(!dir.join("flows_cred.json").exists());
    // The editor still gets the flows that run.
    let response = router.oneshot(Request::get("/flows").body(Body::empty()).unwrap()).await.unwrap();
    let flows: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(flows.as_array().unwrap().len(), 2);

    let router = runtime(&dir, json!({"flowFilePretty": false})).await;
    router.oneshot(deploy("full", request_flows("alice"))).await.unwrap();
    assert!(!std::fs::read_to_string(dir.join("flows.json")).unwrap().contains('\n'));
    let _ = std::fs::remove_dir_all(&dir);
}
