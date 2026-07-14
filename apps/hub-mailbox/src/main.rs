use std::{
    fs::File,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use clap::Parser;
use hub_mailbox::{
    DEFAULT_MAILBOX_OBSERVABILITY_ADDR, MailboxObservabilityServer, MailboxService,
    MailboxServiceConfig,
};
use hub_net::EndpointMode;

const PUBLIC_ENDPOINT_ONLINE_TIMEOUT: Duration = Duration::from_secs(30);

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
    /// Write Hub client endpoint JSON after the Iroh endpoint becomes dialable.
    #[arg(long)]
    write_client_config: Option<PathBuf>,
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
    if let Some(path) = &cli.write_client_config {
        if !cli.local_only {
            tokio::time::timeout(PUBLIC_ENDPOINT_ONLINE_TIMEOUT, service.wait_until_online())
                .await
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "public mailbox endpoint did not connect to a relay within 30 seconds",
                    )
                })?;
        }
        write_client_config(path, &service.endpoint_addr(), !cli.local_only)?;
        println!("mailbox_client_config={}", path.display());
    }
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

fn write_client_config(
    path: &Path,
    address: &iroh::EndpointAddr,
    require_relay: bool,
) -> Result<(), std::io::Error> {
    let mut direct_addresses = address
        .ip_addrs()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    direct_addresses.sort();
    direct_addresses.dedup();
    let mut relay_urls = address
        .relay_urls()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    relay_urls.sort();
    relay_urls.dedup();
    if require_relay && relay_urls.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "public mailbox client config requires a relay URL",
        ));
    }
    let value = serde_json::json!({
        "endpoint_id": data_encoding::HEXLOWER.encode(address.id.as_bytes()),
        "direct_addresses": direct_addresses,
        "relay_urls": relay_urls,
    });
    let mut file = File::create(path)?;
    serde_json::to_writer_pretty(&mut file, &value).map_err(std::io::Error::other)?;
    writeln!(file)?;
    file.sync_all()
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
        assert!(defaults.write_client_config.is_none());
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
            "--write-client-config",
            "mailbox-client.json",
        ])
        .unwrap();
        assert!(configured.local_only);
        assert!(configured.drain_only);
        assert_eq!(configured.data_dir, Some(PathBuf::from("test-data")));
        assert_eq!(configured.health_bind, "127.0.0.1:0".parse().unwrap());
        assert_eq!(
            configured.write_client_config,
            Some(PathBuf::from("mailbox-client.json"))
        );
    }

    #[test]
    fn client_config_uses_stable_hub_owned_json_fields() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("client.json");
        let address = iroh::EndpointAddr::new(iroh::SecretKey::from_bytes(&[41; 32]).public())
            .with_ip_addr("127.0.0.1:4433".parse().unwrap());
        write_client_config(&path, &address, false).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(value["endpoint_id"].as_str().unwrap().len(), 64);
        assert_eq!(value["direct_addresses"][0], "127.0.0.1:4433");
        assert_eq!(value["relay_urls"], serde_json::json!([]));
    }

    #[test]
    fn public_client_config_rejects_missing_relay_url() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("client.json");
        let address = iroh::EndpointAddr::new(iroh::SecretKey::from_bytes(&[42; 32]).public())
            .with_ip_addr("127.0.0.1:4433".parse().unwrap());

        let error = write_client_config(&path, &address, true).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotConnected);
        assert!(!path.exists());
    }
}
