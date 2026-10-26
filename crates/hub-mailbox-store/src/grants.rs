//! Atomic exact-byte grant decisions, bounded counts and current digest snapshots.
//!
//! Preflight the whole request before writes. Equal revisions never reinterpret
//! different bytes, and revoked entries are never pruned with message expiry.

use crate::transaction::WriteTransaction;
use crate::{
    Actor, ClockSample, RequestContext, Result, Store, StoreCommit, StoreError,
    auth::understood,
    schema,
    tables::{self, ReadTables},
};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox_next::{
        grant_digest::grant_digest,
        grants::{
            AuthorityReadGrant, Grant, GrantKind, GrantState, GrantUpdate, MAX_ACTIVE_GRANTS,
            MAX_RETIRED_GRANTS, StoreGrantState,
        },
        ids::AllocationId,
        inbox::{GrantResult, GrantResultState},
        replies::GrantBatchReply,
        requests::GrantBatch,
        storage_types::control_rows::{ControlCounter, ControlUsage, StoredGrant},
    },
};

struct Change {
    key: [u8; 18],
    order: Vec<u8>,
    row: StoredGrant,
}

impl Store {
    /// Commits understood grant updates without widening stale or conflicting policies.
    /// Per-entry stale/conflict outcomes commit alongside independently applied entries;
    /// quota/authorization failure aborts the complete request before any policy write.
    pub fn grant_batch(
        &self,
        actor: &Actor,
        context: &RequestContext,
        request: &GrantBatch,
        sample: ClockSample,
    ) -> Result<StoreCommit<GrantBatchReply>> {
        understood(request)?;
        self.write(sample, false, |tx, now| {
            self.grant_batch_tx(tx, actor, context, request, now)
        })
    }

    pub(crate) fn grant_batch_tx(
        &self,
        tx: &WriteTransaction,
        actor: &Actor,
        context: &RequestContext,
        request: &GrantBatch,
        now: u64,
    ) -> Result<GrantBatchReply> {
        understood(request)?;
        let access = self.current_slot(tx, actor, context)?;
        crate::dormancy::touch_slot_tx(tx, access.allocation, access.slot, now)?;
        let usage_key = usage_key(access.allocation);
        let previous: Option<ControlUsage> = tables::get(tx, schema::USAGE, &usage_key)?;
        let mut usage = previous.clone().unwrap_or(ControlUsage {
            active: 0,
            retired: 0,
            bytes: 0,
            ext: Default::default(),
        });
        let old_charge = charge_usage(previous.as_ref(), &usage_key)?;
        let mut changes = Vec::with_capacity(request.grants.len());
        let mut results = Vec::with_capacity(request.grants.len());
        for bytes in request.grants.as_slice() {
            let (update, policy) = decision(bytes)?;
            let revision = policy.map_or(0, |value| value.0);
            let active = policy.is_some_and(|value| value.1);
            let key = schema::grant_key(update.kind, update.id);
            let old: Option<StoredGrant> = tables::get(tx, schema::GRANTS, &key)?;
            let mut state = GrantResultState::APPLIED;
            let mut accepted_revision = revision;
            if let Some(old) = &old {
                if old.allocation != access.allocation {
                    return Err(StoreError::Denied);
                }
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
            }
            if state == GrantResultState::APPLIED {
                if let Some(old) = &old {
                    subtract_count(
                        &mut usage,
                        decision(&old.update)?.1.is_some_and(|value| value.1),
                    )?;
                    usage.bytes = usage
                        .bytes
                        .checked_sub(grant_charge(old)?)
                        .ok_or(StoreError::Integrity)?;
                }
                add_count(&mut usage, active)?;
                let row = StoredGrant {
                    allocation: access.allocation,
                    update: bytes.clone(),
                    epoch: access.epoch,
                    ext: old
                        .as_ref()
                        .map_or_else(Default::default, |old| old.ext.clone()),
                };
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
        if usage.active > u32::from(access.plan.max_grants)
            || usize::try_from(usage.active).map_err(|_| StoreError::Quota)? > MAX_ACTIVE_GRANTS
            || usize::try_from(usage.retired).map_err(|_| StoreError::Quota)? > MAX_RETIRED_GRANTS
        {
            return Err(StoreError::Quota);
        }
        let mut state = self.grant_state_tx(tx, access.allocation)?;
        let mut latest = std::collections::BTreeMap::new();
        for bytes in state.updates.as_slice() {
            let (body, _) = bytes.decode_preserving_unknown()?;
            latest.insert((body.kind, body.id), bytes.clone());
        }
        for change in &changes {
            let (body, _) = change.row.update.decode_preserving_unknown()?;
            latest.insert((body.kind, body.id), change.row.update.clone());
        }
        state.updates =
            BoundedVec::new(latest.into_values().collect()).map_err(|_| StoreError::Quota)?;
        let digest = digest(&state, access.allocation)?;
        if !changes.is_empty() {
            let (rate_key, rate) = control_rate(tx, access.allocation, access.slot, now)?;
            self.change_control_charge(
                tx,
                access.allocation,
                old_charge,
                charge_usage(Some(&usage), &usage_key)?,
            )?;
            for change in changes {
                tables::put(tx, schema::GRANTS, &change.key, &change.row)?;
                tables::raw_put(tx, schema::GRANT_ORDER, &change.order, &[])?;
            }
            tables::put(tx, schema::USAGE, &usage_key, &usage)?;
            tables::put(tx, schema::RATES, &rate_key, &rate)?;
        }
        Ok(GrantBatchReply {
            digest,
            results: BoundedVec::new(results).map_err(|_| StoreError::Malformed)?,
            ext: Default::default(),
        })
    }

    pub(crate) fn grant_digest_tx(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
    ) -> Result<[u8; 32]> {
        digest(&self.grant_state_tx(tx, allocation)?, allocation)
    }

    fn grant_state_tx(
        &self,
        tx: &impl ReadTables,
        allocation: AllocationId,
    ) -> Result<StoreGrantState> {
        let rows = tables::scan_prefix(
            tx,
            schema::GRANT_ORDER,
            allocation.as_bytes(),
            None,
            69_665,
            8 * 1024 * 1024,
        )?;
        if rows.len() > 69_664 {
            return Err(StoreError::Integrity);
        }
        let mut updates = Vec::with_capacity(rows.len());
        for (key, _) in rows {
            let suffix = key.get(32..).ok_or(StoreError::Integrity)?;
            if suffix.len() != 18 {
                return Err(StoreError::Integrity);
            }
            let grant: StoredGrant =
                tables::get(tx, schema::GRANTS, suffix)?.ok_or(StoreError::Integrity)?;
            if grant.allocation != allocation {
                return Err(StoreError::Integrity);
            }
            let (update, _) = grant.update.decode_preserving_unknown()?;
            if schema::grant_key(update.kind, update.id).as_slice() != suffix {
                return Err(StoreError::Integrity);
            }
            updates.push(grant.update);
        }
        Ok(StoreGrantState {
            store_id: self.config.store_id,
            updates: BoundedVec::new(updates).map_err(|_| StoreError::Integrity)?,
            ext: Default::default(),
        })
    }
}

fn digest(state: &StoreGrantState, allocation: AllocationId) -> Result<[u8; 32]> {
    grant_digest(state, allocation).map_err(|error| match error {
        hub_core::mailbox_next::grant_digest::GrantDigestError::Canonical(error) => {
            StoreError::Canonical(error)
        }
        _ => StoreError::Integrity,
    })
}

fn decision(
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
fn grant_charge(row: &StoredGrant) -> Result<u64> {
    u64::try_from(encode_canonical_body(row)?.len() + 18 + 50).map_err(|_| StoreError::Quota)
}
fn charge_usage(usage: Option<&ControlUsage>, key: &[u8]) -> Result<u64> {
    match usage {
        None => Ok(0),
        Some(usage) => usage
            .bytes
            .checked_add(
                u64::try_from(encode_canonical_body(usage)?.len() + key.len())
                    .map_err(|_| StoreError::Quota)?,
            )
            .ok_or(StoreError::Quota),
    }
}
fn control_rate(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: hub_core::mailbox_next::ids::SlotId,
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
    if counter.count >= 120 {
        return Err(StoreError::RetryLater);
    }
    counter.count += 1;
    Ok((key, counter))
}

#[cfg(test)]
mod tests;
