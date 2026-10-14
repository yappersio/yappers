use hub_net::{HubProtocol, alpn_label, hub_alpns};

#[test]
fn every_planned_alpn_has_a_label() {
    let alpns = hub_alpns().collect::<Vec<_>>();

    assert_eq!(alpns.len(), 8);
    assert!(alpns.into_iter().all(|alpn| alpn_label(alpn).is_some()));
    assert!(alpn_label(b"/unknown/1").is_none());
}

/// A retired protocol's ALPN is never registered, so a connection naming one fails its handshake.
#[test]
fn no_registered_protocol_takes_a_reserved_alpn() {
    for alpn in hub_core::RESERVED_ALPNS {
        assert!(alpn_label(alpn).is_none());
        assert!(
            HubProtocol::ALL
                .into_iter()
                .all(|protocol| protocol.alpn() != alpn)
        );
    }
}
