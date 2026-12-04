//! Bounded retirement shares the existing outbox delete/revision transaction.

use super::*;
use redb::WriteTransaction;

/// A replacement packet and its optional compact intent share the house outbox
/// transaction. Prior exact-copy evidence remains in its original revision.
pub(crate) fn refresh_revision_in_write(
    tx: &WriteTransaction,
    previous: &hub_core::packet::PacketEnvelope,
    packet: &hub_core::packet::PacketEnvelope,
    intent_seed: [u8; 32],
) -> MailboxResult<()> {
    let old = SendKey {
        account: previous.from_account,
        logical_id: previous.delivery_id,
        revision: previous.delivery_revision,
        kind: InnerKind::PACKET,
    };
    let next = SendKey {
        revision: packet.delivery_revision,
        ..old
    };
    if packet.from_account != old.account
        || packet.delivery_id != old.logical_id
        || packet.to_account != previous.to_account
        || packet.delivery_revision != previous.delivery_revision.saturating_add(1)
    {
        return Err(MailboxError::ImmutableConflict);
    }
    let owned_decision = previous.kind == hub_core::wire::PacketKind::FRIEND_DECISION
        && packet.kind == hub_core::wire::PacketKind::FRIEND_DECISION;
    let previous_artifact = owned_decision
        .then(|| encode_canonical_body(previous))
        .transpose()?;
    let previous = match persistence::load(tx, old) {
        Ok(row) => row,
        Err(MailboxError::NotFound) => return availability::carry_unavailable(tx, old, next),
        Err(MailboxError::Unsupported(_)) => return availability::mark_unavailable(tx, next),
        Err(error) => return Err(error),
    };
    let mut compact = CompactSend::packet(
        packet,
        PacketSendOptions {
            intent_seed,
            receipts_allowed: previous.receipts_allowed,
        },
    )?;
    if owned_decision && previous.inner_hash.is_none() && !previous.destinations.is_empty() {
        if previous.peer != packet.to_account
            || previous_artifact
                .as_ref()
                .is_none_or(|bytes| previous.artifact_hash != *blake3::hash(bytes).as_bytes())
        {
            return Err(MailboxError::ImmutableConflict);
        }
        // This is the same already owned cleanup, not a new contact capability.
        // No first-Put deadline/header exists yet, and local retirement remains intact.
        compact = compact.with_unfrozen_snapshot(&previous)?;
    }
    match insert_compact_send_in_write(tx, &compact) {
        Ok(_) => Ok(()),
        Err(MailboxError::Capacity(MailboxPool::Metadata)) => {
            availability::mark_unavailable(tx, next)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn cancel_revision_in_write(
    tx: &WriteTransaction,
    key: SendKey,
    now_ms: u64,
) -> MailboxResult<bool> {
    let raw = tx
        .open_table(schema::MAILBOX_SEND_META)?
        .get(key.encode().as_slice())?
        .map(|value| value.value().to_vec());
    let Some(raw) = raw else {
        return Ok(false);
    };
    let old: ClientSendRow = match persistence::decode(&raw) {
        Ok(row) => row,
        // The existing outbox's terminal marker remains the source of truth.
        // Opaque rows cannot transmit and must not be rewritten by this build.
        Err(MailboxError::Unsupported(_)) => return Ok(false),
        Err(error) => return Err(error),
    };
    if SendKey::of(&old) != key {
        return Err(MailboxError::Integrity("cancelled send key mismatch"));
    }
    if old.phase == SendPhase::CANCELED {
        // An earlier reducer commit may have ended work before its material
        // cleanup ran. The shared delete transaction still retires those bytes.
        material::release(tx, key)?;
        return Ok(false);
    }
    let mut next = old.clone();
    next.soft_pending = 0;
    let finished = matches!(
        old.phase,
        SendPhase::EXPIRED | SendPhase::PROTECTION_INCOMPLETE
    ) || old.not_after.is_some_and(|deadline| now_ms >= deadline);
    let mut uncertain = false;
    if !finished {
        for bytes in old.destinations.as_slice() {
            uncertain |= bytes.decode()?.has_uncertainty()?;
        }
    }
    next.phase = if uncertain {
        SendPhase::CANCEL_PENDING
    } else {
        SendPhase::CANCELED
    };
    next.due_at_ms = now_ms;
    transition_send_in_write(tx, key, old.generation, &next)?;
    if !uncertain {
        material::release(tx, key)?;
    }
    Ok(true)
}

/// Hostile audit of land/c2 (B2.4): cancels every ticket exchange of `account` still waiting
/// for the friend decision `decision`, which a newer re-sync answer replaced. The exchange is
/// sent only after its decision is ([`CompactSend::after_decision`]), so it would otherwise wait
/// forever; the newer answer stages its own. Reads `account`'s send rows once.
pub(crate) fn cancel_follow_ups_in_write(
    tx: &WriteTransaction,
    account: AccountId,
    decision: DeliveryId,
    now_ms: u64,
) -> MailboxResult<()> {
    let mut start = [0_u8; KEY_BYTES];
    start[..32].copy_from_slice(account.as_bytes());
    let mut end = [u8::MAX; KEY_BYTES];
    end[..32].copy_from_slice(account.as_bytes());
    let mut waiting = Vec::new();
    {
        let metadata = tx.open_table(schema::MAILBOX_SEND_META)?;
        for entry in metadata.range(start.as_slice()..=end.as_slice())? {
            let (_, value) = entry?;
            let row: ClientSendRow = match persistence::decode(value.value()) {
                Ok(row) => row,
                Err(MailboxError::Unsupported(_)) => continue,
                Err(error) => return Err(error),
            };
            if row.kind == InnerKind::TICKET_EXCHANGE && row.ext.after_decision == Some(decision) {
                waiting.push(SendKey::of(&row));
            }
        }
    }
    for key in waiting {
        cancel_revision_in_write(tx, key, now_ms)?;
    }
    Ok(())
}
