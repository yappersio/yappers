//! Completed signed slot coverage reclaims only its matching advisory enrollment work.
use super::*;

/// Signed installed slot coverage consumes only a completed local enrollment context.
pub(in crate::mailbox) fn complete_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    roster: &hub_core::mailbox::provisioning::RootSlotRoster,
) -> MailboxResult<()> {
    if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
        return Ok(());
    }
    let target_key = key(b"enrollment/", account, roster.store_id);
    let proposals_key = key(b"slot-proposals/", account, roster.store_id);
    let pending = match get::<ClientPendingEnrollment>(tx, &target_key) {
        Ok(value) => value,
        Err(MailboxError::Canonical(_) | MailboxError::Unsupported(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
    if pending.as_ref().is_some_and(|row| {
        row.account != account
            || row.store != roster.store_id
            || row.certificate != roster.certificate
            || !row.missing.is_empty()
    }) {
        return Ok(());
    }
    let proposals = match get::<ClientEnrollmentProposals>(tx, &proposals_key) {
        Ok(Some(value)) => value,
        Ok(None) | Err(MailboxError::Canonical(_) | MailboxError::Unsupported(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
    if proposals.account != account
        || proposals.store != roster.store_id
        || proposals.context
            != *SlotProposalContext::enrollment(&roster.certificate.decode()?)?.digest()
    {
        return Ok(());
    }
    let slots = roster
        .slots
        .as_slice()
        .iter()
        .map(|slot| slot.decode())
        .collect::<Result<Vec<_>, _>>()?;
    for exact in proposals.proposals.as_slice() {
        let batch = exact.decode()?;
        for proof in batch.proposals.as_slice() {
            let proof = proof.decode()?;
            if !slots
                .iter()
                .any(|slot| slot.slot == proof.slot && slot.slot_key == proof.slot_key)
            {
                return Ok(());
            }
        }
    }
    put(
        tx,
        &key(b"approved-slots/", account, roster.store_id),
        &proposals,
        &prefix(b"approved-slots/", account),
    )?;
    control::persistence::remove(tx, schema::MAILBOX_CONTROL, &target_key)?;
    control::persistence::remove(tx, schema::MAILBOX_CONTROL, &proposals_key)
}

/// Replayed proofs of already approved slots do not reopen completed enrollment.
pub(super) fn already_enrolled(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    batch: &SlotProposalBatch,
) -> MailboxResult<bool> {
    let row = tx
        .open_table(schema::MAILBOX_STORE_CONTROL)?
        .get(control::store_key(account, store).as_slice())?
        .map(|value| {
            decode_canonical_body::<
                hub_core::mailbox::storage_types::client_control::ClientStoreControlRow,
            >(value.value())
        })
        .transpose()?;
    let Some(row) = row else {
        return Ok(false);
    };
    let roster = row.roster.decode()?;
    if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
        return Ok(false);
    }
    if batch.context != *SlotProposalContext::enrollment(&roster.certificate.decode()?)?.digest() {
        return Ok(false);
    }
    let slots = roster
        .slots
        .as_slice()
        .iter()
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?;
    for value in batch.proposals.as_slice() {
        let proposal = value.decode()?;
        if !slots
            .iter()
            .any(|slot| slot.slot == proposal.slot && slot.slot_key == proposal.slot_key)
        {
            return Ok(false);
        }
    }
    Ok(true)
}
