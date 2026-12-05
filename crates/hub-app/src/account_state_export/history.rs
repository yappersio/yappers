//! Owner decision 2026-12-05: a backup file carries the account's own DM history after its
//! state part, as root-sealed history parts of at most one part's ceiling each. The rows are
//! this device's history log in log order, encoded as a sibling's history sync encodes them,
//! so an import replays them through the same admission. Files ride by reference only.
use super::*;
use hub_core::{
    account_backup::{AccountBackupExt, AccountBackupVersion},
    account_state_export::{
        ACCOUNT_HISTORY_EXPORT_SCHEMA, AccountHistoryPart, MAX_ACCOUNT_STATE_EXPORT_BYTES,
    },
    dm_history::DmHistoryEntry,
    ids::AccountId,
    limits::{DM_HISTORY_PAGE_BODY_BYTES, DM_HISTORY_PAGE_ENTRIES},
};
use hub_crypto::DeviceKeyBundle;

/// The encoded rows one part takes at most: a part's ceiling less its own fields.
pub(crate) const HISTORY_PART_ROW_BYTES: usize = MAX_ACCOUNT_STATE_EXPORT_BYTES - 256;

/// The history parts of the file sealed at `version`: every row of this device's history log
/// for `owner` that `device` opens, split so each part's rows take at most `part_row_bytes`.
/// A row this device cannot open is left out, as a sibling page leaves it out. No history, no
/// part.
#[allow(clippy::too_many_arguments)]
pub(super) fn seal_history_parts(
    app: &HubApp,
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    owner: AccountId,
    version: AccountBackupVersion,
    ext: &AccountBackupExt,
    part_row_bytes: usize,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, AccountStateExportError> {
    let exported_at_ms = hub_core::time::unix_now_ms_saturating();
    let mut sealed = Vec::new();
    // A full part waits here until the next row shows whether it is the last.
    let mut closed: Option<Vec<DmHistoryEntry>> = None;
    let mut open = Vec::new();
    let mut open_bytes = 0_usize;
    let mut seal = |entries: Vec<DmHistoryEntry>,
                    last: bool,
                    sealed: &mut Vec<Vec<u8>>|
     -> Result<(), AccountStateExportError> {
        let part = AccountHistoryPart {
            version: WireVersion::new(),
            owner,
            exported_at_ms,
            index: u32::try_from(sealed.len()).map_err(|_| AccountStateExportError::TooLarge)?,
            last,
            entries: BoundedVec::new(entries).map_err(|_| AccountStateExportError::Snapshot)?,
            ext: Default::default(),
        };
        let plaintext =
            Zeroizing::new(encode_canonical_body(&part).map_err(|error| match error {
                hub_core::codec::CanonicalWireError::BodyTooLarge { .. } => {
                    AccountStateExportError::TooLarge
                }
                _ => AccountStateExportError::Snapshot,
            })?);
        sealed.push(root.seal_account_backup_with(
            version,
            ACCOUNT_HISTORY_EXPORT_SCHEMA,
            &plaintext,
            ext.clone(),
            entropy,
        )?);
        Ok(())
    };
    let archive = app.store().message_archive();
    let mut after = 0;
    loop {
        let page = archive
            .history_page(
                owner,
                after,
                DM_HISTORY_PAGE_ENTRIES,
                DM_HISTORY_PAGE_BODY_BYTES,
            )
            .map_err(|_| AccountStateExportError::Incomplete)?;
        for stored in &page.entries {
            let entry = match app.message_history().history_entry(device, stored) {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        seq = stored.history_seq(),
                        "account backup: an unreadable history row was left out"
                    );
                    continue;
                }
            };
            let bytes = postcard::experimental::serialized_size(&entry)
                .map_err(|_| AccountStateExportError::Snapshot)?;
            if !open.is_empty() && open_bytes.saturating_add(bytes) > part_row_bytes {
                if let Some(full) = closed.take() {
                    seal(full, false, &mut sealed)?;
                }
                closed = Some(std::mem::take(&mut open));
                open_bytes = 0;
            }
            open_bytes = open_bytes.saturating_add(bytes);
            open.push(entry);
        }
        if page.next_seq >= page.head_seq || page.next_seq <= after {
            break;
        }
        after = page.next_seq;
    }
    match (closed, open.is_empty()) {
        (None, true) => {}
        (Some(full), true) => seal(full, true, &mut sealed)?,
        (closed, false) => {
            if let Some(full) = closed {
                seal(full, false, &mut sealed)?;
            }
            seal(open, true, &mut sealed)?;
        }
    }
    Ok(sealed)
}
