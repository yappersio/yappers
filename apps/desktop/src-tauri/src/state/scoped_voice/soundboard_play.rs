//! Soundboard S4: playing and previewing sounds in a call (2026-11-18 design,
//! sections 1.3, 4.6 and 6.3), and the plays this device sends or hears.
//!
//! - **Play.** A sound plays in the call this device is in: its voice
//!   channel's (a Space's or a group's) or its DM call's media. hub-app signs
//!   and sends it and refuses what the call cannot play.
//! - **Preview.** A sound, or an upload before it is saved, plays on this
//!   device only: through the call's output in a call, else on its own
//!   output (the selected output device, no microphone) at the soundboard's
//!   master volume. Nothing is ever sent, and a stop ends either.
//! - **Plays.** Every media's plays are followed while it runs and reach the
//!   desktop's `soundboard-played` event through [`DesktopSoundboard`]'s
//!   channel (`soundboard_commands.rs`).
//!
//! [`DesktopSoundboard`]: super::soundboard::DesktopSoundboard

use std::{collections::BTreeMap, sync::Arc};

use hub_app::{LiveAudioMediaHandle, SoundboardPlayError, SoundboardPlayed};
use hub_audio::{SoundClip, SoundClipTrim, decode_sound_clip, prepare_sound_clip};
use hub_core::personal_sounds::PersonalSoundPlayRef;
use hub_core::soundboard::{SoundPackRef, SoundRef};
use serde::Serialize;
use tokio::sync::broadcast::{self, error::RecvError};

use super::super::personal_sounds::parse_clip_hash;
use super::super::scoped_space_sounds::decode_space_sound_source;
use super::super::scoped_spaces::{
    ScopedErrorKind, map_scoped_room_error, parse_scoped_operation_id, parse_scoped_room_id,
    scoped_invalid_input, sound_clip_error_kind,
};
use super::super::{DesktopState, DesktopStateError, encode_id, parse_account_id};
use super::DesktopVoice;
use super::soundboard::SoundRefDto;
use crate::voice_audio::VoiceDeviceSelection;

/// How many play events wait for a slow reader before the oldest go.
pub(super) const PLAYED_EVENTS: usize = 32;

/// The `soundboard-played` event's payload: one play this device sent
/// (`local`) or heard, and whether the local master or the sender's mute
/// dropped it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundboardPlayedEvent {
    sender_account_id: String,
    sound: SoundRefDto,
    /// A personal sound's name, emoji and length, which the play carries; `null` otherwise.
    personal: Option<PersonalPlayedDto>,
    local: bool,
    muted: bool,
    /// A personal sound whose clip this device is fetching: it did not play yet.
    pending: bool,
}

/// What a personal sound's play says of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalPlayedDto {
    name: String,
    emoji: Option<String>,
    duration_ms: u16,
}

impl SoundRefDto {
    /// The pack and sound a play names; `None` for a default id outside the
    /// pack or an id not in canonical hex.
    fn to_wire(&self) -> Option<(SoundPackRef, SoundRef)> {
        if !self.is_valid() {
            return None;
        }
        match self {
            Self::Default { id } => Some((SoundPackRef::DEFAULT, SoundRef::default_pack(*id))),
            Self::Space { space_id, sound_id } => Some((
                SoundPackRef::space(parse_scoped_room_id(space_id).ok()?),
                SoundRef::space(parse_scoped_operation_id(sound_id).ok()?),
            )),
            Self::Personal { .. } => Some((SoundPackRef::PERSONAL, SoundRef::personal())),
        }
    }

    /// The sound `pack` and `sound` name; `None` for a pack or sound kind
    /// this build does not know, or a default sound named in a Space pack.
    fn from_wire(pack: SoundPackRef, sound: SoundRef) -> Option<Self> {
        match (pack.room_id(), sound.default_id(), sound.space_id()) {
            (None, Some(id), None) if pack == SoundPackRef::DEFAULT => Some(Self::Default { id }),
            (Some(room_id), None, Some(sound_id)) => Some(Self::Space {
                space_id: encode_id(room_id.as_bytes()),
                sound_id: encode_id(sound_id.as_bytes()),
            }),
            _ => None,
        }
    }
}

fn played_event(played: SoundboardPlayed) -> Option<SoundboardPlayedEvent> {
    let sender_account_id = encode_id(played.sender_account_id.as_bytes());
    let (sound, personal) = match &played.personal {
        Some(personal) if played.pack.is_personal() => (
            SoundRefDto::Personal {
                owner_account_id: sender_account_id.clone(),
                clip_hash: encode_id(&personal.clip.blob_hash),
            },
            Some(PersonalPlayedDto {
                name: personal.name.as_str().to_owned(),
                emoji: personal
                    .emoji
                    .as_ref()
                    .map(|emoji| emoji.as_str().to_owned()),
                duration_ms: personal.clip.duration_ms,
            }),
        ),
        _ => (SoundRefDto::from_wire(played.pack, played.sound)?, None),
    };
    Some(SoundboardPlayedEvent {
        sender_account_id,
        sound,
        personal,
        local: played.local,
        muted: played.muted,
        pending: played.pending,
    })
}

fn soundboard_unavailable() -> DesktopStateError {
    DesktopStateError::Scoped(ScopedErrorKind::SoundboardUnavailable)
}

/// A refused play or preview: spent plays carry when the next comes back,
/// a missing right is `sound_permission_denied`, and everything else -- no
/// call, nobody else in it, a pack or clip the call cannot play --
/// `soundboard_unavailable`.
fn map_soundboard_play_error(error: SoundboardPlayError) -> DesktopStateError {
    match error {
        SoundboardPlayError::RateLimited { retry_after_ms } => {
            DesktopStateError::SoundboardRateLimited { retry_after_ms }
        }
        SoundboardPlayError::NotPermitted => {
            DesktopStateError::Scoped(ScopedErrorKind::SoundPermissionDenied)
        }
        SoundboardPlayError::Alone
        | SoundboardPlayError::PackUnavailable
        | SoundboardPlayError::ClipUnavailable
        | SoundboardPlayError::Unavailable => soundboard_unavailable(),
    }
}

/// Runs `work` on a blocking thread and keeps its clip; a clip the audio
/// path refuses maps like an upload's.
/// A started preview: how long it plays, for the UI's stop control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundboardPreviewDto {
    pub duration_ms: u16,
}

/// `clip`'s frames at `gain` (the master volume's factor), for a preview on
/// its own output.
fn preview_frames(clip: &SoundClip, gain: f32) -> Vec<Vec<i16>> {
    clip.frames()
        .iter()
        .map(|frame| {
            frame
                .iter()
                .map(|sample| (f32::from(*sample) * gain).round().clamp(-32768.0, 32767.0) as i16)
                .collect()
        })
        .collect()
}

async fn blocking_clip(
    work: impl FnOnce() -> Result<SoundClip, hub_audio::SoundClipError> + Send + 'static,
) -> Result<Arc<SoundClip>, DesktopStateError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))?
        .map(Arc::new)
        .map_err(|error| DesktopStateError::Scoped(sound_clip_error_kind(error)))
}

impl DesktopVoice {
    /// Plays `frames` on `devices`' output, ending the preview before it.
    /// Blocks on the audio stack; callers run it on a blocking thread.
    fn start_local_preview(
        &self,
        devices: &VoiceDeviceSelection,
        frames: Vec<Vec<i16>>,
    ) -> Result<(), DesktopStateError> {
        self.stop_local_preview();
        let preview = self
            .backend()
            .open_sound_preview(devices, frames)
            .map_err(|_| soundboard_unavailable())?;
        *self
            .sound_preview
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(preview);
        Ok(())
    }

    /// Ends the preview playing outside a call, if one plays or played.
    /// Blocks until its output closed.
    fn stop_local_preview(&self) {
        let preview = self
            .sound_preview
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(preview) = preview {
            preview.shutdown();
        }
    }

    /// Follows `handle`'s plays into the desktop's play events until the
    /// media stops.
    pub(super) fn follow_soundboard(&self, handle: &Arc<LiveAudioMediaHandle>) {
        let mut plays = handle.subscribe_soundboard();
        let events = self.soundboard.played();
        let handle = Arc::clone(handle);
        tokio::spawn(async move {
            loop {
                let played = tokio::select! {
                    () = handle.stopped() => return,
                    played = plays.recv() => played,
                };
                match played {
                    Ok(played) => {
                        if let Some(event) = played_event(played) {
                            // Nobody listening is not an error.
                            let _ = events.send(event);
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        });
    }
}

impl DesktopState {
    /// Follows every play this device sends or hears, in any call.
    pub(crate) fn subscribe_soundboard_played(&self) -> broadcast::Receiver<SoundboardPlayedEvent> {
        self.voice.soundboard.played().subscribe()
    }

    /// Registers the default pack's decoded clips with this account's app,
    /// which plays them.
    pub(crate) fn set_default_sound_clips(&self, clips: BTreeMap<u16, Arc<SoundClip>>) {
        self.app.set_default_sound_clips(clips);
    }

    /// The media of the call this device is in: its voice channel's, else its
    /// DM call's.
    async fn soundboard_call_media(&self) -> Option<Arc<LiveAudioMediaHandle>> {
        let channel = self
            .voice
            .media
            .lock()
            .await
            .attached
            .as_ref()
            .filter(|attached| !attached.handle.is_stopped())
            .map(|attached| Arc::clone(&attached.handle));
        match channel {
            Some(handle) => Some(handle),
            None => self.dm_call_media_handle().await,
        }
    }

    /// Test-only (the bot swarm's `swarm_hooks`): how the current call's
    /// plays went, with the speech frames its capture chain counted (the
    /// probe's microphone-leak check), `None` outside a call.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) async fn soundboard_counters(&self) -> Option<(hub_app::SoundboardCounters, u64)> {
        self.soundboard_call_media()
            .await
            .map(|media| (media.soundboard_counters(), media.voice_activity_counter()))
    }

    /// Plays `sound` in the call this device is in: a default sound in any
    /// call, a Space's in that Space's call. Refused `scoped_invalid_input`
    /// for a malformed sound, `soundboard_unavailable` without a call, and as
    /// [`map_soundboard_play_error`] says when the call refuses it.
    pub async fn soundboard_play(&self, sound: SoundRefDto) -> Result<(), DesktopStateError> {
        let (pack, wire_sound) = sound.to_wire().ok_or_else(scoped_invalid_input)?;
        let personal = match &sound {
            SoundRefDto::Personal { .. } => Some(self.own_personal_play(&sound)?),
            _ => None,
        };
        let media = self
            .soundboard_call_media()
            .await
            .ok_or_else(soundboard_unavailable)?;
        media
            .play_sound(pack, wire_sound, personal)
            .await
            .map_err(map_soundboard_play_error)
    }

    /// The reference a play of `sound`, one of the local account's own library, carries,
    /// its clip decoded and ready. Someone else's sound, or one not in the library, is
    /// refused; a clip not on this device is asked of the account's other devices and the
    /// play is `soundboard_unavailable` until it is here.
    fn own_personal_play(
        &self,
        sound: &SoundRefDto,
    ) -> Result<PersonalSoundPlayRef, DesktopStateError> {
        let SoundRefDto::Personal {
            owner_account_id,
            clip_hash,
        } = sound
        else {
            return Err(scoped_invalid_input());
        };
        let owner = parse_account_id(owner_account_id)?;
        let hash = parse_clip_hash(clip_hash)?;
        let account = self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .map(|identity| identity.account_id())
            .ok_or(DesktopStateError::StateUnavailable)?;
        if owner != account {
            return Err(scoped_invalid_input());
        }
        let library = self
            .app
            .personal_sound_library(account)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))?;
        let entry = library
            .sound(&hash)
            .ok_or(DesktopStateError::Scoped(ScopedErrorKind::SoundNotFound))?;
        if !self.app.ready_personal_sound(&hash) {
            self.app
                .want_personal_sound(hash, entry.clip.bytes, account, None);
            return Err(soundboard_unavailable());
        }
        Ok(PersonalSoundPlayRef::of(entry))
    }

    /// Plays `sound` on this device only (see the module doc's "Preview");
    /// nothing is sent. A Space sound's clip must be on this device
    /// (`scoped_fetch_space_sound`), else `soundboard_unavailable`. Returns
    /// how long the preview plays.
    pub async fn soundboard_preview(
        &self,
        sound: SoundRefDto,
    ) -> Result<SoundboardPreviewDto, DesktopStateError> {
        if !sound.is_valid() {
            return Err(scoped_invalid_input());
        }
        let clip = match sound {
            SoundRefDto::Default { id } => self
                .app
                .default_sound_clip(id)
                .ok_or_else(soundboard_unavailable)?,
            SoundRefDto::Space { space_id, sound_id } => {
                self.space_sound_preview_clip(&space_id, &sound_id).await?
            }
            SoundRefDto::Personal { clip_hash, .. } => {
                let hash = parse_clip_hash(&clip_hash)?;
                let bytes = self
                    .app
                    .personal_sound_files()
                    .clip(&hash)
                    .ok_or_else(soundboard_unavailable)?;
                blocking_clip(move || decode_sound_clip(&bytes)).await?
            }
        };
        self.preview_clip(clip).await
    }

    /// Prepares an upload as adding it would (`trim_start_ms..trim_end_ms`,
    /// downmixed, resampled and normalised) and plays it on this device only.
    pub async fn soundboard_preview_source(
        &self,
        source_base64: String,
        trim_start_ms: u16,
        trim_end_ms: u16,
    ) -> Result<SoundboardPreviewDto, DesktopStateError> {
        let source = decode_space_sound_source(&source_base64)?;
        drop(source_base64);
        let trim = SoundClipTrim::new(trim_start_ms, trim_end_ms);
        let clip =
            blocking_clip(move || prepare_sound_clip(&source, trim).map(|prepared| prepared.clip))
                .await?;
        self.preview_clip(clip).await
    }

    /// Stops this device's preview, in a call and outside one alike.
    pub async fn soundboard_stop_preview(&self) -> Result<(), DesktopStateError> {
        if let Some(media) = self.soundboard_call_media().await {
            media
                .stop_sound_preview()
                .map_err(map_soundboard_play_error)?;
        }
        let voice = Arc::clone(&self.voice);
        tokio::task::spawn_blocking(move || voice.stop_local_preview())
            .await
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))
    }

    /// Plays `clip` through the call's output, or on its own output outside
    /// a call.
    async fn preview_clip(
        &self,
        clip: Arc<SoundClip>,
    ) -> Result<SoundboardPreviewDto, DesktopStateError> {
        let preview = SoundboardPreviewDto {
            duration_ms: clip.duration_ms(),
        };
        if let Some(media) = self.soundboard_call_media().await {
            media
                .preview_sound(clip)
                .map_err(map_soundboard_play_error)?;
            return Ok(preview);
        }
        let devices = self.voice.selected_devices().await;
        let (master, _) = self.voice.soundboard.settings().volumes();
        let frames = preview_frames(&clip, master.factor());
        let voice = Arc::clone(&self.voice);
        tokio::task::spawn_blocking(move || voice.start_local_preview(&devices, frames))
            .await
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))??;
        Ok(preview)
    }

    /// Space sound `sound_id` of `space_id`'s clip, read and decoded; one
    /// this device does not hold is `soundboard_unavailable`.
    async fn space_sound_preview_clip(
        &self,
        space_id: &str,
        sound_id: &str,
    ) -> Result<Arc<SoundClip>, DesktopStateError> {
        let room_id = parse_scoped_room_id(space_id)?;
        let sound_id = parse_scoped_operation_id(sound_id)?;
        // `content_blobs` before `operations`, as in `scoped_space_avatar_image`.
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let bytes = {
            let _operation = self.operations.write().await;
            self.ready_account()?;
            self.app
                .scoped_rooms()
                .space_sound_clip(&blobs, room_id, sound_id)
                .await
                .map_err(map_scoped_room_error)?
        }
        .ok_or_else(soundboard_unavailable)?;
        blocking_clip(move || decode_sound_clip(&bytes)).await
    }
}

#[cfg(test)]
mod tests {
    /// Round 2: a preview outside a call plays at the master volume.
    #[test]
    fn soundboard_preview_frames_follow_the_master_volume() {
        let frame = [1_000_i16; hub_audio::FRAME_SAMPLES_PER_CHANNEL];
        let clip = SoundClip::from_frames(vec![frame; 10], 200).unwrap();
        assert_eq!(preview_frames(&clip, 0.5)[0][0], 500);
        assert_eq!(preview_frames(&clip, 0.0)[9][0], 0);
        assert_eq!(preview_frames(&clip, 40.0)[0][0], i16::MAX, "clamped");
        assert_eq!(preview_frames(&clip, 1.0).len(), 10);
    }

    use hub_core::ids::{AccountId, RoomId, RoomOperationId};

    use super::*;
    use crate::command_error::CommandError;

    fn space_sound() -> SoundRefDto {
        SoundRefDto::Space {
            space_id: "0a".repeat(32),
            sound_id: "0b".repeat(32),
        }
    }

    #[test]
    fn soundboard_sound_refs_map_to_the_wire_and_back() {
        let default = SoundRefDto::Default { id: 7 };
        let (pack, sound) = default.to_wire().unwrap();
        assert_eq!(pack, SoundPackRef::DEFAULT);
        assert_eq!(sound, SoundRef::default_pack(7));
        assert_eq!(SoundRefDto::from_wire(pack, sound), Some(default));

        let (pack, sound) = space_sound().to_wire().unwrap();
        assert_eq!(pack, SoundPackRef::space(RoomId::from_bytes([0x0a; 32])));
        assert_eq!(
            sound,
            SoundRef::space(RoomOperationId::from_bytes([0x0b; 32]))
        );
        assert_eq!(SoundRefDto::from_wire(pack, sound), Some(space_sound()));

        assert_eq!(SoundRefDto::Default { id: 0 }.to_wire(), None);
        assert_eq!(SoundRefDto::Default { id: 15 }.to_wire(), None);
        let uppercase = SoundRefDto::Space {
            space_id: "0A".repeat(32),
            sound_id: "0b".repeat(32),
        };
        assert_eq!(uppercase.to_wire(), None);
        // A default sound named in a Space pack, or the reverse, names nothing.
        let room = SoundPackRef::space(RoomId::from_bytes([1; 32]));
        assert_eq!(
            SoundRefDto::from_wire(room, SoundRef::default_pack(1)),
            None
        );
        assert_eq!(
            SoundRefDto::from_wire(
                SoundPackRef::DEFAULT,
                SoundRef::space(RoomOperationId::from_bytes([2; 32]))
            ),
            None
        );
    }

    #[test]
    fn soundboard_played_event_carries_the_contract_payload() {
        let event = played_event(SoundboardPlayed {
            sender_account_id: AccountId::from_bytes([0x0c; 32]),
            pack: SoundPackRef::DEFAULT,
            sound: SoundRef::default_pack(2),
            personal: None,
            local: false,
            muted: true,
            pending: false,
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            serde_json::json!({
                "senderAccountId": "0c".repeat(32),
                "sound": { "kind": "default", "id": 2 },
                "personal": null,
                "local": false,
                "muted": true,
                "pending": false,
            })
        );
    }

    #[test]
    fn a_personal_play_event_names_the_owner_clip_and_name() {
        let personal = PersonalSoundPlayRef {
            clip: hub_core::room_scoped_control::RoomSoundClipRef {
                version: hub_core::wire::WireVersion::new(),
                format: hub_core::room_scoped_control::RoomSoundFormat::OGG_OPUS,
                blob_hash: [0x0d; 32],
                bytes: 1_000,
                duration_ms: 1_500,
            },
            name: hub_core::room_scoped_control::RoomSoundName::new("Gong".to_owned()).unwrap(),
            emoji: None,
        };
        let event = played_event(SoundboardPlayed {
            sender_account_id: AccountId::from_bytes([0x0c; 32]),
            pack: SoundPackRef::PERSONAL,
            sound: SoundRef::personal(),
            personal: Some(personal),
            local: false,
            muted: false,
            pending: true,
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            serde_json::json!({
                "senderAccountId": "0c".repeat(32),
                "sound": {
                    "kind": "personal",
                    "ownerAccountId": "0c".repeat(32),
                    "clipHash": "0d".repeat(32),
                },
                "personal": { "name": "Gong", "emoji": null, "durationMs": 1_500 },
                "local": false,
                "muted": false,
                "pending": true,
            })
        );
    }

    #[test]
    fn soundboard_play_errors_have_their_codes() {
        let json = |error| {
            let command = CommandError::from(map_soundboard_play_error(error));
            serde_json::to_value(command).unwrap()
        };
        assert_eq!(
            json(SoundboardPlayError::RateLimited {
                retry_after_ms: 1_500
            }),
            serde_json::json!({ "code": "soundboard_rate_limited", "retryAfterMs": 1_500 })
        );
        assert_eq!(
            json(SoundboardPlayError::NotPermitted),
            serde_json::json!({ "code": "sound_permission_denied" })
        );
        for error in [
            SoundboardPlayError::Alone,
            SoundboardPlayError::PackUnavailable,
            SoundboardPlayError::ClipUnavailable,
            SoundboardPlayError::Unavailable,
        ] {
            assert_eq!(
                json(error),
                serde_json::json!({ "code": "soundboard_unavailable" })
            );
        }
    }
}
