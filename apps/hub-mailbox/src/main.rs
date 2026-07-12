use std::{net::SocketAddr, path::PathBuf};

use clap::Parser;
use hub_mailbox::{
    DEFAULT_MAILBOX_OBSERVABILITY_ADDR, MailboxObservabilityServer, MailboxService,
    MailboxServiceConfig,
};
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
    /// Loopback health and metrics bind address.
    #[arg(long, default_value = DEFAULT_MAILBOX_OBSERVABILITY_ADDR)]
    health_bind: SocketAddr,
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
    let observability =
        MailboxObservabilityServer::start(service.health(), cli.health_bind).await?;
    println!("mailbox_observability_addr={}", observability.local_addr());
    tokio::signal::ctrl_c().await?;
    let service_result = service.shutdown().await;
    let observability_result = observability.shutdown().await;
    service_result?;
    observability_result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploy_flags_default_public_transport_and_loopback_health() {
        let defaults = Cli::try_parse_from(["hub-mailbox"]).unwrap();
        assert!(!defaults.local_only);
        assert!(!defaults.drain_only);
        assert!(defaults.data_dir.is_none());
        assert_eq!(
            defaults.health_bind,
            DEFAULT_MAILBOX_OBSERVABILITY_ADDR
                .parse::<SocketAddr>()
                .unwrap()
        );

        let configured = Cli::try_parse_from([
            "hub-mailbox",
            "--local-only",
            "--drain-only",
            "--data-dir",
            "test-data",
            "--health-bind",
            "127.0.0.1:0",
        ])
        .unwrap();
        assert!(configured.local_only);
        assert!(configured.drain_only);
        assert_eq!(configured.data_dir, Some(PathBuf::from("test-data")));
        assert_eq!(configured.health_bind, "127.0.0.1:0".parse().unwrap());
    }
}
