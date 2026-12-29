//! Terminal, expired local rows fill the real charged pools before a production cleanup turn.
use super::*;
use crate::mailbox::{
    MailboxError, MailboxResult, inbox_state, receipt_intent, schema, send_intent,
};
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::{DeliveryId, DeviceId},
    mailbox::{
        copy::{Copy, InnerKind},
        ids::CopyId,
        inbox::AckDisposition,
        receipt::ReceiptState,
        storage_types::{
            client_receive::{
                ClientAckRow, ClientReceiptIntent, QuarantineState, ReceiptIntentState,
                ReceiveAckState,
            },
            client_ticket::{ClientControlJob, ClientControlKind, ClientControlState},
        },
    },
};
use redb::ReadableDatabase;

/// Fills receive, receipt, request, quarantine and compact-send pools until each refuses another row.
/// Every charge uses its production writer; returns total charged rows, including existing custody.
/// All seeded rows are expired and grant no effects.
pub fn fill_expired_pools(
    store: &crate::Store,
    account: AccountId,
    device: DeviceId,
    template: &CanonicalBytes<Copy, 278762>,
) -> MailboxResult<[usize; 5]> {
    receive(store, account)?;
    receipts(store, account, device)?;
    controls(store, account, template)?;
    quarantine(store, account, template)?;
    sends(store, account)?;
    totals(store)
}
/// Seeds `per_pool` expired rows in receive, receipt, request, quarantine and send pools.
/// Every row uses the same builders and writers as [`fill_expired_pools`].
pub fn fill_expired_rows(
    store: &crate::Store,
    account: AccountId,
    device: DeviceId,
    template: &CanonicalBytes<Copy, 278762>,
    per_pool: u32,
) -> MailboxResult<[usize; 5]> {
    let tx = crate::durable_write(&store.database())?;
    for n in 1..=per_pool {
        inbox_state::persist_ack(&tx, &ack(account, n, 1))?;
        if !receipt_intent::queue_in_write(&tx, &receipt(account, device, n, 1))? {
            return Err(MailboxError::Integrity("expired receipt fixture refused"));
        }
        let copy = copy(template, n)?;
        let source = StoreId::from_bytes([255; 16]);
        let id = copy.decode()?.header.decode()?.copy_id;
        let row = ClientControlJob {
            account,
            store: source,
            copy_id: id,
            copy,
            kind: if n % 2 == 0 {
                ClientControlKind::REQUEST
            } else {
                ClientControlKind::TICKET_EXCHANGE
            },
            body: BoundedBytes::new(vec![0]).unwrap(),
            peer: AccountId::from_bytes(bytes(n / 32)),
            identity: bytes(n),
            not_after: 1,
            retry_at_ms: u64::MAX,
            state: ClientControlState::REJECTED,
            format_level: hub_core::FORMAT_LEVEL,
            authority_fingerprint: [0; 32],
            authority_job: None,
            ext: Default::default(),
        };
        let key = crate::mailbox::requests::control_key(account, source, id);
        let value = encode_canonical_body(&row)?;
        crate::mailbox::quarantine::charge_control(&tx, &row, key.len(), None, Some(value.len()))?;
        tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
            .insert(key.as_slice(), value.as_slice())?;
        let id = logical(n);
        let draft = send_intent::CompactSend::new(
            send_intent::SendKey {
                account,
                logical_id: id,
                revision: 0,
                kind: InnerKind::PACKET,
            },
            AccountId::from_bytes([255; 32]),
            id,
            1,
            bytes(n),
        )?;
        let _ = send_intent::insert_compact_send_in_write(&tx, &draft)?;
    }
    tx.commit()?;
    for n in 1..=per_pool {
        let row = copy(template, n)?;
        let state = if n % 2 == 0 {
            QuarantineState::PENDING_KEYS
        } else {
            QuarantineState::INTEGRITY_BLOCKED
        };
        store
            .mailbox()
            .quarantine_copy(account, StoreId::from_bytes([255; 16]), &row, state, 1)?;
    }
    totals(store)
}
/// Keeps `acks` acknowledgements and `receipts` receipt duties no cleanup may remove yet.
pub fn fill_lasting_rows(
    store: &crate::Store,
    account: AccountId,
    device: DeviceId,
    acks: u32,
    receipts: u32,
) -> MailboxResult<()> {
    let lasting = u64::MAX / 2;
    let tx = crate::durable_write(&store.database())?;
    for n in 1..=acks {
        inbox_state::persist_ack(&tx, &ack(account, n, lasting))?;
    }
    for n in 1..=receipts {
        if !receipt_intent::queue_in_write(&tx, &receipt(account, device, n, lasting))? {
            return Err(MailboxError::Integrity("receipt fixture refused"));
        }
    }
    tx.commit()?;
    Ok(())
}
fn ack(account: AccountId, n: u32, not_after: u64) -> ClientAckRow {
    ClientAckRow {
        account,
        store: StoreId::from_bytes([255; 16]),
        copy_id: CopyId::from_bytes(bytes(n)),
        identity: bytes(n),
        not_after,
        disposition: AckDisposition::STORED,
        state: ReceiveAckState::ACKED,
        catchup_pending: false,
        ext: Default::default(),
    }
}
fn receipt(account: AccountId, device: DeviceId, n: u32, not_after: u64) -> ClientReceiptIntent {
    ClientReceiptIntent {
        account,
        peer: AccountId::from_bytes([255; 32]),
        logical_id: logical(n),
        revision: 1,
        receipt_state: ReceiptState::DELIVERED,
        device,
        generation: 1,
        not_after,
        source_not_after: not_after,
        not_before_ms: 1,
        state: ReceiptIntentState::SETTLED,
        batch_id: None,
        ext: Default::default(),
    }
}
fn totals(store: &crate::Store) -> MailboxResult<[usize; 5]> {
    use hub_core::mailbox::storage_types::{
        client_receive::ClientReceiveUsage, client_send::ClientSendUsage,
    };
    use inbox_state::storage;
    let read = store.database().begin_read()?;
    let mut counts = [0; 5];
    for (count, limit) in counts.iter_mut().zip([
        storage::RECEIVE,
        storage::RECEIPTS,
        storage::CONTROLS,
        storage::QUARANTINE,
    ]) {
        let table = read.open_table(limit.usage)?;
        let value = table.get(limit.key)?.ok_or(MailboxError::NotFound)?;
        let usage: ClientReceiveUsage = decode_canonical_body(value.value())?;
        *count = usage.rows as usize;
    }
    let table = read.open_table(schema::MAILBOX_SEND_USAGE)?;
    let value = table
        .get(b"send".as_slice())?
        .ok_or(MailboxError::NotFound)?;
    let usage: ClientSendUsage = decode_canonical_body(value.value())?;
    counts[4] = usage.metadata_items as usize;
    Ok(counts)
}
fn bytes(n: u32) -> [u8; 32] {
    let mut id = [255; 32];
    id[28..].copy_from_slice(&n.to_be_bytes());
    id
}
fn logical(n: u32) -> DeliveryId {
    let mut id = [255; 16];
    id[12..].copy_from_slice(&n.to_be_bytes());
    DeliveryId::from_bytes(id)
}
fn receive(store: &crate::Store, account: AccountId) -> MailboxResult<usize> {
    let tx = crate::durable_write(&store.database())?;
    let mut count = 0;
    for n in 1..=65_537 {
        let row = ack(account, n, 1);
        match inbox_state::persist_ack(&tx, &row) {
            Ok(()) => count += 1,
            Err(MailboxError::Capacity(_)) => {
                tx.commit()?;
                return Ok(count);
            }
            Err(error) => return Err(error),
        }
    }
    Err(MailboxError::Integrity(
        "receive fixture did not reach its pool cap",
    ))
}
fn receipts(store: &crate::Store, account: AccountId, device: DeviceId) -> MailboxResult<usize> {
    let tx = crate::durable_write(&store.database())?;
    for (count, n) in (1..=65_537).enumerate() {
        let row = receipt(account, device, n, 1);
        if !receipt_intent::queue_in_write(&tx, &row)? {
            tx.commit()?;
            return Ok(count);
        }
    }
    Err(MailboxError::Integrity(
        "receipt fixture did not reach its pool cap",
    ))
}
fn copy(
    template: &CanonicalBytes<Copy, 278762>,
    n: u32,
) -> MailboxResult<CanonicalBytes<Copy, 278762>> {
    let mut copy = template.decode()?;
    let mut header = copy.header.decode()?;
    header.copy_id = CopyId::from_bytes(bytes(n));
    header.grant_id = GrantId::from_bytes(logical(n / 32).into_bytes());
    header.not_after = 1;
    copy.header = CanonicalBytes::from_value(&header)?;
    Ok(CanonicalBytes::from_value(&copy)?)
}
fn controls(
    store: &crate::Store,
    account: AccountId,
    template: &CanonicalBytes<Copy, 278762>,
) -> MailboxResult<usize> {
    let tx = crate::durable_write(&store.database())?;
    let mut count = 0;
    let mut full = [false; 2];
    for n in 1..=1026 {
        let copy = copy(template, n)?;
        let source = StoreId::from_bytes([255; 16]);
        let id = copy.decode()?.header.decode()?.copy_id;
        let row = ClientControlJob {
            account,
            store: source,
            copy_id: id,
            copy,
            kind: if n % 2 == 0 {
                ClientControlKind::REQUEST
            } else {
                ClientControlKind::TICKET_EXCHANGE
            },
            body: BoundedBytes::new(vec![0]).unwrap(),
            peer: AccountId::from_bytes(bytes(n / 32)),
            identity: bytes(n),
            not_after: 1,
            retry_at_ms: u64::MAX,
            state: ClientControlState::REJECTED,
            format_level: hub_core::FORMAT_LEVEL,
            authority_fingerprint: [0; 32],
            authority_job: None,
            ext: Default::default(),
        };
        let key = crate::mailbox::requests::control_key(account, source, id);
        let value = encode_canonical_body(&row)?;
        match crate::mailbox::quarantine::charge_control(
            &tx,
            &row,
            key.len(),
            None,
            Some(value.len()),
        ) {
            Ok(()) => {
                tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
                    .insert(key.as_slice(), value.as_slice())?;
                count += 1;
            }
            Err(MailboxError::Capacity(_)) => {
                full[(n % 2) as usize] = true;
                if full.into_iter().all(|kind| kind) {
                    tx.commit()?;
                    return Ok(count);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(MailboxError::Integrity(
        "request fixture did not reach its pool cap",
    ))
}
fn quarantine(
    store: &crate::Store,
    account: AccountId,
    template: &CanonicalBytes<Copy, 278762>,
) -> MailboxResult<usize> {
    for n in 1..=1025 {
        let row = copy(template, n)?;
        let state = if n % 2 == 0 {
            QuarantineState::PENDING_KEYS
        } else {
            QuarantineState::INTEGRITY_BLOCKED
        };
        match store.mailbox().quarantine_copy(
            account,
            StoreId::from_bytes([255; 16]),
            &row,
            state,
            1,
        ) {
            Ok(()) => {}
            Err(MailboxError::Capacity(_)) => return Ok((n - 1) as usize),
            Err(error) => return Err(error),
        }
    }
    Err(MailboxError::Integrity(
        "quarantine fixture did not reach its pool cap",
    ))
}
fn sends(store: &crate::Store, account: AccountId) -> MailboxResult<usize> {
    let tx = crate::durable_write(&store.database())?;
    let mut count = 0;
    for n in 1..=65_537 {
        let id = logical(n);
        let draft = send_intent::CompactSend::new(
            send_intent::SendKey {
                account,
                logical_id: id,
                revision: 0,
                kind: InnerKind::PACKET,
            },
            AccountId::from_bytes([255; 32]),
            id,
            1,
            bytes(n),
        )?;
        match send_intent::insert_compact_send_in_write(&tx, &draft) {
            Ok(_) => count += 1,
            Err(MailboxError::Capacity(_)) => {
                tx.commit()?;
                return Ok(count);
            }
            Err(error) => return Err(error),
        }
    }
    Err(MailboxError::Integrity(
        "send fixture did not reach its pool cap",
    ))
}
