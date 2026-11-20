#![no_main]
use hub_audio::{
    SOUND_CLIP_MAX_BYTES, SOUND_CLIP_MAX_MS, SOUND_CLIP_MAX_SOURCE_BYTES, SOUND_CLIP_MIN_MS,
    SoundClipTrim, decode_sound_clip, prepare_sound_clip,
};

// The two sound clip entry points: the strict playback decoder for this
// app's stored clips, and the upload path that sniffs, bounds, decodes,
// resamples and normalises arbitrary source bytes. Every accepted result
// must be inside the clip caps; every other input must be a typed error,
// never a panic or an unbounded allocation past the source cap.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(clip) = decode_sound_clip(data) {
        assert!(
            (SOUND_CLIP_MIN_MS..=SOUND_CLIP_MAX_MS).contains(&clip.duration_ms()),
            "a decoded clip is inside its duration bounds"
        );
        assert!(!clip.frames().is_empty(), "a decoded clip has frames");
        assert!(
            data.len() <= SOUND_CLIP_MAX_BYTES,
            "a decoded clip was inside its encoded bound"
        );
    }
    for trim in [SoundClipTrim::new(0, 100), SoundClipTrim::new(0, 5_000)] {
        if let Ok(prepared) = prepare_sound_clip(data, trim) {
            assert!(
                (SOUND_CLIP_MIN_MS..=SOUND_CLIP_MAX_MS).contains(&prepared.clip.duration_ms()),
                "a prepared clip is inside its duration bounds"
            );
            assert!(
                data.len() <= SOUND_CLIP_MAX_SOURCE_BYTES,
                "a prepared clip was inside its source bound"
            );
        }
    }
});
