//! Durable page reservations prevent restart or cancellation from renewing foreground budgets.
use super::{MailboxError, MailboxPool, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::storage_types::client_acquisition::{
        ClientAcquisitionBudget, RECORD_REPLY_WIRE_BYTES,
    },
};
use redb::{ReadableTable, ReadableTableMetadata};

/// Automatic per-contact authority allowance in one corrected UTC day; complete response
/// bytes, including framing, are conservatively charged against this data limit.
pub const CONTACT_AUTHORITY_BYTES: u64 = 65 * 1024 * 1024;
/// Automatic authority bytes across all local accounts in one corrected UTC day.
pub const GLOBAL_AUTHORITY_BYTES: u64 = 256 * 1024 * 1024;
// Explicit jobs must fit a protocol-maximum encoded record plus its bounded
// framing and the final latest-head recheck. One full extra response also covers
// reserving a maximum reply before a short final page refunds unused bytes.
const EXPLICIT_WIRE_HEADROOM: u64 = super::restore::MAX_STAGED_RECORD_PAGES as u64
    * (RECORD_REPLY_WIRE_BYTES as u64 - 262_000)
    + RECORD_REPLY_WIRE_BYTES as u64;
/// Explicit authority job limit, including complete framing and a latest-head recheck.
pub const EXPLICIT_AUTHORITY_BYTES: u64 = CONTACT_AUTHORITY_BYTES + EXPLICIT_WIRE_HEADROOM;
/// Explicit recovery job limit, including complete framing and a latest-head recheck.
pub const EXPLICIT_RECOVERY_BYTES: u64 = 128 * 1024 * 1024 + EXPLICIT_WIRE_HEADROOM;
const DAY_MS: u64 = 86_400_000;
const SNAPSHOT_INTERVAL_MS: u64 = 60_000;
/// bound: live -- one acquisition budget row per (peer, retry) in use: a day's automatic rows
/// expire after it (pruned when the table fills) and a retry's row goes when it finishes.
pub(in crate::mailbox) const MAX_BUDGET_ROWS: u64 = 8193;

/// Stable local recovery allowance identity; reconnects retain the original nonce's budget.
pub fn recovery_attempt(nonce: &[u8; 32]) -> [u8; 16] {
    let mut id = [0; 16];
    for (target, byte) in id.iter_mut().zip(blake3::hash(nonce).as_bytes()) {
        *target = *byte;
    }
    id
}

/// Explicit user retries have one separate bounded allowance per durable retry job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquisitionMode {
    /// Ordinary foreground/setup work subject to both automatic daily allowances.
    Automatic,
    /// A user-requested foreground retry, capped by `EXPLICIT_AUTHORITY_BYTES`.
    ExplicitRetry([u8; 16]),
    /// Explicit seed recovery, capped by `EXPLICIT_RECOVERY_BYTES`.
    ExplicitRecovery([u8; 16]),
}
/// Closed reservation retained on cancellation; successful exact replies can refund unused bytes.
pub struct AcquisitionReservation {
    account: AccountId,
    peer: AccountId,
    mode: AcquisitionMode,
    day: u64,
    bytes: u64,
    generation: u64,
}
impl MailboxRepository<'_> {
    /// Releases a finished explicit scope; active or resumable owners keep their original allowance.
    pub fn finish_acquisition_retry(
        &self,
        account: AccountId,
        peer: AccountId,
        retry: [u8; 16],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        finish_retry_in_write(&tx, account, peer, retry)?;
        tx.commit()?;
        Ok(())
    }
    /// Reserves a bounded response before issuing any network request.
    pub fn reserve_acquisition_bytes(
        &self,
        account: AccountId,
        peer: AccountId,
        mode: AcquisitionMode,
        now_ms: u64,
        bytes: u64,
    ) -> MailboxResult<AcquisitionReservation> {
        if bytes == 0
            || bytes > RECORD_REPLY_WIRE_BYTES as u64
            || matches!(mode,AcquisitionMode::ExplicitRetry(job)|AcquisitionMode::ExplicitRecovery(job) if job==[0;16])
        {
            return Err(MailboxError::InvalidInput("acquisition reservation"));
        }
        let database = self.store.database();
        let tx = crate::durable_write(&database)?;
        let day = now_ms / DAY_MS;
        let scopes = match mode {
            AcquisitionMode::Automatic => vec![
                (None, None, None, GLOBAL_AUTHORITY_BYTES),
                (Some(account), Some(peer), None, CONTACT_AUTHORITY_BYTES),
            ],
            AcquisitionMode::ExplicitRetry(job) => vec![(
                Some(account),
                Some(peer),
                Some(job),
                EXPLICIT_AUTHORITY_BYTES,
            )],
            AcquisitionMode::ExplicitRecovery(job) => {
                vec![(
                    Some(account),
                    Some(peer),
                    Some(job),
                    EXPLICIT_RECOVERY_BYTES,
                )]
            }
        };
        for (owner, remote, retry, limit) in scopes {
            let mut row = load(&tx, owner, remote, retry, day)?;
            if retry.is_none() {
                advance_day(&mut row, day)?;
            }
            row.bytes = row
                .bytes
                .checked_add(bytes)
                .filter(|total| *total <= limit)
                .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
            put(&tx, &row, now_ms)?;
        }
        tx.commit()?;
        Ok(AcquisitionReservation {
            account,
            peer,
            mode,
            day,
            bytes,
            generation: database.generation(),
        })
    }
    /// Reconciles a successful reply's exact complete wire byte count. Failed or cancelled
    /// requests keep their full reservation, including across process restart.
    pub fn settle_acquisition_bytes(
        &self,
        reserved: AcquisitionReservation,
        actual: u64,
    ) -> MailboxResult<()> {
        let refund = reserved
            .bytes
            .checked_sub(actual)
            .ok_or(MailboxError::Integrity("acquisition byte overrun"))?;
        let database = self.store.database();
        if database.generation() != reserved.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let scopes = match reserved.mode {
            AcquisitionMode::Automatic => vec![
                (None, None, None),
                (Some(reserved.account), Some(reserved.peer), None),
            ],
            AcquisitionMode::ExplicitRetry(job) | AcquisitionMode::ExplicitRecovery(job) => {
                vec![(Some(reserved.account), Some(reserved.peer), Some(job))]
            }
        };
        for (account, peer, retry) in scopes {
            if retry.is_none()
                && tx
                    .open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?
                    .get(key(account, peer, retry).as_slice())?
                    .is_none()
            {
                continue;
            }
            let mut row = load(&tx, account, peer, retry, reserved.day)?;
            if retry.is_none() && row.day != reserved.day {
                continue;
            }
            row.bytes = row
                .bytes
                .checked_sub(refund)
                .ok_or(MailboxError::Integrity("acquisition reservation missing"))?;
            put(&tx, &row, reserved.day.saturating_mul(DAY_MS))?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Admits at most one different snapshot per contact per minute. These
    /// unverified heads only throttle work; they never establish an authority floor.
    pub fn admit_authority_snapshot(
        &self,
        account: AccountId,
        peer: AccountId,
        plaintext_hash: [u8; 32],
        now_ms: u64,
        mode: AcquisitionMode,
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load(&tx, Some(account), Some(peer), None, now_ms / DAY_MS)?;
        advance_day(&mut row, now_ms / DAY_MS)?;
        if row.last_plaintext_hash == Some(plaintext_hash) {
            return Ok(());
        }
        if mode == AcquisitionMode::Automatic
            && row.last_plaintext_hash.is_some()
            && now_ms < row.last_snapshot_at_ms.saturating_add(SNAPSHOT_INTERVAL_MS)
        {
            return Err(MailboxError::PendingAuthority);
        }
        row.last_plaintext_hash = Some(plaintext_hash);
        row.last_snapshot_at_ms = now_ms;
        put(&tx, &row, now_ms)?;
        tx.commit()?;
        Ok(())
    }
}
/// A pending automatic control retries when the existing different-snapshot allowance opens.
/// This is scheduling only; the next acquisition still checks the exact head and all budgets.
pub(in crate::mailbox) fn snapshot_retry_at(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    now: u64,
) -> MailboxResult<Option<u64>> {
    let row = load(tx, Some(account), Some(peer), None, now / DAY_MS)?;
    let at = row.last_snapshot_at_ms.saturating_add(SNAPSHOT_INTERVAL_MS);
    Ok((row.last_plaintext_hash.is_some() && at > now).then_some(at))
}

fn key(account: Option<AccountId>, peer: Option<AccountId>, retry: Option<[u8; 16]>) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(u8::from(account.is_some()) + u8::from(retry.is_some()));
    if let Some(account) = account {
        out.extend_from_slice(account.as_bytes());
    }
    if let Some(peer) = peer {
        out.extend_from_slice(peer.as_bytes());
    }
    if let Some(retry) = retry {
        out.extend_from_slice(&retry);
    }
    out
}
fn load(
    tx: &redb::WriteTransaction,
    account: Option<AccountId>,
    peer: Option<AccountId>,
    retry: Option<[u8; 16]>,
    day: u64,
) -> MailboxResult<ClientAcquisitionBudget> {
    let row = tx
        .open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?
        .get(key(account, peer, retry).as_slice())?
        .map(|v| decode_canonical_body::<ClientAcquisitionBudget>(v.value()))
        .transpose()?;
    if let Some(row) = row {
        if row.account != account || row.peer != peer || row.retry != retry {
            return Err(MailboxError::Integrity("acquisition scope"));
        }
        return Ok(row);
    }
    Ok(ClientAcquisitionBudget {
        account,
        peer,
        retry,
        day,
        bytes: 0,
        last_plaintext_hash: None,
        last_snapshot_at_ms: 0,
        ext: Default::default(),
    })
}
fn advance_day(row: &mut ClientAcquisitionBudget, day: u64) -> MailboxResult<()> {
    if day < row.day {
        return Err(MailboxError::StateChanged);
    }
    if day > row.day {
        row.day = day;
        row.bytes = 0;
    }
    Ok(())
}
fn put(
    tx: &redb::WriteTransaction,
    row: &ClientAcquisitionBudget,
    now_ms: u64,
) -> MailboxResult<()> {
    let key = key(row.account, row.peer, row.retry);
    let full = {
        let table = tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?;
        table.get(key.as_slice())?.is_none() && table.len()? >= MAX_BUDGET_ROWS
    };
    if full {
        prune_automatic(tx, now_ms)?;
    }
    let mut table = tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?;
    if table.get(key.as_slice())?.is_none() && table.len()? >= MAX_BUDGET_ROWS {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    table.insert(key.as_slice(), encode_canonical_body(row)?.as_slice())?;
    Ok(())
}
fn prune_automatic(tx: &redb::WriteTransaction, now_ms: u64) -> MailboxResult<()> {
    let table = tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?;
    let mut expired = Vec::new();
    for item in table.iter()?.take(MAX_BUDGET_ROWS as usize) {
        let (stored_key, value) = item?;
        let Ok(row) = decode_canonical_body::<ClientAcquisitionBudget>(value.value()) else {
            continue;
        };
        if row.account.is_some()
            && row.retry.is_none()
            && row.day < now_ms / DAY_MS
            && now_ms >= row.last_snapshot_at_ms.saturating_add(SNAPSHOT_INTERVAL_MS)
            && stored_key.value() == key(row.account, row.peer, row.retry)
        {
            expired.push(stored_key.value().to_vec());
            if expired.len() == 64 {
                break;
            }
        }
    }
    drop(table);
    for key in expired {
        tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?
            .remove(key.as_slice())?;
    }
    Ok(())
}
pub(crate) fn finish_retry_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    retry: [u8; 16],
) -> crate::StoreResult<()> {
    tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?
        .remove(key(Some(account), Some(peer), Some(retry)).as_slice())?;
    Ok(())
}

mod evidence;
#[cfg(test)]
mod tests;
pub use evidence::AcquisitionQuery;
