//! Atomic shared history effects, authenticated carrier dedup and per-store ACKs.

use super::super::{MailboxError, MailboxRepository, MailboxResult, inbox_state, schema};
use super::{Effect, OwnHistoryCommit, PreparedOwnHistory};
use hub_core::{
    codec::decode_canonical_body, mailbox::storage_types::client_receive::ClientHeldIdentity,
};
use redb::ReadableTable;

impl MailboxRepository<'_> {
    /// Commits prepared history and ACK work together. The application holds any
    /// delete target's delivery lock until this synchronous call has finished.
    pub fn commit_own_history(
        &self,
        prepared: PreparedOwnHistory,
    ) -> MailboxResult<OwnHistoryCommit> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let db = self.store.database();
        let write = crate::durable_write(&db)?;
        prepared.local.check(self.store, db.generation(), &write)?;
        super::super::control::check_control_authority_in_write(
            &write,
            prepared.held.account,
            prepared.held.account,
            prepared.authority,
        )?;
        if let Some(witness) = &prepared.replay {
            super::super::parked::check_replay_in_write(db.generation(), &write, witness)?;
        }
        let row = &prepared.held;
        let identity = inbox_state::identity(
            row.account,
            row.peer,
            row.logical_id,
            row.revision,
            row.kind,
        );
        let key = inbox_state::held_key(row.account, &identity);
        let held = write
            .open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?
            .get(key.as_slice())?
            .map(|value| decode_canonical_body::<ClientHeldIdentity>(value.value()))
            .transpose()?;
        if held.as_ref().is_some_and(|value| {
            value.packet_id != row.packet_id
                || value.artifact_hash != row.artifact_hash
                || value.not_after != row.not_after
        }) {
            return Err(MailboxError::ImmutableConflict);
        }
        let catchup = matches!(prepared.effect, Effect::NotAddressed);
        let app_update = match &prepared.effect {
            Effect::History(effect) => effect.app_update(),
            Effect::SpaceReads(_) | Effect::Park(_) | Effect::NotAddressed => None,
        };
        let mut result = OwnHistoryCommit {
            logical_id: row.logical_id,
            peer: prepared.peer,
            changed: false,
            cancelled: None,
            parked: false,
            catchup_pending: catchup,
            app_update,
            read: false,
            space_reads: None,
        };
        if let Some(witness) = &prepared.replay {
            let previous = held
                .as_ref()
                .ok_or(MailboxError::Integrity("parked replay has no held custody"))?;
            if previous.account != row.account
                || previous.peer != row.peer
                || previous.logical_id != row.logical_id
                || previous.revision != row.revision
                || previous.kind != row.kind
                || previous.received_at_ms != witness.accepted_at_ms()
                || previous.packet_id != Some(witness.packet_id())
            {
                return Err(MailboxError::ImmutableConflict);
            }
            match &prepared.effect {
                Effect::History(effect) => {
                    let outcome = crate::message_archive::apply_copied_history_in_write(
                        self.store, &write, effect,
                    )?;
                    result.changed = outcome.changed;
                    result.cancelled = outcome.cancelled;
                    result.read = outcome.changed && effect.is_read();
                }
                Effect::SpaceReads(reads) => result.space_reads = Some(reads.clone()),
                Effect::Park(_) => result.parked = true,
                Effect::NotAddressed => return Err(MailboxError::PendingAuthority),
            }
            super::super::parked::settle_replay_in_write(
                db.generation(),
                &write,
                witness,
                !result.parked,
            )?;
            write.commit()?;
            return Ok(result);
        }
        if held.is_none() {
            match &prepared.effect {
                Effect::History(effect) => {
                    let outcome = crate::message_archive::apply_copied_history_in_write(
                        self.store, &write, effect,
                    )?;
                    result.changed = outcome.changed;
                    result.cancelled = outcome.cancelled;
                    result.read = outcome.changed && effect.is_read();
                }
                Effect::SpaceReads(reads) => result.space_reads = Some(reads.clone()),
                Effect::Park(value) => {
                    crate::parked_unknown::park_in_write(&write, value)?;
                    result.parked = true;
                }
                Effect::NotAddressed => {}
            }
        }
        if !catchup {
            inbox_state::persist_held(&write, row)?;
        }
        for ack in &prepared.acks {
            inbox_state::persist_ack(&write, ack)?;
            super::super::quarantine::remove_in_write(&write, ack.account, ack.store, ack.copy_id)?;
        }
        write.commit()?;
        Ok(result)
    }
}
