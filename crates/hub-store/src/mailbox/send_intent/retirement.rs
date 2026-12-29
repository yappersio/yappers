//! Deadline-indexed retirement releases material and compact accounting in the same writer.

use super::*;
use redb::WriteTransaction;

/// Unfrozen work cannot retain a lifetime reservation while waiting for a peer.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const MAX_UNFROZEN_AGE_MS: u64 = hub_core::mailbox::provisioning::MAX_RETENTION_MS;
const TAG: u8 = 0;

/// Where the next retirement turn of one sweep goes on; disposable, a new sweep starts without it.
#[derive(Clone)]
pub struct SendRetirementCursor(Vec<u8>);

/// One finite maintenance turn, independent of Quit and send due work.
#[derive(Default)]
pub struct SendRetirementPage {
    /// Understood deadline rows examined, at most 64.
    pub scanned: usize,
    /// Rows whose network work expired in this transaction.
    pub expired: usize,
    /// Metadata rows and their reservations removed after the receipt horizon.
    pub removed: usize,
    /// Bad or unknown entries skipped without failing later work.
    pub issues: usize,
    /// Goes on behind the last row of a full page. A due row may stay (a pending message keeps
    /// its intent), so without it 64 such rows would hide every later one.
    pub next: Option<SendRetirementCursor>,
}

/// Original copy deadline, intrinsic unfrozen expiry, or the finite ticket-wait horizon.
/// Composition time remains fixed across failed refreshes and foreground opportunities.
pub fn send_deadline(row: &ClientSendRow) -> u64 {
    row.not_after
        .or(row.intrinsic_expiry_ms)
        .unwrap_or_else(|| row.created_at_ms.saturating_add(MAX_UNFROZEN_AGE_MS))
}
/// MBX-3, CLK-A8: whether a pending message's frozen mailbox copy needs a new carrier at
/// `now_ms`: past its deadline while the message itself still lives, or frozen on a clock
/// running ahead -- a deadline beyond any copy this device could freeze now, which a mailbox
/// refuses -- so a clock set back never leaves the message waiting for that time.
pub fn carrier_needs_renewal(row: &ClientSendRow, now_ms: u64) -> bool {
    let deadline = send_deadline(row);
    let frozen_ahead = deadline
        > now_ms
            .saturating_add(MAX_UNFROZEN_AGE_MS)
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    row.inner_hash.is_some()
        && (now_ms >= deadline || frozen_ahead)
        && row.intrinsic_expiry_ms.is_none_or(|expiry| now_ms < expiry)
}
fn terminal(row: &ClientSendRow) -> bool {
    matches!(
        row.phase,
        SendPhase::CANCELED
            | SendPhase::EXPIRED
            | SendPhase::PROTECTION_INCOMPLETE
            | SendPhase::INTEGRITY_BLOCKED
    )
}
fn at(row: &ClientSendRow) -> u64 {
    if terminal(row) {
        horizon(row)
    } else {
        send_deadline(row)
    }
}
fn horizon(row: &ClientSendRow) -> u64 {
    // An enabled device receipt may already be frozen into its own retention
    // window when the source copy expires. Keep compact evidence through that
    // finite window; the original material is still released at source expiry.
    send_deadline(row)
        .saturating_add(if row.kind == InnerKind::PACKET && row.receipts_allowed {
            MAX_UNFROZEN_AGE_MS
        } else {
            0
        })
        .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
}
fn key(row: &ClientSendRow) -> Vec<u8> {
    [vec![TAG], persistence::index(at(row), SendKey::of(row))].concat()
}
pub(super) fn unindex(tx: &WriteTransaction, row: &ClientSendRow) -> MailboxResult<()> {
    tx.open_table(schema::MAILBOX_SEND_USAGE)?
        .remove(key(row).as_slice())?;
    Ok(())
}
pub(super) fn index(tx: &WriteTransaction, row: &ClientSendRow) -> MailboxResult<()> {
    tx.open_table(schema::MAILBOX_SEND_USAGE)?
        .insert(key(row).as_slice(), SendKey::of(row).encode().as_slice())?;
    Ok(())
}
pub(super) fn release_finished(tx: &WriteTransaction, row: &ClientSendRow) -> MailboxResult<()> {
    if can_release(row)? {
        material::release(tx, SendKey::of(row))?;
    }
    Ok(())
}
pub(super) fn can_release(row: &ClientSendRow) -> MailboxResult<bool> {
    let uncertain = row
        .destinations
        .as_slice()
        .iter()
        .map(|d| Ok(d.decode()?.has_uncertainty()?))
        .collect::<MailboxResult<Vec<_>>>()?
        .into_iter()
        .any(|v| v);
    let secondary_owed = row.kind == InnerKind::OWN_HISTORY
        && row
            .destinations
            .as_slice()
            .get(1)
            .map(|d| -> MailboxResult<bool> { Ok(!d.decode()?.has_custody()?) })
            .transpose()?
            .unwrap_or(false);
    Ok(
        terminal(row)
            || row.hard_complete && row.soft_pending == 0 && !uncertain && !secondary_owed,
    )
}
pub(crate) fn remove_in_write(tx: &WriteTransaction, row: &ClientSendRow) -> MailboxResult<()> {
    let send = SendKey::of(row);
    material::release(tx, send)?;
    let mut usage = persistence::usage(tx)?;
    usage.metadata_bytes = usage
        .metadata_bytes
        .checked_sub(u64::from(row.metadata_reservation))
        .ok_or(MailboxError::Integrity("retired metadata bytes"))?;
    usage.metadata_items = usage
        .metadata_items
        .checked_sub(1)
        .ok_or(MailboxError::Integrity("retired metadata count"))?;
    tx.open_table(schema::MAILBOX_SEND_META)?
        .remove(send.encode().as_slice())?;
    tx.open_table(schema::MAILBOX_SEND_DUE)?
        .remove(persistence::index(row.due_at_ms, send).as_slice())?;
    tx.open_table(schema::MAILBOX_SEND_CREATED)?
        .remove(persistence::index(row.created_at_ms, send).as_slice())?;
    unindex(tx, row)?;
    persistence::save_usage(tx, &usage)
}
impl MailboxRepository<'_> {
    /// Expires up to 64 due rows, including phone own history, and prunes past the
    /// original receipt horizon. No retry or maintenance call renews that horizon.
    pub fn retire_sends(
        &self,
        account: AccountId,
        now_ms: u64,
        after: Option<&SendRetirementCursor>,
    ) -> MailboxResult<SendRetirementPage> {
        let start = [vec![TAG], account.as_bytes().to_vec()].concat();
        let end = [
            start.clone(),
            now_ms.to_be_bytes().to_vec(),
            vec![255; KEY_BYTES + 1],
        ]
        .concat();
        // The key right behind the cursor's: the shortest one greater than it.
        let from = match after {
            Some(after) if after.0.starts_with(&start) => [after.0.as_slice(), &[0]].concat(),
            Some(_) => return Err(MailboxError::InvalidInput("send retirement cursor")),
            None => start,
        };
        if from >= end {
            return Ok(SendRetirementPage::default());
        }
        let tx = crate::durable_write(&self.store.database())?;
        let entries = tx
            .open_table(schema::MAILBOX_SEND_USAGE)?
            .range(from.as_slice()..end.as_slice())?
            .take(MAX_SEND_PAGE)
            .map(|r| r.map(|(k, v)| (k.value().to_vec(), v.value().to_vec())))
            .collect::<Result<Vec<_>, _>>()?;
        let mut page = SendRetirementPage {
            next: (entries.len() == MAX_SEND_PAGE)
                .then(|| entries.last())
                .flatten()
                .map(|(key, _)| SendRetirementCursor(key.clone())),
            ..SendRetirementPage::default()
        };
        let mut changed = false;
        for (indexed, encoded) in entries {
            page.scanned += 1;
            let row = tx
                .open_table(schema::MAILBOX_SEND_META)?
                .get(encoded.as_slice())?
                .map(|r| persistence::decode::<ClientSendRow>(r.value()))
                .transpose();
            let row = match row {
                Ok(Some(row)) if row.account == account && key(&row) == indexed => row,
                Err(MailboxError::Unsupported(_)) => {
                    page.issues += 1;
                    // Preserve opaque metadata and its reservation, but do not
                    // let one uninterpretable index prefix starve known rows.
                    tx.open_table(schema::MAILBOX_SEND_USAGE)?
                        .remove(indexed.as_slice())?;
                    changed = true;
                    continue;
                }
                _ => {
                    page.issues += 1;
                    tx.open_table(schema::MAILBOX_SEND_USAGE)?
                        .remove(indexed.as_slice())?;
                    changed = true;
                    continue;
                }
            };
            let horizon = horizon(&row);
            // MBX-3: the active intent of a pending message keeps its compact row past the copy
            // horizon so the existing maintenance pass can renew the copy. A superseded revision
            // still retires normally; the outbox keeps its envelope for late receipts.
            let pending = row.kind == InnerKind::PACKET
                && match crate::outbox::pending_revision_in_write(&tx, row.logical_id) {
                    Ok(active) => active == Some(row.revision),
                    Err(_) => {
                        page.issues += 1;
                        true
                    }
                };
            if now_ms >= horizon && !pending {
                remove_in_write(&tx, &row)?;
                page.removed += 1;
                changed = true;
            } else if !terminal(&row) && now_ms >= send_deadline(&row) {
                let mut next = row.clone();
                next.soft_pending = 0;
                next.phase = if next.progress == DeliveryProgress::SENDING {
                    SendPhase::EXPIRED
                } else {
                    SendPhase::PROTECTION_INCOMPLETE
                };
                transition_send_in_write(&tx, SendKey::of(&row), row.generation, &next)?;
                page.expired += 1;
                changed = true;
            }
        }
        if changed {
            crate::db::note_durable_commit();
            tx.commit()?;
        }
        Ok(page)
    }
}
