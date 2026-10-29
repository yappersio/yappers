//! Validated live signals update exact current intents in the house receipt write.
//! Optional soft work keeps the original packet; quota cannot undo device evidence.
use super::*;
use hub_core::{packet::PacketEnvelope, receipt::Receipt};
use redb::WriteTransaction;

/// Local result of folding an already authenticated live persistence signal.
pub(crate) enum LiveSignal {
    /// This nonparticipating house packet has no current mailbox intent.
    Untracked,
    /// The exact intent did not permit application receipt evidence.
    Disabled,
    /// Exact current progress/evidence was committed in the containing write.
    Applied,
}

/// The caller has already verified the signature, actual packet/archive identity
/// and recipient authority. This function creates no proof for another revision.
pub(crate) fn apply_live_receipt_in_write(
    tx: &WriteTransaction,
    receipt: &Receipt,
    packet: Option<&PacketEnvelope>,
) -> MailboxResult<LiveSignal> {
    let unsigned = &receipt.unsigned;
    let key = SendKey {
        account: unsigned.sender_account,
        logical_id: unsigned.delivery_id,
        revision: unsigned.delivery_revision,
        kind: InnerKind::PACKET,
    };
    let old = match persistence::load(tx, key) {
        Ok(row) => row,
        Err(MailboxError::NotFound) => return Ok(LiveSignal::Untracked),
        Err(error) => return Err(error),
    };
    if old.peer != unsigned.receiver_account
        || old.target_manifest != unsigned.recipient_manifest_id.into_bytes()
    {
        return Err(MailboxError::ImmutableConflict);
    }
    if !old.receipts_allowed {
        return Ok(LiveSignal::Disabled);
    }
    let mut row = reduce_evidence(
        &old,
        SendEvidence::Device {
            peer: unsigned.receiver_account,
            device: unsigned.receiving_device,
            generation: unsigned.receiving_device_generation,
            read: false,
        },
    )?;
    if row.inner_hash.is_none() && row.soft_pending != 0 {
        let bytes = packet.map(encode_canonical_body).transpose()?;
        let existing = tx
            .open_table(schema::MAILBOX_SEND_ARTIFACT)?
            .get(key.encode().as_slice())?
            .map(|value| value.value().to_vec());
        match bytes.as_deref().or(existing.as_deref()) {
            Some(bytes) => {
                artifact::bind(&row, bytes)?;
                match material::stage(tx, &row, bytes) {
                    Ok(()) => {}
                    Err(MailboxError::Capacity(
                        MailboxPool::FrozenBytes | MailboxPool::FrozenItems,
                    )) => {
                        // This is optional protection after authenticated delivery.
                        // Retain Delivered and end only the unavailable soft work.
                        row.soft_pending = 0;
                        row.phase = SendPhase::PROTECTION_INCOMPLETE;
                        row.due_at_ms = u64::MAX;
                    }
                    Err(error) => return Err(error),
                }
            }
            None => {
                return Err(MailboxError::Integrity(
                    "live soft work lost its exact packet",
                ));
            }
        }
    }
    transition_send_in_write(tx, key, old.generation, &row)?;
    Ok(LiveSignal::Applied)
}
