//! Only durable activation evidence makes current discovery shareable.
use super::*;

impl MailboxRepository<'_> {
    /// Discovery is shareable only after matching authority and request policy activated together.
    pub fn discovery_publication_confirmed(&self, account: AccountId) -> MailboxResult<bool> {
        let Some(authority) = self.load_control_authority(account, account)? else {
            return Ok(false);
        };
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?
            .manifest_id;
        let locator = match self.confirmed_authority_locator(account, manifest) {
            Ok(locator) => locator,
            Err(MailboxError::PendingAuthority | MailboxError::StateChanged) => return Ok(false),
            Err(error) => return Err(error),
        };
        let identity = self
            .store
            .local_identity()?
            .ok_or(MailboxError::StateChanged)?;
        let image = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        if !image.row().discovery_ready
            || image.row().own_authority.decode()?.seal_key != locator.seal_key
        {
            return Ok(false);
        }
        for exact in locator.routes.as_slice() {
            let service = exact.decode()?.store.decode()?.store_id;
            let job = publication_job(
                account,
                identity.device_id(),
                identity.device_generation(),
                service,
                RecordKind::REQUEST_POLICY,
            );
            let Some(policy) = self.current_publication(account, job)? else {
                continue;
            };
            if !policy.published()
                || !self
                    .store_control(account, service)?
                    .is_some_and(|row| row.ready)
            {
                continue;
            }
            let bytes = self.staged_record_page(account, policy.job(), 0)?;
            if policy.head().decode()?.plaintext_hash != *blake3::hash(&bytes).as_bytes() {
                return Err(MailboxError::Integrity("confirmed policy page"));
            }
            let policy: hub_core::mailbox::records::RequestPolicy = decode_canonical_body(&bytes)?;
            if policy.bootstrap == image.row().root_bootstrap
                && policy.enabled == hub_core::mailbox::records::RecoveryEnabled::ENABLED
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
