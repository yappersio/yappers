//! Actual current-host loopback registration, signed Describe and restart ownership.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::mailbox::ids::StoreId;
use hub_net::{ProbeRequest, mailbox_probe::StorePin};

fn options() -> ServeOptions {
    ServeOptions {
        mode: EndpointMode::LocalOnly,
        cache_bytes: 8 * 1024 * 1024,
        ..ServeOptions::default()
    }
}

#[tokio::test]
async fn current_host_serves_a_pinned_description_and_restarts_with_the_same_identity() {
    let directory = tempfile::tempdir().unwrap();
    let store = StoreId::from_bytes([31; 16]);
    let identity = Arc::new(HostIdentity::open(directory.path(), store).unwrap());
    let first_endpoint = identity.endpoint_key().public();
    let host = HostedService::start(Arc::clone(&identity), options())
        .await
        .unwrap();
    let pin = StorePin::configured(store, host.service().service_key());
    let exact =
        hub_core::codec::CanonicalBytes::from_value(&host.service().catalog_entry().unwrap())
            .unwrap();
    let loaded =
        hub_net::mailbox_catalog::MailboxCatalog::from_configuration(vec![(pin, exact)]).unwrap();
    assert!(loaded.issues.is_empty());
    assert_eq!(loaded.catalog.pin(store), Some(pin));
    let description = host.service().public_description().unwrap();
    hub_net::mailbox_probe::verify_probe_description(
        pin,
        *first_endpoint.as_bytes(),
        &description,
        hub_core::time::unix_now_ms_saturating(),
    )
    .unwrap();
    let result = hub_net::probe_mailbox(
        ProbeRequest {
            trusted_relays: Default::default(),
            destination: host.endpoint_addr(),
            pin,
            request_id: [1; 16],
            corrected_now_ms: hub_core::time::unix_now_ms_saturating(),
            timeout: Duration::from_secs(5),
        },
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
    )
    .await
    .unwrap();
    assert_eq!(result.route().pin(), pin);
    assert_eq!(result.route().endpoint(), *first_endpoint.as_bytes());
    host.shutdown().await.unwrap();
    drop(identity);
    let reopened = Arc::new(HostIdentity::open(directory.path(), store).unwrap());
    assert_eq!(reopened.endpoint_key().public(), first_endpoint);
    let again = HostedService::start(reopened, options()).await.unwrap();
    assert_eq!(again.service().service_key(), pin.service_key());
    again.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_occupied_explicit_loopback_port_is_refused_without_a_random_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let identity =
        Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([32; 16])).unwrap());
    let occupied = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = NonZeroU16::new(occupied.local_addr().unwrap().port()).unwrap();
    let mut settings = options();
    settings.bind_port = Some(port);
    let result = HostedService::start(identity, settings).await;
    assert!(matches!(result, Err(ServeError::Bind(_))));
}

#[tokio::test]
async fn dropping_the_host_closes_its_listener_and_releases_instance_ownership() {
    let directory = tempfile::tempdir().unwrap();
    let store = StoreId::from_bytes([33; 16]);
    let identity = Arc::new(HostIdentity::open(directory.path(), store).unwrap());
    let host = HostedService::start(Arc::clone(&identity), options())
        .await
        .unwrap();
    drop(host);
    drop(identity);
    let owner = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let result = HostIdentity::open(directory.path(), store);
            if let Ok(owner) = result {
                return owner;
            }
            assert!(matches!(result, Err(HostError::Locked(_))));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(owner.store_id(), store);
}

#[tokio::test]
async fn the_hosted_push_loop_joins_after_its_stop_signal() {
    let directory = tempfile::tempdir().unwrap();
    let identity =
        Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([33; 16])).unwrap());
    let mut input = options();
    input.push_gateway = Some("http://127.0.0.1:9".into());
    let mut host = HostedService::start(identity, input).await.unwrap();
    let task = host.push.take().unwrap();
    host.stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_unresponsive_optional_worker_cannot_extend_shutdown_past_the_service_stop_window() {
    let directory = tempfile::tempdir().unwrap();
    let identity =
        Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([34; 16])).unwrap());
    let mut host = HostedService::start(identity, options()).await.unwrap();
    host.push = Some(tokio::spawn(std::future::pending()));
    tokio::time::pause();
    let began = tokio::time::Instant::now();
    assert!(matches!(host.shutdown().await, Err(ServeError::Timeout)));
    assert!(began.elapsed() < Duration::from_secs(15));
}
