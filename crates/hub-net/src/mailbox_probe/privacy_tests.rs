//! Actual client/probe entry points reach the trusted filter before intercepted I/O.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::{EndpointConfig, EndpointMode, RelayChoice, peer_protocol::test_dial};
use std::time::Duration;

fn route() -> (StorePin, VerifiedStoreRoute) {
    let (pin, reply) = super::tests::fixture();
    let route = verify_description(pin, &reply, 2000).unwrap();
    assert_eq!(route.destination().unwrap().relay_urls().count(), 1);
    (pin, route)
}
fn stripped(attempts: &[test_dial::DialAttempt]) {
    assert_eq!(attempts.len(), 1);
    let attempt = attempts.first().unwrap();
    assert_eq!(attempt.alpn, hub_core::ALPN_MAILBOX);
    assert_eq!(
        attempt.destination.relay_urls().count(),
        0,
        "signed foreign relay survived the real dial filter"
    );
    assert_eq!(
        attempt.destination.ip_addrs().count(),
        0,
        "privacy refusal introduced a direct-IP fallback"
    );
}

#[tokio::test]
async fn relay_only_mailbox_client_strips_a_verified_foreign_descriptor_on_the_real_dial_path() {
    let (_, route) = route();
    EndpointConfig::with_offline_probe_factory(async {
        let endpoint = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[211; 32]),
            EndpointMode::RelayOnly,
        )
        .bind_unpublished()
        .await
        .unwrap();
        let (result, attempts) = test_dial::capture(
            crate::protocols::mailbox::MailboxClient::new()
                .connect(&endpoint, route.destination().unwrap()),
        )
        .await;
        endpoint.close().await;
        assert!(result.is_err());
        stripped(&attempts);
    })
    .await;
}

#[tokio::test]
async fn relay_only_current_probe_strips_the_descriptor_hint_without_a_fallback_dial() {
    let (pin, route) = route();
    EndpointConfig::with_offline_probe_factory(async {
        let (result, attempts) = test_dial::capture(probe_mailbox(
            ProbeRequest {
                trusted_relays: Default::default(),
                destination: route.destination().unwrap(),
                pin,
                request_id: [212; 16],
                corrected_now_ms: 2000,
                timeout: Duration::from_secs(2),
            },
            EndpointMode::RelayOnly,
            &RelayChoice::Default,
        ))
        .await;
        assert!(matches!(
            result,
            Err(ProbeError::UnsupportedProtocol { .. })
        ));
        stripped(&attempts);
    })
    .await;
}

#[tokio::test]
async fn integrator_owned_custom_probe_refuses_a_route_only_on_an_untrusted_relay() {
    let (pin, route) = route();
    EndpointConfig::with_offline_probe_factory(async {
        let (result, attempts) = test_dial::capture(crate::probe_mailbox(
            ProbeRequest {
                trusted_relays: Default::default(),
                destination: route.destination().unwrap(),
                pin,
                request_id: [213; 16],
                corrected_now_ms: 2000,
                timeout: Duration::from_secs(2),
            },
            EndpointMode::RelayOnly,
            &RelayChoice::Default,
        ))
        .await;
        assert!(matches!(
            result,
            Err(crate::MailboxProbeError::UnsupportedProtocol { .. })
        ));
        stripped(&attempts);
    })
    .await;
}

#[tokio::test]
async fn explicit_four_relay_catalog_scope_survives_the_actual_private_probe_filter() {
    let (pin, route) = route();
    let trusted = (1..=4)
        .map(|n| format!("https://catalog-{n}.example.org/").parse().unwrap())
        .collect::<Vec<iroh::RelayUrl>>();
    let mut destination = crate::IrohEndpointAddr::new(route.destination().unwrap().id);
    for relay in &trusted {
        destination = destination.with_relay_url(relay.clone());
    }
    destination = destination.with_relay_url("https://foreign.example.org/".parse().unwrap());
    EndpointConfig::with_offline_probe_factory(async {
        let (_, attempts) = test_dial::capture(probe_mailbox(
            ProbeRequest {
                destination,
                pin,
                trusted_relays: hub_core::bounded::BoundedVec::new(trusted.clone()).unwrap(),
                request_id: [214; 16],
                corrected_now_ms: 2000,
                timeout: Duration::from_secs(2),
            },
            EndpointMode::RelayOnly,
            &RelayChoice::Default,
        ))
        .await;
        assert_eq!(attempts.len(), 1);
        let used = attempts
            .first()
            .unwrap()
            .destination
            .relay_urls()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(used, trusted.into_iter().collect());
        assert_eq!(attempts.first().unwrap().destination.ip_addrs().count(), 0);
    })
    .await;
}
