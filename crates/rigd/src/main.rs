//! `rigd`: the rig daemon. The same binary runs on the workstation and on a
//! Mac build node (see docs/PRD.md » Architecture).

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use rig_core::service::log_path;
use rig_core::{Config, auth, config};
use rigd::ServerState;
use tokio::net::TcpListener;

mod service;
mod std_handles;

/// rig daemon: serves clients and drives Mac build nodes.
#[derive(Debug, Parser)]
#[command(name = "rigd", version)]
struct Args {
    /// Config file to use instead of ~/.rig/config.toml.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Run as the login service (`rig service install` sets this up): log to
    /// a file in the rig home, and while another rigd has the port, wait for
    /// it to stop.
    #[arg(long)]
    service: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Before anything is spawned: on Windows, children must not hold rigd's
    // own stdio open after it exits.
    std_handles::keep_out_of_children();
    let args = Args::parse();
    if !args.service {
        return run(&args).await;
    }
    let home = config::rig_home()?;
    let result = run(&args).await;
    if let Err(e) = &result {
        // Nobody sees a service's stderr. A bad config fails before the log
        // is set up; when it is already, this does nothing.
        rig_core::logging::init_to_file("info", &log_path(&home))?;
        tracing::error!("rigd stopped: {e:#}");
    }
    result
}

async fn run(args: &Args) -> anyhow::Result<()> {
    let config = match &args.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    }
    .context("loading config")?;
    let home = config::rig_home()?;
    if args.service {
        let log = log_path(&home);
        rig_core::logging::init_to_file(&config.log.level, &log)
            .with_context(|| format!("cannot open {}", log.display()))?;
    } else {
        rig_core::logging::init(&config.log.level);
    }

    let tokens = auth::ensure_local_token(&home).context("preparing tokens")?;

    let bind: IpAddr =
        config.daemon.bind.parse().with_context(|| {
            format!("daemon.bind `{}` is not an IP address", config.daemon.bind)
        })?;
    if !bind.is_loopback() {
        tracing::warn!(%bind, "listening beyond this machine without TLS; TLS arrives in M4");
    }
    let addr = SocketAddr::new(bind, config.daemon.port);
    let listener = if args.service {
        service::listen_when_free(addr, service::POLL).await
    } else {
        TcpListener::bind(addr).await
    }
    .map_err(|e| {
        let hint = if e.kind() == std::io::ErrorKind::AddrInUse {
            "; is rigd already running? See `rig status` and `rig service status`"
        } else {
            ""
        };
        anyhow::Error::new(e).context(format!("cannot listen on {addr}{hint}"))
    })?;
    let local = listener.local_addr()?;
    let shutdown = shutdown_signal(service::terminated());

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        protocol = rig_proto::PROTOCOL_VERSION,
        addr = %local,
        "rigd listening"
    );
    if rigd::env::started_from_claude_tool_shell() {
        tracing::warn!(
            "rigd was started from a Claude Code tool shell; agents will not get its \
             session markers or non-interactive defaults (NO_COLOR, GIT_EDITOR, ...). \
             Start rigd from a normal terminal to pass your own settings unchanged"
        );
    }
    let ui_dir = config.daemon.ui_dir.clone().or_else(rigd::ui::default_dir);
    match &ui_dir {
        Some(dir) => tracing::info!(dir = %dir.display(), "serving the web UI"),
        None if rigd::ui::built_in() => tracing::info!("serving the built-in web UI"),
        None => tracing::info!("web UI not built; / shows how to build it"),
    }
    let discovery = if config.node.discovery {
        rigd::discovery::Discovery::start()
    } else {
        rigd::discovery::Discovery::off()
    };
    let state = ServerState::new(tokens, home)
        .context("loading rigd's state")?
        .with_ui_dir(ui_dir)
        .with_loopback_only(bind.is_loopback())
        .with_local_addr(local)
        .with_node_config(config.node.clone())
        .with_hub(config.hub.clone())
        .context("loading the hub")?
        .with_discovery(discovery);
    let state = Arc::new(state);
    if let Err(e) = state.start().await {
        tracing::error!("cannot open rigd's other listeners: {}", e.message);
    }
    rigd::serve(listener, Arc::clone(&state), shutdown).await?;
    state.shut_down().await;
    tracing::info!("rigd stopped");
    Ok(())
}

async fn shutdown_signal(terminated: impl Future<Output = ()>) {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!("cannot listen for Ctrl-C: {e}");
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = ctrl_c => {}
        () = terminated => {}
    }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Args::command().debug_assert();
    }
}
