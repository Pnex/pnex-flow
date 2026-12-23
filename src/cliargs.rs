use clap::{Parser, Subcommand};

const LONG_ABOUT: &str = r#"
PNeX Flow Daemon Program

PNeX Flow is a Node-RED compatible back-end engine implemented in Rust.

Copyright (C) 2023-TODAY Li Wei and contributors. All rights reserved.

For more information, visit: https://github.com/Pnex/pnex-flow
"#;

#[derive(Parser, Debug, Clone)]
#[command(
    version = concat!(env!("PNEX_FLOW_VERSION"), " • #", env!("PNEX_FLOW_BUILD_GIT_HASH"), " • built at ", env!("PNEX_FLOW_BUILD_TIME")),
    about,
    author,
    long_about=LONG_ABOUT,
    color=clap::ColorChoice::Always
)]
pub struct CliArgs {
    /// Use verbose output, '0' means quiet, no output printed to stdout.
    #[arg(short, long, default_value_t = 2, global = true)]
    pub verbose: usize,

    /// Home directory of PNeX Flow, default is `~/.pnex-flow`
    #[arg(long, global = true)]
    pub home: Option<String>,

    /// Path of the log configuration file.
    #[arg(short, long, global = true)]
    pub log_path: Option<String>,

    /// Set the running environment in 'dev' or 'prod', default is `dev`
    #[arg(long, global = true)]
    pub env: Option<String>,

    /// Use specified user directory
    #[arg(short = 'u', long, global = true)]
    pub user_dir: Option<String>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Commands {
    /// Run the PNeX Flow workflow engine
    Run {
        /// Path of the 'flows.json' file.
        #[arg()]
        flows_path: Option<String>,

        /// Run without the admin API and the editor (upstream `httpAdminRoot: false`): the node routes
        /// (`httpNodeRoot`) and `httpStatic` are still served on `--bind`.
        #[arg(long, default_value_t = false)]
        headless: bool,

        /// Server bind address for web interface: the `bind` of `pnex-flow.toml`, else `127.0.0.1:1888`
        #[arg(long)]
        bind: Option<String>,

        /// Threads that run the flows: `runtime.threads` of `pnex-flow.toml`, else 1. With 1, the
        /// `function` nodes share this thread. With more, each `function` node has its own thread.
        #[arg(long)]
        threads: Option<std::num::NonZeroUsize>,

        /// Stop when the standard input closes, and use the user directory alone. The desktop application
        /// starts the engine so: it stops with it on each system, also when it is killed.
        #[arg(long, default_value_t = false)]
        stop_with_stdin: bool,
    },
    /// List all available node types
    List,
}

impl CliArgs {
    /// Merge CliArgs into config::Config, overriding config values with CLI values if set
    pub fn merge_into_config_builder(
        &self,
        builder: config::ConfigBuilder<config::builder::DefaultState>,
    ) -> Result<config::ConfigBuilder<config::builder::DefaultState>, config::ConfigError> {
        let mut builder = builder;
        // Handle all Run subcommand parameters together
        if let Some(Commands::Run { flows_path, bind, headless, threads, stop_with_stdin }) = &self.command {
            if let Some(fp) = flows_path {
                builder = builder.set_override("flows_path", fp.clone())?;
            }
            if let Some(bind) = bind {
                builder = builder.set_override("bind", bind.clone())?;
            }
            if let Some(threads) = threads {
                builder = builder.set_override("runtime.threads", threads.get() as u64)?;
            }
            builder = builder.set_override("headless", *headless)?;
            builder = builder.set_override("stop_with_stdin", *stop_with_stdin)?;
        }
        // verbose
        builder = builder.set_override("verbose", self.verbose as i64)?;
        // log_path
        if let Some(ref log_path) = self.log_path {
            builder = builder.set_override("log_path", log_path.clone())?;
        }
        // env
        if let Some(ref env) = self.env {
            builder = builder.set_override("env", env.clone())?;
        }
        // user_dir
        if let Some(ref user_dir) = self.user_dir {
            builder = builder.set_override("user_dir", user_dir.clone())?;
        }
        // home
        if let Some(ref home) = self.home {
            builder = builder.set_override("home", home.clone())?;
        }
        Ok(builder)
    }
}
