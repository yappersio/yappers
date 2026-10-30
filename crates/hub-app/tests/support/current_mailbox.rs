//! Current dedicated service fixtures use isolated local transport and stable per-directory IDs.
//! This helper runs only in tests; no external service, relay or discovery lookup is used.
#![cfg(test)]
use hub_core::mailbox::ids::StoreId;
use hub_mailbox::hosting::{HostIdentity, HostedService, ServeOptions};
use hub_net::EndpointMode;
use std::{path::Path, sync::Arc};

/// Starts the actual current service in an isolated test directory and LocalOnly mode.
pub(crate) async fn start(directory: &Path) -> HostedService {
    let directory = directory.to_path_buf();
    let identity = tokio::task::spawn_blocking(move || {
        let digest = blake3::derive_key(
            "hub.mailbox.test-service-directory.v1",
            directory.as_os_str().as_encoded_bytes(),
        );
        let mut id = [0; 16];
        id.copy_from_slice(digest.get(..16).expect("fixed digest prefix"));
        HostIdentity::open(&directory, StoreId::from_bytes(id))
            .expect("current test service identity")
    })
    .await
    .expect("test service identity worker");
    let service = HostedService::start(
        Arc::new(identity),
        ServeOptions {
            mode: EndpointMode::LocalOnly,
            cache_bytes: 8 * 1024 * 1024,
            ..ServeOptions::default()
        },
    )
    .await
    .expect("current local mailbox");
    hub_net::swarm_hooks::set_endpoint_hints(vec![service.endpoint_addr()]).unwrap();
    service
}

/// Returns the actual service-signed catalog with its independently configured local pin.
pub(crate) fn catalog(service: &HostedService) -> hub_net::mailbox_catalog::MailboxCatalog {
    let entry = service.service().catalog_entry().unwrap();
    let pin = hub_net::mailbox_probe::StorePin::configured(
        entry.store_id,
        service.service().service_key(),
    );
    let loaded = hub_net::mailbox_catalog::MailboxCatalog::from_configuration(vec![(
        pin,
        hub_core::codec::CanonicalBytes::from_value(&entry).unwrap(),
    )])
    .unwrap();
    assert!(loaded.issues.is_empty());
    loaded.catalog
}
