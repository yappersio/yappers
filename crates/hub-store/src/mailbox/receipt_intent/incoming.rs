//! Receipt effects share their held identity and store ACK commit, without receipt feedback.

use super::super::{
    MailboxError, MailboxRepository, MailboxResult,
    inbox_state::{self, ReceiveInput, local::LocalReceiveWitness},
    schema,
};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        copy::InnerKind,
        receipt::DeviceReceipt,
        storage_types::client_receive::{ClientAckRow, ClientHeldIdentity, ClientReceiptEvidence},
    },
};
use hub_crypto::{
    DeviceKeyBundle,
    mailbox::{AuthenticatedArtifact, receipt_logical_id, verify_receipt_artifact},
};
use redb::ReadableTable;

/// Closed result of current local lifecycle and portable recipient-device verification.
pub struct PreparedReceiptReceive {
    local: LocalReceiveWitness,
    authority: Option<[u8; 32]>,
    held: ClientHeldIdentity,
    acks: Vec<ClientAckRow>,
    evidence: ClientReceiptEvidence,
}
/// Durable receipt processing counts; none requests another receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiptReceiveCommit {
    /// Understood receipt entries applied to existing matching packet intents.
    pub applied: usize,
    /// Exact signed evidence retained for at least one future entry.
    pub retained_unknown: bool,
}

impl MailboxRepository<'_> {
    /// Verifies the original recipient's certificate, activation and batch signature.
    /// Each unknown entry remains independent of its understood siblings.
    pub fn prepare_receipt_receive(
        &self,
        input: ReceiveInput<'_>,
        device: &DeviceKeyBundle,
    ) -> MailboxResult<PreparedReceiptReceive> {
        if input.inner.kind() != InnerKind::RECEIPT {
            return Err(MailboxError::InvalidInput("receipt receive kind"));
        }
        let local = self.local_receive_witness(input.account, device)?;
        let authority = input
            .inner
            .authority()
            .ok_or(MailboxError::PendingAuthority)?
            .clone();
        let proof = authority.decode()?;
        let certificate = proof.certificate.decode()?;
        let current = self.control_authority_snapshot(
            input.account,
            input.peer,
            certificate.device_id,
            certificate.device_generation,
        )?;
        let revoked = current.as_ref().is_some_and(|w| w.known_revoked());
        let verified = match verify_receipt_artifact(
            &proof,
            input.inner.artifact(),
            input.peer,
            input.account,
            super::super::control::certified_revocation(&certificate, revoked),
        )? {
            AuthenticatedArtifact::Known(value) => value,
            AuthenticatedArtifact::Unknown(value) => {
                return Err(MailboxError::Unsupported(value.unknown()));
            }
        };
        let receipt = verified.receipt();
        let logical_id = DeliveryId::from_bytes(receipt_logical_id(&receipt.unsigned_bytes()?)?);
        let acks = inbox_state::derive_ack_rows(&input, logical_id, 0)?;
        let held = ClientHeldIdentity {
            account: input.account,
            peer: input.peer,
            logical_id,
            revision: 0,
            kind: InnerKind::RECEIPT,
            packet_id: None,
            artifact_hash: *blake3::hash(input.inner.artifact()).as_bytes(),
            not_after: input.inner.not_after(),
            received_at_ms: input.now_ms,
            ext: Default::default(),
        };
        let evidence = ClientReceiptEvidence {
            account: input.account,
            peer: input.peer,
            receipt: CanonicalBytes::from_value(receipt)?,
            authority,
            not_after: input.inner.not_after(),
            format_level: hub_core::FORMAT_LEVEL,
            ext: Default::default(),
        };
        Ok(PreparedReceiptReceive {
            local,
            authority: current.as_ref().map(|w| w.fingerprint()),
            held,
            acks,
            evidence,
        })
    }

    /// Applies exact known entries and parks future entries before acknowledging custody.
    /// Missing unrelated intents and unsupported siblings do not hide known entries.
    pub fn commit_receipt_receive(
        &self,
        prepared: PreparedReceiptReceive,
    ) -> MailboxResult<ReceiptReceiveCommit> {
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
            prepared.held.account,
            prepared.held.peer,
            prepared.authority,
        )?;
        crate::inbox::require_accepted_contact_only(
            &write,
            prepared.held.account,
            prepared.held.peer,
        )?;
        let receipt: DeviceReceipt = prepared.evidence.receipt.decode()?;
        let outcome = super::reduce::apply(&write, prepared.held.account, &receipt)?;
        if outcome.retained_unknown {
            retain_evidence(&write, &prepared.evidence, prepared.held.logical_id)?;
        }
        inbox_state::persist_received_held(&write, &prepared.held)?;
        for ack in &prepared.acks {
            inbox_state::persist_ack(&write, ack)?;
            super::super::quarantine::remove_in_write(&write, ack.account, ack.store, ack.copy_id)?;
        }
        write.commit()?;
        Ok(outcome)
    }
}

fn retain_evidence(
    tx: &redb::WriteTransaction,
    row: &ClientReceiptEvidence,
    id: DeliveryId,
) -> MailboxResult<()> {
    let key = [row.account.as_bytes().as_slice(), id.as_bytes()].concat();
    let mut table = tx.open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?;
    if let Some(old) = table.get(key.as_slice())? {
        let old: ClientReceiptEvidence = decode_canonical_body(old.value())?;
        if old.receipt != row.receipt
            || old.authority != row.authority
            || old.not_after != row.not_after
        {
            return Err(MailboxError::ImmutableConflict);
        }
        return Ok(());
    }
    let bytes = encode_canonical_body(row)?;
    inbox_state::storage::charge(
        tx,
        inbox_state::storage::RECEIVE,
        key.len(),
        None,
        Some(bytes.len()),
    )?;
    table.insert(key.as_slice(), bytes.as_slice())?;
    Ok(())
}
