//! Soundboard S3: a Space's sound pack (2026-11-18 design, sections 2.3 to
//! 2.5 and 3.3). A sound is one `SPACE_SOUND_ADDED` record in the Space's
//! governance scope, whose operation id is the sound id, naming a plaintext,
//! content-addressed Ogg Opus clip blob (design 2.4); `SPACE_SOUND_UPDATED`
//! renames it and `SPACE_SOUND_REMOVED` ends it. Adding, renaming and
//! removing need `MANAGE_SOUNDS`, checked here before any blob or CPU work so
//! a refused upload costs nothing.
//!
//! - **Custody.** A clip is kept exactly like the Space avatar's ciphertext
//!   (`super::space_avatar`): the uploader's copy under
//!   `PhysicalBlobOwnerKind::ScopedAttachment`, a fetched copy under
//!   `ScopedAttachmentCopy`, both keyed by
//!   [`derive_space_sound_content_id`]. Two sounds of the same clip share one
//!   content id and one blob; a removal releases it only when no live sound
//!   of the Space still names it.
//! - **Permit.** A peer asks for a clip with the sound id as the permit's
//!   origin (`super::attachment_permit`): a current member is granted it
//!   while the sound is live and this device custodies the clip
//!   ([`ScopedRoomUseCases::resolve_space_sound_permit`]).
//! - **Holders.** A session tells its peer the sounds this device holds in
//!   `SoundHave` notices (`super::attachment_holders`); an entry whose content
//!   id is not the one its live sound's clip derives is ignored
//!   ([`announced_space_sound_content_ids`]).
//! - **Reads.** [`ScopedRoomUseCases::space_sounds`] lists the playable pack,
//!   and [`ScopedRoomUseCases::space_sound_clip`] returns a clip's bytes only
//!   once they match the record's hash and byte count.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, PoisonError},
};

use hub_audio::{
    SoundClipError, SoundClipTrim, decode_sound_clip, encode_sound_clip, prepare_sound_clip,
};
use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomId, RoomOperationId},
    limits::{SOUND_CLIP_MAX_BYTES, SOUND_CLIP_MAX_SOURCE_BYTES, SPACE_SOUND_PACK_MAX},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomScopedControlAction, RoomSoundClipRef, RoomSoundEmoji, RoomSoundFormat, RoomSoundName,
        RoomSpaceSoundAddedAction, RoomSpaceSoundRemovedAction, RoomSpaceSoundUpdatedAction,
        SpacePersonalSoundsSet,
    },
    room_scoped_session::{RoomScopedAttachmentPermitRefusal, RoomScopedSoundHaveEntry},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::FilesystemBlobStore;
use hub_room::{
    AcceptedRoomAccountAuthority, GovernanceState, ScopedRejectReason, ScopedSpaceSound,
};
use hub_store::{
    MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobOwnerRemoval,
};
use tokio::io::AsyncReadExt;

use super::{
    ScopedRoomError, ScopedRoomUseCases, attachment_permit::ScopedAttachmentPermitOutcome,
    authoring, governance,
};
use crate::{StateInvalidationScope, content_blocking::BlockingContentTask};

/// The BLAKE3 key-derivation context of [`derive_space_sound_content_id`].
const SPACE_SOUND_CONTENT_ID_CONTEXT: &str = "hub.space-sound-content-id.v1";
/// The most missing clips one [`ScopedRoomUseCases::space_sound_prefetch_plan`]
/// names (design 2.5): the rest is fetched when played.
const SPACE_SOUND_PREFETCH_CLIPS: usize = 8;
/// The most clip bytes one prefetch queues (design 2.5).
const SPACE_SOUND_PREFETCH_BYTES: u64 = 4 * 1024 * 1024;
// The clip count bounds a prefetch's bytes too: every clip is at most
// `SOUND_CLIP_MAX_BYTES`.
const _: () = assert!(
    SPACE_SOUND_PREFETCH_CLIPS as u64 * SOUND_CLIP_MAX_BYTES as u64 <= SPACE_SOUND_PREFETCH_BYTES
);

/// The content id a Space sound clip is kept and served under: BLAKE3
/// `derive_key` over `room_id || blob_hash`. It derives from the clip alone,
/// so its custody exists before the signed record does and never disagrees
/// with it, and two sounds of one clip in a Space share it.
pub(super) fn derive_space_sound_content_id(room_id: RoomId, blob_hash: [u8; 32]) -> ContentId {
    let mut transcript = [0_u8; 64];
    transcript[..32].copy_from_slice(room_id.as_bytes());
    transcript[32..].copy_from_slice(&blob_hash);
    ContentId::from_bytes(blake3::derive_key(
        SPACE_SOUND_CONTENT_ID_CONTEXT,
        &transcript,
    ))
}

/// What [`ScopedRoomUseCases::add_space_sound`] added: the sound id, and the
/// loudness the upload measured and the gain that normalised it to -16 LUFS
/// (design 4.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScopedSpaceSoundAdded {
    pub sound_id: RoomOperationId,
    pub measured_lufs: f32,
    pub applied_gain_db: f32,
}

/// One sound of a Space's playable pack, as [`ScopedRoomUseCases::space_sounds`]
/// lists it. `available`: this device holds the clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceSoundSummary {
    pub sound_id: RoomOperationId,
    pub name: String,
    pub emoji: Option<String>,
    pub duration_ms: u16,
    pub bytes: u32,
    pub uploader_account_id: AccountId,
    pub created_at_ms: u64,
    pub available: bool,
}

/// A live sound's clip identity, resolved from local state alone: what
/// `crate::scoped_attachment_fetch::fetch_space_sound_clip` downloads and
/// verifies against, as [`super::ScopedSpaceAvatarReference`] is for the
/// avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopedSpaceSoundReference {
    pub sound_id: RoomOperationId,
    pub content_id: ContentId,
    pub blob_hash: CiphertextBlobHash,
    pub bytes: u64,
    pub uploader_account_id: AccountId,
    /// This device holds the clip.
    pub available: bool,
}

impl ScopedRoomUseCases {
    /// Adds a sound to `room_id`'s pack (`SPACE_SOUND_ADDED`): prepares
    /// `source` (trimmed to `trim`, downmixed, resampled and normalised by
    /// `hub_audio::prepare_sound_clip`) and encodes it as an Ogg Opus clip on
    /// a blocking thread, imports and owns the clip like the Space avatar's
    /// ciphertext ([`Self::set_space_avatar`]), then signs the record naming
    /// it.
    ///
    /// Refused before any blob or CPU work: a local account that is not a
    /// member or holds no `MANAGE_SOUNDS`
    /// (`ScopedRejectReason::SoundPermissionDenied`), a pack already holding
    /// [`SPACE_SOUND_PACK_MAX`] live sounds ([`ScopedRoomError::SoundPackFull`]),
    /// an invalid name or emoji, and a source over
    /// [`SOUND_CLIP_MAX_SOURCE_BYTES`] (`SoundClipError::TooLarge`). A clip
    /// the audio path refuses is [`ScopedRoomError::SoundClip`]. If the
    /// record cannot be committed, the custody the upload took is released.
    #[allow(clippy::too_many_arguments)]
    pub async fn add_space_sound(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        name: &str,
        emoji: Option<&str>,
        source: Vec<u8>,
        trim: SoundClipTrim,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<ScopedSpaceSoundAdded, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let precheck_state = governance::state(&self.app, room_id)?;
        require_sound_manager(&precheck_state, room_id, account_id)?;
        if precheck_state.space_sounds().count() >= SPACE_SOUND_PACK_MAX {
            return Err(ScopedRoomError::SoundPackFull {
                max: SPACE_SOUND_PACK_MAX,
            });
        }
        let name = RoomSoundName::new(name.to_owned())?;
        let emoji = emoji
            .map(|emoji| RoomSoundEmoji::new(emoji.to_owned()))
            .transpose()?;
        if source.len() as u64 > SOUND_CLIP_MAX_SOURCE_BYTES {
            return Err(ScopedRoomError::SoundClip(SoundClipError::TooLarge));
        }

        let staging_directory = staging_directory.to_path_buf();
        let task: BlockingContentTask<PreparedSpaceSound, ScopedRoomError> =
            BlockingContentTask::spawn(move |_cancelled| {
                prepare_space_sound_to_staging(&source, trim, &staging_directory)
            });
        let PreparedSpaceSound {
            staging,
            clip,
            measured_lufs,
            applied_gain_db,
        } = task.wait().await.map_err(ScopedRoomError::from)??;

        let content_id = derive_space_sound_content_id(room_id, clip.blob_hash);
        let key = PhysicalBlobKey::from_bytes(clip.blob_hash);
        let bytes = u64::from(clip.bytes);
        // The physical-blob barrier is held from the import until the
        // upload's owner is committed, for the reason `set_space_avatar`'s
        // own comment gives (test 0.0.1 #23).
        let blob_operation = self.app.acquire_physical_blob_operation().await;
        blobs
            .import_pinned_scoped_attachment_ciphertext(
                staging.path(),
                content_id,
                CiphertextBlobHash::from_bytes(clip.blob_hash),
                bytes,
            )
            .await?;
        #[cfg(test)]
        crate::custody_hook::run(&self.app, key, bytes);
        self.app.store().physical_blobs().add_owner(
            key,
            bytes,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
            },
            now_ms,
        )?;
        drop(blob_operation);
        // The blob store took its own copy on import.
        drop(staging);

        let action = RoomSpaceSoundAddedAction {
            version: WireVersion::new(),
            name,
            emoji,
            clip,
            ext: Default::default(),
        };
        let sound_id = match self.commit_space_sound_added(device, room_id, &action, now_ms) {
            Ok(sound_id) => sound_id,
            Err(error) => {
                self.release_space_sound_custody(room_id, &clip, now_ms);
                return Err(error);
            }
        };
        self.announce_space_sound_held(
            room_id,
            RoomScopedSoundHaveEntry {
                sound_id,
                content_id,
            },
        );
        // A call here decodes its pack when it opens; a sound added during the call is decoded
        // now, so the person who added it can play it at once (real-network rank 49: the first
        // play of a just-added sound was refused as unavailable).
        self.app.soundboard_clips().want(room_id, sound_id);
        Ok(ScopedSpaceSoundAdded {
            sound_id,
            measured_lufs,
            applied_gain_db,
        })
    }

    /// Signs and commits `action` under the room lock.
    pub(super) fn commit_space_sound_added(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        action: &RoomSpaceSoundAddedAction,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let control = RoomScopedControlAction::space_sound_added(action)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let local_authority = self.local_account_authority(room_id)?;
        self.commit_space_sound_operation(device, room_id, local_authority, &control, now_ms)
    }

    /// Renames live sound `sound_id` of `room_id` or changes its emoji
    /// (`SPACE_SOUND_UPDATED`); the clip stays. Needs `MANAGE_SOUNDS`
    /// (`ScopedRejectReason::SoundPermissionDenied`); a sound that is not
    /// live is [`ScopedRoomError::SoundNotFound`]. Returns the update's own
    /// operation id.
    pub fn update_space_sound(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        sound_id: RoomOperationId,
        name: &str,
        emoji: Option<&str>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let name = RoomSoundName::new(name.to_owned())?;
        let emoji = emoji
            .map(|emoji| RoomSoundEmoji::new(emoji.to_owned()))
            .transpose()?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let state = governance::state(&self.app, room_id)?;
        require_sound_manager(&state, room_id, local_authority.account_id())?;
        live_sound(&state, room_id, sound_id)?;
        let action = RoomSpaceSoundUpdatedAction {
            version: WireVersion::new(),
            sound_id,
            name,
            emoji,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_sound_updated(&action)?;
        self.commit_space_sound_operation(device, room_id, local_authority, &control, now_ms)
    }

    /// Removes live sound `sound_id` from `room_id`'s pack
    /// (`SPACE_SOUND_REMOVED`), terminal for that id. Needs `MANAGE_SOUNDS`
    /// (`ScopedRejectReason::SoundPermissionDenied`); a sound that is not
    /// live is [`ScopedRoomError::SoundNotFound`]. Once it commits, this
    /// device releases the clip unless another live sound of the Space names
    /// the same blob ([`Self::release_space_sound_custody`]). Returns the
    /// removal's own operation id.
    pub fn remove_space_sound(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        sound_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let state = governance::state(&self.app, room_id)?;
        require_sound_manager(&state, room_id, local_authority.account_id())?;
        let clip = live_sound(&state, room_id, sound_id)?.clip;
        let action = RoomSpaceSoundRemovedAction {
            version: WireVersion::new(),
            sound_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_sound_removed(&action)?;
        let operation_id =
            self.commit_space_sound_operation(device, room_id, local_authority, &control, now_ms)?;
        self.release_space_sound_custody(room_id, &clip, now_ms);
        Ok(operation_id)
    }

    /// Sets whether `room_id`'s members may play their own "My sounds" in its
    /// voice channels (`SPACE_PERSONAL_SOUNDS_SET`); the newest setting
    /// stands. Needs `MANAGE_SOUNDS`, as the pack does
    /// (`ScopedRejectReason::SoundPermissionDenied`). Returns the record's
    /// own operation id.
    pub fn set_space_personal_sounds(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        allowed: bool,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let state = governance::state(&self.app, room_id)?;
        require_sound_manager(&state, room_id, local_authority.account_id())?;
        let action = SpacePersonalSoundsSet {
            version: WireVersion::new(),
            allowed,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_personal_sounds_set(&action)?;
        self.commit_space_sound_operation(device, room_id, local_authority, &control, now_ms)
    }

    /// Whether `room_id`'s members may play their own "My sounds" in its
    /// voice channels. A Space that never set it, and one this device holds
    /// no governance for, allows them: absent means allowed, so no existing
    /// Space needs a record.
    #[must_use]
    pub fn space_personal_sounds_allowed(&self, room_id: RoomId) -> bool {
        match governance::state(&self.app, room_id) {
            Ok(state) => state.personal_sounds_allowed(),
            Err(_) => true,
        }
    }

    /// Signs `control` in `room_id`'s Space scope as the local account and
    /// commits it. The caller holds the room lock and has checked the
    /// authority it needs.
    fn commit_space_sound_operation(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        local_authority: Arc<AcceptedRoomAccountAuthority>,
        control: &RoomScopedControlAction,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let signed = governance::sign(
            &self.app,
            device,
            authoring::space_scope(room_id),
            &local_authority,
            control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, local_authority.account_id()), local_authority);
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;
        Ok(operation_id)
    }

    /// Releases this device's custody of `clip` in `room_id` unless a live
    /// sound of the Space still names its blob. Best effort, as
    /// `release_replaced_space_avatar` is.
    fn release_space_sound_custody(&self, room_id: RoomId, clip: &RoomSoundClipRef, now_ms: u64) {
        let unnamed = governance::state(&self.app, room_id).is_ok_and(|state| {
            !state
                .space_sounds()
                .any(|sound| sound.clip.blob_hash == clip.blob_hash)
        });
        if unnamed {
            self.release_space_sound_clip(room_id, clip, now_ms);
        }
    }

    /// Removes this device's upload and fetched-copy owners of `clip` in
    /// `room_id`; a mirrored Space's copy stays, and the blob then waits for
    /// the content collection. Best effort.
    fn release_space_sound_clip(&self, room_id: RoomId, clip: &RoomSoundClipRef, now_ms: u64) {
        let content_id = derive_space_sound_content_id(room_id, clip.blob_hash);
        let removal = PhysicalBlobOwnerRemoval {
            key: PhysicalBlobKey::from_bytes(clip.blob_hash),
            exact_bytes: u64::from(clip.bytes),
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
            tracing::debug!(?error, "space sound: the clip was not released");
        }
    }

    /// The playable pack of `room_id` (design 2.3): the
    /// [`SPACE_SOUND_PACK_MAX`] live sounds with the lowest ids, ascending,
    /// each with whether this device holds its clip. Refused with
    /// [`ScopedRoomError::NotSpaceMember`] for a local account that is not a
    /// member.
    pub fn space_sounds(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedSpaceSoundSummary>, ScopedRoomError> {
        let state = self.space_sound_member_state(room_id)?;
        let physical = self.app.store().physical_blobs();
        let mut sounds = Vec::new();
        for sound in state.playable_space_sounds() {
            let key = PhysicalBlobKey::from_bytes(sound.clip.blob_hash);
            sounds.push(ScopedSpaceSoundSummary {
                sound_id: sound.sound_id,
                name: sound.name.as_str().to_owned(),
                emoji: sound.emoji.as_ref().map(|emoji| emoji.as_str().to_owned()),
                duration_ms: sound.clip.duration_ms,
                bytes: sound.clip.bytes,
                uploader_account_id: sound.uploader,
                created_at_ms: sound.created_at_ms,
                available: physical.is_held(key)?,
            });
        }
        Ok(sounds)
    }

    /// The clip of live sound `sound_id` of `room_id`, for a preview or a
    /// play: `Ok(None)` when this device does not hold it, else bytes whose
    /// count and BLAKE3 hash match the record -- never unverified bytes.
    /// [`ScopedRoomError::SoundNotFound`] for a sound that is not live,
    /// [`ScopedRoomError::NotSpaceMember`] for a local account that is not a
    /// member.
    pub async fn space_sound_clip(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        sound_id: RoomOperationId,
    ) -> Result<Option<Vec<u8>>, ScopedRoomError> {
        let clip = {
            let state = self.space_sound_member_state(room_id)?;
            live_sound(&state, room_id, sound_id)?.clip
        };
        self.read_held_space_sound_clip(blobs, &clip).await
    }

    /// `clip`'s bytes when this device holds a blob matching it exactly.
    async fn read_held_space_sound_clip(
        &self,
        blobs: &FilesystemBlobStore,
        clip: &RoomSoundClipRef,
    ) -> Result<Option<Vec<u8>>, ScopedRoomError> {
        let key = PhysicalBlobKey::from_bytes(clip.blob_hash);
        if !self.app.store().physical_blobs().is_held(key)? {
            return Ok(None);
        }
        let hash = CiphertextBlobHash::from_bytes(clip.blob_hash);
        let bytes = u64::from(clip.bytes);
        let (stored, reader) = blobs.open_verified_ciphertext(hash).await?;
        if stored.hash != hash || stored.ciphertext_size != bytes {
            return Ok(None);
        }
        // Bounded by the record's own count, itself at most
        // `SOUND_CLIP_MAX_BYTES`; `+ 1` shows a longer stream as a mismatch.
        let mut read = Vec::with_capacity(clip.bytes as usize);
        reader.take(bytes + 1).read_to_end(&mut read).await?;
        if read.len() as u64 != bytes || blake3::hash(&read).as_bytes() != &clip.blob_hash {
            return Ok(None);
        }
        Ok(Some(read))
    }

    /// Live sound `sound_id` of `room_id`'s clip identity, `Ok(None)` when no
    /// such sound is live; refused like [`Self::space_sounds`] for a local
    /// account that is not a member.
    pub(crate) fn space_sound_reference(
        &self,
        room_id: RoomId,
        sound_id: RoomOperationId,
    ) -> Result<Option<ScopedSpaceSoundReference>, ScopedRoomError> {
        let state = self.space_sound_member_state(room_id)?;
        state
            .space_sound(sound_id)
            .map(|sound| self.space_sound_reference_of(room_id, sound))
            .transpose()
    }

    /// The playable sounds of `room_id` whose clips this device lacks, at
    /// most [`SPACE_SOUND_PREFETCH_CLIPS`] of them and so at most
    /// [`SPACE_SOUND_PREFETCH_BYTES`]: what one prefetch as a call opens
    /// fetches (design 2.5). Nothing is pushed to anyone; the rest is fetched
    /// when played.
    pub(crate) fn space_sound_prefetch_plan(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedSpaceSoundReference>, ScopedRoomError> {
        let state = self.space_sound_member_state(room_id)?;
        let mut plan = Vec::new();
        for sound in state.playable_space_sounds() {
            if plan.len() == SPACE_SOUND_PREFETCH_CLIPS {
                break;
            }
            let reference = self.space_sound_reference_of(room_id, sound)?;
            if !reference.available {
                plan.push(reference);
            }
        }
        Ok(plan)
    }

    fn space_sound_reference_of(
        &self,
        room_id: RoomId,
        sound: &ScopedSpaceSound,
    ) -> Result<ScopedSpaceSoundReference, ScopedRoomError> {
        let key = PhysicalBlobKey::from_bytes(sound.clip.blob_hash);
        Ok(ScopedSpaceSoundReference {
            sound_id: sound.sound_id,
            content_id: derive_space_sound_content_id(room_id, sound.clip.blob_hash),
            blob_hash: CiphertextBlobHash::from_bytes(sound.clip.blob_hash),
            bytes: u64::from(sound.clip.bytes),
            uploader_account_id: sound.uploader,
            available: self.app.store().physical_blobs().is_held(key)?,
        })
    }

    /// Once a fetched clip of live sound `sound_id` is kept, decodes it once
    /// (`hub_audio::decode_sound_clip`) before it is announced: a clip that
    /// does not decode loses the custody the fetch took and is
    /// [`ScopedRoomError::SoundClip`]. A decoded clip is announced to the
    /// Space's session peers ([`Self::announce_space_sound_held`]).
    pub(crate) async fn accept_fetched_space_sound(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        sound_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let clip = {
            let state = self.space_sound_member_state(room_id)?;
            live_sound(&state, room_id, sound_id)?.clip
        };
        let decoded = match self.read_held_space_sound_clip(blobs, &clip).await? {
            Some(bytes) => {
                let task: BlockingContentTask<(), SoundClipError> =
                    BlockingContentTask::spawn(move |_cancelled| {
                        decode_sound_clip(&bytes).map(drop)
                    });
                task.wait().await.map_err(ScopedRoomError::from)?
            }
            None => Err(SoundClipError::Corrupt),
        };
        if let Err(error) = decoded {
            // The hash is the record's, so every sound naming this clip
            // shares the fault: nothing keeps it.
            self.release_space_sound_clip(room_id, &clip, now_ms);
            return Err(ScopedRoomError::SoundClip(error));
        }
        self.announce_space_sound_held(
            room_id,
            RoomScopedSoundHaveEntry {
                sound_id,
                content_id: derive_space_sound_content_id(room_id, clip.blob_hash),
            },
        );
        Ok(())
    }

    /// The `SoundHave` entries this device may announce in `room_id`: the
    /// playable sounds whose clips it custodies, ascending by sound id.
    pub(super) fn held_space_sound_entries(
        &self,
        room_id: RoomId,
        state: &GovernanceState,
    ) -> Result<Vec<RoomScopedSoundHaveEntry>, ScopedRoomError> {
        let mut entries = Vec::new();
        for sound in state.playable_space_sounds() {
            let content_id = derive_space_sound_content_id(room_id, sound.clip.blob_hash);
            if self.custodies_space_sound(content_id, &sound.clip)? {
                entries.push(RoomScopedSoundHaveEntry {
                    sound_id: sound.sound_id,
                    content_id,
                });
            }
        }
        Ok(entries)
    }

    /// The Space-sound arm of the permit resolver (design 2.4), reached for
    /// an origin that names live sound `sound`: granted to a current member
    /// while this device custodies the clip, with the clip's own hash and
    /// byte count -- a sound is not wrapped in the attachment container.
    pub(super) fn resolve_space_sound_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        sound: &ScopedSpaceSound,
        state: &GovernanceState,
    ) -> Result<ScopedAttachmentPermitOutcome, ScopedRoomError> {
        if !state.is_member(peer_account_id) {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE,
            ));
        }
        let content_id = derive_space_sound_content_id(room_id, sound.clip.blob_hash);
        if !self.custodies_space_sound(content_id, &sound.clip)? {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED,
            ));
        }
        Ok(ScopedAttachmentPermitOutcome::Granted {
            channel_id: None,
            content_id,
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes(sound.clip.blob_hash),
            ciphertext_bytes: u64::from(sound.clip.bytes),
        })
    }

    /// Whether this device keeps `clip` under `content_id` itself -- never
    /// merely some owner sharing its hash, as the attachment permit's own
    /// custody step requires.
    fn custodies_space_sound(
        &self,
        content_id: ContentId,
        clip: &RoomSoundClipRef,
    ) -> Result<bool, ScopedRoomError> {
        let owners = self.app.store().physical_blobs().owners(
            PhysicalBlobKey::from_bytes(clip.blob_hash),
            MAX_PHYSICAL_BLOB_OWNERS,
        )?;
        Ok(owners.into_iter().any(|owner| {
            matches!(
                owner.kind,
                PhysicalBlobOwnerKind::ScopedAttachment(owned)
                    | PhysicalBlobOwnerKind::ScopedAttachmentCopy(owned)
                    | PhysicalBlobOwnerKind::ScopedAttachmentMirror(owned)
                    if owned == content_id
            )
        }))
    }

    /// `room_id`'s governance, when the local account is one of its members.
    fn space_sound_member_state(
        &self,
        room_id: RoomId,
    ) -> Result<Arc<GovernanceState>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            });
        }
        Ok(state)
    }
}

/// Of the entries a session peer's `SoundHave` names in `room_id`, the
/// content ids that name a live sound's clip: an entry whose content id is
/// not the one its sound's clip derives, or whose sound is not live, is
/// ignored.
pub(super) fn announced_space_sound_content_ids(
    room_id: RoomId,
    state: &GovernanceState,
    entries: &[RoomScopedSoundHaveEntry],
) -> Vec<ContentId> {
    entries
        .iter()
        .filter(|entry| {
            state.space_sound(entry.sound_id).is_some_and(|sound| {
                derive_space_sound_content_id(room_id, sound.clip.blob_hash) == entry.content_id
            })
        })
        .map(|entry| entry.content_id)
        .collect()
}

/// Refuses a local account that is not a member of `room_id`, or holds no
/// `MANAGE_SOUNDS` there, the rule the Space's governance itself enforces.
fn require_sound_manager(
    state: &GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedRoomError> {
    authoring::require_space_member(state, room_id, account_id)?;
    match state.permission_of(account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::MANAGE_SOUNDS) => Ok(()),
        _ => Err(ScopedRoomError::Rejected(
            ScopedRejectReason::SoundPermissionDenied,
        )),
    }
}

/// Live sound `sound_id` of `room_id`, or [`ScopedRoomError::SoundNotFound`].
fn live_sound(
    state: &GovernanceState,
    room_id: RoomId,
    sound_id: RoomOperationId,
) -> Result<&ScopedSpaceSound, ScopedRoomError> {
    state
        .space_sound(sound_id)
        .ok_or(ScopedRoomError::SoundNotFound { room_id, sound_id })
}

/// [`ScopedRoomUseCases::add_space_sound`]'s off-executor result: the staged
/// clip file, the clip reference the record names, and the loudness
/// figures.
struct PreparedSpaceSound {
    staging: tempfile::NamedTempFile,
    clip: RoomSoundClipRef,
    measured_lufs: f32,
    applied_gain_db: f32,
}

/// Runs on a blocking thread: prepares and encodes `source` and writes the
/// clip to a fresh temp file in `staging_directory`, ready to import. An
/// encoded clip over [`SOUND_CLIP_MAX_BYTES`] is `SoundClipError::TooLarge`.
fn prepare_space_sound_to_staging(
    source: &[u8],
    trim: SoundClipTrim,
    staging_directory: &Path,
) -> Result<PreparedSpaceSound, ScopedRoomError> {
    let normalised = prepare_sound_clip(source, trim)?;
    let encoded = encode_sound_clip(&normalised.clip)?;
    let bytes = u32::try_from(encoded.len())
        .ok()
        .filter(|bytes| *bytes <= SOUND_CLIP_MAX_BYTES)
        .ok_or(SoundClipError::TooLarge)?;
    let clip = RoomSoundClipRef {
        version: WireVersion::new(),
        format: RoomSoundFormat::OGG_OPUS,
        blob_hash: *blake3::hash(&encoded).as_bytes(),
        bytes,
        duration_ms: normalised.clip.duration_ms(),
    };
    let mut staging = tempfile::NamedTempFile::new_in(staging_directory)?;
    std::io::Write::write_all(staging.as_file_mut(), &encoded)?;
    staging.as_file().sync_all()?;
    Ok(PreparedSpaceSound {
        staging,
        clip,
        measured_lufs: normalised.measured_lufs,
        applied_gain_db: normalised.applied_gain_db,
    })
}
