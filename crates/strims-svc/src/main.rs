// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `strims-svc`: runs a profile's node, serves the UI's frontend RPC over
//! WebSocket and, if asked, HLS over HTTP, with TLS if given a
//! certificate, until interrupted. See
//! [`args::USAGE`]. Its subcommands call that API and manage a store's
//! profiles from the command line ([`cli::USAGE`]). Its allocator counts
//! the heap for the metrics service's snapshots ([`memory`]).

mod args;
mod memory;

use std::process::ExitCode;

use strims_svc::{Service, Svc, cli};
use tokio::task::LocalSet;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    let mut config = match args::parse(std::env::args().skip(1)) {
        Ok(args::Command::Run(config)) => *config,
        Ok(args::Command::Help) => {
            println!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(args::Command::Cli(command)) => {
            // stdout carries the command's output
            tracing_subscriber::fmt()
                .with_writer(std::io::stderr)
                .with_env_filter(
                    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
                )
                .init();
            return cli::run(command);
        }
        Err(e) if is_cli(std::env::args().nth(1)) => {
            eprintln!("strims-svc: {e}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("strims-svc: {e}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    config.app.memory = Some(memory::metrics);
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    raise_open_files();
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("strims-svc: starting the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    rt.block_on(LocalSet::new().run_until(async {
        let path = config.api_path.clone();
        let servers = config.servers.clone();
        let svc = match Svc::start(config).await {
            Ok(svc) => svc,
            Err(e) => {
                eprintln!("strims-svc: {e}");
                return ExitCode::FAILURE;
            }
        };
        for server in &servers {
            let services: Vec<&str> = server.services.iter().map(|s| s.name()).collect();
            let address = server.services.first().and_then(|&s| svc.addr(s));
            tracing::info!(
                address = %address.map_or_else(String::new, |a| a.to_string()),
                services = services.join(","),
                tls = server.tls.is_some(),
                "serving"
            );
        }
        if svc.addr(Service::Api).is_some() {
            tracing::info!(%path, "the UI connects at the API path");
        }
        if svc.addr(Service::Hls).is_some() && svc.hls_base_url().is_empty() {
            tracing::warn!("serving HLS; playlist URLs need the HLS config's public address");
        } else if svc.addr(Service::Hls).is_some() {
            tracing::info!(base_url = svc.hls_base_url(), "HLS playlist URLs");
        }
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %e, "can't wait for ctrl-c; running until killed");
            std::future::pending::<()>().await;
        }
        tracing::info!("stopping");
        svc.stop().await;
        ExitCode::SUCCESS
    }))
}

/// Raises the open-file limit to its hard limit, as Go's runtime does, so
/// a server's connections fit under a default soft limit of 1024; to
/// 10240 for an unlimited one (macOS's), which setrlimit refuses.
fn raise_open_files() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let limit = getrlimit(Resource::Nofile);
    let want = limit.maximum.unwrap_or(10240);
    if limit.current.is_some_and(|c| c >= want) {
        return;
    }
    let raised = Rlimit {
        current: Some(want),
        maximum: limit.maximum,
    };
    if let Err(e) = setrlimit(Resource::Nofile, raised) {
        tracing::debug!(error = %e, "raising the open-file limit failed");
    }
}

/// Whether the first argument names a subcommand.
fn is_cli(first: Option<String>) -> bool {
    first.is_some_and(|a| cli::is_subcommand(&a))
}
