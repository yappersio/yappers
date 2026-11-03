//! Test-only occupancy of the real router admission, scoped to its endpoint.
use crate::resources::{InboundConnectionPermit, ProtocolRuntime};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

type Entry = (ProtocolRuntime, Vec<InboundConnectionPermit>);
fn entries() -> &'static Mutex<HashMap<iroh::EndpointId, Entry>> {
    static ENTRIES: OnceLock<Mutex<HashMap<iroh::EndpointId, Entry>>> = OnceLock::new();
    ENTRIES.get_or_init(Mutex::default)
}
pub(crate) fn register(endpoint: iroh::EndpointId, runtime: ProtocolRuntime) {
    entries()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(endpoint, (runtime, vec![]));
}
pub(crate) fn remove(endpoint: iroh::EndpointId) {
    entries()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&endpoint);
}
/// Hold or release unknown-endpoint permits, returning the count; never changes the limits.
pub fn occupy(endpoint: iroh::EndpointId, enabled: bool) -> Result<usize, String> {
    let mut entries = entries().lock().unwrap_or_else(|e| e.into_inner());
    let (runtime, held) = entries
        .get_mut(&endpoint)
        .ok_or("friend-packet router missing")?;
    let released = held.len();
    held.clear();
    if enabled {
        for index in 0..runtime.limits().max_connections {
            let mut key = [0; 32];
            key[..8].copy_from_slice(&(index as u64).to_le_bytes());
            let peer = iroh::SecretKey::from_bytes(&key).public();
            let ip = std::net::Ipv4Addr::new(198, (index / 250) as u8, (index % 250) as u8, 1);
            match runtime.try_acquire_inbound_connection(peer, Some(ip.into()), false) {
                Ok(permit) => held.push(permit),
                Err(_) => break,
            }
        }
        let expected = runtime
            .limits()
            .stranger_connections
            .map_or(runtime.limits().max_connections, |limit| limit.total);
        if held.len() != expected {
            return Err(format!(
                "unknown occupancy {}/{expected}; waiting for old connections to close",
                held.len()
            ));
        }
    }
    Ok(if enabled { held.len() } else { released })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_capacity_is_real_and_released() {
        let endpoint = iroh::SecretKey::from_bytes(&[241; 32]).public();
        let runtime = ProtocolRuntime::new(crate::ProtocolLimits::for_protocol(
            crate::HubProtocol::FriendPacket,
        ));
        register(endpoint, runtime.clone());
        let held = occupy(endpoint, true).unwrap();
        assert!(held > 0);
        assert_eq!(occupy(endpoint, false).unwrap(), held);
        let permits: Vec<_> = (0..runtime.limits().max_connections)
            .map(|_| runtime.try_acquire_connection().unwrap())
            .collect();
        assert_eq!(permits.len(), runtime.limits().max_connections);
        remove(endpoint);
        assert!(occupy(endpoint, true).is_err());
    }
}
