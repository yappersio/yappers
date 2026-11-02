//! Upgrade/corruption fixtures mutate only already accepted, held mailbox evidence.

use crate::mailbox::{MailboxError, MailboxResult, inbox_state, schema};
use hub_core::{
    codec::decode_canonical_body,
    mailbox::{
        inspect::inspect_inner,
        storage_types::{client_parked::ClientParkedMailbox, client_receive::ClientHeldIdentity},
    },
    packet::PacketEnvelope,
};
use redb::ReadableTable;

/// Marks already admitted signed receipt evidence as awaiting a newer interpreter.
pub fn lower_receipt_format(
    store: &crate::Store,
    account: hub_core::ids::AccountId,
    logical: hub_core::ids::DeliveryId,
) -> MailboxResult<()> {
    use hub_core::codec::encode_canonical_body;
    use hub_core::mailbox::storage_types::client_receive::ClientReceiptEvidence;
    let tx = crate::durable_write(&store.database())?;
    let key = [account.as_bytes().as_slice(), logical.as_bytes()].concat();
    let old = tx
        .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec())
        .ok_or(MailboxError::NotFound)?;
    let mut row: ClientReceiptEvidence = decode_canonical_body(&old)?;
    row.format_level = hub_core::FORMAT_LEVEL - 1;
    let bytes = encode_canonical_body(&row)?;
    inbox_state::storage::charge(
        &tx,
        inbox_state::storage::RECEIVE,
        key.len(),
        Some(old.len()),
        Some(bytes.len()),
    )?;
    tx.open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?
        .insert(key.as_slice(), bytes.as_slice())?;
    tx.commit()?;
    Ok(())
}

/// Models a build upgrade without changing a byte of the accepted proof-bearing body.
pub fn lower_parked_format(
    store: &crate::Store,
    key: &crate::ParkedUnknownKey,
) -> MailboxResult<()> {
    rewrite_held(store, key, false)
}

/// Deliberately corrupts one already-held fixture row so integration tests can prove scoped repair.
/// This helper exists only under the crate's existing test/test-support configuration.
pub fn corrupt_parked_body(
    store: &crate::Store,
    key: &crate::ParkedUnknownKey,
) -> MailboxResult<()> {
    rewrite_held(store, key, true)
}

fn rewrite_held(
    store: &crate::Store,
    key: &crate::ParkedUnknownKey,
    corrupt: bool,
) -> MailboxResult<()> {
    if key.category != crate::ParkedUnknownCategory::MailboxContent || hub_core::FORMAT_LEVEL == 0 {
        return Err(MailboxError::InvalidInput("parked upgrade fixture scope"));
    }
    let database = store.database();
    let tx = crate::durable_write(&database)?;
    let original = tx
        .open_table(crate::schema::PARKED_UNKNOWN)?
        .get(key.encode().as_slice())?
        .map(|value| value.value().to_vec())
        .ok_or(MailboxError::NotFound)?;
    let (_, body) = crate::parked_unknown::decode_value(&original)
        .ok_or(MailboxError::Integrity("parked fixture value"))?;
    let value = decode_canonical_body::<ClientParkedMailbox>(&body)?;
    let inner = inspect_inner(value.inner.as_slice())?;
    let packet = decode_canonical_body::<PacketEnvelope>(inner.artifact())?;
    let identity = inbox_state::identity(
        value.account,
        value.peer,
        packet.delivery_id,
        packet.delivery_revision,
        inner.kind(),
    );
    let held = tx
        .open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?
        .get(inbox_state::held_key(value.account, &identity).as_slice())?
        .map(|held| decode_canonical_body::<ClientHeldIdentity>(held.value()))
        .transpose()?
        .ok_or(MailboxError::NotFound)?;
    if value.peer != key.peer
        || held.packet_id != Some(packet.packet_id)
        || packet.packet_id.as_bytes() != &key.item
        || held.received_at_ms != key.parked_at_ms
        || held.artifact_hash != *blake3::hash(inner.artifact()).as_bytes()
    {
        return Err(MailboxError::ImmutableConflict);
    }
    let retained = if corrupt { &[255][..] } else { body.as_slice() };
    tx.open_table(crate::schema::PARKED_UNKNOWN)?.insert(
        key.encode().as_slice(),
        crate::parked_unknown::encode_value(hub_core::FORMAT_LEVEL - 1, retained).as_slice(),
    )?;
    tx.commit()?;
    Ok(())
}
