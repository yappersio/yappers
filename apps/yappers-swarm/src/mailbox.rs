//! Current dedicated mailbox, explicit signed catalog and isolated loopback lookup for headless bots.
pub mod coverage;
use hub_core::{codec::CanonicalBytes, mailbox::ids::StoreId};
use hub_mailbox::hosting::{HostIdentity, HostedService, ServeOptions};
use hub_net::{EndpointMode, RelayChoice};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const HINTS_ENV: &str = "HUB_SWARM_MAILBOX_ENDPOINT_HINTS";
#[derive(Serialize, Deserialize)]
struct EndpointHint {
    endpoint: [u8; 32],
    addresses: Vec<SocketAddr>,
}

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
    println!("local mailbox {} ({mode:?})", service.endpoint_addr().id);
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
pub fn configure_hints() -> Result<(), String> {
    let Some(value) = std::env::var_os(HINTS_ENV) else {
        return Ok(());
    };
    let value = value
        .into_string()
        .map_err(|_| "mailbox endpoint hints must be UTF-8")?;
    if value.len() > 16 * 1024 {
        return Err("mailbox endpoint hints exceed the local bound".into());
    }
    let hints: Vec<EndpointHint> =
        serde_json::from_str(&value).map_err(|error| error.to_string())?;
    if hints.len() > 8 {
        return Err("too many local mailbox endpoints".into());
    }
    let hints = hints
        .into_iter()
        .map(|hint| {
            let endpoint = hub_net::IrohEndpointId::from_bytes(&hint.endpoint)
                .map_err(|error| error.to_string())?;
            Ok(hint
                .addresses
                .into_iter()
                .fold(hub_net::IrohEndpointAddr::new(endpoint), |address, ip| {
                    address.with_ip_addr(ip)
                }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    hub_net::swarm_hooks::set_endpoint_hints(hints).map_err(str::to_owned)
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
