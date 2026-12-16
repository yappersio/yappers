use super::{call, online, pair, poll, wait_dm_within};
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::Duration;

pub(super) async fn restore(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    if a.devices.len() != 1 {
        return Err("restore needs a single-device source".into());
    }
    let source = &a.devices[0];
    let buddy = &b.devices[0];
    let before = call(exec, source, "snapshot", json!({})).await?;
    let contacts = call(exec, source, "contacts", json!({})).await?;
    let expected: Vec<_> = contacts["contacts"]
        .as_array()
        .ok_or("contacts missing")?
        .iter()
        .filter(|c| c["state"] == "accepted")
        .map(|c| c["accountId"].clone())
        .collect();
    if !expected.contains(&json!(bid)) {
        return Err("backup fixture friendship missing".into());
    }
    // Restore grants are signed at network start for contacts already accepted
    // then (this passwordless bot's keystore root opens for the due ones). A
    // freshly befriended fixture must restart before loss.
    online(exec, &a, false).await?;
    online(exec, &a, true).await?;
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
    for (device, id, peer) in [(source, &aid, &bid), (buddy, &bid, &aid)] {
        call(exec, device, "backup_enable", json!({})).await?;
        let input = json!({"accountId":id,"peers":[peer]});
        call(exec, device, "backup_trust", input).await?;
    }
    call(exec, source, "backup_export", json!({"accountId":aid})).await?;
    let exported = call(exec, source, "backup_held", json!({})).await?;
    let exported = exported["held"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r[0] == aid))
        .cloned()
        .ok_or("exported backup missing")?;
    poll(exec, buddy, "backup_held", json!({}), |v| {
        v["held"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r == &exported))
    })
    .await?;
    // Issue #53: the buddy must see the held copy without waiting for a slow poll.
    exec.log
        .write(&json!({"event":"coverage_issue_53_buddy_verified",
        "account":a.id,"peer":b.id,"held":exported}));
    // The file restore (friend offline) reads the account's history from the mailbox's
    // recovery record alone. A real device has published it long before it is lost; this
    // fixture's device lives seconds, so wait for the record the real app would have
    // (real-network ranks 9 and 20: the file half waited on history no source held).
    poll(exec, source, "recovery_published", json!({}), |v| {
        v["published"]
            .as_u64()
            .is_some_and(|published| published > 0)
    })
    .await
    .map_err(|error| format!("the source never published its recovery record: {error}"))?;
    let slot = exec.fleet.slot(source).ok_or("restore slot missing")?;
    let mut failures = Vec::new();
    for file in [false, true] {
        let result: Result<(), String> = async {
            online(exec, &a, false).await?;
            if file {
                online(exec, &b, false).await?;
            }
            slot.move_data_aside(if file {
                "before-file-restore"
            } else {
                "before-buddy-restore"
            })
            .await?;
            online(exec, &a, true).await?;
            let input = json!({"accountId":aid,"file":file});
            call(exec, source, "restore_begin", input).await?;
            if !file {
                // A successful mailbox send is not a failed-delivery signal. Reopen
                // the buddy after the locator exists to use its ordinary startup
                // discovery of held restore grants (paced over 60..300 seconds).
                online(exec, &b, false).await?;
                online(exec, &b, true).await?;
            }
            // Both restores first finish the account restore from the words (its history and
            // device authorization over the network): on the real network that alone outlasts
            // 90 s, so the file restore gets the same bound as the buddy one.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(360);
            let installed = loop {
                let status = call(exec, source, "restore_status", json!({})).await?;
                if status["kind"] == "confirm_install" || status["kind"] == "needs_unlock" {
                    call(exec, source, "restore_confirm", json!({"action":status["action"]})).await?;
                }
                if status["kind"] == "installed" && !status["key"].is_null() {
                    let action = json!({"kind":"apply", "key":status["key"]});
                    break call(exec, source, "restore_confirm", json!({"action":action})).await?;
                }
                if tokio::time::Instant::now() >= deadline {
                    let account = call(exec, source, "info", json!({})).await?;
                    return Err(format!(
                        "backup was not installed through restore: {status}; account={account}"
                    ));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            };
            let visible = call(exec, source, "contacts", json!({})).await?;
            // Issues #58/#59: the restored account must get the held copy and its contacts back.
            exec.log.write(&json!({"event":"coverage_issue_58_59_restore_installed","file":file,"account":a.id,
                "declaredContacts":installed["contacts"],"visibleContacts":visible["contacts"].as_array().map(Vec::len),
                "recordsLeft":installed["recordsLeft"],"version":installed["version"],"ciphertextHash":installed["ciphertextHash"]}));
            if installed["contacts"].as_u64() != Some(expected.len() as u64)
                || installed["settingsSkipped"]
                    .as_array()
                    .is_none_or(|v| !v.is_empty())
            {
                return Err("restore lost contacts or settings".into());
            }
            if installed["preferences"]["language"] != "en" {
                return Err("backup preferences not restored".into());
            }
            let input = json!({"accountId":aid,"hash":installed["ciphertextHash"]});
            call(exec, source, "restore_finish", input).await?;
            // Finish imports preferences and schedules route refresh asynchronously.
            // Reopen the restored store to verify durable identity and rebuild the
            // network from that state before sending as the new device.
            online(exec, &a, false).await?;
            online(exec, &a, true).await?;
            poll(exec, source, "info", json!({}), |v| {
                v["accountReady"] == true && v["accountId"] == aid && v["network"] == "ready"
            })
            .await?;
            poll(exec, source, "contacts", json!({}), |v| {
                v["contacts"].as_array().is_some_and(|rows| {
                    rows.iter().filter(|r| r["state"] == "accepted").count() == expected.len()
                        && expected.iter().all(|id| rows.iter().any(|r| r["accountId"] == *id && r["state"] == "accepted"))
                })
            })
            .await?;
            let after = call(exec, source, "snapshot", json!({})).await?;
            if after["account"]["profile"]["displayName"] != before["account"]["profile"]["displayName"]
                || after["account"]["deviceId"] == before["account"]["deviceId"]
            {
                return Err("restore identity/profile/device authority mismatch".into());
            }
            online(exec, &b, true).await?;
            // In the file restore the friend was away the whole time: send once its network
            // runs, as the restored device's first DM otherwise races the friend's start.
            poll(exec, buddy, "info", json!({}), |v| {
                v["accountReady"] == true && v["network"] == "ready"
            })
            .await?;
            let nonce =
                crate::nonce::item_nonce(exec.config.seed, &format!("coverage-restored-{file}"));
            let input = json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)});
            let sent = call(exec, source, "send_dm", input).await
                .map_err(|e| format!("post-restore DM after reopened ready network and accepted contact (file={file}): {e}"))?;
            // The restored device's first DM may go the deferred way (its sessions
            // still opening): under the intensive run's load that took longer than the
            // usual 30 s every round (2026-12-05), so it gets three minutes.
            wait_dm_within(exec, buddy, &aid, &nonce, std::time::Duration::from_secs(180)).await
                .map_err(|e| format!("{e}; restored sender reported {sent}"))?;
            // Issues #58/#59: a restored account reaches an accepted friend after the copy lands.
            exec.log.write(&json!({"event":"coverage_issue_58_59_post_restore_dm","file":file,
                "account":a.id,"peer":b.id,"delivery":sent}));
            Ok(())
        }.await;
        if let Err(error) = result {
            failures.push(format!(
                "{} restore: {error}",
                if file { "file" } else { "buddy" }
            ));
        }
        online(exec, &b, true).await?;
    }
    slot.remove_work_file("recovery-words").await?;
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}
