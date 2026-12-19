//! Local operations collector for relay, mailbox, push-gateway and host health.
//!
//! It stores only aggregate counts, gauges and finalized unique estimates in a
//! local redb file. It never stores an address, endpoint, device, account,
//! inbox or push token, and the export command only reads the local file.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod config;
mod db;
mod export;
mod host;
mod http;
mod ingest;
mod relay;

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};

use crate::{
    config::Config,
    db::{ReadDb, StatsDb},
    export::{Resolution, export_json},
};

#[derive(Debug, Parser)]
#[command(
    name = "ops-stats-collector",
    about = "Privacy-safe local aggregate stats collector"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Scrape the local sources every interval and write rollups.
    Run {
        /// Collector TOML.
        #[arg(long, default_value = "/etc/ops-stats/config.toml")]
        config: PathBuf,
        /// Scrape once, roll up and exit instead of running forever.
        #[arg(long)]
        once: bool,
    },
    /// Print stored aggregates as JSON to stdout. Read-only, no network.
    Export {
        /// Local redb file.
        #[arg(long, default_value = "/var/lib/ops-stats/stats.redb")]
        db: PathBuf,
        /// RFC3339 instant or a duration such as `48h`, `30m` or `400d`.
        #[arg(long)]
        since: String,
        /// Stored resolution.
        #[arg(long, value_enum)]
        resolution: Resolution,
        /// Comma-separated exact metric names; a trailing `*` is a prefix.
        #[arg(long)]
        metrics: Option<String>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ops-stats-collector: {error}");
            ExitCode::FAILURE
        }
    }
}

fn scrape_client() -> Result<reqwest::Client, String> {
    // Workspace feature unification can enable more than one TLS provider.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Run { config, once } => {
            let config = Config::load(&config)?;
            let client = scrape_client()?;
            let mut host = host::HostState::default();
            let interval = std::time::Duration::from_secs(config.interval_seconds.max(1));
            loop {
                // Fetch and parse before taking the writer lock; export only
                // races the short write/rollup phase.
                let scrape = ingest::fetch_once(&config, &client, &mut host).await;
                match StatsDb::open(&config.database) {
                    Ok(mut db) => {
                        if let Err(error) = ingest::write_once(&mut db, &scrape) {
                            eprintln!("ops-stats-collector: write failed: {error}");
                        }
                    }
                    Err(error) => {
                        eprintln!("ops-stats-collector: database busy: {error}");
                        if once {
                            return Err(error);
                        }
                    }
                }
                if once {
                    return Ok(());
                }
                tokio::time::sleep(interval).await;
            }
        }
        Command::Export {
            db,
            since,
            resolution,
            metrics,
        } => {
            let db = ReadDb::open_with_retry(&db, std::time::Duration::from_secs(5))?;
            let json = export_json(&db, &since, resolution, metrics.as_deref())?;
            println!("{json}");
            Ok(())
        }
    }
}
