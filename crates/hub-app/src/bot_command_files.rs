//! The local account's own command lists (docs/design/bot-accounts.md, "Commands"), kept as
//! files under the app's data folder by their hash, as the canonical bytes its profile names.
//! The profile publication runtime imports the current one into the blob store, so this
//! device serves it to members who fetch it by hash (`scoped_room`'s member profiles), and
//! removes older ones. A command list is public to every member of the account's Spaces, so the
//! file is plain.

use std::{io::Write, path::PathBuf};

use hub_core::{bot_commands::BotCommandsRef, ids::AccountId};

use crate::HubApp;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn folder(app: &HubApp, account_id: AccountId) -> PathBuf {
    app.data_dir()
        .join("bot-commands")
        .join(hex(account_id.as_bytes()))
}

fn path(app: &HubApp, account_id: AccountId, reference: &BotCommandsRef) -> PathBuf {
    folder(app, account_id).join(format!("{}.list", hex(reference.hash.as_bytes())))
}

/// Keeps `bytes`, the list `reference` names, unless it is kept already.
pub(crate) fn keep(
    app: &HubApp,
    account_id: AccountId,
    reference: &BotCommandsRef,
    bytes: &[u8],
) -> std::io::Result<()> {
    if !reference.names(bytes) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the command list does not match its reference",
        ));
    }
    if read(app, account_id, reference).is_some() {
        return Ok(());
    }
    let directory = folder(app, account_id);
    std::fs::create_dir_all(&directory)?;
    let mut staging = tempfile::NamedTempFile::new_in(&directory)?;
    staging.write_all(bytes)?;
    staging.flush()?;
    staging
        .persist(path(app, account_id, reference))
        .map_err(|error| error.error)?;
    Ok(())
}

/// The kept bytes of the list `reference` names; `None` when they are not kept, or do not match.
#[must_use]
pub(crate) fn read(
    app: &HubApp,
    account_id: AccountId,
    reference: &BotCommandsRef,
) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path(app, account_id, reference)).ok()?;
    reference.names(&bytes).then_some(bytes)
}

/// Removes every kept list of `account_id` but `current`.
pub(crate) fn release_others(
    app: &HubApp,
    account_id: AccountId,
    current: Option<&BotCommandsRef>,
) {
    let Ok(entries) = std::fs::read_dir(folder(app, account_id)) else {
        return;
    };
    let keep = current.map(|reference| format!("{}.list", hex(reference.hash.as_bytes())));
    for entry in entries.flatten() {
        let name = entry.file_name();
        if keep.as_deref() != name.to_str() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
