//! Coverage 33 (REL-03): a block made on one device of an account, with the sibling offline,
//! reaches the sibling when it returns; lifting the block there reaches the first device again.
//! Lifting a block restores no friendship, so both devices then hold no contact for the peer.
use super::friends::{wait_contact, wait_no_contact};
use super::{call, pair};
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::Duration;

pub(super) async fn block_across_devices(exec: &Exec) -> Result<(), String> {
    let (blocker, _peer, _blocker_id, peer_id) = pair(exec)?;
    if blocker.devices.len() < 2 {
        return Err("REL-03 needs two devices on the blocking account".into());
    }
    let second = exec
        .fleet
        .slot(&blocker.devices[1])
        .ok_or("the second device is missing")?;
    exec.fleet.quit(&second, Duration::from_secs(3)).await;

    call(exec, &blocker.devices[0], "block", json!({"peer": peer_id})).await?;
    wait_contact(exec, &blocker.devices[0], &peer_id, "blocked").await?;

    exec.fleet.start(&second).await?;
    if !exec
        .fleet
        .wait_online(&second, Duration::from_secs(30))
        .await
    {
        return Err("the sibling device did not come back".into());
    }
    wait_contact(exec, &blocker.devices[1], &peer_id, "blocked").await?;

    call(
        exec,
        &blocker.devices[1],
        "unblock",
        json!({"peer": peer_id}),
    )
    .await?;
    wait_no_contact(exec, &blocker.devices[1], &peer_id).await?;
    wait_no_contact(exec, &blocker.devices[0], &peer_id).await?;
    Ok(())
}
