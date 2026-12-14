//! "My sounds": the account's own soundboard library ([`hub_core::personal_sounds`]).
//!
//! **The library** is the newest `PERSONAL_SOUNDS` record of any of the account's devices
//! ([`latest_personal_library`]), so an edit on one device reaches the others through
//! own-account sync. Every edit signs a whole new library from the newest one. A device that
//! finds a newer library than its own last record signs a copy of it as its own
//! ([`HubApp::adopt_personal_sounds`]): the library then outlives the device that wrote it, so
//! revoking that device never takes the library with it.
//!
//! **The clips** are sealed Ogg Opus files named by their BLAKE3 hash: the library's own in
//! [`PERSONAL_SOUND_DIRECTORY`], and other people's personal sounds this device heard in
//! [`HEARD_SOUND_DIRECTORY`] (at most [`HEARD_SOUNDS_KEPT`], the oldest going first). A read
//! re-hashes the bytes; a file that does not match is no clip.
//!
//! **Serving.** This device answers a `PERSONAL_SOUND` request over `/hub/sticker-pack/1` only
//! for a hash its current library holds and whose file it has ([`PersonalSoundIndex`]): a
//! sibling copying the library, or a listener who heard the sound in a call. A heard clip, a
//! removed sound or any other file is never served.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use hub_audio::{SoundClipError, SoundClipTrim, encode_sound_clip, prepare_sound_clip};
use hub_core::{
    bounded::BoundedVec,
    ids::AccountId,
    limits::{PERSONAL_SOUND_LIBRARY_MAX, SOUND_CLIP_MAX_BYTES},
    personal_sounds::{PersonalSound, PersonalSoundLibrary},
    room_scoped_control::{RoomSoundClipRef, RoomSoundEmoji, RoomSoundFormat, RoomSoundName},
    wire::WireVersion,
};
use hub_crypto::{DataAtRestKey, DataPurpose, DeviceKeyBundle, data_at_rest::SealedFiles};
use hub_viewbase::domain::{DecodedDomainBody, DecodedDomainOperation};

use crate::{AccountCheckpointError, HubApp, RebuildAccountViewError};

/// The account-local folder of the library's clips.
pub const PERSONAL_SOUND_DIRECTORY: &str = "expressions/sounds";
/// The account-local folder of other people's personal sounds this device heard.
pub const HEARD_SOUND_DIRECTORY: &str = "expressions/sounds-heard";
/// How many heard clips stay; the oldest goes first.
pub const HEARD_SOUNDS_KEPT: usize = 256;
const PERSONAL_SOUND_FILE_PURPOSE: &str = "personal-sound";
const HEARD_SOUND_FILE_PURPOSE: &str = "heard-sound";

/// Why a library change did not happen.
#[derive(Debug, thiserror::Error)]
pub enum PersonalSoundError {
    #[error("the library holds {PERSONAL_SOUND_LIBRARY_MAX} sounds already")]
    LibraryFull,
    #[error("the library holds this sound already")]
    Duplicate,
    #[error("the library holds no such sound")]
    NotFound,
    #[error("the sound's name is invalid")]
    InvalidName,
    #[error("the sound's emoji is invalid")]
    InvalidEmoji,
    #[error(transparent)]
    Clip(#[from] SoundClipError),
    #[error(transparent)]
    Rebuild(Box<RebuildAccountViewError>),
    #[error(transparent)]
    Publish(Box<AccountCheckpointError>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<RebuildAccountViewError> for PersonalSoundError {
    fn from(error: RebuildAccountViewError) -> Self {
        Self::Rebuild(Box::new(error))
    }
}

impl From<AccountCheckpointError> for PersonalSoundError {
    fn from(error: AccountCheckpointError) -> Self {
        Self::Publish(Box::new(error))
    }
}

/// A sound to add to the library: the source file, the part of it to keep, its name and emoji.
#[derive(Clone, Copy, Debug)]
pub struct PersonalSoundUpload<'a> {
    pub source: &'a [u8],
    pub trim: SoundClipTrim,
    pub name: &'a str,
    pub emoji: Option<&'a str>,
}

/// The hashes this device serves: its current library's, whose files it holds.
#[derive(Debug, Default)]
pub struct PersonalSoundIndex(Mutex<HashSet<[u8; 32]>>);

impl PersonalSoundIndex {
    /// Serves exactly `library`'s clips from now on.
    pub fn set(&self, library: &PersonalSoundLibrary) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = library
            .sounds
            .as_slice()
            .iter()
            .map(|sound| sound.clip.blob_hash)
            .collect();
    }

    #[must_use]
    pub fn contains(&self, hash: &[u8; 32]) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(hash)
    }
}

/// The sealed clip folders of one account.
pub struct PersonalSoundFiles {
    own: PathBuf,
    heard: PathBuf,
    files: SealedFiles,
}

impl std::fmt::Debug for PersonalSoundFiles {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PersonalSoundFiles")
            .field("own", &self.own)
            .field("heard", &self.heard)
            .finish_non_exhaustive()
    }
}

impl PersonalSoundFiles {
    /// The folders of the account `app` opens.
    #[must_use]
    pub fn of(app: &HubApp) -> Self {
        let store = app.store();
        Self::with_key(store.data_dir(), store.data_key())
    }

    /// The folders under `data_dir`, sealed with `key`'s personal-file subkey.
    #[must_use]
    pub fn with_key(data_dir: &Path, key: &DataAtRestKey) -> Self {
        Self {
            own: data_dir.join(PERSONAL_SOUND_DIRECTORY),
            heard: data_dir.join(HEARD_SOUND_DIRECTORY),
            files: key.sealed_files(DataPurpose::Avatars),
        }
    }

    fn path(folder: &Path, hash: &[u8; 32]) -> PathBuf {
        folder.join(format!("{}.ogg", data_encoding::HEXLOWER.encode(hash)))
    }

    fn read(&self, folder: &Path, purpose: &str, hash: &[u8; 32]) -> Option<Vec<u8>> {
        let bytes = self
            .files
            .read(&Self::path(folder, hash), purpose)
            .ok()??
            .to_vec();
        (!bytes.is_empty()
            && bytes.len() <= SOUND_CLIP_MAX_BYTES as usize
            && blake3::hash(&bytes).as_bytes() == hash)
            .then_some(bytes)
    }

    /// The library's clip `hash`, re-hashed.
    #[must_use]
    pub fn own_clip(&self, hash: &[u8; 32]) -> Option<Vec<u8>> {
        self.read(&self.own, PERSONAL_SOUND_FILE_PURPOSE, hash)
    }

    /// The clip `hash`: the library's, else one heard here.
    #[must_use]
    pub fn clip(&self, hash: &[u8; 32]) -> Option<Vec<u8>> {
        self.own_clip(hash)
            .or_else(|| self.read(&self.heard, HEARD_SOUND_FILE_PURPOSE, hash))
    }

    /// Keeps `bytes` as a clip of the library; answers its hash.
    pub fn keep_own(&self, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
        let hash = *blake3::hash(bytes).as_bytes();
        if self.own_clip(&hash).is_none() {
            std::fs::create_dir_all(&self.own)?;
            self.files.write(
                &Self::path(&self.own, &hash),
                PERSONAL_SOUND_FILE_PURPOSE,
                bytes,
            )?;
        }
        Ok(hash)
    }

    /// Keeps `bytes`, a clip heard from someone else, past the oldest of
    /// [`HEARD_SOUNDS_KEPT`]; answers its hash.
    pub fn keep_heard(&self, bytes: &[u8]) -> std::io::Result<[u8; 32]> {
        let hash = *blake3::hash(bytes).as_bytes();
        std::fs::create_dir_all(&self.heard)?;
        self.files.write(
            &Self::path(&self.heard, &hash),
            HEARD_SOUND_FILE_PURPOSE,
            bytes,
        )?;
        self.prune_heard()?;
        Ok(hash)
    }

    fn prune_heard(&self) -> std::io::Result<()> {
        let mut entries: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&self.heard)?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, entry.path()))
            })
            .collect();
        if entries.len() <= HEARD_SOUNDS_KEPT {
            return Ok(());
        }
        entries.sort();
        for (_, path) in entries.iter().take(entries.len() - HEARD_SOUNDS_KEPT) {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }

    /// Drops the library's clip `hash` (a removed sound).
    pub fn forget_own(&self, hash: &[u8; 32]) -> std::io::Result<()> {
        match std::fs::remove_file(Self::path(&self.own, hash)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

/// The account's library among `decoded`: the newest record of any device, by creation time
/// then operation id; `None` while the account never signed one.
#[must_use]
pub fn latest_personal_library<'a>(
    decoded: impl IntoIterator<Item = &'a DecodedDomainOperation>,
) -> Option<PersonalSoundLibrary> {
    decoded
        .into_iter()
        .filter_map(|operation| match operation.body() {
            DecodedDomainBody::PersonalSounds(library) => {
                let unsigned = &operation.operation().unsigned;
                Some((
                    (unsigned.id_body.created_at_ms, unsigned.operation_id),
                    library,
                ))
            }
            _ => None,
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, library)| library.clone())
}

/// A sound's validated name and emoji.
fn name_and_emoji(
    name: String,
    emoji: Option<String>,
) -> Result<(RoomSoundName, Option<RoomSoundEmoji>), PersonalSoundError> {
    let name = RoomSoundName::new(name).map_err(|_| PersonalSoundError::InvalidName)?;
    let emoji = emoji
        .filter(|emoji| !emoji.is_empty())
        .map(RoomSoundEmoji::new)
        .transpose()
        .map_err(|_| PersonalSoundError::InvalidEmoji)?;
    Ok((name, emoji))
}

/// The library with its sounds replaced by `sounds`.
fn library_of(sounds: Vec<PersonalSound>) -> Result<PersonalSoundLibrary, PersonalSoundError> {
    Ok(PersonalSoundLibrary {
        sounds: BoundedVec::new(sounds).map_err(|_| PersonalSoundError::LibraryFull)?,
        ..PersonalSoundLibrary::empty()
    })
}

impl HubApp {
    /// The account's current library (empty while it never signed one), and the served index
    /// set to it.
    pub fn personal_sound_library(
        &self,
        account: AccountId,
    ) -> Result<PersonalSoundLibrary, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account)?;
        let library = latest_personal_library(&prepared.base.domain().decoded)
            .unwrap_or_else(PersonalSoundLibrary::empty);
        self.personal_sound_index.set(&library);
        Ok(library)
    }

    /// This device's personal sound folders.
    #[must_use]
    pub fn personal_sound_files(&self) -> PersonalSoundFiles {
        PersonalSoundFiles::of(self)
    }

    /// Signs the account's newest library as this device's own record when its own last one
    /// says otherwise, so the library outlives the device that wrote it. Answers the library.
    pub fn adopt_personal_sounds(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        at: u64,
    ) -> Result<PersonalSoundLibrary, PersonalSoundError> {
        let library = self.personal_sound_library(account)?;
        if !library.sounds.as_slice().is_empty() {
            self.account_checkpoints()
                .publish_personal_sounds(device, &library, at)?;
        }
        Ok(library)
    }

    /// Adds a sound to the library: `source` decoded, trimmed to `trim`, normalised and
    /// encoded like a Space sound (at most 8 s), kept sealed, and the library signed with it
    /// at its end. A clip the library holds already is refused.
    pub fn add_personal_sound(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        upload: PersonalSoundUpload<'_>,
        at: u64,
    ) -> Result<PersonalSound, PersonalSoundError> {
        let (name, emoji) =
            name_and_emoji(upload.name.to_owned(), upload.emoji.map(str::to_owned))?;
        let normalised = prepare_sound_clip(upload.source, upload.trim)?;
        let encoded = encode_sound_clip(&normalised.clip)?;
        let bytes = u32::try_from(encoded.len())
            .ok()
            .filter(|bytes| *bytes <= SOUND_CLIP_MAX_BYTES)
            .ok_or(SoundClipError::TooLarge)?;
        let current = self.personal_sound_library(account)?;
        let hash = *blake3::hash(&encoded).as_bytes();
        if current.sound(&hash).is_some() {
            return Err(PersonalSoundError::Duplicate);
        }
        if current.sounds.len() >= PERSONAL_SOUND_LIBRARY_MAX {
            return Err(PersonalSoundError::LibraryFull);
        }
        self.personal_sound_files().keep_own(&encoded)?;
        let sound = PersonalSound {
            clip: RoomSoundClipRef {
                version: WireVersion::new(),
                format: RoomSoundFormat::OGG_OPUS,
                blob_hash: hash,
                bytes,
                duration_ms: normalised.clip.duration_ms(),
            },
            name,
            emoji,
            added_at_ms: at,
        };
        let mut sounds = current.sounds.as_slice().to_vec();
        sounds.push(sound.clone());
        let library = library_of(sounds)?;
        self.account_checkpoints()
            .publish_personal_sounds(device, &library, at)?;
        self.personal_sound_index.set(&library);
        Ok(sound)
    }

    /// Renames sound `hash` of the library and sets its emoji.
    pub fn update_personal_sound(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        hash: [u8; 32],
        name: String,
        emoji: Option<String>,
        at: u64,
    ) -> Result<(), PersonalSoundError> {
        let (name, emoji) = name_and_emoji(name, emoji)?;
        let current = self.personal_sound_library(account)?;
        let mut sounds = current.sounds.as_slice().to_vec();
        let sound = sounds
            .iter_mut()
            .find(|sound| sound.clip.blob_hash == hash)
            .ok_or(PersonalSoundError::NotFound)?;
        sound.name = name;
        sound.emoji = emoji;
        let library = library_of(sounds)?;
        self.account_checkpoints()
            .publish_personal_sounds(device, &library, at)?;
        Ok(())
    }

    /// Removes sound `hash` from the library and drops its clip here; the account's other
    /// devices stop listing it after sync.
    pub fn remove_personal_sound(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        hash: [u8; 32],
        at: u64,
    ) -> Result<(), PersonalSoundError> {
        let current = self.personal_sound_library(account)?;
        if current.sound(&hash).is_none() {
            return Err(PersonalSoundError::NotFound);
        }
        let sounds = current
            .sounds
            .as_slice()
            .iter()
            .filter(|sound| sound.clip.blob_hash != hash)
            .cloned()
            .collect();
        let library = library_of(sounds)?;
        self.account_checkpoints()
            .publish_personal_sounds(device, &library, at)?;
        self.personal_sound_index.set(&library);
        self.personal_sound_files().forget_own(&hash)?;
        Ok(())
    }

    /// Makes personal clip `hash` ready to play at once: decoded already, or decoded now from
    /// this device's folders. `false` when no folder holds it: ask for it
    /// ([`Self::want_personal_sound`]).
    pub fn ready_personal_sound(&self, hash: &[u8; 32]) -> bool {
        let clips = self.soundboard_clips();
        if clips.decoded(hash).is_some() {
            return true;
        }
        let Some(bytes) = self.personal_sound_files().clip(hash) else {
            return false;
        };
        match hub_audio::decode_sound_clip(&bytes) {
            Ok(clip) => {
                clips.insert(*hash, std::sync::Arc::new(clip));
                true
            }
            Err(_) => false,
        }
    }

    /// Asks for personal clip `hash` (at most `bytes` long) of `owner`'s library in the
    /// background, from `owner`'s devices and the connected members of `room_id`; how it ends
    /// comes through [`Self::personal_clip_outcomes`].
    pub fn want_personal_sound(
        &self,
        hash: [u8; 32],
        bytes: u32,
        owner: AccountId,
        room_id: Option<hub_core::ids::RoomId>,
    ) {
        self.soundboard_clips()
            .want_personal(crate::audio_runtime::PersonalClipWant {
                hash,
                bytes,
                owner,
                room_id,
            });
    }

    /// How each personal clip asked for ends, from now on: fetched, or no holder reached.
    pub fn personal_clip_outcomes(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::audio_runtime::PersonalClipOutcome> {
        self.soundboard_clips().personal_outcomes()
    }

    /// The clip `hash` this device can serve: a sound of its current library whose file it
    /// holds, re-hashed.
    #[must_use]
    pub fn served_personal_sound(&self, hash: &[u8; 32]) -> Option<Vec<u8>> {
        if !self.personal_sound_index.contains(hash) {
            return None;
        }
        self.personal_sound_files().own_clip(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> DataAtRestKey {
        DataAtRestKey::generate(&mut hub_crypto::OsEntropy).unwrap()
    }

    #[test]
    fn a_clip_is_read_back_only_when_it_rehashes() {
        let dir = tempfile::tempdir().unwrap();
        let files = PersonalSoundFiles::with_key(dir.path(), &key());
        let hash = files.keep_own(b"OggS clip").unwrap();
        assert_eq!(files.own_clip(&hash).as_deref(), Some(&b"OggS clip"[..]));
        assert_eq!(files.clip(&hash).as_deref(), Some(&b"OggS clip"[..]));
        assert!(files.own_clip(&[1; 32]).is_none());
        files.forget_own(&hash).unwrap();
        assert!(files.own_clip(&hash).is_none());
        files.forget_own(&hash).unwrap();
    }

    #[test]
    fn a_heard_clip_is_no_library_clip_and_the_oldest_go_past_the_bound() {
        let dir = tempfile::tempdir().unwrap();
        let files = PersonalSoundFiles::with_key(dir.path(), &key());
        let first = files.keep_heard(b"heard 0").unwrap();
        assert!(files.own_clip(&first).is_none());
        assert_eq!(files.clip(&first).as_deref(), Some(&b"heard 0"[..]));
        for index in 1..=HEARD_SOUNDS_KEPT {
            files
                .keep_heard(format!("heard {index}").as_bytes())
                .unwrap();
        }
        let kept = std::fs::read_dir(dir.path().join(HEARD_SOUND_DIRECTORY))
            .unwrap()
            .count();
        assert_eq!(kept, HEARD_SOUNDS_KEPT);
    }

    #[test]
    fn the_index_serves_exactly_the_library() {
        let index = PersonalSoundIndex::default();
        let mut library = PersonalSoundLibrary::empty();
        library.sounds = BoundedVec::new(vec![PersonalSound {
            clip: RoomSoundClipRef {
                version: WireVersion::new(),
                format: RoomSoundFormat::OGG_OPUS,
                blob_hash: [3; 32],
                bytes: 10,
                duration_ms: 500,
            },
            name: RoomSoundName::new("Gong".to_owned()).unwrap(),
            emoji: None,
            added_at_ms: 1,
        }])
        .unwrap();
        index.set(&library);
        assert!(index.contains(&[3; 32]));
        assert!(!index.contains(&[4; 32]));
        index.set(&PersonalSoundLibrary::empty());
        assert!(!index.contains(&[3; 32]));
    }
}
