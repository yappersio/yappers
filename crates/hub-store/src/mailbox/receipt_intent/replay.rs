//! Exact retained signature evidence grants semantic replay only after current local/peer CAS.

use super::super::inbox_state::local::LocalReceiveWitness;
use super::evidence::ClaimedReceiptEvidence;
use super::*;
use hub_core::mailbox::{
    receipt::DeviceReceipt, storage_types::client_receive::ClientReceiptEvidence,
};
use hub_crypto::{
    DeviceKeyBundle,
    mailbox::{AuthenticatedArtifact, verify_receipt_artifact},
};

/// Closed preparation over an exact claimed row, with no transport or outward receipt artifacts.
pub struct PreparedReceiptReplay {
    local: LocalReceiveWitness,
    authority: Option<[u8; 32]>,
    claim: ClaimedReceiptEvidence,
    receipt: DeviceReceipt,
}

impl MailboxRepository<'_> {
    /// Revalidates the original signed receipt and portable author proof under current revocations.
    /// The old transport deadline is preserved evidence; accepted late entries do not reopen work.
    pub fn prepare_receipt_replay(
        &self,
        claim: ClaimedReceiptEvidence,
        device: &DeviceKeyBundle,
    ) -> MailboxResult<PreparedReceiptReplay> {
        let row = &claim.row;
        let local = self.local_receive_witness(row.account, device)?;
        let proof = row.authority.decode()?;
        let certificate = proof.certificate.decode()?;
        let current = self.control_authority_snapshot(
            row.account,
            row.peer,
            certificate.device_id,
            certificate.device_generation,
        )?;
        let revoked = current
            .as_ref()
            .is_some_and(|current| current.known_revoked());
        let receipt = match verify_receipt_artifact(
            &proof,
            row.receipt.as_bytes(),
            row.peer,
            row.account,
            super::super::control::certified_revocation(&certificate, revoked),
        )? {
            AuthenticatedArtifact::Known(verified) => verified.receipt().clone(),
            AuthenticatedArtifact::Unknown(unknown) => {
                return Err(MailboxError::Unsupported(unknown.unknown()));
            }
        };
        Ok(PreparedReceiptReplay {
            local,
            authority: current.as_ref().map(|current| current.fingerprint()),
            claim,
            receipt,
        })
    }

    /// Atomically applies newly understood exact entries and settles only their exact evidence row.
    /// It never creates an ACK, held transport identity, private receipt or outward receipt intent.
    pub fn commit_receipt_replay(
        &self,
        prepared: PreparedReceiptReplay,
    ) -> MailboxResult<ReceiptReceiveCommit> {
        let _identity = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        if database.generation() != prepared.claim.generation {
            return Err(MailboxError::StateChanged);
        }
        let write = crate::durable_write(&database)?;
        prepared
            .local
            .check(self.store, database.generation(), &write)?;
        let row = &prepared.claim.row;
        super::super::control::check_control_authority_in_write(
            &write,
            row.account,
            row.peer,
            prepared.authority,
        )?;
        crate::inbox::require_accepted_contact_only(&write, row.account, row.peer)?;
        let old = write
            .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?
            .get(prepared.claim.key.as_slice())?
            .map(|value| value.value().to_vec())
            .ok_or(MailboxError::StateChanged)?;
        if old != prepared.claim.expected {
            return Err(MailboxError::StateChanged);
        }
        let current: ClientReceiptEvidence = decode_canonical_body(&old)?;
        if current != *row {
            return Err(MailboxError::StateChanged);
        }
        let outcome = super::reduce::apply(&write, row.account, &prepared.receipt)?;
        if outcome.retained_unknown {
            let mut retained = current;
            retained.format_level = hub_core::FORMAT_LEVEL;
            let encoded = encode_canonical_body(&retained)?;
            storage::charge(
                &write,
                storage::RECEIVE,
                prepared.claim.key.len(),
                Some(old.len()),
                Some(encoded.len()),
            )?;
            write
                .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?
                .insert(prepared.claim.key.as_slice(), encoded.as_slice())?;
        } else {
            storage::charge(
                &write,
                storage::RECEIVE,
                prepared.claim.key.len(),
                Some(old.len()),
                None,
            )?;
            write
                .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?
                .remove(prepared.claim.key.as_slice())?;
        }
        write.commit()?;
        Ok(outcome)
    }
}
