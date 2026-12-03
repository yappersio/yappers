//! Channel covers and the Space banner (2026-11-29 covers): an encrypted
//! image a channel's header or the Space's sidebar shows behind its title.
//!
//! A cover rides the Space avatar's pipeline (`super::space_avatar`)
//! unchanged -- validated (`hub_net::validate_room_cover`: the cover bounds,
//! no metadata), encrypted under a fresh key bound to its Space and slot
//! (`hub_crypto::encrypt_space_cover`), its ciphertext imported and owned as
//! an upload, served on a session permit and fetched from any member who
//! holds it (`crate::scoped_attachment_fetch`) -- but its record is the
//! subject's own setting: a channel's cover is `CHANNEL_UPDATED`'s
//! `ext.cover` in that channel's authority scope, so only its readers learn
//! it; the banner is `SPACE_UPDATED`'s `ext.banner` in the Space scope, as
//! public to the Space as its avatar. Both are latest-state: the latest set
//! or clear decides, so whoever outranks the author (the owner always) can
//! replace or remove it. One record by reference, fetched lazily by a reader
//! that opens the channel or Space; nothing happens per member.
//!
//! Never brick: a cover that is unknown, malformed or not fetchable only
//! leaves the header without it -- nothing here gates a channel.

use std::path::Path;
use std::sync::atomic::Ordering;

use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomId, RoomOperationId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    room_metadata::RoomAvatarContentRef,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        ChannelUpdatedExt, RoomChannelUpdatedAction, RoomScopedControlAction, RoomScopedCover,
        RoomScopedSpaceAvatar, RoomSpaceUpdatedAction, RoomSpaceUpdatedExt,
    },
    room_scoped_session::RoomScopedAttachmentPermitRefusal,
    wire::WireVersion,
};
use hub_crypto::{
    CoverSlot, DeviceKeyBundle, EncryptedSpaceAvatar, OsEntropy, derive_space_cover_content_id,
    encrypt_space_cover, open_space_cover,
};
use hub_net::FilesystemBlobStore;
use hub_room::{GovernanceState, ScopedCoverState, ScopedRejectReason};
use hub_store::{
    MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobOwnerRemoval, SpaceImageRelease, SpaceImageSlot,
};
use tokio::io::AsyncReadExt;

use super::{
    ScopedRoomError, ScopedRoomUseCases,
    attachment_permit::ScopedAttachmentPermitOutcome,
    authoring,
    channel_settings::require_live_channel,
    governance, require_channel_manager,
    space_avatar::{ScopedSpaceAvatarImage, space_avatar_media_type_string, verify_opened_image},
};
use crate::{StateInvalidationScope, content_blocking::BlockingContentTask};

/// What a reader needs to show a cover: the record that set it (its cache
/// version), the image's shape, the focal point and whether this device
/// already holds the ciphertext (else fetch it first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedCoverSummary {
    pub operation_id: RoomOperationId,
    pub media_type: String,
    pub pixel_width: u16,
    pub pixel_height: u16,
    pub encoded_bytes: u32,
    pub focal_x: u8,
    pub focal_y: u8,
    pub available: bool,
}

/// A cover's ciphertext identity resolved from local state, for
/// `crate::scoped_attachment_fetch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopedCoverReference {
    pub operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub author_account_id: Option<AccountId>,
    pub available: bool,
}

/// The current cover of `slot` in `state`, `None` for none.
fn current_cover(state: &GovernanceState, slot: CoverSlot) -> Option<&ScopedCoverState> {
    match slot {
        CoverSlot::SpaceBanner => state.space_banner(),
        CoverSlot::Channel(channel_id) => state.channel_cover(channel_id),
    }
}

/// Whether `account_id` may see `slot`'s cover: a member for the banner, a
/// reader of the channel for its cover.
fn may_see(state: &GovernanceState, account_id: AccountId, slot: CoverSlot) -> bool {
    if !state.is_member(account_id) {
        return false;
    }
    match slot {
        CoverSlot::SpaceBanner => true,
        CoverSlot::Channel(channel_id) => {
            !state.is_channel_archived(channel_id)
                && state.channel_access(account_id, channel_id).is_some()
        }
    }
}

impl ScopedRoomUseCases {
    /// A summary of `cover` for a list view.
    pub(super) fn cover_summary(
        &self,
        cover: &ScopedCoverState,
    ) -> Result<ScopedCoverSummary, ScopedRoomError> {
        let image = &cover.cover.image;
        Ok(ScopedCoverSummary {
            operation_id: cover.operation_id,
            media_type: space_avatar_media_type_string(image.image.media_type).to_owned(),
            pixel_width: image.image.pixel_width,
            pixel_height: image.image.pixel_height,
            encoded_bytes: image.image.encoded_bytes,
            focal_x: cover.cover.focal_x,
            focal_y: cover.cover.focal_y,
            available: self
                .app
                .store()
                .physical_blobs()
                .is_held(PhysicalBlobKey::from_bytes(
                    *image.ciphertext_blob_hash.as_bytes(),
                ))?,
        })
    }

    /// Sets `slot`'s cover in `room_id`: `encoded` is a new image (validated,
    /// encrypted and imported like the Space avatar's) or `None` to keep the
    /// current image and move only the focal point (`focal_x`/`focal_y`,
    /// percent, at most 100). Refuses before any blob work an account that
    /// may not edit the subject -- `manage_space` or `edit_info` for the
    /// banner, as for the avatar; `manage_channels` and access for a channel
    /// cover, as for its name. The image the subject already shows, held
    /// here, is reused rather than encrypted again. The replaced image's
    /// custody is released once the record lands ([`release_replaced_images`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn set_cover(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        slot: CoverSlot,
        encoded: Option<Vec<u8>>,
        focal_x: u8,
        focal_y: u8,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        self.require_cover_editor(&state, room_id, account_id, slot)?;
        let current = current_cover(&state, slot).map(|current| current.cover.image.clone());

        let image = match encoded {
            None => current
                .clone()
                .ok_or(ScopedRoomError::NoCover { room_id })?,
            Some(encoded) => {
                let (reference, encoded) = hub_net::validate_room_cover(encoded)?.into_parts();
                let held = current.as_ref().filter(|current| {
                    current.image.branding_id == reference.branding_id
                        && self
                            .app
                            .store()
                            .physical_blobs()
                            .is_held(PhysicalBlobKey::from_bytes(
                                *current.ciphertext_blob_hash.as_bytes(),
                            ))
                            .unwrap_or(false)
                });
                match held {
                    Some(held) => held.clone(),
                    None => {
                        self.import_cover(
                            blobs,
                            room_id,
                            slot,
                            reference,
                            encoded,
                            staging_directory,
                            now_ms,
                        )
                        .await?
                    }
                }
            }
        };
        let cover = RoomScopedCover {
            version: WireVersion::new(),
            image,
            focal_x,
            focal_y,
        };
        cover.validate_shape()?;
        self.author_cover(device, room_id, slot, Some(cover), now_ms)
    }

    /// Clears `slot`'s cover (the same refusals as [`Self::set_cover`]); the
    /// cleared image's custody goes once the record lands
    /// ([`release_replaced_images`]).
    pub fn clear_cover(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        slot: CoverSlot,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        self.require_cover_editor(&state, room_id, account_id, slot)?;
        self.author_cover(device, room_id, slot, None, now_ms)
    }

    fn require_cover_editor(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        account_id: AccountId,
        slot: CoverSlot,
    ) -> Result<(), ScopedRoomError> {
        match slot {
            CoverSlot::SpaceBanner => {
                super::channel_settings::require_live_space(state)?;
                match state.permission_of(account_id) {
                    Some(permissions)
                        if permissions.contains(RoomPermissions::MANAGE_SPACE)
                            || permissions.contains(RoomPermissions::EDIT_INFO) =>
                    {
                        Ok(())
                    }
                    _ => Err(ScopedRoomError::Rejected(
                        ScopedRejectReason::SpaceUpdatePermissionDenied,
                    )),
                }
            }
            CoverSlot::Channel(channel_id) => {
                require_live_channel(state, channel_id)?;
                require_channel_manager(
                    state,
                    room_id,
                    channel_id,
                    account_id,
                    ScopedRejectReason::ChannelUpdatePermissionDenied,
                )
            }
        }
    }

    /// Test-only: signs `slot`'s cover for `encoded` under `reference`
    /// without validating the bytes against it -- what a hostile manager's
    /// own client could sign -- so a reader's checks can be proven.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn set_cover_unchecked(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        slot: CoverSlot,
        reference: RoomAvatarContentRef,
        encoded: Vec<u8>,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let image = self
            .import_cover(
                blobs,
                room_id,
                slot,
                reference,
                encoded,
                staging_directory,
                now_ms,
            )
            .await?;
        let cover = RoomScopedCover {
            version: WireVersion::new(),
            image,
            focal_x: 50,
            focal_y: 50,
        };
        self.author_cover(device, room_id, slot, Some(cover), now_ms)
    }

    /// Encrypts and imports a new cover image, owned as this device's
    /// upload, as `super::space_avatar` does for the avatar.
    #[allow(clippy::too_many_arguments)]
    async fn import_cover(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        slot: CoverSlot,
        reference: RoomAvatarContentRef,
        encoded: Vec<u8>,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<RoomScopedSpaceAvatar, ScopedRoomError> {
        let staging_directory = staging_directory.to_path_buf();
        let image_for_task = reference.clone();
        let task: BlockingContentTask<
            (tempfile::NamedTempFile, EncryptedSpaceAvatar),
            ScopedRoomError,
        > = BlockingContentTask::spawn(move |_cancelled| {
            let encrypted =
                encrypt_space_cover(room_id, slot, &image_for_task, &encoded, &mut OsEntropy)?;
            let mut staging = tempfile::NamedTempFile::new_in(&staging_directory)?;
            std::io::Write::write_all(staging.as_file_mut(), &encrypted.ciphertext)?;
            staging.as_file().sync_all()?;
            Ok((staging, encrypted))
        });
        let (staging, encrypted) = task.wait().await.map_err(ScopedRoomError::from)??;

        let content_id = derive_space_cover_content_id(room_id, slot, reference.branding_id);
        let key = PhysicalBlobKey::from_bytes(*encrypted.avatar.ciphertext_blob_hash.as_bytes());
        // The physical-blob barrier is held from the import until the
        // upload's owner is committed, as for the avatar (test 0.0.1 #23).
        let blob_operation = self.app.acquire_physical_blob_operation().await;
        self.release_stale_cover_pin(blobs, content_id, now_ms)
            .await?;
        blobs
            .import_pinned_scoped_attachment_ciphertext(
                staging.path(),
                content_id,
                encrypted.avatar.ciphertext_blob_hash,
                encrypted.avatar.ciphertext_bytes,
            )
            .await?;
        self.app.store().physical_blobs().add_owner(
            key,
            encrypted.avatar.ciphertext_bytes,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
            },
            now_ms,
        )?;
        drop(blob_operation);
        drop(staging);
        Ok(encrypted.avatar)
    }

    /// Clears what an earlier upload of the same image left pinned under
    /// `content_id` (a set that failed after its import, or an image
    /// replaced since and not collected yet), unless another owner still
    /// holds it. The caller holds the physical-blob barrier.
    async fn release_stale_cover_pin(
        &self,
        blobs: &FilesystemBlobStore,
        content_id: ContentId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let Some(stale) = blobs.scoped_attachment_pin(content_id).await? else {
            return Ok(());
        };
        let key = PhysicalBlobKey::from_bytes(*stale.hash.as_bytes());
        let physical = self.app.store().physical_blobs();
        if let Some(record) = physical.get(key)? {
            physical.remove_owners(&[cover_owner_removal(
                key,
                record.exact_bytes,
                content_id,
                now_ms,
            )])?;
            if !physical.owners(key, 1)?.is_empty() {
                return Ok(());
            }
        }
        blobs.remove_scoped_attachment_pin_if_hash(stale).await?;
        Ok(())
    }

    /// Signs and commits the record that sets (`Some`) or clears (`None`)
    /// `slot`'s cover.
    fn author_cover(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        slot: CoverSlot,
        cover: Option<RoomScopedCover>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        match slot {
            CoverSlot::SpaceBanner => {
                let action = RoomSpaceUpdatedAction {
                    version: WireVersion::new(),
                    name: None,
                    description: None,
                    ext: RoomSpaceUpdatedExt {
                        banner: Some(cover),
                        ..Default::default()
                    },
                };
                action.validate_shape()?;
                let control = RoomScopedControlAction::space_updated(&action)?;
                self.author_space_setting(
                    device,
                    room_id,
                    &control,
                    vec![
                        StateInvalidationScope::SpaceList,
                        StateInvalidationScope::Space { room_id },
                    ],
                    now_ms,
                )
            }
            CoverSlot::Channel(channel_id) => {
                let action = RoomChannelUpdatedAction {
                    version: WireVersion::new(),
                    name: None,
                    topic: None,
                    icon: None,
                    ext: ChannelUpdatedExt {
                        cover: Some(cover),
                        ..Default::default()
                    },
                };
                action.validate_shape()?;
                let control = RoomScopedControlAction::channel_updated(&action)?;
                self.author_channel_setting(
                    device,
                    room_id,
                    channel_id,
                    &control,
                    ScopedRejectReason::ChannelUpdatePermissionDenied,
                    vec![
                        StateInvalidationScope::Space { room_id },
                        StateInvalidationScope::SpaceChannel {
                            room_id,
                            channel_id,
                        },
                    ],
                    now_ms,
                )
            }
        }
    }

    /// Reads and verifies `slot`'s current cover image: `Ok(None)` for none,
    /// [`ScopedRoomError::CoverNotDownloaded`] while this device does not
    /// hold its ciphertext (fetch it first), else the exact bytes
    /// [`hub_crypto::open_space_cover`] verifies. Refuses a local account
    /// that may not see it (no member, or no reader of the channel).
    pub async fn cover_image(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        slot: CoverSlot,
    ) -> Result<Option<ScopedSpaceAvatarImage>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !may_see(&state, local_account_id, slot) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        let Some(current) = current_cover(&state, slot) else {
            return Ok(None);
        };
        let image = current.cover.image.clone();
        let key = PhysicalBlobKey::from_bytes(*image.ciphertext_blob_hash.as_bytes());
        if !self.app.store().physical_blobs().is_held(key)? {
            return Err(ScopedRoomError::CoverNotDownloaded { room_id });
        }
        let (stored, reader) = blobs
            .open_verified_ciphertext(image.ciphertext_blob_hash)
            .await?;
        if stored.hash != image.ciphertext_blob_hash
            || stored.ciphertext_size != image.ciphertext_bytes
        {
            return Err(ScopedRoomError::CoverNotDownloaded { room_id });
        }
        // Bounded by the record's own size, itself bounded by the cover
        // bounds; `+ 1` detects a too-long stream.
        let mut ciphertext = Vec::with_capacity(image.ciphertext_bytes as usize);
        reader
            .take(image.ciphertext_bytes + 1)
            .read_to_end(&mut ciphertext)
            .await?;
        if ciphertext.len() as u64 != image.ciphertext_bytes {
            return Err(ScopedRoomError::CoverNotDownloaded { room_id });
        }
        let plaintext = open_space_cover(room_id, slot, &image, &ciphertext)?;
        let plaintext = verify_opened_image(
            room_id,
            plaintext,
            &image.image,
            hub_net::validate_room_cover,
        )
        .await?;
        Ok(Some(ScopedSpaceAvatarImage {
            media_type: space_avatar_media_type_string(image.image.media_type).to_owned(),
            pixel_width: image.image.pixel_width,
            pixel_height: image.image.pixel_height,
            encoded: plaintext,
        }))
    }

    /// `slot`'s current cover ciphertext identity, `Ok(None)` for none.
    /// Refuses a local account that may not see it.
    pub(crate) fn current_cover_reference(
        &self,
        room_id: RoomId,
        slot: CoverSlot,
    ) -> Result<Option<ScopedCoverReference>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !may_see(&state, local_account_id, slot) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        let Some(current) = current_cover(&state, slot) else {
            return Ok(None);
        };
        let image = &current.cover.image;
        let key = PhysicalBlobKey::from_bytes(*image.ciphertext_blob_hash.as_bytes());
        let scope = match slot {
            CoverSlot::SpaceBanner => authoring::space_scope(room_id),
            CoverSlot::Channel(channel_id) => authoring::channel_scope(room_id, channel_id),
        };
        let author_account_id =
            authoring::find_scope_operation(self.app.store(), scope, current.operation_id)?
                .map(|operation| operation.unsigned.id_body.author_account_id);
        Ok(Some(ScopedCoverReference {
            operation_id: current.operation_id,
            content_id: derive_space_cover_content_id(room_id, slot, image.image.branding_id),
            ciphertext_blob_hash: image.ciphertext_blob_hash,
            ciphertext_bytes: image.ciphertext_bytes,
            author_account_id,
            available: self.app.store().physical_blobs().is_held(key)?,
        }))
    }

    /// The permit for a cover a peer names by the record that set it, if
    /// `origin_operation_id` is the current banner's or a live channel's
    /// current cover's: granted to a peer that may see it while this device
    /// custodies the image. `None` when it names no current cover.
    pub(super) fn resolve_cover_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        state: &GovernanceState,
    ) -> Result<Option<ScopedAttachmentPermitOutcome>, ScopedRoomError> {
        let slot = if state
            .space_banner()
            .is_some_and(|banner| banner.operation_id == origin_operation_id)
        {
            CoverSlot::SpaceBanner
        } else if let Some(channel_id) = state.channel_with_cover(origin_operation_id) {
            CoverSlot::Channel(channel_id)
        } else {
            return Ok(None);
        };
        let Some(current) = current_cover(state, slot) else {
            return Ok(None);
        };
        if !may_see(state, peer_account_id, slot) {
            return Ok(Some(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE,
            )));
        }
        let image = &current.cover.image;
        let content_id = derive_space_cover_content_id(room_id, slot, image.image.branding_id);
        let key = PhysicalBlobKey::from_bytes(*image.ciphertext_blob_hash.as_bytes());
        let custodied = self
            .app
            .store()
            .physical_blobs()
            .owners(key, MAX_PHYSICAL_BLOB_OWNERS)?
            .into_iter()
            .any(|owner| {
                matches!(
                    owner.kind,
                    PhysicalBlobOwnerKind::ScopedAttachment(owned)
                        | PhysicalBlobOwnerKind::ScopedAttachmentCopy(owned)
                        | PhysicalBlobOwnerKind::ScopedAttachmentMirror(owned)
                        if owned == content_id
                )
            });
        if !custodied {
            return Ok(Some(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED,
            )));
        }
        Ok(Some(ScopedAttachmentPermitOutcome::Granted {
            channel_id: match slot {
                CoverSlot::SpaceBanner => None,
                CoverSlot::Channel(channel_id) => Some(channel_id),
            },
            content_id,
            ciphertext_blob_hash: image.ciphertext_blob_hash,
            ciphertext_bytes: image.ciphertext_bytes,
        }))
    }
}

fn cover_owner_removal(
    key: PhysicalBlobKey,
    exact_bytes: u64,
    content_id: ContentId,
    now_ms: u64,
) -> PhysicalBlobOwnerRemoval {
    PhysicalBlobOwnerRemoval {
        key,
        exact_bytes,
        owners: vec![
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
            },
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id),
            },
        ],
        now_ms,
    }
}

/// The image `slot` shows in `state` and the record that set it.
fn current_image(
    state: &GovernanceState,
    slot: SpaceImageSlot,
) -> Option<(RoomOperationId, &RoomScopedSpaceAvatar)> {
    let cover = match slot {
        SpaceImageSlot::Avatar => {
            return state
                .space_avatar()
                .map(|current| (current.operation_id, &current.avatar));
        }
        SpaceImageSlot::Banner => CoverSlot::SpaceBanner,
        SpaceImageSlot::Channel(channel_id) => CoverSlot::Channel(channel_id),
    };
    current_cover(state, cover).map(|current| (current.operation_id, &current.cover.image))
}

/// Whether `slot` shows the image whose ciphertext is `hash` in `state`.
fn shows(state: &GovernanceState, slot: SpaceImageSlot, hash: CiphertextBlobHash) -> bool {
    current_image(state, slot).is_some_and(|(_, image)| image.ciphertext_blob_hash == hash)
}

/// The content id `image` is kept under in `slot`.
fn image_content_id(
    room_id: RoomId,
    slot: SpaceImageSlot,
    image: &RoomScopedSpaceAvatar,
) -> ContentId {
    let branding_id = image.image.branding_id;
    match slot {
        SpaceImageSlot::Avatar => hub_crypto::derive_space_avatar_content_id(room_id, branding_id),
        SpaceImageSlot::Banner => {
            derive_space_cover_content_id(room_id, CoverSlot::SpaceBanner, branding_id)
        }
        SpaceImageSlot::Channel(channel_id) => {
            derive_space_cover_content_id(room_id, CoverSlot::Channel(channel_id), branding_id)
        }
    }
}

fn image_owner_removal(
    kind: PhysicalBlobOwnerKind,
    hash: CiphertextBlobHash,
    exact_bytes: u64,
    now_ms: u64,
) -> PhysicalBlobOwnerRemoval {
    PhysicalBlobOwnerRemoval {
        key: PhysicalBlobKey::from_bytes(*hash.as_bytes()),
        exact_bytes,
        owners: vec![PhysicalBlobOwner { kind }],
        now_ms,
    }
}

fn upload_removal(release: &SpaceImageRelease, now_ms: u64) -> PhysicalBlobOwnerRemoval {
    image_owner_removal(
        PhysicalBlobOwnerKind::ScopedAttachment(release.content_id),
        release.ciphertext_blob_hash,
        release.ciphertext_bytes,
        now_ms,
    )
}

fn wall_clock_ms() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

/// 2026-11-30 review: once governance lands -- this device's own record or
/// one admitted from a peer -- every Space image `before` showed and `after`
/// no longer shows loses this device's custody: the avatar, the banner and
/// each channel's cover. A fetched copy goes at once. This device's own
/// upload goes once the replacing record is settled -- older than the loss
/// window ([`ALLOWED_CLOCK_SKEW_MS`]) -- so a loss that re-judges the
/// replacement (ADR 0066) cannot leave the image showing again with its only
/// copy gone. The wait is durable, one row per slot
/// ([`hub_store::SpaceImageRelease`]), so a restart inside it still finishes
/// the release ([`release_settled_image_uploads`], which the content
/// reconciliation also runs). A mirrored Space's copy stays, as for an
/// attachment. So a member that fetched a replaced cover keeps none of it,
/// and a Space's images cost each device only the current ones. Linear in
/// the channels `before` gives a cover, once per landing that changed
/// governance; nothing per member.
pub(super) fn release_replaced_images(
    app: &crate::HubApp,
    room_id: RoomId,
    before: Option<&GovernanceState>,
    after: &GovernanceState,
) {
    let Some(now_ms) = wall_clock_ms() else {
        return;
    };
    if let Some(before) = before {
        release_replaced_images_at(app, room_id, before, after, now_ms);
    }
    release_settled_image_uploads(app, now_ms);
}

fn release_replaced_images_at(
    app: &crate::HubApp,
    room_id: RoomId,
    before: &GovernanceState,
    after: &GovernanceState,
    now_ms: u64,
) {
    let mut slots = vec![SpaceImageSlot::Avatar, SpaceImageSlot::Banner];
    slots.extend(
        before
            .channels()
            .filter(|(_, channel)| channel.cover.is_some())
            .map(|(channel_id, _)| SpaceImageSlot::Channel(channel_id)),
    );
    let store = app.store();
    let mut removals = Vec::new();
    for slot in slots {
        let Some((_, old)) = current_image(before, slot) else {
            continue;
        };
        let replacing = current_image(after, slot);
        if replacing.is_some_and(|(_, now)| now.ciphertext_blob_hash == old.ciphertext_blob_hash) {
            continue;
        }
        let content_id = image_content_id(room_id, slot, old);
        removals.push(image_owner_removal(
            PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id),
            old.ciphertext_blob_hash,
            old.ciphertext_bytes,
            now_ms,
        ));
        // Only this device's own upload waits: a member holds a fetched copy,
        // released above, and no upload of the image.
        let upload = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
        };
        let own_upload = store
            .physical_blobs()
            .has_exact_owner(
                PhysicalBlobKey::from_bytes(*old.ciphertext_blob_hash.as_bytes()),
                old.ciphertext_bytes,
                &upload,
            )
            .unwrap_or(false);
        if !own_upload {
            continue;
        }
        // The replacing record's signed time, never before it landed here, so
        // a backdated replacement cannot settle early; a clear names no image,
        // so its landing stands for it.
        let replaced_at = replacing
            .and_then(|(operation_id, _)| after.created_at(operation_id))
            .map_or(now_ms, |created_at| created_at.max(now_ms));
        let release = SpaceImageRelease {
            content_id,
            ciphertext_blob_hash: old.ciphertext_blob_hash,
            ciphertext_bytes: old.ciphertext_bytes,
            due_at_ms: replaced_at.saturating_add(ALLOWED_CLOCK_SKEW_MS),
        };
        match store.put_space_image_release(room_id, slot, &release) {
            Ok(overwritten) => {
                app.scoped_room_runtime
                    .next_image_release_ms
                    .fetch_min(release.due_at_ms, Ordering::AcqRel);
                // A slot waits for one upload: the one a newer replacement
                // pushes out goes now, unless the slot shows it again.
                if let Some(previous) = overwritten
                    && !shows(after, slot, previous.ciphertext_blob_hash)
                {
                    removals.push(upload_removal(&previous, now_ms));
                }
            }
            Err(error) => {
                // Kept, not released now (members may still fetch it before the replacement
                // settles): the next settle pass notes it again, and releases it in time.
                tracing::debug!(
                    ?error,
                    "covers: a replaced Space image upload was not noted; noted again later"
                );
                let runtime = &app.scoped_room_runtime;
                runtime
                    .unnoted_image_releases
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((room_id, slot, release));
                runtime.next_image_release_ms.fetch_min(
                    now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS),
                    Ordering::AcqRel,
                );
            }
        }
    }
    if !removals.is_empty()
        && let Err(error) = store.physical_blobs().remove_owners(&removals)
    {
        tracing::debug!(
            ?error,
            "covers: a replaced Space image copy was not released"
        );
    }
}

/// Notes again the waits a replacement could not write, each in its slot's row. A slot that
/// already waits for a newer replacement pushes the older upload out, which goes now unless
/// the slot shows it again, as when the row was overwritten. One that fails again waits for
/// the pass at `retry_at`.
fn note_unnoted_image_releases(app: &crate::HubApp, retry_at: u64) {
    let runtime = &app.scoped_room_runtime;
    let unnoted = std::mem::take(
        &mut *runtime
            .unnoted_image_releases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    if unnoted.is_empty() {
        return;
    }
    let store = app.store();
    let mut failed = Vec::new();
    let mut removals = Vec::new();
    let now_ms = retry_at.saturating_sub(ALLOWED_CLOCK_SKEW_MS);
    for (room_id, slot, release) in unnoted {
        let waiting = store.space_image_releases().map(|rows| {
            rows.iter()
                .any(|(room, row_slot, _)| *room == room_id && *row_slot == slot)
        });
        match waiting {
            Ok(false) => match store.put_space_image_release(room_id, slot, &release) {
                Ok(_) => {
                    runtime
                        .next_image_release_ms
                        .fetch_min(release.due_at_ms, Ordering::AcqRel);
                }
                Err(_) => failed.push((room_id, slot, release)),
            },
            Ok(true) => match governance::state(app, room_id) {
                Ok(state) => {
                    if !shows(&state, slot, release.ciphertext_blob_hash) {
                        removals.push(upload_removal(&release, now_ms));
                    }
                }
                Err(_) => failed.push((room_id, slot, release)),
            },
            Err(_) => failed.push((room_id, slot, release)),
        }
    }
    if !removals.is_empty()
        && let Err(error) = store.physical_blobs().remove_owners(&removals)
    {
        tracing::debug!(
            ?error,
            "covers: a pushed-out Space image upload was not released"
        );
    }
    if !failed.is_empty() {
        runtime
            .unnoted_image_releases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(failed);
        runtime
            .next_image_release_ms
            .fetch_min(retry_at, Ordering::AcqRel);
    }
}

/// Releases this device's own uploads of replaced Space images whose
/// replacement has settled by `now_ms`, unless the image shows again in its
/// slot (a loss re-judged the replacement), which keeps it. Reads the table
/// only once its earliest due time (`next_image_release_ms`, 0 after a
/// start) has come; the table holds one row per slot replaced inside the
/// wait. A row whose Space cannot be read, or whose release fails, stays for
/// a later pass.
pub(crate) fn release_settled_image_uploads(app: &crate::HubApp, now_ms: u64) {
    let next_release = &app.scoped_room_runtime.next_image_release_ms;
    if next_release.load(Ordering::Acquire) > now_ms {
        return;
    }
    // A row written during this pass lowers it again.
    next_release.store(u64::MAX, Ordering::Release);
    let retry_at = now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
    let store = app.store();
    note_unnoted_image_releases(app, retry_at);
    let rows = match store.space_image_releases() {
        Ok(rows) => rows,
        Err(error) => {
            tracing::debug!(
                ?error,
                "covers: the waiting Space image uploads were not read"
            );
            next_release.fetch_min(retry_at, Ordering::AcqRel);
            return;
        }
    };
    let mut next = u64::MAX;
    let mut removals = Vec::new();
    let mut done = Vec::new();
    for (room_id, slot, release) in rows {
        if release.due_at_ms > now_ms {
            next = next.min(release.due_at_ms);
            continue;
        }
        match governance::state(app, room_id) {
            Ok(state) => {
                if !shows(&state, slot, release.ciphertext_blob_hash) {
                    removals.push(upload_removal(&release, now_ms));
                }
                done.push((room_id, slot, release.content_id));
            }
            Err(_) => next = next.min(retry_at),
        }
    }
    if !removals.is_empty()
        && let Err(error) = store.physical_blobs().remove_owners(&removals)
    {
        tracing::debug!(
            ?error,
            "covers: a replaced Space image upload was not released"
        );
        next_release.fetch_min(retry_at, Ordering::AcqRel);
        return;
    }
    for (room_id, slot, content_id) in done {
        if let Err(error) = store.remove_space_image_release(room_id, slot, content_id) {
            tracing::debug!(?error, "covers: a released Space image row stays");
            next = next.min(retry_at);
        }
    }
    next_release.fetch_min(next, Ordering::AcqRel);
}
