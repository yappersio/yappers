//! S3 (Opus R7-2): endpoints the device does not know, all from one source, cannot take every
//! inbound direct-DM connection; a known friend still gets one. Production FriendPacket limits
//! and the real admission; no sockets.
use std::net::{IpAddr, Ipv4Addr};

use hub_net::{HubProtocol, IrohSecretKey, ProtocolLimits, ProtocolRuntime};

#[test]
#[ignore = "open bug: FriendPacket has no stranger share, so unknown endpoints fill every slot"]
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
    let known_friend = IrohSecretKey::from_bytes(&[100; 32]).public();
    let admission = runtime.try_acquire_inbound_connection(
        known_friend,
        Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 20))),
        true,
    );
    assert!(
        admission.is_ok(),
        "{} unknown endpoint connections from one source took all {} slots: {admission:?}",
        held.len(),
        limits.max_connections,
    );
}
