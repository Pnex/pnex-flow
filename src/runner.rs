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

/// The time that the flows have to stop after the standard input closed.
const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Holds the user directory until the file drops. `alone` refuses each other process: the desktop
/// application and a command line instance must not write the same flows. Two command line instances
/// can share a directory, as before.
fn use_user_dir(dir: &str, alone: bool) -> pnex_flow_core::Result<Option<std::fs::File>> {
    use std::fs::TryLockError;
    let path = std::path::Path::new(dir).join(".pnex-flow.lock");
    // Windows does not lock a file that is open for append only.
    let file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(&path);
    let lock = file.map_err(TryLockError::Error).and_then(|file| {
        if alone { file.try_lock() } else { file.try_lock_shared() }?;
        Ok(file)
    });
    match lock {
        Ok(file) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => {
            Err(anyhow::anyhow!("Another PNeX Flow uses the user directory `{dir}`. Stop it first."))
        }
        // A directory that is read-only, or a file system without locks.
        Err(TryLockError::Error(e)) if !alone => {
            log::debug!("No lock on `{}`: {e}", path.display());
            Ok(None)
        }
        Err(TryLockError::Error(e)) => Err(anyhow::anyhow!("Cannot lock `{}`: {e}", path.display())),
    }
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
    let stop_with_stdin = env.config.get_bool("stop_with_stdin").unwrap_or(false);
    let _user_dir = use_user_dir(&env.config.get_string("home_dir")?, stop_with_stdin)?;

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

    if stop_with_stdin {
        let stdin_token = cancel.clone();
        // Not a tokio task: a `function` node with an endless loop can hold all its threads.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            log::info!("Standard input closed, cancelling tasks...");
            stdin_token.cancel();
            std::thread::sleep(STOP_TIMEOUT);
            log::error!("The flows did not stop in {} s", STOP_TIMEOUT.as_secs());
            std::process::exit(1);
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

#[cfg(test)]
mod tests {
    use super::use_user_dir;

    #[test]
    fn the_desktop_application_uses_its_directory_alone() {
        let dir = std::env::temp_dir().join(format!("pnex-flow-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_str().unwrap();
        let (one, two) = (use_user_dir(path, false).unwrap(), use_user_dir(path, false).unwrap());
        assert!(one.is_some() && two.is_some());
        assert!(use_user_dir(path, true).is_err());
        drop((one, two));
        let desktop = use_user_dir(path, true).unwrap();
        assert!(use_user_dir(path, false).is_err());
        assert!(use_user_dir(path, true).is_err());
        drop(desktop);
        assert!(use_user_dir(path, false).unwrap().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
