use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    device_sync::SyncBudget,
    device_sync::SyncOpen,
    document::SyncDocumentDescriptor,
    relationship::SignedRelationshipEvent,
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::RelationshipLaneFreezeOpening,
};
use hub_crypto::DeviceKeyBundle;
use hub_store::{
    DocumentRepository, DocumentStoreError, PeerCommitAuthority, PeerSyncKey,
    PeerSyncStateSnapshot, PeerSyncStateUpdate, RelationshipDocumentDescriptor, Store,
    SyncedRelationshipCommit,
};
use hub_viewbase::{
    RelationshipDocument, RelationshipDocumentError, RelationshipLaneReduction,
    RelationshipLaneSelector,
};

use super::{AuthorizedPeerContext, NegotiatedSyncBudget};
use crate::{HubApp, SyncAuthorityStateError};

impl HubApp {
    pub fn build_relationship_sync_open(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        local_device: &DeviceKeyBundle,
        budget: SyncBudget,
    ) -> Result<SyncOpen, RelationshipDocumentRegistryError> {
        let account_id = descriptor.account_id();
        let snapshot = self.store().documents().get_relationship(descriptor)?;
        let advertised_heads = match snapshot {
            Some(snapshot) => snapshot.heads,
            None => {
                RelationshipDocument::new(descriptor.id_body.clone())?
                    .save()?
                    .heads
            }
        };
        let before = self
            .store()
            .governance()
            .persisted_frontier_token(account_id)
            .map_err(SyncAuthorityStateError::from)?;
        let open = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state
                .owner
                .ensure_durable_frontier(&before)
                .map_err(SyncAuthorityStateError::from)?;
            state
                .owner
                .build_open_descriptor(
                    local_device.device_id(),
                    local_device.generation(),
                    account_id,
                    descriptor.document_id,
                    SyncDocumentDescriptor::relationship(descriptor.id_body.clone()),
                    advertised_heads,
                    budget,
                )
                .map_err(SyncAuthorityStateError::from)?
        };
        self.ensure_governance_stable(account_id, &before)?;
        Ok(open)
    }

    pub fn validate_relationship_sync_open(
        &self,
        context: &AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: &RelationshipDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<NegotiatedSyncBudget, SyncAuthorityStateError> {
        let account_id = descriptor.account_id();
        let before = self
            .store()
            .governance()
            .persisted_frontier_token(account_id)?;
        let budget = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state.owner.ensure_durable_frontier(&before)?;
            state.owner.validate_open_descriptor(
                context,
                open,
                account_id,
                descriptor.document_id,
                &SyncDocumentDescriptor::relationship(descriptor.id_body.clone()),
                local_budget,
            )?
        };
        self.ensure_governance_stable(account_id, &before)?;
        Ok(budget)
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: relationship documents this thread parsed from the store.
    pub(super) static COLD_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub struct RelationshipDocumentRegistry<'store> {
    store: &'store Store,
    repository: DocumentRepository<'store>,
}

impl<'store> RelationshipDocumentRegistry<'store> {
    #[must_use]
    pub fn new(store: &'store Store) -> Self {
        Self {
            store,
            repository: store.documents(),
        }
    }

    pub fn load_for_peer(
        &self,
        descriptor: RelationshipDocumentDescriptor,
        peer_key: PeerSyncKey,
    ) -> Result<
        (PersistedRelationshipDocument, Option<PeerSyncStateSnapshot>),
        RelationshipDocumentRegistryError,
    > {
        self.load_for_peer_reusing(descriptor, peer_key, None)
    }

    /// [`Self::load_for_peer`], reusing `held` -- the document a session kept from its last
    /// turn -- while the store still holds that exact revision and heads, so a session parses
    /// the history once instead of on every turn.
    pub(super) fn load_for_peer_reusing(
        &self,
        descriptor: RelationshipDocumentDescriptor,
        peer_key: PeerSyncKey,
        held: Option<PersistedRelationshipDocument>,
    ) -> Result<
        (PersistedRelationshipDocument, Option<PeerSyncStateSnapshot>),
        RelationshipDocumentRegistryError,
    > {
        let loaded = self
            .repository
            .get_relationship_with_peer_sync_state(&descriptor, peer_key)?;
        let (document, revision) = match loaded.document {
            Some(snapshot) => {
                if snapshot.descriptor != descriptor {
                    return Err(RelationshipDocumentRegistryError::DescriptorMismatch);
                }
                if let Some(mut held) = held.filter(|held| {
                    held.descriptor == descriptor && held.revision == Some(snapshot.revision)
                }) && held.document.heads() == snapshot.heads
                {
                    return Ok((held, loaded.peer_state));
                }
                #[cfg(test)]
                COLD_LOADS.with(|loads| loads.set(loads.get() + 1));
                let mut document = RelationshipDocument::load_at(
                    descriptor.id_body.clone(),
                    &snapshot.heads,
                    &snapshot.bytes,
                )?;
                if document.heads() != snapshot.heads {
                    return Err(RelationshipDocumentRegistryError::PersistedHeadsMismatch);
                }
                (document, Some(snapshot.revision))
            }
            None => {
                if loaded.peer_state.is_some() {
                    return Err(RelationshipDocumentRegistryError::OrphanPeerState);
                }
                (RelationshipDocument::new(descriptor.id_body.clone())?, None)
            }
        };
        Ok((
            PersistedRelationshipDocument {
                descriptor,
                document,
                revision,
            },
            loaded.peer_state,
        ))
    }

    pub fn commit_peer_candidate(
        &self,
        persisted: &mut PersistedRelationshipDocument,
        mut candidate: RelationshipDocument,
        expected_authority: &PeerCommitAuthority,
        peer_update: PeerSyncStateUpdate,
    ) -> Result<SyncedRelationshipCommit, RelationshipDocumentRegistryError> {
        if candidate.descriptor() != &persisted.descriptor.id_body {
            return Err(RelationshipDocumentRegistryError::DescriptorMismatch);
        }
        // A stranger's pending pair restarts at its latest request before anything is verified:
        // an older request a sibling still holds is dropped here, never checked or stored.
        candidate.restart_pending_inbound()?;
        let stored = persisted.document.records()?;
        let verify = records_to_verify(&stored, candidate.records()?);
        let usage_guard = self
            .store
            .relationships()
            .prepare_sync_usage_guard(persisted.descriptor.account_id())?;
        let evidence = self
            .store
            .account_views()
            .load_relationship_sync_candidate(
                persisted.descriptor.account_id(),
                persisted.descriptor.id_body.peer_account,
            )?;
        let reductions = if verify.is_empty() {
            Vec::new()
        } else {
            crate::account_view_publication::validate_synced_relationship_records(
                self.store,
                persisted.descriptor.account_id(),
                &persisted.descriptor.id_body,
                &verify,
                &evidence,
            )
            .inspect_err(|error| {
                tracing::info!(
                    peer = ?persisted.descriptor.id_body.peer_account,
                    %error,
                    "device sync: a synced relationship document was refused"
                );
            })?
        };
        let peer_frontier = evidence
            .peer_governance()
            .iter()
            .find(|peer| peer.peer_account == persisted.descriptor.id_body.peer_account)
            .and_then(|peer| peer.frontier.as_ref());
        let reservation = evidence
            .reservations()
            .iter()
            .find(|reservation| reservation.document_id == persisted.descriptor.document_id);
        let view = self
            .store
            .account_views()
            .current_view(persisted.descriptor.account_id())
            .ok()
            .flatten();
        let growth = self.store.relationships().prepare_growth_admission(
            &evidence,
            view.as_ref(),
            persisted.descriptor.id_body.peer_account,
        )?;
        let commit = self
            .store
            .relationships()
            .commit_synced_document_with_growth_admission(
                &persisted.descriptor,
                persisted.revision,
                expected_authority,
                peer_frontier,
                reservation,
                &usage_guard,
                &mut candidate,
                &reductions,
                &peer_update,
                Some(&growth),
            )
            .inspect_err(|error| {
                if let hub_store::RelationshipStoreError::SyncedDocumentRejected(reason) = error {
                    tracing::info!(
                        peer = ?persisted.descriptor.id_body.peer_account,
                        reason = *reason,
                        lanes = ?unverified_lanes(&reductions),
                        "device sync: a synced relationship document was refused"
                    );
                }
            })?;
        if commit.document_changed {
            persisted.document = candidate;
        }
        persisted.revision = Some(commit.document.revision);
        Ok(commit)
    }
}

pub struct PersistedRelationshipDocument {
    descriptor: RelationshipDocumentDescriptor,
    document: RelationshipDocument,
    revision: Option<u64>,
}

impl PersistedRelationshipDocument {
    #[must_use]
    pub const fn revision(&self) -> Option<u64> {
        self.revision
    }

    pub fn document_mut(&mut self) -> &mut RelationshipDocument {
        &mut self.document
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipDocumentRegistryError {
    #[error("application and stored relationship descriptors do not match")]
    DescriptorMismatch,
    #[error("persisted relationship heads do not match saved Automerge bytes")]
    PersistedHeadsMismatch,
    #[error("peer sync state exists without its relationship document")]
    OrphanPeerState,
    #[error(transparent)]
    Document(#[from] RelationshipDocumentError),
    #[error(transparent)]
    Store(#[from] DocumentStoreError),
    #[error(transparent)]
    RelationshipStore(#[from] hub_store::RelationshipStoreError),
    #[error(transparent)]
    EvidenceStore(#[from] hub_store::AccountViewEvidenceStoreError),
    #[error(transparent)]
    Publication(Box<crate::account_view_publication::AccountViewPublicationError>),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}

impl From<crate::account_view_publication::AccountViewPublicationError>
    for RelationshipDocumentRegistryError
{
    fn from(error: crate::account_view_publication::AccountViewPublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}

impl HubApp {
    /// Restore original records through the same authority, quota and CAS gate as sibling sync.
    pub(crate) fn adopt_relationship_records(
        &self,
        local: hub_core::ids::AccountId,
        peer: hub_core::ids::AccountId,
        records: &[hub_core::relationship_publication::RelationshipDocumentRecord],
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let body = hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: local,
            peer_account: peer,
            generation: 1,
        };
        let descriptor = RelationshipDocumentDescriptor::new(body.clone())?;
        let store = self.store();
        let snapshot = store.documents().get_relationship(&descriptor)?;
        let mut candidate = match &snapshot {
            Some(snapshot) => {
                RelationshipDocument::load_at(body.clone(), &snapshot.heads, &snapshot.bytes)?
            }
            None => RelationshipDocument::new(body.clone())?,
        };
        let stored = candidate.records()?;
        // L11: an old backup's records of an incarnation retired since are no change: they
        // neither return nor leave the pair parked, carried in every later backup.
        let records = store
            .relationships()
            .without_retired(local, peer, records)?;
        candidate.apply_records(&records)?;
        candidate.restart_pending_inbound()?;
        let records = candidate.records()?;
        if records == stored {
            return Ok(false);
        }
        let verify = records_to_verify(&stored, records);
        let authority =
            PeerCommitAuthority::new(store.governance().persisted_frontier_token(local)?)?;
        let usage = store.relationships().prepare_sync_usage_guard(local)?;
        let evidence = store
            .account_views()
            .load_relationship_sync_candidate(local, peer)?;
        let reductions = crate::account_view_publication::validate_synced_relationship_records(
            store, local, &body, &verify, &evidence,
        )?;
        let unverified = unverified_lanes(&reductions);
        if !unverified.is_empty() {
            tracing::info!(
                ?peer,
                lanes = ?unverified,
                "relationship history: adopted lanes left waiting or refused, by reason"
            );
        }
        let peer_frontier = evidence
            .peer_governance()
            .iter()
            .find(|state| state.peer_account == peer)
            .and_then(|state| state.frontier.as_ref());
        let reservation = evidence
            .reservations()
            .iter()
            .find(|reservation| reservation.document_id == descriptor.document_id);
        let view = self
            .store
            .account_views()
            .current_view(local)
            .ok()
            .flatten();
        let growth =
            store
                .relationships()
                .prepare_growth_admission(&evidence, view.as_ref(), peer)?;
        store.relationships().commit_adopted_history(
            &descriptor,
            snapshot.as_ref().map(|snapshot| snapshot.revision),
            &authority,
            peer_frontier,
            reservation,
            &usage,
            &mut candidate,
            &reductions,
            &growth,
        )?;
        self.account_view_after_write(local)?;
        self.notify_peer_account_state_changed(local, peer);
        Ok(true)
    }
}

/// The records of `candidate` this device verifies before it commits them: each one `stored`
/// does not hold byte for byte, and every record of a lane one of those adds to, as a lane
/// reduces whole. The others passed this device's gate when they arrived and keep their
/// verified rows, so evidence that moved since -- a frozen or denied author lane, a
/// contact's changed authority -- never refuses a commit that leaves their lane alone
/// (0.0.1 test #80).
fn records_to_verify(
    stored: &[RelationshipDocumentRecord],
    candidate: Vec<RelationshipDocumentRecord>,
) -> Vec<RelationshipDocumentRecord> {
    let stored = stored
        .iter()
        .map(|record| (record_key(record), record))
        .collect::<BTreeMap<_, _>>();
    let (mut verify, kept): (Vec<_>, Vec<_>) = candidate
        .into_iter()
        .partition(|record| stored.get(&record_key(record)) != Some(&record));
    let lanes = verify
        .iter()
        .filter_map(record_lane)
        .collect::<BTreeSet<_>>();
    verify.extend(
        kept.into_iter()
            .filter(|record| record_lane(record).is_some_and(|lane| lanes.contains(&lane))),
    );
    verify
}

type RecordKey = (
    RelationshipDocumentRecordKind,
    Option<hub_core::ids::RelationshipEventId>,
    Option<hub_core::ids::RelationshipFreezeEvidenceId>,
);

fn record_key(record: &RelationshipDocumentRecord) -> RecordKey {
    (
        record.record_kind,
        record.event_id,
        record.freeze_evidence_id,
    )
}

/// The lane of a relationship event or freeze opening. `None` for a mailbox request, which
/// belongs to no lane, and for a record that does not decode, which fails its own check.
fn record_lane(record: &RelationshipDocumentRecord) -> Option<RelationshipLaneSelector> {
    if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
        let event =
            decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice()).ok()?;
        let body = &event.unsigned.id_body;
        Some(RelationshipLaneSelector::of_body(body))
    } else if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING {
        let opening =
            decode_canonical_body::<RelationshipLaneFreezeOpening>(record.value.as_slice()).ok()?;
        let head = &opening.lane_head;
        Some(RelationshipLaneSelector::of_head(head))
    } else {
        None
    }
}

/// Each lane that left an event unverified, with why, for the log of a refused document.
fn unverified_lanes(reductions: &[RelationshipLaneReduction]) -> Vec<String> {
    reductions
        .iter()
        .filter_map(|reduction| {
            let verified = reduction
                .verified_events()
                .iter()
                .map(|event| event.unsigned.event_id)
                .collect::<BTreeSet<_>>();
            let buffered = reduction
                .buffered()
                .iter()
                .filter(|event| !verified.contains(&event.event_id))
                .map(|event| format!("{:?}", event.reason));
            let rejected = reduction
                .rejected()
                .iter()
                .filter(|event| !verified.contains(&event.event_id))
                .map(|event| format!("{:?}", event.reason));
            let reasons = buffered.chain(rejected).collect::<BTreeSet<_>>();
            let selector = reduction.selector();
            (!reasons.is_empty()).then(|| {
                format!(
                    "{:?}/{}: {} verified, {} openings, unverified: {reasons:?}",
                    selector.device_id,
                    selector.device_generation,
                    verified.len(),
                    reduction.verified_freeze_openings().len(),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedBytes,
        codec::encode_canonical_body,
        ids::{AccountId, FriendRequestId, ManifestId, RelationshipEventId},
        relationship::{
            RelationshipCausalParents, RelationshipContactRemoved, RelationshipEventIdBody,
            RelationshipEventUnsigned, derive_relationship_event_id,
        },
        wire::{RelationshipEventKind, WireVersion},
    };
    use hub_crypto::OsEntropy;

    use super::*;

    fn event(
        device: &DeviceKeyBundle,
        lane_seq: u32,
        previous: Option<RelationshipEventId>,
    ) -> RelationshipDocumentRecord {
        let peer = AccountId::from_bytes([2; 32]);
        let accepted = RelationshipEventId::from_bytes([4; 32]);
        let removed = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([3; 16]),
            peer_account: peer,
            accepted_event_id: accepted,
        };
        let id_body = RelationshipEventIdBody {
            ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                0,
                None,
            ),
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            peer_account: peer,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            lane_seq,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(vec![accepted]).unwrap(),
            created_at_ms: u64::from(lane_seq),
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(encode_canonical_body(&removed).unwrap()).unwrap(),
        };
        let signed = device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        RelationshipDocumentRecord::relationship_event(&signed).unwrap()
    }

    /// 0.0.1 test #80: a commit verifies what it adds and the lane it adds to, never a lane
    /// it leaves alone, and a commit that adds nothing verifies nothing.
    #[test]
    fn only_added_records_and_their_lanes_are_verified() {
        let first = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let first_one = event(&first, 1, None);
        let first_two = event(&first, 2, first_one.event_id);
        let second_one = event(&second, 1, None);
        let stored = vec![first_one.clone(), second_one.clone()];

        assert!(records_to_verify(&stored, stored.clone()).is_empty());

        let verify = records_to_verify(
            &stored,
            vec![first_one.clone(), second_one.clone(), first_two.clone()],
        );
        assert_eq!(verify.len(), 2);
        assert!(verify.contains(&first_two));
        assert!(verify.contains(&first_one));
        assert!(!verify.contains(&second_one));

        let fresh = records_to_verify(&[], stored.clone());
        assert_eq!(fresh, stored);
    }
}
