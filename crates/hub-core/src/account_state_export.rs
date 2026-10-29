//! Typed export data. Shape validity is not restored account authority.
use crate::{
    account_view::ContactViews,
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    document::RelationshipDocumentIdBody,
    governance::SignedOp,
    ids::{AccountId, OperationId, RoomId},
    profile_avatar::ProfileAvatarBlobRef,
    relationship::{RelationshipLaneEvents, derive_relationship_event_id},
    view::{ProfileView, SpaceDirectoryViews, TrustedRelationshipLaneHead},
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const ACCOUNT_STATE_EXPORT_SCHEMA: u32 = 1;
// Leaves envelope, nonce/tag and future envelope room inside the single-file ceiling.
pub const MAX_ACCOUNT_STATE_EXPORT_BYTES: usize =
    crate::account_backup::MAX_ACCOUNT_BACKUP_BYTES - 1024;
pub const MAX_EXPORT_LANES: usize = crate::limits::TRUSTED_RELATIONSHIP_LANE_HEADS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportNickname {
    pub account_id: AccountId,
    pub nickname: BoundedString<256>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSpacePreference {
    pub room_id: RoomId,
    /// 0 = default, 1 = all, 2 = mentions, 3 = muted.
    pub notification: u8,
    pub mirror: bool,
}
/// The desktop owns these durable preferences; the producer must supply its captured values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPreferenceDocument {
    pub key: BoundedString<64>,
    pub value: BoundedString<{ 512 * 1024 }>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPreferences {
    pub language: BoundedString<32>,
    pub theme: BoundedString<32>,
    pub requests_with_code: Option<bool>,
    pub requests_from_spaces: Option<bool>,
    pub protect_trusted_friends: Option<bool>,
    pub nicknames: BoundedVec<ExportNickname, 4096>,
    pub spaces: BoundedVec<ExportSpacePreference, 4096>,
    pub desktop_documents: BoundedVec<ExportPreferenceDocument, 32>,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportBlock {
    pub account_id: AccountId,
    pub operation_id: OperationId,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportContactReachability {
    pub account_id: AccountId,
    pub endpoints: BoundedVec<crate::ids::IrohEndpointId, 64>,
}
/// Original signed bytes, never a synthesized lane. Full bounded predecessor chain is
/// necessary until relationship checkpoint/compaction supplies a verified replacement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOwnLane {
    pub descriptor: RelationshipDocumentIdBody,
    pub head: TrustedRelationshipLaneHead,
    pub governance_heads: crate::view::RelationshipGovernanceHeads,
    pub freeze_governance_ids: crate::view::RelationshipFreezeGovernanceIds,
    pub freeze_openings: crate::relationship_smt::RelationshipLaneFreezeOpenings,
    /// Effective lowest verified freeze head; None for a currently unfrozen lane.
    pub cut_floor: Option<crate::relationship_smt::RelationshipLaneHead>,
    pub events: RelationshipLaneEvents,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStateExport {
    pub version: WireVersion,
    pub owner: AccountId,
    pub profile: Option<ProfileView>,
    pub photo: Option<ProfileAvatarBlobRef>,
    pub contacts: ContactViews,
    pub contact_reachability: BoundedVec<ExportContactReachability, 4096>,
    pub blocks: BoundedVec<ExportBlock, 65536>,
    pub spaces: SpaceDirectoryViews,
    pub preferences: ExportPreferences,
    pub own_lanes: BoundedVec<ExportOwnLane, MAX_EXPORT_LANES>,
    /// Applied account checkpoint and its current account-core records. No manifest,
    /// device/root governance, Space governance or message records are embedded.
    pub account_carry: BoundedVec<SignedOp, 65536>,
    pub applied_checkpoint: Option<OperationId>,
    pub origin_descriptors: BoundedVec<crate::governance::DocumentIdBody, 65536>,
    pub ext: OpaqueExtensions,
}
fn bad() -> CanonicalShapeError {
    CanonicalShapeError::new("invalid account-state export")
}
impl private::Sealed for AccountStateExport {}
impl CanonicalBody for AccountStateExport {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        for nested_0 in value.own_lanes.as_slice() {
            (nested_0).validate_nested_regions()?;
        }
        for nested_1 in value.account_carry.as_slice() {
            crate::codec::validate_nested_body(nested_1)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "account-state-export-v1";
    const MAX_BODY_BYTES: usize = MAX_ACCOUNT_STATE_EXPORT_BYTES;
    const MAX_EXTENSION_BYTES: usize = 4096;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if let Some(field) = self.preferences.ext.unknown.critical() {
            return Err(CanonicalShapeError::from_unknown(
                crate::codec::UnknownPart::CriticalField(field),
            ));
        }
        if self.preferences.ext.entries() > crate::limits::MAX_EXTENSION_ENTRIES
            || self.preferences.ext.encoded_len() > 4096
        {
            return Err(bad());
        }
        if self.owner.as_bytes() == &[0; 32]
            || !self
                .contacts
                .as_slice()
                .windows(2)
                .all(|p| p[0].peer_account < p[1].peer_account)
            || !self
                .blocks
                .as_slice()
                .windows(2)
                .all(|p| p[0].account_id < p[1].account_id)
            || !self
                .preferences
                .nicknames
                .as_slice()
                .windows(2)
                .all(|p| p[0].account_id < p[1].account_id)
            || !self
                .preferences
                .spaces
                .as_slice()
                .windows(2)
                .all(|p| p[0].room_id < p[1].room_id)
            || self
                .preferences
                .spaces
                .as_slice()
                .iter()
                .any(|p| p.notification > 3)
            || !self
                .own_lanes
                .as_slice()
                .windows(2)
                .all(|p| lane_key(&p[0]) < lane_key(&p[1]))
            || !self
                .account_carry
                .as_slice()
                .windows(2)
                .all(|p| p[0].unsigned.operation_id < p[1].unsigned.operation_id)
        {
            return Err(bad());
        }
        if !self
            .contact_reachability
            .as_slice()
            .windows(2)
            .all(|p| p[0].account_id < p[1].account_id)
        {
            return Err(bad());
        }
        if !self
            .preferences
            .desktop_documents
            .as_slice()
            .windows(2)
            .all(|p| p[0].key.as_str() < p[1].key.as_str())
        {
            return Err(bad());
        }
        for contact in self.contacts.as_slice() {
            contact.validate_shape().map_err(|_| bad())?;
            if contact.peer_account == self.owner {
                return Err(bad());
            }
        }
        for space in self.spaces.as_slice() {
            space.validate_shape().map_err(|_| bad())?;
        }
        if let Some(profile) = &self.profile {
            profile.validate_shape().map_err(|_| bad())?;
        }
        if let Some(photo) = self.photo {
            photo.validate_shape()?;
        }
        for lane in self.own_lanes.as_slice() {
            let head = &lane.head;
            head.validate_shape().map_err(|_| bad())?;
            if head.event_account != self.owner
                || lane.descriptor.owner_account != self.owner
                || lane.descriptor.peer_account != head.peer_account
                || lane.descriptor.generation == 0
            {
                return Err(bad());
            }
            if !lane
                .governance_heads
                .as_slice()
                .windows(2)
                .all(|p| p[0] < p[1])
                || !lane
                    .freeze_governance_ids
                    .as_slice()
                    .windows(2)
                    .all(|p| p[0] < p[1])
            {
                return Err(bad());
            }
            for opening in lane.freeze_openings.as_slice() {
                opening.validate_shape().map_err(|_| bad())?;
                if opening.lane_head.account_id != self.owner
                    || opening.lane_head.peer_account != head.peer_account
                    || opening.lane_head.device_id != head.device_id
                    || opening.lane_head.device_generation != head.device_generation
                    || !lane
                        .freeze_governance_ids
                        .as_slice()
                        .contains(&opening.revoke_governance_op_id)
                {
                    return Err(bad());
                }
            }
            let expected_cut = lane
                .freeze_openings
                .as_slice()
                .iter()
                .min_by_key(|opening| (opening.lane_head.lane_seq, opening.lane_head.event_id))
                .map(|opening| &opening.lane_head);
            if lane.cut_floor.as_ref() != expected_cut {
                return Err(bad());
            }
            if let Some(cut) = &lane.cut_floor
                && (!lane
                    .freeze_openings
                    .as_slice()
                    .iter()
                    .any(|opening| &opening.lane_head == cut)
                    || head.lane_seq > cut.lane_seq)
            {
                return Err(bad());
            }
            let mut previous = None;
            for (index, event) in lane.events.as_slice().iter().enumerate() {
                let body = &event.unsigned.id_body;
                if body.account_id != self.owner
                    || body.peer_account != head.peer_account
                    || body.author_device_id != head.device_id
                    || body.author_device_generation != head.device_generation
                    || body.lane_seq as usize != index + 1
                    || body.previous_event_id != previous
                    || derive_relationship_event_id(body).ok() != Some(event.unsigned.event_id)
                {
                    return Err(bad());
                }
                previous = Some(event.unsigned.event_id);
            }
            if previous != Some(head.event_id)
                || lane.events.as_slice().len() != head.lane_seq as usize
            {
                return Err(bad());
            }
        }
        if self.applied_checkpoint.is_some_and(|id| {
            !self
                .account_carry
                .as_slice()
                .iter()
                .any(|op| op.unsigned.operation_id == id)
        }) {
            return Err(bad());
        }
        // R is a requested-node summary, never an exported own lane or recovery authority.
        for contact in self.contacts.as_slice() {
            if let Some(provenance) = &contact.accepted
                && provenance.event_account == self.owner
                && !self.own_lanes.as_slice().iter().any(|lane| {
                    lane.events
                        .as_slice()
                        .iter()
                        .any(|event| event.unsigned.event_id == provenance.event_id)
                })
            {
                return Err(bad());
            }
        }
        for operation in self.account_carry.as_slice() {
            operation.validate_integrity().map_err(|_| bad())?;
            let body = &operation.unsigned.id_body;
            if body.account_id != self.owner
                || body.carrier_kind != crate::wire::DeviceOperationKind::DOMAIN_OPERATION
                || body.schema_version != 1
                || crate::codec::decode_canonical_body::<crate::domain::AccountOperationPayload>(
                    body.payload.as_slice(),
                )
                .is_err()
            {
                return Err(bad());
            }
        }
        Ok(())
    }
}
fn lane_key(lane: &ExportOwnLane) -> (AccountId, crate::ids::DeviceId, u32) {
    (
        lane.head.peer_account,
        lane.head.device_id,
        lane.head.device_generation,
    )
}

impl ExportOwnLane {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        for nested_0 in value.events.as_slice() {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
            own_lanes: BoundedVec::new(Vec::new()).unwrap(),
            account_carry: BoundedVec::new(Vec::new()).unwrap(),
            applied_checkpoint: None,
            origin_descriptors: BoundedVec::new(Vec::new()).unwrap(),
            ext: OpaqueExtensions::default(),
        }
    }
    #[test]
    fn own_requested_node_is_a_summary_while_own_acceptance_requires_signed_lane_evidence() {
        use crate::{
            ids::{FriendRequestId, ManifestId, RelationshipEventId},
            view::{ContactView, RelationshipEventProvenance},
            wire::ContactState,
        };
        let mut snapshot = empty();
        let requested = RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([2; 32]),
            event_account: snapshot.owner,
            author_manifest_id: ManifestId::from_bytes([3; 32]),
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
        };
        let contact = ContactView {
            version: WireVersion::new(),
            peer_account: AccountId::from_bytes([4; 32]),
            state: ContactState::PENDING,
            request_id: Some(FriendRequestId::from_bytes([5; 16])),
            requested: Some(requested.clone()),
            accepted: None,
            private_policy_operation_id: None,
        };
        snapshot.contacts = BoundedVec::new(vec![contact.clone()]).unwrap();
        assert!(encode_canonical_body(&snapshot).is_ok());
        snapshot.contacts = BoundedVec::new(vec![ContactView {
            state: ContactState::ACCEPTED,
            accepted: Some(requested),
            ..contact
        }])
        .unwrap();
        assert!(encode_canonical_body(&snapshot).is_err());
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
        snapshot.ext.unknown.push(2, vec![4, 5, 6]);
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
    fn bare_checkpoint_id_is_not_signed_carry() {
        let mut snapshot = empty();
        snapshot.applied_checkpoint = Some(OperationId::from_bytes([7; 32]));
        assert!(encode_canonical_body(&snapshot).is_err());
    }
    #[test]
    fn own_lane_head_without_original_predecessor_bytes_is_refused() {
        let mut snapshot = empty();
        let peer = AccountId::from_bytes([2; 32]);
        let device = crate::ids::DeviceId::from_bytes([3; 32]);
        let event_id = crate::ids::RelationshipEventId::from_bytes([4; 32]);
        let lane = ExportOwnLane {
            descriptor: RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: snapshot.owner,
                peer_account: peer,
                generation: 1,
            },
            head: TrustedRelationshipLaneHead {
                version: WireVersion::new(),
                event_account: snapshot.owner,
                peer_account: peer,
                device_id: device,
                device_generation: 1,
                lane_seq: 1,
                event_id,
            },
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
            freeze_openings: BoundedVec::new(Vec::new()).unwrap(),
            cut_floor: None,
            events: BoundedVec::new(Vec::new()).unwrap(),
        };
        snapshot.own_lanes = BoundedVec::new(vec![lane]).unwrap();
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
}
