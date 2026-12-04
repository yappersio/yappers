//! L11 retirement: a RETIRE folds the incarnations it names into the account's retired set
//! (`retired_set`), which deletes their records and, once no live incarnation remains, the
//! pair; and the arrival order and eviction of others' unanswered requests.
use super::{RelationshipRepository, RelationshipStoreError};
use crate::{UntrustedAccountViewEvidence, account_view::PreparedAccountEvidenceCas, schema};
use hub_core::ids::{AccountId, OperationId, RelationshipEventId};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use redb::{ReadableDatabase, ReadableTable};

/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_INBOUND_PAGE: usize = 128;
fn order_allocator_key(account: AccountId) -> [u8; 33] {
    let mut key = [0; 33];
    key[..32].copy_from_slice(account.as_bytes());
    key[32] = 1;
    key
}

/// A RETIRE this device authored, checked against the account evidence it was prepared from:
/// its source append folds the incarnations it names in the same write.
#[derive(Clone, Debug)]
pub struct PreparedRelationshipRetirement {
    local_account: AccountId,
    peer_account: AccountId,
    retire_operation: OperationId,
    incarnations: Vec<RelationshipEventId>,
    evidence: PreparedAccountEvidenceCas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipRetirementOutcome {
    /// The retired set grew; the retired incarnations' records are deleted (the pair too, when
    /// no live incarnation remains).
    Applied,
    /// Every named incarnation was already retired.
    AlreadyRetired,
    /// A publication of the pair is in flight or its messages wait: retire later.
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
        RelationshipStoreError::Corrupt("inbound order counter is invalid")
    })?))
}

impl RelationshipRepository<'_> {
    /// Prepares a RETIRE this device signs before its source append: the RETIRE names the
    /// incarnations of `peer`'s pair the view still holds live and their part of the pair's
    /// retirement frontier, and the pair's contact is one a RETIRE may end (none, ignored, or
    /// blocked with no relationship parent). The source append folds it in the same write.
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
        if candidate.account_id() != local
            || candidate.publication().is_some()
            || candidate.evidence_token() != validated.evidence_token()
            || signed.unsigned.id_body.account_id != local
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
        crate::account_view::validate_checkpoint_candidate_shape(validated.checkpoint(), candidate)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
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
        // The named heads are the pair's frontier, and all of the named incarnations' part of
        // it: each named head belongs to a named incarnation, and every frontier head of one
        // is named.
        let heads = validated
            .retirement_frontier(peer)
            .ok_or(RelationshipStoreError::RetirementCasConflict)?;
        let named: std::collections::BTreeSet<_> = body.incarnations().iter().copied().collect();
        for head in heads {
            let incarnation = self
                .incarnation_of(local, peer, *head)?
                .ok_or(RelationshipStoreError::RetirementCasConflict)?;
            if named.contains(&incarnation) != policy.relationship_parents.as_slice().contains(head)
            {
                return Err(RelationshipStoreError::RetirementCasConflict);
            }
        }
        if policy
            .relationship_parents
            .as_slice()
            .iter()
            .any(|parent| !heads.contains(parent))
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        let contact = validated
            .checkpoint()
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
        Ok(PreparedRelationshipRetirement {
            local_account: local,
            peer_account: peer,
            retire_operation: signed.unsigned.operation_id,
            incarnations: body.incarnations().to_vec(),
            evidence: candidate
                .prepared_account_cas()
                .ok_or(RelationshipStoreError::RetirementCasConflict)?
                .clone(),
        })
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
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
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
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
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
        let key = super::keys::reservation_key(account, descriptor.document_id);
        let bytes = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        let mut row = super::reservation::decode(&bytes)?;
        if hold {
            row.increment_publication_gate()?;
        } else {
            row.decrement_publication_gate()?;
        }
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(key.as_slice(), super::reservation::encode(&row)?.as_slice())?;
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
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
            .get(allocator_key.as_slice())?
            .map(|row| decode_count(row.value()))
            .transpose()?
            .unwrap_or(0)
            + 1;
        write
            .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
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
    if prepared.retire_operation != operation.unsigned.operation_id
        || prepared.local_account != operation.unsigned.id_body.account_id
    {
        return Err(RelationshipStoreError::RetirementCasConflict);
    }
    crate::account_view::prepared_cas::check_in_write(write, &prepared.evidence)
        .map_err(|_| RelationshipStoreError::RetirementCasConflict)
}

pub(super) fn audit_metadata(read: &redb::ReadTransaction) -> Result<(), RelationshipStoreError> {
    for row in read
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
        .iter()?
    {
        let (key, value) = row?;
        decode_count(value.value())?;
        if !(key.value().len() == 33 && key.value()[32] == 1) {
            return Err(RelationshipStoreError::Corrupt(
                "inbound order allocator key invalid",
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
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
        .get(allocator_key.as_slice())?
        .map(|row| decode_count(row.value()))
        .transpose()?
        .unwrap_or(0);
    let sequence = last.checked_add(1).ok_or(RelationshipStoreError::Corrupt(
        "inbound order sequence overflows",
    ))?;
    write
        .open_table(schema::RELATIONSHIP_INBOUND_ORDER_ALLOCATOR)?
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
/// Folds an authored RETIRE in the write of its source append ([`super::retired_set`]): the
/// retired set grows by the incarnations it names, their records go, and a pair left with no
/// live incarnation is forgotten whole. A pair with a publication in flight or messages that
/// still wait is not retired now.
pub(crate) fn apply_retirement_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedRelationshipRetirement,
) -> Result<RelationshipRetirementOutcome, RelationshipStoreError> {
    let (local, peer) = (prepared.local_account, prepared.peer_account);
    // Never-brick R3: a hold guards only in-flight publications (the gate count), so it never
    // keeps a settled pair from retiring.
    if super::reservation::publication_gate_in_write(write, local, peer)? != 0
        || crate::outbox::retirement_blocked_in_write(write, local, peer)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?
    {
        return Ok(RelationshipRetirementOutcome::NotRetirable);
    }
    Ok(
        match super::retired_set::retire_in_write(write, local, peer, &prepared.incarnations)? {
            super::retired_set::RetiredIncarnationsOutcome::AlreadyRetired => {
                RelationshipRetirementOutcome::AlreadyRetired
            }
            super::retired_set::RetiredIncarnationsOutcome::Retired
            | super::retired_set::RetiredIncarnationsOutcome::Forgotten => {
                RelationshipRetirementOutcome::Applied
            }
        },
    )
}
