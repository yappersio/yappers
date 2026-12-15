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

#[cfg(test)]
thread_local! {
    pub(super) static STALL_PAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn consume_page<T>(
    after: u64,
    next_seq: u64,
    head_seq: u64,
    entries: impl IntoIterator<Item = Result<T, AccountStateExportError>>,
    mut append: impl FnMut(T) -> Result<(), AccountStateExportError>,
) -> Result<Option<u64>, AccountStateExportError> {
    for entry in entries {
        append(entry?)?;
    }
    if next_seq >= head_seq {
        return Ok(None);
    }
    if next_seq <= after {
        return Err(AccountStateExportError::Incomplete);
    }
    Ok(Some(next_seq))
}

/// The history parts of the file sealed at `version`: every row of this device's history log
/// for `owner` that `device` opens, split so each part's rows take at most `part_row_bytes`.
/// Refuses the export when a log row cannot be opened.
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
        let entries = page.entries.iter().map(|stored| {
            app.message_history()
                .history_entry(device, stored)
                .map_err(|error| {
                    tracing::warn!(
                        %error,
                        seq = stored.history_seq(),
                        "account backup: could not export a history row"
                    );
                    AccountStateExportError::Incomplete
                })
        });
        let cursor = (page.next_seq, page.head_seq);
        #[cfg(test)]
        let cursor = if STALL_PAGE.with(|flag| flag.replace(false)) {
            (after, after + 1)
        } else {
            cursor
        };
        let next = consume_page(after, cursor.0, cursor.1, entries, |entry| {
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
            Ok(())
        })?;
        let Some(next) = next else { break };
        after = next;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_003_refuses_unreadable_and_nonadvancing_history_pages() {
        for entries in [
            vec![Err(AccountStateExportError::Incomplete)],
            vec![Ok(1), Err(AccountStateExportError::Incomplete), Ok(3)],
        ] {
            let mut appended = Vec::new();
            assert!(matches!(
                consume_page(0, 3, 3, entries, |entry| {
                    appended.push(entry);
                    Ok(())
                }),
                Err(AccountStateExportError::Incomplete)
            ));
            assert!(!appended.contains(&3));
        }
        assert!(matches!(
            consume_page(2, 2, 3, std::iter::empty::<Result<u64, _>>(), |_| Ok(())),
            Err(AccountStateExportError::Incomplete)
        ));
    }
}
