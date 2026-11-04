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

    /// Sync uses at most one context per store, preferring any new attended enrollment.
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
            if rows.len() < MAX_TARGETS && !rows.iter().any(|row| row.store == approved.store) {
                let mut current = Vec::new();
                for exact in approved.proposals.into_inner() {
                    let batch = exact.decode()?;
                    if manifest
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .any(|device| {
                            device.device_id == batch.device
                                && device.device_generation == batch.generation
                        })
                    {
                        current.push(exact);
                    }
                }
                approved.proposals = BoundedVec::new(current)
                    .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
                rows.push(approved);
            }
        }
        Ok(rows)
    }
}
