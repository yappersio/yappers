//! Coverage 47 (`--coverage account-switch`): two accounts used in one process, as the desktop
//! host opens the slot it switches to while the account it left keeps running. F is a friend of
//! both the host account H and the second account X.
//!
//! 1. X's own process quits; F sends X a DM while X is closed.
//! 2. H's process opens X's store in full (`hosted_open`): X is X (not H), gets F's DM, and a DM
//!    X sends reaches F from X and never shows in F's conversation with H.
//! 3. H keeps working beside it: a DM F sends H reaches H and never X, and H's reply reaches F.
//! 4. H's process closes X and lets its store go; X's own process reopens it and shows both of
//!    the DMs X exchanged while H's process held it, then receives a new one.
//!
//! Not driven here: the desktop host's own swap (`AccountHost::swap_to`, which needs the Tauri
//! app handle and is covered by its host tests), the page reload, and the slot registry.
use super::{call, online, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::Duration;

/// How long a DM that must stay with the other account is watched for.
const NEVER_CROSSES: Duration = Duration::from_secs(15);

pub(super) async fn account_switch(exec: &Exec) -> Result<(), String> {
    let [f, h, x] = exec.plan.accounts.as_slice() else {
        return Err("the account-switch probe needs three accounts".into());
    };
    let id = |account: &crate::orch::plan::PlanAccount| {
        exec.real_account(&account.id)
            .ok_or_else(|| format!("{} is not ready", account.id))
    };
    let (fid, hid, xid) = (id(f)?, id(h)?, id(x)?);
    let (friend, host, own) = (&f.devices[0], &h.devices[0], &x.devices[0]);
    let data_dir = exec
        .fleet
        .slot(own)
        .ok_or("X's slot is missing")?
        .data_dir
        .display()
        .to_string();
    let seed = exec.config.seed;
    let hosted = |nonce: &str| json!({"dataDir": data_dir, "peer": fid, "nonce": nonce});

    // 1. X is closed while F writes to it.
    online(exec, x, false).await?;
    let waiting = crate::nonce::item_nonce(seed, "account-switch-waiting");
    let input = json!({"peer": xid, "text": crate::nonce::item_marker(&waiting)});
    call(exec, friend, "send_dm", input).await?;

    // 2. H's process opens X.
    let opened = call(exec, host, "hosted_open", json!({"dataDir": data_dir})).await?;
    if opened["accountId"] != xid {
        return Err(format!("the hosted open is not account X: {opened}"));
    }
    poll(exec, host, "hosted_find_dm", hosted(&waiting), |v| {
        v["direction"] == "incoming"
    })
    .await
    .map_err(|e| format!("the hosted account did not get the DM sent while closed: {e}"))?;
    let from_x = crate::nonce::item_nonce(seed, "account-switch-from-x");
    let input = json!({"dataDir": data_dir, "peer": fid,
        "text": crate::nonce::item_marker(&from_x)});
    call(exec, host, "hosted_send_dm", input).await?;
    wait_dm(exec, friend, &xid, &from_x).await?;

    // 3. H's own account works beside it, and nothing crosses.
    let to_h = crate::nonce::item_nonce(seed, "account-switch-to-h");
    let input = json!({"peer": hid, "text": crate::nonce::item_marker(&to_h)});
    call(exec, friend, "send_dm", input).await?;
    wait_dm(exec, host, &fid, &to_h).await?;
    let from_h = crate::nonce::item_nonce(seed, "account-switch-from-h");
    let input = json!({"peer": fid, "text": crate::nonce::item_marker(&from_h)});
    call(exec, host, "send_dm", input).await?;
    wait_dm(exec, friend, &hid, &from_h).await?;
    tokio::time::sleep(NEVER_CROSSES).await;
    let crossed = [
        call(exec, host, "hosted_find_dm", hosted(&to_h))
            .await
            .is_ok(),
        call(exec, host, "hosted_find_dm", hosted(&from_h))
            .await
            .is_ok(),
        call(
            exec,
            friend,
            "dm_find",
            json!({"peer": hid, "nonce": from_x}),
        )
        .await
        .is_ok(),
        call(
            exec,
            host,
            "dm_find",
            json!({"peer": fid, "nonce": waiting}),
        )
        .await
        .is_ok(),
    ];
    if crossed.contains(&true) {
        return Err(format!(
            "a DM crossed between the two accounts of one process \
             (H's in X, H's sent in X, X's at F under H, X's in H): {crossed:?}"
        ));
    }

    // 4. H's process lets X go; X's own process reopens it with what happened meanwhile.
    let closed = call(exec, host, "hosted_close", json!({"dataDir": data_dir})).await?;
    if closed["released"] != true {
        return Err(format!("the hosted account kept its store: {closed}"));
    }
    online(exec, x, true).await?;
    for (nonce, direction) in [(&waiting, "incoming"), (&from_x, "outgoing")] {
        let input = json!({"peer": fid, "nonce": nonce});
        poll(exec, own, "dm_find", input, |v| v["direction"] == direction)
            .await
            .map_err(|e| format!("X's own process lost a hosted DM: {e}"))?;
    }
    let after = crate::nonce::item_nonce(seed, "account-switch-after");
    let input = json!({"peer": xid, "text": crate::nonce::item_marker(&after)});
    call(exec, friend, "send_dm", input).await?;
    wait_dm(exec, own, &fid, &after).await?;
    Ok(())
}
