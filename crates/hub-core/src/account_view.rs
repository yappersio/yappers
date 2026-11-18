//! Canonical account-view checkpoints and complete evidence frontiers.

use crate::codec::canonical_body;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalShapeError, CanonicalWireError, encode_canonical_body},
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    domains::IdentifierDomain,
    governance::{ScopeIdBody, derive_scope_id},
    ids::{
        AccountId, AccountViewCheckpointId, DocumentId, GovernanceOpId, OperationId,
        RelationshipEventId,
    },
    limits::{
        ACCOUNT_DOCUMENT_FRONTIERS_, ACCOUNT_EVIDENCE_FRONTIER_BYTES,
        ACCOUNT_VIEW_CHECKPOINT_BYTES, ACCOUNT_VIEW_SNAPSHOT_BYTES, GOVERNANCE_HEADS_PARENTS,
        MAX_RELATIONSHIP_PEERS, MAX_RETAINED_RELATIONSHIP_PEERS, TRUSTED_RELATIONSHIP_LANE_HEADS,
    },
    manifest::DeviceManifest,
    peer_governance::PeerGovernanceFrontier,
    view::{
        ContactView, ProfileView, SpaceDirectoryViews, TrustedRelationshipLaneHead,
        TrustedSourceHeads, validate_space_directory_views,
    },
    wire::{ContactState, WireVersion},
};

pub type TrustedRelationshipLaneHeads =
    BoundedVec<TrustedRelationshipLaneHead, TRUSTED_RELATIONSHIP_LANE_HEADS>;
pub type ContactViews = BoundedVec<ContactView, MAX_RELATIONSHIP_PEERS>;
pub type AccountGovernanceHeads = BoundedVec<GovernanceOpId, GOVERNANCE_HEADS_PARENTS>;
pub type AccountDocumentFrontiers =
    BoundedVec<AccountDocumentFrontier, ACCOUNT_DOCUMENT_FRONTIERS_>;
pub type AccountPeerGovernanceFrontiers =
    BoundedVec<PeerGovernanceFrontier, { crate::limits::MAX_RETAINED_RELATIONSHIP_PEERS }>;

/// One device-local account-view row (WF-28): stored and reduced on this device, never sent as a
/// wire body. The applied account checkpoint leaves the device only as the `AccountStateExport`
/// checkpoint operation it names, and its generation as the pairing bootstrap's W2 value; neither
/// is carried in this body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub manifest: DeviceManifest,
    pub source_heads: TrustedSourceHeads,
    pub relationship_heads: TrustedRelationshipLaneHeads,
    pub profile: Option<ProfileView>,
    pub contacts: ContactViews,
    pub space_directory: SpaceDirectoryViews,
}

/// One device-local view snapshot (WF-28): a store row, not a wire body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewSnapshot {
    pub version: WireVersion,
    pub view_id: AccountViewCheckpointId,
    pub id_body: AccountViewIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountDocumentFrontier {
    pub document_id: DocumentId,
    pub descriptor: SyncDocumentDescriptor,
    pub revision: u64,
    pub heads: SyncHeads,
}

/// One device-local evidence frontier (WF-28): a store row, not a wire body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountEvidenceFrontier {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub governance_heads: AccountGovernanceHeads,
    pub source_heads: TrustedSourceHeads,
    pub documents: AccountDocumentFrontiers,
    pub peer_governance: AccountPeerGovernanceFrontiers,
}

/// One device-local view checkpoint (WF-28): a store row, not a wire body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewCheckpoint {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub frontier: AccountEvidenceFrontier,
    pub snapshot: AccountViewSnapshot,
}

/// The per-account half of a per-peer account view (P-2): everything a peer row does not hold.
///
/// Device-local and never a wire body. [`Self::local_dep`] is the hash of the local governance
/// heads and the trusted manifest-id set: every peer row is rebuilt when it moves, because lane
/// validation and freezes read both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewHeader {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub manifest: DeviceManifest,
    pub source_heads: TrustedSourceHeads,
    pub governance_heads: AccountGovernanceHeads,
    pub profile: Option<ProfileView>,
    pub space_directory: SpaceDirectoryViews,
    /// The frontiers of the account's non-relationship documents, in document order.
    pub documents: AccountDocumentFrontiers,
    pub local_dep: [u8; 32],
}

/// The retirement frontier of one peer, bounded as [`crate::view::AccountReduction`] consumes it.
pub type AccountViewRetirementFrontier = BoundedVec<RelationshipEventId, 32>;

/// One peer's half of a per-peer account view (P-2): its contact, lane heads, relationship
/// document frontier, peer-governance frontier, retirement and policy identity.
///
/// Device-local and never a wire body. `row_hash` covers every other field, and the state row's
/// `peers_acc` sums the row hashes so a cold fold load can check the set it read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewPeerRow {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub peer_account: AccountId,
    pub contact: Option<ContactView>,
    pub relationship_heads: TrustedRelationshipLaneHeads,
    pub document: Option<AccountDocumentFrontier>,
    pub peer_governance: Option<PeerGovernanceFrontier>,
    pub retired: Option<OperationId>,
    pub retirement_frontier: AccountViewRetirementFrontier,
    pub pending_inbound: bool,
    pub policy_digest: [u8; 32],
    pub row_hash: [u8; 32],
}

/// The body `row_hash` covers: [`AccountViewPeerRow`] without its own hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct AccountViewPeerRowBody {
    version: WireVersion,
    account_id: AccountId,
    peer_account: AccountId,
    contact: Option<ContactView>,
    relationship_heads: TrustedRelationshipLaneHeads,
    document: Option<AccountDocumentFrontier>,
    peer_governance: Option<PeerGovernanceFrontier>,
    retired: Option<OperationId>,
    retirement_frontier: AccountViewRetirementFrontier,
    pending_inbound: bool,
    policy_digest: [u8; 32],
}

impl AccountViewPeerRow {
    /// The canonical body `row_hash` hashes, without the hash itself.
    fn hash_body(&self) -> AccountViewPeerRowBody {
        AccountViewPeerRowBody {
            version: self.version,
            account_id: self.account_id,
            peer_account: self.peer_account,
            contact: self.contact.clone(),
            relationship_heads: self.relationship_heads.clone(),
            document: self.document.clone(),
            peer_governance: self.peer_governance.clone(),
            retired: self.retired,
            retirement_frontier: self.retirement_frontier.clone(),
            pending_inbound: self.pending_inbound,
            policy_digest: self.policy_digest,
        }
    }

    /// Recomputes the row hash this row must carry.
    #[must_use]
    pub fn derive_row_hash(&self) -> [u8; 32] {
        match encode_canonical_body(&self.hash_body()) {
            Ok(bytes) => blake3::derive_key("hub.account-view-peer-row.v1", &bytes),
            Err(_) => [u8::MAX; 32],
        }
    }

    /// Whether this row is a live friend slot as [`AccountViewIdBody`] counts it.
    #[must_use]
    pub fn is_live_friend_slot(&self) -> bool {
        if self.retired.is_some() {
            return false;
        }
        self.contact.as_ref().is_some_and(|contact| {
            contact.state == ContactState::ACCEPTED
                || contact.state == ContactState::PENDING
                    && contact
                        .requested
                        .as_ref()
                        .is_some_and(|request| request.event_account == self.account_id)
        })
    }
}

/// One account's per-peer view state (P-2): the publication revision, the two touch counters,
/// the counters the cross-peer limits read, and the root the rows materialise to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountViewState {
    pub version: WireVersion,
    pub account_id: AccountId,
    /// Bumped by every committed row publication.
    pub view_revision: u64,
    /// Bumped only by an account-wide touch; the header's compare-and-swap.
    pub account_touch: u64,
    /// Bumped by every peer touch, so a cold fold knows its rows are stale.
    pub dirty_sequence: u64,
    pub contact_count: u32,
    pub lane_head_count: u32,
    pub live_friend_slots: u32,
    pub pending_inbound_count: u32,
    pub peer_count: u32,
    pub header_hash: [u8; 32],
    /// The header's `local_dep` the peer rows were built against.
    pub local_dep: [u8; 32],
    pub peers_acc: [u8; 32],
    pub view_root: [u8; 32],
}

impl AccountViewState {
    /// The state of an account with no published rows.
    #[must_use]
    pub fn empty(account_id: AccountId) -> Self {
        Self {
            version: WireVersion::new(),
            account_id,
            view_revision: 0,
            account_touch: 0,
            dirty_sequence: 0,
            contact_count: 0,
            lane_head_count: 0,
            live_friend_slots: 0,
            pending_inbound_count: 0,
            peer_count: 0,
            header_hash: [0; 32],
            local_dep: [0; 32],
            peers_acc: [0; 32],
            view_root: derive_view_root(&[0; 32], &[0; 32]),
        }
    }
}

/// The header hash a [`AccountViewHeader`] names in the state row.
#[must_use]
pub fn derive_account_view_header_hash(header: &AccountViewHeader) -> [u8; 32] {
    match encode_canonical_body(header) {
        Ok(bytes) => blake3::derive_key("hub.account-view-header.v1", &bytes),
        Err(_) => [u8::MAX; 32],
    }
}

/// The wrapping 256-bit sum that lets a cold fold check the peer rows it read.
#[must_use]
pub fn wrapping_add_256(left: [u8; 32], right: [u8; 32]) -> [u8; 32] {
    let mut sum = [0_u8; 32];
    let mut carry = 0_u16;
    for index in (0..32).rev() {
        let value = u16::from(left[index]) + u16::from(right[index]) + carry;
        sum[index] = value as u8;
        carry = value >> 8;
    }
    sum
}

/// [`wrapping_add_256`]'s inverse, for subtract-old add-new.
#[must_use]
pub fn wrapping_sub_256(left: [u8; 32], right: [u8; 32]) -> [u8; 32] {
    let mut difference = [0_u8; 32];
    let mut borrow = 0_i16;
    for index in (0..32).rev() {
        let value = i16::from(left[index]) - i16::from(right[index]) - borrow;
        if value < 0 {
            difference[index] = (value + 256) as u8;
            borrow = 1;
        } else {
            difference[index] = value as u8;
            borrow = 0;
        }
    }
    difference
}

/// The view root of a header hash and the peer-hash sum: what receipts and the pairing-ready row
/// name in place of a whole-snapshot id.
#[must_use]
pub fn derive_view_root(header_hash: &[u8; 32], peers_acc: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-root.v1");
    hasher.update(header_hash);
    hasher.update(peers_acc);
    *hasher.finalize().as_bytes()
}

/// Conservative room for one complete legal pair, its contact and document.
/// This is an encoding check only; the Store separately requires a trusted
/// projection and checks its evidence revision in the admission transaction.
pub fn relationship_growth_fits_encoding(checkpoint: &AccountViewCheckpoint) -> bool {
    let snapshot_growth = 64 * crate::limits::TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES
        + crate::limits::CONTACT_VIEW_BYTES
        + 32;
    let frontier_growth = crate::limits::DOCUMENT_SYNC_HEADS * 32 + 2 * 1024;
    let Ok(snapshot) = crate::codec::encode_canonical_body(&checkpoint.snapshot) else {
        return false;
    };
    let Ok(frontier) = crate::codec::encode_canonical_body(&checkpoint.frontier) else {
        return false;
    };
    let Ok(all) = crate::codec::encode_canonical_body(checkpoint) else {
        return false;
    };
    snapshot.len().saturating_add(snapshot_growth)
        < crate::limits::RELATIONSHIP_SNAPSHOT_ADMISSION_BYTES
        && frontier.len().saturating_add(frontier_growth)
            <= crate::limits::ACCOUNT_EVIDENCE_FRONTIER_BYTES
        && all.len().saturating_add(snapshot_growth + frontier_growth)
            <= crate::limits::ACCOUNT_VIEW_CHECKPOINT_BYTES
}

impl AccountViewIdBody {
    pub fn validate_shape(&self) -> Result<(), AccountViewError> {
        self.manifest
            .validate_integrity()
            .map_err(|_| AccountViewError::InvalidManifest)?;
        if self.manifest.id_body.account_id != self.account_id {
            return Err(AccountViewError::AccountMismatch);
        }
        validate_source_heads(&self.source_heads)?;
        if !self
            .relationship_heads
            .as_slice()
            .windows(2)
            .all(|pair| relationship_selector(&pair[0]) < relationship_selector(&pair[1]))
        {
            return Err(AccountViewError::RelationshipHeadsNotSortedUnique);
        }
        for head in self.relationship_heads.as_slice() {
            head.validate_shape()
                .map_err(|_| AccountViewError::InvalidRelationshipHead)?;
            if head.event_account != self.account_id && head.peer_account != self.account_id {
                return Err(AccountViewError::AccountMismatch);
            }
        }
        if let Some(profile) = &self.profile {
            profile
                .validate_shape()
                .map_err(|_| AccountViewError::InvalidProfile)?;
        }
        if !self
            .contacts
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].peer_account < pair[1].peer_account)
        {
            return Err(AccountViewError::ContactsNotSortedUnique);
        }
        for contact in self.contacts.as_slice() {
            if contact.peer_account == self.account_id {
                return Err(AccountViewError::AccountMismatch);
            }
            contact
                .validate_shape()
                .map_err(|_| AccountViewError::InvalidContact)?;
            let requested_account = contact.requested.as_ref().map(|value| value.event_account);
            let accepted_account = contact.accepted.as_ref().map(|value| value.event_account);
            if requested_account.is_some_and(|account| {
                account != self.account_id && account != contact.peer_account
            }) || accepted_account.is_some_and(|account| {
                account != self.account_id && account != contact.peer_account
            }) || accepted_account.is_some() && requested_account == accepted_account
            {
                return Err(AccountViewError::InvalidContactProvenance);
            }
        }
        validate_space_directory_views(&self.space_directory)
            .map_err(|_| AccountViewError::InvalidSpaceDirectory)
    }
}

impl AccountViewSnapshot {
    pub fn validate_integrity(&self) -> Result<(), AccountViewError> {
        self.id_body.validate_shape()?;
        if derive_account_view_id(&self.id_body)? != self.view_id {
            return Err(AccountViewError::ViewIdMismatch);
        }
        Ok(())
    }
}

impl AccountDocumentFrontier {
    pub fn validate_shape(&self, account_id: AccountId) -> Result<(), AccountViewError> {
        if self.revision == 0 || !strictly_sorted(self.heads.as_slice()) {
            return Err(AccountViewError::InvalidDocumentFrontier);
        }
        let document_id =
            self.descriptor
                .derive_document_id()
                .map_err(|error| match error.unknown_kind() {
                    Some(kind) => AccountViewError::UnknownDescriptorKind(kind),
                    None => AccountViewError::InvalidDocumentFrontier,
                })?;
        if document_id != self.document_id {
            return Err(AccountViewError::InvalidDocumentFrontier);
        }
        if let Some(account) = self.descriptor.account.as_ref() {
            let expected_scope = derive_scope_id(&ScopeIdBody::account(account_id))
                .map_err(|_| AccountViewError::InvalidDocumentFrontier)?;
            if account.scope_id != expected_scope {
                return Err(AccountViewError::AccountMismatch);
            }
        } else if self
            .descriptor
            .relationship
            .as_ref()
            .is_none_or(|relationship| relationship.owner_account != account_id)
        {
            return Err(AccountViewError::AccountMismatch);
        }
        Ok(())
    }
}

impl AccountEvidenceFrontier {
    pub fn validate_shape(&self) -> Result<(), AccountViewError> {
        if !strictly_sorted(self.governance_heads.as_slice()) {
            return Err(AccountViewError::GovernanceHeadsNotSortedUnique);
        }
        validate_source_heads(&self.source_heads)?;
        if !self
            .documents
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].document_id < pair[1].document_id)
        {
            return Err(AccountViewError::DocumentsNotSortedUnique);
        }
        for document in self.documents.as_slice() {
            document.validate_shape(self.account_id)?;
        }
        if !self
            .peer_governance
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].peer_account < pair[1].peer_account)
        {
            return Err(AccountViewError::PeerGovernanceNotSortedUnique);
        }
        for frontier in self.peer_governance.as_slice() {
            frontier
                .validate_shape()
                .map_err(|_| AccountViewError::InvalidPeerGovernance)?;
            if frontier.local_account != self.account_id {
                return Err(AccountViewError::AccountMismatch);
            }
        }
        for peer in self.documents.as_slice().iter().filter_map(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .map(|descriptor| descriptor.peer_account)
        }) {
            if self
                .peer_governance
                .as_slice()
                .binary_search_by_key(&peer, |frontier| frontier.peer_account)
                .is_err()
            {
                return Err(AccountViewError::MissingPeerGovernance);
            }
        }
        Ok(())
    }
}

impl AccountViewCheckpoint {
    pub fn validate_integrity(&self) -> Result<(), AccountViewError> {
        self.frontier.validate_shape()?;
        self.snapshot.validate_integrity()?;
        if self.frontier.account_id != self.account_id
            || self.snapshot.id_body.account_id != self.account_id
            || self.frontier.source_heads != self.snapshot.id_body.source_heads
            || self.frontier.governance_heads.as_slice()
                != self
                    .snapshot
                    .id_body
                    .manifest
                    .id_body
                    .governance_heads
                    .as_slice()
        {
            return Err(AccountViewError::AccountMismatch);
        }
        let document_peers = self
            .frontier
            .documents
            .as_slice()
            .iter()
            .filter_map(|document| {
                document
                    .descriptor
                    .relationship
                    .as_ref()
                    .map(|descriptor| descriptor.peer_account)
            })
            .collect::<BTreeSet<_>>();
        let peer_frontiers = self
            .frontier
            .peer_governance
            .as_slice()
            .iter()
            .map(|frontier| frontier.peer_account)
            .collect::<BTreeSet<_>>();
        if !document_peers.is_subset(&peer_frontiers)
            || self
                .snapshot
                .id_body
                .relationship_heads
                .as_slice()
                .iter()
                .any(|head| {
                    let peer = if head.event_account == self.account_id {
                        head.peer_account
                    } else {
                        head.event_account
                    };
                    !document_peers.contains(&peer)
                })
            || self
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .filter(|contact| contact.requested.is_some())
                .any(|contact| {
                    !document_peers.contains(&contact.peer_account)
                        || !peer_frontiers.contains(&contact.peer_account)
                })
        {
            return Err(AccountViewError::IncompleteRelationshipEvidence);
        }
        Ok(())
    }
}

impl AccountViewHeader {
    pub fn validate_shape(&self) -> Result<(), AccountViewError> {
        self.manifest
            .validate_integrity()
            .map_err(|_| AccountViewError::InvalidManifest)?;
        if self.manifest.id_body.account_id != self.account_id {
            return Err(AccountViewError::AccountMismatch);
        }
        validate_source_heads(&self.source_heads)?;
        if !strictly_sorted(self.governance_heads.as_slice()) {
            return Err(AccountViewError::GovernanceHeadsNotSortedUnique);
        }
        if let Some(profile) = &self.profile {
            profile
                .validate_shape()
                .map_err(|_| AccountViewError::InvalidProfile)?;
        }
        validate_space_directory_views(&self.space_directory)
            .map_err(|_| AccountViewError::InvalidSpaceDirectory)?;
        if !self
            .documents
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].document_id < pair[1].document_id)
        {
            return Err(AccountViewError::DocumentsNotSortedUnique);
        }
        for document in self.documents.as_slice() {
            if document.descriptor.relationship.is_some() {
                return Err(AccountViewError::InvalidDocumentFrontier);
            }
            document.validate_shape(self.account_id)?;
        }
        Ok(())
    }
}

impl AccountViewPeerRow {
    pub fn validate_shape(&self) -> Result<(), AccountViewError> {
        if self.account_id == self.peer_account {
            return Err(AccountViewError::AccountMismatch);
        }
        if let Some(contact) = &self.contact {
            if contact.peer_account != self.peer_account {
                return Err(AccountViewError::AccountMismatch);
            }
            contact
                .validate_shape()
                .map_err(|_| AccountViewError::InvalidContact)?;
            let requested_account = contact.requested.as_ref().map(|value| value.event_account);
            let accepted_account = contact.accepted.as_ref().map(|value| value.event_account);
            if requested_account
                .is_some_and(|account| account != self.account_id && account != self.peer_account)
                || accepted_account.is_some_and(|account| {
                    account != self.account_id && account != self.peer_account
                })
                || accepted_account.is_some() && requested_account == accepted_account
            {
                return Err(AccountViewError::InvalidContactProvenance);
            }
        }
        if !self
            .relationship_heads
            .as_slice()
            .windows(2)
            .all(|pair| relationship_selector(&pair[0]) < relationship_selector(&pair[1]))
        {
            return Err(AccountViewError::RelationshipHeadsNotSortedUnique);
        }
        for head in self.relationship_heads.as_slice() {
            head.validate_shape()
                .map_err(|_| AccountViewError::InvalidRelationshipHead)?;
            let (owner, peer) = if head.event_account == self.account_id {
                (head.event_account, head.peer_account)
            } else {
                (head.peer_account, head.event_account)
            };
            if owner != self.account_id || peer != self.peer_account {
                return Err(AccountViewError::AccountMismatch);
            }
        }
        if let Some(document) = &self.document {
            let Some(descriptor) = document.descriptor.relationship.as_ref() else {
                return Err(AccountViewError::InvalidDocumentFrontier);
            };
            if descriptor.owner_account != self.account_id
                || descriptor.peer_account != self.peer_account
            {
                return Err(AccountViewError::AccountMismatch);
            }
            document.validate_shape(self.account_id)?;
        }
        if let Some(frontier) = &self.peer_governance
            && (frontier.local_account != self.account_id
                || frontier.peer_account != self.peer_account)
        {
            return Err(AccountViewError::AccountMismatch);
        }
        if !strictly_sorted(self.retirement_frontier.as_slice()) {
            return Err(AccountViewError::RelationshipHeadsNotSortedUnique);
        }
        if self.row_hash != self.derive_row_hash() {
            return Err(AccountViewError::PeerRowHashMismatch);
        }
        Ok(())
    }
}

impl AccountViewState {
    pub fn validate_shape(&self) -> Result<(), AccountViewError> {
        let limit = u32::try_from(MAX_RELATIONSHIP_PEERS).unwrap_or(u32::MAX);
        if self.contact_count > limit
            || self.live_friend_slots > limit
            || self.pending_inbound_count > limit
            || self.peer_count > u32::try_from(MAX_RETAINED_RELATIONSHIP_PEERS).unwrap_or(u32::MAX)
            || self.lane_head_count
                > u32::try_from(TRUSTED_RELATIONSHIP_LANE_HEADS).unwrap_or(u32::MAX)
        {
            return Err(AccountViewError::InvalidStateCounters);
        }
        if self.view_root != derive_view_root(&self.header_hash, &self.peers_acc) {
            return Err(AccountViewError::ViewRootMismatch);
        }
        Ok(())
    }
}

pub fn derive_account_view_id(
    body: &AccountViewIdBody,
) -> Result<AccountViewCheckpointId, CanonicalWireError> {
    let bytes = encode_canonical_body(body)?;
    Ok(AccountViewCheckpointId::from_bytes(blake3::derive_key(
        IdentifierDomain::AccountViewCheckpoint.as_str(),
        &bytes,
    )))
}

fn validate_source_heads(heads: &TrustedSourceHeads) -> Result<(), AccountViewError> {
    if !heads.as_slice().windows(2).all(|pair| {
        (pair[0].device_id, pair[0].device_generation)
            < (pair[1].device_id, pair[1].device_generation)
    }) {
        return Err(AccountViewError::SourceHeadsNotSortedUnique);
    }
    for head in heads.as_slice() {
        head.validate_shape()
            .map_err(|_| AccountViewError::InvalidSourceHead)?;
    }
    Ok(())
}

fn relationship_selector(
    head: &TrustedRelationshipLaneHead,
) -> (AccountId, AccountId, crate::ids::DeviceId, u32) {
    (
        head.event_account,
        head.peer_account,
        head.device_id,
        head.device_generation,
    )
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountViewError {
    #[error("account-view component belongs to another account")]
    AccountMismatch,
    #[error("device manifest is invalid")]
    InvalidManifest,
    #[error("source head is invalid")]
    InvalidSourceHead,
    #[error("source heads are not sorted and unique")]
    SourceHeadsNotSortedUnique,
    #[error("relationship head is invalid")]
    InvalidRelationshipHead,
    #[error("relationship heads are not sorted and unique")]
    RelationshipHeadsNotSortedUnique,
    #[error("profile is invalid")]
    InvalidProfile,
    #[error("contact is invalid")]
    InvalidContact,
    #[error("contact provenance is outside or duplicates its account pair")]
    InvalidContactProvenance,
    #[error("contacts are not sorted and unique")]
    ContactsNotSortedUnique,
    #[error("space directory is invalid or not sorted and unique")]
    InvalidSpaceDirectory,
    #[error("account-view id does not match its canonical body")]
    ViewIdMismatch,
    #[error("document frontier is invalid")]
    InvalidDocumentFrontier,
    #[error("document descriptor kind {0} is unknown to this build")]
    UnknownDescriptorKind(u16),
    #[error("document frontiers are not sorted and unique")]
    DocumentsNotSortedUnique,
    #[error("governance heads are not sorted and unique")]
    GovernanceHeadsNotSortedUnique,
    #[error("peer-governance frontier is invalid")]
    InvalidPeerGovernance,
    #[error("peer-governance frontiers are not sorted and unique")]
    PeerGovernanceNotSortedUnique,
    #[error("relationship document has no peer-governance frontier")]
    MissingPeerGovernance,
    #[error("snapshot relationship authority lacks document or peer evidence")]
    IncompleteRelationshipEvidence,
    #[error("peer row hash does not match its body")]
    PeerRowHashMismatch,
    #[error("account-view state counters are outside their limits")]
    InvalidStateCounters,
    #[error("account-view view root does not match its header and peer sum")]
    ViewRootMismatch,
    #[error("canonical account-view body encoding failed")]
    Encoding,
}

impl From<CanonicalWireError> for AccountViewError {
    fn from(_: CanonicalWireError) -> Self {
        Self::Encoding
    }
}

/// Maps a view shape error to the codec's: an unknown descriptor kind makes the body unknown,
/// anything else malformed.
fn account_view_shape_error(reason: &'static str, error: AccountViewError) -> CanonicalShapeError {
    match error {
        AccountViewError::UnknownDescriptorKind(kind) => CanonicalShapeError::unknown(kind),
        _ => CanonicalShapeError::new(reason),
    }
}

canonical_body!(
    AccountViewIdBody,
    "account-view-id-body-v1",
    ACCOUNT_VIEW_SNAPSHOT_BYTES,
    AccountViewIdBody::validate_shape;
    nested = |value: &AccountViewIdBody| crate::codec::validate_nested_body(&value.manifest)
);
canonical_body!(
    AccountViewSnapshot,
    "account-view-snapshot-v1",
    ACCOUNT_VIEW_SNAPSHOT_BYTES,
    AccountViewSnapshot::validate_integrity;
    nested = |value: &AccountViewSnapshot| crate::codec::validate_nested_body(&value.id_body)
);
canonical_body!(
    AccountEvidenceFrontier,
    "account-evidence-frontier-v1",
    ACCOUNT_EVIDENCE_FRONTIER_BYTES,
    AccountEvidenceFrontier::validate_shape
    => |error| account_view_shape_error("invalid account-evidence-frontier-v1", error)
);
canonical_body!(
    AccountViewCheckpoint,
    "account-view-checkpoint-v1",
    ACCOUNT_VIEW_CHECKPOINT_BYTES,
    AccountViewCheckpoint::validate_integrity
    => |error| account_view_shape_error("invalid account-view-checkpoint-v1", error);
    nested = |value: &AccountViewCheckpoint| crate::codec::validate_nested_body(&value.snapshot)
);
canonical_body!(
    AccountViewHeader,
    "account-view-header-v1",
    ACCOUNT_VIEW_SNAPSHOT_BYTES,
    AccountViewHeader::validate_shape;
    nested = |value: &AccountViewHeader| crate::codec::validate_nested_body(&value.manifest)
);
canonical_body!(
    AccountViewPeerRowBody,
    "account-view-peer-row-body-v1",
    ACCOUNT_VIEW_SNAPSHOT_BYTES
);
canonical_body!(
    AccountViewPeerRow,
    "account-view-peer-row-v1",
    ACCOUNT_VIEW_SNAPSHOT_BYTES,
    AccountViewPeerRow::validate_shape
);
canonical_body!(
    AccountViewState,
    "account-view-state-v1",
    ACCOUNT_VIEW_SNAPSHOT_BYTES,
    AccountViewState::validate_shape
);
