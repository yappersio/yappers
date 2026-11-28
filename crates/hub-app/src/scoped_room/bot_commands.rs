//! A bot's slash commands as a Space shows them (docs/design/bot-accounts.md, "Commands").
//!
//! A member's card names its account's command list by reference (`hub_core::bot_commands`).
//! This device reads a member's list from the blob store, under the content id
//! [`derive_bot_commands_content_id`] names, once it fetched it from a device that holds it
//! (`crate::AccountAttachmentFetcher::fetch_scoped_bot_commands`); the local account's own list
//! from the file its profile authoring kept (`crate::bot_command_files`). Lists are served
//! like member photos: to a current member, for a list a current member's card names, while
//! this device holds it ([`bot_commands_permit`]). The local account's devices hold its current
//! list ([`custody_own_bot_commands`]) and release older ones.

use std::{io::Write, sync::Arc};

use hub_core::{
    bot_commands::{BotCommandList, BotCommandsRef, derive_bot_commands_content_id},
    codec::decode_canonical_body,
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomId, RoomOperationId},
};
use hub_net::FilesystemBlobStore;
use hub_room::GovernanceState;
use hub_store::{
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobOwnerRemoval,
};
use tokio::io::AsyncReadExt;

use crate::HubApp;

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, governance,
    member_profiles::{
        custodies, held_commands, holders_of_commands, local_profile, remove_photo_owners,
    },
    voice_presence::presence_now_ms,
};

/// What this device can say of a member's commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedBotCommands {
    /// The member's card names no command list, or this device holds no card of it.
    None,
    /// Its card names a list this device has not fetched yet.
    NotDownloaded,
    /// The list, checked against the hash its card names.
    List(BotCommandList),
}

/// The command list a member's card names, and whether this device holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopedBotCommandsReference {
    pub(crate) commands: BotCommandsRef,
    pub(crate) content_id: ContentId,
    pub(crate) available: bool,
}

impl ScopedBotCommandsReference {
    /// The origin a permit for the list names: the list's hash.
    pub(crate) fn origin_operation_id(&self) -> RoomOperationId {
        RoomOperationId::from_bytes(*self.commands.hash.as_bytes())
    }
}

/// The command list the local account's profile names now.
fn local_commands(app: &HubApp, account_id: AccountId) -> Option<BotCommandsRef> {
    let profile = local_profile(app, account_id)?;
    app.profile_commands(account_id, profile.operation_id)
        .ok()
        .flatten()
        .flatten()
}

impl ScopedRoomUseCases {
    /// The slash commands the current member `account_id` of `room_id` answers: the local
    /// account's own from its profile, another member's as its card names them. Refused with
    /// [`ScopedRoomError::NotSpaceMember`] when the local account is no member of the Space.
    pub async fn bot_commands(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<ScopedBotCommands, ScopedRoomError> {
        let Some(reference) = self.bot_commands_reference(room_id, account_id)? else {
            return Ok(ScopedBotCommands::None);
        };
        let local_account_id = self.local_account_id()?;
        let encoded = if account_id == local_account_id {
            match crate::bot_command_files::read(&self.app, account_id, &reference.commands) {
                Some(bytes) => bytes,
                None => return Ok(ScopedBotCommands::NotDownloaded),
            }
        } else {
            if !reference.available {
                return Ok(ScopedBotCommands::NotDownloaded);
            }
            let commands = reference.commands;
            let (stored, reader) = blobs.open_verified_ciphertext(commands.hash).await?;
            let bytes = u64::from(commands.bytes);
            if stored.hash != commands.hash || stored.ciphertext_size != bytes {
                return Ok(ScopedBotCommands::NotDownloaded);
            }
            let mut encoded = Vec::with_capacity(usize::try_from(commands.bytes).unwrap_or(0));
            reader.take(bytes + 1).read_to_end(&mut encoded).await?;
            encoded
        };
        if !reference.commands.names(&encoded) {
            return Ok(ScopedBotCommands::None);
        }
        Ok(decode_canonical_body::<BotCommandList>(&encoded)
            .map_or(ScopedBotCommands::None, ScopedBotCommands::List))
    }

    /// The command list the current member `account_id` of `room_id` shows there, for a read
    /// or a fetch: `None` when its card names none, or this device holds no card of it.
    pub(crate) fn bot_commands_reference(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Option<ScopedBotCommandsReference>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, local_account_id)?;
        if !state.is_member(account_id) {
            return Ok(None);
        }
        let commands = if account_id == local_account_id {
            local_commands(&self.app, local_account_id)
        } else {
            held_commands(&self.app, room_id, account_id)
        };
        let Some(commands) = commands else {
            return Ok(None);
        };
        let content_id = derive_bot_commands_content_id(account_id, &commands);
        Ok(Some(ScopedBotCommandsReference {
            commands,
            content_id,
            available: custodies(&self.app, commands.hash, content_id)?,
        }))
    }
}

/// The command list whose hash `origin_operation_id` carries, for a permit `peer_account_id`
/// asks of in `room_id`: its content id and reference when the peer and the list's member are
/// current members, the member's card in the Space -- or the local account's profile -- names
/// it, and this device holds it; `None` otherwise.
pub(super) fn bot_commands_permit(
    app: &HubApp,
    room_id: RoomId,
    peer_account_id: AccountId,
    origin_operation_id: RoomOperationId,
    state: &GovernanceState,
) -> Result<Option<(ContentId, BotCommandsRef)>, ScopedRoomError> {
    if !state.is_member(peer_account_id) {
        return Ok(None);
    }
    let hash = CiphertextBlobHash::from_bytes(*origin_operation_id.as_bytes());
    let mut owners = holders_of_commands(app, room_id, hash);
    if let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store())
        && let Some(commands) = local_commands(app, local_account_id)
        && commands.hash == hash
    {
        owners.push((local_account_id, commands));
    }
    for (account_id, commands) in owners {
        if !state.is_member(account_id) {
            continue;
        }
        let content_id = derive_bot_commands_content_id(account_id, &commands);
        if custodies(app, commands.hash, content_id)? {
            return Ok(Some((content_id, commands)));
        }
    }
    Ok(None)
}

/// Keeps the local account's current command list in `blobs` under its content id, so this
/// device serves it, unless it is kept already, and releases every older list of the account
/// this device keeps, with their files.
pub(crate) async fn custody_own_bot_commands(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
) -> Result<(), ScopedRoomError> {
    let account_id = app.scoped_room_runtime.local_account_id(app.store())?;
    let Some(profile) = local_profile(app, account_id) else {
        return Ok(());
    };
    // A profile whose facts cannot be read now releases nothing.
    let Ok(Some(current)) = app.profile_commands(account_id, profile.operation_id) else {
        return Ok(());
    };
    if let Some(commands) = current
        && let Some(bytes) = crate::bot_command_files::read(app, account_id, &commands)
    {
        keep_own_bot_commands(app, blobs, account_id, &commands, &bytes).await?;
    }
    crate::bot_command_files::release_others(app, account_id, current.as_ref());
    crate::run_store_work(|| release_own_old_bot_commands(app, account_id, current))
}

async fn keep_own_bot_commands(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    account_id: AccountId,
    commands: &BotCommandsRef,
    bytes: &[u8],
) -> Result<(), ScopedRoomError> {
    let content_id = derive_bot_commands_content_id(account_id, commands);
    if custodies(app, commands.hash, content_id)? {
        return Ok(());
    }
    let mut staging = tempfile::NamedTempFile::new_in(app.data_dir())?;
    staging.write_all(bytes)?;
    staging.flush()?;
    let size = u64::from(commands.bytes);
    let key = PhysicalBlobKey::from_bytes(*commands.hash.as_bytes());
    // As a member photo's custody does: the physical-blob barrier is held from the import
    // until the owner is committed, and the clock is read under it.
    let blob_operation = app.acquire_physical_blob_operation().await;
    let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
    blobs
        .import_pinned_scoped_attachment_ciphertext(staging.path(), content_id, commands.hash, size)
        .await?;
    app.store().physical_blobs().add_owner(
        key,
        size,
        PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
        },
        now_ms,
    )?;
    drop(blob_operation);
    Ok(())
}

/// Releases every command list of the local account `account_id` this device keeps but
/// `current`: a blob is one when the content id of a Space owner of it is the one
/// [`derive_bot_commands_content_id`] names for the account and the blob's hash and length.
fn release_own_old_bot_commands(
    app: &HubApp,
    account_id: AccountId,
    current: Option<BotCommandsRef>,
) -> Result<(), ScopedRoomError> {
    let Some(now_ms) = presence_now_ms() else {
        return Ok(());
    };
    let mut removals = Vec::new();
    for custody in app.store().physical_blobs().custody()? {
        let hash = CiphertextBlobHash::from_bytes(*custody.record.key.as_bytes());
        if current.is_some_and(|commands| commands.hash == hash) {
            continue;
        }
        let Ok(bytes) = u32::try_from(custody.record.exact_bytes) else {
            continue;
        };
        let content_id =
            derive_bot_commands_content_id(account_id, &BotCommandsRef { hash, bytes });
        let owners: Vec<_> = custody
            .owners
            .into_iter()
            .filter(|owner| {
                matches!(
                    owner,
                    PhysicalBlobOwnerKind::ScopedAttachment(owned)
                        | PhysicalBlobOwnerKind::ScopedAttachmentCopy(owned)
                        if *owned == content_id
                )
            })
            .map(|kind| PhysicalBlobOwner { kind })
            .collect();
        if !owners.is_empty() {
            removals.push(PhysicalBlobOwnerRemoval {
                key: custody.record.key,
                exact_bytes: custody.record.exact_bytes,
                owners,
                now_ms,
            });
        }
    }
    remove_photo_owners(app, &removals);
    Ok(())
}
