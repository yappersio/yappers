//! Coverage 35 (REC-11): one account recovers its moved-aside data while four friends keep
//! chatting. The probe checks the recovered device is a new device of the same account, no peer
//! gains a duplicate friend or a relationship lane fork, the recovered device shows every friend
//! accepted again although its friends category could not be read (the friends re-link through
//! the restore rendezvous once the person keeps them: a root-signed RELINK, a friend request, the
//! friend's re-sync), a DM sent during the recovery arrives once, and every salvage category ends
//! in a stable outcome.
use super::spaces::joined_membership;
use super::{call, online, poll, wait_dm};
use crate::orch::{exec::Exec, ledger, plan::PlanAccount};
use serde_json::{Value, json};

const ACCOUNTS: usize = 5;

pub(super) async fn recover_under_traffic(exec: &Exec) -> Result<(), String> {
    if exec.plan.accounts.len() < ACCOUNTS {
        return Err(format!(
            "REC-11 needs {ACCOUNTS} accounts (one recovers, four chat)"
        ));
    }
    let recovering = exec.plan.accounts[0].clone();
    let mut peers = Vec::new();
    for account in &exec.plan.accounts[1..] {
        let id = ledger::lock(&exec.ledger)
            .account_id(&account.id)
            .ok_or("REC-11 peer account id missing")?;
        peers.push((account.clone(), id));
    }

    let before = poll(exec, &recovering.devices[0], "info", json!({}), |value| {
        value["accountReady"] == true && value["network"] == "ready"
    })
    .await?;
    let recovering_id = before["accountId"]
        .as_str()
        .ok_or("REC-11 recovering account id missing")?
        .to_owned();
    let old_device_id = before["deviceId"]
        .as_str()
        .ok_or("REC-11 recovering device id missing")?
        .to_owned();
    // The restore grants a re-link proves itself with are signed at a network start, while the
    // root is open: friends accepted during this session get theirs at the next start. Restart
    // once, as any user does between making friends and losing the device.
    online(exec, &recovering, false).await?;
    online(exec, &recovering, true).await?;
    poll(exec, &recovering.devices[0], "info", json!({}), |value| {
        value["accountReady"] == true && value["network"] == "ready"
    })
    .await?;

    let created = call(
        exec,
        &recovering.devices[0],
        "create_space",
        json!({"name":"recover under traffic"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let channel = created["channels"][0]["channelId"].clone();
    for (peer, peer_id) in &peers {
        let invite = call(
            exec,
            &recovering.devices[0],
            "invite_link",
            json!({"spaceId":space,"targetAccountId":peer_id}),
        )
        .await?;
        call(
            exec,
            &peer.devices[0],
            "redeem_invite",
            json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
        )
        .await?;
        joined_membership(exec, &recovering, peer, peer_id, &space).await?;
    }

    send_round(exec, &recovering_id, &peers, &space, &channel, 0).await?;
    online(exec, &recovering, false).await?;

    // What "Recover data" does after the startup screen turns the unreadable store into a moved
    // source: the store keeps another build's stamp, the folder moves aside, and the fresh folder
    // names it. The next start opens the fresh store and offers the source.
    let slot = exec
        .fleet
        .slot(&recovering.devices[0])
        .ok_or("REC-11 slot missing")?;
    slot.stamp_store(999).await?;
    let moved = slot
        .move_data_aside(&format!("moved-{}", crate::now_ms()))
        .await
        .map_err(|error| format!("move aside: {error}"))?;
    let request = json!({"source": moved});
    slot.write_data_file(
        "salvage-source.json",
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )
    .await
    .map_err(|error| format!("salvage request: {error}"))?;
    let store = format!("{}/hub.redb", slot.bot_data_dir());
    exec.log.write(&json!({
        "event": "coverage_recover_source",
        "store": store,
        "moved": moved,
        "schemaVersion": 999
    }));

    online(exec, &recovering, true).await?;
    poll(
        exec,
        &recovering.devices[0],
        "salvage_status",
        json!({}),
        |value| value["state"] == "available",
    )
    .await?;
    let scanned = call(exec, &recovering.devices[0], "salvage_scan", json!({})).await?;
    if scanned["root_readable"] != true || scanned["root_needs_password"] == true {
        return Err(format!(
            "REC-11 needs the fixture's account key readable without a password: {scanned}"
        ));
    }
    let dm_history = scanned["categories"].as_array().and_then(|categories| {
        categories
            .iter()
            .find(|category| category["key"] == "dm_history")
    });
    if dm_history.is_none_or(|category| category["another_version"] != true) {
        return Err(format!(
            "REC-11 expected the other schema stamp to hide the database categories: {scanned}"
        ));
    }
    let categories = scanned["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|category| category["available"] == true)
        .filter_map(|category| category["key"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    if !categories.iter().any(|category| category == "keys") {
        return Err(format!(
            "REC-11 needs the keys category available to restore the account: {scanned}"
        ));
    }
    exec.log.write(&json!({
        "event": "coverage_recover_scan",
        "categories": categories,
        "status": scanned
    }));

    call(
        exec,
        &recovering.devices[0],
        "salvage_import",
        json!({"categories":categories}),
    )
    .await?;
    send_round(exec, &recovering_id, &peers, &space, &channel, 1).await?;
    let during = crate::nonce::item_nonce(exec.config.seed, "recover-dm-during");
    call(
        exec,
        &peers[0].0.devices[0],
        "send_dm",
        json!({"peer":recovering_id,"text":crate::nonce::item_marker(&during)}),
    )
    .await?;
    send_round(exec, &recovering_id, &peers, &space, &channel, 2).await?;

    let status = poll(
        exec,
        &recovering.devices[0],
        "salvage_status",
        json!({}),
        |value| value["state"] != "importing" && value["state"] != "scanned",
    )
    .await?;
    if status["state"] != "completed" || status["error"].is_string() {
        return Err(format!("REC-11 salvage did not complete: {status}"));
    }
    check_outcomes(&status)?;
    // Every selected category ends done. The only other one that may end is the mailbox note,
    // which imports nothing: a recovered account always reissues its old tickets for the new
    // device (`salvage::with_mailbox_note`), so the import adds it to the selection itself.
    let finished = status["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|category| category["done"] == true)
        .collect::<Vec<_>>();
    let done = finished
        .iter()
        .filter(|category| {
            category["key"]
                .as_str()
                .is_some_and(|key| categories.iter().any(|selected| selected == key))
        })
        .count();
    let unselected = finished
        .iter()
        .filter(|category| {
            category["key"]
                .as_str()
                .is_none_or(|key| !categories.iter().any(|selected| selected == key))
        })
        .filter(|category| !(category["key"] == "mailbox" && category["outcome"] == "noted"))
        .collect::<Vec<_>>();
    if done != categories.len() || !unselected.is_empty() {
        return Err(format!(
            "REC-11 imported {done} of {} selected categories and {} unselected: {status}",
            categories.len(),
            unselected.len()
        ));
    }

    // Reopen as the recovered device: services start from the restored account and rebuild the
    // network, as the app does after the recovery screen finishes.
    online(exec, &recovering, false).await?;
    online(exec, &recovering, true).await?;
    let expected_account = json!(recovering_id);
    let old_device = json!(old_device_id);
    let info = poll(exec, &recovering.devices[0], "info", json!({}), |value| {
        value["accountReady"] == true
            && value["accountId"] == expected_account
            && value["deviceId"] != old_device
            && value["network"] == "ready"
    })
    .await
    .map_err(|error| format!("the recovered device is not a ready new device: {error}"))?;
    exec.log.write(&json!({
        "event": "coverage_recover_device",
        "before": {"accountId": recovering_id, "deviceId": old_device_id},
        "after": info
    }));

    for (index, (peer, peer_id)) in peers.iter().enumerate() {
        let wanted = json!(recovering_id);
        poll(
            exec,
            &peer.devices[0],
            "contacts",
            json!({}),
            move |value| {
                value["contacts"].as_array().is_some_and(|rows| {
                    rows.iter().filter(|row| row["accountId"] == wanted).count() == 1
                        && rows
                            .iter()
                            .any(|row| row["accountId"] == wanted && row["state"] == "accepted")
                })
            },
        )
        .await
        .map_err(|error| {
            format!("{peer_id} did not keep exactly one accepted friend row: {error}")
        })?;
        // The friends category was another version's, so no friend came back from the old
        // folder: each friend that holds the restore grant answers the restore, the person keeps
        // it ("These people answered as your friends", RT-2 fix 3), it re-links, and its re-sync
        // acceptance makes it accepted here again. A DM queues only to a contact shown accepted.
        let answered = json!(peer_id);
        poll(
            exec,
            &recovering.devices[0],
            "restore_answered",
            json!({}),
            move |value| {
                value["friends"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == answered))
            },
        )
        .await
        .map_err(|error| format!("{peer_id} never answered the restore as a friend: {error}"))?;
        call(
            exec,
            &recovering.devices[0],
            "restore_keep",
            json!({"accountId":peer_id}),
        )
        .await?;
        let wanted_peer = json!(peer_id);
        poll(
            exec,
            &recovering.devices[0],
            "contacts",
            json!({}),
            move |value| {
                value["contacts"].as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row["accountId"] == wanted_peer && row["state"] == "accepted")
                })
            },
        )
        .await
        .map_err(|error| {
            format!("the recovered device never showed {peer_id} as an accepted friend: {error}")
        })?;
        let hello = crate::nonce::item_nonce(exec.config.seed, &format!("recover-hello-{index}"));
        call(
            exec,
            &recovering.devices[0],
            "send_dm",
            json!({"peer":peer_id,"text":crate::nonce::item_marker(&hello)}),
        )
        .await?;
        wait_dm(exec, &peer.devices[0], &recovering_id, &hello).await?;
        let evidence = poll(
            exec,
            &peer.devices[0],
            "relationship_lane_evidence",
            json!({"peer":recovering_id}),
            // Every friend here took the recovering account's request, so it holds that
            // account's requests (the re-link's among them), and its lane events only once that
            // account answered one of its own (real network round 6: 0 events, no fork).
            |value| {
                value["events"].as_u64().unwrap_or(0) + value["requests"].as_u64().unwrap_or(0) > 0
            },
        )
        .await?;
        if !evidence["forks"].as_array().is_some_and(Vec::is_empty) {
            return Err(format!(
                "{peer_id} recorded a relationship lane fork for the recovered account: {evidence}"
            ));
        }
    }

    poll(
        exec,
        &recovering.devices[0],
        "dm_count",
        json!({"peer":peers[0].1,"nonce":during}),
        |value| value["count"].as_u64() == Some(1),
    )
    .await
    .map_err(|error| format!("the DM sent during the recovery did not arrive once: {error}"))?;

    let wanted_space = space.clone();
    poll(
        exec,
        &recovering.devices[0],
        "spaces",
        json!({}),
        move |value| {
            value["spaces"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["spaceId"] == wanted_space && row["isMember"] == true)
            })
        },
    )
    .await
    .map_err(|error| format!("the recovered device lost the shared Space: {error}"))?;

    // The web's own push is not in this run; this is the traffic the recovery ran under.
    send_round(exec, &recovering_id, &peers, &space, &channel, 3).await?;
    poll(
        exec,
        &recovering.devices[0],
        "dm_count",
        json!({"peer":peers[0].1,"nonce":during}),
        |value| value["count"].as_u64() == Some(1),
    )
    .await
    .map_err(|error| format!("the DM sent during the recovery later duplicated: {error}"))?;
    Ok(())
}

/// One round of the friends' traffic: a DM to the next friend, a DM to the recovering account and
/// a Space message, each with its own marker.
async fn send_round(
    exec: &Exec,
    recovering_id: &str,
    peers: &[(PlanAccount, String)],
    space: &Value,
    channel: &Value,
    round: u32,
) -> Result<(), String> {
    for (index, (peer, _)) in peers.iter().enumerate() {
        let next = &peers[(index + 1) % peers.len()];
        let label = format!("recover-traffic-{round}-{index}");
        let dm = crate::nonce::item_nonce(exec.config.seed, &format!("{label}-dm"));
        call(
            exec,
            &peer.devices[0],
            "send_dm",
            json!({"peer":next.1,"text":crate::nonce::item_marker(&dm)}),
        )
        .await?;
        let to_recovering =
            crate::nonce::item_nonce(exec.config.seed, &format!("{label}-to-recovering"));
        call(
            exec,
            &peer.devices[0],
            "send_dm",
            json!({"peer":recovering_id,"text":crate::nonce::item_marker(&to_recovering)}),
        )
        .await?;
        let message = crate::nonce::item_nonce(exec.config.seed, &format!("{label}-space"));
        call(
            exec,
            &peer.devices[0],
            "send_space",
            json!({
                "spaceId":space,
                "channelId":channel,
                "text":crate::nonce::item_marker(&message)
            }),
        )
        .await?;
    }
    Ok(())
}

/// Today's status has no per-category outcome field; when the recover-outcome lane adds it, an
/// outcome outside the stable set fails the probe rather than being read as a pass.
fn check_outcomes(status: &Value) -> Result<(), String> {
    for category in status["categories"].as_array().into_iter().flatten() {
        if category["done"] != true {
            continue;
        }
        if let Some(outcome) = category["outcome"].as_str()
            && !matches!(outcome, "imported" | "noted" | "skipped")
        {
            return Err(format!("unstable salvage outcome: {category}"));
        }
    }
    Ok(())
}
