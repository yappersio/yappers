//! One shared exact-entry reducer serves both transport admission and retained-evidence replay.

use super::super::{
    MailboxError, MailboxResult,
    send_intent::{SendEvidence, SendKey, apply_send_evidence_in_write},
};
use super::ReceiptReceiveCommit;
use hub_core::{
    codec::CanonicalWireError,
    ids::AccountId,
    mailbox::{
        copy::InnerKind,
        receipt::{DeviceReceipt, ReceiptState},
    },
};

pub(super) fn apply(
    write: &redb::WriteTransaction,
    account: AccountId,
    receipt: &DeviceReceipt,
) -> MailboxResult<ReceiptReceiveCommit> {
    let mut outcome = ReceiptReceiveCommit {
        applied: 0,
        retained_unknown: false,
    };
    for bytes in receipt.entries.as_slice() {
        let entry = match bytes.decode() {
            Ok(entry) => entry,
            Err(CanonicalWireError::Unknown(_)) => {
                outcome.retained_unknown = true;
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let key = SendKey {
            account,
            logical_id: entry.logical_id,
            revision: entry.revision,
            kind: InnerKind::PACKET,
        };
        match apply_send_evidence_in_write(
            write,
            key,
            SendEvidence::Device {
                peer: receipt.recipient,
                device: receipt.device,
                generation: receipt.device_generation,
                read: entry.state == ReceiptState::READ,
            },
        ) {
            Ok(_) => outcome.applied += 1,
            Err(MailboxError::NotFound | MailboxError::InvalidInput(_)) => {}
            Err(
                MailboxError::Unsupported(_)
                | MailboxError::Canonical(CanonicalWireError::Unknown(_)),
            ) => outcome.retained_unknown = true,
            Err(error) => return Err(error),
        }
    }
    Ok(outcome)
}
