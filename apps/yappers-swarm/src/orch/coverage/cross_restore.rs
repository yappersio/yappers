//! Coverage 93, `cross-restore` (2026-12-04): an account lost on one machine and brought back
//! on others. A's first device `d1` holds the account; its two spare slots `r1` and `r2` are
//! fresh devices the devices across machines suite pins to two other machines. B is A's
//! backup buddy and in a Space with A; C is A's friend.
//!
//! 1. **Before the loss.** A and B trade a DM and a Space message; A trusts B as its backup
//!    buddy; B holds A's backup; A's recovery record is published; A exports its backup file
//!    and its seed words travel with the probe (as a person carries both). Then `d1` is gone
//!    for good.
//! 2. **From the friend, on another machine.** `r1` recovers the account from the seed words
//!    and installs the backup B offers: the same account and profile on a new device, both
//!    friends accepted, the Space listed as a member, the earlier DM in its history, and a new
//!    DM reaches B.
//! 3. **From the file, under traffic, on a third machine.** While B and C keep writing to A,
//!    `r2` recovers from the seed words and installs the backup file `d1` exported: the same
//!    checks, and the DMs written during the recovery arrive.

use super::{call, call_within, poll, spaces, wait_dm};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::time::Duration;

/// The spare slots of A's account, by suffix.
pub(super) const SPARES: [&str; 2] = ["-r1", "-r2"];

/// Whether `device` is one of the spare slots the fixture leaves untouched.
pub(super) fn is_spare(device: &str) -> bool {
    SPARES.iter().any(|suffix| device.ends_with(suffix))
}

async fn start(exec: &Exec, device: &str) -> Result<(), String> {
    let slot = exec.fleet.slot(device).ok_or("missing slot")?;
    exec.fleet.start(&slot).await?;
    if !exec.fleet.wait_online(&slot, Duration::from_secs(60)).await {
        return Err(format!("{device} did not start"));
    }
    Ok(())
}

async fn stop(exec: &Exec, device: &str) -> Result<(), String> {
    let slot = exec.fleet.slot(device).ok_or("missing slot")?;
    exec.fleet.quit(&slot, Duration::from_secs(3)).await;
    Ok(())
}

async fn restart(exec: &Exec, device: &str) -> Result<(), String> {
    stop(exec, device).await?;
    start(exec, device).await
}

/// The facts one restored device must show: its account, profile, friends, Space and history.
struct Expected {
    aid: String,
    display_name: Value,
    friends: Vec<String>,
    space: Value,
    history: Vec<String>,
}

/// Drives a restore on the fresh `device` to its end and checks what came back.
async fn restore_on(
    exec: &Exec,
    device: &str,
    begin: Value,
    expected: &Expected,
    buddy: &PlanAccount,
) -> Result<(), String> {
    start(exec, device).await?;
    call_within(
        exec,
        device,
        "restore_begin",
        begin,
        Duration::from_secs(180),
    )
    .await?;
    // The buddy's startup discovery offers its held copy (rank 9).
    for d in &buddy.devices {
        restart(exec, d).await?;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(480);
    let installed = loop {
        let status = call(exec, device, "restore_status", json!({})).await?;
        if status["kind"] == "confirm_install" || status["kind"] == "needs_unlock" {
            call(
                exec,
                device,
                "restore_confirm",
                json!({"action":status["action"]}),
            )
            .await?;
        }
        if status["kind"] == "installed" && !status["key"].is_null() {
            let action = json!({"kind":"apply", "key":status["key"]});
            break call(exec, device, "restore_confirm", json!({"action":action})).await?;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{device}: the backup was never installed: {status}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    call(
        exec,
        device,
        "restore_finish",
        json!({"accountId": expected.aid, "hash": installed["ciphertextHash"]}),
    )
    .await?;
    restart(exec, device).await?;
    poll(exec, device, "info", json!({}), |v| {
        v["accountReady"] == true && v["accountId"] == expected.aid && v["network"] == "ready"
    })
    .await
    .map_err(|error| format!("{device} is not the restored account: {error}"))?;
    let snapshot = call(exec, device, "snapshot", json!({})).await?;
    if snapshot["account"]["profile"]["displayName"] != expected.display_name {
        return Err(format!(
            "{device} restored another profile: {}",
            snapshot["account"]["profile"]
        ));
    }
    poll(exec, device, "contacts", json!({}), |v| {
        v["contacts"].as_array().is_some_and(|rows| {
            expected.friends.iter().all(|friend| {
                rows.iter()
                    .any(|row| row["accountId"] == friend.as_str() && row["state"] == "accepted")
            })
        })
    })
    .await
    .map_err(|error| format!("{device} lost a friend: {error}"))?;
    poll(exec, device, "spaces", json!({}), |v| {
        v["spaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["spaceId"] == expected.space && row["isMember"] == true)
        })
    })
    .await
    .map_err(|error| format!("{device} lost the Space: {error}"))?;
    // The buddy's state copy holds no messages (25bfc7e19): the history comes back through
    // the "Request history" every restore sends each friend, which the friend approves, as a
    // person would.
    let friend = buddy.devices.first().ok_or("the buddy has no device")?;
    let pending = poll(exec, friend, "dm_history_share_pending", json!({}), |v| {
        v.as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["peerAccountId"] == expected.aid.as_str())
        })
    })
    .await
    .map_err(|error| format!("{device}'s history request never reached {friend}: {error}"))?;
    for row in pending.as_array().into_iter().flatten() {
        if row["peerAccountId"] == expected.aid.as_str() && row["state"] == "pending" {
            call(
                exec,
                friend,
                "dm_history_share_approve",
                json!({"peer": expected.aid, "requestId": row["requestId"]}),
            )
            .await?;
        }
    }
    for nonce in &expected.history {
        wait_dm(exec, device, &expected.friends[0], nonce)
            .await
            .map_err(|error| format!("{device} lost DM history {nonce}: {error}"))?;
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let accounts = &exec.plan.accounts;
    let [a, b, c] = [0, 1, 2].map(|index| accounts.get(index).cloned());
    let (Some(a), Some(b), Some(c)) = (a, b, c) else {
        return Err("the cross-restore probe needs three accounts".into());
    };
    let id = |account: &PlanAccount| {
        exec.real_account(&account.id)
            .ok_or_else(|| format!("{} is not ready", account.id))
    };
    let (aid, bid, cid) = (id(&a)?, id(&b)?, id(&c)?);
    let original = a
        .devices
        .iter()
        .find(|device| !is_spare(device))
        .ok_or("A's device")?
        .clone();
    let spares: Vec<String> = a.devices.iter().filter(|d| is_spare(d)).cloned().collect();
    if spares.len() != 2 {
        return Err("A needs two spare slots".into());
    }
    let buddy = &b.devices[0];
    let seed = exec.config.seed;
    let primary = PlanAccount {
        devices: vec![original.clone()],
        ..a.clone()
    };

    // 1. Before the loss.
    let (space, channel) = spaces::space_pair(exec, &primary, &b, &bid).await?;
    let before = crate::nonce::item_nonce(seed, "cov93-before");
    call(
        exec,
        &original,
        "send_dm",
        json!({"peer": bid, "text": crate::nonce::item_marker(&before)}),
    )
    .await?;
    wait_dm(exec, buddy, &aid, &before).await?;
    let in_space = crate::nonce::item_nonce(seed, "cov93-space");
    call(
        exec,
        &original,
        "send_space",
        json!({"spaceId": space, "channelId": channel,
            "text": crate::nonce::item_marker(&in_space)}),
    )
    .await?;
    let snapshot = call(exec, &original, "snapshot", json!({})).await?;
    // Restore grants are signed at network start for contacts accepted then (rank 9).
    restart(exec, &original).await?;
    poll(exec, buddy, "dm_activity", json!({}), |v| {
        v["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["peerAccountId"] == aid
                    && item["direction"] == "incoming"
                    && item["contentType"]
                        == hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE
            })
        })
    })
    .await?;
    for (device, own, peer) in [(&original, &aid, &bid), (buddy, &bid, &aid)] {
        call(exec, device, "backup_enable", json!({})).await?;
        call(
            exec,
            device,
            "backup_trust",
            json!({"accountId": own, "peers": [peer]}),
        )
        .await?;
    }
    let exported = call(
        exec,
        &original,
        "backup_export",
        json!({"accountId": aid, "inline": true}),
    )
    .await?;
    let backup = exported["backupBase64"]
        .as_str()
        .ok_or("no exported backup file")?
        .to_owned();
    let held = call(exec, &original, "backup_held", json!({})).await?;
    let held = held["held"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row[0] == aid))
        .cloned()
        .ok_or("exported backup missing")?;
    poll(exec, buddy, "backup_held", json!({}), |v| {
        v["held"]
            .as_array()
            .is_some_and(|rows| rows.contains(&held))
    })
    .await?;
    poll(exec, &original, "recovery_published", json!({}), |v| {
        v["published"]
            .as_u64()
            .is_some_and(|published| published > 0)
    })
    .await?;
    let words = call(exec, &original, "recovery_words", json!({})).await?["words"]
        .as_str()
        .ok_or("no recovery words")?
        .to_owned();
    stop(exec, &original).await?;
    let expected = Expected {
        aid: aid.clone(),
        display_name: snapshot["account"]["profile"]["displayName"].clone(),
        friends: vec![bid.clone(), cid.clone()],
        space: space.clone(),
        history: vec![before.clone()],
    };

    // 2. From the friend, on another machine.
    let r1 = &spares[0];
    restore_on(
        exec,
        r1,
        json!({"accountId": aid, "words": words}),
        &expected,
        &b,
    )
    .await
    .map_err(|error| format!("friend restore: {error}"))?;
    let after = crate::nonce::item_nonce(seed, "cov93-after-r1");
    call(
        exec,
        r1,
        "send_dm",
        json!({"peer": bid, "text": crate::nonce::item_marker(&after)}),
    )
    .await?;
    wait_dm(exec, buddy, &aid, &after).await?;

    // 3. From the file, under traffic, on a third machine.
    let r2 = spares[1].clone();
    let mut during = Vec::new();
    let traffic = async {
        for round in 0..6 {
            for (account, label) in [(&b, "b"), (&c, "c")] {
                let nonce =
                    crate::nonce::item_nonce(seed, &format!("cov93-during-{label}-{round}"));
                call(
                    exec,
                    &account.devices[0],
                    "send_dm",
                    json!({"peer": aid, "text": crate::nonce::item_marker(&nonce)}),
                )
                .await?;
                during.push((account.devices[0].clone(), nonce));
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        Ok::<(), String>(())
    };
    let file_expected = Expected {
        history: vec![before.clone(), after.clone()],
        ..expected
    };
    let restored = restore_on(
        exec,
        &r2,
        json!({"accountId": aid, "words": words, "file": true, "backupBase64": backup}),
        &file_expected,
        &b,
    );
    let (traffic, restored) = tokio::join!(traffic, restored);
    traffic?;
    restored.map_err(|error| format!("file restore under traffic: {error}"))?;
    for (sender, nonce) in &during {
        let peer = if sender == buddy { &bid } else { &cid };
        wait_dm(exec, &r2, peer, nonce)
            .await
            .map_err(|error| format!("{r2} missed a DM written during its recovery: {error}"))?;
    }
    exec.log.write(&json!({
        "event": "coverage_93",
        "original": original,
        "friendRestore": r1,
        "fileRestore": r2,
        "duringRecovery": during.len(),
    }));
    Ok(())
}
