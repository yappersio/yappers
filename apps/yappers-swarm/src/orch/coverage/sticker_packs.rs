//! Coverage 62 (`--coverage sticker-packs`): a public sticker pack copied across real clients.
//! The owner O has one device; the member M has two.
//!
//! 1. O imports two stickers and publishes them as a public pack.
//! 2. O sends one of them to M in a DM from that pack; M's device shows the sticker with the
//!    pack reference (author O, the pack id, the manifest hash).
//! 3. M previews the pack from the reference alone: its title and two stickers.
//! 4. M copies the pack: the manifest and the sticker M did not hold come from O's device over
//!    `/hub/sticker-pack/1`, verified by hash and O's device key.
//! 5. M's sibling copies it too, now able to fetch from either O or M's first device.
//! 6. O unpublishes the pack; a later DM from it carries no reference.
use super::{call, pair};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

pub(super) async fn sticker_packs(exec: &Exec) -> Result<(), String> {
    let (owner, member, oid, mid) = pair(exec)?;
    if member.devices.len() < 2 {
        return Err("the sticker pack probe needs a two-device member".into());
    }
    let o = &owner.devices[0];
    let m = &member.devices[0];
    let sibling = &member.devices[1];
    let seed = exec.config.seed;

    // 1. Two stickers, published as one public pack.
    let first = call(exec, o, "sticker_import", json!({"seed": seed ^ 0x51})).await?;
    let second = call(exec, o, "sticker_import", json!({"seed": seed ^ 0x52})).await?;
    let pack_id = format!("{:032x}", u128::from(seed) | 0x5_1c4e);
    let stickers = json!([
        {"stickerId": first["stickerId"], "title": "one", "keywords": "🙂"},
        {"stickerId": second["stickerId"], "title": "two", "keywords": "🎉"},
    ]);
    let published = call(
        exec,
        o,
        "sticker_pack_publish",
        json!({"packId": pack_id, "title": "Coverage pack", "stickers": stickers}),
    )
    .await?;
    let manifest = published["manifestHash"].clone();

    // 2. A DM from the pack carries its reference.
    let input =
        json!({"peer": mid, "stickerId": first["stickerId"], "title": "one", "packId": pack_id});
    call(exec, o, "dm_send_sticker", input).await?;
    let received = super::expressions::wait_dm_sticker(exec, m, &oid, &first["stickerId"]).await?;
    let pack = received["sticker"]["pack"].clone();
    if pack["author"] != json!(oid)
        || pack["packId"] != json!(pack_id)
        || pack["manifest"] != manifest
    {
        return Err(format!("the sticker carried {pack} for pack {pack_id}"));
    }
    let source = json!({
        "author": oid, "packId": pack_id, "manifest": manifest, "sender": oid, "spaceId": Value::Null,
    });

    // 3. The manifest alone: title and size.
    let preview = call(exec, m, "sticker_pack_preview", json!({"source": source})).await?;
    if preview["title"] != "Coverage pack" || preview["stickerCount"] != 2 {
        return Err(format!("the pack previewed as {preview}"));
    }

    // 4 and 5. Copies on both of M's devices.
    for device in [m, sibling] {
        let input = json!({"source": source, "copyId": format!("copy-{device}")});
        let copied = call(exec, device, "sticker_pack_copy", input).await?;
        let count = copied["stickers"].as_array().map_or(0, Vec::len);
        if copied["title"] != "Coverage pack" || count != 2 || copied["manifestHash"] != manifest {
            return Err(format!("{device} copied {copied}"));
        }
    }

    // 6. Unpublished: no reference on a later send.
    call(
        exec,
        o,
        "sticker_pack_unpublish",
        json!({"packId": pack_id}),
    )
    .await?;
    let input =
        json!({"peer": mid, "stickerId": second["stickerId"], "title": "two", "packId": pack_id});
    call(exec, o, "dm_send_sticker", input).await?;
    let later = super::expressions::wait_dm_sticker(exec, m, &oid, &second["stickerId"]).await?;
    if !later["sticker"]["pack"].is_null() {
        return Err(format!(
            "a sticker from an unpublished pack carried {}",
            later["sticker"]["pack"]
        ));
    }
    Ok(())
}
