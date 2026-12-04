//! CF2-lite: flags and local arrival order, without removing any signed evidence.
use super::{RelationshipRepository, RelationshipStoreError, keys, repository, reservation};
use crate::{UntrustedAccountViewEvidence, account_view::PreparedAccountEvidenceCas, schema};
use hub_core::{
    ids::{AccountId, DocumentId, OperationId},
    wire::WireVersion,
};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use redb::{ReadableDatabase, ReadableTable};

/// bound: history-pending:retired-peers -- L11: every removed, ignored or blocked peer keeps its
/// pair row for life, and strangers can drive it. Pending (L11): deleting a retired pair's rows
/// once its RETIRE is folded into the account's retired-incarnation set.
pub const MAX_RETIRED_RELATIONSHIP_PEERS: usize = 65_536;
/// bound: history-pending:retired-peers -- L11: every removed, ignored or blocked peer keeps its
/// pair row for life, and strangers can drive it. Pending (L11): deleting a retired pair's rows
/// once its RETIRE is folded into the account's retired-incarnation set.
pub const MAX_RETAINED_RELATIONSHIP_PEERS: usize =
    hub_core::limits::MAX_RELATIONSHIP_ROWS + MAX_RETIRED_RELATIONSHIP_PEERS;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_INBOUND_PAGE: usize = 128;
const DIRECTORY_KEY: &[u8] = b"";
fn order_allocator_key(account: AccountId) -> [u8; 33] {
    let mut key = [0; 33];
    key[..32].copy_from_slice(account.as_bytes());
    key[32] = 1;
    key
}

#[derive(Clone, Debug)]
pub struct PreparedRelationshipRetirement {
    authored: bool,
    local_account: AccountId,
    peer_account: AccountId,
    document_id: DocumentId,
    retire_operation: Option<OperationId>,
    evidence: PreparedAccountEvidenceCas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipRetirementOutcome {
    Applied,
    AlreadyRetired,
    Reactivated,
    Unchanged,
    NotReserved,
    NotRetirable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationshipInboundOrderEntry {
    pub local_sequence: u64,
    pub peer_account: AccountId,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipInboundOrderPage {
    pub evidence_revision: u64,
    pub entries: Vec<RelationshipInboundOrderEntry>,
    pub next_sequence: Option<u64>,
}

fn decode_count(bytes: &[u8]) -> Result<u64, RelationshipStoreError> {
    Ok(u64::from_be_bytes(bytes.try_into().map_err(|_| {
        RelationshipStoreError::Corrupt("retirement count is invalid")
    })?))
}
pub(super) fn retired_count_in_read(
    read: &redb::ReadTransaction,
    account: AccountId,
) -> Result<u64, RelationshipStoreError> {
    read.open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
        .get(account.as_bytes().as_slice())?
        .map(|row| decode_count(row.value()))
        .transpose()
        .map(|v| v.unwrap_or(0))
}
pub(super) fn retired_counts_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
) -> Result<(u64, u64), RelationshipStoreError> {
    let table = write.open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?;
    let local = table
        .get(account.as_bytes().as_slice())?
        .map(|row| decode_count(row.value()))
        .transpose()?
        .unwrap_or(0);
    let directory = table
        .get(DIRECTORY_KEY)?
        .map(|row| decode_count(row.value()))
        .transpose()?
        .unwrap_or(0);
    Ok((local, directory))
}

impl RelationshipRepository<'_> {
    /// Captures retained peer retirements from bounded reservation metadata, without document bodies.
    pub fn retired_peers(
        &self,
        account: AccountId,
    ) -> Result<Vec<AccountId>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        Ok(reservation::account_snapshot_in_read(&read, account)?
            .into_iter()
            .filter(|row| row.retired)
            .map(|row| row.descriptor.peer_account)
            .collect())
    }

    pub fn peer_is_retired(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<bool, RelationshipStoreError> {
        let document = hub_core::document::derive_relationship_document_id(
            &hub_core::document::RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: local,
                peer_account: peer,
                generation: 1,
            },
        )
        .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
        let read = self.store.database().begin_read()?;
        Ok(read
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(keys::reservation_key(local, document).as_slice())?
            .map(|row| reservation::decode(row.value()))
            .transpose()?
            .is_some_and(|row| row.is_retired()))
    }
    pub fn prepare_retirement_batch(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
        peers: &[AccountId],
    ) -> Result<Vec<PreparedRelationshipRetirement>, RelationshipStoreError> {
        if peers.len() > 64
            || candidate.account_id() != validated.checkpoint().account_id
            || candidate.publication().is_some()
            || candidate.evidence_token() != validated.evidence_token()
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        crate::account_view::validate_checkpoint_candidate_shape(validated.checkpoint(), candidate)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let rows = candidate
            .reservations()
            .iter()
            .map(|row| (row.descriptor.peer_account, row))
            .collect::<std::collections::BTreeMap<_, _>>();
        let unique = peers
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        if unique.len() != peers.len() {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let reactivating = peers.iter().any(|peer| {
            rows.get(peer).is_some_and(|row| row.retired)
                && !validated.retirements().contains_key(peer)
        });
        if reactivating {
            let checkpoint = validated.checkpoint();
            if hub_core::codec::encode_canonical_body(&checkpoint.snapshot)
                .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
                .len()
                >= hub_core::limits::RELATIONSHIP_SNAPSHOT_ADMISSION_BYTES
                || hub_core::codec::encode_canonical_body(&checkpoint.frontier).is_err()
                || hub_core::codec::encode_canonical_body(checkpoint).is_err()
            {
                return Err(RelationshipStoreError::SnapshotSizeQuota);
            }
        }
        let evidence = candidate
            .prepared_account_cas()
            .ok_or(RelationshipStoreError::RetirementCasConflict)?;
        peers
            .iter()
            .map(|peer| {
                let row = rows
                    .get(peer)
                    .ok_or(RelationshipStoreError::MissingPeerReservation)?;
                Ok(PreparedRelationshipRetirement {
                    authored: false,
                    local_account: candidate.account_id(),
                    peer_account: *peer,
                    document_id: row.document_id,
                    retire_operation: validated.retirements().get(peer).copied(),
                    evidence: evidence.clone(),
                })
            })
            .collect()
    }

    pub fn apply_retirement_batch(
        &self,
        prepared: &[PreparedRelationshipRetirement],
    ) -> Result<Vec<(AccountId, RelationshipRetirementOutcome)>, RelationshipStoreError> {
        if prepared.len() > 64 {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let Some(first) = prepared.first() else {
            return Ok(vec![]);
        };
        let mut seen = std::collections::BTreeSet::new();
        if prepared.iter().any(|proof| {
            proof.authored
                || proof.local_account != first.local_account
                || proof.evidence.digest() != first.evidence.digest()
                || !seen.insert(proof.peer_account)
        }) {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let write = crate::durable_write(&self.store.database())?;
        crate::account_view::prepared_cas::check_in_write(&write, &first.evidence)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let outcomes = prepared
            .iter()
            .map(|proof| {
                apply_retirement_in_write(&write, proof)
                    .map(|outcome| (proof.peer_account, outcome))
            })
            .collect::<Result<Vec<_>, _>>()?;
        write.commit()?;
        Ok(outcomes)
    }
    /// Prepare a local RETIRE before publishing its source operation. The
    /// existing signed public heads and ended contact are checked here, and
    /// source+document+flag commit together through the local-source method.
    pub fn prepare_authored_retirement(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
        operation: &hub_core::governance::SignedOp,
        peer: AccountId,
    ) -> Result<PreparedRelationshipRetirement, RelationshipStoreError> {
        use hub_core::{
            codec::decode_canonical_body,
            relationship_policy::{PrivateRelationshipPolicyPayload, RelationshipRetired},
            wire::{ContactState, DeviceOperationKind, PrivateRelationshipPolicyCode},
        };
        let signed = operation;
        let local = validated.checkpoint().account_id;
        if signed.unsigned.id_body.account_id != local
            || signed.unsigned.id_body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION
            || signed.unsigned.id_body.schema_version != 1
            || signed.unsigned.id_body.scope_id
                != hub_core::governance::derive_scope_id(
                    &hub_core::governance::ScopeIdBody::account(local),
                )
                .map_err(|_| RelationshipStoreError::RetirementCasConflict)?
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let policy: PrivateRelationshipPolicyPayload =
            decode_canonical_body(signed.unsigned.id_body.payload.as_slice())
                .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        if policy.policy_kind != PrivateRelationshipPolicyCode::RETIRE
            || !policy.operation_parents.is_empty()
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let body: RelationshipRetired = decode_canonical_body(policy.body.as_slice())
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        if body.peer_account != peer {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let checkpoint = validated.checkpoint();
        let heads = validated
            .retirement_frontier(peer)
            .ok_or(RelationshipStoreError::RetirementCasConflict)?;
        if heads != policy.relationship_parents.as_slice() {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let contact = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer);
        let eligible = match contact {
            None => true,
            Some(contact) if contact.state == ContactState::IGNORED => true,
            Some(contact) if contact.state == ContactState::BLOCKED => candidate
                .sources()
                .iter()
                .flat_map(|chain| &chain.operations)
                .filter(|op| Some(op.unsigned.operation_id) == contact.private_policy_operation_id)
                .any(|op| {
                    decode_canonical_body::<PrivateRelationshipPolicyPayload>(
                        op.unsigned.id_body.payload.as_slice(),
                    )
                    .is_ok_and(|body| {
                        body.policy_kind == PrivateRelationshipPolicyCode::BLOCK
                            && body.relationship_parents.is_empty()
                    })
                }),
            Some(_) => false,
        };
        if !eligible {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let mut prepared = self.prepare_retirement(candidate, validated, peer)?;
        prepared.retire_operation = Some(signed.unsigned.operation_id);
        prepared.authored = true;
        Ok(prepared)
    }
    /// The validated reducer is the only source of the retirement verdict.
    /// Its token and the store-created revision proof bind the full current
    /// public head set; no caller-supplied head list can authorize this write.
    pub fn prepare_retirement(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
        peer: AccountId,
    ) -> Result<PreparedRelationshipRetirement, RelationshipStoreError> {
        let local = validated.checkpoint().account_id;
        if candidate.account_id() != local
            || candidate.publication().is_some()
            || candidate.evidence_token() != validated.evidence_token()
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        crate::account_view::validate_checkpoint_candidate_shape(validated.checkpoint(), candidate)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let reservation = candidate
            .reservations()
            .iter()
            .find(|r| r.descriptor.peer_account == peer)
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        if reservation.retired && !validated.retirements().contains_key(&peer) {
            // The reducer already includes the superseding public heads in
            // this full trusted snapshot. Clearing only the durable flag adds
            // no further serialized heads; reject before that flag changes.
            let checkpoint = validated.checkpoint();
            if hub_core::codec::encode_canonical_body(&checkpoint.snapshot)
                .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
                .len()
                >= hub_core::limits::RELATIONSHIP_SNAPSHOT_ADMISSION_BYTES
                || hub_core::codec::encode_canonical_body(&checkpoint.frontier).is_err()
                || hub_core::codec::encode_canonical_body(checkpoint).is_err()
            {
                return Err(RelationshipStoreError::SnapshotSizeQuota);
            }
        }
        Ok(PreparedRelationshipRetirement {
            authored: false,
            local_account: local,
            peer_account: peer,
            document_id: reservation.document_id,
            retire_operation: validated.retirements().get(&peer).copied(),
            evidence: candidate
                .prepared_account_cas()
                .ok_or(RelationshipStoreError::RetirementCasConflict)?
                .clone(),
        })
    }

    pub fn apply_retirement(
        &self,
        prepared: &PreparedRelationshipRetirement,
    ) -> Result<RelationshipRetirementOutcome, RelationshipStoreError> {
        if prepared.authored {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let write = crate::durable_write(&self.store.database())?;
        crate::account_view::prepared_cas::check_in_write(&write, &prepared.evidence)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let outcome = apply_retirement_in_write(&write, prepared)?;
        write.commit()?;
        Ok(outcome)
    }
    /// Locally drops the newest inbound request of the source holding the most pending
    /// requests, never the only request of a source and never the excluded peer. No signed
    /// IGNORE or RETIRE is written: the row is forgotten here so the sender can retry later.
    /// A stranger's pair (nothing but the peer's own requests) is forgotten whole in the same
    /// write, so the flood keeps no live peer slot, document or marker (R1/A2); any other pair
    /// keeps its evidence and the dropped request stays hidden until the sender asks again.
    pub fn evict_newest_pending_from_hot_source(
        &self,
        account: AccountId,
        exclude: AccountId,
    ) -> Result<Option<AccountId>, RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let evicted = evict_newest_pending_in_write(&write, account, Some(exclude))?;
        if evicted.is_some() {
            write.commit()?;
        }
        Ok(evicted)
    }

    /// R2/NET-10: forgets `peer`'s unanswered pair under `account` whole when it holds
    /// nothing but the peer's own requests, instead of ignoring and retiring it, so an expired
    /// stranger never takes a live or retired peer slot. Returns whether it did; any other
    /// pair is left for the caller's signed decision.
    pub fn forget_stranger_pair(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> Result<bool, RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        if !super::stranger_pair::forget_in_write(&write, account, peer)? {
            return Ok(false);
        }
        write.commit()?;
        Ok(true)
    }

    /// Test support: `count` arrival rows of made-up peers, all from `source`, before any
    /// real arrival, so a test can fill the window.
    #[cfg(any(test, feature = "test-support"))]
    pub fn insert_arrivals_for_test(
        &self,
        account: AccountId,
        count: u32,
        source: [u8; 32],
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let allocator_key = order_allocator_key(account);
        let mut next = write
            .open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
            .get(allocator_key.as_slice())?
            .map(|row| decode_count(row.value()))
            .transpose()?
            .unwrap_or(0);
        for index in 0..count {
            next += 1;
            let mut peer = [0xD0_u8; 32];
            peer[..4].copy_from_slice(&index.to_be_bytes());
            let mut key = account.as_bytes().to_vec();
            key.extend(next.to_be_bytes());
            let mut value = peer.to_vec();
            value.extend([0x5b; 48]);
            write
                .open_table(schema::RELATIONSHIP_INBOUND_ORDER)?
                .insert(key.as_slice(), value.as_slice())?;
            let mut peer_key = account.as_bytes().to_vec();
            peer_key.extend(peer);
            let mut binding = next.to_be_bytes().to_vec();
            binding.extend([0x5b; 48]);
            write
                .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
                .insert(peer_key.as_slice(), binding.as_slice())?;
            write
                .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?
                .insert(peer_key.as_slice(), source.as_slice())?;
        }
        write
            .open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
            .insert(allocator_key.as_slice(), next.to_be_bytes().as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Test support: holds (`true`) or releases one publication gate on the pair, as a staged
    /// relationship publication does.
    #[cfg(any(test, feature = "test-support"))]
    pub fn publication_gate_for_test(
        &self,
        account: AccountId,
        peer: AccountId,
        hold: bool,
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let descriptor = super::request_nodes::descriptor(account, peer)?;
        let key = keys::reservation_key(account, descriptor.document_id);
        let bytes = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        let mut row = reservation::decode(&bytes)?;
        if hold {
            row.increment_publication_gate()?;
        } else {
            row.decrement_publication_gate()?;
        }
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(key.as_slice(), reservation::encode(&row)?.as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Test support: an arrival from the same source as `newest`'s pending request, older
    /// than it, for `peer`: `newest` moves to the next arrival sequence and `peer` takes its
    /// old one, so a test can make that source the hot one with `newest` as its newest request.
    #[cfg(any(test, feature = "test-support"))]
    pub fn insert_older_inbound_for_test(
        &self,
        account: AccountId,
        peer: AccountId,
        newest: AccountId,
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mut newest_key = account.as_bytes().to_vec();
        newest_key.extend(newest.as_bytes());
        let source = write
            .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?
            .get(newest_key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(RelationshipStoreError::Corrupt("no source to copy"))?;
        let binding = write
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
            .get(newest_key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(RelationshipStoreError::Corrupt("no arrival to move"))?;
        let old_sequence = &binding[..8];
        let allocator_key = order_allocator_key(account);
        let next = write
            .open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
            .get(allocator_key.as_slice())?
            .map(|row| decode_count(row.value()))
            .transpose()?
            .unwrap_or(0)
            + 1;
        write
            .open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
            .insert(allocator_key.as_slice(), next.to_be_bytes().as_slice())?;
        let mut old_key = account.as_bytes().to_vec();
        old_key.extend(old_sequence);
        let mut new_key = account.as_bytes().to_vec();
        new_key.extend(next.to_be_bytes());
        let mut moved = next.to_be_bytes().to_vec();
        moved.extend(&binding[8..]);
        let mut newest_value = newest.as_bytes().to_vec();
        newest_value.extend(&binding[8..]);
        let mut peer_value = peer.as_bytes().to_vec();
        peer_value.extend([0x5a; 48]);
        let mut peer_binding = old_sequence.to_vec();
        peer_binding.extend([0x5a; 48]);
        let mut peer_key = account.as_bytes().to_vec();
        peer_key.extend(peer.as_bytes());
        {
            let mut order = write.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
            order.insert(new_key.as_slice(), newest_value.as_slice())?;
            order.insert(old_key.as_slice(), peer_value.as_slice())?;
        }
        {
            let mut peers = write.open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?;
            peers.insert(newest_key.as_slice(), moved.as_slice())?;
            peers.insert(peer_key.as_slice(), peer_binding.as_slice())?;
        }
        write
            .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?
            .insert(peer_key.as_slice(), source.as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// The request id locally dropped for `peer`, if any: account-view reduction omits it
    /// until the sender asks with a newer request.
    pub fn evicted_inbound_request(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> Result<Option<[u8; 16]>, RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let mut key = account.as_bytes().to_vec();
        key.extend(peer.as_bytes());
        Ok(read
            .open_table(schema::RELATIONSHIP_EVICTED_INBOUND)?
            .get(key.as_slice())?
            .map(|row| row.value().try_into().expect("checked evicted request")))
    }

    /// Forgets a local drop once the user decides about the peer.
    pub fn clear_evicted_inbound(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mut key = account.as_bytes().to_vec();
        key.extend(peer.as_bytes());
        write
            .open_table(schema::RELATIONSHIP_EVICTED_INBOUND)?
            .remove(key.as_slice())?;
        write.commit()?;
        Ok(())
    }

    pub fn oldest_pending_inbound(
        &self,
        account: AccountId,
        after: Option<u64>,
        limit: usize,
    ) -> Result<RelationshipInboundOrderPage, RelationshipStoreError> {
        if limit == 0 || limit > MAX_INBOUND_PAGE {
            return Err(RelationshipStoreError::InvalidPageRequest);
        }
        let read = self.store.database().begin_read()?;
        let revision = crate::account_evidence::revision_in_read(&read, account)?;
        let table = read.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
        if after == Some(u64::MAX) {
            return Ok(RelationshipInboundOrderPage {
                evidence_revision: revision,
                entries: Vec::new(),
                next_sequence: None,
            });
        }
        let mut start = account.as_bytes().to_vec();
        start.extend(after.map_or(0, |v| v + 1).to_be_bytes());
        let mut end = account.as_bytes().to_vec();
        end.extend(u64::MAX.to_be_bytes());
        let mut entries = Vec::new();
        let mut more = false;
        for entry in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            if entries.len() == limit {
                more = true;
                break;
            }
            if key.value().len() != 40 || value.value().len() != 80 {
                return Err(RelationshipStoreError::Corrupt(
                    "inbound order row is invalid",
                ));
            }
            entries.push(RelationshipInboundOrderEntry {
                local_sequence: u64::from_be_bytes(
                    key.value()[32..].try_into().expect("checked key"),
                ),
                peer_account: AccountId::from_bytes(
                    value.value()[..32].try_into().expect("checked peer"),
                ),
            });
        }
        Ok(RelationshipInboundOrderPage {
            evidence_revision: revision,
            next_sequence: if more {
                entries.last().map(|e| e.local_sequence)
            } else {
                None
            },
            entries,
        })
    }
}

pub(crate) fn check_authored_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedRelationshipRetirement,
    operation: &hub_core::governance::SignedOp,
) -> Result<(), RelationshipStoreError> {
    if !prepared.authored
        || prepared.retire_operation != Some(operation.unsigned.operation_id)
        || prepared.local_account != operation.unsigned.id_body.account_id
    {
        return Err(RelationshipStoreError::RetirementCasConflict);
    }
    crate::account_view::prepared_cas::check_in_write(write, &prepared.evidence)
        .map_err(|_| RelationshipStoreError::RetirementCasConflict)
}

pub(super) fn audit_metadata(
    read: &redb::ReadTransaction,
    reservations: &std::collections::BTreeMap<
        (AccountId, DocumentId),
        reservation::RelationshipPeerReservation,
    >,
    expected_directory: u64,
) -> Result<(), RelationshipStoreError> {
    let counts = read.open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?;
    let actual = counts
        .get(DIRECTORY_KEY)?
        .map(|r| decode_count(r.value()))
        .transpose()?
        .unwrap_or(0);
    if actual != expected_directory {
        return Err(RelationshipStoreError::Corrupt(
            "retirement directory count mismatches",
        ));
    }
    for row in counts.iter()? {
        let (key, value) = row?;
        decode_count(value.value())?;
        if !key.value().is_empty()
            && key.value().len() != 32
            && !(key.value().len() == 33 && key.value()[32] == 1)
        {
            return Err(RelationshipStoreError::Corrupt(
                "retirement usage key invalid",
            ));
        }
    }
    let applied = read.open_table(schema::RELATIONSHIP_RETIREMENTS)?;
    for row in applied.iter()? {
        let (key, value) = row?;
        let selector = keys::decode_reservation_key(key.value())?;
        let record: (WireVersion, AccountId, OperationId, u64) =
            postcard::from_bytes(value.value())
                .map_err(|_| RelationshipStoreError::Corrupt("retirement record invalid"))?;
        if record.0 != WireVersion::new()
            || record.2.as_bytes() == &[0; 32]
            || reservations
                .get(&selector)
                .is_none_or(|r| r.descriptor.peer_account != record.1)
            || postcard::to_allocvec(&record)
                .map_err(|_| RelationshipStoreError::Corrupt("retirement record invalid"))?
                != value.value()
        {
            return Err(RelationshipStoreError::Corrupt(
                "retirement record binding invalid",
            ));
        }
    }
    for (key, row) in reservations {
        if row.is_retired()
            && applied
                .get(keys::reservation_key(key.0, key.1).as_slice())?
                .is_none()
        {
            return Err(RelationshipStoreError::Corrupt(
                "retired reservation has no application record",
            ));
        }
    }
    let order = read.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
    let peers = read.open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?;
    let mut seen = 0u64;
    for row in order.iter()? {
        let (key, value) = row?;
        if key.value().len() != 40
            || value.value().len() != 80
            || decode_count(&key.value()[32..])? == 0
        {
            return Err(RelationshipStoreError::Corrupt("inbound order row invalid"));
        }
        let mut peer_key = key.value()[..32].to_vec();
        peer_key.extend(&value.value()[..32]);
        if peers.get(peer_key.as_slice())?.is_none_or(|r| {
            let mut expected = key.value()[32..].to_vec();
            expected.extend(&value.value()[32..]);
            r.value() != expected.as_slice()
        }) {
            return Err(RelationshipStoreError::Corrupt(
                "inbound order lookup mismatches",
            ));
        }
        seen += 1;
    }
    use redb::ReadableTableMetadata;
    if peers.len()? != seen {
        return Err(RelationshipStoreError::Corrupt(
            "inbound order count mismatches",
        ));
    }
    Ok(())
}

/// Only inbound admission calls this; sender timestamps never order eviction.
pub(super) fn record_inbound_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    request: hub_core::ids::FriendRequestId,
    event: hub_core::ids::RelationshipEventId,
    may_refresh: bool,
    source: [u8; 32],
) -> Result<(), RelationshipStoreError> {
    let mut peer_key = local.as_bytes().to_vec();
    peer_key.extend(peer.as_bytes());
    write
        .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?
        .insert(peer_key.as_slice(), source.as_slice())?;
    let previous = write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
        .get(peer_key.as_slice())?
        .map(|row| row.value().to_vec());
    if let Some(old) = &previous {
        if old.len() != 56 {
            return Err(RelationshipStoreError::Corrupt(
                "inbound order binding invalid",
            ));
        }
        // Re-encryption, retry and a refresh of the same request never reset age.
        if &old[8..24] == request.as_bytes() || !may_refresh {
            return Ok(());
        }
    }
    let allocator_key = order_allocator_key(local);
    let last = write
        .open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
        .get(allocator_key.as_slice())?
        .map(|row| decode_count(row.value()))
        .transpose()?
        .unwrap_or(0);
    let sequence = last
        .checked_add(1)
        .ok_or(RelationshipStoreError::RetiredStorageQuota)?;
    write
        .open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?
        .insert(allocator_key.as_slice(), sequence.to_be_bytes().as_slice())?;
    let mut key = local.as_bytes().to_vec();
    key.extend(sequence.to_be_bytes());
    let mut value = peer.as_bytes().to_vec();
    value.extend(request.as_bytes());
    value.extend(event.as_bytes());
    let mut binding = sequence.to_be_bytes().to_vec();
    binding.extend(request.as_bytes());
    binding.extend(event.as_bytes());
    if let Some(old) = previous {
        let mut old_key = local.as_bytes().to_vec();
        old_key.extend(&old[..8]);
        write
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER)?
            .remove(old_key.as_slice())?
            .ok_or(RelationshipStoreError::Corrupt("inbound order row missing"))?;
    }
    write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER)?
        .insert(key.as_slice(), value.as_slice())?;
    write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
        .insert(peer_key.as_slice(), binding.as_slice())?;
    Ok(())
}
/// [`RelationshipRepository::evict_newest_pending_from_hot_source`] in `write`; `exclude`
/// names a peer never dropped.
pub(super) fn evict_newest_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    exclude: Option<AccountId>,
) -> Result<Option<AccountId>, RelationshipStoreError> {
    let entries = {
        let order = write.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
        let sources = write.open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?;
        let nodes = write.open_table(schema::RELATIONSHIP_REQUEST_NODES)?;
        let mut start = account.as_bytes().to_vec();
        start.extend(0_u64.to_be_bytes());
        let mut end = account.as_bytes().to_vec();
        end.extend(u64::MAX.to_be_bytes());
        // Ordered by the request's signed creation time, then its id, so every device of the
        // account drops the same strangers (never by a device's own arrival order).
        let mut entries = Vec::<([u8; 32], (u64, [u8; 16]), u64, AccountId, [u8; 16])>::new();
        for entry in order.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            if key.value().len() != 40 || value.value().len() != 80 {
                return Err(RelationshipStoreError::Corrupt(
                    "inbound order row is invalid",
                ));
            }
            let sequence = u64::from_be_bytes(key.value()[32..].try_into().expect("checked key"));
            let peer = AccountId::from_bytes(value.value()[..32].try_into().expect("checked peer"));
            if Some(peer) == exclude {
                continue;
            }
            let request = <[u8; 16]>::try_from(&value.value()[32..48]).expect("checked request");
            let event = hub_core::ids::RelationshipEventId::from_bytes(
                value.value()[48..80].try_into().expect("checked event"),
            );
            let signed = super::request_nodes::rows::get(account, peer, event, &nodes)?
                .and_then(|bytes| bytes.decode_preserving_unknown().ok())
                .map(|(plain, _)| (plain.created_at, request));
            // A row with no stored request keeps its arrival place, oldest of all.
            let created = signed.unwrap_or((0, {
                let mut tie = [0_u8; 16];
                tie[8..].copy_from_slice(&sequence.to_be_bytes());
                tie
            }));
            let mut peer_key = account.as_bytes().to_vec();
            peer_key.extend(peer.as_bytes());
            let source = sources.get(peer_key.as_slice())?.map_or_else(
                || *peer.as_bytes(),
                |row| {
                    let mut source = [0_u8; 32];
                    source.copy_from_slice(row.value());
                    source
                },
            );
            entries.push((source, created, sequence, peer, request));
        }
        entries
    };
    // The shared request-window rule (the mailbox pools use it too): the source holding
    // the most pending requests loses its newest one. A pending row is the only copy but
    // its sender may ask again, so a source's only request is never dropped.
    let victim = hub_core::request_fairness::flood_victim(
        &entries,
        |entry| (entry.0, entry.1),
        |_| Ok::<_, RelationshipStoreError>(hub_core::request_fairness::Custody::Local),
    )?;
    let Some(&(_, _, sequence, peer, request)) = victim.and_then(|index| entries.get(index)) else {
        return Ok(None);
    };
    let mut peer_key = account.as_bytes().to_vec();
    peer_key.extend(peer.as_bytes());
    let mut key = account.as_bytes().to_vec();
    key.extend(sequence.to_be_bytes());
    let removed = {
        let mut table = write.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
        table
            .remove(key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(RelationshipStoreError::Corrupt("inbound order row missing"))?
    };
    if removed.len() != 80
        || &removed[..32] != peer.as_bytes()
        || &removed[32..48] != request.as_slice()
    {
        return Err(RelationshipStoreError::Corrupt(
            "inbound order binding mismatches",
        ));
    }
    write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
        .remove(peer_key.as_slice())?;
    write
        .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?
        .remove(peer_key.as_slice())?;
    if !super::stranger_pair::forget_in_write(write, account, peer)? {
        let mut evicted_key = account.as_bytes().to_vec();
        evicted_key.extend(peer.as_bytes());
        let mut table = write.open_table(schema::RELATIONSHIP_EVICTED_INBOUND)?;
        table.insert(evicted_key.as_slice(), request.as_slice())?;
    }
    Ok(Some(peer))
}

/// How many arrival rows `account` holds: its window of others' unanswered requests.
pub(super) fn inbound_count_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
) -> Result<usize, RelationshipStoreError> {
    let mut start = account.as_bytes().to_vec();
    start.extend(0_u64.to_be_bytes());
    let mut end = account.as_bytes().to_vec();
    end.extend(u64::MAX.to_be_bytes());
    let order = write.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
    let mut count = 0;
    for entry in order.range(start.as_slice()..=end.as_slice())? {
        entry?;
        count += 1;
    }
    Ok(count)
}

/// Drops `peer`'s arrival order, source and evicted-request marker under `local`: the pair
/// is forgotten (R1/R2).
pub(super) fn forget_inbound_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<(), RelationshipStoreError> {
    remove_inbound_order_in_write(write, local, peer)?;
    let mut key = local.as_bytes().to_vec();
    key.extend(peer.as_bytes());
    write
        .open_table(schema::RELATIONSHIP_EVICTED_INBOUND)?
        .remove(key.as_slice())?;
    Ok(())
}

pub(super) fn remove_inbound_order_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, RelationshipStoreError> {
    let mut peer_key = local.as_bytes().to_vec();
    peer_key.extend(peer.as_bytes());
    let old = write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
        .get(peer_key.as_slice())?
        .map(|row| row.value().to_vec());
    let Some(old) = old else {
        return Ok(false);
    };
    if old.len() != 56 {
        return Err(RelationshipStoreError::Corrupt(
            "inbound order binding invalid",
        ));
    }
    let mut key = local.as_bytes().to_vec();
    key.extend(&old[..8]);
    {
        let mut table = write.open_table(schema::RELATIONSHIP_INBOUND_ORDER)?;
        let row = table
            .remove(key.as_slice())?
            .ok_or(RelationshipStoreError::Corrupt("inbound order row missing"))?;
        let mut expected = peer.as_bytes().to_vec();
        expected.extend(&old[8..]);
        if row.value() != expected.as_slice() {
            return Err(RelationshipStoreError::Corrupt(
                "inbound order binding mismatches",
            ));
        }
    }
    write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_PEERS)?
        .remove(peer_key.as_slice())?;
    write
        .open_table(schema::RELATIONSHIP_INBOUND_SOURCES)?
        .remove(peer_key.as_slice())?;
    Ok(true)
}
fn write_application_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedRelationshipRetirement,
    key: &[u8],
) -> Result<(), RelationshipStoreError> {
    let operation = prepared
        .retire_operation
        .ok_or(RelationshipStoreError::RetirementCasConflict)?;
    let bytes = postcard::to_allocvec(&(
        WireVersion::new(),
        prepared.peer_account,
        operation,
        prepared.evidence.revision(),
    ))
    .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
    write
        .open_table(schema::RELATIONSHIP_RETIREMENTS)?
        .insert(key, bytes.as_slice())?;
    Ok(())
}

pub(crate) fn apply_retirement_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedRelationshipRetirement,
) -> Result<RelationshipRetirementOutcome, RelationshipStoreError> {
    let key = keys::reservation_key(prepared.local_account, prepared.document_id);
    let row = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(key.as_slice())?
        .map(|r| reservation::decode(r.value()))
        .transpose()?;
    let Some(mut row) = row else {
        return Ok(RelationshipRetirementOutcome::NotReserved);
    };
    if row.descriptor.peer_account != prepared.peer_account
        || row.local_account != prepared.local_account
    {
        return Err(RelationshipStoreError::RetirementCasConflict);
    }
    let retiring = prepared.retire_operation.is_some();
    // Never-brick R3: a hold guards only in-flight publications (the gate count), so it never
    // keeps a settled pair from retiring.
    if retiring
        && (row.publication_gate_count != 0
            || crate::outbox::retirement_blocked_in_write(
                write,
                prepared.local_account,
                prepared.peer_account,
            )
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?)
    {
        return Ok(RelationshipRetirementOutcome::NotRetirable);
    }
    if retiring {
        crate::dm_history_share::remove_dm_history_share_contact_in_write(
            write,
            prepared.local_account,
            prepared.peer_account,
        )?;
        crate::device_route::remove_retired_peer_routes_in_write(
            write,
            prepared.local_account,
            prepared.peer_account,
        )?;
        // Never-brick A2: a request this device dropped for fair room ends with the pair; its
        // marker never outlives it.
        let mut evicted_key = prepared.local_account.as_bytes().to_vec();
        evicted_key.extend(prepared.peer_account.as_bytes());
        write
            .open_table(schema::RELATIONSHIP_EVICTED_INBOUND)?
            .remove(evicted_key.as_slice())?;
    }
    if row.is_retired() == retiring {
        if retiring {
            let removed = remove_inbound_order_in_write(
                write,
                prepared.local_account,
                prepared.peer_account,
            )?;
            let old = write
                .open_table(schema::RELATIONSHIP_RETIREMENTS)?
                .get(key.as_slice())?
                .map(|row| {
                    postcard::from_bytes::<(WireVersion, AccountId, OperationId, u64)>(row.value())
                })
                .transpose()
                .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
            let changed = old.is_none_or(|old| Some(old.2) != prepared.retire_operation);
            if changed {
                write_application_in_write(write, prepared, key.as_slice())?;
            }
            if changed || removed {
                crate::account_evidence::touch_peer_in_write(
                    write,
                    prepared.local_account,
                    prepared.peer_account,
                )?;
                return Ok(RelationshipRetirementOutcome::Applied);
            }
        }
        return Ok(if retiring {
            RelationshipRetirementOutcome::AlreadyRetired
        } else {
            RelationshipRetirementOutcome::Unchanged
        });
    }
    if row.publication_gate_count != 0 {
        return Ok(RelationshipRetirementOutcome::NotRetirable);
    }
    row.release_settled_hold();
    let (local, directory) = retired_counts_in_write(write, prepared.local_account)?;
    let account_usage = repository::read_account_usage(write, prepared.local_account)?;
    let directory_usage = repository::read_directory_usage(write)?;
    let (next_local, next_directory) = if retiring {
        if local >= MAX_RETIRED_RELATIONSHIP_PEERS as u64
            || directory >= MAX_RETIRED_RELATIONSHIP_PEERS as u64
        {
            return Err(RelationshipStoreError::RetiredStorageQuota);
        }
        (local.checked_add(1), directory.checked_add(1))
    } else {
        if u64::from(account_usage.peer_reservation_count)
            .checked_sub(local)
            .ok_or(RelationshipStoreError::Corrupt(
                "retired count exceeds reservations",
            ))?
            >= repository::MAX_RELATIONSHIP_PEERS_PER_ACCOUNT
            || u64::from(directory_usage.peer_reservation_count)
                .checked_sub(directory)
                .ok_or(RelationshipStoreError::Corrupt(
                    "directory retired count exceeds reservations",
                ))?
                >= repository::MAX_RELATIONSHIP_PEERS_PER_DIRECTORY
        {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        (local.checked_sub(1), directory.checked_sub(1))
    };
    let (next_local, next_directory) = (
        next_local.ok_or(RelationshipStoreError::RetiredStorageQuota)?,
        next_directory.ok_or(RelationshipStoreError::RetiredStorageQuota)?,
    );
    row.set_retired(retiring);
    write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .insert(key.as_slice(), reservation::encode(&row)?.as_slice())?;
    // The application record is metadata, not a substitute for retained
    // signed source or lane records. Reactivation keeps the last RETIRE.
    if let Some(operation) = prepared.retire_operation {
        let bytes = postcard::to_allocvec(&(
            WireVersion::new(),
            prepared.peer_account,
            operation,
            prepared.evidence.revision(),
        ))
        .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        write
            .open_table(schema::RELATIONSHIP_RETIREMENTS)?
            .insert(key.as_slice(), bytes.as_slice())?;
    }
    if retiring {
        remove_inbound_order_in_write(write, prepared.local_account, prepared.peer_account)?;
    }
    {
        let mut counts = write.open_table(schema::RELATIONSHIP_RETIREMENT_USAGE)?;
        counts.insert(
            prepared.local_account.as_bytes().as_slice(),
            next_local.to_be_bytes().as_slice(),
        )?;
        counts.insert(DIRECTORY_KEY, next_directory.to_be_bytes().as_slice())?;
    }
    // Bulk usage and anti-replay pins stay unchanged. This touch invalidates
    // any cached projection or action proof prepared before this flag.
    crate::account_evidence::touch_peer_in_write(
        write,
        prepared.local_account,
        prepared.peer_account,
    )?;

    Ok(if retiring {
        RelationshipRetirementOutcome::Applied
    } else {
        RelationshipRetirementOutcome::Reactivated
    })
}
