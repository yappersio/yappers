//! Coverage 87, `sticker-sources` (2026-12-04): stickers beyond ranks 46 and 62. A sends, B
//! keeps.
//!
//! - **Received stickers and their files.** A sends B three stickers in their DM: one plain,
//!   one from A's published pack and one B saves. B installs (copies) A's pack and saves the
//!   third. A then deletes all three messages for everyone: B's file of the plain one is
//!   deleted with its message, while the pack's sticker and the saved one stay.
//! - **Pack file.** B imports a generated `.pack` zip: both stickers are stored and held.
//! - **Catalog.** B fetches the signed sticker catalog and installs its first pack: every
//!   sticker is stored and held.
//! - **Link.** B imports a pack by its `pack.json` link (`HUB_SWARM_STICKER_PACK_LINK`, else
//!   the catalog pack's published `pack.json` on yappers.io): every sticker is stored and held.

use super::{SKIPPED, call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

async fn held(exec: &Exec, device: &str, sticker: &Value) -> Result<bool, String> {
    let answer = call(exec, device, "sticker_held", json!({"stickerId": sticker})).await?;
    Ok(answer["held"] == true)
}

/// Every sticker `imported` lists is held on `device`; answers how many.
async fn all_held(
    exec: &Exec,
    device: &str,
    imported: &Value,
    what: &str,
) -> Result<usize, String> {
    let stickers = imported["stickers"].as_array().cloned().unwrap_or_default();
    if stickers.is_empty() {
        return Err(format!("{what} stored no sticker: {imported}"));
    }
    for sticker in &stickers {
        if !held(exec, device, &sticker["stickerId"]).await? {
            return Err(format!("{what}: {device} does not hold {sticker}"));
        }
    }
    Ok(stickers.len())
}

/// The delivery of `device`'s DM with `peer` that carries `sticker`, in `direction`.
async fn delivery(
    exec: &Exec,
    device: &str,
    peer: &str,
    sticker: &Value,
    direction: &str,
) -> Result<Value, String> {
    let shown = poll(exec, device, "dm_expressions", json!({"peer": peer}), |v| {
        find(v, sticker, direction).is_some()
    })
    .await?;
    find(&shown, sticker, direction).ok_or_else(|| "the sticker DM went away".into())
}

fn find(items: &Value, sticker: &Value, direction: &str) -> Option<Value> {
    items["items"].as_array()?.iter().find_map(|item| {
        (item["sticker"]["stickerId"] == *sticker && item["direction"] == direction)
            .then(|| item["id"].clone())
    })
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let (sender, device) = (&a.devices[0], &b.devices[0]);
    let seed = exec.config.seed;

    // Three received stickers.
    let mut ids = Vec::new();
    for salt in [0x871_u64, 0x872, 0x873] {
        let imported = call(exec, sender, "sticker_import", json!({"seed": seed ^ salt})).await?;
        ids.push(imported["stickerId"].clone());
    }
    let [plain, packed, saved] = [ids[0].clone(), ids[1].clone(), ids[2].clone()];
    let pack_id = format!("{:032x}", u128::from(seed) | 0x87_0000);
    let published = call(
        exec,
        sender,
        "sticker_pack_publish",
        json!({"packId": pack_id, "title": "Kept pack",
            "stickers": [{"stickerId": packed, "title": "kept", "keywords": "🙂"}]}),
    )
    .await?;
    for (sticker, title, pack) in [
        (&plain, "plain", None),
        (&packed, "kept", Some(pack_id.clone())),
        (&saved, "saved", None),
    ] {
        let mut input = json!({"peer": bid, "stickerId": sticker, "title": title});
        if let Some(pack) = pack {
            input["packId"] = json!(pack);
        }
        call(exec, sender, "dm_send_sticker", input).await?;
    }
    let mut received = Vec::new();
    for sticker in [&plain, &packed, &saved] {
        let id = delivery(exec, device, &aid, sticker, "incoming").await?;
        call(
            exec,
            device,
            "dm_sticker_bytes",
            json!({"peer": aid, "deliveryId": id}),
        )
        .await?;
        if !held(exec, device, sticker).await? {
            return Err(format!("B shows {sticker} without holding its file"));
        }
        received.push(id);
    }
    let source = json!({
        "author": aid, "packId": pack_id, "manifest": published["manifestHash"],
        "sender": aid, "spaceId": Value::Null,
    });
    call(
        exec,
        device,
        "sticker_pack_copy",
        json!({"source": source, "copyId": "coverage-87"}),
    )
    .await?;
    call(
        exec,
        device,
        "sticker_save_received",
        json!({"peer": aid, "deliveryId": received[2]}),
    )
    .await?;

    // A deletes the three messages for everyone.
    for sticker in [&plain, &packed, &saved] {
        let id = delivery(exec, sender, &bid, sticker, "outgoing").await?;
        call(
            exec,
            sender,
            "delete_dm_delivery",
            json!({"peer": bid, "deliveryId": id}),
        )
        .await?;
    }
    poll(exec, device, "dm_expressions", json!({"peer": aid}), |v| {
        [&plain, &packed, &saved]
            .iter()
            .all(|sticker| find(v, sticker, "incoming").is_none())
    })
    .await
    .map_err(|error| format!("B still shows a deleted sticker DM: {error}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while held(exec, device, &plain).await? {
        if tokio::time::Instant::now() >= deadline {
            return Err("B kept the file of a sticker whose only message was deleted".into());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    for (sticker, why) in [(&packed, "in an installed pack"), (&saved, "saved")] {
        if !held(exec, device, sticker).await? {
            return Err(format!(
                "B lost the file of a sticker {why} with its message"
            ));
        }
    }

    // A pack file.
    let from_file = call(
        exec,
        device,
        "sticker_pack_file_import",
        json!({"seed": seed ^ 0x87f}),
    )
    .await?;
    if all_held(exec, device, &from_file, "the pack file").await? != 2 {
        return Err(format!("the pack file stored {from_file}"));
    }

    // The catalog (a GUI module: the headless bot build has none, and says so) and a link.
    let catalog = match call(exec, device, "sticker_catalog_fetch", json!({})).await {
        Err(code) if code == "unavailable_headless" => None,
        other => Some(other?),
    };
    let Some(catalog) = catalog else {
        if let Ok(link) = std::env::var("HUB_SWARM_STICKER_PACK_LINK")
            && !link.is_empty()
        {
            let linked = call(
                exec,
                device,
                "sticker_pack_link_import",
                json!({"link": link}),
            )
            .await
            .map_err(|error| format!("the pack link {link} did not import: {error}"))?;
            all_held(exec, device, &linked, "the linked pack").await?;
        }
        return Err(format!(
            "{SKIPPED}the sticker catalog lives in a GUI module; this headless bot build has none \
             (received stickers and the pack file passed)"
        ));
    };
    let first = catalog["packs"][0].clone();
    let pack = first["id"]
        .as_str()
        .ok_or_else(|| format!("the sticker catalog lists no pack: {catalog}"))?
        .to_owned();
    let installed = call(
        exec,
        device,
        "sticker_catalog_install",
        json!({"packId": pack}),
    )
    .await?;
    let count = all_held(exec, device, &installed, "the catalog pack").await?;
    if first["stickerCount"].as_u64() != Some(count as u64) {
        return Err(format!(
            "the catalog pack {first} installed {count} stickers"
        ));
    }

    // A link.
    let link = std::env::var("HUB_SWARM_STICKER_PACK_LINK")
        .ok()
        .filter(|link| !link.is_empty())
        .unwrap_or_else(|| {
            format!(
                "https://yappers.io/stickers/packs/{pack}/{}/pack.json",
                first["version"].as_str().unwrap_or_default()
            )
        });
    let linked = call(
        exec,
        device,
        "sticker_pack_link_import",
        json!({"link": link}),
    )
    .await
    .map_err(|error| format!("the pack link {link} did not import: {error}"))?;
    all_held(exec, device, &linked, "the linked pack").await?;
    exec.log.write(&json!({
        "event":"coverage_87",
        "catalogPack":pack,
        "link":link,
    }));
    Ok(())
}
