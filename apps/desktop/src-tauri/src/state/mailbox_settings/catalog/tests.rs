//! Real configuration input preserves opaque entries and never derives its pin from their bodies.
#![allow(clippy::unwrap_used)]
use super::catalog::*;
use hub_core::{bounded::BoundedVec, mailbox::ids::StoreId};
use hub_core::{codec::CanonicalBytes, mailbox::service::CatalogEntry, wire::Ed25519Signature};
use hub_crypto::mailbox::{MailboxSigningKey, PersistentDomain};
use hub_net::mailbox_catalog::MAX_CONFIGURED_STORES;

pub(crate) fn source(marker: u8) -> MailboxCatalogSource {
    let key = MailboxSigningKey::from_seed([marker; 32].into());
    let mut entry = CatalogEntry {
        service_key: key.public_key().into_bytes(),
        store_id: StoreId::from_bytes([marker; 16]),
        endpoints: BoundedVec::new(vec![
            *hub_net::IrohSecretKey::from_bytes(&[marker; 32])
                .public()
                .as_bytes(),
        ])
        .unwrap(),
        trusted_relays: BoundedVec::new(Vec::new()).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    entry.signature = key
        .sign_persistent(
            PersistentDomain::Catalog,
            &[],
            &entry.unsigned_bytes().unwrap(),
        )
        .unwrap();
    MailboxCatalogSource {
        store_id: entry.store_id,
        service_key: key.public_key(),
        catalog_entry: CanonicalBytes::from_value(&entry).unwrap(),
    }
}

#[test]
fn decoded_configuration_uses_the_explicit_pin_and_not_the_entry_key() {
    let mut item = source(11);
    item.service_key = MailboxSigningKey::from_seed([12; 32].into()).public_key();
    let bytes = serde_json::to_vec(&vec![item.clone()]).unwrap();
    let parsed = decode(&bytes).unwrap();
    let loaded = compile(parsed.as_slice()).unwrap();
    assert!(loaded.catalog.pin(item.store_id).is_none());
    assert_eq!(loaded.issues.len(), 1);
    assert_eq!(
        loaded
            .catalog
            .source_entries()
            .first()
            .unwrap()
            .1
            .as_bytes(),
        item.catalog_entry.as_bytes()
    );
}

#[test]
fn malformed_and_future_critical_entries_remain_exact_and_do_not_hide_a_healthy_service() {
    let item = source(21);
    let healthy = source(22);
    let mut future = item.catalog_entry.as_bytes().to_vec();
    future.extend([3, 3, 1, 9]);
    for raw in [vec![0], future] {
        let bytes = serde_json::to_vec(&vec![
            serde_json::json!({
                "storeId": item.store_id,
                "serviceKey": item.service_key,
                "catalogEntry": raw,
            }),
            serde_json::to_value(&healthy).unwrap(),
        ])
        .unwrap();
        let parsed = decode(&bytes).unwrap();
        let loaded = compile(parsed.as_slice()).unwrap();
        assert!(loaded.catalog.pin(item.store_id).is_none());
        assert!(loaded.catalog.pin(healthy.store_id).is_some());
        assert_eq!(
            loaded
                .catalog
                .source_entries()
                .first()
                .unwrap()
                .1
                .as_bytes(),
            raw
        );
        let roundtrip = serde_json::to_vec(&parsed).unwrap();
        assert!(decode(&roundtrip).unwrap() == parsed);
    }
}

#[test]
fn configuration_enforces_source_and_file_bounds_and_refuses_endpoint_only_routes() {
    let bytes = serde_json::to_vec(&vec![source(31); MAX_CONFIGURED_STORES + 1]).unwrap();
    assert!(matches!(decode(&bytes), Err(CatalogFileError::Json(_))));
    assert!(matches!(
        decode(&vec![b' '; MAX_CATALOG_FILE_BYTES + 1]),
        Err(CatalogFileError::Limit)
    ));
    assert!(decode(br#"[{"endpoint_id":"00","direct_addresses":[],"relay_urls":[]}]"#).is_err());
}

/// Rank 54: an operator-published catalog (the installed resource, a `HUB_MAILBOX_CATALOG`
/// file) is the bare array the bundled copy is; the app-written envelope is no operator file.
#[test]
fn an_operator_published_catalog_is_read_as_the_bundled_copy() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mailbox-catalog.json");
    assert!(read_published(&path).unwrap().is_none());
    let expected = BoundedVec::new(vec![source(43)]).unwrap();
    std::fs::write(&path, serde_json::to_vec(&expected).unwrap()).unwrap();
    assert!(read_published(&path).unwrap() == Some(expected.clone()));
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "version": CATALOG_FILE_VERSION,
            "value": &expected,
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        read_published(&path),
        Err(CatalogFileError::Json(_))
    ));
    std::fs::write(&path, super::configuration::BUNDLED_CATALOG).unwrap();
    assert_eq!(read_published(&path).unwrap().unwrap().as_slice().len(), 2);
}

#[test]
fn local_file_loading_distinguishes_missing_configuration_and_keeps_exact_sources() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mailbox-catalog.json");
    assert!(read(&path).unwrap().is_none());
    let expected = BoundedVec::new(vec![source(41)]).unwrap();
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "version": CATALOG_FILE_VERSION,
            "value": &expected,
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(read(&path).unwrap() == Some(expected));
    std::fs::write(&path, serde_json::to_vec(&vec![source(42)]).unwrap()).unwrap();
    assert!(matches!(read(&path), Err(CatalogFileError::Version)));
    std::fs::write(&path, vec![0; MAX_CATALOG_FILE_BYTES + 1]).unwrap();
    assert!(matches!(read(&path), Err(CatalogFileError::Limit)));
}
