//! Coverage 44 (`--coverage device-remove`): one device of a two-device account removes the
//! other. The removed device learns it is revoked and stops receiving: a DM and a Space message
//! sent after the friend saw the removal reach the remaining device and never the removed one,
//! even after the removed device restarts. The remaining device keeps sending and receiving, and
//! the friend's copy of the account's device manifest drops the removed device.
use super::spaces::space_pair;
use super::{call, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

/// How long a removed device is watched for a message it must never get, after the remaining
/// device already shows it.
const NEVER_ARRIVES: Duration = Duration::from_secs(20);

pub(super) async fn device_remove(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let [keep, gone] = a.devices.as_slice() else {
        return Err("device removal needs a two-device account".into());
    };
    let friend = &b.devices[0];
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;

    let before = crate::nonce::item_nonce(exec.config.seed, "device-remove-before");
    send_both(exec, friend, &aid, &space, &channel, &before).await?;
    for device in [keep, gone] {
        wait_dm(exec, device, &bid, &before).await?;
        wait_space(exec, device, &space, &channel, &before).await?;
    }

    let removed = call(exec, gone, "info", json!({})).await?;
    let removed_id = removed["deviceId"].clone();
    let kept_id = call(exec, keep, "info", json!({})).await?["deviceId"].clone();
    let outcome = call(
        exec,
        keep,
        "remove_devices",
        json!({"devices":[{
            "deviceId": removed_id,
            "deviceGeneration": removed["deviceGeneration"],
        }]}),
    )
    .await?;
    exec.log.write(&json!({"event":"coverage_device_removed",
        "accountId": aid, "removedDevice": removed_id, "outcome": outcome}));

    poll(exec, keep, "info", json!({}), |v| {
        device_status(v, &removed_id).as_deref() == Some("revoked")
    })
    .await
    .map_err(|e| format!("the remaining device does not list the removal: {e}"))?;
    wait_revoked(exec, gone).await?;
    poll(exec, friend, "peer_devices", json!({"peer": aid}), |v| {
        v["devices"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| row["deviceId"] == kept_id)
                && !rows.iter().any(|row| row["deviceId"] == removed_id)
        })
    })
    .await
    .map_err(|e| format!("the friend still lists the removed device: {e}"))?;

    let after = crate::nonce::item_nonce(exec.config.seed, "device-remove-after");
    send_both(exec, friend, &aid, &space, &channel, &after).await?;
    wait_dm(exec, keep, &bid, &after).await?;
    wait_space(exec, keep, &space, &channel, &after).await?;
    tokio::time::sleep(NEVER_ARRIVES).await;
    never_shown(exec, gone, &bid, &space, &channel, &after).await?;

    // The remaining device keeps working in both directions.
    let outbound = crate::nonce::item_nonce(exec.config.seed, "device-remove-outbound");
    send_both(exec, keep, &bid, &space, &channel, &outbound).await?;
    wait_dm(exec, friend, &aid, &outbound).await?;
    wait_space(exec, friend, &space, &channel, &outbound).await?;

    // A restart does not bring the removed device back.
    let slot = exec
        .fleet
        .slot(gone)
        .ok_or("the removed device's slot is missing")?;
    exec.fleet.quit(&slot, Duration::from_secs(3)).await;
    exec.fleet.start(&slot).await?;
    if !exec.fleet.wait_online(&slot, Duration::from_secs(30)).await {
        return Err("the removed device's process did not come back".into());
    }
    wait_revoked(exec, gone).await?;
    let late = crate::nonce::item_nonce(exec.config.seed, "device-remove-late");
    send_both(exec, friend, &aid, &space, &channel, &late).await?;
    wait_dm(exec, keep, &bid, &late).await?;
    tokio::time::sleep(NEVER_ARRIVES).await;
    never_shown(exec, gone, &bid, &space, &channel, &late).await?;
    // Whatever the removed device still tries to send never reaches the friend.
    let stray = crate::nonce::item_nonce(exec.config.seed, "device-remove-stray");
    let input = json!({"peer": bid, "text": crate::nonce::item_marker(&stray)});
    let attempt = call(exec, gone, "send_dm", input).await;
    tokio::time::sleep(NEVER_ARRIVES).await;
    if call(
        exec,
        friend,
        "dm_find",
        json!({"peer": aid, "nonce": stray}),
    )
    .await
    .is_ok()
    {
        return Err(format!(
            "the friend received a DM the removed device sent: {attempt:?}"
        ));
    }
    Ok(())
}

/// One DM to `peer` and one channel message, both carrying `nonce`.
async fn send_both(
    exec: &Exec,
    device: &str,
    peer: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    let text = crate::nonce::item_marker(nonce);
    call(exec, device, "send_dm", json!({"peer": peer, "text": text})).await?;
    call(
        exec,
        device,
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": text}),
    )
    .await?;
    Ok(())
}

async fn wait_space(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<Value, String> {
    let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    poll(exec, device, "space_find", input, |v| {
        v["content"]["kind"] == "available"
    })
    .await
}

/// The status `info` lists for `device`, as this device's account list shows it.
fn device_status(info: &Value, device: &Value) -> Option<String> {
    info["devices"]
        .as_array()?
        .iter()
        .find(|row| row["deviceId"] == *device)
        .and_then(|row| row["status"].as_str())
        .map(str::to_owned)
}

/// Waits until `device` shows itself revoked: its own account list marks it, or its network
/// stopped for that reason.
async fn wait_revoked(exec: &Exec, device: &str) -> Result<(), String> {
    poll(exec, device, "info", json!({}), |v| {
        v["devices"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["isLocal"] == true && row["status"] == "revoked")
        })
    })
    .await
    .map(|_| ())
    .map_err(|e| format!("the removed device never learned it was removed: {e}"))
}

/// Fails when the removed `device` shows the DM or the channel message carrying `nonce`.
async fn never_shown(
    exec: &Exec,
    device: &str,
    peer: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    if let Ok(found) = call(
        exec,
        device,
        "dm_find",
        json!({"peer": peer, "nonce": nonce}),
    )
    .await
    {
        return Err(format!("the removed device received a later DM: {found}"));
    }
    let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    if let Ok(found) = call(exec, device, "space_find", input).await
        && found["content"]["kind"] == "available"
    {
        return Err(format!(
            "the removed device read a later channel message: {found}"
        ));
    }
    Ok(())
}
