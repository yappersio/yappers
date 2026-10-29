//! Exact signed receipt batches freeze their soft send and obligations in one writer.

use super::super::{
    MailboxError, MailboxRepository, MailboxResult,
    inbox_state::local::LocalReceiveWitness,
    send_intent::{
        CompactSend, SendKey, freeze_send_in_write, insert_compact_send_in_write, materialize_send,
        prepare_send_in_write,
    },
};
use super::{ReceiptPreference, mark_sending_in_write, preference_in_write};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        authority::OfflineAuthority,
        copy::Wake,
        receipt::{DeviceReceipt, ReceiptEntry},
        storage_types::{
            client_receive::{ClientReceiptIntent, ReceiptIntentState},
            client_send::ClientSendRow,
        },
        ticket::StoreTicket,
    },
    wire::Ed25519Signature,
};
use hub_crypto::{DeviceKeyBundle, EntropySource};

/// Locally signed batch prepared from exact owed rows and a current recipient ticket.
/// Preparation grants no send permission before its durable freeze succeeds.
pub struct PreparedReceiptBatch {
    local: LocalReceiveWitness,
    rows: Vec<ClientReceiptIntent>,
    draft: CompactSend,
    artifact: Vec<u8>,
    authority: CanonicalBytes<OfflineAuthority, 3896>,
    primary: StoreTicket,
    ticket_fingerprint: [u8; 32],
    now_ms: u64,
    existing: Option<ClientSendRow>,
}
impl PreparedReceiptBatch {
    /// Stable existing unsigned-receipt-derived batch identity, always revision 0.
    pub fn key(&self) -> SendKey {
        self.draft.key()
    }
}

impl MailboxRepository<'_> {
    /// Coalesces latest exact item states from one issuing device and recipient.
    /// Signing and fresh intent entropy are completed before the write transaction.
    pub fn prepare_receipt_batch(
        &self,
        device: &DeviceKeyBundle,
        rows: &[ClientReceiptIntent],
        mut authority: OfflineAuthority,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<PreparedReceiptBatch> {
        let first = rows
            .first()
            .ok_or(MailboxError::InvalidInput("empty receipt batch"))?;
        if rows.len() > 64
            || rows.iter().any(|row| {
                row.account != first.account
                    || row.peer != first.peer
                    || row.device != device.device_id()
                    || row.generation != device.generation()
                    || row.state != ReceiptIntentState::OWED
                    || row.not_before_ms > now_ms
            })
        {
            return Err(MailboxError::InvalidInput("receipt batch scope"));
        }
        if self.receipt_preference(first.account)? == ReceiptPreference::Disabled {
            return Err(MailboxError::StateChanged);
        }
        let local = self.local_receive_witness(first.account, device)?;
        let ticket = self
            .load_ticket(first.account, first.peer)?
            .ok_or(MailboxError::PendingAuthority)?;
        let primary = ticket
            .stores()?
            .into_iter()
            .next()
            .ok_or(MailboxError::PendingAuthority)?;
        let mut latest = std::collections::BTreeMap::new();
        for row in rows {
            latest
                .entry((row.logical_id, row.revision))
                .and_modify(|state: &mut hub_core::mailbox::receipt::ReceiptState| {
                    if row.receipt_state.code() > state.code() {
                        *state = row.receipt_state;
                    }
                })
                .or_insert(row.receipt_state);
        }
        let entries = latest
            .into_iter()
            .map(|((logical_id, revision), state)| {
                CanonicalBytes::from_value(&ReceiptEntry {
                    logical_id,
                    revision,
                    state,
                    ext: Default::default(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let receipt = device.sign_mailbox_device_receipt(
            &authority.certificate.decode()?,
            DeviceReceipt {
                sender: first.peer,
                recipient: first.account,
                device: device.device_id(),
                device_generation: device.generation(),
                entries: BoundedVec::new(entries)
                    .map_err(|_| MailboxError::InvalidInput("receipt entry bound"))?,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )?;
        let artifact = encode_canonical_body(&receipt)?;
        authority.artifact_hash = *blake3::hash(&artifact).as_bytes();
        let authority =
            device.sign_mailbox_offline_authority(first.account, authority, &artifact)?;
        let mut seed = [0; 32];
        entropy.fill(&mut seed)?;
        let draft = CompactSend::receipt(&receipt, now_ms, seed)?;
        let existing = self.load_send(draft.key())?.map(|intent| intent.row);
        if existing.as_ref().is_some_and(|row| {
            row.peer != first.peer
                || row.artifact_hash != *blake3::hash(&artifact).as_bytes()
                || row.inner_hash.is_none()
                || row.not_after.is_none()
        }) {
            return Err(MailboxError::ImmutableConflict);
        }
        Ok(PreparedReceiptBatch {
            local,
            rows: rows.to_vec(),
            draft,
            artifact,
            authority: CanonicalBytes::from_value(&authority)?,
            primary,
            ticket_fingerprint: ticket.fingerprint(),
            now_ms,
            existing,
        })
    }

    /// Commits exact receipt rows, P-only NONE-wake send material and their frozen
    /// deadline together. A later retry loads these bytes rather than signing again.
    pub fn freeze_receipt_batch(
        &self,
        prepared: PreparedReceiptBatch,
    ) -> MailboxResult<ClientSendRow> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        prepared
            .local
            .check(self.store, database.generation(), &write)?;
        let key = prepared.draft.key();
        let peer = prepared.draft.row().peer;
        crate::inbox::require_accepted_contact_only(&write, key.account, peer)?;
        super::super::tickets::check_ticket_in_write(
            &write,
            key.account,
            peer,
            prepared.ticket_fingerprint,
        )?;
        if preference_in_write(&write, key.account)? == ReceiptPreference::Disabled {
            return Err(MailboxError::StateChanged);
        }
        if let Some(existing) = prepared.existing {
            use redb::ReadableTable;
            let current = write
                .open_table(super::super::schema::MAILBOX_SEND_META)?
                .get(key.encode().as_slice())?
                .map(|row| row.value().to_vec())
                .ok_or(MailboxError::StateChanged)?;
            if current != encode_canonical_body(&existing)? {
                return Err(MailboxError::StateChanged);
            }
            let deadline = existing
                .not_after
                .ok_or(MailboxError::Integrity("receipt deadline missing"))?;
            mark_sending_in_write(&write, &prepared.rows, key.logical_id, deadline)?;
            if existing.progress
                != hub_core::mailbox::storage_types::client_send::DeliveryProgress::SENDING
            {
                super::settle_in_write(&write, &prepared.rows, key.logical_id, true)?;
            } else if prepared.now_ms >= deadline {
                super::settle_in_write(&write, &prepared.rows, key.logical_id, false)?;
            }
            write.commit()?;
            return Ok(existing);
        }
        let row = insert_compact_send_in_write(&write, &prepared.draft)?;
        let row = prepare_send_in_write(&write, key, row.generation, &[prepared.primary])?;
        let frozen = materialize_send(
            &row,
            &prepared.artifact,
            Some(prepared.authority),
            prepared.now_ms,
            Wake::NONE,
        )?;
        let row = freeze_send_in_write(&write, key, row.generation, &frozen)?;
        mark_sending_in_write(
            &write,
            &prepared.rows,
            key.logical_id,
            row.not_after
                .ok_or(MailboxError::Integrity("receipt deadline missing"))?,
        )?;
        write.commit()?;
        Ok(row)
    }
}
