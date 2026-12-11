//! Atomic exact-byte grant decisions, bounded counts and current digest snapshots.
//!
//! Preflight the whole request before writes. Equal revisions never reinterpret
//! different bytes. A decision the hub-core GC rule drops (`grants::retained_in_ledger`: every
//! understood revoked decision) removes its row instead of retiring it, so client and store
//! digests stay equal, and a dropped contact decision raises the allocation's revision floor
//! (`ControlUsage` `grant_floor`). A contact decision with no row at or below the floor answers
//! RETIRED and never applies, so a stale device can never re-activate a dropped grant. The
//! table and its byte charge therefore hold the live grants, never one row per contact ever
//! revoked (lifetime caps audit 2026-11-29, L12).

use crate::transaction::WriteTransaction;
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    authority::understood,
    schema,
    tables::{self, ReadTables},
};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        grants::{
            AuthorityReadGrant, Grant, GrantKind, GrantState, GrantUpdate, MAX_ACTIVE_GRANTS,
            MAX_RETIRED_GRANTS,
        },
        ids::AllocationId,
        inbox::{GrantResult, GrantResultState},
        replies::GrantBatchReply,
        requests::GrantBatch,
        storage_types::control_rows::{ControlCounter, ControlUsage, StoredGrant},
    },
};

pub(crate) mod digest;

struct Change {
    key: [u8; 18],
    order: Vec<u8>,
    row: StoredGrant,
}

impl Store {
    /// Commits understood grant updates without widening stale or conflicting policies.
    /// Per-entry stale/conflict outcomes commit alongside independently applied entries;
    /// quota/authorization failure aborts the complete request before any policy write.
    /// A changed set larger than128entries commits its decisions but returns RetryLater
    /// until bounded digest maintenance finishes; retry reports the current digest.
    pub fn grant_batch(
        &self,
        actor: &Actor,
        context: &RequestContext,
        request: &GrantBatch,
        sample: ClockSample,
    ) -> Result<StoreCommit<GrantBatchReply>> {
        understood(request)?;
        let committed = self.write(sample, false, |tx, now| {
            self.grant_batch_tx(tx, actor, context, request, now)
        })?;
        committed
            .into_outcome()
            .map(|value| StoreCommit { value })
            .ok_or(StoreError::RetryLater)
    }

    pub(crate) fn grant_batch_tx(
        &self,
        tx: &WriteTransaction,
        actor: &Actor,
        context: &RequestContext,
        request: &GrantBatch,
        now: u64,
    ) -> Result<Option<GrantBatchReply>> {
        understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        let roster = self
            .current_allocation(tx, access.allocation)?
            .roster
            .decode()?;
        crate::dormancy::touch_slot_tx(tx, access.allocation, access.slot, now)?;
        let usage_key = usage_key(access.allocation);
        let previous: Option<ControlUsage> = tables::get(tx, schema::USAGE, &usage_key)?;
        let mut usage = previous.clone().unwrap_or(ControlUsage {
            active: 0,
            retired: 0,
            bytes: 0,
            digest_bytes: 0,
            digest_generation: 0,
            digest: None,
            ext: Default::default(),
        });
        let mut floor = usage.ext.grant_floor.unwrap_or(0);
        let old_charge = charge_usage(previous.as_ref(), &usage_key)?;
        let mut changes = Vec::with_capacity(request.grants.len());
        let mut removals = Vec::new();
        let mut forgotten = Vec::new();
        let mut restrictive = true;
        let mut results = Vec::with_capacity(request.grants.len());
        for bytes in request.grants.as_slice() {
            let (update, policy) = decision(bytes)?;
            let revision = policy.map_or(0, |value| value.0);
            let active = policy.is_some_and(|value| value.1);
            let key = schema::grant_key(update.kind, update.id);
            let old: Option<StoredGrant> = tables::get(tx, schema::GRANTS, &key)?;
            let mut state = GrantResultState::APPLIED;
            let mut accepted_revision = revision;
            let binding_valid = match update.ext.allocation_tag {
                Some(tag) => {
                    hub_core::mailbox::allocation_binding::grant_id(access.allocation, &tag)
                        .map_err(|_| StoreError::Integrity)?
                        == update.id
                }
                None => false,
            };
            if !binding_valid
                || old
                    .as_ref()
                    .is_some_and(|row| row.allocation != access.allocation)
            {
                state = GrantResultState::CONFLICT;
                accepted_revision = 0;
            } else if let Some(old) = &old {
                let (current, prior_policy) = decision(&old.update)?;
                if current.kind != update.kind || current.id != update.id {
                    return Err(StoreError::Integrity);
                }
                let old_revision = prior_policy.map_or(0, |value| value.0);
                if bytes.as_bytes() == old.update.as_bytes() {
                    state = GrantResultState::STALE;
                } else if let (Some((revision, _)), Some((old_revision, _))) =
                    (policy, prior_policy)
                {
                    if revision < old_revision {
                        state = GrantResultState::STALE;
                    } else if revision == old_revision {
                        state = GrantResultState::CONFLICT;
                    }
                } else {
                    state = GrantResultState::CONFLICT;
                }
                if state != GrantResultState::APPLIED {
                    accepted_revision = old_revision;
                }
            } else if hub_core::mailbox::grants::floored(bytes)?
                .is_some_and(|revision| revision <= floor)
            {
                state = GrantResultState::RETIRED;
                accepted_revision = floor;
            }
            if state == GrantResultState::APPLIED {
                if update.kind == GrantKind::WRITE && !active {
                    forgotten.push(update.id);
                }
                let probe = if update.kind == GrantKind::WRITE && policy.is_some() {
                    Some(decode_canonical_body::<Grant>(update.payload.as_slice())?)
                } else {
                    None
                };
                let valid_probe = probe.as_ref().is_some_and(|grant| {
                    grant.ext.probe_slot == Some(access.slot)
                        && grant.max_items == 1
                        && grant.max_bytes <= 8192
                        && grant.message_wakes_per_hour == 0
                        && grant.call_wakes_per_hour == 0
                });
                if active
                    && (roster.ext.closed == Some(true)
                        || roster.ext.provisional == Some(true) && !valid_probe)
                {
                    return Err(StoreError::AllocationClosed);
                }
                if active
                    && probe
                        .as_ref()
                        .is_some_and(|grant| grant.ext.probe_slot.is_some())
                    && !valid_probe
                {
                    return Err(StoreError::Malformed);
                }
                restrictive &= policy.is_some_and(|(_, active)| !active)
                    && old
                        .as_ref()
                        .map(|row| decision(&row.update))
                        .transpose()?
                        .is_some_and(|(_, prior)| prior.is_some());
                if let Some(old) = &old {
                    usage.digest_bytes = usage
                        .digest_bytes
                        .checked_sub(digest::framed_length(old.update.as_bytes())?)
                        .ok_or(StoreError::Integrity)?;
                    subtract_count(
                        &mut usage,
                        decision(&old.update)?.1.is_some_and(|value| value.1),
                    )?;
                    usage.bytes = usage
                        .bytes
                        .checked_sub(grant_charge(old)?)
                        .ok_or(StoreError::Integrity)?;
                }
                // A revoked decision is one the shared GC rule drops once applied; the
                // owner's ledger holds it only until this acknowledgement, then retires it
                // too.
                if !hub_core::mailbox::grants::retained_in_ledger(bytes)? {
                    if let Some(revision) = hub_core::mailbox::grants::floored(bytes)? {
                        floor = floor.max(revision);
                    }
                    if old.is_some() {
                        removals.push((
                            key,
                            schema::grant_order_key(access.allocation, update.kind, update.id),
                            update.id,
                        ));
                    }
                    results.push(CanonicalBytes::from_value(&GrantResult {
                        id: update.id,
                        revision: accepted_revision,
                        state,
                        ext: Default::default(),
                    })?);
                    continue;
                }
                add_count(&mut usage, active)?;
                usage.digest_bytes = usage
                    .digest_bytes
                    .checked_add(digest::framed_length(bytes.as_bytes())?)
                    .ok_or(StoreError::Integrity)?;
                let mut row = StoredGrant {
                    allocation: access.allocation,
                    update: bytes.clone(),
                    epoch: access.epoch,
                    ext: old
                        .as_ref()
                        .map_or_else(Default::default, |old| old.ext.clone()),
                };
                row.ext.roster_revision = Some(roster.revision);
                usage.bytes = usage
                    .bytes
                    .checked_add(grant_charge(&row)?)
                    .ok_or(StoreError::Quota)?;
                changes.push(Change {
                    key,
                    order: schema::grant_order_key(access.allocation, update.kind, update.id),
                    row,
                });
            }
            results.push(CanonicalBytes::from_value(&GrantResult {
                id: update.id,
                revision: accepted_revision,
                state,
                ext: Default::default(),
            })?);
        }
        if usage.active > self.grant_ceiling(&access.plan)
            || usize::try_from(usage.active).map_err(|_| StoreError::Quota)? > MAX_ACTIVE_GRANTS
            || usize::try_from(usage.retired).map_err(|_| StoreError::Quota)? > MAX_RETIRED_GRANTS
        {
            return Err(StoreError::Quota);
        }
        let floor_raised = floor != usage.ext.grant_floor.unwrap_or(0);
        if floor_raised {
            usage.ext.grant_floor = Some(floor);
        }
        if !changes.is_empty() || !removals.is_empty() || floor_raised {
            let (rate_key, rate) = control_rate(tx, access.allocation, access.slot, now)?;
            usage.digest_generation = usage
                .digest_generation
                .checked_add(1)
                .ok_or(StoreError::Integrity)?;
            if let Some(settled) = usage.digest.take() {
                usage.ext.settled_digest = Some(settled);
            }
            let new_charge = charge_usage(Some(&usage), &usage_key)?;
            self.change_control_charge(tx, access.allocation, old_charge, new_charge)?;
            restrictive &= new_charge <= old_charge;
            for change in changes {
                tables::put(tx, schema::GRANTS, &change.key, &change.row)?;
                tables::raw_put(tx, schema::GRANT_ORDER, &change.order, &[])?;
            }
            for (key, order, _) in &removals {
                tables::delete(tx, schema::GRANTS, key)?;
                tables::delete(tx, schema::GRANT_ORDER, order)?;
            }
            for (_, _, id) in removals {
                forget_scope_tx(tx, id)?;
            }
            if !forgotten.is_empty() {
                let slots = roster
                    .slots
                    .as_slice()
                    .iter()
                    .map(|slot| Ok(slot.decode()?.slot))
                    .collect::<Result<Vec<_>>>()?;
                for grant in forgotten {
                    crate::wake::forget_sender_tx(tx, access.allocation, &slots, grant)?;
                }
            }
            usage.digest =
                digest::bounded_digest(tx, self.config.store_id, access.allocation, &usage)?;
            tables::put(tx, schema::USAGE, &usage_key, &usage)?;
            tables::put(tx, schema::RATES, &rate_key, &rate)?;
            if restrictive {
                tx.allow_restrictive_grants()?;
            }
        }
        let digest = if let Some(digest) = usage.digest {
            digest
        } else if usage.active == 0 && usage.retired == 0 {
            digest::empty(self.config.store_id, access.allocation)?
        } else {
            return Ok(None);
        };
        Ok(Some(GrantBatchReply {
            digest,
            results: BoundedVec::new(results).map_err(|_| StoreError::Malformed)?,
            ext: Default::default(),
        }))
    }

    /// The grant digest `Auth` answers with (MBX-11): the current one, or while its rebuild
    /// waits for a seat, the last finished one, so a dirty digest never refuses sign-in. A
    /// client whose own set differs from it asks again later, as for any change in flight;
    /// grant batches and their replies still need the exact current digest.
    pub(crate) fn auth_grant_digest_tx(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
    ) -> Result<[u8; 32]> {
        match tables::get::<ControlUsage>(tx, schema::USAGE, &usage_key(allocation))? {
            Some(usage) => usage
                .digest
                .or(usage.ext.settled_digest)
                .ok_or(StoreError::RetryLater),
            None => digest::empty(self.config.store_id, allocation),
        }
    }

    /// The exact current grant digest, for tests that check a rebuild finished.
    #[cfg(test)]
    pub(crate) fn grant_digest_tx(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
    ) -> Result<[u8; 32]> {
        match tables::get::<ControlUsage>(tx, schema::USAGE, &usage_key(allocation))? {
            Some(usage) => usage.digest.ok_or(StoreError::RetryLater),
            None => digest::empty(self.config.store_id, allocation),
        }
    }
}

pub(crate) fn decision(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
) -> Result<(GrantUpdate, Option<(u32, bool)>)> {
    let (update, unknown) = bytes.decode_preserving_unknown()?;
    if unknown.is_some() {
        return Ok((update, None));
    }
    let policy = match update.kind {
        GrantKind::WRITE => {
            let grant: Grant = decode_canonical_body(update.payload.as_slice())?;
            Some((grant.revision, grant.state == GrantState::ACTIVE))
        }
        GrantKind::AUTHORITY_READ => {
            let grant: AuthorityReadGrant = decode_canonical_body(update.payload.as_slice())?;
            Some((grant.revision, grant.state == GrantState::ACTIVE))
        }
        GrantKind::WAKE => {
            let grant: hub_core::mailbox::grants::WakeGrant =
                decode_canonical_body(update.payload.as_slice())?;
            Some((grant.revision, grant.state == GrantState::ACTIVE))
        }
        _ => None,
    };
    Ok((update, policy))
}
fn subtract_count(usage: &mut ControlUsage, active: bool) -> Result<()> {
    let count = if active {
        &mut usage.active
    } else {
        &mut usage.retired
    };
    *count = count.checked_sub(1).ok_or(StoreError::Integrity)?;
    Ok(())
}
fn add_count(usage: &mut ControlUsage, active: bool) -> Result<()> {
    let count = if active {
        &mut usage.active
    } else {
        &mut usage.retired
    };
    *count = count.checked_add(1).ok_or(StoreError::Quota)?;
    Ok(())
}
pub(crate) fn usage_key(allocation: AllocationId) -> Vec<u8> {
    [b"control/".as_slice(), allocation.as_bytes()].concat()
}
/// Index key and row overhead charged per grant beside its encoded row.
pub(crate) const GRANT_ROW_OVERHEAD: usize = 18 + 50;
pub(crate) fn grant_charge(row: &StoredGrant) -> Result<u64> {
    u64::try_from(encode_canonical_body(row)?.len() + GRANT_ROW_OVERHEAD)
        .map_err(|_| StoreError::Quota)
}
fn charge_usage(usage: Option<&ControlUsage>, key: &[u8]) -> Result<u64> {
    match usage {
        None => Ok(0),
        Some(usage) => usage
            .bytes
            .checked_add(
                u64::try_from(ControlUsage::MAX_BODY_BYTES + key.len())
                    .map_err(|_| StoreError::Quota)?,
            )
            .ok_or(StoreError::Quota),
    }
}
fn control_rate(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: hub_core::mailbox::ids::SlotId,
    now: u64,
) -> Result<(Vec<u8>, ControlCounter)> {
    let key = [b"grant/".as_slice(), &schema::slot_key(allocation, slot)].concat();
    let mut counter: ControlCounter =
        tables::get(tx, schema::RATES, &key)?.unwrap_or(ControlCounter {
            bucket: now / 60_000,
            count: 0,
            ext: Default::default(),
        });
    if counter.bucket != now / 60_000 {
        counter.bucket = now / 60_000;
        counter.count = 0;
    }
    if counter.count >= crate::policy::GRANT_BATCHES_PER_MINUTE {
        return Err(StoreError::RetryLater);
    }
    counter.count += 1;
    Ok((key, counter))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pressure_tests;

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod digest_tests;
#[cfg(test)]
mod floor_tests;
#[cfg(test)]
mod gc_tests;

/// MBX-14: once no grant of any kind holds `id`, its writer and wake rate rows go, and its
/// usage row goes as soon as no copy written through it is left (the last release, `data.rs`,
/// calls this again). Nothing of a removed grant outlives it.
pub(crate) fn forget_scope_tx(
    tx: &WriteTransaction,
    id: hub_core::mailbox::ids::GrantId,
) -> Result<()> {
    for kind in [GrantKind::WRITE, GrantKind::AUTHORITY_READ, GrantKind::WAKE] {
        if tables::raw_get(tx, schema::GRANTS, &schema::grant_key(kind, id))?.is_some() {
            return Ok(());
        }
    }
    crate::rate::forget_scope(tx, crate::quota::Scope::Grant(id))?;
    let key = crate::quota::Scope::Grant(id).key();
    if tables::get::<hub_core::mailbox::storage_types::data_rows::UsageRow>(
        tx,
        schema::USAGE,
        &key,
    )?
    .is_some_and(|usage| usage.items == 0 && usage.bytes == 0)
    {
        tables::delete(tx, schema::USAGE, &key)?;
    }
    Ok(())
}
