//! Usable pins come from confirmed pages; the complete source list keeps its replication work.
use super::*;
use hub_core::{ids::ManifestId, mailbox::authority::AuthorityLocator};

impl MailboxRepository<'_> {
    /// Pins only confirmed current-authority sources without changing root-bound discovery access.
    pub fn confirmed_authority_locator(
        &self,
        account: AccountId,
        manifest: ManifestId,
    ) -> MailboxResult<AuthorityLocator> {
        let identity = self
            .store
            .local_identity()?
            .filter(|id| id.account_id() == account)
            .ok_or(MailboxError::StateChanged)?;
        let image = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let locator = image.row().own_authority.decode()?;
        let mut confirmed = Vec::new();
        for exact in locator.routes.as_slice() {
            let route = exact.decode()?;
            let service = route.store.decode()?.store_id;
            let job = publication_job(
                account,
                identity.device_id(),
                identity.device_generation(),
                service,
                RecordKind::ACCOUNT_AUTHORITY,
            );
            let publication =
                if locator.manifest_id == manifest.into_bytes() && !locator.is_latest() {
                    self.publication_for_record(account, job, route.record_id)?
                } else {
                    self.current_publication(account, job)?
                };
            if let Some(publication) = publication
                && publication.published()
                && publication.row.owner.decode()?.manifest_id == manifest.into_bytes()
                && publication.seal_key() == Some(locator.seal_key)
                && self.publication_source_current(&publication)?
            {
                confirmed.push(publication);
            }
        }
        let hash = confirmed
            .iter()
            .map(|p| p.head().decode().map(|h| h.plaintext_hash))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .min()
            .ok_or(MailboxError::PendingAuthority)?;
        let selected = confirmed
            .iter()
            .filter(|p| p.head().decode().is_ok_and(|h| h.plaintext_hash == hash))
            .collect::<Vec<_>>();
        self.bind_authority_publications(account, &selected, false)
    }
}
