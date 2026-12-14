//! "My sounds": the account's own soundboard library on the desktop (hub-app's
//! `personal_sounds`). The library syncs across the account's devices as a signed account
//! record; each device keeps the clips it holds sealed, and fetches the others by hash.
//!
//! - **List** ([`DesktopState::personal_sounds`]) reads the library, signs the newest one as
//!   this device's own when it differs (so the library outlives the device that wrote it), and
//!   says which clips this device holds.
//! - **Add, edit, remove** sign a new library, like a Space sound's pack edits.
//! - **Fetch** asks the account's other devices for a clip this device lacks, and waits for
//!   the answer within [`FETCH_WAIT`]; no answer is `personal_sound_unreachable`.
//! - The `soundboard-personal-clip` event says how each clip asked for in a call ended
//!   (`soundboard_commands.rs`).

use std::time::Duration;

use hub_app::{PersonalClipOutcome, PersonalSoundError, PersonalSoundUpload};
use hub_audio::SoundClipTrim;
use hub_core::{ids::AccountId, personal_sounds::PersonalSound};
use serde::Serialize;

use super::scoped_space_sounds::decode_space_sound_source;
use super::scoped_spaces::{
    ScopedErrorKind, scoped_invalid_input, scoped_stale_binding, sound_clip_error_kind,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// How long a fetch of one of the library's clips waits for the account's other devices.
const FETCH_WAIT: Duration = Duration::from_secs(25);

/// One sound of the library, as the panel and Settings show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalSoundDto {
    pub clip_hash: String,
    pub name: String,
    pub emoji: Option<String>,
    pub duration_ms: u16,
    pub bytes: u32,
    pub added_at_ms: u64,
    /// This device holds the clip.
    pub available: bool,
}

/// How a clip asked for in a call ended, as `soundboard-personal-clip` carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalClipEvent {
    pub clip_hash: String,
    /// `fetched`, or `unreachable` when no device that holds it answered in time.
    pub outcome: &'static str,
}

impl PersonalClipEvent {
    #[must_use]
    pub fn of(outcome: PersonalClipOutcome) -> Self {
        match outcome {
            PersonalClipOutcome::Fetched { hash } => Self {
                clip_hash: encode_id(&hash),
                outcome: "fetched",
            },
            PersonalClipOutcome::Unreachable { hash } => Self {
                clip_hash: encode_id(&hash),
                outcome: "unreachable",
            },
        }
    }
}

fn sound_dto(sound: &PersonalSound, available: bool) -> PersonalSoundDto {
    PersonalSoundDto {
        clip_hash: encode_id(&sound.clip.blob_hash),
        name: sound.name.as_str().to_owned(),
        emoji: sound.emoji.as_ref().map(|emoji| emoji.as_str().to_owned()),
        duration_ms: sound.clip.duration_ms,
        bytes: sound.clip.bytes,
        added_at_ms: sound.added_at_ms,
        available,
    }
}

/// A clip hash in canonical lowercase hex.
pub(crate) fn parse_clip_hash(value: &str) -> Result<[u8; 32], DesktopStateError> {
    if value.len() != 64 || value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(scoped_invalid_input());
    }
    data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(scoped_invalid_input)
}

pub(crate) fn map_personal_sound_error(error: PersonalSoundError) -> DesktopStateError {
    let kind = match error {
        PersonalSoundError::LibraryFull => ScopedErrorKind::PersonalLibraryFull,
        PersonalSoundError::Duplicate => ScopedErrorKind::PersonalSoundDuplicate,
        PersonalSoundError::NotFound => ScopedErrorKind::SoundNotFound,
        PersonalSoundError::InvalidName | PersonalSoundError::InvalidEmoji => {
            ScopedErrorKind::InvalidInput
        }
        PersonalSoundError::Clip(error) => sound_clip_error_kind(error),
        PersonalSoundError::Rebuild(_)
        | PersonalSoundError::Publish(_)
        | PersonalSoundError::Io(_) => ScopedErrorKind::Internal,
    };
    DesktopStateError::Scoped(kind)
}

impl DesktopState {
    fn personal_account(&self) -> Result<AccountId, DesktopStateError> {
        self.app
            .store()
            .local_identity()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .map(|identity| identity.account_id())
            .ok_or(DesktopStateError::StateUnavailable)
    }

    /// The library, with which clips this device holds. The newest library is signed as this
    /// device's own when it differs from its own last one.
    pub async fn personal_sounds(&self) -> Result<Vec<PersonalSoundDto>, DesktopStateError> {
        let account = self.personal_account()?;
        let library = match self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
        {
            Ok((device, binding)) => {
                let _operation = self.operations.write().await;
                let adopted = if self.device_binding_is_current(&binding, &device) {
                    self.app
                        .adopt_personal_sounds(device.signing_device(), account, now_ms())
                        .map_err(map_personal_sound_error)
                } else {
                    Err(scoped_stale_binding())
                };
                device.lock();
                adopted?
            }
            // A locked device still lists the library; it signs nothing.
            Err(_) => self
                .app
                .personal_sound_library(account)
                .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))?,
        };
        let files = self.app.personal_sound_files();
        Ok(library
            .sounds
            .as_slice()
            .iter()
            .map(|sound| sound_dto(sound, files.own_clip(&sound.clip.blob_hash).is_some()))
            .collect())
    }

    /// Adds a sound to the library from `source_base64`, trimmed to
    /// `trim_start_ms..trim_end_ms` (at most 8 s), like a Space sound.
    pub async fn add_personal_sound(
        &self,
        name: String,
        emoji: Option<String>,
        source_base64: String,
        trim_start_ms: u16,
        trim_end_ms: u16,
    ) -> Result<PersonalSoundDto, DesktopStateError> {
        let source = decode_space_sound_source(&source_base64)?;
        drop(source_base64);
        let account = self.personal_account()?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        // Decoding, normalising and encoding the clip is CPU work: off the async workers.
        let added = tokio::task::block_in_place(|| {
            self.app.add_personal_sound(
                device.signing_device(),
                account,
                PersonalSoundUpload {
                    source: &source,
                    trim: SoundClipTrim::new(trim_start_ms, trim_end_ms),
                    name: &name,
                    emoji: emoji.as_deref(),
                },
                now_ms(),
            )
        });
        device.lock();
        let sound = added.map_err(map_personal_sound_error)?;
        Ok(sound_dto(&sound, true))
    }

    /// Renames sound `clip_hash` of the library or changes its emoji.
    pub async fn update_personal_sound(
        &self,
        clip_hash: String,
        name: String,
        emoji: Option<String>,
    ) -> Result<(), DesktopStateError> {
        let hash = parse_clip_hash(&clip_hash)?;
        let account = self.personal_account()?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        let result = if self.device_binding_is_current(&binding, &device) {
            self.app
                .update_personal_sound(
                    device.signing_device(),
                    account,
                    hash,
                    name,
                    emoji,
                    now_ms(),
                )
                .map_err(map_personal_sound_error)
        } else {
            Err(scoped_stale_binding())
        };
        device.lock();
        result
    }

    /// Removes sound `clip_hash` from the library.
    pub async fn remove_personal_sound(&self, clip_hash: String) -> Result<(), DesktopStateError> {
        let hash = parse_clip_hash(&clip_hash)?;
        let account = self.personal_account()?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        let result = if self.device_binding_is_current(&binding, &device) {
            self.app
                .remove_personal_sound(device.signing_device(), account, hash, now_ms())
                .map_err(map_personal_sound_error)
        } else {
            Err(scoped_stale_binding())
        };
        device.lock();
        result
    }

    /// Fetches the library's clip `clip_hash` from the account's other devices when this
    /// device lacks it, waiting for the answer; `personal_sound_unreachable` when none came.
    pub async fn fetch_personal_sound(&self, clip_hash: String) -> Result<(), DesktopStateError> {
        let hash = parse_clip_hash(&clip_hash)?;
        let account = self.personal_account()?;
        if self.app.ready_personal_sound(&hash) {
            return Ok(());
        }
        let library = self
            .app
            .personal_sound_library(account)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))?;
        let sound = library
            .sound(&hash)
            .ok_or(DesktopStateError::Scoped(ScopedErrorKind::SoundNotFound))?;
        let mut outcomes = self.app.personal_clip_outcomes();
        self.app
            .want_personal_sound(hash, sound.clip.bytes, account, None);
        let waited = tokio::time::timeout(FETCH_WAIT, async {
            loop {
                match outcomes.recv().await {
                    Ok(PersonalClipOutcome::Fetched { hash: fetched }) if fetched == hash => {
                        return true;
                    }
                    Ok(PersonalClipOutcome::Unreachable { hash: missed }) if missed == hash => {
                        return false;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
                }
            }
        })
        .await;
        if waited != Ok(true) {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::PersonalSoundUnreachable,
            ));
        }
        // A sibling's clip is the library's own here too, so this device serves it onward.
        if let Some(bytes) = self.app.personal_sound_files().clip(&hash) {
            let _ = self.app.personal_sound_files().keep_own(&bytes);
        }
        Ok(())
    }

    /// How each personal clip asked for ends, from now on.
    pub(crate) fn subscribe_personal_clips(
        &self,
    ) -> tokio::sync::broadcast::Receiver<PersonalClipOutcome> {
        self.app.personal_clip_outcomes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_hash_is_canonical_lowercase_hex() {
        assert_eq!(parse_clip_hash(&"0a".repeat(32)).unwrap(), [0x0a; 32]);
        assert!(parse_clip_hash(&"0A".repeat(32)).is_err());
        assert!(parse_clip_hash("0a").is_err());
        assert!(parse_clip_hash(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn a_clip_outcome_event_carries_the_contract_payload() {
        let event = PersonalClipEvent::of(PersonalClipOutcome::Unreachable { hash: [0x0c; 32] });
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            serde_json::json!({ "clipHash": "0c".repeat(32), "outcome": "unreachable" })
        );
    }
}
