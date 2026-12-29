//! Read signals require held messages; terminal obligations retire only past their horizons.

use super::super::MailboxScanCursor;
use super::super::{
    MailboxError, MailboxRepository, MailboxResult,
    inbox_state::{self, storage},
    schema,
};
use super::{ReceiptScanIssue, queue_in_write, receipt_key, scan};
use hub_core::{
    codec::decode_canonical_body,
    ids::{AccountId, DeliveryId},
    mailbox::{
        copy::InnerKind,
        receipt::ReceiptState,
        storage_types::client_receive::{
            ClientHeldIdentity, ClientReceiptIntent, ReceiptIntentState,
        },
    },
};
use hub_crypto::DeviceKeyBundle;
use redb::ReadableTable;

/// One bounded scan of terminal obligations; no message or history data is removed.
pub struct ReceiptCleanupPage {
    /// Rows examined, including retained/unknown obligations.
    pub scanned: usize,
    /// Terminal rows removed after all original deadlines.
    pub removed: usize,
    /// Exclusive continuation key, or None at account-prefix exhaustion.
    pub after: Option<MailboxScanCursor>,
    /// Encoded key/value bytes admitted to decoding, at most one MiB.
    pub bytes: usize,
    /// Scoped unusable rows retained without suppressing known later work.
    pub issues: Vec<ReceiptScanIssue>,
}

impl MailboxRepository<'_> {
    /// Records an explicit user-read event only for an already held packet.
    /// Disabling receipts creates no row; transport custody never calls this API.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keeps authenticated message selectors and timing explicit at the user-read boundary."
    )]
    pub fn queue_read_receipt(
        &self,
        account: AccountId,
        peer: AccountId,
        logical_id: DeliveryId,
        revision: u32,
        device: &DeviceKeyBundle,
        now_ms: u64,
        delay_ms: u64,
    ) -> MailboxResult<bool> {
        if !(5000..=30000).contains(&delay_ms) {
            return Err(MailboxError::InvalidInput("receipt jitter bound"));
        }
        let local = self.local_receive_witness(account, device)?;
        let archived = self
            .store
            .message_archive()
            .message(account, logical_id)?
            .filter(|row| {
                row.peer_account_id() == peer
                    && row.direction() == hub_crypto::LocalMessageDirection::Incoming
            });
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        local.check(self.store, database.generation(), &write)?;
        crate::inbox::require_accepted_contact_only(&write, account, peer)?;
        let key = inbox_state::held_key(
            account,
            &inbox_state::identity(account, peer, logical_id, revision, InnerKind::PACKET),
        );
        let row: Option<ClientHeldIdentity> = {
            let held = write.open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?;
            held.get(key.as_slice())?
                .map(|raw| decode_canonical_body(raw.value()))
                .transpose()?
        };
        let source_not_after = if let Some(row) = row {
            if row.account != account
                || row.peer != peer
                || row.logical_id != logical_id
                || row.revision != revision
                || row.kind != InnerKind::PACKET
            {
                return Err(MailboxError::Integrity("read receipt held identity"));
            }
            row.not_after
        } else {
            let archived = archived.ok_or(MailboxError::NotFound)?;
            if !crate::inbox::content::held_receipt_matches_in_write(
                &write,
                account,
                peer,
                archived.packet_id(),
                logical_id,
                revision,
            )? {
                return Err(MailboxError::NotFound);
            }
            0
        };
        let queued = queue_in_write(
            &write,
            &ClientReceiptIntent {
                account,
                peer,
                logical_id,
                revision,
                receipt_state: ReceiptState::READ,
                device: device.device_id(),
                generation: device.generation(),
                not_after: 0,
                source_not_after,
                not_before_ms: now_ms.saturating_add(delay_ms),
                state: ReceiptIntentState::OWED,
                batch_id: None,
                ext: Default::default(),
            },
        )?;
        if queued {
            crate::db::note_durable_commit();
            write.commit()?;
        }
        Ok(queued)
    }

    /// Removes at most 64 terminal obligations after both message and frozen batch
    /// horizons. Owed work and unresolved signed future entries are retained.
    pub fn cleanup_receipt_intents(
        &self,
        account: AccountId,
        now_ms: u64,
        after: Option<&MailboxScanCursor>,
    ) -> MailboxResult<ReceiptCleanupPage> {
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        let table = write.open_table(schema::MAILBOX_RECEIPT_INTENTS)?;
        let mut page = scan::read(&table, account, after, 64, scan::Kind::Intents)?;
        drop(table);
        let mut removed = 0;
        for (key, bytes) in page.rows {
            let Some(row) = scan::decode::<ClientReceiptIntent>(&bytes, &mut page.issues) else {
                continue;
            };
            if row.account != account || receipt_key(&row) != key {
                page.issues.push(ReceiptScanIssue::Invalid);
                continue;
            }
            let deadline = row
                .not_after
                .max(row.source_not_after)
                .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
            let owed_expired = row.state == ReceiptIntentState::OWED
                && now_ms
                    >= if row.source_not_after == 0 {
                        row.not_before_ms
                            .saturating_add(super::super::send_intent::MAX_UNFROZEN_AGE_MS)
                    } else {
                        row.source_not_after
                    };
            if !owed_expired
                && (!matches!(
                    row.state,
                    ReceiptIntentState::SETTLED | ReceiptIntentState::EXPIRED
                ) || now_ms <= deadline)
            {
                continue;
            }
            storage::charge(
                &write,
                storage::RECEIPTS,
                key.len(),
                Some(bytes.len()),
                None,
            )?;
            write
                .open_table(schema::MAILBOX_RECEIPT_INTENTS)?
                .remove(key.as_slice())?;
            removed += 1;
        }
        if removed > 0 {
            crate::db::note_durable_commit();
            write.commit()?;
        }
        Ok(ReceiptCleanupPage {
            scanned: page.scanned,
            removed,
            after: page.after,
            bytes: page.bytes,
            issues: page.issues,
        })
    }
}
