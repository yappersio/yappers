//! A terminal exact send releases its obligations in the same transaction as its frozen bytes.
use super::*;
use crate::mailbox::send_intent::SendKey;
use hub_core::mailbox::{
    copy::{Inner, InnerKind},
    receipt::{DeviceReceipt, ReceiptState},
};

pub(crate) fn settle_batch_in_write(
    tx: &WriteTransaction,
    batch: SendKey,
    inner: &Inner,
) -> MailboxResult<()> {
    if inner.kind != InnerKind::RECEIPT {
        return Ok(());
    }
    let receipt: DeviceReceipt = decode_canonical_body(inner.artifact.as_slice())?;
    if receipt.recipient != batch.account
        || hub_crypto::mailbox::receipt_logical_id(&receipt.unsigned_bytes()?)?
            != batch.logical_id.into_bytes()
    {
        return Err(MailboxError::Integrity("receipt settlement batch binding"));
    }
    let mut rows = Vec::new();
    let table = tx.open_table(schema::MAILBOX_RECEIPT_INTENTS)?;
    for entry in receipt.entries.as_slice() {
        let entry = entry.decode()?;
        // A READ entry also coalesces this device's earlier DELIVERED obligation.
        for state in [ReceiptState::DELIVERED, ReceiptState::READ] {
            if state.code() > entry.state.code() {
                continue;
            }
            let identity = key(
                batch.account,
                receipt.sender,
                (entry.logical_id, entry.revision, state),
                (receipt.device, receipt.device_generation),
            );
            if let Some(bytes) = table.get(identity.as_slice())? {
                let row: ClientReceiptIntent = decode_canonical_body(bytes.value())?;
                if receipt_key(&row) != identity {
                    return Err(MailboxError::Integrity("receipt settlement identity"));
                }
                if row.batch_id == Some(batch.logical_id)
                    && row.state == ReceiptIntentState::SENDING
                {
                    rows.push(row);
                }
            }
        }
    }
    drop(table);
    settle_in_write(tx, &rows, batch.logical_id, true)
}
