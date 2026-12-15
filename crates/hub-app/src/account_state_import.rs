//! P-ACCOUNT-BACKUP: adopting an encrypted account backup file into the open account.
//!
//! The file must verify as this account's root-signed backup and decrypt under the unlocked
//! root. Adoption only merges ORIGINAL signed records -- account-document operations and own
//! relationship records -- verified against recovered own authority and root-verified peer
//! evidence, through the same idempotent paths sibling sync uses. Newer local evidence therefore
//! always stands, and a backup never synthesizes a device authorization, a contact acceptance or a
//! Space membership. Records without verifiable evidence here stay out and are counted, and
//! logged by reason. A device removed since it signed a record keeps that record: the removal's
//! committed cutoffs are rebuilt from the backup's own records (`freeze_openings`) when this
//! device never held them.
//!
//! A pending row in the Store journal keeps the exact file from before the first merge until
//! the caller has installed the preferences too, so a crash at any point resumes from the same
//! bytes. Preferences carry no signature: they apply only from a file no older than the newest
//! backup this device knows (comparable apps restore settings from the newest backup only).
mod freeze_openings;
mod friends;
mod history;
mod merge;

pub use history::{AccountBackupFile, AccountHistoryImport, read_account_backup_file};
pub use merge::{AccountBackupMergePreview, BackupMergeFriend};

use crate::{
    HubApp, StateInvalidationScope,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits},
};
use hub_core::{
    account_backup::{
        AccountBackupFormatError, AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES,
        decode_account_backup,
    },
    account_state_export::{
        ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportPreferences, ExportRelationship,
    },
    codec::{CanonicalWireError, decode_canonical_body},
    governance::SignedOp,
    ids::{AccountId, DocumentId, OperationId},
    wire::DocumentKind,
};
use hub_crypto::{RootVaultSession, account_backup::verify_account_backup};
use hub_store::{
    AccountBackupAdoptionError, BackupDecisionIntent, BackupDecisionMode,
    BackupSettingsDisposition, LocalIdentity, OwnAccountBackupSignedFloor,
    PendingAccountBackupAdoption, RestoreAttemptSource, ReviewedBackupDecision,
};
use hub_viewbase::{CompleteGovernance, DocumentCatalog, ManifestCatalog};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How a backup's signed version compares with the newest one this device knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountBackupVersionRelation {
    NoKnownFloor,
    Current,
    Newer,
    Older,
    /// Same version, different ciphertext: never adopted.
    Conflict,
}

/// What one adoption merged. Counts of the backup's own contents first, then what joined the
/// local evidence and what stayed out for want of verifiable evidence on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBackupAdoption {
    pub owner: AccountId,
    pub version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    pub relation: AccountBackupVersionRelation,
    pub contacts: usize,
    pub contacts_waiting: usize,
    pub contacts_failed: usize,
    pub omitted_records: u32,
    pub omitted_preferences: u32,
    pub omitted_metadata: u32,
    pub blocks: usize,
    pub spaces: usize,
    pub account_records_merged: usize,
    pub account_records_left: usize,
    pub lanes_merged: usize,
    pub lanes_left: usize,
    /// The backup's preferences, unless it is older than the newest known backup.
    pub preferences: Option<ExportPreferences>,
}

impl AccountBackupAdoption {
    /// Whether all reported evidence was covered. An incomplete install or merge needs its
    /// encrypted source retained for another attempt or repair.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.account_records_left == 0
            && self.lanes_left == 0
            && self.omitted_records == 0
            && self.omitted_preferences == 0
            && self.omitted_metadata == 0
            && self.contacts_failed == 0
            && self.contacts_waiting == 0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountBackupImportError {
    #[error("backup waiting for unlock")]
    WaitingForUnlock,
    #[error("no account is open on this device")]
    NoAccount,
    #[error("account backup owner does not match the local account")]
    OwnerMismatch,
    #[error("account backup exceeds the encoded blob limit")]
    TooLarge,
    #[error("account backup file changed during read")]
    Changed,
    #[error("account backup payload format is unsupported")]
    Unsupported,
    #[error("account backup payload is malformed")]
    Malformed,

    #[error("account backup conflicts with the known backup of the same version")]
    Conflict,
    #[error("account backup history could not be written on this device")]
    History,
    #[error(transparent)]
    Crypto(#[from] hub_crypto::account_backup::AccountBackupCryptoError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Version(#[from] hub_store::OwnAccountBackupVersionError),
    #[error(transparent)]
    Journal(#[from] hub_store::AccountBackupAdoptionError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Why the account records a sealing device left out of its copy are missing here: the copy
/// lacks them too, so leaving them out refuses nothing.
const OMITTED_BY_SEALER: &str = "account record: omitted by the device that sealed the backup";

fn map_backup_format_error(error: AccountBackupFormatError) -> AccountBackupImportError {
    match error {
        AccountBackupFormatError::NeedsNewerApp => AccountBackupImportError::Unsupported,
        AccountBackupFormatError::TooLarge => AccountBackupImportError::TooLarge,
        AccountBackupFormatError::Invalid => AccountBackupImportError::Malformed,
    }
}

fn map_backup_decision_error(error: AccountBackupAdoptionError) -> AccountBackupImportError {
    match error {
        AccountBackupAdoptionError::Changed => AccountBackupImportError::Changed,
        error => error.into(),
    }
}

impl HubApp {
    /// The adoption a crash or restart interrupted, if any; resume it with its blob.
    pub fn pending_account_backup_adoption(
        &self,
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupImportError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        Ok(self
            .store()
            .account_backup_adoptions()
            .pending(identity.account_id())?)
    }

    /// During a recovery-word restore, before any root is unlocked: keeps a backup file of the
    /// restoring account in the journal. Only its root signature is checked now; it is
    /// decrypted and adopted once the restore installed the account and the root unlocks.
    /// A file pick defaults to the newest valid locally available copy, just like friend
    /// offers. An older pick needs a separate explicit confirmation before it replaces that
    /// copy. Remember the highest verified version even if an older file is later selected:
    /// its settings must never automatically overwrite newer known settings.
    pub fn stage_account_backup_for_restore(
        &self,
        blob: &[u8],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupImportError> {
        let account = self.restoring_backup_owner(blob)?;
        self.observe_restore_backup_floor(account, blob)?;
        let review = self.review_account_backup_decision(
            blob,
            &[],
            file_decision_mode(),
            BackupDecisionIntent::Current,
            BackupSettingsDisposition::ApplyReviewed,
        )?;
        let journal = self.store().account_backup_adoptions();
        if review
            .newest_known()
            .is_some_and(|floor| floor > review.version())
        {
            return journal
                .pending(account)?
                .ok_or(AccountBackupImportError::Changed);
        }
        let held = journal.pending(account)?;
        if let Some(held) = held.filter(|held| held.begun() && held.blob() == blob) {
            return Ok(held);
        }
        self.select_account_backup_reviewed(&review, blob, &[])
    }

    /// Checks the exact file and captures its selection, attempt and floors for the caller
    /// to present. Reuse this decision when the person confirms the action.
    pub fn review_account_backup_decision(
        &self,
        blob: &[u8],
        history: &[Vec<u8>],
        mode: BackupDecisionMode,
        intent: BackupDecisionIntent,
        settings: BackupSettingsDisposition,
    ) -> Result<ReviewedBackupDecision, AccountBackupImportError> {
        let owner = self.restoring_backup_owner(blob)?;
        let verified = verify_account_backup(blob, owner)?;
        if verified.envelope().unsigned.metadata.payload_schema != ACCOUNT_STATE_EXPORT_SCHEMA {
            return Err(AccountBackupImportError::Unsupported);
        }
        self.check_account_backup_history(history)?;
        self.store()
            .account_backup_adoptions()
            .review_decision(owner, blob, history, mode, intent, settings)
            .map_err(map_backup_decision_error)
    }

    /// Saves a reviewed selection and its exact ordered history before recovery unlocks.
    pub fn select_account_backup_reviewed(
        &self,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupImportError> {
        self.store()
            .account_backup_adoptions()
            .select_reviewed(
                review,
                blob,
                history,
                hub_core::time::unix_now_ms_saturating(),
            )
            .map_err(map_backup_decision_error)
    }

    /// Admits and applies exactly the copy whose decision the caller reviewed.
    pub fn adopt_account_backup_reviewed(
        &self,
        root: &RootVaultSession,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        confirm_deferred: bool,
    ) -> Result<AccountBackupAdoption, AccountBackupImportError> {
        self.adopt_backup(
            root,
            blob,
            AdoptionMode::Reviewed {
                review,
                history,
                confirm_deferred,
            },
        )
        .map(|(adoption, _)| adoption)
    }

    /// Captures the older-file decision before the warning is shown.
    pub fn review_older_account_backup_for_restore(
        &self,
        blob: &[u8],
        history: &[Vec<u8>],
        expected_ciphertext_hash: [u8; 32],
    ) -> Result<ReviewedBackupDecision, AccountBackupImportError> {
        let account = self.restoring_backup_owner(blob)?;
        let journal = self.store().account_backup_adoptions();
        let held = journal
            .pending(account)?
            .filter(|held| held.ciphertext_hash == expected_ciphertext_hash && !held.begun())
            .ok_or(AccountBackupImportError::Changed)?;
        self.observe_restore_backup_floor(account, held.blob())?;
        let review = self.review_account_backup_decision(
            blob,
            history,
            file_decision_mode(),
            BackupDecisionIntent::ConfirmOlder,
            BackupSettingsDisposition::KeepLocal,
        )?;
        if review.version() >= held.backup_version
            || journal.pending(account)?.as_ref() != Some(&held)
        {
            return Err(AccountBackupImportError::Changed);
        }
        Ok(review)
    }

    /// A hash alone cannot identify the floors and attempt shown in an older-file warning.
    /// Callers capture a review before showing it and pass it to select_account_backup_reviewed.
    pub fn confirm_older_account_backup_for_restore(
        &self,
        _blob: &[u8],
        _expected_ciphertext_hash: [u8; 32],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupImportError> {
        Err(AccountBackupImportError::Changed)
    }

    fn review_settings_backup(
        &self,
        owner: AccountId,
        blob: &[u8],
        version: AccountBackupVersion,
    ) -> Result<ReviewedBackupDecision, AccountBackupImportError> {
        let journal = self.store().account_backup_adoptions();
        let held = journal.pending(owner)?;
        if held
            .as_ref()
            .is_some_and(|held| held.chosen() || held.begun() || held.blob() == blob)
        {
            return Err(AccountBackupImportError::Changed);
        }
        let mut review = journal
            .review_decision(
                owner,
                blob,
                &[],
                BackupDecisionMode::Settings,
                BackupDecisionIntent::Current,
                BackupSettingsDisposition::ApplyReviewed,
            )
            .map_err(map_backup_decision_error)?;
        if review.newest_known().is_some_and(|floor| floor > version) {
            review = journal
                .review_decision(
                    owner,
                    blob,
                    &[],
                    BackupDecisionMode::Settings,
                    BackupDecisionIntent::ConfirmOlder,
                    BackupSettingsDisposition::KeepLocal,
                )
                .map_err(map_backup_decision_error)?;
        }
        if journal.pending(owner)? != held {
            return Err(AccountBackupImportError::Changed);
        }
        Ok(review)
    }

    fn review_current_restore(
        &self,
        owner: AccountId,
        blob: &[u8],
        expected: [u8; 32],
    ) -> Result<(ReviewedBackupDecision, Vec<Vec<u8>>), AccountBackupImportError> {
        let journal = self.store().account_backup_adoptions();
        let held = journal
            .pending(owner)?
            .filter(|held| held.ciphertext_hash == expected && held.blob() == blob && !held.begun())
            .ok_or(AccountBackupImportError::Changed)?;
        let attempt = journal
            .restore_identity(owner)
            .map_err(map_backup_decision_error)?;
        let selected = journal
            .selected_decision(attempt)
            .map_err(map_backup_decision_error)?;
        let (mode, intent, settings, history) = if let Some(selected) = selected {
            if selected.pending != held {
                return Err(AccountBackupImportError::Changed);
            }
            let saved = selected.review.ok_or(AccountBackupImportError::Changed)?;
            (
                saved.mode(),
                saved.intent(),
                selected.settings,
                selected.history,
            )
        } else if held.chosen() {
            (
                file_decision_mode(),
                BackupDecisionIntent::ConfirmOlder,
                BackupSettingsDisposition::KeepLocal,
                Vec::new(),
            )
        } else {
            (
                BackupDecisionMode::Restore {
                    source: RestoreAttemptSource::Friend,
                    defer: false,
                },
                BackupDecisionIntent::Current,
                BackupSettingsDisposition::ApplyReviewed,
                Vec::new(),
            )
        };
        let review = journal
            .review_decision(owner, blob, &history, mode, intent, settings)
            .map_err(map_backup_decision_error)?;
        if journal.pending(owner)?.as_ref() != Some(&held) {
            return Err(AccountBackupImportError::Changed);
        }
        Ok((review, history))
    }

    fn begin_backup_reviewed(
        &self,
        owner: AccountId,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        confirm_deferred: bool,
    ) -> Result<(), AccountBackupImportError> {
        #[cfg(test)]
        pause_backup_adoption(owner, review.mode());
        let journal = self.store().account_backup_adoptions();
        if review.mode() == BackupDecisionMode::Settings
            && let Some(held) = journal.pending(owner)?
        {
            if held.chosen() || held.begun() {
                return Err(AccountBackupImportError::Changed);
            }
            if held.blob() != blob {
                self.store()
                    .keep_found_restore_copy(held.ciphertext_hash, held.blob())?;
            }
        }
        let now = hub_core::time::unix_now_ms_saturating();
        if confirm_deferred {
            journal.confirm_reviewed(review, blob, history, now)
        } else {
            journal.begin_reviewed(review, blob, history, now)
        }
        .map_err(map_backup_decision_error)?;
        Ok(())
    }

    fn observe_restore_backup_floor(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<(), AccountBackupImportError> {
        let verified = verify_account_backup(blob, owner)?;
        if verified.envelope().unsigned.metadata.payload_schema != ACCOUNT_STATE_EXPORT_SCHEMA {
            return Err(AccountBackupImportError::Unsupported);
        }
        match self
            .store()
            .own_account_backup_versions()
            .observe_signed_floor(owner, &verified)
        {
            Ok(_) | Err(hub_store::OwnAccountBackupVersionError::Rollback) => Ok(()),
            // A valid older copy may be selected deliberately, but a same-version different
            // ciphertext must never displace a known copy, even when the journal holds older.
            Err(hub_store::OwnAccountBackupVersionError::Conflict) => {
                Err(AccountBackupImportError::Conflict)
            }
            Err(error) => Err(AccountBackupImportError::Version(error)),
        }
    }

    /// A copy a friend served while this device restores: kept for adoption unless the journal
    /// already holds the same or a higher version, as the newest valid copy wins, or an older
    /// copy the person chose explicitly (`confirm_older_account_backup_for_restore`). Several
    /// friends answer at once: the Store compares and replaces in one write transaction, so the
    /// order the offers commit in never matters. Returns whether it was kept.
    pub(crate) fn offer_retrieved_backup_for_restore(
        &self,
        blob: &[u8],
    ) -> Result<bool, AccountBackupImportError> {
        self.offer_retrieved_backup_for_restore_with(blob, || {})
    }

    /// [`Self::offer_retrieved_backup_for_restore`]; `before_commit` runs after the offer's
    /// checks, right before its journal write (tests hold concurrent offers there).
    fn offer_retrieved_backup_for_restore_with(
        &self,
        blob: &[u8],
        before_commit: impl FnOnce(),
    ) -> Result<bool, AccountBackupImportError> {
        let account = self.restoring_backup_owner(blob)?;
        // R-M1: a copy this run found it can never adopt is not journaled again.
        let ciphertext_hash = decode_account_backup(blob)
            .map_err(map_backup_format_error)?
            .envelope
            .unsigned
            .ciphertext_hash;
        if self.account_restore.search.is_unusable(&ciphertext_hash) {
            return Ok(false);
        }
        match self.observe_restore_backup_floor(account, blob) {
            Ok(()) => {}
            Err(AccountBackupImportError::Conflict) => return Ok(false),
            Err(error) => return Err(error),
        }
        before_commit();
        Ok(self
            .store()
            .account_backup_adoptions()
            .offer(account, blob)?
            .journaled())
    }

    /// The installed or restoring account, which must own `blob`.
    fn restoring_backup_owner(&self, blob: &[u8]) -> Result<AccountId, AccountBackupImportError> {
        if blob.len() > MAX_ACCOUNT_BACKUP_BYTES {
            return Err(AccountBackupImportError::TooLarge);
        }
        let account = match self.store().local_identity()? {
            Some(identity) => identity.account_id(),
            None => {
                self.store()
                    .pending_account_restore()?
                    .ok_or(AccountBackupImportError::NoAccount)?
                    .account_id
            }
        };
        let parts = decode_account_backup(blob).map_err(map_backup_format_error)?;
        if parts.envelope.unsigned.metadata.owner != account {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        Ok(account)
    }

    /// Imports a file explicitly selected in Settings.
    pub fn adopt_account_backup(
        &self,
        root: Option<&RootVaultSession>,
        blob: &[u8],
    ) -> Result<AccountBackupAdoption, AccountBackupImportError> {
        let root = root.ok_or(AccountBackupImportError::WaitingForUnlock)?;
        self.adopt_settings_account_backup(root, blob)
            .map(|(adoption, _)| adoption)
    }

    /// Imports an explicit Settings file and returns its completion decision.
    pub fn adopt_settings_account_backup(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
    ) -> Result<(AccountBackupAdoption, ReviewedBackupDecision), AccountBackupImportError> {
        let (adoption, review) = self.adopt_backup(root, blob, AdoptionMode::Settings)?;
        Ok((adoption, review.ok_or(AccountBackupImportError::Changed)?))
    }

    /// Begins the exact copy read by restore search, subject to the live restore decision.
    pub fn adopt_restore_account_backup(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
        expected_ciphertext_hash: [u8; 32],
    ) -> Result<(AccountBackupAdoption, ReviewedBackupDecision), AccountBackupImportError> {
        let (adoption, review) =
            self.adopt_backup(root, blob, AdoptionMode::Restore(expected_ciphertext_hash))?;
        Ok((adoption, review.ok_or(AccountBackupImportError::Changed)?))
    }

    pub(crate) fn adopt_account_backup_if_current(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
        expected_ciphertext_hash: [u8; 32],
    ) -> Result<AccountBackupAdoption, AccountBackupImportError> {
        self.adopt_restore_account_backup(root, blob, expected_ciphertext_hash)
            .map(|(adoption, _)| adoption)
    }

    /// Replays only the exact begun copy and returns the decision already bound to it.
    /// A legacy begun row has no decision and preserves local settings.
    pub fn resume_account_backup(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
    ) -> Result<(AccountBackupAdoption, Option<ReviewedBackupDecision>), AccountBackupImportError>
    {
        let owner = self.restoring_backup_owner(blob)?;
        let review = self
            .store()
            .account_backup_adoptions()
            .resume_decision(owner)
            .map_err(map_backup_decision_error)?
            .filter(|resume| resume.pending.blob() == blob)
            .map(|resume| resume.review)
            .ok_or(AccountBackupImportError::Changed)?;
        self.adopt_backup(root, blob, AdoptionMode::Replay(review.as_ref()))
    }

    /// A trusted friend's copy pulled on a working device: adopted as
    /// [`Self::adopt_account_backup`] does, under the same latest-state rules, but only what this
    /// device lacks joins (`merge`). Its counts are of what it added, and its preferences always
    /// come back: the caller fills only the settings this device has not set. It writes no
    /// journal row, so nothing waits for [`Self::finish_account_backup_adoption`].
    pub fn merge_account_backup(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
    ) -> Result<AccountBackupAdoption, AccountBackupImportError> {
        self.adopt_backup(root, blob, AdoptionMode::Merge)
            .map(|(adoption, _)| adoption)
    }

    /// Verifies `blob` as this account's backup and decrypts it under `root`.
    fn open_backup<'blob>(
        &self,
        root: &RootVaultSession,
        blob: &'blob [u8],
    ) -> Result<OpenedBackup<'blob>, AccountBackupImportError> {
        if blob.len() > MAX_ACCOUNT_BACKUP_BYTES {
            return Err(AccountBackupImportError::TooLarge);
        }
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        let owner = identity.account_id();
        if root.root().account_id() != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        // A valid file of another account is not a damaged one: name the mismatch before the
        // owner-bound signature check can report it as a verification failure.
        let parts = decode_account_backup(blob).map_err(map_backup_format_error)?;
        if parts.envelope.unsigned.metadata.owner != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let verified = verify_account_backup(blob, owner)?;
        if verified.envelope().unsigned.metadata.payload_schema != ACCOUNT_STATE_EXPORT_SCHEMA {
            return Err(AccountBackupImportError::Unsupported);
        }
        let plaintext = root.open_account_backup(blob)?;
        let snapshot: AccountStateExport =
            decode_canonical_body(&plaintext).map_err(|error| match error {
                CanonicalWireError::Unknown(_) => AccountBackupImportError::Unsupported,
                CanonicalWireError::BodyTooLarge { .. } => AccountBackupImportError::TooLarge,
                _ => AccountBackupImportError::Malformed,
            })?;
        drop(plaintext);
        if snapshot.owner != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        Ok(OpenedBackup {
            identity,
            verified,
            snapshot,
        })
    }

    fn adopt_backup(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
        mode: AdoptionMode<'_>,
    ) -> Result<(AccountBackupAdoption, Option<ReviewedBackupDecision>), AccountBackupImportError>
    {
        let OpenedBackup {
            identity,
            verified,
            snapshot,
        } = self.open_backup(root, blob)?;
        let owner = identity.account_id();
        let unsigned = &verified.envelope().unsigned;
        let version = unsigned.metadata.backup_version;
        let ciphertext_hash = unsigned.ciphertext_hash;
        if let AdoptionMode::Restore(expected) = mode
            && expected != ciphertext_hash
        {
            return Err(AccountBackupImportError::Changed);
        }
        let floor = self
            .store()
            .own_account_backup_versions()
            .state(owner)?
            .signed_floor;
        let relation = version_relation(floor, version, ciphertext_hash);
        if relation == AccountBackupVersionRelation::Conflict {
            return Err(AccountBackupImportError::Conflict);
        }
        // J1 compares and commits the exact decision in its own transaction. Reading and
        // validating ordered history here does not hold the app's shared backup mutex.
        let review = match mode {
            AdoptionMode::Settings => {
                let review = self.review_settings_backup(owner, blob, version)?;
                self.begin_backup_reviewed(owner, &review, blob, &[], false)?;
                Some(review)
            }
            AdoptionMode::Restore(expected) => {
                let (review, history) = self.review_current_restore(owner, blob, expected)?;
                self.begin_backup_reviewed(owner, &review, blob, &history, false)?;
                Some(review)
            }
            AdoptionMode::Reviewed {
                review,
                history,
                confirm_deferred,
            } => {
                self.begin_backup_reviewed(owner, review, blob, history, confirm_deferred)?;
                Some(review.clone())
            }
            AdoptionMode::Replay(review) => review.cloned(),
            AdoptionMode::Merge => None,
        };
        #[cfg(test)]
        if let Some(pause) = BEFORE_BACKUP_APPLY.take() {
            pause();
        }
        let _operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.store().local_identity()? != Some(identity) {
            return Err(AccountBackupImportError::Changed);
        }
        let settings = review.as_ref().map_or(
            BackupSettingsDisposition::KeepLocal,
            ReviewedBackupDecision::settings_disposition,
        );
        let returning = if matches!(mode, AdoptionMode::Merge) {
            Some(merge::Returning::of(self, owner, &snapshot)?)
        } else {
            None
        };
        if relation != AccountBackupVersionRelation::Older {
            // The highest verified version known: this device's next export reserves above it.
            match self
                .store()
                .own_account_backup_versions()
                .observe_signed_floor(owner, &verified)
            {
                Ok(_) | Err(hub_store::OwnAccountBackupVersionError::Rollback) => {}
                Err(error) => return Err(error.into()),
            }
        }
        // A merge keeps no journal row: it is idempotent and its copy waits in memory, so an
        // interrupted merge never resumes as a restore (whose friends and settings are unfiltered).
        if returning.is_none()
            && let Some(generation) = backup_anchor_generation(owner, &snapshot)
        {
            self.store()
                .account_views()
                .seed_core_anchor(owner, generation)
                .map_err(|error| {
                    AccountBackupImportError::AccountView(crate::RebuildAccountViewError::Store(
                        error,
                    ))
                })?;
        }
        let evidence = self.backup_adoption_evidence(owner);
        let (account_records_merged, mut left_out) =
            self.merge_backup_account_records(identity, &snapshot, evidence.as_ref());
        let account_records_left = left_out.values().sum::<usize>();
        let rebuilt = freeze_openings::rebuild(
            owner,
            evidence.as_ref().map(|evidence| &evidence.governance),
            snapshot.relationships.as_slice(),
        );
        let mut lanes_merged = 0;
        let mut lanes_left = returning
            .as_ref()
            .map_or(0, |returning| returning.pairs_left_alone.len());
        let parked: HashMap<_, _> = self
            .store()
            .parked_backup_relationships(owner)?
            .into_iter()
            .map(|pair| {
                #[cfg(test)]
                PARKED_ROWS_READ.set(PARKED_ROWS_READ.get() + 1);
                (pair.descriptor.peer_account, pair)
            })
            .collect();
        let mut refused = Vec::new();
        let mut parking_candidates = BTreeSet::new();
        // A merge brings nothing to the pair of a peer blocked here or removed since the copy:
        // this device's newer records of it stand (the merge residual).
        let merged_relationships =
            snapshot
                .relationships
                .as_slice()
                .iter()
                .filter(|relationship| {
                    returning.as_ref().is_none_or(|returning| {
                        !returning
                            .pairs_left_alone
                            .contains(&relationship.descriptor.peer_account)
                    })
                });
        for relationship in merged_relationships {
            let peer = relationship.descriptor.peer_account;
            let openings = rebuilt.records.get(&peer).map_or(&[][..], Vec::as_slice);
            let unresolved = rebuilt.unresolved.get(&peer).copied().unwrap_or_default();
            match self.merge_backup_relationship(owner, relationship, openings) {
                Ok(merged) if unresolved == 0 => {
                    lanes_merged += merged;
                    if let Some(previous) = parked.get(&peer) {
                        if covers_parked_relationship(relationship, openings, previous)
                            && self
                                .parked_records_are_held(previous)
                                .unwrap_or_else(|error| {
                                    tracing::warn!(
                                        ?error,
                                        ?peer,
                                        "backup: parked evidence could not be checked"
                                    );
                                    false
                                })
                        {
                            parking_candidates.insert(peer);
                        } else {
                            lanes_left += 1;
                            *left_out
                                .entry("relationship: additional parked evidence")
                                .or_default() += 1;
                        }
                    }
                }
                Ok(_) => {
                    if !parked.contains_key(&peer) {
                        refused.push(relationship.clone());
                    }
                    lanes_left += unresolved;
                    *left_out
                        .entry("relationship: unresolved cutoff openings")
                        .or_default() += unresolved;
                }
                Err(error) => {
                    tracing::warn!(?error, ?peer, "backup relationship not restored");
                    let lanes = rebuilt.lane_counts.get(&peer).copied().unwrap_or_default();
                    if !parked.contains_key(&peer) {
                        refused.push(relationship.clone());
                    }
                    lanes_left += lanes.max(unresolved).max(1);
                    *left_out
                        .entry("relationship: lanes of a document this device refused")
                        .or_default() += lanes.max(unresolved).max(1);
                }
            }
        }
        let source_kept = lanes_left > 0 || !rebuilt.unresolved.is_empty();
        if source_kept {
            self.store()
                .keep_found_restore_copy(ciphertext_hash, blob)?;
        }
        self.store().park_backup_relationships(owner, &refused)?;
        if snapshot.omitted.account_records > 0 {
            *left_out.entry(OMITTED_BY_SEALER).or_default() +=
                snapshot.omitted.account_records as usize;
        }
        crate::account_view_publication::retry_view_publication(|| {
            self.rebuild_account_view(owner)
        })?;
        tracing::info!(
            account_records_merged,
            lanes_merged,
            rebuilt_cutoff_documents = rebuilt.records.len(),
            unresolved_cutoff_documents = rebuilt.unresolved.len(),
            left_out = ?left_out,
            "backup: adopted; records and lanes left out, by reason"
        );
        let restored = self.current_view(owner)?.materialize_checkpoint()?;
        let accepted_peers: HashSet<_> = restored
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        let candidates = parking_candidates.len();
        parking_candidates.retain(|peer| accepted_peers.contains(peer));
        lanes_left += candidates - parking_candidates.len();
        self.store()
            .unpark_backup_relationships(owner, &parking_candidates)?;
        let (contacts, contacts_waiting, contacts_failed) = self.restore_backup_contact_list(
            root,
            identity,
            &snapshot,
            &restored,
            returning.as_ref().map(|returning| &returning.friends),
        )?;
        self.restore_backup_policies(owner, &snapshot, &restored, returning.is_some())?;
        let _ = self.publish_state_invalidation(
            owner,
            [
                StateInvalidationScope::AccountProjection,
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::NetworkRoutes,
            ],
        );
        let restored_blocks = self.store().account_blocks(owner)?;
        let blocks = snapshot
            .blocks
            .as_slice()
            .iter()
            .filter(|block| restored_blocks.contains_key(&block.account_id))
            .count();
        let restored_rooms: HashSet<_> = restored
            .snapshot
            .id_body
            .space_directory
            .as_slice()
            .iter()
            .map(|space| space.room_id)
            .collect();
        let spaces = snapshot
            .spaces
            .as_slice()
            .iter()
            .filter(|space| {
                returning
                    .as_ref()
                    .is_none_or(|returning| returning.spaces.contains(&space.room_id))
            })
            .filter(|space| restored_rooms.contains(&space.room_id))
            .count();
        let adoption = AccountBackupAdoption {
            owner,
            version,
            ciphertext_hash,
            relation,
            contacts,
            contacts_waiting,
            contacts_failed,
            omitted_records: snapshot.omitted.account_records,
            omitted_preferences: snapshot.omitted.preferences,
            omitted_metadata: snapshot.omitted.metadata,
            blocks,
            spaces,
            account_records_merged,
            account_records_left: account_records_left + snapshot.omitted.account_records as usize,
            lanes_merged,
            // B1: friendship bundles the sealer had to leave out are lanes this copy cannot
            // bring back, so they count as left rather than vanishing from the report.
            lanes_left: lanes_left
                + snapshot
                    .ext
                    .omitted_relationships
                    .map_or(0, |omitted| omitted as usize),
            preferences: (returning.is_some()
                || (settings == BackupSettingsDisposition::ApplyReviewed
                    && !self
                        .store()
                        .own_account_backup_versions()
                        .state(owner)?
                        .signed_floor
                        .is_some_and(|floor| floor.version > version)))
            .then_some(snapshot.preferences),
        };
        if adoption.is_complete() {
            self.store()
                .own_account_backup_versions()
                .observe_adopted(owner, version)?;
        } else if !source_kept {
            self.store()
                .keep_found_restore_copy(ciphertext_hash, blob)?;
        }
        Ok((adoption, review))
    }

    /// Completes a begun legacy row. Reviewed adoptions require their exact decision.
    pub fn finish_account_backup_adoption(
        &self,
        ciphertext_hash: [u8; 32],
    ) -> Result<bool, AccountBackupImportError> {
        let _operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?
            .account_id();
        let journal = self.store().account_backup_adoptions();
        if !journal
            .pending(owner)?
            .is_some_and(|pending| pending.begun() && pending.ciphertext_hash == ciphertext_hash)
        {
            return Ok(false);
        }
        // J1's writer refuses any row with an active decision, including the same file.
        let finished = journal.finish(owner, ciphertext_hash)?;
        if finished {
            self.forget_restore_backup_preferences();
        }
        Ok(finished)
    }

    /// Completes the exact decision the caller applied. The search caller owns its
    /// published preferences and can retire them with that same decision.
    pub fn finish_account_backup_reviewed(
        &self,
        review: &ReviewedBackupDecision,
    ) -> Result<bool, AccountBackupImportError> {
        self.store()
            .account_backup_adoptions()
            .finish_reviewed(review)
            .map_err(map_backup_decision_error)
    }

    /// Governance and the manifests it validates, as this device holds them now.
    fn backup_adoption_evidence(&self, owner: AccountId) -> Option<AdoptionEvidence> {
        let prepared = self.prepare_rebuilt_account_view(owner).ok()?;
        let governance =
            hub_viewbase::validate_complete_governance(owner, prepared.evidence.governance())
                .ok()?;
        let mut manifests = ManifestCatalog::new();
        for manifest in prepared.evidence.manifests() {
            // A manifest this device cannot validate verifies nothing; the rest still do.
            let _ = manifests.validate_and_insert(manifest, prepared.evidence.governance());
        }
        Some(AdoptionEvidence {
            governance,
            manifests,
            core_generation: prepared.core_target_generation(),
        })
    }

    fn parked_records_are_held(
        &self,
        parked: &ExportRelationship,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        use hub_viewbase::relationship_document::RelationshipDocument;

        let descriptor = hub_store::RelationshipDocumentDescriptor::new(parked.descriptor.clone())?;
        let Some(snapshot) = self.store().documents().get_relationship(&descriptor)? else {
            return Ok(false);
        };
        let mut document = RelationshipDocument::load_at(
            parked.descriptor.clone(),
            &snapshot.heads,
            &snapshot.bytes,
        )?;
        let records = document.records()?;
        Ok(covers_parked_records(records.iter(), parked))
    }

    /// Merges each verified carried operation as sibling sync would. Every account-core
    /// operation normally goes into one container: the newer of the generation the backup's applied
    /// checkpoint opened and the one this device writes to. A rotated container carries the
    /// original operations of its earlier generations (AL6 B1), so a backup taken after any
    /// rotation restores whole, and that generation is never one this device detached, as a
    /// device detaches only below the generation it applies. Which generations are cores is
    /// derived from the account; the backup's own list only names the applied one's number.
    /// If a surviving original names a later core (for example after its rotations freeze out),
    /// restore it into that original container after source and domain validation. Moving it
    /// backwards would violate B1. Explicit descriptors bind those origins without inferring a
    /// range of generations from an untrusted generation number.
    /// Another account document is recreated only at its first generation. Returns how many
    /// records joined, and how many stayed out by reason.
    fn merge_backup_account_records(
        &self,
        identity: LocalIdentity,
        snapshot: &AccountStateExport,
        evidence: Option<&AdoptionEvidence>,
    ) -> (usize, BTreeMap<&'static str, usize>) {
        const UNAVAILABLE: &str = "account record: no verified governance on this device";
        const UNVERIFIED: &str =
            "account record: author not in a validated manifest, or a bad signature";
        const NO_DOCUMENT: &str = "account record: no restorable document for it";
        const LATER_CORE: &str = "account record: not admitted into its later core";
        const REFUSED: &str = "account record: refused by its document";
        const FAILED: &str = "account record: its document could not be written";
        let owner = identity.account_id();
        let carried = snapshot.account_carry.as_slice();
        let mut left = BTreeMap::<&'static str, usize>::new();
        let mut leave = |reason: &'static str, count: usize| {
            if count > 0 {
                *left.entry(reason).or_default() += count;
            }
        };
        let (Some(evidence), Ok(actor)) = (
            evidence,
            DocumentActor::new(identity.device_id(), identity.device_generation()),
        ) else {
            leave(UNAVAILABLE, carried.len());
            return (0, left);
        };
        let mut verified = Vec::with_capacity(carried.len());
        for operation in carried {
            if evidence.verifies_operation(owner, operation) {
                verified.push(operation);
            } else {
                leave(UNVERIFIED, 1);
            }
        }
        let generation =
            backup_core_generation(owner, snapshot, &verified).max(evidence.core_generation);
        let Ok(core) = AccountDocumentDescriptor::account_core_generation(owner, generation) else {
            leave(NO_DOCUMENT, verified.len());
            return (0, left);
        };
        let mut origins = BTreeMap::new();
        for body in snapshot.origin_descriptors.as_slice() {
            if let Ok(descriptor) = AccountDocumentDescriptor::new(owner, body.clone()) {
                origins.insert(descriptor.document_id, descriptor);
            }
        }
        let descriptors: Vec<_> = origins.values().map(|origin| origin.body.clone()).collect();
        let Ok(cores) = DocumentCatalog::new(owner, &descriptors) else {
            leave(NO_DOCUMENT, verified.len());
            return (0, left);
        };
        let mut core_operations = Vec::new();
        let mut by_document = BTreeMap::<DocumentId, Vec<SignedOp>>::new();
        for operation in &verified {
            let operation = *operation;
            let document_id = operation.unsigned.id_body.document_id;
            if let Some(body) = cores.descriptor(document_id).filter(|body| {
                body.document_kind == DocumentKind::ACCOUNT_CORE && body.generation <= generation
            }) {
                let Ok(origin) = AccountDocumentDescriptor::new(owner, body.clone()) else {
                    leave(NO_DOCUMENT, 1);
                    continue;
                };
                origins.entry(document_id).or_insert(origin);
                core_operations.push(operation.clone());
            } else {
                by_document
                    .entry(document_id)
                    .or_default()
                    .push(operation.clone());
            }
        }
        let later_records = if by_document.keys().any(|id| {
            origins.get(id).is_some_and(|descriptor| {
                descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
                    && descriptor.body.generation > generation
            })
        }) {
            accepted_backup_core_records(owner, snapshot, &verified, &origins, evidence, generation)
        } else {
            BTreeSet::new()
        };
        let mut merged = 0;
        let mut merges = vec![(core, core_operations)];
        for (document_id, mut operations) in by_document {
            match origins.get(&document_id) {
                Some(descriptor) if descriptor.body.generation == 1 => {
                    merges.push((descriptor.clone(), operations));
                }
                Some(descriptor)
                    if descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
                        && descriptor.body.generation > generation =>
                {
                    let original_count = operations.len();
                    operations.retain(|operation| {
                        later_records.contains(&operation.unsigned.operation_id)
                    });
                    leave(LATER_CORE, original_count - operations.len());
                    merges.push((descriptor.clone(), operations));
                }
                _ => leave(NO_DOCUMENT, operations.len()),
            }
        }
        for (descriptor, operations) in merges {
            if operations.is_empty() {
                continue;
            }
            match self.local_documents().merge_carried_operations(
                descriptor,
                actor.clone(),
                DocumentLimits::production(),
                &operations,
                cores.clone(),
            ) {
                Ok(merge) => {
                    merged += merge.inserted;
                    leave(REFUSED, merge.refused);
                }
                Err(_) => leave(FAILED, operations.len()),
            }
        }
        (merged, left)
    }

    /// Merges the backed-up records of one relationship document, with the `openings` this
    /// device rebuilt for it.
    fn merge_backup_relationship(
        &self,
        owner: AccountId,
        relationship: &ExportRelationship,
        openings: &[hub_core::relationship_publication::RelationshipDocumentRecord],
    ) -> Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        let peer = relationship.descriptor.peer_account;
        if !relationship.peer_governance.is_empty() {
            self.store().peer_governance().merge_verified_closure(
                owner,
                peer,
                relationship.peer_governance.as_slice(),
            )?;
            let governance = hub_viewbase::validate_complete_governance(
                peer,
                relationship.peer_governance.as_slice(),
            )?;
            let current = governance.authority_snapshot()?;
            let mut manifests = ManifestCatalog::new();
            manifests.seed_from_complete_governance(
                current.manifest(),
                relationship.peer_governance.as_slice(),
                &governance,
            )?;
            // An imported earlier manifest is untrusted, so each is re-derived from its whole
            // ancestor closure. That costs about its generation in operations, so the newest are
            // validated first and the rest, past one validation budget, are left out: they are
            // pure functions of the imported governance, and a later refresh or catalog brings
            // any that is needed. A friend's long history therefore never fails the import.
            let mut earlier: Vec<_> = relationship
                .peer_manifests
                .as_slice()
                .iter()
                .filter(|manifest| manifest.manifest_id != current.manifest().manifest_id)
                .collect();
            earlier.sort_by_key(|manifest| std::cmp::Reverse(manifest.id_body.generation));
            let mut spent = 0_usize;
            for manifest in earlier {
                spent = spent.saturating_add(manifest.id_body.generation as usize);
                if spent > hub_viewbase::manifest_catalog::MAX_MANIFEST_GOVERNANCE_OPERATIONS {
                    tracing::info!(
                        peer = ?peer,
                        "account import: older peer manifests left for a later refresh"
                    );
                    break;
                }
                manifests.validate_and_insert_from_trusted_anchor(
                    manifest,
                    current.manifest().manifest_id,
                )?;
            }
            for manifest in relationship.peer_manifests.as_slice() {
                if let Some(validated) = manifests.validated_manifest(manifest.manifest_id) {
                    self.store().manifests().put_trusted(&validated)?;
                }
            }
        }
        let new_lanes = self.unheld_relationship_lanes(owner, relationship)?;
        let records: Vec<_> = relationship
            .records
            .as_slice()
            .iter()
            .chain(openings)
            .cloned()
            .collect();
        let mut conflicts = 0;
        let changed = loop {
            match self.adopt_relationship_records(owner, peer, &records) {
                Err(error)
                    if conflicts < 3
                        && matches!(
                            error.downcast_ref::<hub_store::RelationshipStoreError>(),
                            Some(
                                hub_store::RelationshipStoreError::RetirementCasConflict
                                    | hub_store::RelationshipStoreError::PublicationCasConflict
                            )
                        ) =>
                {
                    conflicts += 1;
                }
                result => break result?,
            }
        };
        Ok(if changed { new_lanes.len() } else { 0 })
    }

    /// The lanes of `relationship`'s events this device does not hold yet: what merging it can
    /// add.
    fn unheld_relationship_lanes(
        &self,
        owner: AccountId,
        relationship: &ExportRelationship,
    ) -> Result<BTreeSet<RelationshipLane>, Box<dyn std::error::Error + Send + Sync>> {
        let mut lanes = BTreeSet::new();
        for record in relationship.records.as_slice() {
            if record.record_kind != hub_core::relationship_publication::RelationshipDocumentRecordKind::RELATIONSHIP_EVENT { continue; }
            let event = decode_canonical_body::<hub_core::relationship::SignedRelationshipEvent>(
                record.value.as_slice(),
            )?;
            if self
                .store()
                .relationships()
                .load_event(owner, event.unsigned.event_id)?
                .is_none()
            {
                let body = event.unsigned.id_body;
                lanes.insert((
                    body.account_id,
                    body.author_device_id,
                    body.author_device_generation,
                ));
            }
        }
        Ok(lanes)
    }
}

/// A relationship lane: its author account, device and device generation.
type RelationshipLane = (AccountId, hub_core::ids::DeviceId, u32);

const fn file_decision_mode() -> BackupDecisionMode {
    BackupDecisionMode::Restore {
        source: RestoreAttemptSource::File,
        defer: false,
    }
}

#[derive(Clone, Copy)]
enum AdoptionMode<'a> {
    Settings,
    Restore([u8; 32]),
    Reviewed {
        review: &'a ReviewedBackupDecision,
        history: &'a [Vec<u8>],
        confirm_deferred: bool,
    },
    Replay(Option<&'a ReviewedBackupDecision>),
    /// A trusted friend's copy on a working device ([`HubApp::merge_account_backup`]).
    Merge,
}

fn covers_parked_relationship(
    incoming: &ExportRelationship,
    openings: &[hub_core::relationship_publication::RelationshipDocumentRecord],
    parked: &ExportRelationship,
) -> bool {
    if incoming.descriptor != parked.descriptor
        || incoming.peer_governance != parked.peer_governance
        || incoming.peer_manifests != parked.peer_manifests
    {
        return false;
    }
    covers_parked_records(incoming.records.as_slice().iter().chain(openings), parked)
}

fn covers_parked_records<'a>(
    records: impl Iterator<Item = &'a hub_core::relationship_publication::RelationshipDocumentRecord>,
    parked: &ExportRelationship,
) -> bool {
    use hub_core::relationship_publication::RelationshipDocumentRecord;
    let key = |record: &RelationshipDocumentRecord| {
        (
            record.record_kind.code(),
            record.event_id,
            record.freeze_evidence_id,
            blake3::hash(record.value.as_slice()),
        )
    };
    let evidence: HashMap<_, _> = records.map(|record| (key(record), record)).collect();
    parked.records.as_slice().iter().all(|record| {
        evidence
            .get(&key(record))
            .is_some_and(|held| *held == record)
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static PARKED_ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static BEFORE_BACKUP_APPLY: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
}

/// HUNT-sync-backup-4: a test can hold one restore adoption right before its journal write, so
/// a newer friend offer can arrive in the exact window between the adoption's choice and
/// `begin`.
#[cfg(test)]
struct RestoreAdoptionPause {
    entered: std::sync::mpsc::SyncSender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
fn restore_adoption_pauses()
-> &'static std::sync::Mutex<HashMap<Option<AccountId>, RestoreAdoptionPause>> {
    static PAUSES: std::sync::LazyLock<
        std::sync::Mutex<HashMap<Option<AccountId>, RestoreAdoptionPause>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
    &PAUSES
}

/// Arms the pause: returns when the adoption reached the journal write, and
/// the sender that lets it continue.
#[cfg(test)]
pub(crate) fn pause_next_restore_adoption_at_begin() -> (
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::SyncSender<()>,
) {
    pause_restore_adoption_at_begin(None)
}

#[cfg(test)]
pub(crate) fn pause_restore_adoption_at_begin(
    owner: Option<AccountId>,
) -> (
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::SyncSender<()>,
) {
    let (entered, entered_rx) = std::sync::mpsc::sync_channel(0);
    let (release, release_rx) = std::sync::mpsc::sync_channel(0);
    let previous = restore_adoption_pauses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            owner,
            RestoreAdoptionPause {
                entered,
                release: release_rx,
            },
        );
    assert!(
        previous.is_none(),
        "a backup-adoption pause is already armed for this owner"
    );
    (entered_rx, release)
}

#[cfg(test)]
fn pause_backup_adoption(owner: AccountId, mode: BackupDecisionMode) {
    let pause = {
        let mut pauses = restore_adoption_pauses()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pause) = pauses.remove(&Some(owner)) {
            Some(pause)
        } else if matches!(mode, BackupDecisionMode::Restore { .. }) {
            pauses.remove(&None)
        } else {
            None
        }
    };
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = pause.release.recv();
    }
}

/// A backup verified as this account's and decrypted under its root.
struct OpenedBackup<'blob> {
    identity: LocalIdentity,
    verified: hub_crypto::account_backup::VerifiedAccountBackup<'blob>,
    snapshot: AccountStateExport,
}

struct AdoptionEvidence {
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
    /// The account-core generation this device writes to.
    core_generation: u32,
}

impl AdoptionEvidence {
    /// The author's manifest is one this device validated, and the signature verifies.
    fn verifies_operation(&self, owner: AccountId, operation: &SignedOp) -> bool {
        let body = &operation.unsigned.id_body;
        body.account_id == owner
            && self
                .manifests
                .active_device(
                    owner,
                    body.author_manifest_id,
                    body.author_device_id,
                    body.author_device_generation,
                )
                .is_some_and(|author| {
                    hub_crypto::verify_device_operation(author.signing_public_key, operation)
                        .is_ok()
                })
    }
}

/// Admission for originals that cannot be carried backwards into the restore target. This is
/// entirely a preview: metadata grants no authority, and no source or document is written here.
/// Use the checkpoint-aware reducer so a legitimate post-checkpoint record does not require
/// the superseded ancestry the backup already omitted.
fn accepted_backup_core_records(
    owner: AccountId,
    snapshot: &AccountStateExport,
    verified: &[&SignedOp],
    origins: &BTreeMap<DocumentId, AccountDocumentDescriptor>,
    evidence: &AdoptionEvidence,
    baseline_generation: u32,
) -> BTreeSet<OperationId> {
    let descriptors: Vec<_> = origins.values().map(|origin| origin.body.clone()).collect();
    let Ok(catalog) = DocumentCatalog::new(owner, &descriptors) else {
        return BTreeSet::new();
    };
    let mut chains: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for operation in verified {
        let body = &operation.unsigned.id_body;
        chains
            .entry((body.author_device_id, body.author_device_generation))
            .or_default()
            .push((*operation).clone());
    }
    let mut rotations = BTreeMap::new();
    if let Some(applied) = snapshot.applied_checkpoint.and_then(|id| {
        verified
            .iter()
            .find(|operation| operation.unsigned.operation_id == id)
    }) {
        let body = &applied.unsigned.id_body;
        if let Some(container) = origins.get(&body.document_id).filter(|container| {
            container.body.document_kind == DocumentKind::ACCOUNT_CORE
                && container.body.scope_id == body.scope_id
        }) {
            // The backup contains typed, canonically decoded originals, not Automerge changes.
            // Each included original is explicitly bound to this account's own/earlier core;
            // the reducer must still validate the checkpoint's signature, freeze, set and digest.
            let operations: Vec<_> = verified
                .iter()
                .filter(|operation| {
                    let body = &operation.unsigned.id_body;
                    origins.get(&body.document_id).is_some_and(|origin| {
                        origin.body.document_kind == DocumentKind::ACCOUNT_CORE
                            && origin.body.scope_id == body.scope_id
                            && origin.body.generation <= container.body.generation
                    })
                })
                .map(|operation| (*operation).clone())
                .collect();
            let extracted = hub_viewbase::account_document::ExtractedDocument {
                origin_descriptors: Vec::new(),
                operation_count: operations.len(),
                operations,
                rejected: Vec::new(),
                change_count: 0,
                canonical_bytes: 0,
            };
            if let Some(rotation) =
                hub_viewbase::checkpoint::RotatingCheckpointDocument::from_extracted(
                    container, &extracted,
                )
            {
                rotations.insert(rotation.generation(), rotation);
            }
        }
    }
    let reduced = hub_viewbase::checkpoint::reduce_verified_account_sources_with_rotation(
        owner,
        &evidence.governance,
        &chains,
        &evidence.manifests,
        &catalog,
        &rotations,
        backup_core_generation(owner, snapshot, verified),
    );
    let mut eligible = BTreeSet::new();
    for source in reduced
        .reductions()
        .values()
        .filter_map(|source| source.as_ref().ok())
    {
        let decoded =
            hub_viewbase::domain::decode_domain_operations(owner, source.accepted(), &catalog);
        let candidates: BTreeSet<_> = decoded
            .decoded
            .iter()
            .filter(|operation| operation.document_descriptor().generation > baseline_generation)
            .map(|operation| operation.operation().unsigned.operation_id)
            .collect();
        let mut chain: Vec<_> = source
            .accepted()
            .iter()
            .map(|accepted| accepted.operation())
            .collect();
        chain.sort_by_key(|operation| operation.unsigned.id_body.source_seq);
        let mut last_candidate = None;
        for (index, operation) in chain.iter().enumerate() {
            let body = &operation.unsigned.id_body;
            if !origins.get(&body.document_id).is_some_and(|origin| {
                body.account_id == owner
                    && body.scope_id == origin.body.scope_id
                    && (origin.body.document_kind == DocumentKind::ACCOUNT_CORE
                        || origin.body.generation == 1)
            }) {
                // Do not place a decoded successor without its actual signed source anchors.
                break;
            }
            if candidates.contains(&operation.unsigned.operation_id) {
                last_candidate = Some(index);
            }
        }
        if let Some(last) = last_candidate {
            // Source reduction already proved this ordered chain, including covered gaps. Keep
            // necessary source-accepted but domain-inert predecessors too: dropping an unknown
            // payload above a covered head would otherwise strand the decoded successor on reload.
            eligible.extend(
                chain[..=last]
                    .iter()
                    .map(|operation| operation.unsigned.operation_id),
            );
        }
    }
    eligible
}

/// Rule G (AP-5): the anchor a restore seeds before its first rebuild: the generation of the
/// account-core document the export's applied checkpoint operation names, read from the carried
/// records and origin descriptors. `None` when the export applied no rotation.
fn backup_anchor_generation(owner: AccountId, snapshot: &AccountStateExport) -> Option<u32> {
    let checkpoint = snapshot.applied_checkpoint?;
    let document_id = snapshot
        .account_carry
        .as_slice()
        .iter()
        .find(|operation| operation.unsigned.operation_id == checkpoint)?
        .unsigned
        .id_body
        .document_id;
    snapshot
        .origin_descriptors
        .as_slice()
        .iter()
        .filter(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
        .find_map(|body| {
            let descriptor = AccountDocumentDescriptor::new(owner, body.clone()).ok()?;
            (descriptor.document_id == document_id).then_some(body.generation)
        })
}

/// The account-core generation the backup's applied checkpoint opened, when that checkpoint is
/// among the `verified` records: the generation the backup lists whose document, derived from
/// the account, holds it. One for a backup from before any rotation.
fn backup_core_generation(
    owner: AccountId,
    snapshot: &AccountStateExport,
    verified: &[&SignedOp],
) -> u32 {
    let Some(document_id) = snapshot.applied_checkpoint.and_then(|checkpoint| {
        verified
            .iter()
            .find(|operation| operation.unsigned.operation_id == checkpoint)
            .map(|operation| operation.unsigned.id_body.document_id)
    }) else {
        return 1;
    };
    snapshot
        .origin_descriptors
        .as_slice()
        .iter()
        .filter(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
        .filter_map(|body| {
            AccountDocumentDescriptor::account_core_generation(owner, body.generation).ok()
        })
        .find(|descriptor| descriptor.document_id == document_id)
        .map_or(1, |descriptor| descriptor.body.generation)
}

fn version_relation(
    floor: Option<OwnAccountBackupSignedFloor>,
    version: AccountBackupVersion,
    ciphertext_hash: [u8; 32],
) -> AccountBackupVersionRelation {
    match floor {
        None => AccountBackupVersionRelation::NoKnownFloor,
        Some(floor) if version < floor.version => AccountBackupVersionRelation::Older,
        Some(floor) if version > floor.version => AccountBackupVersionRelation::Newer,
        Some(floor) if floor.ciphertext_hash != ciphertext_hash => {
            AccountBackupVersionRelation::Conflict
        }
        Some(_) => AccountBackupVersionRelation::Current,
    }
}

#[cfg(test)]
#[path = "account_state_import_tests.rs"]
mod tests;
