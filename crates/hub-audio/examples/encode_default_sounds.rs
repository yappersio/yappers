//! Turns the rendered default-pack WAVs (`tools/soundboard/make_default_sounds.py`) into the
//! shipped soundboard clips with the app's own clip pipeline: trim to the whole file, fade,
//! normalise to the clip loudness, encode Ogg Opus. Deterministic: same WAVs, same bytes.
//! Usage: encode_default_sounds <wav dir> <out dir>

use std::{env, fs, path::Path};

use hub_audio::{SoundClipTrim, decode_sound_clip, encode_sound_clip, prepare_sound_clip};

fn main() {
    let args: Vec<String> = env::args().collect();
    let (wav_dir, out_dir) = (Path::new(&args[1]), Path::new(&args[2]));
    fs::create_dir_all(out_dir).unwrap();
    let mut wavs: Vec<_> = fs::read_dir(wav_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
        .collect();
    wavs.sort();
    for path in wavs {
        let bytes = fs::read(&path).unwrap();
        // 44-byte canonical header; the data chunk gives the length in 48 kHz mono samples.
        let samples = (bytes.len() - 44) / 2;
        let ms = u16::try_from(samples * 1000 / 48_000).unwrap();
        let normalised = prepare_sound_clip(&bytes, SoundClipTrim::new(0, ms)).unwrap();
        let ogg = encode_sound_clip(&normalised.clip).unwrap();
        // The host loads the shipped file with this decoder; prove it round-trips.
        assert_eq!(
            decode_sound_clip(&ogg).unwrap().duration_ms(),
            normalised.clip.duration_ms()
        );
        let name = path.file_stem().unwrap().to_string_lossy();
        fs::write(out_dir.join(format!("{name}.ogg")), &ogg).unwrap();
        println!(
            "{name}: {} ms, {} bytes, measured {:.1} LUFS, gain {:+.1} dB",
            normalised.clip.duration_ms(),
            ogg.len(),
            normalised.measured_lufs,
            normalised.applied_gain_db
        );
    }
}
