use std::path::PathBuf;
use std::sync::Arc;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::paths;
use pnex_flow_web::server::WebServer;

use crate::app::App;
use crate::cliargs::{CliArgs, Commands};
use crate::config::load_config;
use crate::consts;
use crate::env::PnexFlowEnv;
use crate::logging;
use crate::registry::list_available_nodes;

pub fn run_app(cli_args: Arc<CliArgs>) -> pnex_flow_core::Result<()> {
    if let Some(Commands::List) = &cli_args.command {
        return tokio_runtime(1)?.block_on(list_available_nodes());
    }

    if cli_args.verbose > 0 {
        eprintln!("PNeX Flow v{} - #{}\n", consts::APP_VERSION, consts::GIT_HASH);
        eprintln!("Loading configuration...");
    }

    let cfg = load_config(&cli_args)?;
    let threads = runtime_threads(&cfg)?;
    tokio_runtime(threads)?.block_on(run_app_internal(cli_args, cfg))
}

/// `runtime.threads`: one thread by default, because the wake-ups between threads cost more CPU than
/// the work of most nodes (`docs/architecture/performance.md`).
fn runtime_threads(cfg: &config::Config) -> pnex_flow_core::Result<usize> {
    match cfg.get::<std::num::NonZeroUsize>("runtime.threads") {
        Ok(threads) => Ok(threads.get()),
        Err(config::ConfigError::NotFound(_)) => Ok(1),
        Err(e) => Err(anyhow::anyhow!("`runtime.threads` must be a number greater than zero: {e}")),
    }
}

/// Always the multi-thread flavour, also with one worker: the context stores need `block_in_place`.
fn tokio_runtime(threads: usize) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build()
}

async fn run_app_internal(cli_args: Arc<CliArgs>, cfg: config::Config) -> pnex_flow_core::Result<()> {
    logging::log_init(&cfg);
    if cfg.get_int("verbose").unwrap_or(2) > 0 {
        eprintln!("Logging sub-system initialized.\n");
    }

    log::info!("PNeX Flow Version={}-#{}", consts::APP_VERSION, consts::GIT_HASH);
    log::info!("==========================================================\n");

    // Prepare the runtime environment (ensure flows file exists, etc.)
    let env = Arc::new(PnexFlowEnv::new(cfg));
    env.prepare()?;

    // Create cancellation token for graceful shutdown
    let cancel = CancellationToken::new();

    let ctrl_c_token = cancel.clone();
    tokio::task::spawn(async move {
        tokio::signal::ctrl_c().await.expect("Failed to install CTRL+C signal handler");
        log::info!("CTRL+C pressed, cancelling tasks...");
        ctrl_c_token.cancel();
    });
    // Upstream `red.js` stops the runtime on SIGTERM too: the flows stop and the context stores
    // are closed (and flushed).
    #[cfg(unix)]
    {
        let term_token = cancel.clone();
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::task::spawn(async move {
            term.recv().await;
            log::info!("SIGTERM received, cancelling tasks...");
            term_token.cancel();
        });
    }

    log::info!("Starting PNeX Flow run-time engine...");
    log::info!("Press CTRL+C to terminate.");

    // Create the App first to get flows data
    let app = Arc::new(App::new(cli_args.clone(), env, None).await?);

    let headless = app.env().config.get_bool("headless").unwrap_or(false);
    use tokio::try_join;
    let handle = start_web_server(app.clone(), &app.env().config, headless, cancel.clone()).await?;
    if let Some(handle) = handle {
        let app_fut = app.run(cancel.child_token());
        let web_fut = async {
            handle.await.map_err(|e| anyhow::anyhow!("Web server task failed: {e}"))?;
            Ok(())
        };
        try_join!(app_fut, web_fut)?;
    } else {
        app.run(cancel.child_token()).await?;
    }

    // Wait for the cancel token
    tokio::time::timeout(tokio::time::Duration::from_secs(10), cancel.cancelled()).await?;
    log::info!("Bye!");

    Ok(())
}

/// Start the web server with the given configuration. With `headless`, the server has no admin API
/// and no editor, and there is no server when it has nothing to serve (`httpNodeRoot: false`
/// without `httpStatic`).
async fn start_web_server(
    app: Arc<App>,
    cfg: &config::Config,
    headless: bool,
    cancel: CancellationToken,
) -> pnex_flow_core::Result<Option<JoinHandle<()>>> {
    // Determine static directory at runtime
    let static_dir = paths::ui_static_dir();
    log::info!("Using static directory: {}", static_dir.display());

    let flows_path = cfg.get_string("flows_path").expect("Config must provide flows_path after normalization");
    let flows_path = PathBuf::from(flows_path);

    // Create restart callback
    let app_clone = app.clone();
    let restart_callback = Arc::new(move |_flows_path: PathBuf| {
        let app = app_clone.clone();
        tokio::spawn(async move {
            if let Err(e) = app.restart_engine().await {
                log::error!("Failed to restart flow engine: {e}");
            } else {
                log::info!("Flow engine restarted successfully");
            }
        })
    });

    let mut web_server = WebServer::try_new(static_dir, cancel.clone(), cfg)?;
    if headless {
        web_server = web_server.headless();
    }
    if !web_server.has_routes() {
        return Ok(None);
    }
    let web_server = web_server
        .with_registry(app.registry().clone())
        .await
        .with_flows_file_path(flows_path)
        .await
        .with_restart_callback(restart_callback)
        .await
        .with_engine(app.engine().clone(), cancel.clone())
        .await;

    let bind_addr = if let Ok(addr) = cfg.get_string("bind") {
        addr
    } else if let Ok(host) = cfg.get_string("ui-host.host") {
        let port = cfg.get_int("ui-host.port").unwrap_or(1888) as u16;
        format!("{host}:{port}")
    } else {
        "127.0.0.1:1888".to_string()
    };

    let addr: std::net::SocketAddr =
        bind_addr.parse().map_err(|_| anyhow::anyhow!("Invalid bind address: {}", bind_addr))?;

    log::info!("Starting web server at http://{addr}");
    web_server.spawn(addr, cancel.clone()).await.map(Some)
}
