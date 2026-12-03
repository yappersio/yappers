//! The cover commands (2026-11-29 covers, `--coverage covers`): set, clear,
//! fetch and read the Space banner or a channel's cover, each the
//! `DesktopState` call the matching Tauri command makes. A cover is a
//! generated 1600x400 JPEG, so no file ships.

use std::sync::Arc;

use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult, view::to_json};

/// The cover commands; `None` for a command that is not one. `channelId`
/// absent names the Space banner.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    let space = || str_arg(args, "spaceId");
    let channel = || {
        args.get("channelId")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    Some(match cmd {
        "cover_set" => {
            async {
                let image = match args.get("shade").and_then(Value::as_u64) {
                    Some(shade) => Some(data_encoding::BASE64.encode(&cover_jpeg(
                        u8::try_from(shade).map_err(|_| CmdError::bad_args("shade"))?,
                    )?)),
                    None => None,
                };
                let focal = |key: &str| {
                    args.get(key)
                        .and_then(Value::as_u64)
                        .and_then(|value| u8::try_from(value).ok())
                        .ok_or_else(|| CmdError::bad_args(format!("missing {key}")))
                };
                let set = bot
                    .state
                    .scoped_set_cover(
                        space()?,
                        channel(),
                        image,
                        focal("focalX")?,
                        focal("focalY")?,
                    )
                    .await?;
                to_json(&set)
            }
            .await
        }
        "cover_clear" => {
            async { to_json(&bot.state.scoped_clear_cover(space()?, channel()).await?) }.await
        }
        "cover_fetch" => {
            async { to_json(&bot.state.scoped_fetch_cover(space()?, channel()).await?) }.await
        }
        // The image's shape and size, not its bytes.
        "cover_image" => {
            async {
                let image = to_json(&bot.state.scoped_cover_image(space()?, channel()).await?)?;
                let image = &image["image"];
                Ok(if image.is_null() {
                    json!({ "image": null })
                } else {
                    json!({ "image": {
                        "mediaType": image["mediaType"],
                        "pixelWidth": image["pixelWidth"],
                        "pixelHeight": image["pixelHeight"],
                        "base64Len": image["dataBase64"].as_str().map_or(0, str::len),
                    }})
                })
            }
            .await
        }
        _ => return None,
    })
}

/// A 1600x400 JPEG of one grey `shade`.
fn cover_jpeg(shade: u8) -> Result<Vec<u8>, CmdError> {
    let pixels = vec![shade; 1600 * 400 * 3];
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, 70)
        .write_image(&pixels, 1600, 400, ExtendedColorType::Rgb8)
        .map_err(|error| CmdError::new("encode", error.to_string()))?;
    Ok(encoded)
}

fn str_arg(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}
