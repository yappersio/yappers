//! Coverage 80, `space-avatar` (2026-12-04): a Space's avatar over the real network, and the
//! release of the blobs it no longer shows. A owns the Space, B is a member.
//!
//! - **Set at create.** A creates the Space and sets an avatar before anyone joins; B, once
//!   in, lists it, fetches it from A and reads a 256x256 image.
//! - **Replaced.** A sets another; B lists and fetches the new one, and lets go of its fetched
//!   copy of the old blob at once.
//! - **Cleared.** A clears it; B lists none and lets go of the second blob.
//! - **Released on the uploader.** A keeps each of its own uploads until the record that
//!   replaced or cleared it is settled (the loss window, `ALLOWED_CLOCK_SKEW_MS`), then lets go
//!   of both (hub-app `space_avatar_tests::replaced_and_cleared_avatars_are_released`).

use super::{call, pair, poll, spaces};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

/// The loss window, its release pass and slack for a slow machine.
const UPLOADER_RELEASE: Duration = Duration::from_secs(11 * 60);

fn avatar_of(list: &Value, space: &Value) -> Option<Value> {
    list["spaces"]
        .as_array()?
        .iter()
        .find(|row| row["spaceId"] == *space)
        .map(|row| row["avatar"].clone())
}

async fn blob(exec: &Exec, device: &str, space: &Value) -> Result<String, String> {
    let held = call(exec, device, "space_avatar_blob", json!({"spaceId": space})).await?;
    if held["held"] != true {
        return Err(format!(
            "{device} does not hold the avatar it shows: {held}"
        ));
    }
    held["blob"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{device} shows no avatar blob: {held}"))
}

async fn held(exec: &Exec, device: &str, hash: &str) -> Result<bool, String> {
    let held = call(exec, device, "blob_held", json!({"hash": hash})).await?;
    Ok(held["held"] == true)
}

/// B lists the avatar `operation`, fetches it from A and reads a 256x256 image of it.
async fn member_sees(
    exec: &Exec,
    device: &str,
    space: &Value,
    operation: &Value,
) -> Result<(), String> {
    poll(exec, device, "spaces", json!({}), |v| {
        avatar_of(v, space).is_some_and(|avatar| avatar["operationId"] == *operation)
    })
    .await?;
    poll(
        exec,
        device,
        "space_avatar_fetch",
        json!({"spaceId": space}),
        |v| v["fetched"] == true,
    )
    .await?;
    let image = call(
        exec,
        device,
        "space_avatar_image",
        json!({"spaceId": space}),
    )
    .await?;
    if image["image"]["pixelWidth"] != 256 || image["image"]["pixelHeight"] != 256 {
        return Err(format!("{device} read no 256x256 avatar: {image}"));
    }
    Ok(())
}

async fn released(exec: &Exec, device: &str, hash: &str, within: Duration) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if !held(exec, device, hash).await? {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{device} still holds the replaced avatar blob {hash}"
            ));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let (owner, member) = (&a.devices[0], &b.devices[0]);
    let created = call(exec, owner, "create_space", json!({"name": "avatar"})).await?;
    let space = created["spaceId"].clone();
    let first = call(
        exec,
        owner,
        "space_avatar_set",
        json!({"spaceId": space, "shade": 40}),
    )
    .await?;
    let invite = call(
        exec,
        owner,
        "invite_link",
        json!({"spaceId": space, "targetAccountId": bid}),
    )
    .await?;
    call(
        exec,
        member,
        "redeem_invite",
        json!({"linkText": invite["linkText"], "spaceId": space, "joinHistory": "all"}),
    )
    .await?;
    spaces::joined_membership(exec, &a, &b, &bid, &space).await?;
    member_sees(exec, member, &space, &first["operationId"]).await?;
    let first_blob = blob(exec, member, &space).await?;
    if blob(exec, owner, &space).await? != first_blob {
        return Err("A and B name different blobs for one avatar".into());
    }

    // Replaced: B lets go of its fetched copy at once.
    let second = call(
        exec,
        owner,
        "space_avatar_set",
        json!({"spaceId": space, "shade": 170}),
    )
    .await?;
    member_sees(exec, member, &space, &second["operationId"]).await?;
    let second_blob = blob(exec, member, &space).await?;
    if second_blob == first_blob {
        return Err("the replacement avatar names the old blob".into());
    }
    released(exec, member, &first_blob, Duration::from_secs(60)).await?;

    // Cleared.
    call(exec, owner, "space_avatar_clear", json!({"spaceId": space})).await?;
    poll(exec, member, "spaces", json!({}), |v| {
        avatar_of(v, &space).is_some_and(|avatar| avatar.is_null())
    })
    .await?;
    let image = call(
        exec,
        member,
        "space_avatar_image",
        json!({"spaceId": space}),
    )
    .await?;
    if !image["image"].is_null() {
        return Err(format!("B still reads a cleared avatar: {image}"));
    }
    released(exec, member, &second_blob, Duration::from_secs(60)).await?;

    // The uploader lets go of both once the replacement and the clear settled.
    released(exec, owner, &first_blob, UPLOADER_RELEASE).await?;
    released(exec, owner, &second_blob, UPLOADER_RELEASE).await?;
    exec.log
        .write(&json!({"event":"coverage_80","spaceId":space}));
    Ok(())
}
