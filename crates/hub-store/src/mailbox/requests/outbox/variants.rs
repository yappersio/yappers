//! A root-authenticated newer request epoch keeps all old copy identities and original frozen plaintext.
use super::*;
impl MailboxRepository<'_> {
    /// Adds one explicitly verified higher recipient request epoch at the originally named stores.
    /// At most four variants per original store are retained; capacity failure never discards older evidence.
    pub fn refresh_request_epoch(
        &self,
        account: AccountId,
        id: [u8; 16],
        recipient: &FriendDiscovery,
        now: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<()> {
        let database = self.store.database();
        let generation = database.generation();
        let row = self
            .request_intent(account, id)?
            .ok_or(MailboxError::NotFound)?;
        if row.peer != recipient.account_id
            || row.phase != RequestIntentPhase::OPEN
            || now >= row.not_after
        {
            return Err(MailboxError::StateChanged);
        }
        let bootstrap = recipient.mailbox()?.bootstrap.decode()?;
        verify_bootstrap_access(
            recipient.account_id,
            &bootstrap,
            &recipient.mailbox()?.authority.decode()?,
            pins,
        )?;
        if bootstrap.epoch
            <= row
                .ext
                .bootstrap
                .as_ref()
                .ok_or(MailboxError::InvalidInput("direct-only request"))?
                .epoch
        {
            return Err(MailboxError::Stale);
        }
        let expected = *blake3::hash(&encode_canonical_body(&row)?).as_bytes();
        let request = row.request.decode()?;
        let mut destinations = row.destinations.as_slice().to_vec();
        let stores = destinations
            .iter()
            .map(|v| v.decode().map(|v| v.store))
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        for store in stores {
            if !bootstrap
                .entries
                .as_slice()
                .iter()
                .any(|v| v.decode().is_ok_and(|v| v.store_id == store))
            {
                return Err(MailboxError::PendingAuthority);
            }
            let variants = destinations
                .iter()
                .filter(|v| v.decode().is_ok_and(|v| v.store == store))
                .count();
            if variants >= 4 {
                return Err(MailboxError::Capacity(
                    super::super::super::MailboxPool::Control,
                ));
            }
            let destination = materialize(&request, &bootstrap, store, &row.seed, now)?;
            if destination.copy.decode()?.header.decode()?.not_after != row.not_after {
                return Err(MailboxError::ImmutableConflict);
            }
            destinations.push(CanonicalBytes::from_value(&destination)?);
        }
        let mut updated = row;
        updated.ext.bootstrap = Some(bootstrap);
        updated.destinations = BoundedVec::new(destinations)
            .map_err(|_| MailboxError::Capacity(super::super::super::MailboxPool::Control))?;
        let current = self.store.database();
        if current.generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&current)?;
        let old = load_write(&tx, account, id)?.ok_or(MailboxError::StateChanged)?;
        if *blake3::hash(&encode_canonical_body(&old)?).as_bytes() != expected {
            return Err(MailboxError::StateChanged);
        }
        write(&tx, &updated)?;
        tx.commit()?;
        Ok(())
    }
}
