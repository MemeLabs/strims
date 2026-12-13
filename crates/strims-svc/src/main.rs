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

use strims_svc::{Svc, cli};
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
        let (hls_tls, api_tls) = config
            .tls
            .as_ref()
            .map_or((false, false), |t| (true, t.api));
        let svc = match Svc::start(config).await {
            Ok(svc) => svc,
            Err(e) => {
                eprintln!("strims-svc: {e}");
                return ExitCode::FAILURE;
            }
        };
        tracing::info!(address = %svc.api_addr(), %path, tls = api_tls, "serving the UI");
        if let Some(address) = svc.hls_addr() {
            match svc.hls_base_url() {
                "" => tracing::warn!(
                    %address,
                    tls = hls_tls,
                    "serving HLS; playlist URLs need the HLS config's public address"
                ),
                base_url => tracing::info!(%address, base_url, tls = hls_tls, "serving HLS"),
            }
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

/// Whether the first argument names a subcommand.
fn is_cli(first: Option<String>) -> bool {
    first.is_some_and(|a| cli::is_subcommand(&a))
}
