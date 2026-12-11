//! The hosted profile preserves direct capacity under fresh-key relayed admission pressure.
use super::*;
fn peer(marker: u32) -> iroh::EndpointId {
    iroh::SecretKey::from_bytes(blake3::hash(&marker.to_le_bytes()).as_bytes()).public()
}

/// MB-7: fresh endpoint ids from one IPv6 /48 (many /64s) are one source; from many
/// /48s they fill at most the strangers' share; an established peer is still admitted.
#[test]
fn mailbox_service_reserves_established_connections() {
    let limits = ProtocolLimits::mailbox_service();
    let strangers = limits.stranger_connections.expect("a stranger share");
    let runtime = ProtocolRuntime::new(limits);
    let mut held = Vec::new();
    for marker in 0..1_024_u32 {
        let address = IpAddr::V6(std::net::Ipv6Addr::new(
            0x2001,
            0xdb8,
            0x42,
            marker as u16,
            0,
            0,
            0,
            1,
        ));
        if let Ok(permit) =
            runtime.try_acquire_inbound_connection(peer(marker), Some(address), false)
        {
            held.push(permit);
        }
    }
    assert_eq!(held.len(), strangers.per_source, "one /48 is one source");
    for marker in 0..4_096_u32 {
        let address = IpAddr::V6(std::net::Ipv6Addr::new(
            0x2001,
            (marker / 64) as u16 + 1,
            0,
            0,
            0,
            0,
            0,
            (marker % 64) as u16 + 1,
        ));
        if let Ok(permit) =
            runtime.try_acquire_inbound_connection(peer(10_000 + marker), Some(address), false)
        {
            held.push(permit);
        }
    }
    assert_eq!(held.len(), strangers.total, "strangers stop at their share");
    let established = (0..limits.max_connections - strangers.total)
        .map(|index| {
            runtime
                .try_acquire_inbound_connection(
                    peer(50_000 + index as u32),
                    // Half relayed, half direct: each path keeps room past the strangers.
                    (index % 2 == 1).then(|| {
                        std::net::Ipv4Addr::new(203, 0, (index / 200) as u8, (index % 200) as u8)
                            .into()
                    }),
                    true,
                )
                .expect("an established peer is admitted")
        })
        .collect::<Vec<_>>();
    assert!(limits.max_streams >= limits.max_connections * limits.max_bi_streams);
    drop((held, established));
}

#[test]
fn mailbox_prefix_caps_cover_distinct_addresses_in_the_same_ipv4_and_ipv6_subnet() {
    for ipv6 in [false, true] {
        let runtime = ProtocolRuntime::new(ProtocolLimits::mailbox_service());
        let mut held = Vec::new();
        // An IPv4 address is its own source; its /24 holds HOSTED_BLOCK_SOURCES sources' worth.
        let count = if ipv6 {
            256
        } else {
            256 * super::super::HOSTED_BLOCK_SOURCES as u32
        };
        for marker in 0..count {
            let address = if ipv6 {
                IpAddr::V6(std::net::Ipv6Addr::new(
                    0x2001,
                    0xdb8,
                    1,
                    2,
                    0,
                    0,
                    0,
                    marker as u16,
                ))
            } else {
                std::net::Ipv4Addr::new(198, 51, 100, (marker % 256) as u8).into()
            };
            held.push(
                runtime
                    .try_acquire_inbound_connection(peer(marker), Some(address), true)
                    .unwrap(),
            );
        }
        let same_prefix = if ipv6 {
            ip("2001:db8:1:2::ffff")
        } else {
            ip("198.51.100.7")
        };
        assert_eq!(
            runtime
                .try_acquire_inbound_connection(peer(5000), same_prefix, true)
                .unwrap_err(),
            ProtocolResourceError::SourceConnectionLimit
        );
        assert!(
            runtime
                .try_acquire_inbound_connection(peer(5001), ip("203.0.113.7"), true)
                .is_ok()
        );
        drop(held);
    }
}

#[test]
fn neither_fresh_relayed_keys_nor_many_direct_subnets_can_consume_the_other_path_share() {
    let limits = ProtocolLimits::mailbox_service();
    let share = limits.max_inbound_connections_per_path.unwrap();
    assert!(share < limits.max_connections);
    for direct in [false, true] {
        let runtime = ProtocolRuntime::new(limits);
        let mut held = (0..share)
            .map(|index| {
                let address = direct.then(|| {
                    std::net::Ipv4Addr::new(198, (index / 256) as u8, 1, (index % 256) as u8).into()
                });
                runtime
                    .try_acquire_inbound_connection(peer(index as u32), address, true)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let overflow = if direct { ip("203.0.113.7") } else { None };
        assert_eq!(
            runtime
                .try_acquire_inbound_connection(peer(4096), overflow, true)
                .unwrap_err(),
            ProtocolResourceError::SourceConnectionLimit
        );
        let other = runtime
            .try_acquire_inbound_connection(
                peer(4097),
                if direct { None } else { ip("198.51.100.7") },
                true,
            )
            .unwrap();
        drop(held.pop());
        let resumed = runtime
            .try_acquire_inbound_connection(peer(4098), overflow, true)
            .unwrap();
        drop((held, resumed, other));
        assert_eq!(
            runtime.inbound_sources.as_ref().unwrap().tracked_sources(),
            0
        );
    }
}
