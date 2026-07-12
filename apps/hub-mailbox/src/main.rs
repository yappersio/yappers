use std::path::PathBuf;

use clap::Parser;
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::EndpointMode;

#[derive(Debug, Parser)]
#[command(name = "hub-mailbox")]
#[command(about = "Default Hub resolver and durable mailbox service")]
struct Cli {
    /// Service data directory. Defaults to HUB_MAILBOX_DATA_DIR or platform data.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Bind a loopback-only endpoint without relay or discovery services.
    #[arg(long)]
    local_only: bool,
    /// Reject new resolver/submit/refresh writes while preserving queue drain operations.
    #[arg(long)]
    drain_only: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    let endpoint_mode = if cli.local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let config = MailboxServiceConfig::load_or_create(cli.data_dir.as_deref(), endpoint_mode)?;
    let config = if cli.drain_only {
        config.enter_drain_only()?
    } else {
        config
    };
    let service = MailboxService::start(config).await?;
    println!("mailbox_endpoint_id={}", service.endpoint_id());
    println!("mailbox_data_dir={}", service.data_dir().display());
    println!("mailbox_mode={}", service.mode().as_str());
    tokio::signal::ctrl_c().await?;
    service.shutdown().await?;
    Ok(())
}
