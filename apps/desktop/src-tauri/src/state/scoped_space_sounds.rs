//! Soundboard S4: a Space's sound pack on the desktop (2026-11-18 design,
//! sections 2.3 to 2.5 and 6.4): listing, adding, renaming, removing and
//! fetching a Space's sounds, whether its members may play their own "My
//! sounds", and the pack prefetch a voice join starts. The
//! work lives in hub-app (`ScopedRoomUseCases`'s Space sound methods and
//! `AccountAttachmentFetcher`'s Space sound fetches); this file parses the
//! ids, holds the locks and the device the way the Space avatar's commands in
//! `scoped_space_settings.rs` do, and reuses their error mapping.

use std::sync::{Arc, atomic::Ordering};

use hub_app::{ScopedSpaceAvatarFetchError, ScopedSpaceSoundAdded, ScopedSpaceSoundSummary};
use hub_audio::{SOUND_CLIP_MAX_SOURCE_BYTES, SoundClipTrim};
use hub_core::ids::RoomId;
use serde::Serialize;

use crate::network::DesktopScopedSpaceAvatarFetchNetworkError;

use super::scoped_space_settings::map_scoped_space_avatar_fetch_network_error;
use super::scoped_spaces::{
    ScopedErrorKind, map_scoped_room_error, parse_scoped_operation_id, parse_scoped_room_id,
    scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// The longest base64 text a sound's source may arrive as: the encoding of
/// [`SOUND_CLIP_MAX_SOURCE_BYTES`] bytes, padded.
const SOUND_SOURCE_MAX_ENCODED_BYTES: usize = SOUND_CLIP_MAX_SOURCE_BYTES.div_ceil(3) * 4;

/// One sound of a Space's playable pack. `available`: this device holds the
/// clip.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceSoundDto {
    sound_id: String,
    name: String,
    emoji: Option<String>,
    duration_ms: u16,
    bytes: u32,
    uploader_account_id: String,
    created_at_ms: u64,
    available: bool,
}

/// What adding a sound did: its id, the loudness the upload measured and the
/// gain that normalised it (design 4.3).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundboardAddResultDto {
    sound_id: String,
    measured_lufs: f32,
    applied_gain_db: f32,
}

fn space_sound_dto(sound: ScopedSpaceSoundSummary) -> SpaceSoundDto {
    SpaceSoundDto {
        sound_id: encode_id(sound.sound_id.as_bytes()),
        name: sound.name,
        emoji: sound.emoji,
        duration_ms: sound.duration_ms,
        bytes: sound.bytes,
        uploader_account_id: encode_id(sound.uploader_account_id.as_bytes()),
        created_at_ms: sound.created_at_ms,
        available: sound.available,
    }
}

/// A sound's source file from its base64 text: the length is checked against
/// the source bound before anything is decoded and again on the bytes
/// (`sound_clip_too_large`); text that is not standard base64 is
/// `scoped_invalid_input`.
pub(super) fn decode_space_sound_source(value: &str) -> Result<Vec<u8>, DesktopStateError> {
    let too_large = || DesktopStateError::Scoped(ScopedErrorKind::SoundClipTooLarge);
    if value.is_empty() {
        return Err(scoped_invalid_input());
    }
    if value.len() > SOUND_SOURCE_MAX_ENCODED_BYTES {
        return Err(too_large());
    }
    let source = data_encoding::BASE64
        .decode(value.as_bytes())
        .map_err(|_| scoped_invalid_input())?;
    if source.len() > SOUND_CLIP_MAX_SOURCE_BYTES {
        return Err(too_large());
    }
    Ok(source)
}

impl DesktopState {
    /// `space_id`'s playable pack, at most 48 sounds, with whether this
    /// device holds each clip.
    pub async fn scoped_space_sounds(
        &self,
        space_id: String,
    ) -> Result<Vec<SpaceSoundDto>, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let sounds = self
            .app
            .scoped_rooms()
            .space_sounds(room_id)
            .map_err(map_scoped_room_error)?;
        Ok(sounds.into_iter().map(space_sound_dto).collect())
    }

    /// Adds a sound to `space_id`'s pack from `source_base64`, trimmed to
    /// `trim_start_ms..trim_end_ms`. Ordered as `scoped_set_space_avatar`:
    /// content-operation lease, decode, blobs and staging, then the device
    /// and the operations lock around the write; preparing and encoding the
    /// clip runs on a blocking thread inside hub-app.
    pub async fn scoped_add_space_sound(
        &self,
        space_id: String,
        name: String,
        emoji: Option<String>,
        source_base64: String,
        trim_start_ms: u16,
        trim_end_ms: u16,
    ) -> Result<SoundboardAddResultDto, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let source = decode_space_sound_source(&source_base64)?;
        drop(source_base64);
        let room_id = parse_scoped_room_id(&space_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let staging_directory = self.scoped_content_staging_directory()?;
        let now = now_ms();
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let result = self
            .app
            .scoped_rooms()
            .add_space_sound(
                device.signing_device(),
                &blobs,
                room_id,
                &name,
                emoji.as_deref(),
                source,
                SoundClipTrim::new(trim_start_ms, trim_end_ms),
                &staging_directory,
                now,
            )
            .await;
        device.lock();
        let ScopedSpaceSoundAdded {
            sound_id,
            measured_lufs,
            applied_gain_db,
        } = result.map_err(map_scoped_room_error)?;
        Ok(SoundboardAddResultDto {
            sound_id: encode_id(sound_id.as_bytes()),
            measured_lufs,
            applied_gain_db,
        })
    }

    /// Renames sound `sound_id` of `space_id` or changes its emoji; the clip
    /// stays.
    pub async fn scoped_update_space_sound(
        &self,
        space_id: String,
        sound_id: String,
        name: String,
        emoji: Option<String>,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let sound_id = parse_scoped_operation_id(&sound_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        self.app
            .scoped_rooms()
            .update_space_sound(
                device.signing_device(),
                room_id,
                sound_id,
                &name,
                emoji.as_deref(),
                now,
            )
            .map_err(map_scoped_room_error)?;
        Ok(())
    }

    /// Removes sound `sound_id` from `space_id`'s pack.
    pub async fn scoped_remove_space_sound(
        &self,
        space_id: String,
        sound_id: String,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let sound_id = parse_scoped_operation_id(&sound_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        self.app
            .scoped_rooms()
            .remove_space_sound(device.signing_device(), room_id, sound_id, now)
            .map_err(map_scoped_room_error)?;
        Ok(())
    }

    /// Whether `space_id`'s members may play their own "My sounds" in its
    /// voice channels: allowed unless the Space turned them off.
    pub async fn scoped_space_personal_sounds(
        &self,
        space_id: String,
    ) -> Result<bool, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        Ok(self
            .app
            .scoped_rooms()
            .space_personal_sounds_allowed(room_id))
    }

    /// Sets whether `space_id`'s members may play their own "My sounds" in
    /// its voice channels.
    pub async fn scoped_set_space_personal_sounds(
        &self,
        space_id: String,
        allowed: bool,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        self.app
            .scoped_rooms()
            .set_space_personal_sounds(device.signing_device(), room_id, allowed, now)
            .map_err(map_scoped_room_error)?;
        Ok(())
    }

    /// Downloads the clip of sound `sound_id` of `space_id` from a connected
    /// peer, as `scoped_fetch_space_avatar` downloads the avatar: the
    /// `network` lock only to start the network and take its fetcher, an
    /// attachment slot for the download, and shutdown ends it. A clip this
    /// device already holds is a success.
    pub async fn scoped_fetch_space_sound(
        &self,
        space_id: String,
        sound_id: String,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let sound_id = parse_scoped_operation_id(&sound_id)?;
        {
            let _operation = self.operations.write().await;
            self.ready_account()?;
        }
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let _slot = self.attachment_fetch_slot().await?;
        let mut network = self.network.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        }
        network
            .ensure_running(Arc::clone(&self.app))
            .await
            .map_err(|error| map_scoped_space_avatar_fetch_network_error(error.into()))?;
        let fetcher = network
            .attachment_fetcher(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)
            .map_err(map_scoped_space_avatar_fetch_network_error)?;
        drop(network);
        let Some(result) = self
            .until_shutdown(fetcher.fetch_space_sound(room_id, sound_id))
            .await
        else {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        };
        match result {
            Ok(()) | Err(ScopedSpaceAvatarFetchError::AlreadyAvailable) => Ok(()),
            Err(other) => Err(map_scoped_space_avatar_fetch_network_error(other.into())),
        }
    }

    /// Design 2.5: once this device joined a voice channel of `space_id`,
    /// fetches in the background the pack's clips it lacks, as many as
    /// hub-app's prefetch plan names; the rest is fetched when played. Only
    /// through a network already running, never started for this, and
    /// shutdown ends it.
    pub(crate) fn prefetch_space_sounds(self: &Arc<Self>, space_id: &str) {
        let Ok(room_id) = parse_scoped_room_id(space_id) else {
            return;
        };
        let state = Arc::clone(self);
        crate::crash_capture::spawn_logged(async move {
            state.prefetch_space_sound_clips(room_id).await;
        });
    }

    async fn prefetch_space_sound_clips(&self, room_id: RoomId) {
        let fetcher = {
            let network = self.network.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return;
            }
            network.attachment_fetcher(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)
        };
        let Ok(fetcher) = fetcher else {
            return;
        };
        if let Some(Err(error)) = self
            .until_shutdown(fetcher.prefetch_space_sounds(room_id))
            .await
        {
            tracing::debug!(?error, "space sound prefetch did not run");
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_app::{ScopedRejectReason, ScopedRoomError};
    use hub_audio::SoundClipError;
    use hub_core::ids::RoomOperationId;

    use super::super::scoped_spaces::scoped_room_error_kind;
    use super::*;

    fn code_of(error: DesktopStateError) -> &'static str {
        match error {
            DesktopStateError::Scoped(kind) => kind.code(),
            other => panic!("not a scoped error: {other:?}"),
        }
    }

    #[test]
    fn space_sound_source_is_bounded_before_and_after_decoding() {
        assert_eq!(decode_space_sound_source("AAEC").unwrap(), vec![0_u8, 1, 2]);
        assert_eq!(
            code_of(decode_space_sound_source("").unwrap_err()),
            "scoped_invalid_input"
        );
        assert_eq!(
            code_of(decode_space_sound_source("not base64!").unwrap_err()),
            "scoped_invalid_input"
        );
        // Text longer than any source's encoding is refused without decoding it.
        let too_long = "A".repeat(SOUND_SOURCE_MAX_ENCODED_BYTES + 4);
        assert_eq!(
            code_of(decode_space_sound_source(&too_long).unwrap_err()),
            "sound_clip_too_large"
        );
        // One byte over the bound still fits the encoded bound, and is refused once decoded.
        let over = data_encoding::BASE64.encode(&vec![0_u8; SOUND_CLIP_MAX_SOURCE_BYTES + 1]);
        assert!(over.len() <= SOUND_SOURCE_MAX_ENCODED_BYTES);
        assert_eq!(
            code_of(decode_space_sound_source(&over).unwrap_err()),
            "sound_clip_too_large"
        );
        let at_bound = data_encoding::BASE64.encode(&vec![0_u8; SOUND_CLIP_MAX_SOURCE_BYTES]);
        assert_eq!(
            decode_space_sound_source(&at_bound).unwrap().len(),
            SOUND_CLIP_MAX_SOURCE_BYTES
        );
    }

    #[test]
    fn space_sound_errors_have_their_own_codes() {
        let room_id = RoomId::from_bytes([1; 32]);
        let sound_id = RoomOperationId::from_bytes([2; 32]);
        for (error, code) in [
            (
                ScopedRoomError::SoundPackFull { max: 48 },
                "sound_pack_full",
            ),
            (
                ScopedRoomError::SoundNotFound { room_id, sound_id },
                "sound_not_found",
            ),
            (
                ScopedRoomError::SoundClip(SoundClipError::Duration),
                "sound_clip_too_long",
            ),
            (
                ScopedRoomError::SoundClip(SoundClipError::TooLarge),
                "sound_clip_too_large",
            ),
            (
                ScopedRoomError::SoundClip(SoundClipError::SourceFormat),
                "sound_clip_invalid",
            ),
            (
                ScopedRoomError::SoundClip(SoundClipError::Corrupt),
                "sound_clip_invalid",
            ),
            (
                ScopedRoomError::SoundClip(SoundClipError::Silent),
                "sound_clip_invalid",
            ),
            (
                ScopedRoomError::Rejected(ScopedRejectReason::SoundPermissionDenied),
                "sound_permission_denied",
            ),
        ] {
            assert_eq!(scoped_room_error_kind(&error).code(), code, "{error:?}");
        }
        assert_eq!(
            code_of(map_scoped_space_avatar_fetch_network_error(
                DesktopScopedSpaceAvatarFetchNetworkError::Fetch(
                    ScopedSpaceAvatarFetchError::NoSound { room_id, sound_id },
                ),
            )),
            "sound_not_found"
        );
    }
}
