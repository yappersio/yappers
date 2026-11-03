//! Loopback routing hints for unsigned runtime and swarm clients; pins remain in the catalog.
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

pub const HINTS_ENV: &str = "HUB_SWARM_MAILBOX_ENDPOINT_HINTS";
#[derive(Deserialize, Serialize)]
pub struct EndpointHint {
    pub endpoint: [u8; 32],
    pub addresses: Vec<SocketAddr>,
}

pub fn configure_hints() -> Result<(), String> {
    let Some(value) = std::env::var_os(HINTS_ENV) else {
        return Ok(());
    };
    let value = value
        .into_string()
        .map_err(|_| "mailbox endpoint hints must be UTF-8")?;
    install_hints(&value)
}

pub fn install_hints(value: &str) -> Result<(), String> {
    if value.len() > 16 * 1024 {
        return Err("mailbox endpoint hints exceed the local bound".into());
    }
    let hints: Vec<EndpointHint> =
        serde_json::from_str(value).map_err(|error| error.to_string())?;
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
