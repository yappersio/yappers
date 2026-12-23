use super::*;
use crate::codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body};
fn empty() -> AccountStateExport {
    AccountStateExport {
        version: WireVersion::new(),
        owner: AccountId::from_bytes([1; 32]),
        profile: None,
        photo: None,
        contacts: BoundedVec::new(Vec::new()).unwrap(),
        contact_reachability: BoundedVec::new(Vec::new()).unwrap(),
        blocks: BoundedVec::new(Vec::new()).unwrap(),
        spaces: BoundedVec::new(Vec::new()).unwrap(),
        preferences: ExportPreferences {
            language: BoundedString::new("tr".to_owned()).unwrap(),
            theme: BoundedString::new("dark".to_owned()).unwrap(),
            requests_with_code: Some(true),
            requests_from_spaces: Some(false),
            protect_trusted_friends: None,
            nicknames: BoundedVec::new(Vec::new()).unwrap(),
            spaces: BoundedVec::new(Vec::new()).unwrap(),
            desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
            ext: OpaqueExtensions::default(),
        },
        relationships: BoundedVec::new(Vec::new()).unwrap(),
        account_carry: BoundedVec::new(Vec::new()).unwrap(),
        applied_checkpoint: None,
        omitted: Default::default(),
        origin_descriptors: BoundedVec::new(Vec::new()).unwrap(),
        ext: AccountStateExportExt::default(),
    }
}
#[test]
fn a_list_only_contact_is_not_required_to_carry_authority() {
    let mut snapshot = empty();
    snapshot.contacts = BoundedVec::new(vec![ExportContact {
        peer_account: AccountId::from_bytes([4; 32]),
        state: crate::wire::ContactState::ACCEPTED,
        request_id: None,
    }])
    .unwrap();
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountStateExport>(&bytes).unwrap(),
        snapshot
    );
}

#[test]
fn account_state_roundtrip_preserves_photo_private_settings_and_unknown_fields() {
    let mut snapshot = empty();
    snapshot.preferences.nicknames = BoundedVec::new(vec![ExportNickname {
        account_id: AccountId::from_bytes([2; 32]),
        nickname: BoundedString::new("Ali".to_owned()).unwrap(),
    }])
    .unwrap();
    snapshot.photo = Some(ProfileAvatarBlobRef {
        hash: crate::ids::ProfilePhotoHash::from_bytes([3; 32]),
        bytes: 100,
    });
    snapshot.ext.created_at_ms = Some(1_700_000_000_000);
    snapshot.ext.unknown.push(4, vec![4, 5, 6]);
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountStateExport>(&bytes).unwrap(),
        snapshot
    );
    snapshot.ext.unknown.push(3, vec![1]);
    // The canonical encoder preserves an extension region's original bytes;
    // the older decoder/admission boundary refuses critical field3 exactly.
    let critical = encode_canonical_body(&snapshot).unwrap();
    assert!(matches!(
        decode_canonical_body::<AccountStateExport>(&critical),
        Err(CanonicalWireError::Unknown(
            crate::codec::UnknownPart::CriticalField(3)
        ))
    ));
}
#[test]
fn a_newer_notification_level_is_unknown_and_unsorted_spaces_stay_malformed() {
    let space = |marker: u8, notification: u8| ExportSpacePreference {
        room_id: RoomId::from_bytes([marker; 32]),
        notification,
        mirror: false,
    };
    let canonical = |snapshot: &AccountStateExport| {
        let mut bytes = postcard::to_allocvec(snapshot).unwrap();
        // The empty region is absent from the canonical encoding.
        assert_eq!(bytes.pop(), Some(0));
        bytes
    };
    let mut snapshot = empty();
    snapshot.preferences.spaces = BoundedVec::new(vec![space(2, 3), space(3, 4)]).unwrap();
    assert!(matches!(
        decode_canonical_body::<AccountStateExport>(&canonical(&snapshot)),
        Err(CanonicalWireError::Unknown(
            crate::codec::UnknownPart::Kind(4)
        ))
    ));
    snapshot.preferences.spaces = BoundedVec::new(vec![space(3, 1), space(2, 1)]).unwrap();
    assert!(matches!(
        decode_canonical_body::<AccountStateExport>(&canonical(&snapshot)),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

/// #181: friends' last known names round-trip in the extension region, sorted by account,
/// at about 45 bytes a friend with a typical name; an unsorted list or one naming the owner
/// is refused.
#[test]
fn friends_last_known_names_round_trip_and_are_bounded() {
    let name = |byte: u8, text: &str| ExportContactName {
        account_id: AccountId::from_bytes([byte; 32]),
        display_name: BoundedString::new(text.to_owned()).unwrap(),
    };
    let mut snapshot = empty();
    snapshot.ext.contact_names =
        Some(BoundedVec::new(vec![name(2, "Julia Fernandez"), name(3, "Serhan")]).unwrap());
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountStateExport>(&bytes).unwrap(),
        snapshot
    );
    let without = encode_canonical_body(&empty()).unwrap().len();
    assert!(
        bytes.len() - without <= 2 * 50,
        "two typical names cost {} bytes",
        bytes.len() - without
    );

    for names in [
        vec![name(3, "Serhan"), name(2, "Julia")],
        vec![name(1, "Owner")],
    ] {
        let mut snapshot = empty();
        snapshot.ext.contact_names = Some(BoundedVec::new(names).unwrap());
        assert!(encode_canonical_body(&snapshot).is_err());
    }
}

/// 0.0.3 review B1: the count of friendship bundles the sealer left out rides in the
/// non-critical extension 12, so an older reader skips it; golden bytes pin the encoding.
#[test]
fn omitted_relationships_round_trip_in_a_non_critical_extension() {
    let mut snapshot = empty();
    snapshot.ext.omitted_relationships = Some(300);
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountStateExport>(&bytes).unwrap(),
        snapshot
    );
    let plain = encode_canonical_body(&empty()).unwrap();
    // An empty extension region is absent; this one is appended after the plain body.
    let tail: String = bytes[plain.len()..]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(tail, OMITTED_RELATIONSHIPS_TAIL);
}
/// The extension region of `empty()` with `omitted_relationships = 300`: region length 4,
/// field 12, value length 2, varint 300.
const OMITTED_RELATIONSHIPS_TAIL: &str = "040c02ac02";

/// BKP-03: ignores and the owner's own buddy statements round-trip in the extension region;
/// an ignore without its IGNORED contact, an unsorted list, or a statement another account
/// made is refused.
#[test]
fn ignores_and_own_buddy_statements_round_trip_and_are_checked() {
    use crate::account_backup_buddy::{BackupTrustUnsigned, SignedBackupTrust};
    let peer = |byte: u8| AccountId::from_bytes([byte; 32]);
    let ignored = |byte: u8| ExportContact {
        peer_account: peer(byte),
        state: crate::wire::ContactState::IGNORED,
        request_id: None,
    };
    let ignore = |byte: u8| ExportIgnore {
        account_id: peer(byte),
        ignored_at_ms: 1_700_000_000_000,
    };
    let trust = |grantor: AccountId, grantee: u8| SignedBackupTrust {
        version: WireVersion::new(),
        unsigned: BackupTrustUnsigned {
            version: WireVersion::new(),
            grantor,
            grantee: peer(grantee),
            sequence: 7,
            granted: true,
            ext: OpaqueExtensions::default(),
        },
        root_signature: crate::wire::Ed25519Signature::from_bytes([9; 64]),
    };
    let mut snapshot = empty();
    let owner = snapshot.owner;
    snapshot.contacts = BoundedVec::new(vec![ignored(2), ignored(3)]).unwrap();
    snapshot.ext.ignores = Some(BoundedVec::new(vec![ignore(2), ignore(3)]).unwrap());
    snapshot.ext.buddy_trust =
        Some(BoundedVec::new(vec![trust(owner, 4), trust(owner, 5)]).unwrap());
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountStateExport>(&bytes).unwrap(),
        snapshot
    );

    let refused = |edit: &dyn Fn(&mut AccountStateExport)| {
        let mut snapshot = snapshot.clone();
        edit(&mut snapshot);
        assert!(encode_canonical_body(&snapshot).is_err());
    };
    refused(&|s| s.ext.ignores = Some(BoundedVec::new(vec![ignore(3), ignore(2)]).unwrap()));
    refused(&|s| s.ext.ignores = Some(BoundedVec::new(vec![ignore(6)]).unwrap()));
    refused(&|s| {
        s.contacts = BoundedVec::new(vec![ExportContact {
            state: crate::wire::ContactState::ACCEPTED,
            ..ignored(2)
        }])
        .unwrap();
        s.ext.ignores = Some(BoundedVec::new(vec![ignore(2)]).unwrap());
    });
    refused(&|s| {
        s.ext.buddy_trust = Some(BoundedVec::new(vec![trust(owner, 5), trust(owner, 4)]).unwrap());
    });
    refused(&|s| s.ext.buddy_trust = Some(BoundedVec::new(vec![trust(peer(4), 5)]).unwrap()));
    refused(&|s| s.ext.buddy_trust = Some(BoundedVec::new(vec![trust(owner, 1)]).unwrap()));
}

#[test]
fn bare_checkpoint_id_is_not_signed_carry() {
    let mut snapshot = empty();
    snapshot.applied_checkpoint = Some(OperationId::from_bytes([7; 32]));
    assert!(encode_canonical_body(&snapshot).is_err());
}
#[test]
fn foreign_relationship_descriptor_is_refused() {
    let mut snapshot = empty();
    snapshot.contacts = BoundedVec::new(vec![ExportContact {
        peer_account: AccountId::from_bytes([2; 32]),
        state: crate::wire::ContactState::ACCEPTED,
        request_id: None,
    }])
    .unwrap();
    snapshot.relationships = BoundedVec::new(vec![ExportRelationship {
        descriptor: RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: AccountId::from_bytes([3; 32]),
            peer_account: AccountId::from_bytes([2; 32]),
            generation: 1,
        },
        records: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance: BoundedVec::new(Vec::new()).unwrap(),
        peer_manifests: BoundedVec::new(Vec::new()).unwrap(),
    }])
    .unwrap();
    assert!(encode_canonical_body(&snapshot).is_err());
}
#[test]
fn oversize_current_record_carry_is_refused_before_output_allocation() {
    use crate::{
        domain::{
            AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileSet,
            ProfileSetExt,
        },
        governance::{
            DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id,
        },
        ids::{DeviceId, DocumentId, ManifestId, ScopeId},
        wire::{AccountOperationKind, DeviceOperationKind, Ed25519Signature},
    };
    let mut snapshot = empty();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: BoundedString::new("owner".to_owned()).unwrap(),
        about: Some(BoundedString::new("a".repeat(4_096)).unwrap()),
        status: Some(BoundedString::new("s".repeat(4_096)).unwrap()),
        banner: None,
        ext: ProfileSetExt::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(&profile).unwrap())
            .unwrap(),
    };
    let encoded = encode_canonical_body(&payload).unwrap();
    let mut records = Vec::new();
    for sequence in 1..=2_100 {
        let body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: snapshot.owner,
            scope_id: ScopeId::from_bytes([2; 32]),
            document_id: DocumentId::from_bytes([3; 32]),
            author_device_id: DeviceId::from_bytes([4; 32]),
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            source_seq: sequence,
            previous_operation_id: (sequence > 1).then_some(OperationId::from_bytes([6; 32])),
            created_at_ms: sequence,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(encoded.clone()).unwrap(),
        };
        records.push(SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&body).unwrap(),
                id_body: body,
            },
            device_signature: Ed25519Signature::from_bytes([0; 64]),
        });
    }
    records.sort_by_key(|record| record.unsigned.operation_id);
    snapshot.account_carry = BoundedVec::new(records).unwrap();
    assert!(matches!(
        encode_canonical_body(&snapshot),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}
use crate::mailbox_request_fixture as request_fixture;

fn relationship_vector() -> Vec<u8> {
    use crate::{
        ids::{DeviceId, FriendRequestId, ManifestId},
        relationship::*,
        relationship_publication::RelationshipDocumentRecord,
        wire::{Ed25519Signature, RelationshipEventKind},
    };
    let mut snapshot = empty();
    let peer = AccountId::from_bytes([2; 32]);
    let manifest = ManifestId::from_bytes([3; 32]);
    let request = request_fixture::request(snapshot.owner, peer, manifest);
    let requested =
        crate::relationship_publication::derive_relationship_mailbox_request_id(&request).unwrap();
    let accepted = RelationshipContactAccepted {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes(request.request_id),
        peer_account: snapshot.owner,
        requested_event_id: requested,
        ext: Default::default(),
    };
    let id_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: peer,
        peer_account: snapshot.owner,
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: manifest,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(vec![requested]).unwrap(),
        created_at_ms: 4,
        event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
        event_body: crate::bounded::BoundedBytes::new(encode_canonical_body(&accepted).unwrap())
            .unwrap(),
        ext: crate::relationship::RelationshipEventIdExtensions::at(
            crate::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
    };
    let event = SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([5; 64]),
    };
    snapshot.contacts = BoundedVec::new(vec![ExportContact {
        peer_account: peer,
        state: crate::wire::ContactState::ACCEPTED,
        request_id: Some(FriendRequestId::from_bytes(request.request_id)),
    }])
    .unwrap();
    snapshot.relationships = BoundedVec::new(vec![ExportRelationship {
        descriptor: RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: snapshot.owner,
            peer_account: peer,
            generation: 1,
        },
        records: BoundedVec::new(vec![
            RelationshipDocumentRecord::mailbox_request(&request).unwrap(),
            RelationshipDocumentRecord::relationship_event(&event).unwrap(),
        ])
        .unwrap(),
        peer_governance: BoundedVec::new(vec![]).unwrap(),
        peer_manifests: BoundedVec::new(vec![]).unwrap(),
    }])
    .unwrap();
    let bytes = encode_canonical_body(&snapshot).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountStateExport>(&bytes).unwrap(),
        snapshot
    );
    bytes
}

fn rendered_vector() -> String {
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in relationship_vector() {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex.push('\n');
    hex
}

#[test]
fn account_export_v1_golden() {
    assert_eq!(ACCOUNT_STATE_EXPORT_SCHEMA, 1);
    assert_eq!(
        rendered_vector(),
        include_str!("../../../testdata/wire-v1/account-state-export-v1.hex")
    );
}

#[test]
#[ignore = "manual account export vector regeneration"]
fn print_account_export_v1_vector() {
    std::fs::write(
        std::env::var_os("HUB_GOLDEN_OUTPUT").unwrap(),
        rendered_vector(),
    )
    .unwrap();
}

/// Never brick: the export holds every live row -- friends, own pending requests, ignored,
/// blocked and ended rows -- past the friend slots (a sibling race), so it never fails.
#[test]
fn an_export_with_more_contacts_than_friend_slots_builds() {
    use crate::wire::ContactState;
    let rows = crate::limits::MAX_RELATIONSHIP_ROWS;
    let states = [
        ContactState::ACCEPTED,
        ContactState::PENDING,
        ContactState::IGNORED,
        ContactState::BLOCKED,
    ];
    let contacts = (1..=rows)
        .map(|index| {
            let mut peer = [0_u8; 32];
            peer[..8].copy_from_slice(&(index as u64).to_be_bytes());
            super::ExportContact {
                peer_account: crate::ids::AccountId::from_bytes(peer),
                state: states[index % states.len()],
                request_id: None,
            }
        })
        .collect::<Vec<_>>();
    assert!(rows > crate::limits::MAX_RELATIONSHIP_PEERS);
    let mut export = empty();
    export.contacts = BoundedVec::new(contacts).expect("every live row fits the export");
    let bytes = encode_canonical_body(&export).expect("the export encodes");
    let decoded = decode_canonical_body::<AccountStateExport>(&bytes).unwrap();
    assert_eq!(decoded.contacts.as_slice().len(), rows);
}
