//! Finite expiry sweeps keep unresolved controls and encrypted evidence disposable.

use super::*;
use crate::mailbox::MailboxScanCursor;
use hub_core::codec::CanonicalBody;
use hub_core::mailbox::storage_types::{
    client_fetch::ClientFetchEvidence,
    client_ticket::{ClientControlJob, ClientControlState},
};

/// Independently charged evidence categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidencePool {
    /// Missing keys, integrity failures and future contact authority.
    Contact,
    /// Unresolved or completed first-contact controls.
    Requests,
    /// Unsupported authenticated store response frames.
    Fetch,
}
/// Disposable exclusive traversal position; it grants no authority.
#[derive(Clone)]
pub struct EvidenceCleanupCursor {
    pool: EvidencePool,
    after: MailboxScanCursor,
}
/// One cleanup turn, bounded by 64 rows and one maximum fetch-evidence value.
pub struct EvidenceCleanupPage {
    /// Rows inspected, including unusable evidence.
    pub scanned: usize,
    /// Expired rows removed with their resource charges.
    pub removed: usize,
    /// Unusable rows preserved without blocking later entries.
    pub issues: usize,
    /// Continue this sweep on the next explicit maintenance turn.
    pub next: Option<EvidenceCleanupCursor>,
}
impl MailboxRepository<'_> {
    /// Prunes custody past its original deadline plus skew. Unknown fetch frames
    /// without a copy deadline have a fixed 30-day local evidence horizon.
    pub fn cleanup_receive_evidence(
        &self,
        account: AccountId,
        pool: EvidencePool,
        now: u64,
        after: Option<&EvidenceCleanupCursor>,
    ) -> MailboxResult<EvidenceCleanupPage> {
        let (definition, maximum, bound, scope) = match pool {
            EvidencePool::Contact => (
                schema::MAILBOX_QUARANTINE,
                80,
                ClientQuarantineRow::MAX_BODY_BYTES,
                44,
            ),
            EvidencePool::Requests => (
                schema::MAILBOX_CONTROL_JOBS,
                80,
                ClientControlJob::MAX_BODY_BYTES,
                45,
            ),
            EvidencePool::Fetch => (
                schema::MAILBOX_FETCH_EVIDENCE,
                81,
                ClientFetchEvidence::MAX_BODY_BYTES,
                46,
            ),
        };
        if let Some(after) = after {
            if after.pool != pool {
                return Err(MailboxError::InvalidInput("evidence cleanup cursor"));
            }
            after.after.validate(account.as_bytes(), maximum, scope)?;
        }
        let tx = crate::durable_write(&self.store.database())?;
        let table = tx.open_table(definition)?;
        let start = after.map_or(account.as_bytes().as_slice(), |c| c.after.key());
        let end = storage::prefix_end(account.as_bytes());
        let budget = ClientFetchEvidence::MAX_BODY_BYTES.max(1024 * 1024);
        let mut rows = Vec::new();
        let mut size = 0_usize;
        let mut more = false;
        let mut scanned = 0;
        let mut issues = 0;
        let mut last = None;
        for item in table.range(start..end.as_slice())? {
            let (key, value) = item?;
            if after.is_some_and(|c| !c.after.includes(key.value())) {
                continue;
            }
            if scanned == 64 {
                more = true;
                break;
            }
            let invalid_key = match pool {
                EvidencePool::Fetch => key.value().len() != 49 && key.value().len() != 81,
                _ => key.value().len() != maximum,
            };
            let oversized = value.value().len() > bound;
            if !invalid_key && !oversized && size.saturating_add(value.value().len()) > budget {
                more = true;
                break;
            }
            scanned += 1;
            last = MailboxScanCursor::after(key.value(), 32, maximum, scope);
            if invalid_key || oversized {
                issues += 1;
            } else {
                size += value.value().len();
                rows.push((key.value().to_vec(), value.value().to_vec()));
            }
            if last.is_none() {
                break;
            }
        }
        drop(table);
        let next = if more {
            last.map(|after| EvidenceCleanupCursor { pool, after })
        } else {
            None
        };
        let mut page = EvidenceCleanupPage {
            scanned,
            removed: 0,
            issues,
            next,
        };
        for (key, bytes) in rows {
            match prune(&tx, pool, account, now, &key, &bytes) {
                Ok(true) => page.removed += 1,
                Ok(false) => {}
                Err(error @ MailboxError::Store(_)) => return Err(error),
                Err(_) => page.issues += 1,
            }
        }
        if page.removed > 0 {
            crate::db::note_durable_commit();
            tx.commit()?;
        }
        Ok(page)
    }
}
fn prune(
    tx: &WriteTransaction,
    pool: EvidencePool,
    account: AccountId,
    now: u64,
    key: &[u8],
    bytes: &[u8],
) -> MailboxResult<bool> {
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    match pool {
        EvidencePool::Contact => {
            let row: ClientQuarantineRow = decode_canonical_body(bytes)?;
            let header = row.copy.decode()?.header.decode()?;
            if row.account != account || super::key(account, row.store, header.copy_id) != key {
                return Err(MailboxError::Integrity("quarantine cleanup binding"));
            }
            if now <= header.not_after.saturating_add(skew) {
                return Ok(false);
            }
            remove_in_write(tx, account, row.store, header.copy_id)?;
        }
        EvidencePool::Requests => {
            let row: ClientControlJob = decode_canonical_body(bytes)?;
            if row.account != account
                || super::super::requests::control_key(account, row.store, row.copy_id) != key
            {
                return Err(MailboxError::Integrity("request cleanup binding"));
            }
            if now <= row.not_after.saturating_add(skew) {
                return Ok(false);
            }
            super::super::restore::retention::change_reference(
                tx,
                account,
                row.authority_job,
                None,
            )?;
            if row.state == ClientControlState::VERIFIED {
                super::super::control::persistence::remove(tx, schema::MAILBOX_CONTROL_JOBS, key)?;
            } else {
                bounds::charge_control(tx, &row, key.len(), Some(bytes.len()), None)?;
                tx.open_table(schema::MAILBOX_CONTROL_JOBS)?.remove(key)?;
            }
        }
        EvidencePool::Fetch => {
            let row: ClientFetchEvidence = decode_canonical_body(bytes)?;
            if row.account != account
                || super::super::fetch_state::evidence_key(account, row.store, row.copy_id) != key
            {
                return Err(MailboxError::Integrity("fetch cleanup binding"));
            }
            if now
                <= row
                    .observed_at_ms
                    .saturating_add(super::super::send_intent::MAX_UNFROZEN_AGE_MS)
            {
                return Ok(false);
            }
            bounds::charge_fetch(tx, account, row.store, key.len(), Some(bytes.len()), None)?;
            tx.open_table(schema::MAILBOX_FETCH_EVIDENCE)?.remove(key)?;
        }
    }
    Ok(true)
}
