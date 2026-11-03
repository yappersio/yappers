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
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&catalog).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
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
    let (a, ap) = start_named(
        &directory.join("a"),
        mode,
        relays.clone(),
        0x53,
        gateway.clone(),
        None,
    )
    .await?;
    let (b, bp) = match start_named(&directory.join("b"), mode, relays, 0x54, gateway, None).await {
        Ok(value) => value,
        Err(error) => {
            let _ = a.shutdown().await;
            return Err(error);
        }
    };
    let mut sources: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(ap).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let other: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(bp).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    sources.extend(other);
    let path = directory.join("catalog.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&sources).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok((Pair(a, b), path))
}
pub fn pair_hints(pair: &Pair) -> Result<String, String> {
    let mut a: Vec<EndpointHint> =
        serde_json::from_str(&hints(&pair.0)?).map_err(|e| e.to_string())?;
    let b: Vec<EndpointHint> = serde_json::from_str(&hints(&pair.1)?).map_err(|e| e.to_string())?;
    a.extend(b);
    serde_json::to_string(&a).map_err(|e| e.to_string())
}

/// The runtime harness owns the directory and removes it after this process exits.
pub async fn serve(directory: &Path) -> Result<(), String> {
    use std::io::{Read, Write};
    std::fs::create_dir(directory).map_err(|e| e.to_string())?;
    let outcome = async {
        let (pair, catalog) = start_pair(
            directory,
            EndpointMode::LocalOnly,
            RelayChoice::Default,
            None,
        )
        .await?;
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
    .await;
    let cleanup = std::fs::remove_dir_all(directory).map_err(|e| e.to_string());
    outcome.and(cleanup)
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
