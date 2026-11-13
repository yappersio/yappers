#[path = "support/region_growth.rs"]
mod region_growth;
use hub_core::{
    account_backup::*,
    bounded::BoundedVec,
    codec::decode_canonical_body,
    governance::GovernanceEnvelope,
    governance_checkpoint::*,
    ids::*,
    manifest::{DirectAddresses, RelayUrls},
    recovery::*,
    restore_locator::RestoreLocatorBody,
    wire::{Ed25519Signature, WireVersion},
};
use region_growth::encode_canonical_body;

#[test]
fn small_recovery_backup_and_clock_regions_fit_their_carriers() {
    let version = WireVersion::new();
    let account = AccountId::from_bytes([1; 32]);
    let endpoint = IrohEndpointId::from_bytes([2; 32]);
    let topic = RecoveryTopicId::from_bytes([3; 32]);
    let backup = AccountBackupEnvelope {
        unsigned: AccountBackupUnsigned {
            metadata: AccountBackupMetadata {
                version,
                owner: account,
                backup_version: AccountBackupVersion {
                    counter: 1,
                    author_device_id: DeviceId::from_bytes([4; 32]),
                },
                payload_schema: 1,
                aead: ACCOUNT_BACKUP_XCHACHA20_POLY1305,
                nonce: [5; 24],
                ciphertext_len: 16,
            },
            ciphertext_hash: [6; 32],
            ext: Default::default(),
        },
        root_signature: Ed25519Signature::from_bytes([7; 64]),
    };
    encode_canonical_body(&backup).unwrap();
    // A newer build's AEAD is unknown, a backup this build cannot open; a broken one stays
    // malformed.
    let mut newer = backup.clone();
    newer.unsigned.metadata.aead = 2;
    assert!(matches!(
        decode_canonical_body::<AccountBackupEnvelope>(&postcard::to_allocvec(&newer).unwrap()),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::Kind(2)
        ))
    ));
    let mut empty = backup.clone();
    empty.unsigned.metadata.ciphertext_len = 0;
    assert!(matches!(
        decode_canonical_body::<AccountBackupEnvelope>(&postcard::to_allocvec(&empty).unwrap()),
        Err(hub_core::codec::CanonicalWireError::InvalidShape { .. })
    ));
    encode_canonical_body(&RecoveryProbeBody {
        version,
        topic_id: topic,
        endpoint_id: endpoint,
        nonce: [8; 32],
        ext: Default::default(),
    })
    .unwrap();
    encode_canonical_body(&RecoveryAncestryRequestBody {
        version,
        account_id: account,
        topic_id: topic,
        endpoint_id: endpoint,
        nonce: [8; 32],
        requested: BoundedVec::new(vec![GovernanceOpId::from_bytes([9; 32])]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let encoded = include_str!("../../../testdata/wire/golden-vectors.txt")
        .lines()
        .find_map(|line| line.strip_prefix("BODY_ROOT_GOVERNANCE="))
        .unwrap();
    let operation: GovernanceEnvelope =
        decode_canonical_body(&data_encoding::HEXLOWER.decode(encoded.as_bytes()).unwrap())
            .unwrap();
    encode_canonical_body(&RecoveryClaimPageBody {
        version,
        account_id: operation.unsigned.id_body.account_id,
        topic_id: topic,
        endpoint_id: endpoint,
        nonce: [8; 32],
        chain_digest: [10; 32],
        page_index: 0,
        governance: BoundedVec::new(vec![operation]).unwrap(),
        complete: true,
        ext: Default::default(),
    })
    .unwrap();
    encode_canonical_body(&RestoreLocatorBody {
        version,
        account_id: account,
        claimant_endpoint_id: endpoint,
        nonce: [8; 32],
        issued_at_ms: 100,
        expires_at_ms: 200,
        direct_addresses: DirectAddresses::new(vec![]).unwrap(),
        relay_urls: RelayUrls::new(vec![]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    encode_canonical_body(&SignedCheckpointAttestation {
        version,
        unsigned: CheckpointAttestationUnsigned {
            version,
            room_id: RoomId::from_bytes([11; 32]),
            checkpoint_operation_id: RoomOperationId::from_bytes([12; 32]),
            state_root: [13; 32],
            account_id: account,
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    })
    .unwrap();
}
