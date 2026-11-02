//! Cache framing and future-field retention tests; no future row confers authority.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use hub_core::{
    codec::{UnknownPart, encode_canonical_body},
    hub_card::HubCardUnsigned,
    ids::IrohEndpointId,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

fn card() -> HubCard {
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            rotation_epoch: 1,
            signer_device_id: DeviceId::from_bytes([2; 32]),
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([3; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            route: None,
            manifest_id: ManifestId::from_bytes([5; 32]),
            manifest_generation: 1,
            inline_manifest_proof: None,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([6; 64]),
    }
}

#[test]
fn cache_framing_rejects_every_truncation_and_trailing_byte() {
    let card = card();
    let bytes = encode_value(&encode_canonical_body(&card).unwrap()).unwrap();
    assert_eq!(decode_value(&bytes).unwrap(), card);
    assert_eq!(decode_stored_value(&bytes).unwrap().0, card);
    for length in 0..bytes.len() {
        assert!(decode_value(&bytes[..length]).is_err(), "prefix {length}");
        assert!(
            decode_stored_value(&bytes[..length]).is_err(),
            "prefix {length}"
        );
    }
    let mut trailing = bytes.clone();
    trailing.push(1);
    assert!(decode_value(&trailing).is_err());
    assert!(decode_stored_value(&trailing).is_err());
    let mut oversized = bytes;
    oversized[2..6].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode_stored_value(&oversized).is_err());
}

#[test]
fn unknown_even_card_fields_keep_exact_cached_and_signed_bytes() {
    let mut card = card();
    card.unsigned.ext = postcard::from_bytes(&[3, 2, 1, 0xa5]).unwrap();
    let canonical = encode_canonical_body(&card).unwrap();
    let encoded = encode_value(&canonical).unwrap();
    let decoded = decode_value(&encoded).unwrap();
    assert_eq!(decoded, card);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), canonical);
    assert_eq!(
        encode_value(&encode_canonical_body(&decoded).unwrap()).unwrap(),
        encoded
    );
}

#[test]
fn future_critical_card_is_read_only_and_repair_never_deletes_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let mut future = card();
    future.unsigned.ext = postcard::from_bytes(&[3, 3, 1, 0xa5]).unwrap();
    // A future writer emits these exact nested region bytes. This reader grants no rights.
    let canonical = postcard::to_allocvec(&future).unwrap();
    let encoded = encode_value(&canonical).unwrap();
    for error in [
        decode_value(&encoded).unwrap_err(),
        decode_stored_value(&encoded).unwrap_err(),
    ] {
        assert!(matches!(
            error,
            HubCardStoreError::Canonical(CanonicalWireError::Unknown(UnknownPart::CriticalField(
                3
            )))
        ));
    }
    let key = card_key(&future, &canonical);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::HUB_CARDS)
        .unwrap()
        .insert(key.as_slice(), encoded.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.hub_cards().current(future.unsigned.account_id),
        Err(HubCardStoreError::Canonical(CanonicalWireError::Unknown(_)))
    ));
    assert!(
        store
            .hub_cards()
            .current(AccountId::from_bytes([9; 32]))
            .unwrap()
            .is_none()
    );
    audit_hub_cards(&store.database()).unwrap();
    assert!(matches!(
        repair_hub_cards(&store),
        Err(StoreError::UnknownBody(UnknownPart::CriticalField(3)))
    ));
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::HUB_CARDS).unwrap();
    assert_eq!(table.get(key.as_slice()).unwrap().unwrap().value(), encoded);
    assert_eq!(
        StoreError::UnknownBody(UnknownPart::CriticalField(3)).failure_kind(),
        crate::StoreFailureKind::Other
    );
}
