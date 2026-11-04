//! Device-held synchronized mailbox secrets issue exact contact capabilities without account root secrets.
use super::*;
use hub_core::mailbox::{
    grants::{Grant, GrantKind, GrantState},
    ids::StoreId,
    ticket::StoreTicket,
};
use hub_crypto::mailbox::MailboxSecret;
impl MailboxRepository<'_> {
    /// Derives one exact capability only from an active converged ledger decision and signed current roster.
    /// The matching private receive association is retained before returning the capability.
    pub fn owned_contact_ticket(
        &self,
        account: AccountId,
        peer: AccountId,
        store: StoreId,
    ) -> MailboxResult<StoreTicket> {
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let control = self
            .store_control(account, store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = control.roster.decode()?;
        if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
            return Err(MailboxError::PendingAuthority);
        }
        if roster.epoch != current.row().epoch {
            return Err(MailboxError::PendingAuthority);
        }
        let secret = MailboxSecret::from_bytes(current.row().mrs.into());
        let id = secret.grant_id(store, roster.allocation, peer)?;
        let decision = self
            .own_grant_decision(account, store, GrantKind::WRITE, id)?
            .ok_or(MailboxError::PendingAuthority)?;
        let update = decision.decode()?;
        if update.kind != GrantKind::WRITE || update.id != id {
            return Err(MailboxError::Integrity("owned ticket grant identity"));
        }
        let grant = decode_canonical_body::<Grant>(update.payload.as_slice())?;
        let write = secret.grant_write_key(store, peer, grant.revision)?;
        if grant.id != id
            || grant.state != GrantState::ACTIVE
            || grant.write_key != write.public_key().into_bytes()
            || update.ext.allocation_tag != Some(*secret.grant_tag(store, peer)?)
        {
            return Err(MailboxError::PendingAuthority);
        }
        if self.store.database_generation() != current.database_generation() {
            return Err(MailboxError::StateChanged);
        }
        self.bind_owned_grant(account, peer, store, decision)?;
        let latest = self
            .current_control_image(account)?
            .ok_or(MailboxError::StateChanged)?;
        if latest.fingerprint() != current.fingerprint()
            || latest.database_generation() != current.database_generation()
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(StoreTicket {
            store_id: store,
            grant_id: id,
            grant_revision: grant.revision,
            write_seed: *write.export_seed(),
            outer_key: secret
                .outer_key(store, current.row().epoch)?
                .public_key()
                .into_bytes(),
            epoch: current.row().epoch,
            copy_key: *secret.copy_key(store, peer)?,
            retention_seconds: u32::from(roster.plan.decode()?.retention_days)
                .checked_mul(86400)
                .ok_or(MailboxError::Integrity("ticket retention"))?,
            ext: Default::default(),
        })
    }
}
