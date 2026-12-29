//! Expiry releases local intake and dedup evidence; signed document nodes keep their own identity.
use super::*;
use crate::mailbox::MailboxScanCursor;
use hub_core::{
    codec::CanonicalBody,
    mailbox::{request::RequestPlain, storage_types::client_ticket::ClientControlSemanticRow},
};

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Semantic,
    Live,
}
/// Disposable finite traversal across semantic and local live request namespaces.
#[derive(Clone, Default)]
pub struct RequestCleanupCursor {
    phase: Phase,
    after: Option<MailboxScanCursor>,
}
/// At most 64 local control rows, with no document or current capability removal.
pub struct RequestCleanupPage {
    /// Rows inspected, including opaque or malformed entries.
    pub scanned: usize,
    /// Expired local rows released with their exact resource charges.
    pub removed: usize,
    /// Unusable rows preserved while the cursor continues.
    pub issues: usize,
    /// Another finite maintenance opportunity continues this sweep.
    pub next: Option<RequestCleanupCursor>,
}
impl MailboxRepository<'_> {
    /// Retires local request/control evidence only after its original transport lifetime.
    /// A replay must still pass the signed request expiry and current authority checks.
    pub fn cleanup_request_events(
        &self,
        account: AccountId,
        now: u64,
        cursor: RequestCleanupCursor,
    ) -> MailboxResult<RequestCleanupPage> {
        let (prefix, suffix, scope) = match cursor.phase {
            Phase::Semantic => (semantic::prefix(account), 50, 48),
            Phase::Live => (live::prefix(account), 32, 49),
        };
        let maximum = prefix.len() + suffix;
        if let Some(after) = &cursor.after {
            after.validate(&prefix, maximum, scope)?;
        }
        let tx = crate::durable_write(&self.store.database())?;
        let table = tx.open_table(schema::MAILBOX_CONTROL)?;
        let start = cursor
            .after
            .as_ref()
            .map_or(prefix.as_slice(), MailboxScanCursor::key);
        let end = crate::mailbox::inbox_state::storage::prefix_end(&prefix);
        let mut rows = Vec::new();
        let mut last = None;
        let mut more = false;
        let mut page = RequestCleanupPage {
            scanned: 0,
            removed: 0,
            issues: 0,
            next: None,
        };
        for item in table.range(start..end.as_slice())? {
            let (key, value) = item?;
            if cursor
                .after
                .as_ref()
                .is_some_and(|after| !after.includes(key.value()))
            {
                continue;
            }
            if page.scanned == 64 {
                more = true;
                break;
            }
            page.scanned += 1;
            last = MailboxScanCursor::after(key.value(), prefix.len(), maximum, scope);
            if key.value().len() != maximum
                || value.value().len() > ClientControlSemanticRow::MAX_BODY_BYTES
            {
                page.issues += 1;
            } else {
                rows.push((key.value().to_vec(), value.value().to_vec()));
            }
            if last.is_none() {
                break;
            }
        }
        drop(table);
        for (key, bytes) in rows {
            let row: ClientControlSemanticRow = match decode_canonical_body(&bytes) {
                Ok(row) => row,
                Err(_) => {
                    page.issues += 1;
                    continue;
                }
            };
            if row.account != account || !bound(cursor.phase, &row, &key) {
                page.issues += 1;
                continue;
            }
            if row.not_after > now {
                continue;
            }
            if row.kind == ClientControlKind::REQUEST
                && decode_canonical_body::<RequestPlain>(row.body.as_slice()).is_ok()
            {
                live::continuation::remove_in_write(&tx, &row)?;
            }
            super::super::control::persistence::remove(&tx, schema::MAILBOX_CONTROL, &key)?;
            page.removed += 1;
        }
        page.next = if more {
            last.map(|after| RequestCleanupCursor {
                phase: cursor.phase,
                after: Some(after),
            })
        } else if matches!(cursor.phase, Phase::Semantic) {
            Some(RequestCleanupCursor {
                phase: Phase::Live,
                after: None,
            })
        } else {
            None
        };
        if page.removed > 0 {
            crate::db::note_durable_commit();
            tx.commit()?;
        }
        Ok(page)
    }
}
fn bound(phase: Phase, row: &ClientControlSemanticRow, key: &[u8]) -> bool {
    match phase {
        Phase::Semantic => semantic::key(row) == key,
        Phase::Live => decode_canonical_body::<RequestPlain>(row.body.as_slice())
            .ok()
            .and_then(|request| {
                hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
                    .ok()
            })
            .is_some_and(|node| live::key(row.account, node) == key),
    }
}
