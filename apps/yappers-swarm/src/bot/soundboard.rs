//! The soundboard commands (soundboard S6, `--coverage soundboard`): a
//! Space's sound pack -- add, rename, remove, list and fetch a sound -- and
//! playing a sound in the voice channel the bot is in, the soundboard's
//! master mute, and the call's play counters. Every command is the
//! `DesktopState` call the matching Tauri command makes. A sound is added
//! from a generated tone (16-bit 48 kHz mono WAV), so no file ships.

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks::{self, SoundRefDto, SoundboardSettings};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult, view::to_json};

/// The tone a generated sound plays.
const TONE_HZ: f64 = 660.0;
const TONE_LEVEL: f64 = 8_000.0;
const SAMPLE_RATE_HZ: u32 = 48_000;

/// The soundboard commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    let get = |key: &str| str_arg(args, key);
    Some(match cmd {
        "sound_add" => sound_add(bot, args).await,
        "sound_update" => {
            async {
                bot.state
                    .scoped_update_space_sound(get("spaceId")?, get("soundId")?, get("name")?, None)
                    .await?;
                Ok(json!({}))
            }
            .await
        }
        "sound_remove" => {
            async {
                bot.state
                    .scoped_remove_space_sound(get("spaceId")?, get("soundId")?)
                    .await?;
                Ok(json!({}))
            }
            .await
        }
        "space_sounds" => {
            async {
                let sounds = bot.state.scoped_space_sounds(get("spaceId")?).await?;
                Ok(json!({ "sounds": to_json(&sounds)? }))
            }
            .await
        }
        "sound_fetch" => {
            async {
                bot.state
                    .scoped_fetch_space_sound(get("spaceId")?, get("soundId")?)
                    .await?;
                Ok(json!({}))
            }
            .await
        }
        "soundboard_play" => soundboard_play(bot, args).await,
        // "My sounds": the account's own library, and a play in whatever call the bot is in.
        "personal_sound_add" => personal_sound_add(bot, args).await,
        "personal_sounds" => {
            async {
                let sounds = bot.state.personal_sounds().await?;
                Ok(json!({ "sounds": to_json(&sounds)? }))
            }
            .await
        }
        "personal_sound_fetch" => {
            async {
                bot.state.fetch_personal_sound(get("clipHash")?).await?;
                Ok(json!({}))
            }
            .await
        }
        "soundboard_play_any" => {
            async {
                let sound: SoundRefDto =
                    serde_json::from_value(args.get("sound").cloned().unwrap_or_default())
                        .map_err(|error| CmdError::bad_args(format!("sound: {error}")))?;
                bot.state.soundboard_play(sound).await?;
                Ok(json!({}))
            }
            .await
        }
        "soundboard_mute" => soundboard_mute(bot, args).await,
        "soundboard_state" => soundboard_state(bot).await,
        _ => return None,
    })
}

/// Adds a sound of `durationMs` (default 800) generated tone to `spaceId`'s
/// pack as `name`; answers the add result (`soundId`, loudness).
async fn sound_add(bot: &Bot, args: &Value) -> CmdResult {
    let space = str_arg(args, "spaceId")?;
    let name = str_arg(args, "name")?;
    let duration_ms = args
        .get("durationMs")
        .and_then(Value::as_u64)
        .unwrap_or(800);
    let duration_ms =
        u16::try_from(duration_ms).map_err(|_| CmdError::bad_args("durationMs too large"))?;
    let source = data_encoding::BASE64.encode(&tone_wav(duration_ms));
    let added = bot
        .state
        .scoped_add_space_sound(space, name, None, source, 0, duration_ms)
        .await?;
    to_json(&added)
}

/// Adds a `durationMs` (default 900) generated tone to the account's own library as
/// `name`; answers the library entry (`clipHash`, `available`).
async fn personal_sound_add(bot: &Bot, args: &Value) -> CmdResult {
    let name = str_arg(args, "name")?;
    let duration_ms = args
        .get("durationMs")
        .and_then(Value::as_u64)
        .unwrap_or(900);
    let duration_ms =
        u16::try_from(duration_ms).map_err(|_| CmdError::bad_args("durationMs too large"))?;
    let source = data_encoding::BASE64.encode(&tone_wav(duration_ms));
    let added = bot
        .state
        .add_personal_sound(name, None, source, 0, duration_ms)
        .await?;
    to_json(&added)
}

/// Plays `sound` (a `SoundRefDto`) in the voice channel the bot is in, which
/// must be `spaceId`'s `channelId`.
async fn soundboard_play(bot: &Bot, args: &Value) -> CmdResult {
    let voice = to_json(&bot.state.scoped_voice_state().await?)?;
    let channel = &voice["channel"];
    if channel["spaceId"].as_str() != Some(str_arg(args, "spaceId")?.as_str())
        || channel["channelId"].as_str() != Some(str_arg(args, "channelId")?.as_str())
    {
        return Err(CmdError::new(
            "not_in_channel",
            "the bot is not in that voice channel",
        ));
    }
    let sound: SoundRefDto = serde_json::from_value(args.get("sound").cloned().unwrap_or_default())
        .map_err(|error| CmdError::bad_args(format!("sound: {error}")))?;
    bot.state.soundboard_play(sound).await?;
    Ok(json!({}))
}

/// Turns the soundboard's master mute on or off (`on`), the rest of the
/// settings as they are.
async fn soundboard_mute(bot: &Bot, args: &Value) -> CmdResult {
    let on = args
        .get("on")
        .and_then(Value::as_bool)
        .ok_or_else(|| CmdError::bad_args("missing bool `on`"))?;
    let mut settings = to_json(&bot.state.soundboard_settings())?;
    settings["muted"] = Value::Bool(on);
    let settings: SoundboardSettings = serde_json::from_value(settings)
        .map_err(|error| CmdError::new("serialize", error.to_string()))?;
    to_json(&bot.state.soundboard_set_settings(settings).await?)
}

/// The current call's play counters (`null` outside a call) and the
/// soundboard's settings.
async fn soundboard_state(bot: &Bot) -> CmdResult {
    Ok(json!({
        "counters": swarm_hooks::soundboard_counters(&bot.state).await,
        "settings": to_json(&bot.state.soundboard_settings())?,
    }))
}

fn str_arg(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

/// A `duration_ms` tone as a 16-bit 48 kHz mono WAV file.
fn tone_wav(duration_ms: u16) -> Vec<u8> {
    let samples = u32::from(duration_ms) * (SAMPLE_RATE_HZ / 1_000);
    let data_bytes = samples * 2;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE_HZ * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for index in 0..samples {
        let t = f64::from(index) / f64::from(SAMPLE_RATE_HZ);
        let sample = (t * TONE_HZ * std::f64::consts::TAU).sin() * TONE_LEVEL;
        wav.extend_from_slice(&(sample as i16).to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundboard_tone_is_a_wav_of_the_asked_length() {
        let wav = tone_wav(500);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 500 * 48 * 2);
    }
}
