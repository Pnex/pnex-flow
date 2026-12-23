use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::serve;
use axum::{Extension, Router};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::registry::RegistryHandle;

use crate::api::create_all_routes;
use crate::handlers::theme::Theme;
use crate::handlers::{FlowEngineRestartCallback, WebState};
use crate::red_settings::RedSettings;
use pnex_flow_core::web::basic_auth::BasicAuth;

pub struct WebServer {
    pub static_dir: PathBuf,
    pub state: Arc<WebState>,
    /// The `httpStatic` routers, served after the admin routes.
    statics: Vec<Router>,
    /// The TLS configuration of `https`.
    tls: Option<Arc<rustls::ServerConfig>>,
    /// The node routes under `httpNodeRoot` (upstream `RED.httpNode`): none when it is `false`.
    node_app: Option<pnex_flow_core::runtime::http_node::HttpNodeApp>,
    /// `false` without the admin API and the editor (`run --headless`).
    admin: bool,
}

/// The TLS configuration of the `https` setting: `key` and `cert` hold PEM text, as the files that
/// upstream `settings.js` reads. Other options of the Node.js `https` server are refused.
fn tls_config(settings: &RedSettings) -> pnex_flow_core::Result<Option<Arc<rustls::ServerConfig>>> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let not_supported = |m: String| pnex_flow_core::PnexFlowError::NotSupported(m);
    let https = match settings.get("https") {
        None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)) => return Ok(None),
        Some(serde_json::Value::Object(https)) => https,
        Some(_) => return Err(not_supported("`web.https` must be a table with `key` and `cert`".to_owned()).into()),
    };
    if let Some(key) = https.keys().find(|k| !matches!(k.as_str(), "key" | "cert")) {
        return Err(not_supported(format!("`web.https.{key}`: only `key` and `cert` (PEM text) are supported")).into());
    }
    let pem = |name: &str| {
        https.get(name).and_then(serde_json::Value::as_str).ok_or_else(|| {
            anyhow::Error::from(pnex_flow_core::PnexFlowError::Configuration)
                .context(format!("`web.https.{name}` must hold PEM text"))
        })
    };
    let certs = CertificateDer::pem_slice_iter(pem("cert")?.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!("`web.https.cert`: {e}"))?;
    let key = PrivateKeyDer::from_pem_slice(pem("key")?.as_bytes())
        .map_err(|e| anyhow::anyhow!("`web.https.key` (an encrypted key is not supported): {e}"))?;
    let mut config =
        rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    if settings.get("httpsRefreshInterval").is_some() {
        // As upstream: the refresh needs `https` to be a function.
        log::warn!("`httpsRefreshInterval` needs `https` to be a function: the certificate is not refreshed");
    }
    Ok(Some(Arc::new(config)))
}

/// A listener that completes the TLS handshake of each connection, in its own task.
struct TlsListener {
    connections: tokio::sync::mpsc::Receiver<(tokio_rustls::server::TlsStream<tokio::net::TcpStream>, SocketAddr)>,
    addr: SocketAddr,
}

impl TlsListener {
    fn new(listener: TcpListener, config: Arc<rustls::ServerConfig>) -> std::io::Result<Self> {
        let addr = listener.local_addr()?;
        let acceptor = tokio_rustls::TlsAcceptor::from(config);
        let (tx, connections) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            while !tx.is_closed() {
                let (stream, peer) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        log::error!("Web server accept error: {e}");
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let (acceptor, tx) = (acceptor.clone(), tx.clone());
                tokio::spawn(async move {
                    match tokio::time::timeout(std::time::Duration::from_secs(10), acceptor.accept(stream)).await {
                        Ok(Ok(tls)) => {
                            let _ = tx.send((tls, peer)).await;
                        }
                        _ => log::debug!("TLS handshake failed with {peer}"),
                    }
                });
            }
        });
        Ok(Self { connections, addr })
    }
}

/// The peer address of a TLS connection (`ConnectInfo` of the node routes).
#[derive(Clone, Copy, Debug)]
struct TlsPeer(SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>> for TlsPeer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        TlsPeer(*stream.remote_addr())
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.connections.recv().await {
            Some(connection) => connection,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        Ok(self.addr)
    }
}

/// The local runtime settings: the `[web]` table, with the Node-RED names of the settings that
/// the configuration keeps elsewhere (`userDir`, `flowFile`, `uiHost`, `uiPort`, `contextStorage`).
fn local_settings(settings: &RedSettings, cfg: &config::Config) -> RedSettings {
    use serde_json::{Value, json};
    let mut local = settings.0.as_object().cloned().unwrap_or_default();
    let mut add = |key: &str, value: Option<Value>| {
        if let Some(value) = value
            && !local.contains_key(key)
        {
            local.insert(key.to_owned(), value);
        }
    };
    add("userDir", cfg.get_string("home_dir").ok().map(Value::from));
    // The name of the flows file in the user directory, else its full path.
    let home = cfg.get_string("home_dir").ok();
    add(
        "flowFile",
        cfg.get_string("flows_path").ok().and_then(|p| {
            let path = std::path::Path::new(&p);
            if home.as_deref().is_some_and(|h| path.parent() == Some(std::path::Path::new(h))) {
                path.file_name().map(|n| Value::from(n.to_string_lossy().into_owned()))
            } else {
                Some(Value::from(p.clone()))
            }
        }),
    );
    let bind = cfg.get_string("bind").ok().and_then(|b| b.parse::<SocketAddr>().ok());
    add(
        "uiHost",
        bind.map(|b| Value::from(b.ip().to_string())).or(cfg.get_string("ui-host.host").ok().map(Value::from)),
    );
    add("uiPort", bind.map(|b| Value::from(b.port())).or(cfg.get_int("ui-host.port").ok().map(Value::from)));
    if let Ok(Value::Object(stores)) = cfg.get::<Value>("runtime.context.stores") {
        let storage: serde_json::Map<String, Value> = stores
            .iter()
            .map(|(name, store)| {
                (name.clone(), json!({"module": store.get("provider").cloned().unwrap_or(Value::Null)}))
            })
            .collect();
        add("contextStorage", Some(Value::Object(storage)));
    }
    RedSettings(Value::Object(local))
}

impl WebServer {
    pub fn new(static_dir: impl Into<PathBuf>, cancel_token: CancellationToken, cfg: &config::Config) -> Self {
        Self::try_new(static_dir, cancel_token, cfg).expect("invalid `[web]` settings")
    }

    /// The server of the admin API and the editor. Fails when the `[web]` table is not valid.
    pub fn try_new(
        static_dir: impl Into<PathBuf>,
        cancel_token: CancellationToken,
        cfg: &config::Config,
    ) -> pnex_flow_core::Result<Self> {
        let settings = RedSettings::from_config(cfg)?;
        let user_dir = cfg.get_string("home_dir").ok().map(PathBuf::from);
        if settings.editor_theme().pointer("/multiplayer/enabled").and_then(serde_json::Value::as_bool) == Some(true) {
            return Err(pnex_flow_core::PnexFlowError::NotSupported(
                "`web.editorTheme.multiplayer`: PNeX Flow does not share the sessions of the editors".to_owned(),
            )
            .into());
        }
        let auth = crate::auth::AdminAuth::from_settings(&settings, user_dir.clone())?.map(Arc::new);
        // The basic authentication settings, checked here so a bad one stops the start.
        for (key, fallback) in [("httpNodeAuth", Some("httpAuth")), ("httpAdminAuth", Some("httpAuth"))] {
            BasicAuth::from_settings(&settings.0, key, fallback)?;
        }
        let statics = crate::api::static_routes(&settings)?;
        let tls = tls_config(&settings)?;
        let node_app = pnex_flow_core::runtime::http_node::HttpNodeApp::from_settings(&settings.0)?;
        let comms = crate::handlers::CommsManager::new();
        let (runtime_settings, telemetry) =
            crate::handlers::web_state::runtime_settings(&local_settings(&settings, cfg), user_dir.as_deref(), &comms);
        let storage = match &user_dir {
            Some(_) => {
                let name = match settings.0.get("storageModule") {
                    None => None,
                    Some(serde_json::Value::String(name)) => Some(name.as_str()),
                    Some(_) => {
                        return Err(pnex_flow_core::PnexFlowError::NotSupported(
                            "`web.storageModule` as a module object needs Node.js".into(),
                        )
                        .into());
                    }
                };
                let module = pnex_flow_core::runtime::storage::Storage::select(name, runtime_settings.clone())?;
                Some(Arc::new(pnex_flow_core::runtime::storage::Storage::init(module)?))
            }
            None => None,
        };
        let web_state = Arc::new(WebState {
            theme: Theme::new(&settings),
            settings,
            user_dir,
            registry: tokio::sync::RwLock::new(None),
            comms,
            flows_file_path: tokio::sync::RwLock::new(None),
            deploy_lock: Default::default(),
            restart_callback: tokio::sync::RwLock::new(None),
            engine: tokio::sync::RwLock::new(None),
            cancel_token: tokio::sync::RwLock::new(Some(cancel_token.clone())),
            static_dir: static_dir.into(),
            web_handlers: pnex_flow_core::web::WebHandlerRegistry::new(),
            auth,
            runtime_settings,
            telemetry,
            storage,
        });
        if let Some(projects) = web_state.projects() {
            projects.set_runtime(crate::handlers::projects::WebProjectsRuntime::new(&web_state));
        }

        Ok(Self { static_dir: web_state.static_dir.clone(), state: web_state, statics, tls, node_app, admin: true })
    }

    /// A server without the admin API and the editor, as upstream with `httpAdminRoot: false`: the
    /// node routes and the `httpStatic` files only.
    pub fn headless(mut self) -> Self {
        self.admin = false;
        self
    }

    /// Whether the server has something to serve: upstream starts no server when the admin API,
    /// the node routes and `httpStatic` are all off.
    pub fn has_routes(&self) -> bool {
        (self.admin && self.state.settings.admin_root().is_some())
            || self.node_app.is_some()
            || !self.statics.is_empty()
    }

    pub async fn with_registry(self, registry: RegistryHandle) -> Self {
        {
            let mut reg = self.state.registry.write().await;
            *reg = Some(registry);
        }
        self
    }

    pub async fn with_flows_file_path(self, path: PathBuf) -> Self {
        {
            let mut f = self.state.flows_file_path.write().await;
            *f = Some(path);
        }
        self
    }

    pub async fn with_restart_callback(self, callback: FlowEngineRestartCallback) -> Self {
        {
            let mut cb = self.state.restart_callback.write().await;
            *cb = Some(callback);
        }
        self
    }

    pub async fn with_engine(
        self,
        engine: std::sync::Arc<tokio::sync::RwLock<pnex_flow_core::runtime::engine::Engine>>,
        cancel_token: CancellationToken,
    ) -> Self {
        // Get the internal reference of Engine
        let engine_guard = engine.read().await;
        let engine_inner = engine_guard.clone();
        drop(engine_guard); // Release read lock

        {
            let mut eng = self.state.engine.write().await;
            *eng = Some(std::sync::Arc::new(engine_inner));
        }

        // With Projects, the credentials that the runtime changes go to the active project.
        if let Some(storage) = self.state.storage.clone().filter(|s| s.projects().is_some())
            && let Some(engine) = self.state.engine.read().await.as_ref()
        {
            engine.set_credentials_writer(move |credentials| Ok(storage.save_credentials(credentials)?));
        }

        // Start event listeners and debug listeners
        self.state.start_event_listeners(cancel_token).await;

        // With Projects, the flows come from the storage: the active project, else the flows file
        // (read once, so the storage knows whether it exists).
        if let Some(projects) = self.state.projects() {
            if projects.active_project_name().is_some() {
                // Before the engine starts, else the flows of the flows file run first.
                let running = engine.read().await.is_running();
                if let Err(e) = self.state.reload_flows_from_storage(false, running).await {
                    log::warn!("{e}");
                }
            } else if let Some(storage) = self.state.storage.clone() {
                let _ = tokio::task::spawn_blocking(move || storage.get_flows()).await;
            }
        }

        self
    }

    pub fn router(&self) -> Router {
        // The admin API and the editor under `httpAdminRoot` (none when it is `false`), then the
        // node routes under `httpNodeRoot`, then the `httpStatic` files, as `red.js` mounts them.
        let admin = if self.admin { create_all_routes(&self.state) } else { Router::new() };
        let admin = admin.layer(Extension(self.state.clone())).layer(Extension(
            self.state.clone() as Arc<dyn pnex_flow_core::web::web_state_trait::WebStateCore + Send + Sync>
        ));
        let router = if self.statics.is_empty() && self.node_app.is_none() {
            admin
        } else {
            crate::api::mount_all(admin, self.node_app.clone(), self.statics.clone(), self.state.clone())
        };
        if self.tls.is_some() {
            // Upstream `req.secure` and `req.ip` of the node routes.
            return router.layer(axum::middleware::from_fn(
                |mut request: axum::extract::Request, next: axum::middleware::Next| async move {
                    request.extensions_mut().insert(pnex_flow_core::runtime::http_node::SecureConnection);
                    if let Some(peer) = request.extensions().get::<axum::extract::ConnectInfo<TlsPeer>>().map(|c| c.0.0)
                    {
                        request.extensions_mut().insert(axum::extract::ConnectInfo(peer));
                    }
                    next.run(request).await
                },
            ));
        }
        router
    }

    /// Start the web server and return a JoinHandle
    pub async fn spawn(
        self,
        addr: std::net::SocketAddr,
        cancel_token: CancellationToken,
    ) -> pnex_flow_core::Result<tokio::task::JoinHandle<()>> {
        let router = self.router();
        let listener = TcpListener::bind(&addr).await?;
        if let Some(tls) = self.tls.clone() {
            let listener = TlsListener::new(listener, tls)?;
            let router = router.into_make_service_with_connect_info::<TlsPeer>();
            return Ok(tokio::spawn(async move {
                tokio::select! {
                    result = serve(listener, router) => {
                        if let Err(e) = result {
                            log::error!("Web server error: {e}");
                        }
                    }
                    _ = cancel_token.cancelled() => log::info!("Web server shutting down gracefully..."),
                }
            }));
        }
        let router = router.into_make_service_with_connect_info::<SocketAddr>();
        Ok(tokio::spawn(async move {
            let server = serve(listener, router);
            tokio::select! {
                result = server => {
                    if let Err(e) = result {
                        log::error!("Web server error: {e}");
                    }
                }
                _ = cancel_token.cancelled() => {
                    log::info!("Web server shutting down gracefully...");
                }
            }
        }))
    }
}
