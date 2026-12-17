//! Words-only recovery uses complete paged records and one gathered governance union.
use super::authority::{AuthorityError, reader::RecordReader};
use hub_core::sibling_locator::SiblingLocatorRecoveryHead;
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    ids::AccountId,
    mailbox::{
        ids::StoreId,
        record_stream::read_recovery_stream,
        records::{RecordKind, RecoveryMetadata, RecoveryStart},
    },
    manifest::DeviceManifest,
    wire::Ed25519PublicKey,
};
use hub_crypto::{
    AccountMnemonic,
    mailbox::{open_recovery_page, verify_record_head, verify_recovery_start, verify_roster},
};
use hub_viewbase::ValidatedMailboxAuthority;
mod download;
mod history_sources;
pub use history_sources::{RestoreHistorySources, SelectedRestoreHistory, select_restore_history};
pub(crate) mod current;
mod publish;
mod selection;
pub use download::{
    RecoveryDownload, RecoveryDownloadError, RecoveryDownloadTurn, download_recovery,
};
pub use selection::{RecoveryHistoryBinding, prepare_recovery_history};
#[cfg(test)]
mod tests;
pub use publish::{PreparedRecoveryPublication, RecoveryPublication, prepare_recovery_publication};

/// A completely opened signed candidate; its publisher must still survive gathered authority.
pub struct RecoveryCandidate {
    account: AccountId,
    job: [u8; 16],
    start: RecoveryStart,
    authority: ValidatedMailboxAuthority,
    /// The source store, and the record's id and revision from its signed head (C4b).
    source: StoreId,
    record_id: [u8; 32],
    revision: u64,
}
impl RecoveryCandidate {
    /// The signed head opened with this candidate.
    pub(crate) fn recovery_head(&self) -> SiblingLocatorRecoveryHead {
        SiblingLocatorRecoveryHead {
            store: self.source,
            record_id: self.record_id,
            revision: self.revision,
        }
    }
    /// Tests the publisher against all verified evidence available to this restore.
    pub(crate) fn publisher_current_in(
        &self,
        gathered: &ValidatedMailboxAuthority,
    ) -> Result<bool, RestoreError> {
        selection::current_publisher(self, gathered)
    }
    /// Complete accepted governance contributed by this source, including retained revocations.
    pub fn authority(&self) -> &ValidatedMailboxAuthority {
        &self.authority
    }
    /// Exact encrypted staging identity; raw pages remain available on every failure.
    pub const fn job(&self) -> [u8; 16] {
        self.job
    }
    /// RT-12: the newest backup version the record's metadata names, when it names one.
    pub(crate) fn newest_backup(&self) -> Option<hub_core::account_backup::AccountBackupVersion> {
        decode_canonical_body::<RecoveryMetadata>(self.start.metadata.as_slice())
            .ok()?
            .ext
            .newest_backup
    }
}
/// Recovery cannot claim freshness or silently activate a noncurrent publisher.
#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    /// Record framing, crypto, canonical, repository or complete governance verification failed.
    #[error(transparent)]
    Record(#[from] AuthorityError),
    /// Gathered sources revoke or fail to establish a publisher; fresh random MRS/root reconciliation is required.
    #[error("recovery requires root reconciliation and fresh secret material")]
    ResetRequired,
    /// The caller supplied no complete source or exceeded the finite gathered-source allowance.
    #[error("recovery source set is incomplete or exceeds its bound")]
    Sources,
}

impl RestoreError {
    /// A control route can still become usable after fetching pins or retrying local storage.
    pub(crate) fn control_pending(&self) -> bool {
        matches!(
            self,
            Self::Record(AuthorityError::Repository(
                hub_store::mailbox::MailboxError::PendingAuthority
                    | hub_store::mailbox::MailboxError::NotFound
                    | hub_store::mailbox::MailboxError::StateChanged
                    | hub_store::mailbox::MailboxError::Store(_)
            ))
        )
    }
}

/// An exact independent history can activate while its optional control remains pending.
pub(crate) fn recovery_control_or_friend(
    prepared: Result<PreparedRecovery, RestoreError>,
    independent_history: bool,
) -> Result<Option<PreparedRecovery>, RestoreError> {
    match prepared {
        Ok(control) => Ok(Some(control)),
        Err(error) if independent_history && error.control_pending() => Ok(None),
        Err(error) => Err(error),
    }
}
/// The Space directory `start`'s metadata carries, when it carries a readable one.
fn record_spaces(
    start: &RecoveryStart,
) -> Option<hub_core::space_recovery::SpaceRecoveryDirectory> {
    decode_canonical_body::<RecoveryMetadata>(start.metadata.as_slice())
        .ok()?
        .ext
        .spaces?
        .decode()
        .map_err(|error| {
            tracing::info!(%error, "restore: a recovery record's Spaces were unreadable");
        })
        .ok()
}

/// A recovery record that does not bind, with its reason at INFO.
fn binding(reason: &'static str) -> AuthorityError {
    tracing::info!(reason, "restore: a mailbox recovery record was refused");
    AuthorityError::Binding
}

/// Opens one complete staged recovery with only one decrypted page buffered at a time.
/// This contributes evidence; it does not install account/device/contact permissions.
pub fn read_recovery_staged(
    store: &hub_store::Store,
    account: AccountId,
    job: [u8; 16],
    words: &AccountMnemonic,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<RecoveryCandidate, AuthorityError> {
    if words.derive_root_signing_key()?.account_id() != account {
        return Err(AuthorityError::Binding);
    }
    let source = store
        .mailbox()
        .record_progress(account, job)?
        .ok_or(AuthorityError::Binding)?
        .row()
        .store;
    let root = words.derive_mailbox_root(source)?;
    read_recovery_staged_with_root(store, account, job, &root, pins)
}

/// Opens a complete staged recovery with the per-store secrets derived inside an
/// unlocked root vault. Backup words need not be exported, copied or reparsed.
/// Publisher membership is still checked against all gathered sources before install.
pub fn read_recovery_staged_with_root(
    store: &hub_store::Store,
    account: AccountId,
    job: [u8; 16],
    root: &hub_crypto::mailbox::MailboxRootSecrets,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<RecoveryCandidate, AuthorityError> {
    let progress = store
        .mailbox()
        .record_progress(account, job)?
        .ok_or(AuthorityError::Binding)?;
    let row = progress.row();
    let head = row.head.decode()?;
    if !progress.complete() || row.peer != account || head.kind != RecordKind::RECOVERY {
        return Err(binding("incomplete or foreign recovery record"));
    }
    let source = row.store;
    let mut reader = RecordReader::new(
        head.clone(),
        |index| Ok(store.mailbox().staged_record_page(account, job, index)?),
        |index, page| {
            Ok(open_recovery_page(
                root.recovery_encryption(),
                source,
                &head,
                index,
                page,
            )?)
        },
    );
    let result = (|| {
        let mut operations = Vec::new();
        let start = read_recovery_stream(&mut reader, |page| {
            for operation in page.decode()?.operations.as_slice() {
                operations.push(operation.decode()?);
            }
            Ok::<_, CanonicalWireError>(())
        })?;
        verify_recovery_start(account, source, &head, &start)?;
        let metadata = decode_canonical_body::<RecoveryMetadata>(start.metadata.as_slice())?;
        let manifest = decode_canonical_body::<DeviceManifest>(metadata.manifest.as_slice())?;
        let authority =
            ValidatedMailboxAuthority::validate(account, operations)?.with_manifest(manifest)?;
        if metadata.governance_heads.as_slice()
            != authority
                .governance_heads()
                .iter()
                .map(|id| id.into_bytes())
                .collect::<Vec<_>>()
                .as_slice()
        {
            return Err(binding(
                "governance heads differ from the record's authority",
            ));
        }
        let mailbox = metadata.mailbox.decode()?;
        if mailbox.account != account {
            return Err(binding("mailbox of another account"));
        }
        let roster = mailbox
            .rosters
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|roster| roster.store_id == source)
            .ok_or_else(|| binding("no roster for the source"))?;
        verify_roster(
            &roster,
            pins(source).ok_or_else(|| binding("no pin for the source"))?,
            source,
            root.allocation(),
        )?;
        if roster.recovery_encryption_key != root.recovery_encryption().public_key().into_bytes()
            || roster.recovery_key != root.recovery_signing().public_key().into_bytes()
        {
            return Err(binding("roster recovery keys differ"));
        }
        let slot = roster
            .slots
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|slot| slot.slot == head.publisher_slot && !slot.pending)
            .ok_or_else(|| binding("publisher slot missing or pending"))?;
        verify_record_head(
            Ed25519PublicKey::from_bytes(slot.slot_key),
            source,
            root.allocation(),
            &head,
        )?;
        Ok(RecoveryCandidate {
            account,
            job,
            start,
            authority,
            source,
            record_id: head.record_id,
            revision: head.revision,
        })
    })();
    let result = reader.finish(result);
    if result.as_ref().is_err_and(AuthorityError::is_unknown) {
        store.mailbox().retain_record_unknown(account, job)?;
    }
    result
}
/// Prepared current account restore, after every gathered source has contributed accepted authority.
pub struct PreparedRecovery {
    repository: hub_store::mailbox::restore::PreparedRecoveryInstall,
    spaces: Vec<hub_core::space_recovery::SpaceRecoveryDirectory>,
}
impl PreparedRecovery {
    /// Rank 35: the Space directories the selected records carry: only those of current
    /// publishers, the records this install takes its state from. A directory this build
    /// cannot read never fails the record.
    pub(crate) fn spaces(&self) -> &[hub_core::space_recovery::SpaceRecoveryDirectory] {
        &self.spaces
    }
    /// Atomically installs checked owner components, authority and exact contact/ticket evidence.
    /// Existing root authorization/activation remains the account restore owner's next step.
    pub fn commit(self, store: &hub_store::Store) -> Result<(), RestoreError> {
        store
            .mailbox()
            .install_recovery(self.repository)
            .map_err(AuthorityError::from)?;
        Ok(())
    }
}
/// Combines all reached stores and authenticated backup/sibling sources before trusting any publisher.
/// An unreachable source remains an explicit restore uncertainty in the existing restore UI.
pub fn prepare_recovery(
    store: &hub_store::Store,
    account: AccountId,
    candidates: Vec<RecoveryCandidate>,
    gathered: &[ValidatedMailboxAuthority],
    devices_declared_lost: bool,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<PreparedRecovery, RestoreError> {
    let authority =
        selection::gather_authority(store, account, &candidates, gathered, devices_declared_lost)?;
    prepare_recovery_with_authority(store, account, candidates, authority, pins)
}

/// Prepares control and Space evidence using the authority already selected by the gatherer.
pub(crate) fn prepare_recovery_with_authority(
    store: &hub_store::Store,
    account: AccountId,
    candidates: Vec<RecoveryCandidate>,
    authority: ValidatedMailboxAuthority,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<PreparedRecovery, RestoreError> {
    let mut sources = Vec::new();
    let mut spaces = Vec::new();
    for candidate in candidates {
        if selection::current_publisher(&candidate, &authority)? {
            spaces.extend(record_spaces(&candidate.start));
            sources.push((candidate.job, candidate.start));
        }
    }
    Ok(PreparedRecovery {
        spaces,
        repository: store
            .mailbox()
            .prepare_recovery_install(account, sources, authority, pins)
            .map_err(AuthorityError::from)?,
    })
}
