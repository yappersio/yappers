//! Bounded canonical metadata updates and immutable-input comparison inside one writer.
use super::*;
use redb::WriteTransaction;

pub(super) fn decode<T: CanonicalBody>(bytes: &[u8]) -> MailboxResult<T> {
    decode_canonical_body(bytes).map_err(|e| match e {
        hub_core::codec::CanonicalWireError::Unknown(part) => MailboxError::Unsupported(part),
        e => e.into(),
    })
}
pub(super) fn load(tx: &WriteTransaction, key: SendKey) -> MailboxResult<ClientSendRow> {
    let raw = tx
        .open_table(schema::MAILBOX_SEND_META)?
        .get(key.encode().as_slice())?
        .ok_or(MailboxError::NotFound)?
        .value()
        .to_vec();
    let row = decode(&raw)?;
    if SendKey::of(&row) != key {
        return Err(MailboxError::Integrity("send row key mismatch"));
    }
    Ok(row)
}
pub(super) fn usage(tx: &WriteTransaction) -> MailboxResult<ClientSendUsage> {
    tx.open_table(schema::MAILBOX_SEND_USAGE)?
        .get(b"send".as_slice())?
        .map(|v| decode(v.value()))
        .transpose()
        .map(|v| {
            v.unwrap_or(ClientSendUsage {
                frozen_bytes: 0,
                frozen_items: 0,
                metadata_bytes: 0,
                metadata_items: 0,
                ext: Default::default(),
            })
        })
}
pub(super) fn save_usage(tx: &WriteTransaction, usage: &ClientSendUsage) -> MailboxResult<()> {
    tx.open_table(schema::MAILBOX_SEND_USAGE)?
        .insert(b"send".as_slice(), encode_canonical_body(usage)?.as_slice())?;
    Ok(())
}
pub(super) fn index(time: u64, key: SendKey) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + KEY_BYTES);
    bytes.extend_from_slice(key.account.as_bytes());
    bytes.extend_from_slice(&time.to_be_bytes());
    bytes.extend_from_slice(key.logical_id.as_bytes());
    bytes.extend_from_slice(&key.revision.to_be_bytes());
    bytes.extend_from_slice(&key.kind.code().to_be_bytes());
    bytes
}
pub(super) fn reserve_metadata(row: &mut ClientSendRow) -> MailboxResult<()> {
    let bytes = u32::try_from(encode_canonical_body(row)?.len())
        .map_err(|_| MailboxError::Capacity(MailboxPool::Metadata))?;
    row.metadata_reservation = row.metadata_reservation.max(
        bytes
            .checked_add(INDEX_BYTES + EVIDENCE_RESERVE + 5)
            .ok_or(MailboxError::Capacity(MailboxPool::Metadata))?,
    );
    Ok(())
}
pub(super) fn save(
    tx: &WriteTransaction,
    old: Option<&ClientSendRow>,
    row: &ClientSendRow,
) -> MailboxResult<()> {
    let encoded = encode_canonical_body(row)?;
    let _: ClientSendRow = decode(&encoded)?;
    if encoded
        .len()
        .checked_add(INDEX_BYTES as usize)
        .is_none_or(|n| n > row.metadata_reservation as usize)
    {
        return Err(MailboxError::Integrity("metadata reservation exhausted"));
    }
    let mut usage = usage(tx)?;
    let old_bytes = old.map_or(0, |r| u64::from(r.metadata_reservation));
    usage.metadata_bytes = usage
        .metadata_bytes
        .checked_sub(old_bytes)
        .and_then(|v| v.checked_add(u64::from(row.metadata_reservation)))
        .ok_or(MailboxError::Integrity("metadata accounting"))?;
    if u64::from(row.metadata_reservation) > old_bytes
        && usage.metadata_bytes > MAX_SEND_METADATA_BYTES
    {
        return Err(MailboxError::Capacity(MailboxPool::Metadata));
    }
    if old.is_none() {
        usage.metadata_items = usage
            .metadata_items
            .checked_add(1)
            .ok_or(MailboxError::Capacity(MailboxPool::Metadata))?;
    }
    let key = SendKey::of(row);
    if let Some(old) = old {
        tx.open_table(schema::MAILBOX_SEND_DUE)?
            .remove(index(old.due_at_ms, key).as_slice())?;
        super::retirement::unindex(tx, old)?;
    }
    tx.open_table(schema::MAILBOX_SEND_META)?
        .insert(key.encode().as_slice(), encoded.as_slice())?;
    tx.open_table(schema::MAILBOX_SEND_CREATED)?
        .remove(index(row.created_at_ms, key).as_slice())?;
    if own_topup_work(row)? {
        tx.open_table(schema::MAILBOX_SEND_CREATED)?.insert(
            index(row.created_at_ms, key).as_slice(),
            key.encode().as_slice(),
        )?;
    }
    if network_work(row) {
        tx.open_table(schema::MAILBOX_SEND_DUE)?.insert(
            index(row.due_at_ms, key).as_slice(),
            key.encode().as_slice(),
        )?;
    }
    save_usage(tx, &usage)?;
    super::super::switching::observe_published(tx, row)?;
    super::retirement::index(tx, row)
}
fn own_topup_work(row: &ClientSendRow) -> MailboxResult<bool> {
    if row.kind != InnerKind::OWN_HISTORY
        || row.inner_hash.is_none()
        || matches!(
            row.phase,
            SendPhase::CANCEL_PENDING
                | SendPhase::CANCELED
                | SendPhase::EXPIRED
                | SendPhase::PROTECTION_INCOMPLETE
                | SendPhase::FEATURE_UNAVAILABLE
                | SendPhase::INTEGRITY_BLOCKED
        )
    {
        return Ok(false);
    }
    let Some(secondary) = row.destinations.as_slice().get(1) else {
        return Ok(false);
    };
    let secondary = secondary.decode()?;
    Ok(!secondary.has_custody()? && !secondary.unavailable)
}

pub(super) fn network_work(row: &ClientSendRow) -> bool {
    !matches!(
        row.phase,
        SendPhase::CANCELED
            | SendPhase::EXPIRED
            | SendPhase::PROTECTION_INCOMPLETE
            | SendPhase::FEATURE_UNAVAILABLE
            | SendPhase::INTEGRITY_BLOCKED
    ) && (!row.hard_complete
        || row.soft_pending != 0
        || row
            .destinations
            .as_slice()
            .iter()
            .any(|d| d.decode().and_then(|d| d.has_uncertainty()).unwrap_or(true)))
}
pub(super) fn immutable_equal(old: &ClientSendRow, new: &ClientSendRow) -> bool {
    SendKey::of(old) == SendKey::of(new)
        && old.peer == new.peer
        && old.semantic_id == new.semantic_id
        && old.source_revision == new.source_revision
        && old.created_at_ms == new.created_at_ms
        && old.intent_seed == new.intent_seed
        && old.artifact_hash == new.artifact_hash
        && old.target_manifest == new.target_manifest
        && old.targets == new.targets
        && old.receipts_allowed == new.receipts_allowed
        && old.intrinsic_expiry_ms == new.intrinsic_expiry_ms
        && old.not_after == new.not_after
        && old.inner_hash == new.inner_hash
        && old.ext == new.ext
        && old.destinations.len() == new.destinations.len()
        && old
            .destinations
            .as_slice()
            .iter()
            .zip(new.destinations.as_slice())
            .all(|(a, b)| match (a.decode(), b.decode()) {
                (Ok(a), Ok(b)) => {
                    a.ticket == b.ticket
                        && a.header == b.header
                        && a.ext.unknown == b.ext.unknown
                        && a.prior.len() == b.prior.len()
                        && a.prior
                            .as_slice()
                            .iter()
                            .zip(b.prior.as_slice())
                            .all(|(a, b)| match (a.decode(), b.decode()) {
                                (Ok(a), Ok(b)) => {
                                    a.ticket == b.ticket && a.header == b.header && a.ext == b.ext
                                }
                                _ => false,
                            })
                }
                _ => false,
            })
}
pub(crate) fn transition_send_in_write(
    tx: &WriteTransaction,
    key: SendKey,
    expected: u64,
    next: &ClientSendRow,
) -> MailboxResult<ClientSendRow> {
    let old = load(tx, key)?;
    if old.generation != expected {
        return Err(MailboxError::StateChanged);
    }
    if !immutable_equal(&old, next) {
        return Err(MailboxError::ImmutableConflict);
    }
    let terminal = |phase| {
        matches!(
            phase,
            SendPhase::CANCELED
                | SendPhase::EXPIRED
                | SendPhase::PROTECTION_INCOMPLETE
                | SendPhase::INTEGRITY_BLOCKED
        )
    };
    if terminal(old.phase) && !terminal(next.phase)
        || old.phase == SendPhase::CANCEL_PENDING
            && !matches!(next.phase, SendPhase::CANCEL_PENDING | SendPhase::CANCELED)
    {
        return Err(MailboxError::Integrity("terminal send work reopened"));
    }
    if next.progress.code() < old.progress.code()
        || old.hard_complete && !next.hard_complete
        || next.confirmed_targets & old.confirmed_targets != old.confirmed_targets
    {
        return Err(MailboxError::Integrity("positive evidence regressed"));
    }
    for (before, after) in old
        .destinations
        .as_slice()
        .iter()
        .zip(next.destinations.as_slice())
    {
        if before.decode()?.ever_committed && !after.decode()?.ever_committed {
            return Err(MailboxError::Integrity(
                "historical store custody regressed",
            ));
        }
        for (before, after) in before
            .decode()?
            .prior
            .as_slice()
            .iter()
            .zip(after.decode()?.prior.as_slice())
        {
            if before.decode()?.ever_committed && !after.decode()?.ever_committed {
                return Err(MailboxError::Integrity("prior variant custody regressed"));
            }
        }
    }
    let mut next = next.clone();
    next.metadata_reservation = old.metadata_reservation;
    next.generation = old
        .generation
        .checked_add(1)
        .ok_or(MailboxError::Integrity("send generation exhausted"))?;
    save(tx, Some(&old), &next)?;
    super::retirement::release_finished(tx, &next)?;
    Ok(next)
}
