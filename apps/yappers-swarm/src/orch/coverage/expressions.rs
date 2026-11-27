//! Coverage 46 (`--coverage expressions`): GIFs and stickers between real clients. The owner O
//! has one device; the member M has two, so each item is read on the sibling too.
//!
//! 1. DM: O sends a GIPHY GIF reference; both of M's devices show the GIF id and O shows it as
//!    outgoing. A reference that fails the GIPHY grammar is refused before anything is sent.
//! 2. DM: M imports a personal sticker and sends it; O shows the sticker and reads its bytes,
//!    which the app checks against the sticker id; M's sibling shows it as outgoing.
//! 3. Space: M sends a GIF and a personal sticker in a channel; O shows both and reads the
//!    sticker's bytes.
//! 4. Expressions channel: O adds a sticker to the Space pack, which enables the pack; both of
//!    M's devices list it. M sends the pack item; O shows it as that pack item and reads its
//!    bytes. M's own add is refused until O gives M `manage_expressions`; then M's add lands on
//!    O's list. O removes its item and M's devices drop it.
//! 5. GIPHY rating: O sets `pg`; M reads `pg`; M's own change is refused.
//!
//! Nothing here fetches from GIPHY: a GIF message is a reference, and rendering it (the
//! tap-to-load and privacy-mode prompt) is the webview's.
use super::spaces::space_pair;
use super::{call, pair, poll, refused};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

pub(super) async fn expressions(exec: &Exec) -> Result<(), String> {
    let (owner, member, oid, mid) = pair(exec)?;
    if member.devices.len() < 2 {
        return Err("the expressions probe needs a two-device member".into());
    }
    let o = &owner.devices[0];
    let m = &member.devices[0];
    let seed = exec.config.seed;

    // 1. A DM GIF reaches both of M's devices; a bad reference is refused.
    let dm_gif = gif(seed, "expressions-dm-gif");
    call(exec, o, "dm_send_gif", json!({"peer": mid, "gif": dm_gif})).await?;
    for device in &member.devices {
        wait_dm_item(exec, device, &oid, "gif", "id", &dm_gif["id"], "incoming").await?;
    }
    wait_dm_item(exec, o, &mid, "gif", "id", &dm_gif["id"], "outgoing").await?;
    let mut bad = gif(seed, "expressions-bad-gif");
    bad["animatedUrl"] = json!("https://example.com/media/x/giphy.gif");
    let code = refused(call(exec, o, "dm_send_gif", json!({"peer": mid, "gif": bad})).await)?;
    if code != "gif_invalid" {
        return Err(format!("a bad GIF reference was refused as {code}"));
    }

    // 2. A DM sticker, its bytes checked on the receiving device.
    let dm_sticker = call(exec, m, "sticker_import", json!({"seed": seed ^ 1})).await?;
    let sticker_id = dm_sticker["stickerId"].clone();
    let input = json!({"peer": oid, "stickerId": sticker_id, "title": "coverage dm"});
    call(exec, m, "dm_send_sticker", input).await?;
    let received = wait_dm_item(
        exec,
        o,
        &mid,
        "sticker",
        "stickerId",
        &sticker_id,
        "incoming",
    )
    .await?;
    let input = json!({"peer": mid, "deliveryId": received["id"]});
    expect_bytes(exec, o, "dm_sticker_bytes", input, &dm_sticker).await?;
    let sibling = &member.devices[1];
    wait_dm_item(
        exec,
        sibling,
        &oid,
        "sticker",
        "stickerId",
        &sticker_id,
        "outgoing",
    )
    .await?;

    // 3. A GIF and a personal sticker in a channel.
    let (space, channel) = space_pair(exec, &owner, &member, &mid).await?;
    let space_gif = gif(seed, "expressions-space-gif");
    let input = json!({"spaceId": space, "channelId": channel, "gif": space_gif});
    call(exec, m, "space_send_gif", input).await?;
    let place = json!({"spaceId": space, "channelId": channel});
    for device in [o, sibling] {
        wait_space_item(exec, device, &place, "gif", "id", &space_gif["id"]).await?;
    }
    let personal = call(exec, m, "sticker_import", json!({"seed": seed ^ 2})).await?;
    let input = json!({"spaceId": space, "channelId": channel, "sticker": {
        "kind": "personal", "stickerId": personal["stickerId"], "title": "coverage space"}});
    call(exec, m, "space_send_sticker", input).await?;
    let shown = wait_space_item(
        exec,
        o,
        &place,
        "sticker",
        "stickerId",
        &personal["stickerId"],
    )
    .await?;
    let input = json!({"spaceId": space, "channelId": channel, "createOperationId": shown["id"]});
    expect_bytes(exec, o, "space_sticker_bytes", input, &personal).await?;

    // 4. The Space pack in its expressions channel.
    pack(
        exec,
        &owner.devices[0],
        &member.devices,
        &space,
        &channel,
        &mid,
    )
    .await?;

    // 5. The Space's GIPHY rating.
    call(
        exec,
        o,
        "giphy_rating_set",
        json!({"spaceId": space, "rating": "pg"}),
    )
    .await?;
    for device in &member.devices {
        poll(
            exec,
            device,
            "giphy_rating",
            json!({"spaceId": space}),
            |v| v["rating"] == "pg",
        )
        .await?;
    }
    refused(
        call(
            exec,
            m,
            "giphy_rating_set",
            json!({"spaceId": space, "rating": "g"}),
        )
        .await,
    )
    .map_err(|e| format!("a plain member changed the GIPHY rating: {e}"))?;
    Ok(())
}

/// Step 4: the owner's pack item reaches the member, the member sends it, the member's own add
/// waits for `manage_expressions`, and a removal reaches the member's devices.
async fn pack(
    exec: &Exec,
    o: &str,
    member_devices: &[String],
    space: &Value,
    channel: &Value,
    mid: &str,
) -> Result<(), String> {
    let m = &member_devices[0];
    let seed = exec.config.seed;
    let owned = call(exec, o, "sticker_import", json!({"seed": seed ^ 3})).await?;
    let input =
        json!({"spaceId": space, "stickerId": owned["stickerId"], "title": "coverage pack"});
    call(exec, o, "expressions_add", input).await?;
    let mut pack_item = Value::Null;
    for device in member_devices {
        let listed = wait_pack(exec, device, space, &owned["stickerId"], true).await?;
        pack_item = listed["createOperationId"].clone();
    }
    let input = json!({"spaceId": space, "channelId": channel,
        "sticker": {"kind": "space", "packItem": pack_item}});
    call(exec, m, "space_send_sticker", input).await?;
    let place = json!({"spaceId": space, "channelId": channel});
    let shown = wait_space_item(exec, o, &place, "sticker", "packItem", &pack_item).await?;
    if shown["sticker"]["stickerId"] != owned["stickerId"] {
        return Err(format!(
            "the pack sticker arrived as another sticker: {shown}"
        ));
    }
    let input = json!({"spaceId": space, "channelId": channel, "createOperationId": shown["id"]});
    expect_bytes(exec, o, "space_sticker_bytes", input, &owned).await?;

    let added = call(exec, m, "sticker_import", json!({"seed": seed ^ 4})).await?;
    let input = json!({"spaceId": space, "stickerId": added["stickerId"], "title": "member add"});
    let code = refused(call(exec, m, "expressions_add", input.clone()).await)?;
    if code != "expressions_permission" {
        return Err(format!("a plain member's pack add was refused as {code}"));
    }
    let role = call(
        exec,
        o,
        "define_role",
        json!({"spaceId": space, "name": "stickers", "permissions": ["manage_expressions"]}),
    )
    .await?;
    let input_role = json!({"spaceId": space, "roleId": role["roleId"], "accountId": mid});
    call(exec, o, "assign_role", input_role).await?;
    poll(exec, m, "expressions_add", input, |_| true).await?;
    wait_pack(exec, o, space, &added["stickerId"], true).await?;

    let own_item = wait_pack(exec, o, space, &owned["stickerId"], true).await?;
    let input = json!({"spaceId": space, "packItem": own_item["createOperationId"]});
    call(exec, o, "expressions_remove", input).await?;
    for device in member_devices {
        wait_pack(exec, device, space, &owned["stickerId"], false).await?;
    }
    Ok(())
}

/// A valid GIPHY reference whose id follows `key`.
fn gif(seed: u64, key: &str) -> Value {
    let id = format!("cov{}", crate::nonce::item_nonce(seed, key));
    json!({
        "id": id,
        "title": format!("coverage {key}"),
        "animatedUrl": format!("https://media.giphy.com/media/{id}/giphy.gif"),
        "stillUrl": format!("https://media.giphy.com/media/{id}/giphy_s.gif"),
        "width": 200,
        "height": 150,
    })
}

/// Waits until `device`'s conversation with `peer` shows a `kind` (gif or sticker) whose
/// `field` is `value`, in `direction`; answers that item.
async fn wait_dm_item(
    exec: &Exec,
    device: &str,
    peer: &str,
    kind: &str,
    field: &str,
    value: &Value,
    direction: &str,
) -> Result<Value, String> {
    let shown = poll(exec, device, "dm_expressions", json!({"peer": peer}), |v| {
        find_item(v, kind, field, value).is_some_and(|item| item["direction"] == direction)
    })
    .await
    .map_err(|e| format!("{device} did not show the DM {kind}: {e}"))?;
    find_item(&shown, kind, field, value).ok_or_else(|| "the item went away".into())
}

/// Waits until `device` shows an incoming DM sticker `sticker_id` from `peer`; answers that item.
pub(super) async fn wait_dm_sticker(
    exec: &Exec,
    device: &str,
    peer: &str,
    sticker_id: &Value,
) -> Result<Value, String> {
    wait_dm_item(
        exec,
        device,
        peer,
        "sticker",
        "stickerId",
        sticker_id,
        "incoming",
    )
    .await
}

/// Waits until `device` shows a channel `kind` whose `field` is `value`; answers that item.
async fn wait_space_item(
    exec: &Exec,
    device: &str,
    place: &Value,
    kind: &str,
    field: &str,
    value: &Value,
) -> Result<Value, String> {
    let shown = poll(exec, device, "space_expressions", place.clone(), |v| {
        find_item(v, kind, field, value).is_some()
    })
    .await
    .map_err(|e| format!("{device} did not show the channel {kind}: {e}"))?;
    find_item(&shown, kind, field, value).ok_or_else(|| "the item went away".into())
}

fn find_item(listed: &Value, kind: &str, field: &str, value: &Value) -> Option<Value> {
    listed["items"]
        .as_array()?
        .iter()
        .find(|item| item[kind][field] == *value)
        .cloned()
}

/// Waits until `device`'s pack of `space` does (`present`) or does not list `sticker`; answers
/// the listed item when present.
async fn wait_pack(
    exec: &Exec,
    device: &str,
    space: &Value,
    sticker: &Value,
    present: bool,
) -> Result<Value, String> {
    let listed = poll(
        exec,
        device,
        "expressions_list",
        json!({"spaceId": space}),
        |v| {
            v["enabled"] == true
                && v["items"].as_array().is_some_and(|items| {
                    items.iter().any(|item| item["stickerId"] == *sticker) == present
                })
        },
    )
    .await
    .map_err(|e| format!("{device}'s pack did not converge (present={present}): {e}"))?;
    Ok(listed["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["stickerId"] == *sticker))
        .cloned()
        .unwrap_or(Value::Null))
}

/// Waits until `device` reads the sticker's verified bytes, as many as the import made.
async fn expect_bytes(
    exec: &Exec,
    device: &str,
    cmd: &str,
    input: Value,
    imported: &Value,
) -> Result<(), String> {
    let want = imported["encodedBytes"].clone();
    poll(exec, device, cmd, input, |v| v["bytes"] == want)
        .await
        .map(|_| ())
        .map_err(|e| format!("{device} did not read the sticker's verified bytes: {e}"))
}
