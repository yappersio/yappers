//! Authors, custodies and reads the members-only Space avatar (ADR 0055
//! plan slice S24b, owner decision 22 -- read `docs/adr/0055-public-mvp-protocol.md`,
//! "Owner decisions", item 22). The avatar rides S23's attachment content
//! path unchanged: the same local ciphertext custody
//! (`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`, keyed by
//! [`hub_crypto::derive_space_avatar_content_id`]) and the same session
//! permit machinery (`super::attachment_permit`), with its own
//! Space-governance action (`SPACE_AVATAR_SET`,
//! `hub_room::scoped_space::authorize_space_avatar_set`) in place of a
//! message.
//!
//! [`ScopedRoomUseCases::set_space_avatar`]/[`ScopedRoomUseCases::clear_space_avatar`]
//! mirror [`super::ScopedRoomUseCases::rename_category`]/`archive_category`'s
//! own single-governance-operation shape (`mod.rs`); `set_space_avatar`
//! additionally encrypts and imports the ciphertext first, off the room
//! lock, the same order
//! [`super::attachment_authoring::ScopedRoomUseCases::send_with_attachments`]
//! already uses and for the same reason (see that module's own "Order and
//! failure" doc). [`ScopedRoomUseCases::space_avatar_image`] is this
//! slice's own read, returning only bytes [`hub_crypto::open_space_avatar`]
//! has fully verified -- never unverified bytes.

use std::{collections::BTreeMap, path::Path, sync::PoisonError};

use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomId, RoomOperationId},
    room_metadata::{RoomAvatarContentRef, RoomAvatarMediaType},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomScopedControlAction, RoomScopedSpaceAvatar, RoomSpaceAvatarSetAction,
    },
    wire::WireVersion,
};
use hub_crypto::{
    DeviceKeyBundle, EncryptedSpaceAvatar, OsEntropy, derive_space_avatar_content_id,
    encrypt_space_avatar, open_space_avatar,
};
use hub_net::FilesystemBlobStore;
use hub_room::ScopedRejectReason;
use hub_store::{
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobOwnerRemoval,
};
use tokio::io::AsyncReadExt;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance};
use crate::{StateInvalidationScope, content_blocking::BlockingContentTask};

/// One Space avatar's decrypted, verified image (ADR 0055 plan slice S24b,
/// owner decision 22), returned only once every check
/// [`hub_crypto::open_space_avatar`] performs has passed --
/// [`ScopedRoomUseCases::space_avatar_image`] never returns unverified
/// bytes. `media_type` is a MIME string (`"image/png"`/`"image/jpeg"`,
/// [`space_avatar_media_type_string`]), matching how
/// `super::projection::ScopedMessageAttachmentReference::media_type` already
/// exposes one as a plain `String` rather than the wire's own closed code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceAvatarImage {
    pub media_type: String,
    pub pixel_width: u16,
    pub pixel_height: u16,
    pub encoded: Vec<u8>,
}

/// The Space's current avatar ciphertext identity, resolved from locally
/// admitted state alone (ADR 0055 plan slice S24b, owner decision 22) --
/// enough for
/// [`crate::scoped_attachment_fetch::fetch_scoped_space_avatar_ciphertext`]
/// to download and verify it without that module (outside `scoped_room`)
/// needing to read Space governance or decode a governance action itself, the
/// same bridge role [`super::projection::ScopedRoomUseCases::scoped_message_view`]
/// already plays for an attachment reference. `pub(crate)`: not part of
/// this crate's own public surface, matching that method's own visibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopedSpaceAvatarReference {
    pub avatar_operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    /// The account that authored the current `SPACE_AVATAR_SET`, which a
    /// fetch no connected peer can serve dials directly (ADR 0055 plan slice
    /// S27). `None` only if that operation is not found in the Space scope.
    pub author_account_id: Option<AccountId>,
    /// Whether this device currently custodies the ciphertext -- the same
    /// physical-blob-ledger check
    /// `super::projection::ScopedRoomUseCases::scoped_attachment_blob_is_local`
    /// uses for an attachment reference's own availability, inlined here
    /// (a two-line lookup) rather than reused across that private method's
    /// own module boundary.
    pub available: bool,
}

/// A MIME string for `media_type`, shared by [`ScopedSpaceAvatarImage::media_type`]
/// and [`super::projection::ScopedSpaceAvatarSummary::media_type`]. Every
/// avatar this device itself sets is PNG or JPEG (`hub_net::validate_room_avatar`
/// accepts nothing else), but `RoomAvatarContentRef::validate_shape` does not
/// itself reject the third closed wire code (`WEBP`) on an operation admitted
/// from a peer, so this stays total -- a generic fallback, never a panic --
/// rather than assuming every admitted avatar was produced by this device's
/// own validation.
pub(super) fn space_avatar_media_type_string(media_type: RoomAvatarMediaType) -> &'static str {
    if media_type == RoomAvatarMediaType::PNG {
        "image/png"
    } else if media_type == RoomAvatarMediaType::JPEG {
        "image/jpeg"
    } else {
        "application/octet-stream"
    }
}

impl ScopedRoomUseCases {
    /// Sets `room_id`'s members-only Space avatar (`SPACE_AVATAR_SET`, ADR
    /// 0055 plan slice S24b, owner decision 22): validates `encoded`,
    /// encrypts it under a fresh content key, imports and durably owns the
    /// ciphertext exactly like an attachment's own
    /// (`super::attachment_authoring::ScopedRoomUseCases::send_with_attachments`),
    /// then authors one Space-governance operation carrying the image
    /// reference, content key and ciphertext binding.
    ///
    /// Refuses with `ScopedRejectReason::SpaceAvatarPermissionDenied`
    /// (surfaced as [`ScopedRoomError::Rejected`]) before any blob work at
    /// all if the local account does not currently hold `manage_space`
    /// (`hub_room::GovernanceState::permission_of`) -- the same rule the
    /// room's governance itself enforces at admission, checked here first so
    /// a member's refused attempt leaves no orphaned ciphertext behind.
    ///
    /// `staging_directory` holds the ciphertext only for the short window
    /// between encrypting it and handing it to `blobs` for import -- see
    /// `send_with_attachments`'s own "Blocking work off the executor" doc
    /// for why encryption itself runs on a blocking thread rather than
    /// inline, never read back from afterward.
    ///
    /// The avatar it replaces is released once the operation commits
    /// (owner decision 2026-10-24, [`Self::release_replaced_space_avatar`]).
    /// Setting the image the Space already shows, held here, authors nothing
    /// and returns the current avatar's operation.
    pub async fn set_space_avatar(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        encoded: Vec<u8>,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let precheck_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&precheck_state, room_id, account_id)?;
        match precheck_state.permission_of(account_id) {
            Some(permissions)
                if permissions.contains(RoomPermissions::MANAGE_SPACE)
                    || permissions.contains(RoomPermissions::EDIT_INFO) => {}
            _ => {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::SpaceAvatarPermissionDenied,
                ));
            }
        }

        let validated = hub_net::validate_room_avatar(encoded)?;
        let (image, encoded) = validated.into_parts();

        // The image the Space already shows, held here: nothing to change.
        let current = precheck_state.space_avatar();
        let current_hash = current.map(|current| current.avatar.ciphertext_blob_hash);
        if let Some(current) = current
            && current.avatar.image.branding_id == image.branding_id
        {
            let held = PhysicalBlobKey::from_bytes(*current.avatar.ciphertext_blob_hash.as_bytes());
            if self.app.store().physical_blobs().is_held(held)? {
                return Ok(current.operation_id);
            }
        }

        let staging_directory = staging_directory.to_path_buf();
        let image_for_task = image.clone();
        let task: BlockingContentTask<PreparedSpaceAvatar, ScopedRoomError> =
            BlockingContentTask::spawn(move |_cancelled| {
                encrypt_space_avatar_to_staging(
                    room_id,
                    &image_for_task,
                    &encoded,
                    &staging_directory,
                )
            });
        let PreparedSpaceAvatar { staging, encrypted } =
            task.wait().await.map_err(ScopedRoomError::from)??;

        let content_id = derive_space_avatar_content_id(room_id, image.branding_id);
        let key = PhysicalBlobKey::from_bytes(*encrypted.avatar.ciphertext_blob_hash.as_bytes());
        // Test 0.0.1 #23: the physical-blob barrier is held from the import
        // until the upload's owner is committed. Naming the pin wakes content
        // reconciliation, which records a held blob with no owner as an
        // unowned orphan stamped with its own, later clock; the owner added
        // after that was refused as a time regression
        // (`PhysicalBlobStoreError::InvalidTime`). The worker admits orphans
        // under this barrier and finds the owner committed once it gets it.
        let blob_operation = self.app.acquire_physical_blob_operation().await;
        self.release_stale_space_avatar_pin(blobs, content_id, current_hash, now_ms)
            .await?;
        blobs
            .import_pinned_scoped_attachment_ciphertext(
                staging.path(),
                content_id,
                encrypted.avatar.ciphertext_blob_hash,
                encrypted.avatar.ciphertext_bytes,
            )
            .await?;
        #[cfg(test)]
        run_custody_hook(&self.app, key, encrypted.avatar.ciphertext_bytes);
        self.app.store().physical_blobs().add_owner(
            key,
            encrypted.avatar.ciphertext_bytes,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
            },
            now_ms,
        )?;
        drop(blob_operation);
        // The blob store took its own copy on import (`add_path` uses
        // `ImportMode::Copy`), the same reasoning `stage_attachments`'s own
        // identical `drop(staging)` comment explains.
        drop(staging);

        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = self.current_space_avatar(room_id);

        let action = RoomSpaceAvatarSetAction {
            version: WireVersion::new(),
            avatar: Some(encrypted.avatar),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_avatar_set(&action)?;
        let space = authoring::space_scope(room_id);
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        // ADR 0055 plan slice S18: same reasoning as `rename_category`'s own
        // commit comment -- a new avatar changes this Space's own summary.
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;
        self.release_replaced_space_avatar(room_id, previous, now_ms);

        Ok(operation_id)
    }

    /// Clears `room_id`'s Space avatar (`SPACE_AVATAR_SET { avatar: None }`,
    /// ADR 0055 plan slice S24b, owner decision 22): an ordinary overwrite to
    /// "no avatar" (see `hub_room::ScopedSpaceAvatarState`'s own doc), not a
    /// distinct carrier -- same permission rule as [`Self::set_space_avatar`],
    /// left to `super::governance::sign` to surface since there is no blob
    /// work here to protect against an orphan. The cleared avatar is released
    /// once the operation commits ([`Self::release_replaced_space_avatar`]).
    pub fn clear_space_avatar(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();

        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let previous = state.space_avatar().map(|current| current.avatar.clone());

        let action = RoomSpaceAvatarSetAction {
            version: WireVersion::new(),
            avatar: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_avatar_set(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;
        self.release_replaced_space_avatar(room_id, previous, now_ms);

        Ok(operation_id)
    }

    fn current_space_avatar(&self, room_id: RoomId) -> Option<RoomScopedSpaceAvatar> {
        let state = governance::state(&self.app, room_id).ok()?;
        state.space_avatar().map(|current| current.avatar.clone())
    }

    /// Owner decision 2026-10-24: once the local account's
    /// `SPACE_AVATAR_SET` committed, releases this device's custody of
    /// `previous`, the avatar it replaced or cleared, unless the Space's
    /// current avatar still names it (a concurrent set ordered after this
    /// one). The upload (`PhysicalBlobOwnerKind::ScopedAttachment`) and a
    /// fetched copy go; a mirrored Space's copy stays. Custody is per Space
    /// (the content id names the room), so another Space's avatar is never
    /// touched. The blob then waits for the content collection. Best effort:
    /// an avatar kept by mistake costs only its own bytes.
    fn release_replaced_space_avatar(
        &self,
        room_id: RoomId,
        previous: Option<RoomScopedSpaceAvatar>,
        now_ms: u64,
    ) {
        let Some(previous) = previous else {
            return;
        };
        if self
            .current_space_avatar(room_id)
            .is_none_or(|current| current.ciphertext_blob_hash != previous.ciphertext_blob_hash)
        {
            let content_id = derive_space_avatar_content_id(room_id, previous.image.branding_id);
            let removal = PhysicalBlobOwnerRemoval {
                key: PhysicalBlobKey::from_bytes(*previous.ciphertext_blob_hash.as_bytes()),
                exact_bytes: previous.ciphertext_bytes,
                owners: vec![
                    PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
                    },
                    PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id),
                    },
                ],
                now_ms,
            };
            if let Err(error) = self
                .app
                .store()
                .physical_blobs()
                .remove_owners(std::slice::from_ref(&removal))
            {
                tracing::debug!(?error, "space avatar: the replaced avatar was not released");
            }
        }
    }

    /// Test 0.0.1 #23: clears what an earlier set of the same image left
    /// under `content_id` -- the pin and upload of a set that failed after
    /// its import, or an avatar replaced since and not collected yet -- so
    /// that pin, naming the older ciphertext, does not refuse this set's own
    /// as a conflict. Never touches `current`, the Space's current avatar
    /// ciphertext, nor a pin another owner (a mirrored Space's copy) still
    /// holds. The caller holds the physical-blob barrier.
    async fn release_stale_space_avatar_pin(
        &self,
        blobs: &FilesystemBlobStore,
        content_id: ContentId,
        current: Option<CiphertextBlobHash>,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let Some(stale) = blobs.scoped_attachment_pin(content_id).await? else {
            return Ok(());
        };
        if Some(stale.hash) == current {
            return Ok(());
        }
        let key = PhysicalBlobKey::from_bytes(*stale.hash.as_bytes());
        let physical = self.app.store().physical_blobs();
        if let Some(record) = physical.get(key)? {
            physical.remove_owners(&[PhysicalBlobOwnerRemoval {
                key,
                exact_bytes: record.exact_bytes,
                owners: vec![
                    PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
                    },
                    PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id),
                    },
                ],
                now_ms,
            }])?;
            if !physical.owners(key, 1)?.is_empty() {
                return Ok(());
            }
        }
        blobs.remove_scoped_attachment_pin_if_hash(stale).await?;
        Ok(())
    }

    /// Reads and verifies `room_id`'s current Space avatar image (ADR 0055
    /// plan slice S24b, owner decision 22): `Ok(None)` when the Space has no
    /// avatar set, [`ScopedRoomError::SpaceAvatarNotDownloaded`] when one is
    /// set but this device has not fetched its ciphertext yet
    /// (`crate::AccountAttachmentFetcher::fetch_scoped_space_avatar`), else the
    /// exact bytes [`hub_crypto::open_space_avatar`] verifies. Refuses with
    /// [`ScopedRoomError::NotSpaceMember`] for a local account that is not
    /// (or is no longer) a Space member, the same standing check
    /// [`super::ScopedRoomUseCases::space_members`] already uses.
    pub async fn space_avatar_image(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
    ) -> Result<Option<ScopedSpaceAvatarImage>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        let Some(current) = state.space_avatar() else {
            return Ok(None);
        };
        let avatar = &current.avatar;

        let key = PhysicalBlobKey::from_bytes(*avatar.ciphertext_blob_hash.as_bytes());
        if !self.app.store().physical_blobs().is_held(key)? {
            return Err(ScopedRoomError::SpaceAvatarNotDownloaded { room_id });
        }

        let (stored, reader) = blobs
            .open_verified_ciphertext(avatar.ciphertext_blob_hash)
            .await?;
        if stored.hash != avatar.ciphertext_blob_hash
            || stored.ciphertext_size != avatar.ciphertext_bytes
        {
            return Err(ScopedRoomError::SpaceAvatarNotDownloaded { room_id });
        }
        // Bounded read: `avatar.ciphertext_bytes` is this device's own
        // recorded expectation (from the admitted `SPACE_AVATAR_SET`, itself
        // bounded by `RoomScopedSpaceAvatar::validate_shape`, well under a
        // megabyte); `+ 1` lets a too-long stream be detected as a length
        // mismatch below rather than silently truncated, matching
        // `crate::room_avatar_asset::resolve_room_avatar_asset`'s own
        // identical idiom for the legacy public avatar blob.
        let limit = avatar.ciphertext_bytes + 1;
        let mut ciphertext = Vec::with_capacity(avatar.ciphertext_bytes as usize);
        reader.take(limit).read_to_end(&mut ciphertext).await?;
        if ciphertext.len() as u64 != avatar.ciphertext_bytes {
            return Err(ScopedRoomError::SpaceAvatarNotDownloaded { room_id });
        }

        let plaintext = open_space_avatar(room_id, avatar, &ciphertext)?;
        Ok(Some(ScopedSpaceAvatarImage {
            media_type: space_avatar_media_type_string(avatar.image.media_type).to_owned(),
            pixel_width: avatar.image.pixel_width,
            pixel_height: avatar.image.pixel_height,
            encoded: plaintext,
        }))
    }

    /// The Space's current avatar ciphertext identity (ADR 0055 plan slice
    /// S24b, owner decision 22) -- see [`ScopedSpaceAvatarReference`]'s own
    /// doc for exactly what this resolves and why it exists. `Ok(None)`
    /// covers "no avatar currently set", never an error; the local account
    /// not being (or no longer being) a Space member is still refused with
    /// [`ScopedRoomError::NotSpaceMember`], the same standing check
    /// [`Self::space_avatar_image`] uses.
    pub(crate) fn current_space_avatar_reference(
        &self,
        room_id: RoomId,
    ) -> Result<Option<ScopedSpaceAvatarReference>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let store = self.app.store();
        let space = authoring::space_scope(room_id);
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        let Some(current) = state.space_avatar() else {
            return Ok(None);
        };
        let content_id = derive_space_avatar_content_id(room_id, current.avatar.image.branding_id);
        let key = PhysicalBlobKey::from_bytes(*current.avatar.ciphertext_blob_hash.as_bytes());
        let available = self.app.store().physical_blobs().is_held(key)?;
        let author_account_id =
            authoring::find_scope_operation(store, space, current.operation_id)?
                .map(|operation| operation.unsigned.id_body.author_account_id);
        Ok(Some(ScopedSpaceAvatarReference {
            avatar_operation_id: current.operation_id,
            author_account_id,
            content_id,
            ciphertext_blob_hash: current.avatar.ciphertext_blob_hash,
            ciphertext_bytes: current.avatar.ciphertext_bytes,
            available,
        }))
    }
}

/// [`ScopedRoomUseCases::set_space_avatar`]'s off-executor encryption
/// result: the staged ciphertext file plus the encrypted avatar carrier
/// ready to embed in a `SPACE_AVATAR_SET` action. Mirrors
/// `super::attachment_authoring`'s own `PreparedEncryption`.
struct PreparedSpaceAvatar {
    staging: tempfile::NamedTempFile,
    encrypted: EncryptedSpaceAvatar,
}

/// Runs entirely on a blocking thread (see `super::attachment_authoring`'s
/// own "Blocking work off the executor" doc for why): encrypts `encoded`
/// under a fresh random content key and writes the ciphertext to a fresh
/// [`tempfile::NamedTempFile`] inside `staging_directory`, ready to hand to
/// [`hub_net::FilesystemBlobStore::import_pinned_scoped_attachment_ciphertext`]
/// without ever reading it back into memory.
fn encrypt_space_avatar_to_staging(
    room_id: RoomId,
    image: &RoomAvatarContentRef,
    encoded: &[u8],
    staging_directory: &Path,
) -> Result<PreparedSpaceAvatar, ScopedRoomError> {
    let mut entropy = OsEntropy;
    let encrypted = encrypt_space_avatar(room_id, image, encoded, &mut entropy)?;
    let mut staging = tempfile::NamedTempFile::new_in(staging_directory)?;
    std::io::Write::write_all(staging.as_file_mut(), &encrypted.ciphertext)?;
    staging.as_file().sync_all()?;
    Ok(PreparedSpaceAvatar { staging, encrypted })
}

/// What a test runs where content reconciliation may act on the imported
/// avatar ciphertext before its owner is committed: the app, the blob key and
/// its size.
#[cfg(test)]
type CustodyHook = Box<dyn FnMut(&crate::HubApp, PhysicalBlobKey, u64)>;

#[cfg(test)]
thread_local! {
    static CUSTODY_HOOK: std::cell::RefCell<Option<CustodyHook>> =
        const { std::cell::RefCell::new(None) };
}

/// Clears the hook [`set_custody_hook`] installed when dropped.
#[cfg(test)]
pub(super) struct CustodyHookGuard;

#[cfg(test)]
impl Drop for CustodyHookGuard {
    fn drop(&mut self) {
        CUSTODY_HOOK.with(|slot| slot.borrow_mut().take());
    }
}

/// Runs `hook` in every [`ScopedRoomUseCases::set_space_avatar`] on this
/// thread between the ciphertext's import and its owner's commit.
#[cfg(test)]
pub(super) fn set_custody_hook(hook: CustodyHook) -> CustodyHookGuard {
    CUSTODY_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    CustodyHookGuard
}

#[cfg(test)]
fn run_custody_hook(app: &crate::HubApp, key: PhysicalBlobKey, bytes: u64) {
    CUSTODY_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(app, key, bytes);
        }
    });
}
