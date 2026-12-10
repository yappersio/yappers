//! The commands of the coverage ranks for features that landed after the 0.0.2 round (78 and
//! on): link previews, Space short codes and avatars, Space and channel management, search,
//! Storage, small-group settings and approvals, forwarding, My Yapps, sticker packs and the
//! channel creation flood. Each is the `DesktopState` call the matching Tauri command makes (or
//! the renderer's flow around it, through `swarm_hooks::features`).

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks::{
    self, DmAttachmentSelectionRef, ScopedAttachmentSelectionRef, features,
};
use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult, view::to_json};

fn text(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

fn opt_text(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn flag(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn hook(code: &str) -> impl Fn(String) -> CmdError + '_ {
    move |error| CmdError::new(&error, code)
}

fn input<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, CmdError> {
    serde_json::from_value(value).map_err(|error| CmdError::bad_args(error.to_string()))
}

/// The Space short code prefix a shared link carries (`shortCode.ts`, `parseOpenIntent.ts`):
/// the code after it is what the app joins with.
pub const SPACE_LINK_PREFIX: &str = "https://yapp.contact/space#";

/// The commands of this module; `None` for a command that is not one.
#[allow(clippy::too_many_lines)]
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        // Cross-machine runs: every connection this process made or took, with the path class
        // its handshake selected and the bytes each path carried (`hub_net::swarm_hooks`).
        "path_ledger" => Ok(path_ledger()),
        // Rank 78: link previews.
        "link_previews_set" => {
            async { to_json(&bot.state.link_previews_set(flag(args, "enabled"))?) }.await
        }
        "link_preview_probe" => features::link_preview_probe(&bot.state, opt_text(args, "url"))
            .await
            .map_err(hook("link_preview_probe")),

        // Rank 79: Space short codes.
        "space_short_codes" => {
            async { to_json(&bot.state.space_short_codes(text(args, "spaceId")?)?) }.await
        }
        "revoke_space_code" => {
            async {
                to_json(
                    &bot.state
                        .revoke_space_short_code(text(args, "code")?)
                        .await?,
                )
            }
            .await
        }
        // A shared `https://yapp.contact/space#CODE` link: the code it carries joins, as the
        // app's open intent hands it on.
        "join_space_by_link" => {
            async {
                let link = text(args, "link")?;
                let code = link
                    .strip_prefix(SPACE_LINK_PREFIX)
                    .ok_or_else(|| CmdError::bad_args("not a Space code link"))?;
                if let (Some(space), Some(history)) =
                    (opt_text(args, "spaceId"), opt_text(args, "joinHistory"))
                {
                    bot.state.scoped_choose_join_history(space, history).await?;
                }
                to_json(
                    &bot.state
                        .join_space_by_code(
                            code.to_owned(),
                            None,
                            None,
                            text(args, "expectedSpaceId")?,
                        )
                        .await?,
                )
            }
            .await
        }

        // Rank 80: the Space avatar.
        "space_avatar_set" => {
            async {
                let shade = args.get("shade").and_then(Value::as_u64).unwrap_or(80);
                let image = avatar_jpeg(u8::try_from(shade).unwrap_or(80))?;
                to_json(
                    &bot.state
                        .scoped_set_space_avatar(
                            text(args, "spaceId")?,
                            data_encoding::BASE64.encode(&image),
                        )
                        .await?,
                )
            }
            .await
        }
        "space_avatar_clear" => {
            async {
                to_json(
                    &bot.state
                        .scoped_clear_space_avatar(text(args, "spaceId")?)
                        .await?,
                )
            }
            .await
        }
        "space_avatar_fetch" => {
            async {
                to_json(
                    &bot.state
                        .scoped_fetch_space_avatar(text(args, "spaceId")?)
                        .await?,
                )
            }
            .await
        }
        // The image's shape and size, not its bytes.
        "space_avatar_image" => {
            async {
                let image = to_json(
                    &bot.state
                        .scoped_space_avatar_image(text(args, "spaceId")?)
                        .await?,
                )?;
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
        "space_avatar_blob" => {
            async {
                features::space_avatar_blob(&bot.state, &text(args, "spaceId")?)
                    .map_err(hook("space_avatar_blob"))
            }
            .await
        }
        "blob_held" => {
            async {
                Ok(json!({
                    "held": features::blob_held(&bot.state, &text(args, "hash")?)
                        .map_err(hook("blob_held"))?,
                }))
            }
            .await
        }

        // Rank 82: Space and channel management.
        "rename_space" => {
            async {
                to_json(
                    &bot.state
                        .scoped_rename_space(text(args, "spaceId")?, text(args, "name")?)
                        .await?,
                )
            }
            .await
        }
        "update_channel" => {
            async {
                to_json(
                    &bot.state
                        .scoped_update_channel(
                            text(args, "spaceId")?,
                            text(args, "channelId")?,
                            opt_text(args, "name"),
                            opt_text(args, "topic"),
                            None,
                        )
                        .await?,
                )
            }
            .await
        }
        "delete_channel" => {
            async {
                to_json(
                    &bot.state
                        .scoped_delete_channel(text(args, "spaceId")?, text(args, "channelId")?)
                        .await?,
                )
            }
            .await
        }
        "rename_category" => {
            async {
                to_json(
                    &bot.state
                        .scoped_rename_category(
                            text(args, "spaceId")?,
                            text(args, "categoryId")?,
                            text(args, "name")?,
                        )
                        .await?,
                )
            }
            .await
        }
        "archive_category" => {
            async {
                to_json(
                    &bot.state
                        .scoped_archive_category(text(args, "spaceId")?, text(args, "categoryId")?)
                        .await?,
                )
            }
            .await
        }

        // Rank 83: search.
        "search_messages" => {
            async {
                to_json(
                    &bot.state
                        .scoped_search_messages(
                            text(args, "spaceId")?,
                            text(args, "channelId")?,
                            text(args, "query")?,
                            None,
                            50,
                        )
                        .await?,
                )
            }
            .await
        }
        "search_members" => {
            async {
                to_json(
                    &bot.state
                        .scoped_search_space_members(
                            text(args, "spaceId")?,
                            text(args, "query")?,
                            None,
                            50,
                        )
                        .await?,
                )
            }
            .await
        }

        // Rank 84: Storage.
        "storage_snapshot" => async { to_json(&bot.state.storage_snapshot().await?) }.await,
        "storage_delete" => {
            async {
                let binding = input(
                    features::local_binding(&bot.state)
                        .await
                        .map_err(hook("local_binding"))?,
                )?;
                let request = input(json!({
                    "items": args.get("items").cloned().unwrap_or_else(|| json!([])),
                    "confirmLastCopy": flag(args, "confirmLastCopy"),
                }))?;
                let deleted = bot
                    .state
                    .storage_delete(binding, request)
                    .await
                    .map_err(|code| CmdError::new(code, "storage_delete"))?;
                to_json(&deleted)
            }
            .await
        }
        "storage_unshare" => {
            async {
                let request = input(json!({
                    "kind": text(args, "kind")?,
                    "key": text(args, "key")?,
                    "unshared": flag(args, "unshared"),
                }))?;
                bot.state
                    .storage_unshare(request)
                    .await
                    .map_err(|code| CmdError::new(code, "storage_unshare"))?;
                Ok(json!({}))
            }
            .await
        }
        "storage_prune" => {
            async {
                let binding = input(
                    features::local_binding(&bot.state)
                        .await
                        .map_err(hook("local_binding"))?,
                )?;
                let request = input(args.get("input").cloned().unwrap_or_else(|| json!({})))?;
                let pruned = bot
                    .state
                    .storage_prune(binding, request)
                    .await
                    .map_err(|code| CmdError::new(code, "storage_prune"))?;
                to_json(&pruned)
            }
            .await
        }
        "clear_content_cache" => {
            async {
                let binding = input(
                    features::local_binding(&bot.state)
                        .await
                        .map_err(hook("local_binding"))?,
                )?;
                let cleared = bot
                    .state
                    .clear_content_cache(binding)
                    .await
                    .map_err(|code| CmdError::new(code, "clear_content_cache"))?;
                to_json(&cleared)
            }
            .await
        }

        // Rank 85: small-group settings, approvals and invites.
        "group_settings" => {
            async {
                bot.state
                    .scoped_group_settings(
                        text(args, "groupId")?,
                        flag(args, "everyoneInvites"),
                        flag(args, "everyoneEdits"),
                        flag(args, "approval"),
                        flag(args, "fullHistory"),
                    )
                    .await?;
                Ok(json!({}))
            }
            .await
        }
        "group_invite" => {
            async {
                to_json(
                    &bot.state
                        .scoped_group_invite(text(args, "groupId")?, text(args, "accountId")?)
                        .await?,
                )
            }
            .await
        }
        "group_approvals" => {
            async {
                to_json(
                    &bot.state
                        .scoped_group_approvals(text(args, "groupId")?)
                        .await?,
                )
            }
            .await
        }
        "group_approve" => {
            async {
                to_json(
                    &bot.state
                        .scoped_approve_group_request(
                            text(args, "groupId")?,
                            text(args, "operationId")?,
                            text(args, "kind")?,
                        )
                        .await?,
                )
            }
            .await
        }
        "group_deny" => {
            async {
                to_json(
                    &bot.state
                        .scoped_deny_group_request(
                            text(args, "groupId")?,
                            text(args, "operationId")?,
                        )
                        .await?,
                )
            }
            .await
        }

        // Rank 86: forwarding.
        "forward_dm_text" => {
            async {
                let sent = to_json(
                    &bot.state
                        .send_direct_message_labelled(
                            text(args, "peer")?,
                            text(args, "text")?,
                            None,
                            None,
                            true,
                        )
                        .await?,
                )?;
                Ok(json!({"deliveryId": sent["deliveryId"]}))
            }
            .await
        }
        "forward_space_text" => {
            async {
                to_json(
                    &bot.state
                        .scoped_forward_text(
                            text(args, "spaceId")?,
                            text(args, "channelId")?,
                            text(args, "text")?,
                        )
                        .await?,
                )
            }
            .await
        }
        "forward_attachment" => forward_attachment(bot, args).await,

        // Rank 81: My Yapps.
        "my_yapps_save" => {
            async {
                features::my_yapps_save_instance(&bot.state, &text(args, "instance")?)
                    .await
                    .map_err(hook("my_yapps_save"))
            }
            .await
        }
        "my_yapps_list" => features::my_yapps_list(&bot.state).map_err(hook("my_yapps_list")),
        // The Send action of a kept Yapp: its bundle from My Yapps into a DM.
        "my_yapps_send_dm" => {
            async {
                let bundle = features::my_yapps_bundle(&bot.state, &text(args, "id")?)
                    .map_err(hook("my_yapps_bundle"))?;
                swarm_hooks::coverage::webxdc_send_dm_app(&bot.state, &text(args, "peer")?, bundle)
                    .await
                    .map_err(hook("webxdc_send_dm_app"))
            }
            .await
        }

        // Rank 87: sticker packs from a link, a file and the catalog.
        "sticker_catalog_fetch" => features::sticker_catalog_fetch(&bot.state)
            .await
            .map_err(hook("sticker_catalog_fetch")),
        "sticker_catalog_install" => {
            async {
                features::sticker_catalog_install(&bot.state, &text(args, "packId")?)
                    .await
                    .map_err(hook("sticker_catalog_install"))
            }
            .await
        }
        "sticker_pack_link_import" => {
            async {
                features::sticker_pack_link_import(&bot.state, &text(args, "link")?)
                    .await
                    .map_err(hook("sticker_pack_link_import"))
            }
            .await
        }
        "sticker_pack_file_import" => {
            async {
                let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(1);
                let one = super::expressions::seeded_png(seed)?;
                let two = super::expressions::seeded_png(seed.rotate_left(17) ^ 0x5a5a)?;
                features::sticker_pack_file_import(&bot.state, seed, one, two)
                    .await
                    .map_err(hook("sticker_pack_file_import"))
            }
            .await
        }
        // Whether this device's sticker folder holds `stickerId` (any holder: a pack, a personal
        // save or a received message), as a picker tile reads it.
        "sticker_held" => {
            async {
                let held = bot
                    .state
                    .expressions_sticker_bytes(&text(args, "stickerId")?)
                    .map(|bytes| bytes.len());
                Ok(match held {
                    Ok(bytes) => json!({"held": true, "bytes": bytes}),
                    Err(error) => json!({
                        "held": false,
                        "error": CmdError::from(error).code,
                    }),
                })
            }
            .await
        }
        // Delete for everyone on an own DM the probe names by its delivery (a sticker DM has
        // no text to find it by).
        "delete_dm_delivery" => {
            async {
                let deleted = to_json(
                    &bot.state
                        .delete_direct_message(text(args, "peer")?, text(args, "deliveryId")?)
                        .await?,
                )?;
                Ok(json!({"deliveryId": deleted["deliveryId"]}))
            }
            .await
        }
        // "Save sticker" on a received DM sticker: its bytes stored as a personal sticker.
        "sticker_save_received" => {
            async {
                let bytes = bot
                    .state
                    .dm_sticker_bytes(text(args, "peer")?, text(args, "deliveryId")?)
                    .await?;
                let state = Arc::clone(&bot.state);
                let stored =
                    tokio::task::spawn_blocking(move || state.expressions_store_sticker(&bytes))
                        .await
                        .map_err(|error| CmdError::new("sticker_save", error.to_string()))??;
                to_json(&stored)
            }
            .await
        }

        // Rank 92: a real Yapp bundle (an official one) posted into a channel or a group.
        "webxdc_send_channel_bundle" => {
            async {
                let bundle: Vec<u8> = input(args.get("bundle").cloned().unwrap_or(Value::Null))?;
                Ok(swarm_hooks::webxdc_send_channel_app(
                    &bot.state,
                    &text(args, "spaceId")?,
                    &text(args, "channelId")?,
                    bundle,
                )
                .await?)
            }
            .await
        }
        // Rank 89: many channel creations in one call, and how many channels a device shows.
        "create_channels" => {
            async {
                let space = text(args, "spaceId")?;
                let prefix = text(args, "prefix")?;
                let count = args.get("count").and_then(Value::as_u64).unwrap_or(1);
                let mut created = 0_u64;
                let mut refused = serde_json::Map::new();
                for index in 0..count {
                    match bot
                        .state
                        .scoped_create_channel(
                            space.clone(),
                            format!("{prefix}-{index}"),
                            swarm_hooks::ScopedChannelAccessChoice::Open,
                            None,
                        )
                        .await
                    {
                        Ok(_) => created += 1,
                        Err(error) => {
                            let code = CmdError::from(error).code;
                            let entry = refused.entry(code).or_insert(json!(0));
                            *entry = json!(entry.as_u64().unwrap_or(0) + 1);
                        }
                    }
                }
                Ok(json!({"created": created, "refused": refused}))
            }
            .await
        }
        "channel_names" => {
            async {
                let listed = to_json(
                    &bot.state
                        .scoped_space_channels(text(args, "spaceId")?)
                        .await?,
                )?;
                let prefix = opt_text(args, "prefix").unwrap_or_default();
                let count = listed["channels"].as_array().map_or(0, |channels| {
                    channels
                        .iter()
                        .filter(|channel| {
                            channel["name"]
                                .as_str()
                                .is_some_and(|name| name.starts_with(&prefix))
                        })
                        .count()
                });
                Ok(json!({"count": count}))
            }
            .await
        }
        _ => return None,
    })
}

fn path_ledger() -> Value {
    let entries = hub_net::swarm_hooks::path_ledger();
    let mut classes = serde_json::Map::new();
    let connections: Vec<Value> = entries
        .iter()
        .map(|entry| {
            for (class, bytes, _) in &entry.paths {
                let held = classes
                    .entry(class.clone())
                    .or_insert_with(|| json!({"connections": 0, "bytes": 0}));
                held["connections"] = json!(held["connections"].as_u64().unwrap_or(0) + 1);
                held["bytes"] = json!(held["bytes"].as_u64().unwrap_or(0) + bytes);
            }
            json!({
                "remote": entry.remote,
                "handshake": entry.handshake,
                "live": entry.live,
                "paths": entry.paths.iter().map(|(class, bytes, selected)| {
                    json!({"class": class, "bytes": bytes, "selected": selected})
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "mode": hub_net::swarm_hooks::path_mode().name(),
        "classes": classes,
        "connections": connections,
    })
}

/// Forward (the message menu's Forward with a file): the source attachment copied into the
/// target chat's selection (`stage_forwarded_attachment`), then sent labelled forwarded.
async fn forward_attachment(bot: &Bot, args: &Value) -> CmdResult {
    let source = input(args.get("source").cloned().unwrap_or(Value::Null))?;
    let target = args.get("target").cloned().unwrap_or(Value::Null);
    let caption = opt_text(args, "text");
    let staged = to_json(
        &bot.state
            .stage_forwarded_attachment(source, input(target.clone())?, None)
            .await?,
    )?;
    let selection = super::commands::selection_ref(&staged);
    if target["kind"] == "dm" {
        let peer = text(&target, "peerAccountId")?;
        let selection: DmAttachmentSelectionRef = input(selection)?;
        let sent = to_json(
            &bot.state
                .dm_send_attachments_labelled(peer, caption, None, selection, true, Vec::new())
                .await?,
        )?;
        Ok(json!({"deliveryId": sent["deliveryId"]}))
    } else {
        let selection: ScopedAttachmentSelectionRef = input(selection)?;
        to_json(
            &bot.state
                .scoped_forward_attachments(
                    text(&target, "spaceId")?,
                    text(&target, "channelId")?,
                    caption,
                    selection,
                )
                .await?,
        )
    }
}

/// A 256x256 JPEG of one grey `shade`: a Space avatar a probe can tell apart by its shade.
fn avatar_jpeg(shade: u8) -> Result<Vec<u8>, CmdError> {
    let pixels: Vec<u8> = (0..256 * 256)
        .flat_map(|index: u32| {
            let ripple = u8::try_from(index % 7).unwrap_or(0);
            [shade, shade.wrapping_add(ripple), shade]
        })
        .collect();
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, 80)
        .write_image(&pixels, 256, 256, ExtendedColorType::Rgb8)
        .map_err(|error| CmdError::new("encode", error.to_string()))?;
    Ok(encoded)
}
