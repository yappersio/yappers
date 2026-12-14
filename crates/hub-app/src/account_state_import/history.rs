//! Owner decision 2026-12-05: restoring from a backup file brings the account's own DM history
//! back, with nobody's approval. A file is its state part followed by sealed history parts
//! (`account_state_export::history`). Reading a file admits each part's length before reading
//! it. The history parts are kept in the store until the account is installed and its root and
//! device are open (a file picked during a restore arrives before both), then replayed in log
//! order through the sibling history admission, which dedupes every row already here.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
    sync::Arc,
};

use hub_core::{
    account_backup::{
        ACCOUNT_BACKUP_HEADER_BYTES, AccountBackupVersion, MAX_ACCOUNT_BACKUP_BYTES,
        MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES, account_backup_part_len, split_account_backup_file,
    },
    account_state_export::{ACCOUNT_HISTORY_EXPORT_SCHEMA, AccountHistoryPart},
    codec::{CanonicalWireError, decode_canonical_body},
    dm_history::DmHistoryEntryKind,
    ids::AccountId,
};
use hub_crypto::{DeviceKeyBundle, RootVaultSession, account_backup::verify_account_backup};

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
    /// A part of a file is missing: what was there landed.
    pub incomplete: bool,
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

/// One opened history part, with the device that sealed it.
struct OpenedPart {
    version: AccountBackupVersion,
    author_generation: u32,
    part: AccountHistoryPart,
}

impl HubApp {
    /// Keeps the history parts of the backup file picked last for the installed or restoring
    /// account, in place of any kept before; each must be this account's root-signed history
    /// part. They wait for [`Self::import_staged_backup_history`].
    pub fn stage_account_backup_history(
        &self,
        parts: &[Vec<u8>],
    ) -> Result<usize, AccountBackupImportError> {
        self.check_account_backup_history(parts)?;
        self.store().stage_backup_history(parts)?;
        Ok(parts.len())
    }

    /// Checks that every part is a DM-history part the restoring owner sealed, without keeping
    /// anything: a picker checks a file's history before its state is staged, and keeps the
    /// history only once that state was chosen (0.0.3 review H1).
    pub fn check_account_backup_history(
        &self,
        parts: &[Vec<u8>],
    ) -> Result<(), AccountBackupImportError> {
        for part in parts {
            let owner = self.restoring_backup_owner(part)?;
            let verified = verify_account_backup(part, owner)?;
            if verified.envelope().unsigned.metadata.payload_schema != ACCOUNT_HISTORY_EXPORT_SCHEMA
            {
                return Err(AccountBackupImportError::Malformed);
            }
        }
        Ok(())
    }

    /// After a backup file was adopted here: imports its kept DM history, then asks every friend
    /// for theirs once (owner decision 2026-12-05). `new_restore` for a file the person imports
    /// now; a restore's own journal copy belongs to the restore that already armed the asks.
    pub async fn restore_backup_history(
        &self,
        root: &RootVaultSession,
        device: &Arc<DeviceKeyBundle>,
        new_restore: bool,
    ) -> Result<AccountHistoryImport, AccountBackupImportError> {
        let now_ms = hub_core::time::unix_now_ms_saturating();
        if new_restore {
            self.arm_restore_history_asks(now_ms, false);
        }
        let report = self.import_staged_backup_history(root, device).await?;
        // Whatever the file held is in now; nothing else is coming for this restore.
        self.note_restored_history(BTreeMap::new());
        self.ask_restored_friends_for_history(device, now_ms);
        Ok(report)
    }

    /// Replays the kept history parts into this device's archive under `root` and `device`, then
    /// drops them and notes which conversations they brought back for the restore's history
    /// asks. A part that does not open here fails the import and stays kept; a row the archive
    /// refuses is counted and skipped.
    pub async fn import_staged_backup_history(
        &self,
        root: &RootVaultSession,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<AccountHistoryImport, AccountBackupImportError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountBackupImportError::NoAccount)?;
        let owner = identity.account_id();
        if root.root().account_id() != owner {
            return Err(AccountBackupImportError::OwnerMismatch);
        }
        let staged = self.store().staged_backup_history()?;
        let mut report = AccountHistoryImport::default();
        if staged.is_empty() {
            return Ok(report);
        }
        let mut opened = Vec::with_capacity(staged.len());
        for blob in &staged {
            opened.push(open_part(root, owner, blob)?);
        }
        opened.sort_by_key(|opened| (opened.version, opened.part.index));
        report.parts = opened.len();
        report.incomplete = !complete(&opened);
        // 0.0.3 review H2: a conversation counts as covered through the export time only when
        // the file's parts run without a gap and every one of its rows was admitted here. A
        // missing part or a refused row leaves it uncovered, so the friend's history ask
        // requests the whole range instead of only what came after the export.
        let mut covered = BTreeMap::<AccountId, u64>::new();
        let mut gaps = BTreeSet::<AccountId>::new();
        for opened in &opened {
            let source = admission::CopySource::Backup {
                device_id: opened.version.author_device_id,
                generation: opened.author_generation,
            };
            for entry in opened.part.entries.as_slice() {
                report.entries += 1;
                let message = entry.kind == DmHistoryEntryKind::MESSAGE && entry.peer != owner;
                match admission::apply_entry(self, identity, device, source, entry).await {
                    Ok(imported) => {
                        if imported {
                            report.imported += 1;
                        }
                        if message {
                            let until = covered.entry(entry.peer).or_default();
                            *until = (*until).max(opened.part.exported_at_ms);
                        }
                    }
                    Err(error) if error.refuses_entry() => {
                        tracing::debug!(%error, "account backup: a history row was refused here");
                        report.refused += 1;
                        if entry.peer != owner {
                            gaps.insert(entry.peer);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "account backup: the history import stopped");
                        return Err(AccountBackupImportError::History);
                    }
                }
            }
        }
        let hashes: Vec<[u8; 32]> = staged
            .iter()
            .map(|blob| *blake3::hash(blob).as_bytes())
            .collect();
        if !self.store().clear_staged_backup_history_if(&hashes)? {
            tracing::info!("account backup: another file was picked meanwhile; its history waits");
        }
        let changed: Vec<AccountId> = covered.keys().copied().collect();
        if report.incomplete {
            covered.clear();
        }
        covered.retain(|peer, _| !gaps.contains(peer));
        self.note_restored_history(covered);
        for peer in changed {
            let _ = self.publish_state_invalidation(
                owner,
                [StateInvalidationScope::Conversation {
                    peer_account_id: peer,
                }],
            );
        }
        let _ = self.publish_state_invalidation(
            owner,
            [
                StateInvalidationScope::Activity,
                StateInvalidationScope::DmHistory,
            ],
        );
        tracing::info!(
            parts = report.parts,
            entries = report.entries,
            imported = report.imported,
            refused = report.refused,
            incomplete = report.incomplete,
            "account backup: restored the DM history"
        );
        Ok(report)
    }
}

fn open_part(
    root: &RootVaultSession,
    owner: AccountId,
    blob: &[u8],
) -> Result<OpenedPart, AccountBackupImportError> {
    let verified = verify_account_backup(blob, owner)?;
    let unsigned = &verified.envelope().unsigned;
    if unsigned.metadata.payload_schema != ACCOUNT_HISTORY_EXPORT_SCHEMA {
        return Err(AccountBackupImportError::Malformed);
    }
    let version = unsigned.metadata.backup_version;
    let author_generation = unsigned.ext.author_device_generation.unwrap_or(1);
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
    Ok(OpenedPart {
        version,
        author_generation,
        part,
    })
}

/// Whether every version's parts run from 0 to a last part without a gap.
fn complete(opened: &[OpenedPart]) -> bool {
    let mut expected: Option<(AccountBackupVersion, u32)> = None;
    let mut ended = true;
    for opened in opened {
        let next = match expected {
            Some((version, index)) if version == opened.version => index.saturating_add(1),
            _ => {
                if !ended {
                    return false;
                }
                0
            }
        };
        if opened.part.index != next {
            return false;
        }
        expected = Some((opened.version, opened.part.index));
        ended = opened.part.last;
    }
    ended
}
