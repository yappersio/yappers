//! `--coverage app-mirror` (Yapps lane 2, rank 59): a Space mirror alone serves its Yapps.
//! The owner and a member write updates to a text-channel Yapp and to an app room while a
//! third account mirrors the Space. Both writers then go offline. A fresh account joins with a
//! 7-day history window and gets the app message, the room's pin and bundle message, and every
//! update of both from the mirror alone.
//!
//! A targeted invite is redeemed by dialing the device that issued it (the ticket carries its
//! endpoint hint; `session_runtime`'s "Invite redemption"), so the invite the joiner redeems
//! with only the mirror up is the mirror's own: its role holds `invite` beside `mirror_space`.

use super::{call, online, poll, spaces};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

/// `account` holds exactly `expected` in the text-channel app `target`, in any order.
async fn channel_holds(
    exec: &Exec,
    account: &PlanAccount,
    target: &Value,
    expected: &[&str],
) -> Result<(), String> {
    let mut wanted: Vec<&str> = expected.to_vec();
    wanted.sort_unstable();
    for device in &account.devices {
        poll(
            exec,
            device,
            "webxdc_channel_payloads",
            target.clone(),
            |v| {
                v["payloads"].as_array().is_some_and(|payloads| {
                    let mut held: Vec<&str> = payloads.iter().filter_map(Value::as_str).collect();
                    held.sort_unstable();
                    held.len() == payloads.len() && held == wanted
                })
            },
        )
        .await?;
    }
    Ok(())
}

/// `account` runs the app room `room` holding exactly `expected`, in any order.
async fn room_holds(
    exec: &Exec,
    account: &PlanAccount,
    room: &Value,
    expected: &[&str],
) -> Result<(), String> {
    let mut wanted: Vec<&str> = expected.to_vec();
    wanted.sort_unstable();
    for device in &account.devices {
        poll(exec, device, "webxdc_room_payloads", room.clone(), |v| {
            v["epoch"] == 1
                && v["payloads"].as_array().is_some_and(|payloads| {
                    let mut held: Vec<&str> = payloads.iter().filter_map(Value::as_str).collect();
                    held.sort_unstable();
                    held.len() == payloads.len() && held == wanted
                })
        })
        .await?;
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let ready = |index: usize| -> Result<(PlanAccount, String), String> {
        let account = exec
            .plan
            .accounts
            .get(index)
            .ok_or("app-mirror needs four accounts")?
            .clone();
        let id = exec
            .real_account(&account.id)
            .ok_or("app-mirror account not ready")?;
        Ok((account, id))
    };
    let (owner, _) = ready(0)?;
    let (writer, writer_id) = ready(1)?;
    let (mirror, mirror_id) = ready(2)?;
    let (joiner, joiner_id) = ready(3)?;
    let (space, channel) = spaces::space_pair(exec, &owner, &writer, &writer_id).await?;
    let invite = call(
        exec,
        &owner.devices[0],
        "invite_link",
        json!({"spaceId":space,"targetAccountId":mirror_id}),
    )
    .await?;
    call(
        exec,
        &mirror.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    spaces::joined_membership(exec, &owner, &mirror, &mirror_id, &space).await?;
    let role = call(
        exec,
        &owner.devices[0],
        "define_role",
        json!({"spaceId":space,"name":"Keepers","permissions":["mirror_space","invite"]}),
    )
    .await?;
    call(
        exec,
        &owner.devices[0],
        "assign_role",
        json!({"spaceId":space,"roleId":role["roleId"],"accountId":mirror_id}),
    )
    .await?;
    poll(
        exec,
        &mirror.devices[0],
        "mirror_set",
        json!({"spaceId":space,"enabled":true}),
        |value| {
            value["spaceIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&space))
        },
    )
    .await?;

    // A text-channel Yapp and an app room, both written by the owner and the member.
    let sent = call(
        exec,
        &owner.devices[0],
        "webxdc_send_channel_app",
        json!({"spaceId":space,"channelId":channel}),
    )
    .await?;
    let target = json!({"spaceId":space,"channelId":channel,"operationId":sent["operationId"]});
    let made = call(
        exec,
        &owner.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"mirror app room"}),
    )
    .await?;
    let room = json!({"spaceId":space,"channelId":made["channelId"]});
    let mut pin = room.clone();
    pin["version"] = json!("1");
    pin["reset"] = json!("false");
    call(exec, &owner.devices[0], "webxdc_set_room_app", pin).await?;
    let mut expected_channel: Vec<String> = Vec::new();
    let mut expected_room: Vec<String> = Vec::new();
    for (account, name) in [(&owner, "owner"), (&writer, "member")] {
        let held: Vec<&str> = expected_channel.iter().map(String::as_str).collect();
        channel_holds(exec, account, &target, &held).await?;
        for n in 0..3 {
            let payload = format!(r#"{{"from":"{name}","n":{n}}}"#);
            let mut update = target.clone();
            update["payload"] = json!(payload);
            call(exec, &account.devices[0], "webxdc_channel_update", update).await?;
            expected_channel.push(payload.clone());
            let mut update = room.clone();
            update["payload"] = json!(payload);
            call(exec, &account.devices[0], "webxdc_room_update", update).await?;
            expected_room.push(payload);
        }
    }
    let channel_wanted: Vec<&str> = expected_channel.iter().map(String::as_str).collect();
    let room_wanted: Vec<&str> = expected_room.iter().map(String::as_str).collect();
    // The mirror holds everything before the writers leave.
    channel_holds(exec, &mirror, &target, &channel_wanted).await?;
    room_holds(exec, &mirror, &room, &room_wanted).await?;

    // Only the mirror stays; it issues the joiner's invite and answers its redemption.
    online(exec, &owner, false).await?;
    online(exec, &writer, false).await?;
    let result = async {
        let invite = call(
            exec,
            &mirror.devices[0],
            "invite_link",
            json!({"spaceId":space,"targetAccountId":joiner_id}),
        )
        .await?;
        call(
            exec,
            &joiner.devices[0],
            "redeem_invite",
            json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"last_7_days"}),
        )
        .await?;
        channel_holds(exec, &joiner, &target, &channel_wanted).await?;
        room_holds(exec, &joiner, &room, &room_wanted).await
    }
    .await;
    online(exec, &owner, true).await?;
    online(exec, &writer, true).await?;
    result
}

/// `--coverage app-room-window` (Yapps lane 2, rank 60): a member who joins with a 7-day
/// history window opens an app room and gets its pin, bundle message and every update, the
/// same as a member who keeps everything. The swarm cannot age content past the window, so
/// this proves the window path end to end; the hub-app test
/// `a_windowed_member_gets_an_old_app_rooms_bundle_and_every_update` covers content older
/// than the window.
pub(super) async fn windowed_room(exec: &Exec) -> Result<(), String> {
    let (owner, member, _, member_id) = super::pair(exec)?;
    let late = exec
        .plan
        .accounts
        .iter()
        .find(|c| c.id != owner.id && c.id != member.id)
        .ok_or("third app room account missing")?
        .clone();
    let late_id = exec
        .real_account(&late.id)
        .ok_or("third account not ready")?;
    let (space, _) = spaces::space_pair(exec, &owner, &member, &member_id).await?;
    let made = call(
        exec,
        &owner.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"windowed app room"}),
    )
    .await?;
    let room = json!({"spaceId":space,"channelId":made["channelId"]});
    let mut pin = room.clone();
    pin["version"] = json!("1");
    pin["reset"] = json!("false");
    call(exec, &owner.devices[0], "webxdc_set_room_app", pin).await?;
    let mut expected: Vec<String> = Vec::new();
    for (account, name) in [(&owner, "owner"), (&member, "member")] {
        room_holds(
            exec,
            account,
            &room,
            &expected.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .await?;
        let payload = format!(r#"{{"from":"{name}"}}"#);
        let mut update = room.clone();
        update["payload"] = json!(payload);
        call(exec, &account.devices[0], "webxdc_room_update", update).await?;
        expected.push(payload);
    }
    let wanted: Vec<&str> = expected.iter().map(String::as_str).collect();
    room_holds(exec, &member, &room, &wanted).await?;
    let invite = call(
        exec,
        &owner.devices[0],
        "invite_link",
        json!({"spaceId":space,"targetAccountId":late_id}),
    )
    .await?;
    call(
        exec,
        &late.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"last_7_days"}),
    )
    .await?;
    spaces::joined_membership(exec, &owner, &late, &late_id, &space).await?;
    room_holds(exec, &late, &room, &wanted).await
}
