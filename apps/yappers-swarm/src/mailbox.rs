//! Current dedicated mailbox, explicit signed catalog and isolated loopback lookup for headless bots.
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
    let identity = Arc::new(
        HostIdentity::open(directory, StoreId::from_bytes([0x53; 16]))
            .map_err(|error| error.to_string())?,
    );
    let service = HostedService::start(
        identity,
        ServeOptions {
            mode,
            relays,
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
