//! S3 (Opus R7-2): endpoints the device does not know, all from one source, cannot take every
//! inbound direct-DM connection; a known friend still gets one. Production FriendPacket limits
//! and the real admission; no sockets.
use std::net::{IpAddr, Ipv4Addr};

use hub_net::{HubProtocol, IrohSecretKey, ProtocolLimits, ProtocolRuntime};

#[test]
fn unknown_endpoints_from_one_source_leave_capacity_for_a_known_friend() {
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendPacket);
    let runtime = ProtocolRuntime::new(limits);
    let attacker_ip = Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11)));
    let mut held = Vec::new();
    for marker in 1_u8..=4 {
        let endpoint = IrohSecretKey::from_bytes(&[marker; 32]).public();
        for _ in 0..limits.max_inbound_connections_per_endpoint {
            if let Ok(permit) = runtime.try_acquire_inbound_connection(endpoint, attacker_ip, false)
            {
                held.push(permit);
            }
        }
    }
    assert_eq!(held.len(), limits.stranger_connections.unwrap().per_source);
    let known_friend = IrohSecretKey::from_bytes(&[100; 32]).public();
    let admission = runtime.try_acquire_inbound_connection(
        known_friend,
        attacker_ip, // Known contacts sharing the source keep their reserve too.
        true,
    );
    assert!(
        admission.is_ok(),
        "{} unknown endpoint connections from one source took all {} slots: {admission:?}",
        held.len(),
        limits.max_connections,
    );
}

#[test]
fn strangers_on_distinct_sources_and_relays_leave_all_reserved_slots() {
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendPacket);
    let share = limits.stranger_connections.unwrap();
    let runtime = ProtocolRuntime::new(limits);
    let mut held = Vec::new();
    for marker in 1..=32_u8 {
        let ip = (marker > 16).then_some(IpAddr::V4(Ipv4Addr::new(192, 0, marker, 1)));
        if let Ok(permit) = runtime.try_acquire_inbound_connection(
            IrohSecretKey::from_bytes(&[marker; 32]).public(),
            ip,
            false,
        ) {
            held.push(permit);
        }
    }
    assert_eq!(held.len(), share.total);
    let mut known = Vec::new();
    for marker in 100..100 + (limits.max_connections - share.total) as u8 {
        known.push(
            runtime
                .try_acquire_inbound_connection(
                    IrohSecretKey::from_bytes(&[marker; 32]).public(),
                    None,
                    true,
                )
                .unwrap(),
        );
    }
    drop(held);
    assert!(
        runtime
            .try_acquire_inbound_connection(
                IrohSecretKey::from_bytes(&[90; 32]).public(),
                None,
                false,
            )
            .is_ok()
    );
    // A receive window controls unread transport bytes, not total request size.
    assert_eq!(limits.receive_window_bytes, Some(256 * 1024));
}
