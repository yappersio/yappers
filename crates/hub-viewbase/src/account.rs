use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    account_view::{
        AccountEvidenceFrontier, AccountViewCheckpoint, AccountViewIdBody, AccountViewSnapshot,
        ContactViews, TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    bounded::LimitError,
    ids::{AccountId, OperationId, RelationshipEventId},
    limits::{MAX_RELATIONSHIP_ROWS, TRUSTED_RELATIONSHIP_LANE_HEADS},
    view::{ContactView, TrustedRelationshipLaneHead},
    wire::{ContactState, WireVersion},
};

use crate::{
    reducer::AccountReduction,
    relationship_pair::RelationshipPairReduction,
    relationship_private::{BlockInterval, PrivateRelationshipPolicyReduction},
    relationship_projection::{
        RelationshipContactProjectionError, RelationshipContactProjectionInput,
        project_relationship_contact,
    },
};

/// L11: a pair's next RETIRE: the incarnations it retires and their part of the pair's
/// frontier, its relationship parents.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingRetirement {
    pub incarnations: Vec<RelationshipEventId>,
    pub heads: Vec<RelationshipEventId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltAccountView {
    snapshot: AccountViewSnapshot,
    evidence_token: [u8; 32],
    retirement_frontiers: BTreeMap<AccountId, PendingRetirement>,
    live_friend_slots: usize,
    pending_inbound_peers: BTreeSet<AccountId>,
    block_intervals: BTreeMap<AccountId, Vec<BlockInterval>>,
}

impl BuiltAccountView {
    pub fn live_friend_slots(&self) -> usize {
        self.live_friend_slots
    }
    pub fn pending_inbound_slots(&self) -> usize {
        self.pending_inbound_peers.len()
    }
    #[must_use]
    pub fn snapshot(&self) -> &AccountViewSnapshot {
        &self.snapshot
    }
}

#[derive(Clone, Debug)]
pub struct ValidatedAccountViewCheckpoint {
    checkpoint: AccountViewCheckpoint,
    evidence_token: [u8; 32],
    blocks: BTreeMap<AccountId, OperationId>,
    block_intervals: BTreeMap<AccountId, Vec<BlockInterval>>,
    retirement_frontiers: BTreeMap<AccountId, PendingRetirement>,
    live_friend_slots: usize,
    pending_inbound_peers: BTreeSet<AccountId>,
    /// P-2: each peer's accepted private-policy identity, so a row publication can tell whether
    /// an account-wide change moved that peer's policies.
    policy_digests: BTreeMap<AccountId, [u8; 32]>,
    /// Rule G (AP-5): the account-core generation this view applied, written with the view on
    /// publication as the sticky anchor and never part of the checkpoint body.
    anchor_generation: Option<u32>,
}

impl ValidatedAccountViewCheckpoint {
    /// Rule G (AP-5): the account-core generation this view applied.
    #[must_use]
    pub fn anchor_generation(&self) -> Option<u32> {
        self.anchor_generation
    }

    /// Records the account-core generation this prepared view applied; the publication commit
    /// raises the sticky anchor to it.
    #[must_use]
    pub fn with_anchor_generation(mut self, generation: Option<u32>) -> Self {
        self.anchor_generation = generation;
        self
    }

    /// Records each peer's accepted private-policy identity for the per-peer rows.
    #[must_use]
    pub fn with_policy_digests(mut self, digests: BTreeMap<AccountId, [u8; 32]>) -> Self {
        self.policy_digests = digests;
        self
    }

    /// The policy digest the view recorded for `peer`, when it had policies.
    #[must_use]
    pub fn policy_digest(&self, peer: AccountId) -> Option<[u8; 32]> {
        self.policy_digests.get(&peer).copied()
    }
}

impl ValidatedAccountViewCheckpoint {
    /// Builds the validated shape of a view the store materialised from its rows (P-2): the
    /// checkpoint and the counters/indices it keeps beside it.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn from_materialized_rows(
        checkpoint: AccountViewCheckpoint,
        evidence_token: [u8; 32],
        blocks: BTreeMap<AccountId, OperationId>,
        block_intervals: BTreeMap<AccountId, Vec<BlockInterval>>,
        retirement_frontiers: BTreeMap<AccountId, PendingRetirement>,
        live_friend_slots: usize,
        pending_inbound_peers: BTreeSet<AccountId>,
    ) -> Self {
        Self {
            checkpoint,
            evidence_token,
            blocks,
            block_intervals,
            retirement_frontiers,
            live_friend_slots,
            pending_inbound_peers,
            policy_digests: BTreeMap::new(),
            anchor_generation: None,
        }
    }

    /// The relationship parents of `peer`'s next RETIRE; absence grants no retirement.
    pub fn retirement_frontier(&self, peer: AccountId) -> Option<&[RelationshipEventId]> {
        self.retirement_frontiers
            .get(&peer)
            .map(|pending| pending.heads.as_slice())
    }

    /// L11: the incarnations `peer`'s next RETIRE retires; absence grants no retirement.
    pub fn retirement_incarnations(&self, peer: AccountId) -> Option<&[RelationshipEventId]> {
        self.retirement_frontiers
            .get(&peer)
            .map(|pending| pending.incarnations.as_slice())
    }
    pub fn pending_inbound_slots(&self) -> usize {
        self.pending_inbound_peers.len()
    }
    /// Includes inbound pending requests hidden by another pending request's display ordering.
    pub fn has_pending_inbound(&self, peer: AccountId) -> bool {
        self.pending_inbound_peers.contains(&peer)
    }
    /// The accounts whose inbound requests wait here, as [`Self::has_pending_inbound`] counts.
    #[must_use]
    pub fn pending_inbound_peers(&self) -> &BTreeSet<AccountId> {
        &self.pending_inbound_peers
    }
    pub fn live_friend_slots(&self) -> usize {
        self.live_friend_slots
    }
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

    /// Every block of a peer the view's account made that its signed policies still hold,
    /// standing or lifted, by peer (see [`BlockInterval`]): the store keeps a bounded history of
    /// them beside the block index, which outlives the policies.
    #[must_use]
    pub fn block_intervals(&self) -> &BTreeMap<AccountId, Vec<BlockInterval>> {
        &self.block_intervals
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRelationshipView {
    local_account: AccountId,
    peer_account: AccountId,
    relationship_heads: Vec<TrustedRelationshipLaneHead>,
    retirement_frontier: Vec<RelationshipEventId>,
    retirement_incarnations: Vec<RelationshipEventId>,
    contact: Option<ContactView>,
    pending_inbound: bool,
    block_intervals: Vec<BlockInterval>,
    ignored_at_ms: Option<u64>,
}

impl AccountRelationshipView {
    /// BKP-03: the signed time of the ignore an IGNORED contact stands on.
    #[must_use]
    pub fn ignored_at_ms(&self) -> Option<u64> {
        self.ignored_at_ms
    }

    /// The pair's trusted lane heads, as the account snapshot carries them.
    #[must_use]
    pub fn relationship_heads(&self) -> &[TrustedRelationshipLaneHead] {
        &self.relationship_heads
    }

    /// The relationship parents of the pair's next RETIRE: the frontier of the incarnations it
    /// retires ([`Self::retirement_incarnations`]).
    #[must_use]
    pub fn retirement_frontier(&self) -> &[RelationshipEventId] {
        &self.retirement_frontier
    }

    /// L11: the incarnations the pair's next RETIRE retires; empty when nothing is to retire.
    #[must_use]
    pub fn retirement_incarnations(&self) -> &[RelationshipEventId] {
        &self.retirement_incarnations
    }

    /// Whether the pair counts in the strangers' window: an inbound request from the peer
    /// waits, or the pair is the peer's alone (no contact, nothing of this account's; REL-22).
    #[must_use]
    pub fn pending_inbound(&self) -> bool {
        self.pending_inbound
    }

    /// The pair's contact, `None` when nothing stands between the two.
    #[must_use]
    pub fn contact(&self) -> Option<&ContactView> {
        self.contact.as_ref()
    }

    /// The pair's blocks of the peer, standing or lifted
    /// ([`PrivateRelationshipPolicyReduction::block_intervals`]).
    #[must_use]
    pub fn block_intervals(&self) -> &[BlockInterval] {
        &self.block_intervals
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
    // L11: a pair whose contact a RETIRE may end -- none, ignored, or blocked by a block that
    // names no relationship event -- retires whole; any other retires its ended incarnations
    // only.
    let whole_pair = match projection.contact() {
        None => true,
        Some(contact) if contact.state == ContactState::IGNORED => true,
        Some(contact) if contact.state == ContactState::BLOCKED => {
            private_policies.accepted().iter().any(|policy| {
                Some(policy.operation_id) == contact.private_policy_operation_id
                    && policy.kind
                        == crate::relationship_private::PrivateRelationshipPolicyKind::Block
                    && policy.relationship_parents.is_empty()
            })
        }
        Some(_) => false,
    };
    let (retirement_incarnations, retirement_frontier) = public_pair.next_retirement(whole_pair);
    let ignored_at_ms = projection
        .contact()
        .filter(|contact| contact.state == ContactState::IGNORED)
        .and_then(|contact| contact.private_policy_operation_id)
        .and_then(|operation_id| {
            private_policies
                .accepted()
                .iter()
                .find(|policy| policy.operation_id == operation_id)
        })
        .map(|policy| policy.created_at_ms);
    Ok(AccountRelationshipView {
        local_account: public_pair.local_account(),
        peer_account: public_pair.peer_account(),
        relationship_heads: public_pair.relationship_heads().to_vec(),
        retirement_frontier,
        retirement_incarnations,
        contact: projection.contact().cloned(),
        // REL-22: a pair with no contact in which this account wrote nothing -- a stranger
        // whose request stopped projecting as pending, withdrawn or denied by its own junk
        // lanes -- is the stranger's, not the user's: it stays in the strangers' window
        // (counted, and raising the request work, like a pending request) and never takes one
        // of the user's own rows until the expiry sweep forgets it.
        pending_inbound: projection.pending_inbound()
            || (projection.contact().is_none() && !public_pair.local_wrote()),
        block_intervals: private_policies.block_intervals(),
        ignored_at_ms,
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
    let mut live_friend_slots = 0;
    let mut pending_inbound_peers = BTreeSet::new();
    let mut retirement_frontiers = BTreeMap::new();
    let mut block_intervals = BTreeMap::new();
    let live_pairs = relationships.len();
    if live_pairs > MAX_RELATIONSHIP_ROWS {
        return Err(AccountViewBuildError::RelationshipPeerLimit {
            actual: live_pairs,
            limit: MAX_RELATIONSHIP_ROWS,
        });
    }
    for relationship in relationships {
        if relationship.local_account != account_id {
            return Err(AccountViewBuildError::RelationshipPairMismatch);
        }
        if !peers.insert(relationship.peer_account) {
            return Err(AccountViewBuildError::DuplicatePeer);
        }
        if !relationship.block_intervals.is_empty() {
            block_intervals.insert(
                relationship.peer_account,
                relationship.block_intervals.clone(),
            );
        }
        if !relationship.retirement_incarnations.is_empty() {
            retirement_frontiers.insert(
                relationship.peer_account,
                PendingRetirement {
                    incarnations: relationship.retirement_incarnations.clone(),
                    heads: relationship.retirement_frontier.clone(),
                },
            );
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
        if relationship.pending_inbound {
            pending_inbound_peers.insert(relationship.peer_account);
        }
        if let Some(contact) = &relationship.contact {
            if contact.state == ContactState::ACCEPTED
                || (contact.state == ContactState::PENDING
                    && contact
                        .requested
                        .as_ref()
                        .is_some_and(|requested| requested.event_account == account_id))
            {
                live_friend_slots += 1;
            }
            if contacts.len() == MAX_RELATIONSHIP_ROWS {
                return Err(AccountViewBuildError::ContactLimit {
                    actual: contacts.len().saturating_add(1),
                    limit: MAX_RELATIONSHIP_ROWS,
                });
            }
            contacts.push(contact.clone());
        }
    }
    relationship_heads.sort_by_key(TrustedRelationshipLaneHead::lane_key);
    if relationship_heads
        .windows(2)
        .any(|pair| pair[0].lane_key() == pair[1].lane_key())
    {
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
        retirement_frontiers,
        live_friend_slots,
        pending_inbound_peers,
        block_intervals,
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
    prepare_account_view_checkpoint_with_intervals(
        built,
        frontier,
        unrelated_blocks,
        BTreeMap::new(),
    )
}

/// [`prepare_account_view_checkpoint`], with the block intervals of the accounts blocked with
/// no relationship between the two (`unrelated_intervals`) beside those `built` holds.
pub fn prepare_account_view_checkpoint_with_intervals(
    built: &BuiltAccountView,
    frontier: AccountEvidenceFrontier,
    unrelated_blocks: BTreeMap<AccountId, OperationId>,
    unrelated_intervals: BTreeMap<AccountId, Vec<BlockInterval>>,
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
    let mut block_intervals = built.block_intervals.clone();
    for (peer, intervals) in unrelated_intervals {
        if intervals.is_empty() {
            continue;
        }
        if block_intervals.insert(peer, intervals).is_some() {
            return Err(AccountViewBuildError::DuplicatePeer);
        }
    }
    if block_intervals.contains_key(&checkpoint.account_id) {
        return Err(AccountViewBuildError::InvalidCheckpoint);
    }
    Ok(ValidatedAccountViewCheckpoint {
        checkpoint,
        evidence_token: built.evidence_token,
        blocks,
        block_intervals,
        retirement_frontiers: built.retirement_frontiers.clone(),
        live_friend_slots: built.live_friend_slots,
        pending_inbound_peers: built.pending_inbound_peers.clone(),
        policy_digests: BTreeMap::new(),
        anchor_generation: None,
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
        ids::AccountId,
        manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
        wire::WireVersion,
    };

    use super::*;
    use crate::{AccountReducerInput, CompleteGovernance, DocumentCatalog, reduce_account};

    #[test]
    fn empty_relationship_aggregate_preserves_trusted_base_fields() {
        let account_id = AccountId::from_bytes([1; 32]);
        let manifest_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&manifest_body).unwrap(),
            id_body: manifest_body,
        };
        let governance = CompleteGovernance::from_test_manifest(account_id, manifest.clone());
        let documents = DocumentCatalog::new(account_id, &[]).unwrap();
        let base = reduce_account(AccountReducerInput {
            account_id,
            governance: &governance,
            sources: &[],
            documents: &documents,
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

        // CAP1: exercise the real aggregate fold and canonical checkpoint
        // encoder at the old maximum and a realistic 3000-peer projection.
        // P-2: the byte ceilings no longer admit or refuse a relationship;
        // the count limits bind, and the encoder still bounds the body.
        // Decision 2026-11-22: a full friend list (two devices a side) fits the snapshot bytes, so
        // the count binds, never the encoder.
        // Decision 2026-11-29: a full friend list beside a full window of strangers' pending
        // requests still builds; the requests take no friend slot.
        for (peer_count, heads_per_pair, pending) in [
            (1024usize, 64usize, 0usize),
            (3000, 12, 0),
            (3000, 32, 0),
            (hub_core::limits::MAX_RELATIONSHIP_PEERS, 4, 0),
            (
                hub_core::limits::MAX_RELATIONSHIP_PEERS,
                4,
                hub_core::limits::MAX_PENDING_INBOUND_REQUESTS,
            ),
            // A sibling race (two devices accept the last slot at once) overshoots the friend
            // slots: the view still builds and stays writable; only authoring refuses.
            (hub_core::limits::MAX_RELATIONSHIP_PEERS + 1, 4, 0),
        ] {
            use hub_core::{
                bounded::BoundedVec,
                codec::encode_canonical_body,
                document::{
                    RelationshipDocumentIdBody, SyncDocumentDescriptor,
                    derive_relationship_document_id,
                },
                ids::{DeviceId, FriendRequestId, GovernanceOpId, ManifestId, RelationshipEventId},
                peer_governance::{
                    PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
                    derive_peer_governance_evidence_set_hash,
                },
                view::RelationshipEventProvenance,
            };
            let mut relationships = Vec::new();
            let mut documents = Vec::new();
            let mut peer_frontiers = Vec::new();
            for index in 1..=peer_count + pending {
                let stranger = index > peer_count;
                let mut peer_bytes = [0u8; 32];
                peer_bytes[24..].copy_from_slice(&(index as u64).to_be_bytes());
                let peer = AccountId::from_bytes(peer_bytes);
                let mut heads = Vec::new();
                for direction in 0..2 {
                    for lane in 0..if stranger { 0 } else { heads_per_pair / 2 } {
                        let mut device = [0u8; 32];
                        device[24..].copy_from_slice(&((lane + 1) as u64).to_be_bytes());
                        heads.push(TrustedRelationshipLaneHead {
                            version: WireVersion::new(),
                            event_account: if direction == 0 { account_id } else { peer },
                            peer_account: if direction == 0 { peer } else { account_id },
                            device_id: DeviceId::from_bytes(device),
                            device_generation: 1,
                            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                            lane_seq: 64,
                            event_id: RelationshipEventId::from_bytes(peer_bytes),
                        });
                    }
                }
                let provenance = |event_account| RelationshipEventProvenance {
                    version: WireVersion::new(),
                    event_id: RelationshipEventId::from_bytes(peer_bytes),
                    event_account,
                    author_manifest_id: ManifestId::from_bytes([9; 32]),
                    governance_heads: BoundedVec::new(
                        (1..=4)
                            .map(|marker| GovernanceOpId::from_bytes([marker; 32]))
                            .collect(),
                    )
                    .unwrap(),
                    freeze_governance_ids: BoundedVec::new(
                        (5..=7)
                            .map(|marker| GovernanceOpId::from_bytes([marker; 32]))
                            .collect(),
                    )
                    .unwrap(),
                };
                relationships.push(AccountRelationshipView {
                    retirement_frontier: Vec::new(),
                    retirement_incarnations: Vec::new(),
                    local_account: account_id,
                    peer_account: peer,
                    relationship_heads: heads,
                    pending_inbound: stranger,
                    contact: Some(ContactView {
                        version: WireVersion::new(),
                        peer_account: peer,
                        state: if stranger {
                            ContactState::PENDING
                        } else {
                            ContactState::ACCEPTED
                        },
                        request_id: Some(FriendRequestId::from_bytes([8; 16])),
                        requested: Some(provenance(if stranger { peer } else { account_id })),
                        accepted: (!stranger).then(|| provenance(peer)),
                        private_policy_operation_id: None,
                    }),
                    block_intervals: Vec::new(),
                    ignored_at_ms: None,
                });
                let descriptor = RelationshipDocumentIdBody {
                    version: WireVersion::new(),
                    owner_account: account_id,
                    peer_account: peer,
                    generation: 1,
                };
                documents.push(hub_core::account_view::AccountDocumentFrontier {
                    document_id: derive_relationship_document_id(&descriptor).unwrap(),
                    descriptor: SyncDocumentDescriptor::relationship(descriptor),
                    revision: 1,
                    heads: BoundedVec::new(vec![[1; 32], [2; 32]]).unwrap(),
                });
                peer_frontiers.push(PeerGovernanceFrontier {
                    version: WireVersion::new(),
                    local_account: account_id,
                    peer_account: peer,
                    revision: 0,
                    evidence_set_hash: derive_peer_governance_evidence_set_hash(
                        &PeerGovernanceEvidenceSetHashBody::new(account_id, peer, vec![]).unwrap(),
                    )
                    .unwrap(),
                    record_count: 0,
                    canonical_bytes: 0,
                    refresh_required: true,
                });
            }
            documents.sort_by_key(|document| document.document_id);
            let built = build_account_view(&base, &relationships, [0; 32]).unwrap();
            assert_eq!(built.live_friend_slots(), peer_count);
            assert_eq!(built.pending_inbound_slots(), pending);
            let frontier = AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id,
                governance_heads: BoundedVec::new(vec![]).unwrap(),
                source_heads: base.snapshot().id_body.source_heads.clone(),
                documents: BoundedVec::new(documents).unwrap(),
                peer_governance: BoundedVec::new(peer_frontiers).unwrap(),
            };
            let validated =
                prepare_account_view_checkpoint(&built, frontier, BTreeMap::new()).unwrap();
            let bytes = encode_canonical_body(&validated.checkpoint().snapshot).unwrap();
            eprintln!(
                "CAP1 peers={peer_count} heads_per_pair={heads_per_pair} snapshot_bytes={} frontier_bytes={}",
                bytes.len(),
                encode_canonical_body(&validated.checkpoint().frontier)
                    .unwrap()
                    .len()
            );
            assert!(bytes.len() < hub_core::limits::ACCOUNT_VIEW_SNAPSHOT_BYTES);
        }
    }
}
