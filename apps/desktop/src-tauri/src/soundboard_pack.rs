//! The soundboard's default pack (2026-11-18 design, section 5): fourteen
//! sounds with stable ids, available in every call. Their names are localised
//! in the UI (`voice.soundboard.default.<key>`); the clips ship as Ogg Opus
//! files in the app's resource folder, `soundboard/<key>.ogg` (bundled from
//! `assets/soundboard/`), and are read
//! and decoded once per process, then registered with each account's app
//! (`HubApp::set_default_sound_clips`), which plays them. A clip that is
//! missing or does not decode is unavailable; nothing is ever downloaded.

use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use hub_audio::{SOUND_CLIP_MAX_BYTES, SoundClip, decode_sound_clip};
use serde::Serialize;

/// One sound of the default pack.
pub(crate) struct DefaultSound {
    /// Stable, `1..=14` (`hub_app::DEFAULT_SOUND_IDS`).
    pub(crate) id: u16,
    /// The catalog key suffix and the clip's file stem.
    pub(crate) key: &'static str,
    pub(crate) emoji: &'static str,
}

/// The default pack, in id order. Every clip is the project's own synthesis,
/// original work released CC0 (`tools/soundboard/make_default_sounds.py`).
pub(crate) const DEFAULT_SOUNDS: [DefaultSound; 14] = [
    sound(1, "airhorn", "\u{1F4E2}"),
    sound(2, "rimshot", "\u{1F941}"),
    sound(3, "sadTrombone", "\u{1F3BA}"),
    sound(4, "crickets", "\u{1F997}"),
    sound(5, "recordScratch", "\u{1F4BF}"),
    sound(6, "applause", "\u{1F44F}"),
    sound(7, "bonk", "\u{1F528}"),
    sound(8, "bassDrop", "\u{1F4A5}"),
    sound(9, "wow", "\u{1F62E}"),
    sound(10, "laughTrack", "\u{1F602}"),
    sound(11, "ding", "\u{1F514}"),
    sound(12, "failBuzzer", "\u{274C}"),
    sound(13, "drumroll", "\u{1FA98}"),
    sound(14, "crowdCheer", "\u{1F389}"),
];

const fn sound(id: u16, key: &'static str, emoji: &'static str) -> DefaultSound {
    DefaultSound { id, key, emoji }
}

/// The resource folder the clips ship in.
const DEFAULT_PACK_DIRECTORY: &str = "soundboard";

/// One default sound as the UI lists it: `duration_ms` is `None` and
/// `available` false while its clip is not on this install.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultSoundDto {
    id: u16,
    key: &'static str,
    emoji: &'static str,
    duration_ms: Option<u16>,
    available: bool,
}

/// Whether `id` names a sound of the default pack.
pub(crate) fn is_default_sound(id: u16) -> bool {
    DEFAULT_SOUNDS.iter().any(|sound| sound.id == id)
}

/// The decoded clips of this install, by id, read once per process from
/// `resource_dir` on a blocking thread.
pub(crate) async fn default_clips(
    resource_dir: Option<PathBuf>,
) -> &'static BTreeMap<u16, Arc<SoundClip>> {
    static CLIPS: OnceLock<BTreeMap<u16, Arc<SoundClip>>> = OnceLock::new();
    if let Some(clips) = CLIPS.get() {
        return clips;
    }
    tokio::task::spawn_blocking(move || CLIPS.get_or_init(|| load_clips(resource_dir.as_deref())))
        .await
        .unwrap_or_else(|_| CLIPS.get_or_init(BTreeMap::new))
}

/// The default pack as the UI lists it, given the clips this install holds.
pub(crate) fn default_pack(clips: &BTreeMap<u16, Arc<SoundClip>>) -> Vec<DefaultSoundDto> {
    DEFAULT_SOUNDS
        .iter()
        .map(|sound| {
            let clip = clips.get(&sound.id);
            DefaultSoundDto {
                id: sound.id,
                key: sound.key,
                emoji: sound.emoji,
                duration_ms: clip.map(|clip| clip.duration_ms()),
                available: clip.is_some(),
            }
        })
        .collect()
}

/// Reads and decodes every default clip under `resource_dir`; a clip that is
/// missing, over its byte bound or does not decode is left out.
fn load_clips(resource_dir: Option<&Path>) -> BTreeMap<u16, Arc<SoundClip>> {
    let Some(directory) = resource_dir.map(|directory| directory.join(DEFAULT_PACK_DIRECTORY))
    else {
        return BTreeMap::new();
    };
    let mut clips = BTreeMap::new();
    for sound in &DEFAULT_SOUNDS {
        let path = directory.join(format!("{}.ogg", sound.key));
        match read_clip(&path) {
            Ok(Some(clip)) => {
                clips.insert(sound.id, Arc::new(clip));
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(key = sound.key, %error, "a default sound did not load");
            }
        }
    }
    clips
}

/// The clip at `path`, `None` when there is no such file.
fn read_clip(path: &Path) -> Result<Option<SoundClip>, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    // One byte past the bound, so a larger file reaches the decoder's own refusal.
    file.take(SOUND_CLIP_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    decode_sound_clip(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [&str; 14] = [
        "airhorn",
        "rimshot",
        "sadTrombone",
        "crickets",
        "recordScratch",
        "applause",
        "bonk",
        "bassDrop",
        "wow",
        "laughTrack",
        "ding",
        "failBuzzer",
        "drumroll",
        "crowdCheer",
    ];

    #[test]
    fn soundboard_default_pack_lists_fourteen_sounds_in_key_order() {
        let pack = default_pack(&BTreeMap::new());
        assert_eq!(pack.len(), KEYS.len());
        for (index, (entry, key)) in pack.iter().zip(KEYS).enumerate() {
            assert_eq!(usize::from(entry.id), index + 1);
            assert_eq!(entry.key, key);
            assert!(!entry.emoji.is_empty(), "{key} has an emoji");
        }
        assert!(is_default_sound(1) && is_default_sound(14));
        assert!(!is_default_sound(0) && !is_default_sound(15));
    }

    #[test]
    fn soundboard_default_pack_without_files_is_all_unavailable() {
        let directory = tempfile::tempdir().unwrap();
        let clips = load_clips(Some(directory.path()));
        assert!(clips.is_empty());
        assert!(load_clips(None).is_empty());
        let pack = serde_json::to_value(default_pack(&clips)).unwrap();
        for entry in pack.as_array().unwrap() {
            assert_eq!(entry["available"], false);
            assert!(entry["durationMs"].is_null());
        }
    }

    #[test]
    fn soundboard_shipped_clips_all_decode() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let clips = load_clips(Some(&assets));
        assert_eq!(
            clips.len(),
            DEFAULT_SOUNDS.len(),
            "every default clip ships and decodes"
        );
        for clip in clips.values() {
            assert!(clip.duration_ms() <= 3_000);
        }
    }

    #[test]
    fn soundboard_default_pack_refuses_a_clip_that_does_not_decode() {
        let directory = tempfile::tempdir().unwrap();
        let pack_directory = directory.path().join(DEFAULT_PACK_DIRECTORY);
        std::fs::create_dir(&pack_directory).unwrap();
        std::fs::write(pack_directory.join("airhorn.ogg"), b"not an ogg file").unwrap();
        assert!(load_clips(Some(directory.path())).is_empty());
    }
}
