//! Candidate resolution metadata is separate from immutable signed bytes.
use super::*;
use hub_core::{ids::DeviceId, mailbox::storage_types::client_restore::ClientPublicationReference};

impl DurablePublication {
    /// Original key for reopening the immutable local authority pages after access renewal.
    pub fn seal_key(&self) -> Option<[u8; 32]> {
        self.row.ext.seal_key
    }

    /// Logical revision recorded after complete authority validation.
    pub fn snapshot_revision(&self) -> Option<u64> {
        self.row.ext.snapshot_revision
    }
    /// A selector proved this candidate could not activate.
    pub fn dead(&self) -> bool {
        self.row.state == ClientPublicationState::DEAD
    }
}
impl MailboxRepository<'_> {
    /// Whether selection can still bind this confirmation to the complete current local source.
    pub fn publication_source_current(
        &self,
        publication: &DurablePublication,
    ) -> MailboxResult<bool> {
        let database = self.store.database();
        let read = database.begin_read()?;
        match owner::check_read(
            self.store,
            &read,
            &publication.row.owner.decode()?,
            publication.head().decode()?.kind,
            false,
        ) {
            Ok(()) => Ok(true),
            Err(MailboxError::StateChanged | MailboxError::PendingAuthority) => Ok(false),
            Err(error) => Err(error),
        }
    }
    /// Reopens the single indexed candidate without walking retained history.
    pub fn current_publication(
        &self,
        account: AccountId,
        anchor: [u8; 16],
    ) -> MailboxResult<Option<DurablePublication>> {
        self.indexed_publication(account, &reference_key(account, anchor, None))
    }
    /// Resolves a locator while a newer candidate remains unconfirmed.
    pub fn publication_for_record(
        &self,
        account: AccountId,
        anchor: [u8; 16],
        record: [u8; 32],
    ) -> MailboxResult<Option<DurablePublication>> {
        self.indexed_publication(account, &reference_key(account, anchor, Some(record)))
    }
    fn indexed_publication(
        &self,
        account: AccountId,
        key: &[u8],
    ) -> MailboxResult<Option<DurablePublication>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let reference = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(key)?
            .map(|value| decode_canonical_body::<ClientPublicationReference>(value.value()))
            .transpose()?;
        reference
            .map(|reference| self.durable_publication(account, reference.job))
            .transpose()
            .map(Option::flatten)
    }
    /// Binds the complete validated plaintext's logical revision to its frozen head hash.
    pub fn record_authority_snapshot(
        &self,
        publication: &DurablePublication,
        revision: u64,
        seal_key: [u8; 32],
    ) -> MailboxResult<DurablePublication> {
        self.update_resolution(publication, |row| {
            if row.head.decode()?.kind != RecordKind::ACCOUNT_AUTHORITY
                || row.ext.snapshot_revision.is_some_and(|old| old != revision)
            {
                return Err(MailboxError::ImmutableConflict);
            }
            if row.ext.seal_key.is_some_and(|old| old != seal_key) {
                return Err(MailboxError::ImmutableConflict);
            }
            row.ext.snapshot_revision = Some(revision);
            row.ext.seal_key = Some(seal_key);
            Ok(())
        })?;
        self.durable_publication(publication.account(), publication.job())?
            .ok_or(MailboxError::StateChanged)
    }
    /// Retains a fully validated sibling record as a confirmed read-only publication.
    pub fn persist_authority_candidate(
        &self,
        input: PublicationInput<'_>,
        authority: &hub_viewbase::ValidatedMailboxAuthority,
        revision: u64,
        adopted: bool,
        predecessor: Option<&DurablePublication>,
        seal_key: [u8; 32],
    ) -> MailboxResult<DurablePublication> {
        if revision
            != u64::from(
                authority
                    .manifest()
                    .map_err(|_| MailboxError::PendingAuthority)?
                    .id_body
                    .generation,
            )
            || input.ownership.kind != RecordKind::ACCOUNT_AUTHORITY
            || authority.fingerprint() != input.ownership.row.authority
            || authority
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?
                .manifest_id
                .into_bytes()
                != input.ownership.manifest_id()
        {
            return Err(MailboxError::StateChanged);
        }
        self.persist_publication_inner(input, adopted, Some(revision), predecessor, Some(seal_key))
    }
    /// Marks only conclusively absent candidates dead; confirmed records remain retained.
    pub fn mark_candidate_dead(&self, publication: &DurablePublication) -> MailboxResult<()> {
        self.update_resolution(publication, |row| {
            if !matches!(
                row.state,
                ClientPublicationState::PUBLISHED | ClientPublicationState::ADOPTED
            ) {
                row.state = ClientPublicationState::DEAD;
            }
            Ok(())
        })
    }
    fn update_resolution(
        &self,
        publication: &DurablePublication,
        update: impl FnOnce(&mut ClientPublicationRow) -> MailboxResult<()>,
    ) -> MailboxResult<()> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        if database.generation() != publication.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let mut row = load_write(&tx, publication.account(), publication.job())?
            .ok_or(MailboxError::NotFound)?;
        same(&row, &publication.row)?;
        owner::check_write(
            self.store,
            &tx,
            &row.owner.decode()?,
            row.head.decode()?.kind,
            true,
        )?;
        update(&mut row)?;
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &key(row.account, row.job),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(())
    }
}
/// Stable per-device/store anchor; replacements are retained beside their predecessors.
pub fn publication_job(
    account: AccountId,
    device: DeviceId,
    generation: u32,
    store: StoreId,
    kind: RecordKind,
) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("hub.mailbox.local-publication-job.v1");
    hash.update(account.as_bytes());
    hash.update(device.as_bytes());
    hash.update(&generation.to_be_bytes());
    hash.update(store.as_bytes());
    hash.update(&kind.code().to_be_bytes());
    let mut job = [0; 16];
    for (out, byte) in job.iter_mut().zip(hash.finalize().as_bytes()) {
        *out = *byte;
    }
    job
}

pub(super) fn reference_key(
    account: AccountId,
    anchor: [u8; 16],
    record: Option<[u8; 32]>,
) -> Vec<u8> {
    let mut key = [
        b"publish-reference/".as_slice(),
        account.as_bytes(),
        &anchor,
    ]
    .concat();
    if let Some(record) = &record {
        key.extend_from_slice(record);
    }
    key
}
pub(super) fn index(
    tx: &redb::WriteTransaction,
    row: &ClientPublicationRow,
    predecessor: Option<&DurablePublication>,
) -> MailboxResult<()> {
    let owner = row.owner.decode()?;
    let anchor = publication_job(
        row.account,
        owner.device,
        owner.generation,
        row.store,
        row.head.decode()?.kind,
    );
    let key = reference_key(row.account, anchor, None);
    let existing = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(key.as_slice())?
        .map(|value| decode_canonical_body::<ClientPublicationReference>(value.value()))
        .transpose()?;
    if let Some(previous) = predecessor
        && existing
            .as_ref()
            .is_none_or(|reference| reference.job != previous.job() && reference.job != row.job)
    {
        return Err(MailboxError::StateChanged);
    }
    let record_key = reference_key(row.account, anchor, Some(row.head.decode()?.record_id));
    let record = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(record_key.as_slice())?
        .map(|value| decode_canonical_body::<ClientPublicationReference>(value.value()))
        .transpose()?;
    if let Some(record) = &record {
        let old = load_write(tx, row.account, record.job)?.ok_or(MailboxError::StateChanged)?;
        if old.head != row.head {
            return Err(MailboxError::ImmutableConflict);
        }
    }
    if predecessor.is_none()
        && existing
            .as_ref()
            .is_some_and(|reference| reference.job != row.job)
    {
        return Err(MailboxError::StateChanged);
    }
    if predecessor.is_some()
        || existing
            .as_ref()
            .is_none_or(|reference| reference.job == row.job)
    {
        put_reference(tx, &key, existing, row.job)?;
    }
    if let Some(previous) = predecessor {
        retention::queue(tx, row.account, anchor, previous.job())?;
    }
    put_reference(tx, &record_key, record, row.job)
}
fn put_reference(
    tx: &redb::WriteTransaction,
    key: &[u8],
    previous: Option<ClientPublicationReference>,
    job: [u8; 16],
) -> MailboxResult<()> {
    let mut reference = previous.unwrap_or(ClientPublicationReference {
        job,
        ext: Default::default(),
    });
    reference.job = job;
    storage::put(
        tx,
        schema::MAILBOX_RESTORE_JOBS,
        key,
        &encode_canonical_body(&reference)?,
    )
}
