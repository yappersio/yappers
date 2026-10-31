//! One shared bounded pool holds a staged packet/control or its complete frozen Inner.

use super::*;
use redb::WriteTransaction;

pub(super) fn check_stage_capacity(tx: &WriteTransaction, bytes: usize) -> MailboxResult<()> {
    let mut usage = persistence::usage(tx)?;
    charge(&mut usage, 0, bytes, true)
}

pub(super) fn stage(
    tx: &WriteTransaction,
    row: &ClientSendRow,
    artifact: &[u8],
) -> MailboxResult<()> {
    validate_staged(row, artifact)?;
    if let Some(old) = tx
        .open_table(schema::MAILBOX_SEND_ARTIFACT)?
        .get(SendKey::of(row).encode().as_slice())?
    {
        if old.value() != artifact {
            return Err(MailboxError::ImmutableConflict);
        }
        return Ok(());
    }
    let mut usage = persistence::usage(tx)?;
    charge(&mut usage, 0, artifact.len(), true)?;
    persistence::save_usage(tx, &usage)?;
    tx.open_table(schema::MAILBOX_SEND_ARTIFACT)?
        .insert(SendKey::of(row).encode().as_slice(), artifact)?;
    Ok(())
}

/// Validates the same staged artifact shape at insertion, restart and material replacement.
pub(super) fn validate_staged(row: &ClientSendRow, artifact: &[u8]) -> MailboxResult<()> {
    if !matches!(
        row.kind,
        InnerKind::OWN_HISTORY | InnerKind::PACKET | InnerKind::TICKET_EXCHANGE
    ) || row.kind == InnerKind::PACKET && !row.hard_complete
        || row.artifact_hash != *blake3::hash(artifact).as_bytes()
    {
        return Err(MailboxError::ImmutableConflict);
    }
    if row.kind == InnerKind::TICKET_EXCHANGE {
        super::artifact::bind(row, artifact)?;
    } else {
        let _: hub_core::packet::PacketEnvelope = decode_canonical_body(artifact)?;
    }
    Ok(())
}

pub(super) fn replace(
    tx: &WriteTransaction,
    row: &ClientSendRow,
    inner: &Inner,
    encoded: &[u8],
) -> MailboxResult<()> {
    let key = SendKey::of(row).encode();
    let staged = tx
        .open_table(schema::MAILBOX_SEND_ARTIFACT)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec());
    if let Some(bytes) = &staged {
        validate_staged(row, bytes)?;
        if bytes.as_slice() != inner.artifact.as_slice() {
            return Err(MailboxError::ImmutableConflict);
        }
    } else if row.kind == InnerKind::OWN_HISTORY {
        return Err(MailboxError::Integrity("own packet staging is missing"));
    }
    let mut usage = persistence::usage(tx)?;
    charge(
        &mut usage,
        staged.as_ref().map_or(0, Vec::len),
        encoded.len(),
        staged.is_none(),
    )?;
    persistence::save_usage(tx, &usage)?;
    tx.open_table(schema::MAILBOX_SEND_ARTIFACT)?
        .remove(key.as_slice())?;
    crate::mailbox::restore::publication::retention::pin_inner(tx, row.account, inner, true)?;
    tx.open_table(schema::MAILBOX_SEND_INNER)?
        .insert(key.as_slice(), encoded)?;
    Ok(())
}

fn charge(
    usage: &mut ClientSendUsage,
    old_bytes: usize,
    new_bytes: usize,
    new_item: bool,
) -> MailboxResult<()> {
    usage.frozen_bytes = usage
        .frozen_bytes
        .checked_sub(
            u64::try_from(old_bytes).map_err(|_| MailboxError::Integrity("material length"))?,
        )
        .and_then(|bytes| bytes.checked_add(u64::try_from(new_bytes).ok()?))
        .ok_or(MailboxError::Integrity("material byte accounting"))?;
    if new_item {
        usage.frozen_items = usage
            .frozen_items
            .checked_add(1)
            .ok_or(MailboxError::Capacity(MailboxPool::FrozenItems))?;
    }
    if usage.frozen_bytes > MAX_SEND_FROZEN_BYTES {
        return Err(MailboxError::Capacity(MailboxPool::FrozenBytes));
    }
    if usage.frozen_items > MAX_SEND_FROZEN_ITEMS {
        return Err(MailboxError::Capacity(MailboxPool::FrozenItems));
    }
    Ok(())
}

pub(super) fn release(tx: &WriteTransaction, send: SendKey) -> MailboxResult<bool> {
    let account = send.account;
    let key = send.encode();
    let inner_bytes = tx
        .open_table(schema::MAILBOX_SEND_INNER)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec());
    if let Some(inner) = &inner_bytes {
        let inner: Inner = decode_canonical_body(inner)?;
        crate::mailbox::receipt_intent::settle_batch_in_write(tx, send, &inner)?;
        crate::mailbox::restore::publication::retention::pin_inner(tx, account, &inner, false)?;
    }
    let inner = inner_bytes.as_ref().map(Vec::len);
    let artifact = tx
        .open_table(schema::MAILBOX_SEND_ARTIFACT)?
        .get(key.as_slice())?
        .map(|value| value.value().len());
    if inner.is_some() && artifact.is_some() {
        return Err(MailboxError::Integrity("duplicate send material"));
    }
    let Some(bytes) = inner.or(artifact) else {
        return Ok(false);
    };
    let mut usage = persistence::usage(tx)?;
    usage.frozen_bytes = usage
        .frozen_bytes
        .checked_sub(u64::try_from(bytes).map_err(|_| MailboxError::Integrity("material length"))?)
        .ok_or(MailboxError::Integrity("material byte underflow"))?;
    usage.frozen_items = usage
        .frozen_items
        .checked_sub(1)
        .ok_or(MailboxError::Integrity("material item underflow"))?;
    persistence::save_usage(tx, &usage)?;
    tx.open_table(schema::MAILBOX_SEND_INNER)?
        .remove(key.as_slice())?;
    tx.open_table(schema::MAILBOX_SEND_ARTIFACT)?
        .remove(key.as_slice())?;
    Ok(true)
}
