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
    ids::{AccountId, AccountViewCheckpointId, DocumentId, GovernanceOpId},
    limits::{
        ACCOUNT_DOCUMENT_FRONTIERS_, ACCOUNT_EVIDENCE_FRONTIER_BYTES,
        ACCOUNT_VIEW_CHECKPOINT_BYTES, ACCOUNT_VIEW_SNAPSHOT_BYTES, GOVERNANCE_HEADS_PARENTS,
        MAX_RELATIONSHIP_PEERS, TRUSTED_RELATIONSHIP_LANE_HEADS,
    },
    manifest::DeviceManifest,
    peer_governance::PeerGovernanceFrontier,
    view::{
        ContactView, ProfileView, SpaceDirectoryViews, TrustedRelationshipLaneHead,
        TrustedSourceHeads, validate_space_directory_views,
    },
    wire::WireVersion,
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
