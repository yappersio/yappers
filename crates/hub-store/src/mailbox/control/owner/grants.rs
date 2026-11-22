//! Grant decisions converge in individual bounded rows; no 15-MiB read-modify-write ledger exists.

use super::*;
use hub_core::mailbox::{
    grant_merge::{GrantMergeError, merge_pending_grant_updates},
    grants::{
        GrantKind, GrantState, GrantUpdate, MAX_ACTIVE_GRANTS, MAX_RETIRED_GRANTS, WakeGrant,
        inspect_decision,
    },
    ids::GrantId,
    storage_types::client_control::ClientGrantCounts,
};

/// At most 64 exact decisions and one MiB per owner reconciliation turn.
pub struct OwnGrantPage {
    /// Exact decisions ordered by kind and grant ID.
    pub updates: Vec<CanonicalBytes<GrantUpdate, 219>>,
    /// Exclusive fixed key continuation; None means this prefix ended.
    pub after: Option<Vec<u8>>,
}
impl MailboxRepository<'_> {
    /// Point-reads one exact grant decision, including retained unknown semantics without granting rights.
    pub fn own_grant_decision(
        &self,
        account: AccountId,
        store: StoreId,
        kind: GrantKind,
        id: GrantId,
    ) -> MailboxResult<Option<CanonicalBytes<GrantUpdate, 219>>> {
        let read = self.store.database().begin_read()?;
        let key = decision_key(account, store, kind, id);
        let bytes = read
            .open_table(schema::MAILBOX_OWN_GRANTS)?
            .get(key.as_slice())?
            .map(|v| v.value().to_vec());
        bytes
            .map(CanonicalBytes::from_bytes_preserving_unknown)
            .transpose()
            .map_err(Into::into)
    }
    /// Whether `store`'s plan already holds its most active grants of `account`: a new grant
    /// there would be refused by the store, so the client authors none (owner 2026-11-22: a full
    /// plan is its own answer, never a stalled replay).
    pub fn own_grants_full(&self, account: AccountId, store: StoreId) -> MailboxResult<bool> {
        let Some(control) = self.store_control(account, store)? else {
            return Ok(false);
        };
        let max_grants = control.roster.decode()?.plan.decode()?.max_grants;
        let read = self.store.database().begin_read()?;
        let count_key = [b"counts/".as_slice(), account.as_bytes(), store.as_bytes()].concat();
        let active = read
            .open_table(schema::MAILBOX_OWN_GRANTS)?
            .get(count_key.as_slice())?
            .map(|value| decode_canonical_body::<ClientGrantCounts>(value.value()))
            .transpose()?
            .map_or(0, |counts| counts.active);
        Ok(active >= u32::from(max_grants))
    }
    /// Reads one bounded grant page. Unknown entries are returned intact and grant no rights.
    pub fn own_grant_page(
        &self,
        account: AccountId,
        store: StoreId,
        after: Option<&[u8]>,
        limit: usize,
    ) -> MailboxResult<OwnGrantPage> {
        let prefix = decision_prefix(account, store);
        if !(1..=64).contains(&limit) || after.is_some_and(|key| !key.starts_with(&prefix)) {
            return Err(MailboxError::InvalidInput("grant page cursor"));
        }
        let database = self.store.database();
        let read = database.begin_read()?;
        let table = read.open_table(schema::MAILBOX_OWN_GRANTS)?;
        let mut end = prefix.clone();
        end.extend_from_slice(&[255; 32]);
        let mut updates = Vec::new();
        let mut last = None;
        let mut more = false;
        let mut bytes = 0;
        for entry in table.range(after.unwrap_or(&prefix)..end.as_slice())? {
            let (key, value) = entry?;
            if Some(key.value()) == after {
                continue;
            }
            if updates.len() == limit || bytes + value.value().len() > 1024 * 1024 {
                more = true;
                break;
            }
            let body = CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(
                value.value().to_vec(),
            )?;
            let (update, _) = body.decode_preserving_unknown()?;
            if decision_key(account, store, update.kind, update.id).as_slice() != key.value() {
                return Err(MailboxError::Integrity("grant decision key"));
            }
            bytes += value.value().len();
            last = Some(key.value().to_vec());
            updates.push(body);
        }
        Ok(OwnGrantPage {
            updates,
            after: if more { last } else { None },
        })
    }
}
pub(in crate::mailbox::control) fn merge(
    tx: &redb::WriteTransaction,
    account: AccountId,
    incoming: &StoreGrantState,
) -> MailboxResult<()> {
    let meta_key = ledger_key(account, incoming.store_id);
    let meta = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(meta_key.as_slice())?
        .map(|v| decode_canonical_body::<StoreGrantState>(v.value()))
        .transpose()?;
    let meta = meta.unwrap_or(StoreGrantState {
        store_id: incoming.store_id,
        updates: BoundedVec::new(Vec::new())
            .map_err(|_| MailboxError::Integrity("empty grants"))?,
        ext: incoming.ext.clone(),
    });
    if meta.store_id != incoming.store_id || !meta.updates.is_empty() {
        return Err(MailboxError::Integrity("grant metadata shape"));
    }
    let count_key = [
        b"counts/".as_slice(),
        account.as_bytes(),
        incoming.store_id.as_bytes(),
    ]
    .concat();
    let mut counts = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(count_key.as_slice())?
        .map(|v| decode_canonical_body::<ClientGrantCounts>(v.value()))
        .transpose()?
        .unwrap_or(ClientGrantCounts {
            account,
            store: incoming.store_id,
            active: 0,
            retired: 0,
            ext: Default::default(),
        });
    if counts.account != account || counts.store != incoming.store_id {
        return Err(MailboxError::Integrity("grant counts identity"));
    }
    for bytes in incoming.updates.as_slice() {
        let (update, _) = bytes.decode_preserving_unknown()?;
        let key = decision_key(account, incoming.store_id, update.kind, update.id);
        let old = tx
            .open_table(schema::MAILBOX_OWN_GRANTS)?
            .get(key.as_slice())?
            .map(|v| {
                CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(
                    v.value().to_vec(),
                )
            })
            .transpose()?;
        let current = StoreGrantState {
            store_id: incoming.store_id,
            updates: BoundedVec::new(old.iter().cloned().collect())
                .map_err(|_| MailboxError::Integrity("single grant"))?,
            ext: Default::default(),
        };
        let merged =
            merge_pending_grant_updates(&current, incoming.store_id, std::slice::from_ref(bytes))
                .map_err(merge_error)?;
        let was = old.as_ref().map(active).transpose()?;
        // The GC rule dropped the decision (a revoked provider-check grant): its row leaves
        // the ledger and its digest, as it leaves the store's grant table. A revoked WAKE
        // stays here until the store acknowledges it; `retire_space_wake_grant` then drops it.
        let Some(retained) = merged.updates.as_slice().first() else {
            if let Some(was) = was {
                let count = if was {
                    &mut counts.active
                } else {
                    &mut counts.retired
                };
                *count = count
                    .checked_sub(1)
                    .ok_or(MailboxError::Integrity("grant count"))?;
                super::super::revision::bump(tx, account)?;
                invalidate_ready(tx, account, incoming.store_id)?;
                tx.open_table(schema::MAILBOX_OWN_GRANTS)?
                    .remove(key.as_slice())?;
            }
            continue;
        };
        let is = active(retained)?;
        if let Some(was) = was {
            if was {
                counts.active = counts
                    .active
                    .checked_sub(1)
                    .ok_or(MailboxError::Integrity("active grant count"))?;
            } else {
                counts.retired = counts
                    .retired
                    .checked_sub(1)
                    .ok_or(MailboxError::Integrity("retired grant count"))?;
            }
        }
        if is {
            counts.active = counts
                .active
                .checked_add(1)
                .ok_or(MailboxError::Integrity("active grant count"))?;
        } else {
            counts.retired = counts
                .retired
                .checked_add(1)
                .ok_or(MailboxError::Integrity("retired grant count"))?;
        }
        if old
            .as_ref()
            .is_none_or(|old| old.as_bytes() != retained.as_bytes())
        {
            super::super::revision::bump(tx, account)?;
            invalidate_ready(tx, account, incoming.store_id)?;
            persistence::put(tx, schema::MAILBOX_OWN_GRANTS, &key, retained.as_bytes())?;
        }
    }
    if usize::try_from(counts.active).map_or(true, |n| n > MAX_ACTIVE_GRANTS)
        || usize::try_from(counts.retired).map_or(true, |n| n > MAX_RETIRED_GRANTS)
    {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    persistence::put(
        tx,
        schema::MAILBOX_OWN_GRANTS,
        &meta_key,
        &encode_canonical_body(&meta)?,
    )?;
    persistence::put(
        tx,
        schema::MAILBOX_OWN_GRANTS,
        &count_key,
        &encode_canonical_body(&counts)?,
    )
}

fn invalidate_ready(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
) -> MailboxResult<()> {
    let key = store_key(account, store);
    let row = tx
        .open_table(schema::MAILBOX_STORE_CONTROL)?
        .get(key.as_slice())?
        .map(|bytes| decode_canonical_body::<ClientStoreControlRow>(bytes.value()))
        .transpose()?;
    if let Some(mut row) = row {
        if row.account != account || row.store != store {
            return Err(MailboxError::Integrity("grant readiness identity"));
        }
        if row.ready {
            row.ready = false;
            persistence::put(
                tx,
                schema::MAILBOX_STORE_CONTROL,
                &key,
                &encode_canonical_body(&row)?,
            )?;
        }
    }
    Ok(())
}

/// Drops one revoked WAKE decision after its store applied it at or above
/// `revision`. The row is kept until then so the revoke can reach the store
/// through the ledger replay; the store drops its own copy in the same apply.
pub(in crate::mailbox::control) fn retire_space_wake_grant(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: GrantId,
    revision: u32,
) -> MailboxResult<bool> {
    let key = decision_key(account, store, GrantKind::WAKE, id);
    let Some(bytes) = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(false);
    };
    let bytes = CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(bytes)?;
    let (update, _) = bytes.decode_preserving_unknown()?;
    if update.kind != GrantKind::WAKE || update.id != id {
        return Err(MailboxError::Integrity("retired wake decision identity"));
    }
    let grant: WakeGrant = decode_canonical_body(update.payload.as_slice())?;
    if grant.state != GrantState::REVOKED || grant.revision > revision {
        return Ok(false);
    }
    let count_key = [b"counts/".as_slice(), account.as_bytes(), store.as_bytes()].concat();
    let mut counts = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(count_key.as_slice())?
        .map(|value| decode_canonical_body::<ClientGrantCounts>(value.value()))
        .transpose()?
        .unwrap_or(ClientGrantCounts {
            account,
            store,
            active: 0,
            retired: 0,
            ext: Default::default(),
        });
    if counts.account != account || counts.store != store {
        return Err(MailboxError::Integrity("retired wake count identity"));
    }
    counts.retired = counts
        .retired
        .checked_sub(1)
        .ok_or(MailboxError::Integrity("retired wake count"))?;
    tx.open_table(schema::MAILBOX_OWN_GRANTS)?
        .remove(key.as_slice())?;
    persistence::put(
        tx,
        schema::MAILBOX_OWN_GRANTS,
        &count_key,
        &encode_canonical_body(&counts)?,
    )?;
    super::super::revision::bump(tx, account)?;
    invalidate_ready(tx, account, store)?;
    Ok(true)
}

fn active(bytes: &CanonicalBytes<GrantUpdate, 219>) -> MailboxResult<bool> {
    Ok(inspect_decision(bytes)?
        .1
        .is_some_and(|(_, state)| state == GrantState::ACTIVE))
}
fn merge_error(error: GrantMergeError) -> MailboxError {
    match error {
        GrantMergeError::Canonical(error) => MailboxError::Canonical(error),
        GrantMergeError::Capacity { .. } | GrantMergeError::DecisionLimit => {
            MailboxError::Capacity(MailboxPool::Control)
        }
        _ => MailboxError::Conflict,
    }
}
pub(in crate::mailbox) fn decision_prefix(account: AccountId, store: StoreId) -> Vec<u8> {
    [
        b"decision/".as_slice(),
        account.as_bytes(),
        store.as_bytes(),
    ]
    .concat()
}
pub(in crate::mailbox) fn decision_key(
    account: AccountId,
    store: StoreId,
    kind: GrantKind,
    id: GrantId,
) -> Vec<u8> {
    [
        decision_prefix(account, store).as_slice(),
        &kind.code().to_be_bytes(),
        id.as_bytes(),
    ]
    .concat()
}
