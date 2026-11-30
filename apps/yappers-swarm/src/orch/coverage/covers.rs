//! Coverage 70, `covers` (2026-11-29): a channel's cover and the Space's
//! banner over the real network. A (the Space owner) and B (a member).
//!
//! - **Refused.** B, without `edit_info`, is refused setting the banner.
//! - **Set.** A sets the banner and the default channel's cover.
//! - **Seen.** B lists both, unavailable, fetches each from A (the only
//!   holder) and reads a 1600x400 image back.
//! - **Focal.** A moves the cover's focal point only; B sees the new point
//!   under the same image, which it already holds.
//! - **Removed.** A clears both; B lists neither.

use super::{call, pair, poll, spaces};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _aid, bid) = pair(exec)?;
    let (space, channel) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let (a_dev, b_dev) = (&a.devices[0], &b.devices[0]);

    match call(
        exec,
        b_dev,
        "cover_set",
        json!({"spaceId":space,"shade":10,"focalX":50,"focalY":50}),
    )
    .await
    {
        Err(code) if code != "unknown_command" => {}
        other => return Err(format!("a member's banner was not refused: {other:?}")),
    }

    let banner = call(
        exec,
        a_dev,
        "cover_set",
        json!({"spaceId":space,"shade":40,"focalX":20,"focalY":30}),
    )
    .await?;
    let cover = call(
        exec,
        a_dev,
        "cover_set",
        json!({"spaceId":space,"channelId":channel,"shade":200,"focalX":70,"focalY":10}),
    )
    .await?;

    let banner_op = banner["operationId"].clone();
    let spaces_args = json!({});
    poll(exec, b_dev, "spaces", spaces_args.clone(), |v| {
        space_entry(v, &space).is_some_and(|s| s["banner"]["operationId"] == banner_op)
    })
    .await?;
    let cover_op = cover["operationId"].clone();
    let channels_args = json!({"spaceId":space});
    poll(exec, b_dev, "space_channels", channels_args.clone(), |v| {
        channel_entry(v, &channel).is_some_and(|c| c["cover"]["operationId"] == cover_op)
    })
    .await?;

    for target in [
        json!({"spaceId":space}),
        json!({"spaceId":space,"channelId":channel}),
    ] {
        poll(exec, b_dev, "cover_fetch", target.clone(), |v| {
            v["fetched"] == true
        })
        .await?;
        let image = call(exec, b_dev, "cover_image", target.clone()).await?;
        if image["image"]["pixelWidth"] != 1600 || image["image"]["pixelHeight"] != 400 {
            return Err(format!("B read no 1600x400 cover for {target}: {image}"));
        }
    }

    // Focal point only: the same image, a new point.
    let moved = call(
        exec,
        a_dev,
        "cover_set",
        json!({"spaceId":space,"channelId":channel,"focalX":90,"focalY":80}),
    )
    .await?;
    let moved_op = moved["operationId"].clone();
    poll(exec, b_dev, "space_channels", channels_args.clone(), |v| {
        channel_entry(v, &channel).is_some_and(|c| {
            c["cover"]["operationId"] == moved_op
                && c["cover"]["focalX"] == 90
                && c["cover"]["available"] == true
        })
    })
    .await?;

    call(exec, a_dev, "cover_clear", json!({"spaceId":space})).await?;
    call(
        exec,
        a_dev,
        "cover_clear",
        json!({"spaceId":space,"channelId":channel}),
    )
    .await?;
    poll(exec, b_dev, "spaces", spaces_args, |v| {
        space_entry(v, &space).is_some_and(|s| s.get("banner").is_none())
    })
    .await?;
    poll(exec, b_dev, "space_channels", channels_args, |v| {
        channel_entry(v, &channel).is_some_and(|c| c.get("cover").is_none())
    })
    .await?;
    exec.log
        .write(&json!({"event":"coverage_covers","spaceId":space,"channelId":channel}));
    Ok(())
}

fn space_entry<'a>(list: &'a Value, space: &Value) -> Option<&'a Value> {
    list["spaces"]
        .as_array()?
        .iter()
        .find(|s| s["spaceId"] == *space)
}

fn channel_entry<'a>(list: &'a Value, channel: &Value) -> Option<&'a Value> {
    list["channels"]
        .as_array()?
        .iter()
        .find(|c| c["channelId"] == *channel)
}
