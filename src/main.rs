use std::process;
use std::sync::Arc;

// 3rd-party libs
use clap::Parser;

use pnex_flow_core::*;

include!(concat!(env!("OUT_DIR"), "/__use_node_plugins.rs"));

mod app;
mod cliargs;
mod config;
mod consts;
mod defaults;
mod env;
mod flows;
mod logging;
mod registry;
mod runner;

pub use cliargs::*;

#[cfg(all(feature = "mimalloc", target_os = "linux"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> Result<()> {
    // git runs this program as its `GIT_ASKPASS`: answer the prompt and exit.
    if let Some(code) = pnex_flow_core::runtime::storage::projects::auth::askpass_main() {
        process::exit(code);
    }
    let args = Arc::new(CliArgs::parse());
    if let Err(ref err) = runner::run_app(args) {
        // A wrong configuration fails before the log starts.
        if log::log_enabled!(log::Level::Error) {
            log::error!("Application error: {err}");
        } else {
            eprintln!("Application error: {err}");
        }
        process::exit(-1);
    }
    Ok(())
}
