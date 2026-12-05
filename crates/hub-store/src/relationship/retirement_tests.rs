#![cfg(windows)]

use crate::{
    InboxReceiveContext, PeerGovernanceSnapshot, StagedRelationshipPublication, Store,
    UntrustedAccountViewEvidence,
};
use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
    },
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    document::RelationshipDocumentIdBody,
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{
        AccountId, DeliveryId, FriendRequestId, GovernanceOpId, IrohEndpointId, ManifestId,
        RelationshipEventId,
    },
    manifest::DeviceManifest,
    receipt::{Receipt, ReceiptUnsigned},
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipEventIdBody, RelationshipEventUnsigned, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipStaging, RelationshipStagingHashBody, derive_relationship_staging_hash,
    },
    wire::{
        ContentType, FriendDecisionKind, PacketKind, PayloadClass, ReceiptStatus,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PacketMetadata, VerifiedPacket, VerifiedReceipt, decrypt_verified_packet, encrypt_packet,
    verify_receipt_for_manifest,
};
use hub_viewbase::{
    AccountReducerInput, CompleteGovernance, DocumentCatalog, ManifestCatalog,
    PrivateRelationshipPolicyInput, RelationshipDirectionInput, RelationshipLaneInput,
    RelationshipLaneReduction, RelationshipLaneSelector, RelationshipPairInput,
    ValidatedAccountViewCheckpoint, ValidatedRelationshipDocumentPublication, build_account_view,
    prepare_account_view_checkpoint, prepare_relationship_document_publication,
    project_account_relationship, reduce_account, reduce_private_relationship_policies,
    reduce_relationship_direction, reduce_relationship_lane, reduce_relationship_pair,
    validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable};

use crate as store_api;
#[path = "../../tests/support/relationship_repository.rs"]
mod signed_fixture;
use signed_fixture::*;

#[test]
fn fair_inbound_eviction_spares_a_single_sender_and_keeps_the_earliest_real_request() {
    use crate::schema;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let real = AccountId::from_bytes([2; 32]);
    let newcomer = AccountId::from_bytes([3; 32]);
    let real_source = [0x50; 32];

    let peer = |index: usize| {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
        AccountId::from_bytes(bytes)
    };
    let insert = |sequence: u64, peer: AccountId, source: [u8; 32]| {
        let write = crate::durable_write(&store.database()).unwrap();
        let mut key = account.as_bytes().to_vec();
        key.extend(sequence.to_be_bytes());
        let mut value = peer.as_bytes().to_vec();
        value.extend([sequence as u8; 16]);
        value.extend([sequence as u8; 32]);
        write
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER)
            .unwrap()
            .insert(key.as_slice(), value.as_slice())
            .unwrap();
        let mut peer_key = account.as_bytes().to_vec();
        peer_key.extend(peer.as_bytes());
        let mut binding = sequence.to_be_bytes().to_vec();
        binding.extend(&value[32..]);
        write
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)
            .unwrap()
            .insert(peer_key.as_slice(), binding.as_slice())
            .unwrap();
        write
            .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)
            .unwrap()
            .insert(peer_key.as_slice(), source.as_slice())
            .unwrap();
        write.commit().unwrap();
    };
    let resident = |sequence: u64| {
        let mut key = account.as_bytes().to_vec();
        key.extend(sequence.to_be_bytes());
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .is_some()
    };
    // The earliest real request arrives first, then 1,000 strangers from three sources.
    insert(1, real, real_source);
    for index in 0..1_000 {
        let source = [7_u8 + (index % 3) as u8; 32];
        insert(index as u64 + 2, peer(index), source);
    }

    let victim = store
        .relationships()
        .evict_newest_pending_from_hot_source(account, newcomer)
        .unwrap()
        .expect("the hot source makes room");
    assert_eq!(
        victim,
        peer(999),
        "the newest request of the flood goes first"
    );
    assert_eq!(
        store
            .relationships()
            .evicted_inbound_request(account, victim)
            .unwrap(),
        Some([233_u8; 16])
    );
    assert!(resident(1), "the earliest real request stays");

    // A later real request through its own source takes the freed room, and the flood keeps
    // coming: every further stranger evicts a flood request, never a real one.
    let later_real = AccountId::from_bytes([4; 32]);
    insert(1_002, later_real, [0x51; 32]);
    for index in 1_000..1_300 {
        let stranger = peer(index);
        assert!(
            store
                .relationships()
                .evict_newest_pending_from_hot_source(account, stranger)
                .unwrap()
                .is_some_and(|evicted| evicted != real && evicted != later_real)
        );
        insert(index as u64 + 3, stranger, [7_u8 + (index % 3) as u8; 32]);
    }
    assert!(resident(1), "the earliest real request survives the flood");
    assert!(resident(1_002), "the later real request survives the flood");
    assert!(
        store
            .database()
            .begin_read()
            .unwrap()
            .open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)
            .unwrap()
            .iter()
            .unwrap()
            .next()
            .is_none(),
        "no incarnation is retired"
    );
}

mod current_node;
mod renewal;
