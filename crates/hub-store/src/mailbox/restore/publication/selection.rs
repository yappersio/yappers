//! Frozen authority heads select immutable locator identities without changing
//! root-signed read access. Only confirmed published or adopted records can be selected.
use super::*;
use crate::mailbox::control;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{authority::AuthorityLocator, storage_types::client_control::ClientControlRow},
};
use std::collections::BTreeMap;

impl MailboxRepository<'_> {
    /// Selects a confirmed snapshot; only a fully replicated selection replaces root-bound discovery.
    /// Keys, services, introductions and read grants remain byte-exact. Every
    /// candidate must still have its original current-local ownership and fully
    /// committed pages. Existing handles remain usable because authority ownership
    /// deliberately excludes locator record identities and publication bookkeeping.
    /// No remote-ready or visible delivery state is changed by this transaction.
    pub fn select_authority_publications(
        &self,
        account: AccountId,
        publications: &[&DurablePublication],
    ) -> MailboxResult<AuthorityLocator> {
        self.bind_authority_publications(account, publications, true)
    }

    pub(super) fn bind_authority_publications(
        &self,
        account: AccountId,
        publications: &[&DurablePublication],
        install: bool,
    ) -> MailboxResult<AuthorityLocator> {
        if publications.is_empty() || publications.len() > 2 {
            return Err(MailboxError::InvalidInput(
                "authority publication selection count",
            ));
        }
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let tx = crate::durable_write(&database)?;
        let mut selected = BTreeMap::new();
        let mut binding = None;
        let mut seal_key = None;
        for publication in publications {
            if publication.generation != database.generation() || publication.row.account != account
            {
                return Err(MailboxError::StateChanged);
            }
            let row =
                load_write(&tx, account, publication.row.job)?.ok_or(MailboxError::NotFound)?;
            same(&row, &publication.row)?;
            if !matches!(
                row.state,
                ClientPublicationState::PUBLISHED | ClientPublicationState::ADOPTED
            ) {
                return Err(MailboxError::PendingAuthority);
            }
            let head = row.head.decode()?;
            if head.kind != RecordKind::ACCOUNT_AUTHORITY || row.recovery_seed.is_some() {
                return Err(MailboxError::InvalidInput(
                    "authority publication selection family",
                ));
            }
            let owner = row.owner.decode()?;
            owner::check_write(
                self.store,
                &tx,
                &owner,
                RecordKind::ACCOUNT_AUTHORITY,
                false,
            )?;
            let staged = load_job_write(&tx, account, row.job)?.ok_or(MailboxError::NotFound)?;
            require_complete(&row, &staged)?;
            let revision = row
                .ext
                .snapshot_revision
                .ok_or(MailboxError::PendingAuthority)?;
            let key = row.ext.seal_key.ok_or(MailboxError::PendingAuthority)?;
            if seal_key.is_some_and(|old| old != key) {
                return Err(MailboxError::ImmutableConflict);
            }
            seal_key = Some(key);
            let current = (owner.manifest_id, revision, head.plaintext_hash);
            if binding.is_some_and(|old| old != current)
                || selected.insert(row.store, head.record_id).is_some()
            {
                return Err(MailboxError::ImmutableConflict);
            }
            binding = Some(current);
        }
        let key = control::owner_key(account);
        let previous = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|value| decode_canonical_body::<ClientControlRow>(value.value()))
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        let mut locator = previous.own_authority.decode()?;
        if previous.account != account || selected.len() > locator.routes.len() {
            return Err(MailboxError::StateChanged);
        }
        if seal_key != Some(locator.seal_key) {
            return Err(MailboxError::StateChanged);
        }
        let complete = selected.len() == locator.routes.len();
        let access = control::authority_access_hash(&locator)?;
        let mut routes = Vec::new();
        for exact in locator.routes.as_slice() {
            let mut route = exact.decode()?;
            let service = route.store.decode()?.store_id;
            if let Some(record) = selected.remove(&service) {
                route.record_id = record;
                routes.push(CanonicalBytes::from_value(&route)?);
            }
        }
        locator.routes = BoundedVec::new(routes)
            .map_err(|_| MailboxError::InvalidInput("authority source count"))?;
        if !selected.is_empty() || (complete && control::authority_access_hash(&locator)? != access)
        {
            return Err(MailboxError::StateChanged);
        }
        let (manifest, revision, hash) = binding.ok_or(MailboxError::PendingAuthority)?;
        locator.manifest_id = manifest;
        locator.revision = revision;
        locator.plaintext_hash = hash;
        let exact = CanonicalBytes::from_value(&locator)?;
        if install && complete && exact != previous.own_authority {
            let mut row = previous;
            row.own_authority = exact;
            row.publisher_revision = row
                .publisher_revision
                .checked_add(1)
                .ok_or(MailboxError::Integrity("authority selection revision"))?;
            control::persistence::put(
                &tx,
                schema::MAILBOX_CONTROL,
                &key,
                &encode_canonical_body(&row)?,
            )?;
            control::revision::bump(&tx, account)?;
        }
        if install && complete {
            tx.commit()?;
        }
        Ok(locator)
    }
}
