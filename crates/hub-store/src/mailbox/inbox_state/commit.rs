//! One commit contains history/dedup, authenticated identity, ACKs and enabled receipt work.

use super::super::{MailboxError, MailboxRepository, MailboxResult, receipt_intent, schema};
use super::{PreparedReceive, ReceiveCommit, held_key, identity, storage, types::Effect};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{
        receipt::ReceiptState,
        storage_types::client_receive::{
            ClientHeldIdentity, ClientReceiptIntent, ReceiptIntentState,
        },
    },
};
use redb::ReadableTable;

impl MailboxRepository<'_> {
    /// Consumes prepared effects and returns only after the shared durable commit.
    /// No private house receipt is returned, including on duplicate delivery.
    pub fn commit_receive(&self, prepared: PreparedReceive) -> MailboxResult<ReceiveCommit> {
        let _identity_guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        prepared
            .local
            .check(self.store, database.generation(), &write)?;
        super::super::control::check_control_authority_in_write(
            &write,
            prepared.account,
            prepared.peer,
            prepared.authority,
        )?;
        if matches!(prepared.effect, Effect::RelationshipDecision) {
            let packet = prepared
                .packet
                .as_ref()
                .ok_or(MailboxError::StateChanged)?
                .envelope();
            if !crate::inbox::content::held_receipt_matches_in_write(
                &write,
                prepared.account,
                prepared.peer,
                packet.packet_id,
                packet.delivery_id,
                packet.delivery_revision,
            )? {
                return Err(MailboxError::StateChanged);
            }
        } else {
            crate::inbox::require_accepted_contact_only(&write, prepared.account, prepared.peer)?;
        }
        let blocked = match prepared.dm_authored_at_ms {
            Some(authored) => crate::account_blocks::sent_while_blocked_in_write(
                &write,
                prepared.account,
                prepared.peer,
                authored,
            )?,
            None => false,
        };
        if matches!(prepared.effect, Effect::Rejected) && !blocked {
            return Err(MailboxError::StateChanged);
        }
        if let Some(replay) = &prepared.replay {
            super::super::parked::check_replay_in_write(database.generation(), &write, replay)?;
            let key = held_key(
                prepared.account,
                &identity(
                    prepared.account,
                    prepared.peer,
                    prepared.held.logical_id,
                    prepared.held.revision,
                    prepared.held.kind,
                ),
            );
            let old: ClientHeldIdentity = {
                let table = write.open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?;
                let raw = table
                    .get(key.as_slice())?
                    .ok_or(MailboxError::StateChanged)?;
                decode_canonical_body(raw.value())?
            };
            if old.account != prepared.account
                || old.peer != prepared.peer
                || old.packet_id != prepared.held.packet_id
                || old.artifact_hash != prepared.held.artifact_hash
                || old.not_after != prepared.held.not_after
                || old.received_at_ms != prepared.held.received_at_ms
            {
                return Err(MailboxError::ImmutableConflict);
            }
            if blocked {
                super::super::parked::settle_replay_in_write(
                    database.generation(),
                    &write,
                    replay,
                    true,
                )?;
                write.commit()?;
                return Ok(ReceiveCommit {
                    logical_id: old.logical_id,
                    new_delivery: false,
                    receipt_queued: false,
                    catchup_pending: false,
                    rejected: true,
                });
            }
            let known = match &prepared.effect {
                Effect::Message(effect) => {
                    crate::message_archive::apply_prepared_direct_message_in_write(&write, effect)?;
                    true
                }
                Effect::Other(effect) => {
                    let packet = prepared
                        .packet
                        .as_ref()
                        .ok_or(MailboxError::Integrity("replay packet missing"))?;
                    effect.apply_in_write(&write, packet.envelope(), old.received_at_ms)?;
                    true
                }
                Effect::Park(_) => false,
                Effect::RelationshipDecision => true,
                Effect::NotAddressed => return Err(MailboxError::PendingAuthority),
                Effect::Rejected => return Err(MailboxError::StateChanged),
            };
            super::super::parked::settle_replay_in_write(
                database.generation(),
                &write,
                replay,
                known,
            )?;
            write.commit()?;
            return Ok(ReceiveCommit {
                logical_id: old.logical_id,
                new_delivery: known,
                receipt_queued: false,
                catchup_pending: false,
                rejected: false,
            });
        }
        if blocked {
            for ack in &prepared.acks {
                let mut rejected = ack.clone();
                rejected.disposition = hub_core::mailbox::inbox::AckDisposition::REJECTED;
                rejected.catchup_pending = false;
                persist_rejection(&write, &rejected)?;
                super::super::quarantine::remove_in_write(
                    &write,
                    ack.account,
                    ack.store,
                    ack.copy_id,
                )?;
            }
            write.commit()?;
            return Ok(ReceiveCommit {
                logical_id: prepared.held.logical_id,
                new_delivery: false,
                receipt_queued: false,
                catchup_pending: false,
                rejected: true,
            });
        }
        let mut new_delivery = false;
        let mut receipt_queued = false;
        let catchup = matches!(prepared.effect, Effect::NotAddressed);
        if let Some(packet) = &prepared.packet {
            let receipt = prepared
                .receipt
                .as_ref()
                .ok_or(MailboxError::Integrity("missing local receipt"))?
                .clone();
            let expected = prepared
                .receipt_seq
                .ok_or(MailboxError::Integrity("missing receipt sequence"))?;
            let outcome = self.store.inbox().receive_with_kind_effect_in_write(
                &write,
                packet,
                |context| {
                    if context.envelope != packet.envelope() || context.receipt_seq != expected {
                        return Err(crate::InboxStoreError::PreparedReceiptStateChanged);
                    }
                    Ok(receipt)
                },
                |_, _| Ok(()),
                |tx, kind, ()| {
                    if kind == crate::InboxReceiveKind::NewDelivery {
                        match &prepared.effect {
                            Effect::RelationshipDecision => {}
                            Effect::Message(effect) => {
                                crate::message_archive::apply_prepared_direct_message_in_write(
                                    tx, effect,
                                )?;
                            }
                            Effect::Park(row) => {
                                crate::parked_unknown::park_in_write(tx, row)?;
                            }
                            Effect::Other(effect) => effect.apply_in_write(
                                tx,
                                packet.envelope(),
                                prepared.effect_now_ms,
                            )?,
                            Effect::NotAddressed => {
                                return Err(crate::InboxStoreError::ReceiverMismatch);
                            }
                            Effect::Rejected => {
                                return Err(crate::InboxStoreError::ReceiverMismatch);
                            }
                        }
                    }
                    Ok(())
                },
            )?;
            new_delivery = outcome.kind == crate::InboxReceiveKind::NewDelivery;
            let newly_held = persist_received_held(&write, &prepared.held)?;
            receipt_queued = newly_held
                && receipt_intent::queue_in_write(
                    &write,
                    &ClientReceiptIntent {
                        account: prepared.account,
                        peer: prepared.peer,
                        logical_id: prepared.held.logical_id,
                        revision: prepared.held.revision,
                        receipt_state: ReceiptState::DELIVERED,
                        device: packet.receiving_device(),
                        generation: packet.receiving_device_generation(),
                        not_after: 0,
                        source_not_after: prepared.held.not_after,
                        not_before_ms: prepared.receipt_not_before_ms,
                        state: ReceiptIntentState::OWED,
                        batch_id: None,
                        ext: Default::default(),
                    },
                )?;
        }
        for ack in &prepared.acks {
            super::acknowledgements::persist_ack(&write, ack)?;
            super::super::quarantine::remove_in_write(&write, ack.account, ack.store, ack.copy_id)?;
        }
        write.commit()?;
        Ok(ReceiveCommit {
            logical_id: prepared.held.logical_id,
            new_delivery,
            receipt_queued,
            catchup_pending: catchup,
            rejected: false,
        })
    }
}
fn persist_rejection(
    tx: &redb::WriteTransaction,
    row: &hub_core::mailbox::storage_types::client_receive::ClientAckRow,
) -> MailboxResult<()> {
    let existing = tx
        .open_table(schema::MAILBOX_RECEIVE_ACKS)?
        .get(super::ack_key(row.account, row.store, row.copy_id).as_slice())?
        .map(|raw| {
            decode_canonical_body::<hub_core::mailbox::storage_types::client_receive::ClientAckRow>(
                raw.value(),
            )
        })
        .transpose()?;
    if let Some(old) = existing {
        if old.account != row.account
            || old.store != row.store
            || old.copy_id != row.copy_id
            || old.identity != row.identity
            || !super::acknowledgements::compatible_deadline(tx, &old, row.not_after)?
        {
            return Err(MailboxError::ImmutableConflict);
        }
        // A later block cannot rewrite a disposition already authenticated and
        // committed earlier. This branch creates neither ACK work nor holder facts.
        super::acknowledgements::require_holding_in_write(tx, &old)?;
        let mut queued = old;
        queued.state = hub_core::mailbox::storage_types::client_receive::ReceiveAckState::PENDING;
        return super::acknowledgements::persist_ack(tx, &queued);
    }
    super::acknowledgements::persist_ack(tx, row)
}
/// Holds an identity this device received from `row.peer`, within that peer's share (MC-2).
pub(crate) fn persist_received_held(
    tx: &redb::WriteTransaction,
    row: &ClientHeldIdentity,
) -> MailboxResult<bool> {
    persist_held_charged(tx, row, true)
}

/// Holds an identity of this account's own history, charged to the device-wide pool alone.
pub(crate) fn persist_held(
    tx: &redb::WriteTransaction,
    row: &ClientHeldIdentity,
) -> MailboxResult<bool> {
    persist_held_charged(tx, row, false)
}

fn persist_held_charged(
    tx: &redb::WriteTransaction,
    row: &ClientHeldIdentity,
    peer_share: bool,
) -> MailboxResult<bool> {
    let commitment = identity(
        row.account,
        row.peer,
        row.logical_id,
        row.revision,
        row.kind,
    );
    let key = held_key(row.account, &commitment);
    let mut table = tx.open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?;
    if let Some(old) = table.get(key.as_slice())? {
        let old = decode_canonical_body::<ClientHeldIdentity>(old.value())?;
        if old.account != row.account
            || old.peer != row.peer
            || old.logical_id != row.logical_id
            || old.revision != row.revision
            || old.kind != row.kind
            || old.packet_id != row.packet_id
            || old.artifact_hash != row.artifact_hash
            || old.not_after != row.not_after && old.ext.live_received != Some(true)
        {
            return Err(MailboxError::ImmutableConflict);
        }
        return Ok(false);
    }
    let mut row = row.clone();
    row.ext.peer_share = peer_share.then_some(true);
    let bytes = encode_canonical_body(&row)?;
    let mut scopes = vec![(storage::RECEIVE, storage::RECEIVE.key.to_vec())];
    if peer_share {
        scopes.push(storage::peer_share(row.account, row.peer));
    }
    storage::charge_many(tx, &scopes, key.len(), None, Some(bytes.len()))?;
    table.insert(key.as_slice(), bytes.as_slice())?;
    Ok(true)
}
