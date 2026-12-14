//! Typed export data. Shape validity is not restored account authority.
use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, canonical_body,
        decode_canonical_body, private,
    },
    dm_history::DmHistoryEntry,
    document::RelationshipDocumentIdBody,
    governance::SignedOp,
    ids::{AccountId, OperationId, RoomId},
    profile_avatar::ProfileAvatarBlobRef,
    relationship_policy::PrivateRelationshipPolicyPayload,
    view::{ProfileView, SpaceDirectoryViews},
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const ACCOUNT_STATE_EXPORT_SCHEMA: u32 = 1;

crate::codec::extensions! {
    /// Optional fields of an account-state export, inside the encrypted backup.
    pub struct AccountStateExportExt {
        /// #64: when the producing device sealed this export (its wall clock, milliseconds),
        /// shown before a restore; never compared with another device's clock.
        2 => created_at_ms: u64,
        /// #181: each friend's last known display name, by account, so a restored account
        /// lists its friends by name before their signed profile cards arrive. Display data
        /// only, at most [`MAX_EXPORT_CONTACT_NAME_BYTES`] in all.
        6 => contact_names: BoundedVec<ExportContactName, { crate::limits::MAX_RELATIONSHIP_PEERS }>,
        /// BKP-03: when each ignored request was ignored, by account, one per IGNORED contact,
        /// so a restored account keeps the ignore in force -- a new request inside its
        /// cooldown is filed with it -- without the old request itself.
        8 => ignores: BoundedVec<ExportIgnore, { crate::limits::MAX_RELATIONSHIP_ROWS }>,
        /// BKP-03: the owner's own root-signed backup-buddy statements, one per friend, so a
        /// restored device lists its buddies at once. Each is verified again on adoption.
        10 => buddy_trust: BoundedVec<
            crate::account_backup_buddy::SignedBackupTrust,
            { crate::limits::MAX_RELATIONSHIP_PEERS },
        >,
        /// 0.0.3 review B1: friendship bundles (signed relationship history) the sealer had to
        /// leave out to fit the copy, so an import can say the copy is incomplete. Absent when
        /// every bundle fit.
        12 => omitted_relationships: u32,
    }
}

/// BKP-03: an ignored account and the signed time of its ignore; never friendship authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportIgnore {
    pub account_id: AccountId,
    pub ignored_at_ms: u64,
}

/// BKP-03: the encoded bytes all [`AccountStateExportExt::ignores`] may take: an account and
/// a varint time each.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_EXPORT_IGNORE_BYTES: usize = crate::limits::MAX_RELATIONSHIP_ROWS * (32 + 10) + 8;

/// BKP-03: the encoded bytes all [`AccountStateExportExt::buddy_trust`] may take: one signed
/// statement (about 140 bytes) per friend.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_EXPORT_BUDDY_TRUST_BYTES: usize = crate::limits::MAX_RELATIONSHIP_PEERS * 160;

/// #181: the encoded bytes all [`AccountStateExportExt::contact_names`] may take: about 45
/// bytes a friend with a typical name (32-byte account, length, name), so every friend of a
/// full list at typical lengths, and the most recently active ones beyond.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_EXPORT_CONTACT_NAME_BYTES: usize = crate::limits::MAX_RELATIONSHIP_PEERS * 64;

/// #181: a friend's last known display name; never friendship authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportContactName {
    pub account_id: AccountId,
    pub display_name: BoundedString<{ crate::limits::DISPLAY_NAME_BYTES }>,
}
// Leaves envelope, nonce/tag and future envelope room inside the single-file ceiling.
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_STATE_EXPORT_BYTES: usize =
    crate::account_backup::MAX_ACCOUNT_BACKUP_BYTES - 1024;
/// bound: live -- one head per live lane of a live pair; frozen lanes of removed generations
/// are pruned whole (ADR 0065) and retired pairs carry no heads.
pub const MAX_EXPORT_RELATIONSHIPS: usize = crate::limits::TRUSTED_RELATIONSHIP_LANE_HEADS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportNickname {
    pub account_id: AccountId,
    pub nickname: BoundedString<256>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSpacePreference {
    pub room_id: RoomId,
    /// 0 = default, 1 = all, 2 = mentions, 3 = muted; a higher level is a newer build's, and
    /// the export naming it is unknown to this build.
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
    pub nicknames: BoundedVec<ExportNickname, { crate::limits::MAX_RELATIONSHIP_PEERS }>,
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
/// A recovery-list entry is intent and display metadata, never friendship authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportContact {
    pub peer_account: AccountId,
    pub state: crate::wire::ContactState,
    pub request_id: Option<crate::ids::FriendRequestId>,
}
impl From<&crate::view::ContactView> for ExportContact {
    fn from(contact: &crate::view::ContactView) -> Self {
        Self {
            peer_account: contact.peer_account,
            state: contact.state,
            request_id: contact.request_id,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOmissions {
    pub account_records: u32,
    pub preferences: u32,
    pub metadata: u32,
}
/// Both directions' original signed records, including the out-of-lane request node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRelationship {
    pub descriptor: RelationshipDocumentIdBody,
    pub records: crate::relationship_publication::RelationshipDocumentRecords,
    pub peer_governance: BoundedVec<
        crate::governance::GovernanceEnvelope,
        { crate::limits::GOVERNANCE_OPERATIONS_CEILING },
    >,
    pub peer_manifests: BoundedVec<
        crate::manifest::DeviceManifest,
        { crate::limits::GOVERNANCE_OPERATIONS_CEILING + 1 },
    >,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStateExport {
    pub version: WireVersion,
    pub owner: AccountId,
    pub profile: Option<ProfileView>,
    pub photo: Option<ProfileAvatarBlobRef>,
    /// Every live relationship row can be one: friends, the user's own pending requests and
    /// ignored, blocked or ended rows not yet retired, which may overshoot the friend slots
    /// after a sibling race; the export never fails on the count.
    pub contacts: BoundedVec<ExportContact, { crate::limits::MAX_RELATIONSHIP_ROWS }>,
    pub contact_reachability:
        BoundedVec<ExportContactReachability, { crate::limits::MAX_RELATIONSHIP_ROWS }>,
    pub blocks: BoundedVec<ExportBlock, 65536>,
    pub spaces: SpaceDirectoryViews,
    pub preferences: ExportPreferences,
    pub relationships: BoundedVec<ExportRelationship, MAX_EXPORT_RELATIONSHIPS>,
    /// Applied account checkpoint and its current account-core records. Own device/root
    /// authority still comes from recovery, never from this payload.
    pub account_carry: BoundedVec<SignedOp, 65536>,
    pub applied_checkpoint: Option<OperationId>,
    pub omitted: ExportOmissions,
    pub origin_descriptors: BoundedVec<crate::governance::DocumentIdBody, 65536>,
    pub ext: AccountStateExportExt,
}
fn bad() -> CanonicalShapeError {
    CanonicalShapeError::new("invalid account-state export")
}
/// Every domain payload an account document may carry: ordinary account operations and the
/// private relationship policies (blocks, ignores) that travel in the same core.
fn known_domain_payload(payload: &[u8]) -> bool {
    decode_canonical_body::<crate::domain::AccountOperationPayload>(payload).is_ok()
        || decode_canonical_body::<PrivateRelationshipPolicyPayload>(payload).is_ok()
}
impl private::Sealed for AccountStateExport {}
impl CanonicalBody for AccountStateExport {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        for relationship in value.relationships.as_slice() {
            for operation in relationship.peer_governance.as_slice() {
                crate::codec::validate_nested_body(operation)?;
            }
            for manifest in relationship.peer_manifests.as_slice() {
                crate::codec::validate_nested_body(manifest)?;
            }
        }
        for nested_1 in value.account_carry.as_slice() {
            crate::codec::validate_nested_body(nested_1)?;
        }
        for statement in value
            .ext
            .buddy_trust
            .as_ref()
            .map_or(&[][..], |v| v.as_slice())
        {
            crate::codec::validate_nested_body(statement)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "account-state-export-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = MAX_ACCOUNT_STATE_EXPORT_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = 4096
        + MAX_EXPORT_CONTACT_NAME_BYTES
        + MAX_EXPORT_IGNORE_BYTES
        + MAX_EXPORT_BUDDY_TRUST_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if let Some(field) = self.preferences.ext.unknown.critical() {
            return Err(CanonicalShapeError::from_unknown(
                crate::codec::UnknownPart::CriticalField(field),
            ));
        }
        // A notification level a newer build added makes the export one only it reads.
        if let Some(space) = self
            .preferences
            .spaces
            .as_slice()
            .iter()
            .find(|space| space.notification > 3)
        {
            return Err(CanonicalShapeError::unknown(u16::from(space.notification)));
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
            || !self
                .relationships
                .as_slice()
                .windows(2)
                .all(|p| p[0].descriptor.peer_account < p[1].descriptor.peer_account)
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
            if contact.peer_account == self.owner
                || contact.peer_account.as_bytes() == &[0; 32]
                || contact
                    .request_id
                    .is_some_and(|id| id.as_bytes() == &[0; 16])
            {
                return Err(bad());
            }
        }
        if let Some(names) = &self.ext.contact_names
            && (!names
                .as_slice()
                .windows(2)
                .all(|p| p[0].account_id < p[1].account_id)
                || names.as_slice().iter().any(|name| {
                    name.account_id == self.owner || name.display_name.as_str().is_empty()
                }))
        {
            return Err(bad());
        }
        // BKP-03: one ignore per IGNORED contact, sorted by account.
        if let Some(ignores) = &self.ext.ignores
            && (!ignores
                .as_slice()
                .windows(2)
                .all(|p| p[0].account_id < p[1].account_id)
                || ignores.as_slice().iter().any(|ignore| {
                    !self
                        .contacts
                        .as_slice()
                        .binary_search_by_key(&ignore.account_id, |contact| contact.peer_account)
                        .is_ok_and(|index| {
                            self.contacts.as_slice()[index].state
                                == crate::wire::ContactState::IGNORED
                        })
                }))
        {
            return Err(bad());
        }
        // BKP-03: only the owner's own statements, one per friend, sorted by friend.
        if let Some(statements) = &self.ext.buddy_trust {
            if !statements
                .as_slice()
                .windows(2)
                .all(|p| p[0].unsigned.grantee < p[1].unsigned.grantee)
            {
                return Err(bad());
            }
            for statement in statements.as_slice() {
                statement.validate_shape().map_err(|_| bad())?;
                if statement.unsigned.grantor != self.owner {
                    return Err(bad());
                }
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
        for relationship in self.relationships.as_slice() {
            let descriptor = &relationship.descriptor;
            if !self
                .contacts
                .as_slice()
                .binary_search_by_key(&descriptor.peer_account, |contact| contact.peer_account)
                .is_ok_and(|index| {
                    self.contacts.as_slice()[index].state == crate::wire::ContactState::ACCEPTED
                })
            {
                return Err(bad());
            }
            if descriptor.owner_account != self.owner
                || descriptor.peer_account == self.owner
                || descriptor.generation != 1
            {
                return Err(bad());
            }
            for record in relationship.records.as_slice() {
                record
                    .validate_for_descriptor(descriptor)
                    .map_err(|_| bad())?;
            }
            if relationship
                .peer_governance
                .as_slice()
                .iter()
                .any(|operation| operation.unsigned.id_body.account_id != descriptor.peer_account)
                || relationship
                    .peer_manifests
                    .as_slice()
                    .iter()
                    .any(|manifest| manifest.id_body.account_id != descriptor.peer_account)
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
        for operation in self.account_carry.as_slice() {
            operation.validate_integrity().map_err(|_| bad())?;
            let body = &operation.unsigned.id_body;
            if body.account_id != self.owner
                || body.carrier_kind != crate::wire::DeviceOperationKind::DOMAIN_OPERATION
                || body.schema_version != 1
                || !known_domain_payload(body.payload.as_slice())
            {
                return Err(bad());
            }
        }
        Ok(())
    }
}
/// The payload schema of a history part of an account backup file (owner decision
/// 2026-12-05): the account's own DM history, sealed in parts after the state part.
pub const ACCOUNT_HISTORY_EXPORT_SCHEMA: u32 = 2;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_HISTORY_PART_ENTRIES: usize = 1 << 20;

/// One part of the account's own DM history in a backup file: rows of the sealing device's
/// history log in log order, each as a sibling's history sync carries it (text, edits,
/// deletes, reactions, reads, pins, polls, mini app updates; files by reference only, their
/// bytes are fetched again). Parts are numbered from 0 and the last one says so; every part of
/// one file is sealed under the state part's backup version. Never friendship authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHistoryPart {
    pub version: WireVersion,
    pub owner: AccountId,
    /// When the sealing device read its log (its wall clock, milliseconds): the history covers
    /// every conversation up to here.
    pub exported_at_ms: u64,
    pub index: u32,
    pub last: bool,
    pub entries: BoundedVec<DmHistoryEntry, MAX_ACCOUNT_HISTORY_PART_ENTRIES>,
    pub ext: OpaqueExtensions,
}

impl AccountHistoryPart {
    /// A part names its owner, holds at least one row, and its rows rise in log order.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let entries = self.entries.as_slice();
        if self.owner.as_bytes() == &[0; 32]
            || entries.is_empty()
            || entries
                .iter()
                .any(|entry| entry.peer.as_bytes() == &[0; 32])
            || !entries.windows(2).all(|pair| pair[0].seq < pair[1].seq)
        {
            return Err(CanonicalShapeError::new("invalid account-history-part-v1"));
        }
        Ok(())
    }
}

canonical_body!(
    AccountHistoryPart,
    "account-history-part-v1",
    MAX_ACCOUNT_STATE_EXPORT_BYTES,
    AccountHistoryPart::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);

#[cfg(test)]
#[path = "account_state_export_tests.rs"]
mod tests;
