//! P-ACCOUNT-BACKUP: the crash-safe journal of one pending backup-file adoption per account.
//!
//! The journal keeps the exact root-signed encrypted file, never plaintext, so an adoption a
//! crash or restart interrupted resumes from the same bytes once the root is unlocked again.
//! Every adoption step is an idempotent merge of original signed records, so resuming repeats
//! finished steps harmlessly. A row grants nothing: adoption verifies the file again.
//!
//! An adoption into the open account journals its exact file through `begin`. Friend offers
//! use `offer` and the person's own restore file picks use `pick`, each keeping the newest
//! verified copy in one transaction. An explicitly confirmed older restore file uses
//! `confirm_older_selection`, bound to the exact newer row shown in its warning; that choice
//! then stands for the restore: no friend's offer replaces it, only the person's own next pick
//! does. No operation affects a remote copy.
use hub_core::{
    account_backup::AccountBackupVersion,
    ids::{AccountId, DeviceId},
};
use hub_crypto::{EntropySource, OsEntropy, account_backup::verify_account_backup};
use redb::{ReadableDatabase, ReadableTable};

use crate::restore_backup_search::window_and_attempt;
use crate::{RestoreAttempt, RestoreAttemptSource, RestoreBackupSearchWindow};
use crate::{Store, StoreError, schema};

#[cfg(test)]
mod decision_tests;

#[cfg(test)]
thread_local! {
    static FAIL_BEFORE_DECISION_COMMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// u16 kind, u64 counter, device id, ciphertext hash, then the exact file bytes.
const HEADER_BYTES: usize = 2 + 8 + 32 + 32;
/// The row kind of a copy the journal holds by the default newest-copy rule.
const NEWEST_ROW_KIND: u16 = 1;
/// The row kind of an older copy the person chose explicitly, past the warning.
const CHOSEN_ROW_KIND: u16 = 2;
/// The row kind of a copy whose adoption began: an install or the person's confirmation
/// (`begin`), never a mere offer.
const BEGUN_ROW_KIND: u16 = 3;
/// A copy the person chose explicitly whose adoption also began.
const CHOSEN_BEGUN_ROW_KIND: u16 = 4;

#[derive(Debug, thiserror::Error)]
pub enum AccountBackupAdoptionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("account backup file is not a verified backup of this account")]
    Unverified,
    #[error("a newer or chosen adoption is held")]
    Superseded,
    #[error("the reviewed backup decision changed")]
    Changed,
    #[error("could not create a backup decision identity")]
    DecisionEntropy,
}

store_error_from_redb!(AccountBackupAdoptionError);

/// One unfinished adoption: the verified file it started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAccountBackupAdoption {
    pub backup_version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
    blob: Vec<u8>,
    chosen: bool,
    begun: bool,
}

impl PendingAccountBackupAdoption {
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }

    /// Whether the person chose this older copy explicitly, past the warning: it stands for the
    /// restore against any newer copy a friend serves.
    #[must_use]
    pub const fn chosen(&self) -> bool {
        self.chosen
    }

    /// Whether this copy's adoption began (an install or the person's confirmation), unlike
    /// a copy merely offered and waiting for the person.
    #[must_use]
    pub const fn begun(&self) -> bool {
        self.begun
    }
}

/// What [`AccountBackupAdoptionRepository::offer`] did with a served copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountBackupOffer {
    /// No readable row was held: the copy is journaled now.
    Started,
    /// An older copy was held: this one replaced it.
    Replaced,
    /// This exact copy is held already.
    AlreadyHeld,
    /// A copy of a higher version is held, and stays.
    HeldNewer,
    /// A copy of the same version under another ciphertext is held, and stays.
    HeldConflicting,
    /// An older copy the person chose explicitly is held, and stays for the restore.
    HeldChosen,
}

impl AccountBackupOffer {
    /// Whether the offered copy is the one the journal holds now because of this offer.
    #[must_use]
    pub const fn journaled(self) -> bool {
        matches!(self, Self::Started | Self::Replaced)
    }
}

pub struct AccountBackupAdoptionRepository<'store> {
    store: &'store Store,
}

/// Settings requires its own explicit authorization. Restore is tied to the words attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BackupDecisionMode {
    Settings,
    Restore {
        source: RestoreAttemptSource,
        defer: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BackupSettingsDisposition {
    KeepLocal,
    ApplyReviewed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BackupDecisionIntent {
    Current,
    ConfirmOlder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct CopyIdentity {
    version: AccountBackupVersion,
    hash: [u8; 32],
    chosen: bool,
    begun: bool,
    file_hash: [u8; 32],
}

impl From<&PendingAccountBackupAdoption> for CopyIdentity {
    fn from(pending: &PendingAccountBackupAdoption) -> Self {
        Self {
            version: pending.backup_version,
            hash: pending.ciphertext_hash,
            chosen: pending.chosen,
            begun: pending.begun,
            file_hash: *blake3::hash(pending.blob()).as_bytes(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DecisionContext {
    device: DeviceId,
    generation: u32,
    attempt_generation: u64,
    window: Option<RestoreBackupSearchWindow>,
    attempt: Option<RestoreAttempt>,
    signed: Option<crate::OwnAccountBackupSignedFloor>,
    adopted: Option<AccountBackupVersion>,
    anchor: Option<AccountBackupVersion>,
    revision: u64,
    held: Option<CopyIdentity>,
    decision_digest: Option<[u8; 32]>,
    selected_floor: Option<AccountBackupVersion>,
}

/// Opaque Store review to pass back after the caller has presented this exact copy and its floors.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReviewedBackupDecision {
    owner: AccountId,
    copy: CopyIdentity,
    context: DecisionContext,
    mode: BackupDecisionMode,
    intent: BackupDecisionIntent,
    settings: BackupSettingsDisposition,
    history: [u8; 32],
    nonce: [u8; 16],
}

pub struct ResumableBackupDecision {
    pub pending: PendingAccountBackupAdoption,
    pub review: Option<ReviewedBackupDecision>,
    pub settings: BackupSettingsDisposition,
    pub history: Vec<Vec<u8>>,
}

impl ReviewedBackupDecision {
    pub fn version(&self) -> AccountBackupVersion {
        self.copy.version
    }

    pub fn ciphertext_hash(&self) -> [u8; 32] {
        self.copy.hash
    }

    pub fn newest_known(&self) -> Option<AccountBackupVersion> {
        self.context
            .signed
            .map(|floor| floor.version)
            .max(self.context.adopted)
            .max(self.context.anchor)
            .max(self.context.selected_floor)
            .max(self.context.held.map(|held| held.version))
    }

    fn attempt_prefix(&self, prefix: &[u8]) -> Vec<u8> {
        let context = self.context;
        [
            prefix,
            self.owner.as_bytes().as_slice(),
            context.device.as_bytes().as_slice(),
            &context.generation.to_be_bytes(),
            &context.attempt_generation.to_be_bytes(),
            &context
                .window
                .map_or(0, |window| window.opened_ms)
                .to_be_bytes(),
            &[u8::from(matches!(
                self.mode,
                BackupDecisionMode::Restore { .. }
            ))],
        ]
        .concat()
    }

    fn key(&self) -> Vec<u8> {
        [
            self.attempt_prefix(b"decision/1/").as_slice(),
            &self.copy.hash,
            &self.nonce,
        ]
        .concat()
    }

    fn anchor_key(&self) -> Vec<u8> {
        self.attempt_prefix(b"decision-anchor/1/")
    }

    fn encode(&self) -> Result<Vec<u8>, StoreError> {
        postcard::to_allocvec(&(1_u8, self)).map_err(|_| StoreError::Corrupt("backup decision"))
    }

    fn decode(bytes: &[u8]) -> Result<Self, StoreError> {
        if bytes.len() > 1024 {
            return Err(StoreError::Corrupt("backup decision"));
        }
        let ((version, review), tail) = postcard::take_from_bytes::<(u8, Self)>(bytes)
            .map_err(|_| StoreError::Corrupt("backup decision"))?;
        if version != 1 || !tail.is_empty() {
            return Err(StoreError::Corrupt("backup decision"));
        }
        Ok(review)
    }

    pub fn settings_disposition(&self) -> BackupSettingsDisposition {
        self.settings
    }
}
fn encode_version(row: &mut Vec<u8>, version: AccountBackupVersion) {
    row.extend_from_slice(&version.counter.to_be_bytes());
    row.extend_from_slice(version.author_device_id.as_bytes());
}

fn decode_version(row: &[u8]) -> Result<AccountBackupVersion, StoreError> {
    if let Ok(bytes) = <&[u8; 40]>::try_from(row) {
        let (counter, device) = bytes.split_at(8);
        return Ok(AccountBackupVersion {
            counter: u64::from_be_bytes(
                counter
                    .try_into()
                    .map_err(|_| StoreError::Corrupt("backup version"))?,
            ),
            author_device_id: DeviceId::from_bytes(
                device
                    .try_into()
                    .map_err(|_| StoreError::Corrupt("backup device"))?,
            ),
        });
    }
    Err(StoreError::Corrupt("restore backup anchor"))
}

fn history_digest(parts: &[Vec<u8>]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    for part in parts {
        hash.update(blake3::hash(part).as_bytes());
    }
    *hash.finalize().as_bytes()
}

pub(crate) fn active_key(owner: AccountId) -> Vec<u8> {
    [b"active-decision/1/".as_slice(), owner.as_bytes()].concat()
}

fn active_decision(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: AccountId,
) -> Result<Option<(ReviewedBackupDecision, [u8; 32])>, AccountBackupAdoptionError> {
    let Some(key) = table.get(active_key(owner).as_slice())? else {
        return Ok(None);
    };
    let row = table
        .get(key.value())?
        .ok_or(StoreError::Corrupt("missing backup decision"))?;
    let decision = ReviewedBackupDecision::decode(row.value())?;
    if decision.owner != owner || key.value() != decision.key().as_slice() {
        return Err(StoreError::Corrupt("active backup decision").into());
    }
    Ok(Some((decision, *blake3::hash(row.value()).as_bytes())))
}

impl AccountBackupAdoptionRepository<'_> {
    /// Captures the exact state that admission will compare, including the proposed history.
    pub fn review_decision(
        &self,
        owner: AccountId,
        blob: &[u8],
        history: &[Vec<u8>],
        mode: BackupDecisionMode,
        intent: BackupDecisionIntent,
        settings: BackupSettingsDisposition,
    ) -> Result<ReviewedBackupDecision, AccountBackupAdoptionError> {
        let (copy, _) = prepare(owner, blob, NEWEST_ROW_KIND)?;
        let mut nonce = [0; 16];
        OsEntropy
            .fill(&mut nonce)
            .map_err(|_| AccountBackupAdoptionError::DecisionEntropy)?;
        let history = history_digest(history);
        let write = crate::durable_write(&self.store.database())?;
        let mut review = ReviewedBackupDecision {
            owner,
            copy: CopyIdentity::from(&copy),
            context: self.decision_context(&write, owner, mode)?,
            mode,
            intent,
            settings,
            history,
            nonce,
        };
        review.context.anchor = self.read_anchor(&write, &review)?;
        write.abort()?;
        Ok(review)
    }

    fn read_anchor(
        &self,
        write: &redb::WriteTransaction,
        review: &ReviewedBackupDecision,
    ) -> Result<Option<AccountBackupVersion>, AccountBackupAdoptionError> {
        let table = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        table
            .get(review.anchor_key().as_slice())?
            .map(|row| decode_version(row.value()))
            .transpose()
            .map_err(Into::into)
    }

    /// Records the external, verified floor in the same writer domain as admission.
    pub fn raise_decision_anchor(
        &self,
        review: &ReviewedBackupDecision,
        version: AccountBackupVersion,
    ) -> Result<(), AccountBackupAdoptionError> {
        let write = crate::durable_write(&self.store.database())?;
        let context = self.decision_context(&write, review.owner, review.mode)?;
        if context.device != review.context.device
            || context.generation != review.context.generation
            || context.attempt_generation != review.context.attempt_generation
            || context.window.map(|window| window.opened_ms)
                != review.context.window.map(|window| window.opened_ms)
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        if self
            .read_anchor(&write, review)?
            .is_none_or(|old| version > old)
        {
            let mut row = Vec::with_capacity(40);
            encode_version(&mut row, version);
            let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            search.insert(review.anchor_key().as_slice(), row.as_slice())?;
            if matches!(review.mode, BackupDecisionMode::Restore { .. }) {
                crate::restore_backup_search::index_restore_decision(&mut search, &review.key())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    fn decision_context(
        &self,
        write: &redb::WriteTransaction,
        owner: AccountId,
        mode: BackupDecisionMode,
    ) -> Result<DecisionContext, AccountBackupAdoptionError> {
        let installed = crate::identity_init::current_identity_marker(self.store)?;
        let restore = if matches!(mode, BackupDecisionMode::Restore { .. }) {
            self.store.pending_account_restore()?
        } else {
            None
        };
        let (bound_owner, device, generation) = if let Some(identity) = installed {
            (
                identity.account_id(),
                identity.device_id(),
                identity.device_generation(),
            )
        } else if let Some(pending) = &restore {
            (
                pending.account_id,
                pending.device_id,
                pending.device_generation,
            )
        } else {
            return Err(AccountBackupAdoptionError::Changed);
        };
        if bound_owner != owner {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let (window, attempt) = if matches!(mode, BackupDecisionMode::Restore { .. }) {
            window_and_attempt(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?)?
        } else {
            (None, None)
        };
        let versions = crate::own_account_backup_versions::read_state(
            &write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?,
            owner,
        )
        .map_err(|error| match error {
            crate::OwnAccountBackupVersionError::Store(error) => error,
            _ => StoreError::Corrupt("own backup versions"),
        })?;
        let table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
        let row = table.get(owner.as_bytes().as_slice())?;
        let held = decode_held(owner, row.as_ref().map(|row| row.value()))?;
        let active = active_decision(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?;
        Ok(DecisionContext {
            device,
            generation,
            attempt_generation: restore.map_or(0, |pending| pending.attempt_generation),
            window,
            attempt,
            signed: versions.signed_floor,
            adopted: versions.adopted_floor,
            anchor: None,
            revision: crate::account_evidence::revision_in_write(write, owner)?,
            held: held.as_ref().map(CopyIdentity::from),
            decision_digest: active.as_ref().map(|(_, digest)| *digest),
            selected_floor: active
                .as_ref()
                .and_then(|(review, _)| review.newest_known()),
        })
    }

    /// Commits a reviewed file selection together with its ordered history, even when empty.
    /// Preview the selected row again to obtain a begin token.
    pub fn select_reviewed(
        &self,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        self.commit_reviewed(review, blob, history, now_ms, false)
    }

    /// Admits exactly the reviewed state/settings/history in one durable writer.
    pub fn begin_reviewed(
        &self,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        self.commit_reviewed(review, blob, history, now_ms, true)
    }

    fn commit_reviewed(
        &self,
        review: &ReviewedBackupDecision,
        blob: &[u8],
        history: &[Vec<u8>],
        now_ms: u64,
        begin: bool,
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        let mut chosen = review.intent == BackupDecisionIntent::ConfirmOlder;
        let held = review.context.held;
        if held.is_some_and(|held| held.hash == review.copy.hash) {
            chosen |= held.is_some_and(|held| held.chosen);
        }
        let kind = match (chosen, begin) {
            (false, false) => NEWEST_ROW_KIND,
            (true, false) => CHOSEN_ROW_KIND,
            (false, true) => BEGUN_ROW_KIND,
            (true, true) => CHOSEN_BEGUN_ROW_KIND,
        };
        let (copy, row) = prepare(review.owner, blob, kind)?;
        if copy.ciphertext_hash != review.copy.hash
            || copy.backup_version != review.copy.version
            || blake3::hash(blob).as_bytes() != &review.copy.file_hash
            || history_digest(history) != review.history
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let write = crate::durable_write(&self.store.database())?;
        let mut context = self.decision_context(&write, review.owner, review.mode)?;
        context.anchor = self.read_anchor(&write, review)?;
        if context != review.context || held.is_some_and(|held| held.begun) {
            return Err(AccountBackupAdoptionError::Changed);
        }
        if let BackupDecisionMode::Restore { source, defer } = review.mode {
            let permitted = context.window.is_some_and(|window| {
                !window.skipped
                    && now_ms < window.until_ms
                    && context.attempt.is_none_or(|attempt| {
                        attempt.opened_ms == window.opened_ms
                            && !attempt.settled
                            && attempt.source.is_none_or(|current| current == source)
                    })
            });
            if !permitted || (begin && defer) || source == RestoreAttemptSource::Empty {
                return Err(AccountBackupAdoptionError::Changed);
            }
        }
        let older = review
            .newest_known()
            .is_some_and(|floor| floor > copy.backup_version);
        let conflict = context.signed.is_some_and(|floor| {
            floor.version == copy.backup_version && floor.ciphertext_hash != copy.ciphertext_hash
        }) || held.is_some_and(|held| {
            held.version == copy.backup_version && held.hash != copy.ciphertext_hash
        });
        if conflict
            || (older && review.intent != BackupDecisionIntent::ConfirmOlder)
            || (older && review.settings == BackupSettingsDisposition::ApplyReviewed)
            || (held.is_some_and(|held| held.chosen && held.hash != copy.ciphertext_hash)
                && matches!(
                    review.mode,
                    BackupDecisionMode::Restore {
                        source: RestoreAttemptSource::Friend,
                        ..
                    }
                ))
        {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let decision_key = review.key();
        {
            let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let active = active_key(review.owner);
            if begin
                && matches!(review.mode, BackupDecisionMode::Restore { .. })
                && let Some((prior, _)) = active_decision(&search, review.owner)?
                && prior.copy.hash == review.copy.hash
                && (prior.history != review.history || prior.settings != review.settings)
            {
                return Err(AccountBackupAdoptionError::Changed);
            }
            let prior = search
                .get(active.as_slice())?
                .map(|value| value.value().to_vec());
            if let Some(prior) = prior {
                crate::restore_backup_search::remove_decision(&mut search, &prior, review.owner)?;
            }
            search.insert(decision_key.as_slice(), review.encode()?.as_slice())?;
            search.insert(active.as_slice(), decision_key.as_slice())?;
            if matches!(review.mode, BackupDecisionMode::Restore { .. }) {
                crate::restore_backup_search::index_restore_decision(&mut search, &decision_key)?;
            }
            crate::restore_backup_search::stage_decision_history(
                &mut search,
                &decision_key,
                history,
            )?;
        }
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?
            .insert(review.owner.as_bytes().as_slice(), row.as_slice())?;
        #[cfg(test)]
        if FAIL_BEFORE_DECISION_COMMIT.with(|fail| fail.replace(false)) {
            return Err(StoreError::IdentityInitConflict.into());
        }
        write.commit()?;
        Ok(copy)
    }

    /// Reopens an interrupted adoption from its exact file and associated history. A legacy
    /// begun row permits record recovery with local settings and no unbound history.
    pub fn resume_decision(
        &self,
        owner: AccountId,
    ) -> Result<Option<ResumableBackupDecision>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let adoptions = read.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
        let row = adoptions.get(owner.as_bytes().as_slice())?;
        let Some(pending) = decode_held(owner, row.as_ref().map(|row| row.value()))?
            .filter(PendingAccountBackupAdoption::begun)
        else {
            return Ok(None);
        };
        let search = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let Some((review, _)) = active_decision(&search, owner)? else {
            return Ok(Some(ResumableBackupDecision {
                pending,
                review: None,
                settings: BackupSettingsDisposition::KeepLocal,
                history: Vec::new(),
            }));
        };
        if review.copy.hash != pending.ciphertext_hash
            || review.copy.version != pending.backup_version
            || blake3::hash(pending.blob()).as_bytes() != &review.copy.file_hash
        {
            return Err(StoreError::Corrupt("backup decision copy").into());
        }
        let history = crate::restore_backup_search::decision_history(&search, &review.key())?;
        if history_digest(&history) != review.history {
            return Err(StoreError::Corrupt("reviewed backup history").into());
        }
        Ok(Some(ResumableBackupDecision {
            pending,
            settings: review.settings,
            review: Some(review),
            history,
        }))
    }

    /// Returns history only while it belongs to these exact reviewed bytes and disposition.
    pub fn reviewed_history(
        &self,
        review: &ReviewedBackupDecision,
    ) -> Result<Option<Vec<Vec<u8>>>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let search = read.open_table(schema::RESTORE_BACKUP_SEARCH)?;
        let key = review.key();
        let encoded = review.encode()?;
        if !search
            .get(active_key(review.owner).as_slice())?
            .is_some_and(|active| active.value() == key)
            || !search
                .get(key.as_slice())?
                .is_some_and(|value| value.value() == encoded.as_slice())
        {
            return Ok(None);
        }
        let parts = crate::restore_backup_search::decision_history(&search, &key)?;
        if history_digest(&parts) != review.history {
            return Err(StoreError::Corrupt("reviewed backup history").into());
        }
        Ok(Some(parts))
    }

    pub fn finish_reviewed(
        &self,
        review: &ReviewedBackupDecision,
    ) -> Result<bool, AccountBackupAdoptionError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
            let key = review.key();
            let encoded = review.encode()?;
            let active = active_key(review.owner);
            if !search
                .get(active.as_slice())?
                .is_some_and(|value| value.value() == key)
                || !search
                    .get(key.as_slice())?
                    .is_some_and(|value| value.value() == encoded.as_slice())
            {
                return Ok(false);
            }
            let mut adoptions = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = adoptions.get(review.owner.as_bytes().as_slice())?;
            let held = decode_held(review.owner, row.as_ref().map(|row| row.value()))?;
            drop(row);
            if !held.is_some_and(|held| {
                held.begun
                    && held.ciphertext_hash == review.copy.hash
                    && held.backup_version == review.copy.version
                    && blake3::hash(held.blob()).as_bytes() == &review.copy.file_hash
            }) {
                return Ok(false);
            }
            adoptions.remove(review.owner.as_bytes().as_slice())?;
            if let BackupDecisionMode::Restore { source, .. } = review.mode
                && let Some(window) = review.context.window
            {
                crate::restore_backup_search::settle_decision_attempt(
                    &mut search,
                    window.opened_ms,
                    source,
                )?;
            }
            crate::restore_backup_search::remove_decision(&mut search, &key, review.owner)?;
            search.remove(active.as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }
}

impl Store {
    pub fn account_backup_adoptions(&self) -> AccountBackupAdoptionRepository<'_> {
        AccountBackupAdoptionRepository { store: self }
    }
}

impl AccountBackupAdoptionRepository<'_> {
    /// The unfinished adoption of `owner`, if any.
    pub fn pending(
        &self,
        owner: AccountId,
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
        let Some(row) = table.get(owner.as_bytes().as_slice())? else {
            return Ok(None);
        };
        decode_held(owner, Some(row.value()))
    }

    /// Durably records the exact file of an adoption before any record is merged. Default
    /// restore selection uses `offer`; deliberate older selection uses the warned-row CAS.
    /// The file must verify as `owner`'s root-signed backup. A strictly newer held row, or a
    /// row the person chose, is never replaced.
    pub fn begin(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<PendingAccountBackupAdoption, AccountBackupAdoptionError> {
        let (mut pending, mut value) = prepare(owner, blob, BEGUN_ROW_KIND)?;
        let write = crate::durable_write(&self.store.database())?;
        if active_decision(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?.is_some() {
            return Err(AccountBackupAdoptionError::Changed);
        }
        let (allowed, chosen) = {
            let mut table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = table.get(owner.as_bytes().as_slice())?;
            let held = decode_held(owner, row.as_ref().map(|row| row.value()))?;
            drop(row);
            let (allowed, chosen) = match held {
                None => (true, false),
                Some(held) if held.blob() == blob => (true, held.chosen),
                Some(held) => (
                    !held.begun && !held.chosen && held.backup_version < pending.backup_version,
                    false,
                ),
            };
            if allowed {
                if chosen {
                    value[..2].copy_from_slice(&CHOSEN_BEGUN_ROW_KIND.to_be_bytes());
                }
                table.insert(owner.as_bytes().as_slice(), value.as_slice())?;
            }
            (allowed, chosen)
        };
        if !allowed {
            write.abort()?;
            return Err(AccountBackupAdoptionError::Superseded);
        }
        write.commit()?;
        pending.chosen = chosen;
        Ok(pending)
    }

    /// Records `blob` as the begun adoption only while the journal still holds the exact copy
    /// this caller read. A row that changed -- a newer offer or a person's choice -- is left
    /// alone and reads as `None`, so the caller can switch to the current row instead of
    /// installing an older copy. A chosen row keeps its chosen flag while begun.
    pub fn begin_if_current(
        &self,
        owner: AccountId,
        blob: &[u8],
        expected_ciphertext_hash: [u8; 32],
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let (mut pending, mut value) = prepare(owner, blob, BEGUN_ROW_KIND)?;
        let write = crate::durable_write(&self.store.database())?;
        if active_decision(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?.is_some() {
            return Ok(None);
        }
        let (window, _) = window_and_attempt(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?)?;
        let skipped = window.is_some_and(|window| window.skipped);
        let (matched, chosen) = {
            let mut table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = table.get(owner.as_bytes().as_slice())?;
            let held = decode_held(owner, row.as_ref().map(|row| row.value()))?;
            drop(row);
            let matched = pending.ciphertext_hash == expected_ciphertext_hash
                && held
                    .as_ref()
                    .is_some_and(|held| held.blob() == blob && (!skipped || held.begun));
            let chosen = matched && held.is_some_and(|held| held.chosen);
            if matched {
                if chosen {
                    value[..2].copy_from_slice(&CHOSEN_BEGUN_ROW_KIND.to_be_bytes());
                }
                table.insert(owner.as_bytes().as_slice(), value.as_slice())?;
            }
            (matched, chosen)
        };
        if !matched {
            write.abort()?;
            return Ok(None);
        }
        write.commit()?;
        pending.chosen = chosen;
        Ok(Some(pending))
    }

    /// An explicitly confirmed older local file replaces only the exact copy shown in the
    /// warning. A concurrent newer offer, completed adoption or conflicting copy invalidates
    /// that confirmation. The chosen copy then stands for the restore: `offer` keeps it against
    /// newer copies, and only the person's own next `pick` replaces it. This changes only the
    /// local pending journal, never a friend's copy.
    pub fn confirm_older_selection(
        &self,
        owner: AccountId,
        expected_ciphertext_hash: [u8; 32],
        blob: &[u8],
    ) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
        let (selected, value) = prepare(owner, blob, CHOSEN_ROW_KIND)?;
        let write = crate::durable_write(&self.store.database())?;
        if active_decision(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?.is_some() {
            return Ok(None);
        }
        let replaced = {
            let mut table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = table.get(owner.as_bytes().as_slice())?;
            let held = decode_held(owner, row.as_ref().map(|row| row.value()))?;
            drop(row);
            let matches = held.is_some_and(|held| {
                !held.begun
                    && held.ciphertext_hash == expected_ciphertext_hash
                    && selected.backup_version < held.backup_version
            });
            if matches {
                table.insert(owner.as_bytes().as_slice(), value.as_slice())?;
            }
            matches
        };
        if replaced {
            write.commit()?;
            Ok(Some(selected))
        } else {
            write.abort()?;
            Ok(None)
        }
    }

    /// A copy of `owner`'s backup a friend served during a restore: journaled only over no
    /// readable row or an older one, as the newest valid copy wins, and never over an older copy
    /// the person chose explicitly. The held row is read and replaced in one write transaction,
    /// so concurrent offers keep the newest copy whatever order they commit in. The same version
    /// under another ciphertext never replaces the held copy. The file must verify as `owner`'s
    /// root-signed backup.
    pub fn offer(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<AccountBackupOffer, AccountBackupAdoptionError> {
        self.journal_newest(owner, blob, true)
    }

    /// A restore file the person picked: the newest valid copy wins as with [`Self::offer`],
    /// and a newer pick also replaces an older copy the person chose earlier -- the pick is the
    /// person's new choice. An older pick keeps the held copy; its warning then offers
    /// [`Self::confirm_older_selection`].
    pub fn pick(
        &self,
        owner: AccountId,
        blob: &[u8],
    ) -> Result<AccountBackupOffer, AccountBackupAdoptionError> {
        self.journal_newest(owner, blob, false)
    }

    fn journal_newest(
        &self,
        owner: AccountId,
        blob: &[u8],
        keep_chosen: bool,
    ) -> Result<AccountBackupOffer, AccountBackupAdoptionError> {
        let (offered, value) = prepare(owner, blob, NEWEST_ROW_KIND)?;
        let write = crate::durable_write(&self.store.database())?;
        let reviewed =
            active_decision(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?.is_some();
        let outcome = {
            let mut table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = table.get(owner.as_bytes().as_slice())?;
            let held = decode_held(owner, row.as_ref().map(|row| row.value()))?;
            drop(row);
            let outcome = match held {
                None => AccountBackupOffer::Started,
                Some(held) if held.begun || reviewed => {
                    if held.ciphertext_hash == offered.ciphertext_hash {
                        AccountBackupOffer::AlreadyHeld
                    } else {
                        if keep_chosen && held.backup_version < offered.backup_version {
                            crate::restore_backup_search::keep_found_in_write(
                                &write,
                                offered.ciphertext_hash,
                                offered.blob(),
                            )?;
                        }
                        AccountBackupOffer::HeldChosen
                    }
                }
                Some(held) if held.chosen && keep_chosen => {
                    if held.ciphertext_hash == offered.ciphertext_hash {
                        AccountBackupOffer::AlreadyHeld
                    } else {
                        AccountBackupOffer::HeldChosen
                    }
                }
                Some(held) if held.backup_version < offered.backup_version => {
                    AccountBackupOffer::Replaced
                }
                Some(held) if held.backup_version > offered.backup_version => {
                    AccountBackupOffer::HeldNewer
                }
                Some(held) if held.ciphertext_hash == offered.ciphertext_hash => {
                    AccountBackupOffer::AlreadyHeld
                }
                Some(_) => AccountBackupOffer::HeldConflicting,
            };
            if outcome.journaled() {
                table.insert(owner.as_bytes().as_slice(), value.as_slice())?;
            }
            outcome
        };
        if outcome.journaled() || outcome == AccountBackupOffer::HeldChosen {
            write.commit()?;
        } else {
            write.abort()?;
        }
        Ok(outcome)
    }

    /// Ends the adoption of the file with `ciphertext_hash`. A row of another file -- a newer
    /// import that replaced it meanwhile -- stays. Returns whether a row was removed.
    pub fn finish(
        &self,
        owner: AccountId,
        ciphertext_hash: [u8; 32],
    ) -> Result<bool, AccountBackupAdoptionError> {
        let write = crate::durable_write(&self.store.database())?;
        if active_decision(&write.open_table(schema::RESTORE_BACKUP_SEARCH)?, owner)?.is_some() {
            return Ok(false);
        }
        let removed = {
            let mut table = write.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?;
            let row = table.get(owner.as_bytes().as_slice())?;
            let matches = decode_held(owner, row.as_ref().map(|row| row.value()))?
                .is_some_and(|pending| pending.begun && pending.ciphertext_hash == ciphertext_hash);
            drop(row);
            if matches {
                table.remove(owner.as_bytes().as_slice())?;
            }
            matches
        };
        write.commit()?;
        Ok(removed)
    }
}

fn decode_held(
    owner: AccountId,
    row: Option<&[u8]>,
) -> Result<Option<PendingAccountBackupAdoption>, AccountBackupAdoptionError> {
    row.map(|bytes| decode(owner, bytes).ok_or(StoreError::Corrupt("backup adoption")))
        .transpose()
        .map_err(Into::into)
}

pub(crate) fn begun_row(owner: AccountId, row: &[u8]) -> Result<bool, StoreError> {
    decode(owner, row)
        .map(|pending| pending.begun)
        .ok_or(StoreError::Corrupt("backup adoption"))
}

/// Verifies `blob` as `owner`'s backup and encodes its journal row in `kind`, before any
/// transaction.
fn prepare(
    owner: AccountId,
    blob: &[u8],
    kind: u16,
) -> Result<(PendingAccountBackupAdoption, Vec<u8>), AccountBackupAdoptionError> {
    let verified =
        verify_account_backup(blob, owner).map_err(|_| AccountBackupAdoptionError::Unverified)?;
    let unsigned = &verified.envelope().unsigned;
    let pending = PendingAccountBackupAdoption {
        backup_version: unsigned.metadata.backup_version,
        ciphertext_hash: unsigned.ciphertext_hash,
        blob: blob.to_vec(),
        chosen: matches!(kind, CHOSEN_ROW_KIND | CHOSEN_BEGUN_ROW_KIND),
        begun: matches!(kind, BEGUN_ROW_KIND | CHOSEN_BEGUN_ROW_KIND),
    };
    let mut value = Vec::with_capacity(HEADER_BYTES + blob.len());
    value.extend_from_slice(&kind.to_be_bytes());
    value.extend_from_slice(&pending.backup_version.counter.to_be_bytes());
    value.extend_from_slice(pending.backup_version.author_device_id.as_bytes());
    value.extend_from_slice(&pending.ciphertext_hash);
    value.extend_from_slice(blob);
    Ok((pending, value))
}

fn decode(owner: AccountId, bytes: &[u8]) -> Option<PendingAccountBackupAdoption> {
    if bytes.len() <= HEADER_BYTES {
        return None;
    }
    let (chosen, begun) = match u16::from_be_bytes([bytes[0], bytes[1]]) {
        NEWEST_ROW_KIND => (false, false),
        CHOSEN_ROW_KIND => (true, false),
        BEGUN_ROW_KIND => (false, true),
        CHOSEN_BEGUN_ROW_KIND => (true, true),
        _ => return None,
    };
    let blob = &bytes[HEADER_BYTES..];
    let verified = verify_account_backup(blob, owner).ok()?;
    let unsigned = &verified.envelope().unsigned;
    let counter = u64::from_be_bytes(bytes[2..10].try_into().ok()?);
    let device: [u8; 32] = bytes[10..42].try_into().ok()?;
    let hash: [u8; 32] = bytes[42..74].try_into().ok()?;
    if unsigned.metadata.backup_version.counter != counter
        || unsigned.metadata.backup_version.author_device_id.as_bytes() != &device
        || unsigned.ciphertext_hash != hash
    {
        return None;
    }
    Some(PendingAccountBackupAdoption {
        backup_version: unsigned.metadata.backup_version,
        ciphertext_hash: hash,
        blob: blob.to_vec(),
        chosen,
        begun,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_backup_test_vectors::{BASE, CONFLICT, NEXT, TIE, hex_blob, owner};

    fn held(store: &Store) -> Option<Vec<u8>> {
        store
            .account_backup_adoptions()
            .pending(owner())
            .unwrap()
            .map(|pending| pending.blob().to_vec())
    }

    /// BE-08: an older copy offered after a newer one -- the order two concurrent restore
    /// offers can commit in -- never replaces it, after a reopen too; a newer copy always does.
    #[test]
    fn offers_keep_the_newest_copy_in_any_commit_order_and_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        {
            let store = Store::open(Some(dir.path())).unwrap();
            let offers = store.account_backup_adoptions();
            assert_eq!(
                offers.offer(owner(), &next).unwrap(),
                AccountBackupOffer::Started
            );
            for older in [&base, &tie] {
                assert_eq!(
                    offers.offer(owner(), older).unwrap(),
                    AccountBackupOffer::HeldNewer
                );
            }
            assert_eq!(held(&store), Some(next.clone()));
        }
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(held(&store), Some(next.clone()));

        // The other order: each newer version replaces the held one. The same counter by a
        // higher device id is a higher version.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let offers = store.account_backup_adoptions();
        assert_eq!(
            offers.offer(owner(), &base).unwrap(),
            AccountBackupOffer::Started
        );
        for newer in [&tie, &next] {
            assert_eq!(
                offers.offer(owner(), newer).unwrap(),
                AccountBackupOffer::Replaced
            );
            assert_eq!(held(&store).as_ref(), Some(newer));
        }
    }

    /// BE-08: the same copy again is already held; the same version under another ciphertext,
    /// a file of another owner and a damaged row are each handled without losing the newest.
    #[test]
    fn offers_of_equal_conflicting_and_foreign_copies_keep_the_held_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let offers = store.account_backup_adoptions();
        let (base, conflict) = (hex_blob(BASE), hex_blob(CONFLICT));
        assert_eq!(
            offers.offer(owner(), &base).unwrap(),
            AccountBackupOffer::Started
        );
        assert_eq!(
            offers.offer(owner(), &base).unwrap(),
            AccountBackupOffer::AlreadyHeld
        );
        assert_eq!(
            offers.offer(owner(), &conflict).unwrap(),
            AccountBackupOffer::HeldConflicting
        );
        assert_eq!(held(&store), Some(base.clone()));
        let other = AccountId::from_bytes([9; 32]);
        assert!(matches!(
            offers.offer(other, &base),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        assert_eq!(offers.pending(other).unwrap(), None);
        assert_eq!(held(&store), Some(base.clone()));

        // A damaged row keeps its exact bytes for repair.
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .unwrap()
            .insert(owner().as_bytes().as_slice(), &[0, 1, 2][..])
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            offers.offer(owner(), &conflict),
            Err(AccountBackupAdoptionError::Store(StoreError::Corrupt(_)))
        ));
    }

    /// The manual-import path may not bypass the newest-copy rule by calling `begin` directly:
    /// a strictly newer held row stands. A later offer still compares against the held row.
    #[test]
    fn a_direct_begin_never_replaces_a_newer_held_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Started
        );
        assert!(matches!(
            adoptions.begin(owner(), &base),
            Err(AccountBackupAdoptionError::Superseded)
        ));
        assert_eq!(held(&store), Some(next.clone()));
        assert_eq!(
            adoptions.offer(owner(), &base).unwrap(),
            AccountBackupOffer::HeldNewer
        );
        assert_eq!(
            adoptions.offer(owner(), &tie).unwrap(),
            AccountBackupOffer::HeldNewer
        );
        assert_eq!(held(&store), Some(next));
    }

    /// HUNT-sync-backup-4: the install's journal write is a CAS on the copy it read. A newer
    /// row that arrived meanwhile is left in place and the caller gets `None`.
    #[test]
    fn begin_if_current_never_replaces_a_row_that_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        let (base, next) = (hex_blob(BASE), hex_blob(NEXT));
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Started
        );
        let expected = adoptions.pending(owner()).unwrap().unwrap();
        assert_eq!(
            adoptions
                .begin_if_current(owner(), &base, expected.ciphertext_hash)
                .unwrap(),
            None
        );
        assert_eq!(held(&store), Some(next.clone()));
        assert_eq!(
            adoptions
                .begin_if_current(owner(), &next, expected.ciphertext_hash)
                .unwrap()
                .map(|pending| pending.ciphertext_hash),
            Some(expected.ciphertext_hash),
            "the current copy's own CAS succeeds"
        );
    }

    /// HIGH-1: the person-chosen copy itself may begin; anything else over a chosen row may
    /// not, even a newer offer.
    #[test]
    fn begin_of_the_chosen_copy_succeeds_but_not_another_over_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Started
        );
        let shown = adoptions.pending(owner()).unwrap().unwrap();
        let chosen = adoptions
            .confirm_older_selection(owner(), shown.ciphertext_hash, &base)
            .unwrap()
            .unwrap();
        assert!(chosen.chosen());
        let begun = adoptions.begin(owner(), &base).unwrap();
        assert!(begun.chosen() && begun.begun(), "the chosen flag survives");
        assert_eq!(held(&store), Some(base.clone()));
        assert!(matches!(
            adoptions.begin(owner(), &tie),
            Err(AccountBackupAdoptionError::Superseded)
        ));
        assert_eq!(held(&store), Some(base));
    }

    /// MEDIUM-5: beginning the install of a chosen copy must not drop its chosen flag, so a
    /// newer friend offer arriving during the install still cannot replace it.
    #[test]
    fn a_chosen_copy_stays_chosen_when_its_install_begins() {
        let dir = tempfile::tempdir().unwrap();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        {
            let store = Store::open(Some(dir.path())).unwrap();
            let adoptions = store.account_backup_adoptions();
            assert_eq!(
                adoptions.offer(owner(), &tie).unwrap(),
                AccountBackupOffer::Started
            );
            let shown = adoptions.pending(owner()).unwrap().unwrap();
            let chosen = adoptions
                .confirm_older_selection(owner(), shown.ciphertext_hash, &base)
                .unwrap()
                .unwrap();
            let begun = adoptions
                .begin_if_current(owner(), &base, chosen.ciphertext_hash)
                .unwrap()
                .unwrap();
            assert!(begun.chosen() && begun.begun());
            assert_eq!(
                adoptions.offer(owner(), &next).unwrap(),
                AccountBackupOffer::HeldChosen,
                "the begun chosen copy still stands against a newer offer"
            );
            assert_eq!(held(&store), Some(base.clone()));
        }
        let store = Store::open(Some(dir.path())).unwrap();
        let pending = store
            .account_backup_adoptions()
            .pending(owner())
            .unwrap()
            .unwrap();
        assert!(
            pending.chosen() && pending.begun(),
            "the chosen+begun row survives a restart"
        );
        assert_eq!(pending.blob(), base.as_slice());
    }

    /// LOW-4: `begin` verifies and copies the file once, then patches the kind prefix. The
    /// stored row is byte-for-byte what the two-prepare path wrote, and beginning the same copy
    /// again leaves it unchanged.
    #[test]
    fn begin_stores_one_prepared_row_and_leaves_it_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        let (base, next) = (hex_blob(BASE), hex_blob(NEXT));
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Started
        );
        let shown = adoptions.pending(owner()).unwrap().unwrap();
        adoptions
            .confirm_older_selection(owner(), shown.ciphertext_hash, &base)
            .unwrap()
            .unwrap();
        let pending = adoptions.begin(owner(), &base).unwrap();
        assert!(pending.chosen() && pending.begun());
        let mut expected = Vec::new();
        expected.extend_from_slice(&CHOSEN_BEGUN_ROW_KIND.to_be_bytes());
        expected.extend_from_slice(&pending.backup_version.counter.to_be_bytes());
        expected.extend_from_slice(pending.backup_version.author_device_id.as_bytes());
        expected.extend_from_slice(&pending.ciphertext_hash);
        expected.extend_from_slice(&base);
        let stored = |store: &Store| {
            let read = store.database().begin_read().unwrap();
            let table = read.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS).unwrap();
            table
                .get(owner().as_bytes().as_slice())
                .unwrap()
                .unwrap()
                .value()
                .to_vec()
        };
        assert_eq!(
            stored(&store),
            expected,
            "the prepared row is stored with only its kind prefix patched"
        );
        adoptions.begin(owner(), &base).unwrap();
        assert_eq!(
            stored(&store),
            expected,
            "beginning the same copy again leaves the stored row unchanged"
        );
    }

    /// A warned, confirmed older choice stands for its restore: a newer or a still newer copy a
    /// friend serves is kept out, after a reopen too. The person's own newer pick replaces the
    /// choice, and friends' newer copies replace that pick again.
    #[test]
    fn a_confirmed_older_choice_stands_against_offers_until_the_person_picks_again() {
        let dir = tempfile::tempdir().unwrap();
        let (base, tie, next) = (hex_blob(BASE), hex_blob(TIE), hex_blob(NEXT));
        {
            let store = Store::open(Some(dir.path())).unwrap();
            let adoptions = store.account_backup_adoptions();
            assert_eq!(
                adoptions.offer(owner(), &tie).unwrap(),
                AccountBackupOffer::Started
            );
            let shown = adoptions.pending(owner()).unwrap().unwrap();
            assert!(!shown.chosen());
            let chosen = adoptions
                .confirm_older_selection(owner(), shown.ciphertext_hash, &base)
                .unwrap()
                .unwrap();
            assert!(chosen.chosen());
            for newer in [&tie, &next] {
                assert_eq!(
                    adoptions.offer(owner(), newer).unwrap(),
                    AccountBackupOffer::HeldChosen
                );
            }
            assert_eq!(
                adoptions.offer(owner(), &base).unwrap(),
                AccountBackupOffer::AlreadyHeld
            );
            assert_eq!(held(&store), Some(base.clone()));
        }
        let store = Store::open(Some(dir.path())).unwrap();
        let adoptions = store.account_backup_adoptions();
        assert!(adoptions.pending(owner()).unwrap().unwrap().chosen());
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::HeldChosen
        );
        assert_eq!(
            adoptions.pick(owner(), &tie).unwrap(),
            AccountBackupOffer::Replaced
        );
        assert!(!adoptions.pending(owner()).unwrap().unwrap().chosen());
        assert_eq!(
            adoptions.offer(owner(), &next).unwrap(),
            AccountBackupOffer::Replaced
        );
        assert_eq!(held(&store), Some(next));
    }

    #[test]
    fn journal_survives_restart_and_finishes_only_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let base = hex_blob(BASE);
        let next = hex_blob(NEXT);
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        let started = store
            .account_backup_adoptions()
            .begin(owner(), &base)
            .unwrap();
        assert_eq!(started.blob(), base.as_slice());
        drop(store);
        // A crash after begin: the same verified bytes are found after reopening.
        let store = Store::open(Some(dir.path())).unwrap();
        let pending = store
            .account_backup_adoptions()
            .pending(owner())
            .unwrap()
            .unwrap();
        assert_eq!(pending, started);
        // A newer import waits until the interrupted one has finished.
        let adoptions = store.account_backup_adoptions();
        assert!(matches!(
            adoptions.begin(owner(), &next),
            Err(AccountBackupAdoptionError::Superseded)
        ));
        assert_eq!(adoptions.pending(owner()).unwrap(), Some(started.clone()));
        assert!(adoptions.finish(owner(), started.ciphertext_hash).unwrap());
        let replaced = adoptions.begin(owner(), &next).unwrap();
        assert!(!adoptions.finish(owner(), started.ciphertext_hash).unwrap());
        assert!(
            store
                .account_backup_adoptions()
                .finish(owner(), replaced.ciphertext_hash)
                .unwrap()
        );
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
    }

    #[test]
    fn unverified_files_are_never_journaled_and_damaged_rows_survive_finish() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut tampered = hex_blob(BASE);
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(matches!(
            store.account_backup_adoptions().begin(owner(), &tampered),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        let other = AccountId::from_bytes([9; 32]);
        assert!(matches!(
            store
                .account_backup_adoptions()
                .begin(other, &hex_blob(BASE)),
            Err(AccountBackupAdoptionError::Unverified)
        ));
        assert_eq!(
            store.account_backup_adoptions().pending(owner()).unwrap(),
            None
        );
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .unwrap()
            .insert(owner().as_bytes().as_slice(), &[0, 1, 2][..])
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.account_backup_adoptions().pending(owner()),
            Err(AccountBackupAdoptionError::Store(StoreError::Corrupt(_)))
        ));
        assert!(matches!(
            store.account_backup_adoptions().finish(owner(), [0; 32]),
            Err(AccountBackupAdoptionError::Store(StoreError::Corrupt(_)))
        ));
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::ACCOUNT_BACKUP_ADOPTIONS).unwrap();
        let row = table.get(owner().as_bytes().as_slice()).unwrap().unwrap();
        assert_eq!(row.value(), &[0, 1, 2]);
    }
}
