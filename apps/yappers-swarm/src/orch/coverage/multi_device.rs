//! Coverage 45 (`--coverage multi-device`): what one device of a two-device account does, its
//! sibling shows, and what reaches the account reaches both. Account A has devices d1 and d2, B
//! is A's friend and C is not yet.
//!
//! 1. A DM d2 sends shows on d1 as outgoing and reaches B; B's reply reaches both.
//! 2. d1 edits the DM d2 sent; B and d2 show the edit.
//! 3. A channel message d2 sends in the Space d1 created shows on d1 and on B.
//! 4. With d2 offline, B sends a DM and d1 sends one; d2 shows both once it is back.
//! 5. d2 asks C for friendship; once C accepts, d1 lists C as a friend.
//!
//! Reactions across siblings are rank 5, blocks rank 33. Read state stays on the device that
//! read (rank 13 pins that for Space mentions), so this probe does not read it.
use super::friends::wait_contact;
use super::spaces::space_pair;
use super::{call, online, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn multi_device(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let [d1, d2] = a.devices.as_slice() else {
        return Err("multi-device sync needs a two-device account".into());
    };
    let friend = &b.devices[0];
    let c = exec
        .plan
        .accounts
        .iter()
        .find(|account| account.id != a.id && account.id != b.id)
        .ok_or("the probe needs a third account")?;
    let cid = exec.real_account(&c.id).ok_or("third account not ready")?;
    let seed = exec.config.seed;

    // 1. A DM d2 sends is d1's outgoing DM too; B's reply reaches both.
    let sent = crate::nonce::item_nonce(seed, "multi-device-sent");
    let text = crate::nonce::item_marker(&sent);
    call(exec, d2, "send_dm", json!({"peer": bid, "text": text})).await?;
    wait_dm(exec, friend, &aid, &sent).await?;
    wait_direction(exec, d1, &bid, &sent, "outgoing").await?;
    let reply = crate::nonce::item_nonce(seed, "multi-device-reply");
    let input = json!({"peer": aid, "text": crate::nonce::item_marker(&reply)});
    call(exec, friend, "send_dm", input).await?;
    for device in [d1, d2] {
        wait_direction(exec, device, &bid, &reply, "incoming").await?;
    }

    // 2. One device edits what its sibling sent.
    let edit = crate::nonce::edit_nonce(seed, "multi-device-sent");
    let edited = format!("{text} {}", crate::nonce::edit_marker(&edit));
    let input = json!({"peer": bid, "nonce": sent, "text": edited});
    call(exec, d1, "edit_dm", input).await?;
    for (device, peer) in [(friend, &aid), (d2, &bid)] {
        let input = json!({"peer": peer, "nonce": sent});
        poll(exec, device, "dm_find", input, |v| {
            v["text"].as_str().is_some_and(|t| t.contains(&edit))
        })
        .await
        .map_err(|e| format!("{device} did not show the sibling's edit: {e}"))?;
    }

    // 3. A channel message the sibling sends in the Space d1 created.
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let scoped = crate::nonce::item_nonce(seed, "multi-device-space");
    let input = json!({"spaceId": space, "channelId": channel,
        "text": crate::nonce::item_marker(&scoped)});
    call(exec, d2, "send_space", input).await?;
    for device in [d1, friend] {
        wait_space(exec, device, &space, &channel, &scoped).await?;
    }

    // 4. The sibling catches up on what it missed while offline.
    let d2_slot = exec.fleet.slot(d2).ok_or("d2's slot is missing")?;
    exec.fleet.quit(&d2_slot, Duration::from_secs(3)).await;
    let missed_in = crate::nonce::item_nonce(seed, "multi-device-missed-in");
    let input = json!({"peer": aid, "text": crate::nonce::item_marker(&missed_in)});
    call(exec, friend, "send_dm", input).await?;
    let missed_out = crate::nonce::item_nonce(seed, "multi-device-missed-out");
    let input = json!({"peer": bid, "text": crate::nonce::item_marker(&missed_out)});
    call(exec, d1, "send_dm", input).await?;
    wait_dm(exec, friend, &aid, &missed_out).await?;
    wait_dm(exec, d1, &bid, &missed_in).await?;
    online(exec, &a, true).await?;
    wait_direction(exec, d2, &bid, &missed_in, "incoming").await?;
    wait_direction(exec, d2, &bid, &missed_out, "outgoing").await?;

    // 5. A friendship d2 makes is d1's friendship too.
    let code = call(
        exec,
        &c.devices[0],
        "friend_code",
        json!({"kind": "invite"}),
    )
    .await?;
    call(
        exec,
        d2,
        "request_friend",
        json!({"kind": "invite",
            "code": code["code"],
            "displayName": a.display_name,
            "expectedAccountId": cid}),
    )
    .await?;
    wait_contact(exec, &c.devices[0], &aid, "pending").await?;
    call(exec, &c.devices[0], "accept_friend", json!({"peer": aid})).await?;
    for device in [d2, d1] {
        poll(exec, device, "contacts", json!({}), |v| {
            v["contacts"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["accountId"] == cid && row["state"] == "accepted")
            })
        })
        .await
        .map_err(|e| format!("{device} does not list the sibling's new friend: {e}"))?;
    }
    Ok(())
}

/// Waits until `device` shows the DM carrying `nonce` in the conversation with `peer`, in
/// `direction`.
async fn wait_direction(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
    direction: &str,
) -> Result<(), String> {
    let input = json!({"peer": peer, "nonce": nonce});
    poll(exec, device, "dm_find", input, |v| {
        v["direction"] == direction
    })
    .await
    .map(|_| ())
}

async fn wait_space(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    poll(exec, device, "space_find", input, |v| {
        v["content"]["kind"] == "available"
    })
    .await
    .map(|_| ())
}
