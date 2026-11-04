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
#[derive(Debug)]
pub struct Occupancy {
    pub held: usize,
    pub released: usize,
    pub limit: usize,
    pub unknown_refused: bool,
}

/// Hold or release the actual stranger quota; never changes the limits.
pub fn occupy(endpoint: iroh::EndpointId, enabled: bool) -> Result<Occupancy, String> {
    let mut entries = entries().lock().unwrap_or_else(|e| e.into_inner());
    let (runtime, held) = entries
        .get_mut(&endpoint)
        .ok_or("friend-packet router missing")?;
    let released = held.len();
    held.clear();
    let limit = runtime
        .limits()
        .stranger_connections
        .map_or(runtime.limits().max_connections, |limit| limit.total);
    let mut unknown_refused = false;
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
        if held.len() != limit {
            return Err(format!(
                "unknown occupancy {}/{limit}; waiting for old connections to close",
                held.len()
            ));
        }
        unknown_refused = runtime
            .try_acquire_inbound_connection(
                iroh::SecretKey::from_bytes(&[254; 32]).public(),
                Some("203.0.113.254".parse().expect("fixture address")),
                false,
            )
            .is_err();
        if !unknown_refused {
            return Err("stranger admission still has capacity".to_owned());
        }
    }
    Ok(Occupancy {
        held: held.len(),
        released,
        limit,
        unknown_refused,
    })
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
        assert_eq!(
            held.held,
            runtime.limits().stranger_connections.unwrap().total
        );
        assert!(held.unknown_refused);
        assert!(
            runtime
                .try_acquire_inbound_connection(
                    iroh::SecretKey::from_bytes(&[242; 32]).public(),
                    Some("203.0.113.200".parse().unwrap()),
                    false,
                )
                .is_err(),
            "the stranger pool is saturated"
        );
        let known = runtime
            .try_acquire_inbound_connection(
                iroh::SecretKey::from_bytes(&[243; 32]).public(),
                Some("203.0.113.201".parse().unwrap()),
                true,
            )
            .expect("known peers keep their reserved capacity");
        drop(known);
        assert_eq!(occupy(endpoint, false).unwrap().released, held.held);
        let permits: Vec<_> = (0..runtime.limits().max_connections)
            .map(|_| runtime.try_acquire_connection().unwrap())
            .collect();
        assert_eq!(permits.len(), runtime.limits().max_connections);
        remove(endpoint);
        assert!(occupy(endpoint, true).is_err());
    }
}
