//! Opt-in coverage for issue #210: a member that was offline while another
//! member changed its device authority must still catch up. The probe removes
//! one device of the Space owner while a third member is offline, sends a new
//! operation, then brings the offline member back and waits for that operation.
use super::spaces::{joined_membership, space_pair};
use super::{call, online, poll};
use crate::orch::{exec::Exec, ledger};
use serde_json::json;

pub(super) async fn stale_authority_issue_210(exec: &Exec) -> Result<(), String> {
    let (owner, friend, owner_id, friend_id) = super::pair(exec)?;
    if owner.devices.len() < 2 {
        return Err("issue #210 needs two devices on the owning account".into());
    }
    let offline = exec
        .plan
        .accounts
        .iter()
        .find(|account| account.id != owner.id && account.id != friend.id)
        .cloned()
        .ok_or("issue #210 needs a third account")?;
    let offline_id = ledger::lock(&exec.ledger)
        .account_id(&offline.id)
        .ok_or("third account id missing")?;
    let (space, channel) = space_pair(exec, &owner, &friend, &friend_id).await?;
    let invite = call(
        exec,
        &owner.devices[0],
        "invite_link",
        json!({"spaceId":space,"targetAccountId":offline_id}),
    )
    .await?;
    call(
        exec,
        &offline.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    joined_membership(exec, &owner, &offline, &offline_id, &space).await?;

    let before = crate::nonce::item_nonce(exec.config.seed, "issue-210-before-device-change");
    call(
        exec,
        &owner.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(&before)}),
    )
    .await?;
    for device in [&friend.devices[0], &offline.devices[0]] {
        poll(
            exec,
            device,
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":before}),
            |value| value["content"]["kind"] == "available",
        )
        .await?;
    }

    online(exec, &offline, false).await?;
    let second = call(exec, &owner.devices[1], "info", json!({})).await?;
    let removed = call(
        exec,
        &owner.devices[0],
        "remove_devices",
        json!({"devices":[{
            "deviceId": second["deviceId"],
            "deviceGeneration": second["deviceGeneration"]
        }]}),
    )
    .await?;
    exec.log.write(&json!({
        "event": "coverage_issue_210_device_removed",
        "spaceId": space,
        "accountId": owner_id,
        "removedDevice": second["deviceId"].clone(),
        "removedGeneration": second["deviceGeneration"].clone(),
        "outcome": removed
    }));

    let after = crate::nonce::item_nonce(exec.config.seed, "issue-210-after-device-change");
    call(
        exec,
        &owner.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(&after)}),
    )
    .await?;
    poll(
        exec,
        &friend.devices[0],
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":after}),
        |value| value["content"]["kind"] == "available",
    )
    .await?;

    online(exec, &offline, true).await?;
    poll(
        exec,
        &offline.devices[0],
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":after}),
        |value| value["content"]["kind"] == "available",
    )
    .await
    .map_err(|error| format!("offline member did not catch up after the device change: {error}"))?;
    let members = call(
        exec,
        &offline.devices[0],
        "members",
        json!({"spaceId":space}),
    )
    .await?;
    if !members["members"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["accountId"].as_str() == Some(owner_id.as_str()))
    }) {
        return Err(format!(
            "offline member lost the owner's membership after catch-up: {members}"
        ));
    }
    Ok(())
}
