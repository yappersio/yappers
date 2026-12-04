//! Coverage 82, `space-admin` (2026-12-04): managing a Space's name, channels and categories,
//! which no other rank drives. A owns the Space, B is a member without permissions.
//!
//! - **Refused.** B may not rename the Space.
//! - **Space renamed.** B lists the new name.
//! - **Channel updated.** A renames a channel and gives it a topic; B lists both.
//! - **Channel deleted.** B no longer lists it.
//! - **Category renamed and archived.** A makes a category, moves a channel into it, renames
//!   it (B lists the new name) and archives it: B lists the category no more, and the channel
//!   stays listed.

use super::{call, pair, poll, refused, spaces};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

fn channel<'a>(list: &'a Value, id: &Value) -> Option<&'a Value> {
    list["channels"]
        .as_array()?
        .iter()
        .find(|row| row["channelId"] == *id)
}

fn category<'a>(list: &'a Value, id: &Value) -> Option<&'a Value> {
    list["categories"]
        .as_array()?
        .iter()
        .find(|row| row["categoryId"] == *id)
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let (owner, member) = (&a.devices[0], &b.devices[0]);
    let (space, _) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let channels = json!({"spaceId": space});

    let refusal = refused(
        call(
            exec,
            member,
            "rename_space",
            json!({"spaceId": space, "name": "taken over"}),
        )
        .await,
    )?;
    exec.log
        .write(&json!({"event":"coverage_82_member_rename","refused":refusal}));

    call(
        exec,
        owner,
        "rename_space",
        json!({"spaceId": space, "name": "renamed coverage"}),
    )
    .await?;
    poll(exec, member, "spaces", json!({}), |v| {
        v["spaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["spaceId"] == space && row["name"] == "renamed coverage")
        })
    })
    .await?;

    let made = call(
        exec,
        owner,
        "create_channel",
        json!({"spaceId": space, "name": "before"}),
    )
    .await?;
    let id = made["channelId"].clone();
    call(
        exec,
        owner,
        "update_channel",
        json!({"spaceId": space, "channelId": id, "name": "after", "topic": "a topic"}),
    )
    .await?;
    poll(exec, member, "space_channels", channels.clone(), |v| {
        channel(v, &id).is_some_and(|row| row["name"] == "after" && row["topic"] == "a topic")
    })
    .await?;
    call(
        exec,
        owner,
        "delete_channel",
        json!({"spaceId": space, "channelId": id}),
    )
    .await?;
    poll(exec, member, "space_channels", channels.clone(), |v| {
        v["channels"].is_array() && channel(v, &id).is_none()
    })
    .await?;

    let made = call(
        exec,
        owner,
        "create_category",
        json!({"spaceId": space, "name": "group one"}),
    )
    .await?;
    let category_id = made["categoryId"].clone();
    let moved = call(
        exec,
        owner,
        "create_channel",
        json!({"spaceId": space, "name": "inside"}),
    )
    .await?;
    let moved = moved["channelId"].clone();
    call(
        exec,
        owner,
        "move_channel",
        json!({"spaceId": space, "channelId": moved, "categoryId": category_id}),
    )
    .await?;
    call(
        exec,
        owner,
        "rename_category",
        json!({"spaceId": space, "categoryId": category_id, "name": "group two"}),
    )
    .await?;
    poll(exec, member, "space_channels", channels.clone(), |v| {
        category(v, &category_id).is_some_and(|row| row["name"] == "group two")
            && channel(v, &moved).is_some_and(|row| row["categoryId"] == category_id)
    })
    .await?;
    call(
        exec,
        owner,
        "archive_category",
        json!({"spaceId": space, "categoryId": category_id}),
    )
    .await?;
    let after = poll(exec, member, "space_channels", channels.clone(), |v| {
        v["categories"].is_array() && category(v, &category_id).is_none()
    })
    .await?;
    if channel(&after, &moved).is_none() {
        return Err(format!(
            "archiving the category took its channel with it on B: {after}"
        ));
    }
    let own = call(exec, owner, "space_channels", channels).await?;
    if category(&own, &category_id).is_some() || channel(&own, &moved).is_none() {
        return Err(format!("A and B disagree after the archive: {own}"));
    }
    exec.log
        .write(&json!({"event":"coverage_82","spaceId":space}));
    Ok(())
}
