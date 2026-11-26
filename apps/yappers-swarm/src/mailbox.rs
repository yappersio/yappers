//! Current dedicated mailbox, explicit signed catalog and isolated loopback lookup for headless bots.
pub mod coverage;
use hub_core::{codec::CanonicalBytes, mailbox::ids::StoreId};
use hub_desktop_lib::runtime_mailbox::EndpointHint;
pub use hub_desktop_lib::runtime_mailbox::HINTS_ENV;
use hub_mailbox::hosting::{HostIdentity, HostedService, ServeOptions};
use hub_net::{EndpointMode, RelayChoice};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub async fn start(
    directory: &Path,
    mode: EndpointMode,
    relays: RelayChoice,
) -> Result<(HostedService, PathBuf), String> {
    start_named(directory, mode, relays, 0x53, None, None).await
}

async fn start_named(
    directory: &Path,
    mode: EndpointMode,
    relays: RelayChoice,
    id: u8,
    gateway: Option<String>,
    bind_port: Option<std::num::NonZeroU16>,
) -> Result<(HostedService, PathBuf), String> {
    let identity = Arc::new(
        HostIdentity::open(directory, StoreId::from_bytes([id; 16]))
            .map_err(|error| error.to_string())?,
    );
    let service = HostedService::start(
        identity,
        ServeOptions {
            mode,
            relays,
            push_gateway: gateway,
            bind_port,
            ..ServeOptions::default()
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    let entry = service
        .service()
        .catalog_entry()
        .map_err(|error| error.to_string())?;
    let catalog = vec![
        hub_app::mailbox::configuration::catalog::MailboxCatalogSource {
            store_id: service.service().store_id(),
            service_key: service.service().service_key(),
            catalog_entry: CanonicalBytes::from_value(&entry).map_err(|error| error.to_string())?,
        },
    ];
    let path = directory.join("catalog.json");
    write_catalog(&path, &catalog)?;
    eprintln!("local mailbox {} ({mode:?})", service.endpoint_addr().id);
    Ok((service, path))
}
pub fn hints(service: &HostedService) -> Result<String, String> {
    let address = service.endpoint_addr();
    serde_json::to_string(&vec![EndpointHint {
        endpoint: *address.id.as_bytes(),
        addresses: address.ip_addrs().copied().collect(),
    }])
    .map_err(|error| error.to_string())
}

/// Two independent run-owned stores; the first remains the legacy stats source.
pub struct Pair(pub HostedService, pub HostedService);
impl Pair {
    pub fn service(&self) -> &Arc<hub_mailbox::Service> {
        self.0.service()
    }
    pub fn endpoint_addr(&self) -> hub_net::IrohEndpointAddr {
        self.0.endpoint_addr()
    }
    pub async fn shutdown(self) -> Result<(), String> {
        let (a, b) = tokio::join!(self.0.shutdown(), self.1.shutdown());
        a.map_err(|e| e.to_string())?;
        b.map_err(|e| e.to_string())
    }
}
pub async fn start_pair(
    directory: &Path,
    mode: EndpointMode,
    relays: RelayChoice,
    gateway: Option<String>,
) -> Result<(Pair, PathBuf), String> {
    start_pair_bound(directory, mode, relays, gateway, None).await
}

/// [`start_pair`] on two fixed loopback ports, so a stopped harness mailbox can come back with
/// the hints its clients already hold (a restart keeps the endpoint identity in `directory`).
async fn start_pair_bound(
    directory: &Path,
    mode: EndpointMode,
    relays: RelayChoice,
    gateway: Option<String>,
    ports: Option<(std::num::NonZeroU16, std::num::NonZeroU16)>,
) -> Result<(Pair, PathBuf), String> {
    let (a, ap) = start_named(
        &directory.join("a"),
        mode,
        relays.clone(),
        0x53,
        gateway.clone(),
        ports.map(|ports| ports.0),
    )
    .await?;
    let (b, bp) = match start_named(
        &directory.join("b"),
        mode,
        relays,
        0x54,
        gateway,
        ports.map(|ports| ports.1),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => {
            let _ = a.shutdown().await;
            return Err(error);
        }
    };
    let mut sources = read_catalog_values(&ap)?;
    let other = read_catalog_values(&bp)?;
    sources.extend(other);
    let path = directory.join("catalog.json");
    write_catalog(&path, &sources)?;
    Ok((Pair(a, b), path))
}

/// Reads one catalog back as the JSON values [`write_catalog`] merges.
fn read_catalog_values(path: &Path) -> Result<Vec<serde_json::Value>, String> {
    let sources = hub_app::mailbox::configuration::catalog::read(path)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("{}: missing catalog", path.display()))?;
    serde_json::to_value(sources)
        .map_err(|error| error.to_string())?
        .as_array()
        .cloned()
        .ok_or_else(|| format!("{}: catalog is not a list", path.display()))
}

/// Writes the catalog envelope the current reader accepts; a raw array is
/// deliberately not read (there is no older-file compatibility).
fn write_catalog<T: serde::Serialize>(path: &Path, sources: &[T]) -> Result<(), String> {
    let envelope = serde_json::json!({
        "version": hub_app::mailbox::configuration::catalog::CATALOG_FILE_VERSION,
        "value": sources,
    });
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&envelope).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}
pub fn pair_hints(pair: &Pair) -> Result<String, String> {
    let mut a: Vec<EndpointHint> =
        serde_json::from_str(&hints(&pair.0)?).map_err(|e| e.to_string())?;
    let b: Vec<EndpointHint> = serde_json::from_str(&hints(&pair.1)?).map_err(|e| e.to_string())?;
    a.extend(b);
    serde_json::to_string(&a).map_err(|e| e.to_string())
}

/// The ports the pair last bound, so a restarted harness mailbox keeps the hints its clients
/// already hold. A missing or damaged file simply binds fresh ports.
fn read_ports(directory: &Path) -> Option<(std::num::NonZeroU16, std::num::NonZeroU16)> {
    let bytes = std::fs::read(directory.join("ports.json")).ok()?;
    let ports: Vec<u16> = serde_json::from_slice(&bytes).ok()?;
    Some((
        std::num::NonZeroU16::new(*ports.first()?)?,
        std::num::NonZeroU16::new(*ports.get(1)?)?,
    ))
}

/// Records the ports the pair bound, for [`read_ports`] after a stop.
fn write_ports(directory: &Path, pair: &Pair) -> Result<(), String> {
    let port = |service: &HostedService| {
        service
            .endpoint_addr()
            .ip_addrs()
            .next()
            .map(std::net::SocketAddr::port)
    };
    if let (Some(a), Some(b)) = (port(&pair.0), port(&pair.1)) {
        std::fs::write(
            directory.join("ports.json"),
            serde_json::to_vec(&[a, b]).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The runtime harness owns the directory, and removes it at the end of the run. This process
/// keeps it on exit and reuses `ports.json`, so a stopped mailbox can start again mid-run with
/// the same endpoint identity and hints.
pub async fn serve(directory: &Path) -> Result<(), String> {
    use std::io::{Read, Write};
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    async {
        let (pair, catalog) = start_pair_bound(
            directory,
            EndpointMode::LocalOnly,
            RelayChoice::Default,
            None,
            read_ports(directory),
        )
        .await?;
        write_ports(directory, &pair)?;
        let result = async {
            let ready = serde_json::json!({ "catalog": catalog, "hints": pair_hints(&pair)? });
            writeln!(std::io::stdout(), "{ready}").map_err(|e| e.to_string())?;
            std::io::stdout().flush().map_err(|e| e.to_string())?;
            tokio::task::spawn_blocking(|| {
                let mut input = std::io::stdin().lock();
                let mut buffer = [0; 256];
                while input.read(&mut buffer)? != 0 {}
                Ok::<_, std::io::Error>(())
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
        }
        .await;
        let shutdown = pair.shutdown().await;
        result.and(shutdown)
    }
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_net::{ProbeRequest, mailbox_probe::StorePin};

    #[tokio::test]
    async fn local_pair_catalog_and_hints_reach_both_pinned_stores() {
        let directory = std::env::temp_dir().join(format!("hub-mailbox-probe-{}", crate::now_ms()));
        let (pair, catalog) = start_pair(
            &directory,
            EndpointMode::LocalOnly,
            RelayChoice::Default,
            None,
        )
        .await
        .unwrap();
        let sources = hub_app::mailbox::configuration::catalog::read(&catalog)
            .unwrap()
            .unwrap();
        assert_eq!(sources.as_slice().len(), 2);
        hub_desktop_lib::runtime_mailbox::install_hints(&pair_hints(&pair).unwrap()).unwrap();
        for (source, host) in sources.as_slice().iter().zip([&pair.0, &pair.1]) {
            let pin = StorePin::configured(source.store_id, source.service_key);
            // Only the endpoint ID is passed: loopback discovery must use the shared hints.
            let response = hub_net::probe_mailbox(
                ProbeRequest {
                    trusted_relays: Default::default(),
                    destination: hub_net::IrohEndpointAddr::new(host.endpoint_addr().id),
                    pin,
                    request_id: [1; 16],
                    corrected_now_ms: hub_core::time::unix_now_ms_saturating(),
                    timeout: std::time::Duration::from_secs(5),
                },
                EndpointMode::LocalOnly,
                &RelayChoice::Default,
            )
            .await
            .unwrap();
            assert_eq!(response.route().pin(), pin);
        }
        pair.shutdown().await.unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
