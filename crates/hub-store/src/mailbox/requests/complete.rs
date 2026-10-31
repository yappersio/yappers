//! Latest authority and local control evidence commit before bounded contact processing.
//! Requests retain their reply capability inert until an accepted lane decision.

use super::*;
use crate::mailbox::{
    control::{PreparedAuthority, apply_authority_in_write},
    tickets::{PreparedTicket, apply_ticket_in_write},
};
use hub_core::{
    mailbox::{
        inbox::AckDisposition,
        storage_types::client_receive::{ClientAckRow, ReceiveAckState},
    },
    wire::Ed25519PublicKey,
};
use hub_viewbase::ValidatedMailboxAuthority;

/// Closed current-authority control effect, bound to its staged body and database incarnation.
pub struct PreparedControlJob {
    row: ClientControlJob,
    expected: [u8; 32],
    generation: u64,
    authority: PreparedAuthority,
    ticket: Option<PreparedTicket>,
    semantic: Option<[u8; 32]>,
}
impl MailboxRepository<'_> {
    /// Persists the exact immutable authority candidate selected by a bounded foreground turn.
    pub fn set_control_authority_job(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
        job: [u8; 16],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let progress = super::super::restore::load_job_write(&tx, account, job)?
            .ok_or(MailboxError::NotFound)?;
        let key = control_key(account, store, id);
        let old = tx
            .open_table(schema::MAILBOX_CONTROL_JOBS)?
            .get(key.as_slice())?
            .map(|v| v.value().to_vec())
            .ok_or(MailboxError::NotFound)?;
        let mut row = decode_canonical_body::<ClientControlJob>(&old)?;
        if row.account != account
            || row.store != store
            || row.copy_id != id
            || progress.peer != row.peer
            || !progress.latest
        {
            return Err(MailboxError::Integrity("control authority continuation"));
        }
        if row.state != ClientControlState::STAGED {
            return Err(MailboxError::StateChanged);
        }
        super::super::restore::retention::change_reference(
            &tx,
            account,
            row.authority_job,
            Some(job),
        )?;
        row.authority_job = Some(job);
        let bytes = encode_canonical_body(&row)?;
        quarantine::charge_control(&tx, &row, key.len(), Some(old.len()), Some(bytes.len()))?;
        tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
            .insert(key.as_slice(), bytes.as_slice())?;
        tx.commit()?;
        Ok(())
    }
    /// Validates a durably opened control against complete latest sender authority outside a wake.
    pub fn prepare_staged_control(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
        latest: ValidatedMailboxAuthority,
        now_ms: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedControlJob> {
        let database = self.store.database();
        let generation = database.generation();
        let read = database.begin_read()?;
        let bytes = read
            .open_table(schema::MAILBOX_CONTROL_JOBS)?
            .get(control_key(account, store, id).as_slice())?
            .map(|v| v.value().to_vec())
            .ok_or(MailboxError::NotFound)?;
        let row = decode_canonical_body::<ClientControlJob>(&bytes)?;
        if row.account != account
            || row.store != store
            || row.copy_id != id
            || row.peer != latest.account()
        {
            return Err(MailboxError::Integrity("control source identity"));
        }
        if row.state != ClientControlState::STAGED || row.not_after <= now_ms {
            return Err(MailboxError::StateChanged);
        }
        let authority = self.prepare_control_authority(account, latest)?;
        let semantic = super::semantic::snapshot(self, &row)?;
        let ticket = if semantic.is_none() {
            let checked = self.prepare_control_ticket(
                account,
                row.body.as_slice(),
                row.kind,
                &authority,
                now_ms,
                pins,
            )?;
            if row.kind == ClientControlKind::REQUEST {
                None
            } else {
                Some(checked)
            }
        } else {
            None
        };
        if authority.database_generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        Ok(PreparedControlJob {
            row,
            expected: *blake3::hash(&bytes).as_bytes(),
            generation,
            authority,
            ticket,
            semantic,
        })
    }
    /// Commits current authority, local control evidence and ACK atomically.
    /// Pending requests never install or sync their reply ticket as a capability.
    pub fn commit_staged_control(&self, mut prepared: PreparedControlJob) -> MailboxResult<()> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let row = &mut prepared.row;
        let key = control_key(row.account, row.store, row.copy_id);
        let old = tx
            .open_table(schema::MAILBOX_CONTROL_JOBS)?
            .get(key.as_slice())?
            .map(|v| v.value().to_vec())
            .ok_or(MailboxError::StateChanged)?;
        if *blake3::hash(&old).as_bytes() != prepared.expected {
            return Err(MailboxError::StateChanged);
        }
        apply_authority_in_write(&tx, &prepared.authority)?;
        super::semantic::apply(&tx, row, prepared.semantic)?;
        if let Some(ticket) = &prepared.ticket {
            apply_ticket_in_write(&tx, ticket)?;
        }
        super::super::restore::retention::change_reference(
            &tx,
            row.account,
            row.authority_job,
            None,
        )?;
        row.authority_job = None;
        row.state = ClientControlState::VERIFIED;
        row.authority_fingerprint = prepared.authority.authority().fingerprint();
        let bytes = encode_canonical_body(row)?;
        quarantine::charge_control(&tx, row, key.len(), Some(old.len()), None)?;
        // Verified control evidence leaves the unresolved-evidence pool. Charge it
        // to bounded current control storage; a false ACK never frees capacity.
        tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
            .remove(key.as_slice())?;
        crate::mailbox::control::persistence::put(&tx, schema::MAILBOX_CONTROL_JOBS, &key, &bytes)?;
        crate::mailbox::inbox_state::persist_ack(
            &tx,
            &ClientAckRow {
                account: row.account,
                store: row.store,
                copy_id: row.copy_id,
                identity: row.identity,
                not_after: row.not_after,
                disposition: AckDisposition::STORED,
                state: ReceiveAckState::PENDING,
                catchup_pending: false,
                ext: Default::default(),
            },
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Stops same-format retries on future control semantics while retaining exact ciphertext/body.
    pub fn retain_control_unknown(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let key = control_key(account, store, id);
        let old = tx
            .open_table(schema::MAILBOX_CONTROL_JOBS)?
            .get(key.as_slice())?
            .map(|v| v.value().to_vec())
            .ok_or(MailboxError::NotFound)?;
        let mut row = decode_canonical_body::<ClientControlJob>(&old)?;
        if row.state == ClientControlState::VERIFIED {
            return Ok(());
        }
        row.state = ClientControlState::UNSUPPORTED;
        row.format_level = hub_core::FORMAT_LEVEL;
        let bytes = encode_canonical_body(&row)?;
        quarantine::charge_control(&tx, &row, key.len(), Some(old.len()), Some(bytes.len()))?;
        tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
            .insert(key.as_slice(), bytes.as_slice())?;
        tx.commit()?;
        Ok(())
    }
}
