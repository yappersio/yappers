//! Kind 6 cursors share the account session's existing progress row through named extensions.
use super::*;
impl MailboxRepository<'_> {
    /// Alternates proposal/state priority across bounded authenticated account sessions.
    pub fn prefer_enrollment_turn(
        &self,
        account: AccountId,
        peer: DeviceId,
    ) -> MailboxResult<bool> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = progress(&tx, account, peer)?;
        let prefer = row.ext.prefer_slot_proposals.unwrap_or(false);
        row.ext.prefer_slot_proposals = Some(!prefer);
        put(
            &tx,
            &progress_key(account, peer),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(prefer)
    }
    /// A lost proof is retransmitted on the next lap; at most 3 stores times 32 devices are named.
    pub fn next_sync_proposal(
        &self,
        account: AccountId,
        peer: DeviceId,
        count: u32,
    ) -> MailboxResult<u32> {
        if count == 0 || count > 96 {
            return Err(MailboxError::InvalidInput("proposal cursor count"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = progress(&tx, account, peer)?;
        let index = row.ext.next_slot_proposal.unwrap_or(0) % count;
        row.ext.next_slot_proposal = Some((index + 1) % count);
        put(
            &tx,
            &progress_key(account, peer),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(index)
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn proposal_priority_and_cursors_survive_restart_and_are_peer_scoped() {
        let directory = tempfile::tempdir().unwrap();
        let account = AccountId::from_bytes([1; 32]);
        let peer = DeviceId::from_bytes([2; 32]);
        let store = crate::Store::open(Some(directory.path())).unwrap();
        assert!(
            !store
                .mailbox()
                .prefer_enrollment_turn(account, peer)
                .unwrap()
        );
        assert_eq!(
            store
                .mailbox()
                .next_sync_proposal(account, peer, 3)
                .unwrap(),
            0
        );
        drop(store);
        let store = crate::Store::open(Some(directory.path())).unwrap();
        assert!(
            store
                .mailbox()
                .prefer_enrollment_turn(account, peer)
                .unwrap()
        );
        assert_eq!(
            store
                .mailbox()
                .next_sync_proposal(account, peer, 3)
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .mailbox()
                .next_sync_proposal(account, DeviceId::from_bytes([3; 32]), 3)
                .unwrap(),
            0
        );
    }
}
