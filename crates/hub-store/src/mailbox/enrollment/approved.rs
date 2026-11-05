//! Retained signed slot coverage is independent of pending enrollment work.
use super::*;

impl MailboxRepository<'_> {
    /// Verified enrolled device-to-slot proofs retained for exact sibling wake targeting.
    pub fn approved_slot_proposals(
        &self,
        account: AccountId,
    ) -> MailboxResult<Vec<ClientEnrollmentProposals>> {
        let read = self.store.database().begin_read()?;
        rows(&read, &prefix(b"approved-slots/", account))
    }

    /// Sync uses one context per store, including approved coverage of that same context.
    pub fn sync_slot_proposals(
        &self,
        account: AccountId,
    ) -> MailboxResult<Vec<ClientEnrollmentProposals>> {
        let mut rows = self.enrollment_proposals(account)?;
        let authority = self
            .load_control_authority(account, account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        let devices = manifest.id_body.active_devices.as_slice();
        for mut approved in self.approved_slot_proposals(account)? {
            if self
                .store_control(account, approved.store)?
                .is_some_and(|control| {
                    control.roster.decode().map_or(true, |roster| {
                        roster.ext.closed == Some(true) || roster.ext.provisional == Some(true)
                    })
                })
            {
                continue;
            }
            let pending = rows.iter().find(|row| row.store == approved.store);
            if pending.is_some_and(|row| row.context != approved.context)
                || (pending.is_none() && rows.len() == MAX_TARGETS)
            {
                continue;
            }
            let mut current = std::collections::BTreeMap::new();
            for exact in approved
                .proposals
                .as_slice()
                .iter()
                .chain(pending.into_iter().flat_map(|row| row.proposals.as_slice()))
            {
                let batch = exact.decode()?;
                if devices.iter().any(|device| {
                    device.device_id == batch.device && device.device_generation == batch.generation
                }) {
                    current.insert(batch.device, exact.clone());
                }
            }
            let proposals = BoundedVec::new(current.into_values().collect())
                .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
            if let Some(row) = rows.iter_mut().find(|row| row.store == approved.store) {
                row.proposals = proposals;
            } else {
                approved.proposals = proposals;
                rows.push(approved);
            }
        }
        Ok(rows)
    }
}
