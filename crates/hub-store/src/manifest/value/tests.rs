//! Future manifest fields never become corruption, replacement authority or discarded bytes.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{
    codec::UnknownPart,
    governance::GovernanceRefs,
    manifest::{ActiveDevices, ManifestIdBody, derive_manifest_id},
    wire::WireVersion,
};

fn fixture() -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

#[test]
fn supported_even_manifest_fields_remain_committed_and_exact() {
    let mut manifest = fixture();
    manifest.id_body.ext = postcard::from_bytes(&[3, 2, 1, 0xa5]).unwrap();
    manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
    let encoded = encode_value(&encode_canonical_body(&manifest).unwrap()).unwrap();
    let decoded =
        decode_value(&encoded, manifest.id_body.account_id, manifest.manifest_id).unwrap();
    assert_eq!(decoded, manifest);
    assert_eq!(
        encode_value(&encode_canonical_body(&decoded).unwrap()).unwrap(),
        encoded
    );
}

#[test]
fn future_critical_manifest_is_read_only_and_retained_on_disk() {
    let mut manifest = fixture();
    manifest.id_body.ext = postcard::from_bytes(&[3, 3, 1, 0xa5]).unwrap();
    manifest.manifest_id = ManifestId::from_bytes(blake3::derive_key(
        "hub.manifest-id.v1",
        &postcard::to_allocvec(&manifest.id_body).unwrap(),
    ));
    let encoded = encode_value(&postcard::to_allocvec(&manifest).unwrap()).unwrap();
    let account = manifest.id_body.account_id;
    let id = manifest.manifest_id;
    let actual = decode_value(&encoded, account, id);
    assert!(
        matches!(
            actual,
            Err(ManifestStoreError::Canonical(CanonicalWireError::Unknown(
                UnknownPart::CriticalField(3)
            )))
        ),
        "{actual:?}"
    );
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let key = manifest_key(account, id);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MANIFESTS)
        .unwrap()
        .insert(key.as_slice(), encoded.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.manifests().get_trusted(account, id),
        Err(ManifestStoreError::Canonical(CanonicalWireError::Unknown(
            _
        )))
    ));
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MANIFESTS)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        encoded
    );
}

#[test]
fn understood_manifest_hash_damage_is_still_corruption() {
    let mut manifest = fixture();
    manifest.manifest_id = ManifestId::from_bytes([19; 32]);
    let encoded = encode_value(&postcard::to_allocvec(&manifest).unwrap()).unwrap();
    assert!(matches!(
        decode_value(&encoded, manifest.id_body.account_id, manifest.manifest_id),
        Err(ManifestStoreError::Corrupt(_))
    ));
}
