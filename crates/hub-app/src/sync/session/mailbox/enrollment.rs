//! Exact device proofs use the same CPU admission, account authentication and aggregate budget as state pages.
use super::*;
use hub_core::mailbox::bootstrap::SlotProposalBatch;

pub(super) fn prepare(
    core: &OwnedDocumentSyncSession,
    catalog: &MailboxCatalog,
    signer: &EnrollmentSigner,
    rosters: &[hub_core::codec::CanonicalBytes<
        hub_core::mailbox::provisioning::RootSlotRoster,
        11368,
    >],
) -> Result<(Vec<SlotProposalBatch>, bool), DocumentSyncSessionError> {
    let account = core.context.account_id();
    let mut rows = match core.app.store.mailbox().sync_slot_proposals(account) {
        Ok(rows) => rows,
        Err(MailboxError::PendingAuthority | MailboxError::Unsupported(_))
        | Err(MailboxError::Canonical(CanonicalWireError::Unknown(_))) => {
            return Ok((Vec::new(), false));
        }
        Err(error) => return Err(error.into()),
    };
    let mut changed = false;
    let authority = core
        .app
        .store
        .mailbox()
        .load_control_authority(account, account)?;
    if let Some(authority) = authority {
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        for exact in rosters {
            let roster = exact.decode().map_err(MailboxError::from)?;
            if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
                continue;
            }
            if catalog.pin(roster.store_id).is_none() {
                continue;
            }
            let own = signer
                .propose(
                    account,
                    &roster.certificate.decode().map_err(MailboxError::from)?,
                )
                .map_err(MailboxError::from)?;
            let target = own
                .proposals
                .as_slice()
                .first()
                .ok_or(MailboxError::InvalidInput("own slot proposal"))?
                .decode()
                .map_err(MailboxError::from)?;
            if roster.slots.as_slice().iter().any(|value| {
                value
                    .decode()
                    .is_ok_and(|slot| slot.slot == target.slot && slot.slot_key == target.slot_key)
            }) {
                continue;
            }
            if rows
                .iter()
                .filter(|row| row.store == roster.store_id && row.context == own.context)
                .flat_map(|row| row.proposals.as_slice())
                .any(|value| {
                    value.decode().is_ok_and(|batch| {
                        batch.device == signer.device_id()
                            && batch.generation == signer.generation()
                    })
                })
            {
                continue;
            }
            changed |= record(core, own)?;
        }
        if changed {
            rows = core.app.store.mailbox().sync_slot_proposals(account)?;
        }
        for row in &rows {
            if catalog.pin(row.store).is_none() {
                continue;
            }
            let batches = row
                .proposals
                .as_slice()
                .iter()
                .map(|value| value.decode())
                .collect::<Result<Vec<_>, _>>()
                .map_err(MailboxError::from)?;
            if batches.iter().any(|batch| {
                batch.device == signer.device_id() && batch.generation == signer.generation()
            }) {
                continue;
            }
            if let Some(offered) = batches
                .iter()
                .find(|batch| hub_crypto::mailbox::verify_enrollment_offer(batch, manifest).is_ok())
            {
                let response = signer
                    .respond(offered, manifest)
                    .map_err(MailboxError::from)?;
                changed |= record(core, response)?;
            }
        }
    }
    let mut result = core
        .app
        .store
        .mailbox()
        .sync_slot_proposals(account)?
        .into_iter()
        .flat_map(|row| row.proposals.into_inner())
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()
        .map_err(MailboxError::from)?;
    result.sort_by_key(|batch| {
        (
            batch
                .proposals
                .as_slice()
                .first()
                .and_then(|value| value.decode().ok())
                .map(|value| value.store_id),
            batch.device,
        )
    });
    Ok((result, changed))
}

impl MailboxExchange {
    pub(super) fn next_record(
        &mut self,
        core: &mut OwnedDocumentSyncSession,
    ) -> Result<Option<DeviceSyncRecord>, DocumentSyncSessionError> {
        if self.prefer_proposals
            && let Some(record) = self.next_proposal(core)?
        {
            return Ok(Some(record));
        }
        if let Some(page) = self.next_page(core)? {
            return Ok(Some(
                DeviceSyncRecord::from_mailbox_state_page(&page).map_err(MailboxError::from)?,
            ));
        }
        self.next_proposal(core)
    }
    fn next_proposal(
        &mut self,
        core: &mut OwnedDocumentSyncSession,
    ) -> Result<Option<DeviceSyncRecord>, DocumentSyncSessionError> {
        let count = self.proposals.len() as u32;
        if self.proposals_sent >= count {
            return Ok(None);
        }
        // Every batch fits 911 bytes, plus its two existing carriers and frame header.
        if self.sent + 960 > self.allowance
            || core.budget.transferred_bytes + 1920 > core.budget.limits.max_session_bytes
        {
            return Ok(None);
        }
        let index = core.app.store.mailbox().next_sync_proposal(
            core.context.account_id(),
            core.context.peer_device_id(),
            count,
        )? as usize;
        let batch = self
            .proposals
            .get(index)
            .ok_or(MailboxError::StateChanged)?;
        let record = DeviceSyncRecord::from_slot_proposals(batch).map_err(MailboxError::from)?;
        let size = wire_bytes(&record)?;
        if size > core.budget.message_byte_cap() {
            return Ok(None);
        }
        core.budget.charge_bytes(size)?;
        self.sent += size as u64;
        self.proposals_sent += 1;
        Ok(Some(record))
    }
    pub(super) fn receive_record(
        &mut self,
        core: &mut OwnedDocumentSyncSession,
        record: DeviceSyncRecord,
    ) -> Result<bool, DocumentSyncSessionError> {
        let size = wire_bytes(&record)?;
        self.received = self
            .received
            .checked_add(size as u64)
            .ok_or(DocumentSyncSessionError::SessionBytesExceeded)?;
        if size > core.budget.message_byte_cap() || self.received > self.allowance {
            return Err(DocumentSyncSessionError::SessionBytesExceeded);
        }
        core.budget.charge_bytes(size)?;
        if record.record_kind == DeviceSyncRecordKind::MAILBOX_STATE {
            return self.receive(
                core,
                record
                    .decode_mailbox_state_page()
                    .map_err(MailboxError::from)?,
            );
        }
        let batch = record.decode_slot_proposals().map_err(MailboxError::from)?;
        let account = core.context.account_id();
        let changed = match core
            .app
            .store
            .mailbox()
            .record_enrollment_proposal(account, batch.clone())
        {
            Ok(changed) => changed,
            Err(
                MailboxError::PendingAuthority
                | MailboxError::StateChanged
                | MailboxError::Conflict,
            ) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let target = batch
            .proposals
            .as_slice()
            .first()
            .ok_or(MailboxError::InvalidInput("empty enrollment"))?
            .decode()
            .map_err(MailboxError::from)?
            .store_id;
        if self.catalog.pin(target).is_none() {
            return Ok(changed);
        }
        let authority = core
            .app
            .store
            .mailbox()
            .load_control_authority(account, account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let known = core.app.store.mailbox().sync_slot_proposals(account)?;
        if known
            .iter()
            .filter(|row| row.store == target && row.context == batch.context)
            .flat_map(|row| row.proposals.as_slice())
            .any(|value| {
                value.decode().is_ok_and(|batch| {
                    batch.device == self.enrollment_signer.device_id()
                        && batch.generation == self.enrollment_signer.generation()
                })
            })
        {
            return Ok(changed);
        }
        let response = self
            .enrollment_signer
            .respond(
                &batch,
                authority
                    .manifest()
                    .map_err(|_| MailboxError::PendingAuthority)?,
            )
            .map_err(MailboxError::from)?;
        let own_changed = core
            .app
            .store
            .mailbox()
            .record_enrollment_proposal(account, response.clone())?;
        if own_changed && self.proposals.len() < 96 {
            self.proposals.push(response);
        }
        Ok(changed || own_changed)
    }
}

fn record(
    core: &OwnedDocumentSyncSession,
    batch: SlotProposalBatch,
) -> Result<bool, DocumentSyncSessionError> {
    match core
        .app
        .store
        .mailbox()
        .record_enrollment_proposal(core.context.account_id(), batch)
    {
        Ok(changed) => Ok(changed),
        Err(
            MailboxError::PendingAuthority
            | MailboxError::StateChanged
            | MailboxError::Conflict
            | MailboxError::Unsupported(_),
        )
        | Err(MailboxError::Canonical(CanonicalWireError::Unknown(_))) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
