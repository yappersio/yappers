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
        Some(BoundedVec::new(vec![name(2, "Julia Fernandez"), name(3, "Sam")]).unwrap());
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
        vec![name(3, "Sam"), name(2, "Julia")],
        vec![name(1, "Owner")],
    ] {
        let mut snapshot = empty();
        snapshot.ext.contact_names = Some(BoundedVec::new(names).unwrap());
        assert!(encode_canonical_body(&snapshot).is_err());
    }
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
    for sequence in 1..=310 {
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
        ext: Default::default(),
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
fn account_export_v3_golden() {
    assert_eq!(ACCOUNT_STATE_EXPORT_SCHEMA, 3);
    assert_eq!(
        rendered_vector(),
        include_str!("../../../testdata/wire-v1/account-state-export-v3.hex")
    );
}

#[test]
#[ignore = "manual account export vector regeneration"]
fn print_account_export_v3_vector() {
    std::fs::write(
        std::env::var_os("HUB_GOLDEN_OUTPUT").unwrap(),
        rendered_vector(),
    )
    .unwrap();
}
