// REMOVED: clone_for_update. All mutation must use interior mutability (Mutex/RwLock) on fields.
use axum::Router;
use pnex_flow_core::runtime::paths;

use crate::handlers::CommsManager;
use crate::handlers::theme::Theme;
use crate::red_settings::RedSettings;
use pnex_flow_core::runtime::engine::Engine;
use pnex_flow_core::runtime::engine_events::EngineEvent;
use pnex_flow_core::runtime::registry::RegistryHandle;
use pnex_flow_core::runtime::settings::{LocalSettingsStorage, Settings};
use pnex_flow_core::runtime::storage::Storage;
use pnex_flow_core::runtime::telemetry::Telemetry;
use pnex_flow_core::web::WebHandlerRegistry;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

// --- WebStateCore trait implementation ---
use pnex_flow_core::web::web_state_trait::WebStateCore;

/// Callback type for restarting the flow engine
pub type FlowEngineRestartCallback = Arc<dyn Fn(PathBuf) -> tokio::task::JoinHandle<()> + Send + Sync>;

/// Application state for storing system configuration
///
/// Always use `Arc<WebState>` for sharing between handlers and layers.
pub struct WebState {
    /// The Node-RED settings of the admin API (the `[web]` table).
    pub settings: RedSettings,
    /// The editor theme, resolved from `editorTheme`.
    pub theme: Theme,
    /// The user directory (upstream `userDir`): library, user settings, node states.
    pub user_dir: Option<PathBuf>,
    pub registry: RwLock<Option<RegistryHandle>>, // Node registry
    pub comms: CommsManager,                      // WebSocket communication manager
    pub flows_file_path: RwLock<Option<PathBuf>>, // Path to the flows.json file
    /// One deploy at a time (upstream `api/flows.js` mutex).
    pub deploy_lock: Arc<tokio::sync::Mutex<()>>,
    pub restart_callback: RwLock<Option<FlowEngineRestartCallback>>, // Callback to restart the engine
    pub engine: RwLock<Option<Arc<Engine>>>,                         // Engine instance for direct integration
    pub cancel_token: RwLock<Option<CancellationToken>>,             // Cancellation token for graceful shutdown
    pub static_dir: PathBuf,                                         // Static files directory
    pub web_handlers: WebHandlerRegistry,                            // Dynamic/static web handler registry
    /// The `adminAuth` setting, if set.
    pub auth: Option<Arc<crate::auth::AdminAuth>>,
    /// The runtime settings (upstream `runtime.settings`): the `[web]` table as local settings,
    /// the `.config.*.json` files of the user directory as global settings.
    pub runtime_settings: Arc<Settings>,
    /// The update check (upstream `runtime.telemetry`).
    pub telemetry: Arc<Telemetry>,
    /// The storage of the user directory (upstream `runtime.storage`), with the Projects feature.
    pub storage: Option<Arc<Storage>>,
}

/// Implement WebStateCore trait for WebState
impl WebStateCore for WebState {
    fn engine(&self) -> &RwLock<Option<Arc<Engine>>> {
        &self.engine
    }
    fn registry(&self) -> &RwLock<Option<RegistryHandle>> {
        &self.registry
    }
    fn static_dir(&self) -> &PathBuf {
        &self.static_dir
    }
    fn web_handlers(&self) -> &WebHandlerRegistry {
        &self.web_handlers
    }
    fn flows_file_path(&self) -> &RwLock<Option<PathBuf>> {
        &self.flows_file_path
    }
    fn cancel_token(&self) -> &RwLock<Option<CancellationToken>> {
        &self.cancel_token
    }
}

impl WebState {
    /// Construct a new WebState wrapped in Arc for use everywhere.
    pub fn new() -> Arc<Self> {
        let comms = CommsManager::new();
        let (runtime_settings, telemetry) = runtime_settings(&RedSettings::default(), None, &comms);
        Arc::new(Self {
            settings: RedSettings::default(),
            theme: Theme::new(&RedSettings::default()),
            user_dir: None,
            registry: RwLock::new(None), // No registry by default, needs to be set later
            comms,
            flows_file_path: RwLock::new(None), // No flows file path by default
            deploy_lock: Default::default(),
            restart_callback: RwLock::new(None),     // No restart callback by default
            engine: RwLock::new(None),               // No engine by default
            cancel_token: RwLock::new(None),         // No cancellation token by default
            static_dir: Self::default_static_dir(),  // Set static_dir using helper
            web_handlers: WebHandlerRegistry::new(), // Initialize web handler registry
            auth: None,
            runtime_settings,
            telemetry,
            storage: None,
        })
    }
}

/// The runtime settings and the update check of a server (upstream `runtime.start`): the
/// settings load the global settings of the user directory, and get an `instanceId` once.
pub fn runtime_settings(
    settings: &RedSettings,
    user_dir: Option<&std::path::Path>,
    comms: &CommsManager,
) -> (Arc<Settings>, Arc<Telemetry>) {
    let runtime_settings = Arc::new(Settings::new(settings.0.as_object().cloned().unwrap_or_default()));
    runtime_settings.register_builtin_node_settings();
    if let Some(dir) = user_dir {
        if let Err(e) = runtime_settings.load(Arc::new(LocalSettingsStorage::new(dir))) {
            log::error!("{e}");
        } else if matches!(runtime_settings.get("instanceId"), Ok(None)) {
            let id: [u8; 8] = rand::random();
            let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
            if let Err(e) = runtime_settings.set("instanceId", id.into()) {
                log::error!("{e}");
            }
        }
    }
    let comms = comms.clone();
    let handle = tokio::runtime::Handle::try_current().ok();
    let telemetry = Telemetry::new(runtime_settings.clone(), env!("NODE_RED_VERSION"))
        .with_update(move |payload| {
            let comms = comms.clone();
            if let Some(handle) = &handle {
                handle.spawn(async move { comms.publish("notification/update-available", &payload, true).await });
            }
        })
        .init();
    (runtime_settings, Arc::new(telemetry))
}

impl WebState {
    /// Helper to determine the default static directory path
    fn default_static_dir() -> PathBuf {
        paths::ui_static_dir()
    }
}

impl WebState {
    /// Register all web_handlers routes into the given axum Router and return the new Router.
    /// Passes a reference to self (as WebStateCore) to each handler's router registration if supported.
    pub fn register_web_routes(&self, mut router: Router) -> Router {
        for desc in self.web_handlers.routes_handle().lock().unwrap().iter() {
            log::info!("Registering dynamic route: {}", desc.path);
            router = router.route(&desc.path, desc.router.clone());
        }
        router
    }
}

impl WebState {
    /// Start event listeners and debug message handling
    pub async fn start_event_listeners(&self, cancel_token: tokio_util::sync::CancellationToken) {
        let engine_guard = self.engine.read().await;
        if let Some(engine) = engine_guard.as_ref() {
            // Start debug message listener
            let debug_rx = engine.debug_channel().subscribe();
            self.comms.start_debug_listener(debug_rx, cancel_token.clone()).await;

            // Start status message listener
            let status_rx = engine.status_channel().subscribe();
            self.comms.start_status_listener(status_rx, cancel_token.clone()).await;

            // Start Engine event listener
            let mut event_rx = engine.subscribe_events();
            let comms = self.comms.clone();
            let event_cancel_token = cancel_token.clone();

            // Upstream `comms.js` forwards each `runtime-event` as `notification/<id>`. The other
            // engine events are internal: Node-RED sends nothing for them.
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        result = event_rx.recv() => match result {
                            Ok(EngineEvent::Custom { event_type, data }) if event_type == "runtime-state" => {
                                comms.publish("notification/runtime-state", &data, true).await;
                            }
                            Ok(event) => log::debug!("Received engine event: {event:?}"),
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(_) => break,
                        },
                        _ = event_cancel_token.cancelled() => break,
                    }
                }
            });
        }
    }

    /// The Projects feature of the storage, when it is enabled.
    pub fn projects(&self) -> Option<&pnex_flow_core::runtime::storage::projects::Projects> {
        self.storage.as_ref().and_then(|s| s.projects())
    }

    /// Upstream `reloadActiveProject`: stop the flows, clear the context when asked, then load and
    /// start the flows of the storage (the active project). With `start` false, the stopped engine only
    /// gets them.
    pub async fn reload_flows_from_storage(&self, clear_context: bool, start: bool) -> pnex_flow_core::Result<()> {
        let Some(storage) = self.storage.clone() else { return Ok(()) };
        let engine = self.engine.read().await.clone();
        let registry = self.registry.read().await.clone();
        let (Some(engine), Some(registry)) = (engine, registry) else { return Ok(()) };
        if let Some(path) = storage.projects().map(|p| p.flows_path()) {
            *self.flows_file_path.write().await = Some(path);
        }
        if clear_context {
            engine
                .deploy_flows(
                    serde_json::json!([]),
                    &registry,
                    None,
                    pnex_flow_core::runtime::engine::DeploymentType::Full,
                )
                .await?;
            engine.get_context_manager().clear().await?;
        }
        let comms = self.comms.clone();
        let handle = tokio::runtime::Handle::current();
        let emit = move |id: &str, payload: Option<serde_json::Value>, retain: bool| {
            let comms = comms.clone();
            let topic = format!("notification/{id}");
            let payload = payload.unwrap_or_else(|| serde_json::json!({}));
            handle.spawn(async move { comms.publish(&topic, &payload, retain).await });
        };
        pnex_flow_core::runtime::storage::load_flows(&engine, storage, &registry, start, &emit).await
    }

    /// Deploy flows with the engine (upstream `flows.setFlows`).
    pub async fn deploy_flows(
        &self,
        flows: serde_json::Value,
        deployment_type: pnex_flow_core::runtime::engine::DeploymentType,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let engine_guard = self.engine.read().await;
        let registry_guard = self.registry.read().await;
        if let (Some(engine), Some(registry)) = (engine_guard.as_ref(), registry_guard.as_ref()) {
            engine.deploy_flows(flows, registry, None, deployment_type).await?;
            Ok(())
        } else {
            Err("Engine or registry not available".into())
        }
    }
}
