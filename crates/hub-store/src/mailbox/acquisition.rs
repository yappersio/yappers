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
const MAX_BUDGET_ROWS: u64 = 8193;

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
            put(&tx, &row)?;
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
            let mut row = load(&tx, account, peer, retry, reserved.day)?;
            if retry.is_none() && row.day != reserved.day {
                continue;
            }
            row.bytes = row
                .bytes
                .checked_sub(refund)
                .ok_or(MailboxError::Integrity("acquisition reservation missing"))?;
            put(&tx, &row)?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Admits at most one different snapshot per contact per minute. These
    /// unverified heads only throttle work; they never establish an authority floor.
    pub fn admit_authority_revision(
        &self,
        account: AccountId,
        peer: AccountId,
        revision: u64,
        plaintext_hash: [u8; 32],
        now_ms: u64,
        mode: AcquisitionMode,
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load(&tx, Some(account), Some(peer), None, now_ms / DAY_MS)?;
        advance_day(&mut row, now_ms / DAY_MS)?;
        if row.last_revision == Some(revision) && row.last_plaintext_hash == Some(plaintext_hash) {
            return Ok(());
        }
        if mode == AcquisitionMode::Automatic
            && row.last_revision.is_some()
            && now_ms < row.last_revision_at_ms.saturating_add(60_000)
        {
            return Err(MailboxError::PendingAuthority);
        }
        row.last_revision = Some(revision);
        row.last_plaintext_hash = Some(plaintext_hash);
        row.last_revision_at_ms = now_ms;
        put(&tx, &row)?;
        tx.commit()?;
        Ok(())
    }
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
        last_revision: None,
        last_plaintext_hash: None,
        last_revision_at_ms: 0,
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
fn put(tx: &redb::WriteTransaction, row: &ClientAcquisitionBudget) -> MailboxResult<()> {
    let mut table = tx.open_table(schema::MAILBOX_ACQUISITION_BUDGETS)?;
    let key = key(row.account, row.peer, row.retry);
    if table.get(key.as_slice())?.is_none() && table.len()? >= MAX_BUDGET_ROWS {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    table.insert(key.as_slice(), encode_canonical_body(row)?.as_slice())?;
    Ok(())
}

mod evidence;
#[cfg(test)]
mod tests;
pub use evidence::AcquisitionQuery;
