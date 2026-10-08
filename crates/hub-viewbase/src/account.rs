use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    account_view::{
        AccountEvidenceFrontier, AccountViewCheckpoint, AccountViewIdBody, AccountViewSnapshot,
        ContactViews, TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    bounded::LimitError,
    ids::{AccountId, OperationId},
    limits::{MAX_RELATIONSHIP_PEERS, TRUSTED_RELATIONSHIP_LANE_HEADS},
    view::{ContactView, TrustedRelationshipLaneHead},
    wire::{ContactState, WireVersion},
};

use crate::{
    reducer::AccountReduction,
    relationship_pair::RelationshipPairReduction,
    relationship_private::PrivateRelationshipPolicyReduction,
    relationship_projection::{
        RelationshipContactProjectionError, RelationshipContactProjectionInput,
        project_relationship_contact,
    },
    relationship_retirement::retirement_verdict,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltAccountView {
    snapshot: AccountViewSnapshot,
    evidence_token: [u8; 32],
    retirements: BTreeMap<AccountId, OperationId>,
}

impl BuiltAccountView {
    #[must_use]
    pub fn snapshot(&self) -> &AccountViewSnapshot {
        &self.snapshot
    }

    /// In-memory retirement evidence; the canonical snapshot layout is unchanged.
    #[must_use]
    pub fn retirements(&self) -> &BTreeMap<AccountId, OperationId> {
        &self.retirements
    }
}

#[derive(Clone, Debug)]
pub struct ValidatedAccountViewCheckpoint {
    checkpoint: AccountViewCheckpoint,
    evidence_token: [u8; 32],
    blocks: BTreeMap<AccountId, OperationId>,
    retirements: BTreeMap<AccountId, OperationId>,
}

impl ValidatedAccountViewCheckpoint {
    #[must_use]
    pub fn checkpoint(&self) -> &AccountViewCheckpoint {
        &self.checkpoint
    }

    #[must_use]
    pub fn evidence_token(&self) -> [u8; 32] {
        self.evidence_token
    }

    /// P-NO-CAPS D2: every account the view's account blocks, with the block that stands, for
    /// the store's block index: the contacts the view holds blocked and the accounts blocked
    /// with no relationship between the two, which take no contact entry.
    #[must_use]
    pub fn blocks(&self) -> &BTreeMap<AccountId, OperationId> {
        &self.blocks
    }

    #[must_use]
    pub fn retirements(&self) -> &BTreeMap<AccountId, OperationId> {
        &self.retirements
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRelationshipView {
    local_account: AccountId,
    peer_account: AccountId,
    relationship_heads: Vec<TrustedRelationshipLaneHead>,
    contact: Option<ContactView>,
    retired: Option<OperationId>,
}

impl AccountRelationshipView {
    /// The pair's contact, `None` when nothing stands between the two.
    #[must_use]
    pub fn contact(&self) -> Option<&ContactView> {
        self.contact.as_ref()
    }

    #[must_use]
    pub fn retired(&self) -> Option<OperationId> {
        self.retired
    }
}

pub fn project_account_relationship(
    public_pair: &RelationshipPairReduction,
    private_policies: &PrivateRelationshipPolicyReduction,
) -> Result<AccountRelationshipView, AccountViewBuildError> {
    let projection = project_relationship_contact(RelationshipContactProjectionInput {
        public_pair,
        private_policies,
    })?;
    let retirement = retirement_verdict(public_pair, projection.contact(), private_policies)?;
    Ok(AccountRelationshipView {
        local_account: public_pair.local_account(),
        peer_account: public_pair.peer_account(),
        relationship_heads: public_pair.relationship_heads().to_vec(),
        contact: projection.contact().cloned(),
        retired: retirement.retired(),
    })
}

pub fn build_account_view(
    base: &AccountReduction,
    relationships: &[AccountRelationshipView],
    evidence_token: [u8; 32],
) -> Result<BuiltAccountView, AccountViewBuildError> {
    let base = base.snapshot();
    base.validate_integrity()
        .map_err(|_| AccountViewBuildError::InvalidBaseView)?;
    let account_id = base.id_body.account_id;
    let mut peers = BTreeSet::new();
    let mut relationship_heads = Vec::new();
    let mut contacts = Vec::new();
    let mut retirements = BTreeMap::new();
    if relationships.len() > MAX_RELATIONSHIP_PEERS {
        return Err(AccountViewBuildError::RelationshipPeerLimit {
            actual: relationships.len(),
            limit: MAX_RELATIONSHIP_PEERS,
        });
    }
    for relationship in relationships {
        if relationship.local_account != account_id {
            return Err(AccountViewBuildError::RelationshipPairMismatch);
        }
        if !peers.insert(relationship.peer_account) {
            return Err(AccountViewBuildError::DuplicatePeer);
        }
        if let Some(retired) = relationship.retired {
            retirements.insert(relationship.peer_account, retired);
        }
        let next_head_count = relationship_heads
            .len()
            .saturating_add(relationship.relationship_heads.len());
        if next_head_count > TRUSTED_RELATIONSHIP_LANE_HEADS {
            return Err(AccountViewBuildError::RelationshipHeadLimit {
                actual: next_head_count,
                limit: TRUSTED_RELATIONSHIP_LANE_HEADS,
            });
        }
        relationship_heads.extend_from_slice(&relationship.relationship_heads);
        if let Some(contact) = &relationship.contact {
            if contacts.len() == MAX_RELATIONSHIP_PEERS {
                return Err(AccountViewBuildError::ContactLimit {
                    actual: contacts.len().saturating_add(1),
                    limit: MAX_RELATIONSHIP_PEERS,
                });
            }
            contacts.push(contact.clone());
        }
    }
    relationship_heads.sort_by_key(|head| {
        (
            head.event_account,
            head.peer_account,
            head.device_id,
            head.device_generation,
        )
    });
    if relationship_heads.windows(2).any(|pair| {
        (
            pair[0].event_account,
            pair[0].peer_account,
            pair[0].device_id,
            pair[0].device_generation,
        ) == (
            pair[1].event_account,
            pair[1].peer_account,
            pair[1].device_id,
            pair[1].device_generation,
        )
    }) {
        return Err(AccountViewBuildError::DuplicateRelationshipHead);
    }
    contacts.sort_by_key(|contact| contact.peer_account);
    if contacts
        .windows(2)
        .any(|pair| pair[0].peer_account == pair[1].peer_account)
    {
        return Err(AccountViewBuildError::DuplicatePeer);
    }
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id,
        manifest: base.id_body.manifest.clone(),
        source_heads: base.id_body.source_heads.clone(),
        relationship_heads: TrustedRelationshipLaneHeads::new(relationship_heads)?,
        profile: base.id_body.profile.clone(),
        contacts: ContactViews::new(contacts)?,
        space_directory: base.id_body.space_directory.clone(),
    };
    let snapshot = AccountViewSnapshot {
        version: WireVersion::new(),
        view_id: derive_account_view_id(&id_body)
            .map_err(|_| AccountViewBuildError::InvalidView)?,
        id_body,
    };
    snapshot
        .validate_integrity()
        .map_err(|_| AccountViewBuildError::InvalidView)?;
    Ok(BuiltAccountView {
        snapshot,
        evidence_token,
        retirements,
    })
}

/// The checkpoint of `built` under `frontier`, with its block index: the contacts `built` holds
/// blocked and `unrelated_blocks`, the accounts blocked with no relationship between the two
/// (P-NO-CAPS D2).
pub fn prepare_account_view_checkpoint(
    built: &BuiltAccountView,
    frontier: AccountEvidenceFrontier,
    unrelated_blocks: BTreeMap<AccountId, OperationId>,
) -> Result<ValidatedAccountViewCheckpoint, AccountViewBuildError> {
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: built.snapshot.id_body.account_id,
        frontier,
        snapshot: built.snapshot.clone(),
    };
    checkpoint
        .validate_integrity()
        .map_err(|_| AccountViewBuildError::InvalidCheckpoint)?;
    let mut blocks = unrelated_blocks;
    for contact in checkpoint.snapshot.id_body.contacts.as_slice() {
        if contact.state != ContactState::BLOCKED {
            continue;
        }
        let block = contact
            .private_policy_operation_id
            .ok_or(AccountViewBuildError::InvalidCheckpoint)?;
        if blocks.insert(contact.peer_account, block).is_some() {
            return Err(AccountViewBuildError::DuplicatePeer);
        }
    }
    if blocks.contains_key(&checkpoint.account_id) {
        return Err(AccountViewBuildError::InvalidCheckpoint);
    }
    Ok(ValidatedAccountViewCheckpoint {
        checkpoint,
        evidence_token: built.evidence_token,
        blocks,
        retirements: built.retirements.clone(),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum AccountViewBuildError {
    #[error("base account view is invalid")]
    InvalidBaseView,
    #[error("relationship pair and projection selectors mismatch")]
    RelationshipPairMismatch,
    #[error(transparent)]
    RelationshipProjection(#[from] RelationshipContactProjectionError),
    #[error("relationship peer count exceeds limit: {actual} > {limit}")]
    RelationshipPeerLimit { actual: usize, limit: usize },
    #[error("relationship head count exceeds limit: {actual} > {limit}")]
    RelationshipHeadLimit { actual: usize, limit: usize },
    #[error("contact count exceeds limit: {actual} > {limit}")]
    ContactLimit { actual: usize, limit: usize },
    #[error("relationship peer is duplicated")]
    DuplicatePeer,
    #[error("relationship head selector is duplicated")]
    DuplicateRelationshipHead,
    #[error("account-view collection exceeds its hard bound")]
    Limit(#[from] LimitError),
    #[error("account view is invalid")]
    InvalidView,
    #[error("account-view checkpoint is invalid")]
    InvalidCheckpoint,
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::{AccountId, MailboxInboxId},
        manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
        wire::WireVersion,
    };

    use super::*;
    use crate::{
        AccountReducerInput, CompleteGovernance, DocumentCatalog, ExternalContactEvidenceCatalog,
        reduce_account,
    };

    #[test]
    fn empty_relationship_aggregate_preserves_trusted_base_fields() {
        let account_id = AccountId::from_bytes([1; 32]);
        let manifest_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&manifest_body).unwrap(),
            id_body: manifest_body,
        };
        let governance = CompleteGovernance::from_test_manifest(account_id, manifest.clone());
        let documents = DocumentCatalog::new(account_id, &[]).unwrap();
        let external = ExternalContactEvidenceCatalog::empty();
        let base = reduce_account(AccountReducerInput {
            account_id,
            governance: &governance,
            sources: &[],
            documents: &documents,
            external_contacts: &external,
        })
        .unwrap();
        let snapshot = build_account_view(&base, &[], [0; 32]).unwrap();
        assert_eq!(snapshot.snapshot().id_body.account_id, account_id);
        assert_eq!(snapshot.snapshot().id_body.manifest, manifest);
        assert_eq!(
            snapshot.snapshot().id_body.source_heads,
            base.snapshot().id_body.source_heads
        );
        assert!(snapshot.snapshot().id_body.relationship_heads.is_empty());
        assert!(snapshot.snapshot().id_body.contacts.is_empty());
    }
}
