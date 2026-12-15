//! Owner decision 2026-12-05: restoring from a backup file brings the account's own DM history
//! back, with nobody's approval. A file is its state part followed by sealed history parts
//! (`account_state_export::history`). Reading a file admits each part's length before reading
//! it. The history parts are kept in the store until the account is installed and its root and
//! device are open (a file picked during a restore arrives before both), then replayed in log
//! order through the sibling history admission, which dedupes every row already here.
use std::{collections::HashSet, io::Read, path::Path, sync::Arc};

use hub_core::{
    account_backup::{
        ACCOUNT_BACKUP_HEADER_BYTES, AccountBackupUnsigned, MAX_ACCOUNT_BACKUP_BYTES,
        MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES, account_backup_part_len, split_account_backup_file,
    },
    account_state_export::{
        ACCOUNT_HISTORY_EXPORT_SCHEMA, ACCOUNT_STATE_EXPORT_SCHEMA, AccountHistoryPart,
    },
    codec::{CanonicalWireError, decode_canonical_body},
    ids::AccountId,
};
use hub_crypto::{
    DeviceKeyBundle, RootVaultSession,
    account_backup::{AccountBackupCryptoError, verify_account_backup},
};

use super::{AccountBackupImportError, map_backup_format_error};
use crate::{HubApp, StateInvalidationScope, dm_history::admission};

/// A backup file split into its parts, each admitted but not yet verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBackupFile {
    /// The account-state part, which adoption verifies and opens.
    pub state: Vec<u8>,
    /// The DM-history parts, in file order.
    pub history: Vec<Vec<u8>>,
}

impl AccountBackupFile {
    /// Splits a whole file held in memory.
    pub fn parse(file: &[u8]) -> Result<Self, AccountBackupImportError> {
        let mut parts = split_account_backup_file(file)
            .map_err(map_backup_format_error)?
            .into_iter()
            .map(<[u8]>::to_vec);
        let state = parts.next().ok_or(AccountBackupImportError::Malformed)?;
        Ok(Self {
            state,
            history: parts.collect(),
        })
    }
}

/// What one history import replayed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountHistoryImport {
    pub parts: usize,
    pub entries: usize,
    /// Rows that changed this device (the rest were here already).
    pub imported: usize,
    /// Rows the archive refused here; the rest of the history still landed.
    pub refused: usize,
    /// A forward gap, missing terminal or refused row still needs attention.
    pub incomplete: bool,
    /// Only for an explicit discard of a partially salvaged, unbound 0.0.3 batch.
    /// The webview receives counts only.
    pub pending_legacy_parts: Vec<[u8; 32]>,
}

/// Opens the file and reads it part by part, admitting each part's length from its header and
/// envelope before reading its ciphertext. A file that changes while it is read is refused.
pub fn read_account_backup_file(
    path: &Path,
) -> Result<AccountBackupFile, AccountBackupImportError> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let mut parts = Vec::new();
    let mut read = 0_u64;
    while read < length {
        let mut head = vec![0; ACCOUNT_BACKUP_HEADER_BYTES];
        read_exact(&mut file, &mut head)?;
        let envelope_len = u32::from_be_bytes(
            head[8..12]
                .try_into()
                .map_err(|_| AccountBackupImportError::Malformed)?,
        ) as usize;
        if envelope_len > MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES {
            return Err(AccountBackupImportError::Malformed);
        }
        head.resize(ACCOUNT_BACKUP_HEADER_BYTES + envelope_len, 0);
        read_exact(&mut file, &mut head[ACCOUNT_BACKUP_HEADER_BYTES..])?;
        let part_len = account_backup_part_len(&head).map_err(map_backup_format_error)?;
        if part_len > MAX_ACCOUNT_BACKUP_BYTES {
            return Err(AccountBackupImportError::TooLarge);
        }
        if read.saturating_add(part_len as u64) > length {
            return Err(AccountBackupImportError::Changed);
        }
        let mut part = head;
        let envelope_end = part.len();
        part.resize(part_len, 0);
        read_exact(&mut file, &mut part[envelope_end..])?;
        read += part_len as u64;
        parts.push(part);
    }
    let mut extra = [0_u8; 1];
    if file.read(&mut extra)? != 0 || file.metadata()?.len() != length {
        return Err(AccountBackupImportError::Changed);
    }
    let mut parts = parts.into_iter();
    let state = parts.next().ok_or(AccountBackupImportError::Malformed)?;
    Ok(AccountBackupFile {
        state,
        history: parts.collect(),
    })
}

fn read_exact(file: &mut impl Read, bytes: &mut [u8]) -> Result<(), AccountBackupImportError> {
    file.read_exact(bytes).map_err(|error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            AccountBackupImportError::Changed
        } else {
            error.into()
        }
    })
}

impl AccountBackupFile {
    /// Validate the encrypted sequence before replacing any pending selection in Settings.
    pub fn validate_history(
        &self,
        root: &RootVaultSession,
    ) -> Result<(), AccountBackupImportError> {
        open_history(root, &self.state, &self.history, HistoryOrigin::File).map(|_| ())
    }
}

impl HubApp {
    /// A state-only import may inherit a skipped selection's exact history. An explicit
    /// multipart file is reviewed with its own ordered parts, including the older-file rule.
    pub fn adopt_settings_backup_file(
        &self,
        root: &RootVaultSession,
        file: &AccountBackupFile,
    ) -> Result<
        (
            super::AccountBackupAdoption,
            hub_store::ReviewedBackupDecision,
        ),
        AccountBackupImportError,
    > {
        if file.history.is_empty() {
            // Check matching legacy history before begin, while a refusal can still
            // leave the journal untouched.
            let staged = self.store().staged_backup_history()?;
            if !staged.is_empty() {
                open_history(root, &file.state, &staged, HistoryOrigin::Unbound)?;
            }
            drop(staged);
            return self.adopt_settings_account_backup(root, &file.state);
        }
        let review = self.review_backup_file(
            &file.state,
            &file.history,
            hub_store::BackupDecisionMode::Settings,
        )?;
        let adoption =
            self.adopt_account_backup_reviewed(root, &review, &file.state, &file.history, false)?;
        Ok((adoption, review))
    }

    // Only old test fixtures still produce unbound history. Production selects a whole file.
    #[cfg(test)]
    pub(crate) fn stage_account_backup_history(
        &self,
        parts: &[Vec<u8>],
    ) -> Result<usize, AccountBackupImportError> {
        for blob in parts {
            let owner = self.restoring_backup_owner(blob)?;
            let verified = verify_account_backup(blob, owner)?;
            if verified.envelope().unsigned.metadata.payload_schema != ACCOUNT_HISTORY_EXPORT_SCHEMA
            {
                return Err(AccountBackupImportError::Malformed);
            }
        }
        self.store().stage_backup_history(parts)?;
        Ok(parts.len())
    }

    /// Only the caller which actually adopted this file can deliver its history and settings.
    /// Keep the reviewed parts with their journal until the webview acknowledges that decision.
    pub async fn restore_backup_history(
        &self,
        root: &RootVaultSession,
        device: &Arc<DeviceKeyBundle>,
        hash: [u8; 32],
        review: Option<&hub_store::ReviewedBackupDecision>,
        new_restore: bool,
    ) -> Result<AccountHistoryImport, AccountBackupImportError> {
        let row = self.history_selection(root)?;
        if row.pending.ciphertext_hash != hash || row.review.as_ref() != review {
            return Err(AccountBackupImportError::Changed);
        }
        self.replay_history(root, device, row, new_restore).await
    }

    fn history_selection(
        &self,
        root: &RootVaultSession,
    ) -> Result<hub_store::ResumableBackupDecision, AccountBackupImportError> {
        crate::run_store_work(|| {
            self.store()
                .account_backup_adoptions()
                .resume_decision(root.root().account_id())
                .map_err(super::map_backup_decision_error)?
                .ok_or(AccountBackupImportError::Changed)
        })
    }

    /// Recovery worker for unbound 0.0.3 rows. Never admits a merely offered file.
    pub async fn import_staged_backup_history(
        &self,
        root: &RootVaultSession,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<AccountHistoryImport, AccountBackupImportError> {
        let row = self.history_selection(root)?;
        self.replay_history(root, device, row, false).await
    }

    /// Check the signed binding without unlocking a root just for unrelated 0.0.3 parts.
    pub fn has_matching_staged_backup_history(
        &self,
        owner: AccountId,
        state: &[u8],
    ) -> Result<bool, AccountBackupImportError> {
        let parts = self.store().staged_backup_history()?;
        if parts.is_empty() {
            return Ok(false);
        }
        let verified = verify_account_backup(state, owner)?;
        let state = &verified.envelope().unsigned;
        history_matches(state, &parts, HistoryOrigin::Unbound)
    }

    #[cfg(test)]
    pub(crate) async fn fail_last_backup_history_entry(
        &self,
        root: &RootVaultSession,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<AccountHistoryImport, AccountBackupImportError> {
        FAIL_LAST
            .scope((), self.import_staged_backup_history(root, device))
            .await
    }

    async fn replay_history(
        &self,
        root: &RootVaultSession,
        device: &Arc<DeviceKeyBundle>,
        row: hub_store::ResumableBackupDecision,
        new_restore: bool,
    ) -> Result<AccountHistoryImport, AccountBackupImportError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        let owner = identity.account_id();
        if root.root().account_id() != owner
            || device.device_id() != identity.device_id()
            || device.generation() != identity.device_generation()
        {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let hub_store::ResumableBackupDecision {
            pending,
            review,
            mut history,
            ..
        } = row;
        let legacy = history.is_empty();
        let (source, opened, incomplete) = crate::run_store_work(|| {
            let origin = if legacy {
                history = self.store().staged_backup_history()?;
                HistoryOrigin::Unbound
            } else {
                HistoryOrigin::File
            };
            open_history(root, pending.blob(), &history, origin)
        })?;
        // Only an admitted batch can be retired or offered for explicit discard.
        let legacy_hashes = (legacy && !opened.is_empty()).then(|| {
            history
                .iter()
                .map(|blob| *blake3::hash(blob).as_bytes())
                .collect::<Vec<_>>()
        });
        drop(history);
        let mut report = AccountHistoryImport {
            parts: opened.len(),
            incomplete,
            ..Default::default()
        };
        let mut changed = HashSet::new();
        #[cfg(test)]
        let total: usize = opened
            .iter()
            .map(|part| part.entries.as_slice().len())
            .sum();
        for part in opened {
            for entry in part.entries.as_slice() {
                report.entries += 1;
                #[cfg(test)]
                if report.entries == total && FAIL_LAST.try_with(|_| ()).is_ok() {
                    return Err(AccountBackupImportError::History);
                }
                // Sibling sync can skip an unknown critical field. A file is the only
                // remaining copy in some restores, so count the skipped row here.
                if matches!(entry.decode(), Err(CanonicalWireError::Unknown(_))) {
                    report.refused += 1;
                    continue;
                }
                match admission::apply_entry(self, identity, device, source, entry).await {
                    Ok(imported) => {
                        report.imported += usize::from(imported);
                        if entry.peer != owner {
                            changed.insert(entry.peer);
                        }
                    }
                    Err(error) if error.refuses_entry() => report.refused += 1,
                    Err(_) => return Err(AccountBackupImportError::History),
                }
            }
        }
        report.incomplete |= report.refused != 0;
        // A hard failure, including a failed ask write, leaves the exact input resumable.
        // Reviewed bytes retire in J1's finish transaction. Legacy rows have their own CAS.
        crate::run_store_work(|| {
            let current = self
                .store()
                .account_backup_adoptions()
                .resume_decision(owner)
                .map_err(super::map_backup_decision_error)?
                .ok_or(AccountBackupImportError::Changed)?;
            if self.store().local_identity()? != Some(identity)
                || current.pending != pending
                || current.review != review
            {
                return Err(AccountBackupImportError::Changed);
            }
            drop(current);
            self.settle_file_history_asks(new_restore)?;
            self.try_ask_restored_friends_for_history(
                device,
                hub_core::time::unix_now_ms_saturating(),
            )?;
            if let Some(hashes) = legacy_hashes {
                if report.incomplete {
                    report.pending_legacy_parts = hashes;
                } else {
                    // Only legacy rows need a separate clear. Exclude finish between
                    // this last state comparison and the ordered hash comparison.
                    let imports = self.backup_imports(owner);
                    let _active = imports
                        .completion
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if self.pending_account_backup_adoption()?.as_ref() != Some(&pending)
                        || !self.store().clear_staged_backup_history_if(&hashes)?
                    {
                        return Err(AccountBackupImportError::Changed);
                    }
                }
            }
            Ok(())
        })?;
        for peer in changed {
            let _ = self.publish_state_invalidation(
                owner,
                [StateInvalidationScope::Conversation {
                    peer_account_id: peer,
                }],
            );
        }
        if report.parts != 0 {
            let _ = self.publish_state_invalidation(
                owner,
                [
                    StateInvalidationScope::Activity,
                    StateInvalidationScope::DmHistory,
                ],
            );
        }
        Ok(report)
    }
}

#[cfg(test)]
tokio::task_local! { static FAIL_LAST: (); }

type OpenedHistory = (
    admission::CopySource<'static>,
    Vec<AccountHistoryPart>,
    bool,
);

#[derive(Clone, Copy)]
enum HistoryOrigin {
    File,
    Unbound,
}

/// Check the whole signed batch before decrypting any part. The global 0.0.3
/// rows can outlive their account. Only use them if every part verifies as
/// history for this state. A bad part in the selected file is still an error.
fn history_matches(
    state: &AccountBackupUnsigned,
    history: &[Vec<u8>],
    origin: HistoryOrigin,
) -> Result<bool, AccountBackupImportError> {
    if state.metadata.payload_schema != ACCOUNT_STATE_EXPORT_SCHEMA {
        return Err(AccountBackupImportError::Unsupported);
    }
    let invalid_part = |error| match origin {
        HistoryOrigin::Unbound => Ok(false),
        HistoryOrigin::File => Err(error),
    };
    for blob in history {
        let verified = match verify_account_backup(blob, state.metadata.owner) {
            Ok(verified) => verified,
            Err(AccountBackupCryptoError::OwnerMismatch) => return Ok(false),
            Err(error) => return invalid_part(error.into()),
        };
        let unsigned = &verified.envelope().unsigned;
        if unsigned.metadata.payload_schema != ACCOUNT_HISTORY_EXPORT_SCHEMA {
            return invalid_part(AccountBackupImportError::Malformed);
        }
        if unsigned.metadata.backup_version != state.metadata.backup_version
            || unsigned.ext.author_device_generation != state.ext.author_device_generation
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Verify the whole sequence before admitting even its first row. A forward gap or a missing
/// terminal is salvageable. Duplicates, inversions and rows past the terminal are ambiguous.
fn open_history(
    root: &RootVaultSession,
    state: &[u8],
    history: &[Vec<u8>],
    origin: HistoryOrigin,
) -> Result<OpenedHistory, AccountBackupImportError> {
    let owner = root.root().account_id();
    let verified = verify_account_backup(state, owner)?;
    let state = &verified.envelope().unsigned;
    let source = admission::CopySource::Backup {
        device_id: state.metadata.backup_version.author_device_id,
        generation: state.ext.author_device_generation.unwrap_or(1),
    };
    if !history_matches(state, history, origin)? {
        return match origin {
            HistoryOrigin::File => Err(AccountBackupImportError::Changed),
            HistoryOrigin::Unbound => {
                tracing::info!(
                    retained_parts = history.len(),
                    "keeping unrelated staged backup history for repair"
                );
                Ok((source, Vec::new(), false))
            }
        };
    }
    let mut opened = Vec::with_capacity(history.len());
    let mut next = 0_u64;
    let mut ended = false;
    let mut gap = false;
    let mut previous = None;
    let mut exported = None;
    for blob in history {
        let plaintext = root.open_account_backup(blob)?;
        let part: AccountHistoryPart =
            decode_canonical_body(&plaintext).map_err(|error| match error {
                CanonicalWireError::Unknown(_) => AccountBackupImportError::Unsupported,
                CanonicalWireError::BodyTooLarge { .. } => AccountBackupImportError::TooLarge,
                _ => AccountBackupImportError::Malformed,
            })?;
        if part.owner != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let index = u64::from(part.index);
        let entries = part.entries.as_slice();
        if ended
            || index < next
            || exported.is_some_and(|time| time != part.exported_at_ms)
            || entries
                .first()
                .is_none_or(|entry| previous.is_some_and(|seq| seq >= entry.seq))
        {
            return Err(AccountBackupImportError::Malformed);
        }
        previous = entries.last().map(|entry| entry.seq);
        exported = Some(part.exported_at_ms);
        gap |= index != next;
        next = index + 1;
        ended = part.last;
        opened.push(part);
    }
    Ok((source, opened, gap || (!history.is_empty() && !ended)))
}
