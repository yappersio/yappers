//! Privacy traces exercise the actual filter without opening sockets or contacting services.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::relays::{CustomRelays, RelayChoice, trusted, unreachable};
use iroh::{EndpointAddr, RelayUrl, SecretKey};

fn identity(marker: u8) -> iroh::EndpointId {
    let mut bytes = [0xd3; 32];
    bytes[31] = marker;
    SecretKey::from_bytes(&bytes).public()
}
struct Installed {
    local: iroh::EndpointId,
    generation: u64,
}
impl Drop for Installed {
    fn drop(&mut self) {
        trusted::forget_bind(self.local, self.generation);
        unreachable::forget_endpoint(self.local);
    }
}
fn install(marker: u8, map: RelayMap, choice: &RelayChoice) -> Installed {
    let local = identity(marker);
    Installed {
        local,
        generation: trusted::install(local, map, choice),
    }
}

#[test]
fn relay_only_with_no_map_still_installs_a_restrictive_policy() {
    let map = trusted_relay_map(EndpointMode::RelayOnly, &None).unwrap();
    assert!(map.urls::<Vec<RelayUrl>>().is_empty());
    let policy = install(1, map, &RelayChoice::Default);
    let peer =
        EndpointAddr::new(identity(2)).with_relay_url("https://peer-only.invalid".parse().unwrap());
    assert!(crate::names_only_untrusted_relays(policy.local, &peer));
    assert_eq!(
        unreachable::reachable_addr(policy.local, peer)
            .relay_urls()
            .count(),
        0
    );
    assert!(trusted_relay_map(EndpointMode::Public, &None).is_none());
    assert!(trusted_relay_map(EndpointMode::LocalOnly, &None).is_none());
}

#[test]
fn writer_reader_probe_recovery_and_failover_reject_carried_untrusted_hints() {
    let own: RelayUrl = "https://configured.invalid".parse().unwrap();
    let foreign: RelayUrl = "https://introduced.invalid".parse().unwrap();
    let choice = RelayChoice::Custom(CustomRelays::parse(&[own.as_str()]).unwrap());
    for (index, path) in [
        "writer",
        "reader",
        "probe",
        "recovery",
        "authority",
        "failover",
    ]
    .into_iter()
    .enumerate()
    {
        let map = RelayMap::from_iter([own.clone()]);
        let private =
            trusted_relay_map(EndpointMode::RelayOnly, &Some(RelayMode::Custom(map))).unwrap();
        let policy = install(10 + u8::try_from(index).unwrap(), private, &choice);
        let route = EndpointAddr::new(identity(30))
            .with_relay_url(own.clone())
            .with_relay_url(foreign.clone());
        let kept = unreachable::reachable_addr(policy.local, route);
        assert_eq!(
            kept.relay_urls().cloned().collect::<Vec<_>>(),
            vec![own.clone()],
            "{path}"
        );
        unreachable::set_unreachable(policy.local, unreachable::DeadBy::Fallback, [own.clone()]);
        let failover = EndpointAddr::new(identity(30))
            .with_relay_url(own.clone())
            .with_relay_url(foreign.clone());
        let filtered = unreachable::reachable_addr(policy.local, failover);
        assert_eq!(filtered.id, identity(30));
        assert_eq!(
            filtered.relay_urls().count(),
            0,
            "{path} never trusts a new relay because the old one failed"
        );
    }
}

#[test]
fn trusted_policy_tracks_the_shared_fallback_map_without_trusting_other_peers() {
    let map = RelayMap::empty();
    let private = trusted_relay_map(
        EndpointMode::RelayOnly,
        &Some(RelayMode::Custom(map.clone())),
    )
    .unwrap();
    let policy = install(40, private, &RelayChoice::Default);
    let chosen: RelayUrl = "https://selected-fallback.invalid".parse().unwrap();
    let route = EndpointAddr::new(identity(41)).with_relay_url(chosen.clone());
    assert_eq!(
        unreachable::reachable_addr(policy.local, route.clone())
            .relay_urls()
            .count(),
        0
    );
    map.insert(
        chosen.clone(),
        std::sync::Arc::new(iroh::RelayConfig::from(chosen)),
    );
    assert_eq!(
        unreachable::reachable_addr(policy.local, route)
            .relay_urls()
            .count(),
        1
    );
    let other = EndpointAddr::new(identity(42))
        .with_relay_url("https://another-peer.invalid".parse().unwrap());
    assert_eq!(
        unreachable::reachable_addr(policy.local, other)
            .relay_urls()
            .count(),
        0
    );
}
