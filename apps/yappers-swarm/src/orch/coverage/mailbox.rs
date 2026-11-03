use super::{call, online, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn mailbox(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let catalog = call(exec, &a.devices[0], "mailbox_catalog", json!({})).await?;
    let stores = catalog["stores"].as_array().ok_or("no stores")?;
    if stores.len() != 2 || stores.iter().any(|s| s["probe"]["ok"] != true) {
        return Err("expected two independently reachable stores".into());
    }
    for round in 0..if exec.config.activity.duration_s <= 150 {
        1
    } else {
        3
    } {
        let deny = if round == 0 {
            json!([])
        } else {
            stores[round - 1]["endpoints"].clone()
        };
        for d in a.devices.iter().chain(&b.devices) {
            call(exec, d, "coverage_deny", json!({"deny":deny})).await?;
        }
        if round > 0 {
            let observed = call(exec, &a.devices[0], "mailbox_catalog", json!({})).await?;
            let probes = observed["stores"].as_array().ok_or("probe missing")?;
            if probes.len() != 2
                || probes[round - 1]["probe"]["ok"] != false
                || probes[2 - round]["probe"]["ok"] != true
            {
                return Err("one-store partition was not demonstrated".into());
            }
        }
        online(exec, &b, false).await?;
        let nonce =
            crate::nonce::item_nonce(exec.config.seed, &format!("coverage-mailbox-{round}"));
        let input = json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)});
        let sent = call(exec, &a.devices[0], "send_dm", input).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        while progress(exec, &a.devices[0], &sent["deliveryId"]).await? != "sent" {
            if tokio::time::Instant::now() >= deadline {
                return Err(
                    "offline message never reached mailbox Sent before sender shutdown".into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        // No online sender can satisfy the receive by direct retry or sibling replay.
        online(exec, &a, false).await?;
        online(exec, &b, true).await?;
        for d in &b.devices {
            call(exec, d, "coverage_deny", json!({"deny":deny})).await?;
            wait_dm(exec, d, &aid, &nonce).await?;
            let expected = if round == 0 { "healthy" } else { "degraded" };
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            loop {
                if call(exec, d, "mailbox_status", json!({})).await?["deliveryHealth"] == expected {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("mailbox health never became {expected}"));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let page = call(exec, d, "dm_page", json!({"peer":aid})).await?;
            let count = page["messages"]
                .as_array()
                .ok_or("no messages")?
                .iter()
                .filter(|m| m["text"].as_str().is_some_and(|t| t.contains(&nonce)))
                .count();
            if count != 1 {
                return Err(format!("round {round}: expected one message, got {count}"));
            }
        }
        online(exec, &a, true).await?;
    }
    for d in a.devices.iter().chain(&b.devices) {
        call(exec, d, "coverage_deny", json!({})).await?;
        let status = call(exec, d, "mailbox_status", json!({})).await?;
        if status["configuredStores"].as_array().map(Vec::len) != Some(2)
            || status["status"] != "configured"
            || status["deliveryHealth"].is_null()
        {
            return Err("mailbox settings did not expose configured two-store health".into());
        }
    }
    Ok(())
}

pub(super) async fn progress(
    exec: &Exec,
    device: &str,
    delivery: &Value,
) -> Result<String, String> {
    let activity = call(exec, device, "dm_activity", json!({})).await?;
    activity["items"]
        .as_array()
        .ok_or("activity missing")?
        .iter()
        .find(|i| i["deliveryId"] == *delivery)
        .and_then(|i| i["localDelivery"]["progress"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| "delivery progress missing".into())
}
pub(super) async fn receipts(exec: &Exec) -> Result<(), String> {
    let (mut a, mut b, mut aid, mut bid) = pair(exec)?;
    if b.devices.len() < 2 {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut aid, &mut bid);
    }
    if b.devices.len() < 2 {
        return Err("read sync requires a paired recipient".into());
    }
    let mut saved = Vec::new();
    let result: Result<(), String> = async {
        for d in a.devices.iter().chain(&b.devices) {
            let old = call(exec, d, "receipt_preferences", json!({"enabled":true})).await?;
            saved.push((d.clone(), old["previous"].clone()));
        }
        for enabled in [true, false]
            .into_iter()
            .take(if exec.config.activity.duration_s <= 150 {
                1
            } else {
                2
            })
        {
            for d in &b.devices {
                call(exec, d, "receipt_preferences", json!({"enabled":enabled})).await?;
            }
            online(exec, &b, false).await?;
            let nonce =
                crate::nonce::item_nonce(exec.config.seed, &format!("coverage-read-{enabled}"));
            let input = json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)});
            let sent = call(exec, &a.devices[0], "send_dm", input).await?;
            let delivery = &sent["deliveryId"];
            let state = progress(exec, &a.devices[0], delivery).await?;
            if !matches!(state.as_str(), "sending" | "sent") {
                return Err("offline recipient was reported delivered/read".into());
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
            while progress(exec, &a.devices[0], delivery).await? != "sent" {
                if tokio::time::Instant::now() >= deadline {
                    return Err("store acceptance never became Sent".into());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            online(exec, &b, true).await?;
            let received = wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
            if enabled {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
                while progress(exec, &a.devices[0], delivery).await? != "delivered" {
                    if tokio::time::Instant::now() >= deadline {
                        return Err("arrival never became Delivered".into());
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            let sibling = exec.fleet.slot(&b.devices[1]).ok_or("sibling missing")?;
            exec.fleet.quit(&sibling, Duration::from_secs(3)).await;
            let input = json!({"peer":aid,"archiveSeq":received["archiveSeq"]});
            call(exec, &b.devices[0], "dm_mark_read", input).await?;
            online(exec, &b, true).await?;
            // Reading local activity does not fetch receipts; desktop's passive
            // backstop is five minutes. Reopen the sender on bounded receive
            // opportunities while the recipient's 5..30s receipt jitter runs.
            // This also observes disabled receipts without a hook or fake push.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(70);
            let mut next_fetch = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                if tokio::time::Instant::now() >= next_fetch && tokio::time::Instant::now() < deadline {
                    online(exec, &a, false).await?;
                    online(exec, &a, true).await?;
                    next_fetch = tokio::time::Instant::now() + Duration::from_secs(10);
                }
                let state = progress(exec, &a.devices[0], delivery).await?;
                if !enabled && matches!(state.as_str(), "delivered" | "read") {
                    return Err("disabled receipts disclosed delivery/read".into());
                }
                let page = call(exec, &b.devices[1], "dm_page", json!({"peer":aid})).await?;
                let own_read = page["readThroughCreatedAtMs"]
                    .as_u64()
                    .is_some_and(|t| received["createdAtMs"].as_u64().is_some_and(|r| t >= r));
                if enabled && state == "read" && own_read {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    if !enabled && own_read {
                        break;
                    }
                    return Err(format!("receipt={state}, own_read={own_read}, received_created={}, sibling_read={}", received["createdAtMs"], page["readThroughCreatedAtMs"]));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        Ok(())
    }
    .await;
    online(exec, &a, true).await?;
    online(exec, &b, true).await?;
    for (device, enabled) in saved {
        let input = json!({"enabled":enabled});
        call(exec, &device, "receipt_preferences", input).await?;
    }
    result
}

/// Complete real ticket/grant work while both publishers can still finish it.
pub(super) async fn confirm_handoff(
    exec: &Exec,
    a: &crate::orch::plan::PlanAccount,
    b: &crate::orch::plan::PlanAccount,
    aid: &str,
    bid: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    let mut next_foreground = tokio::time::Instant::now();
    loop {
        let mut ready = true;
        let mut observations = Vec::new();
        for (account, peer) in [(a, bid), (b, aid)] {
            let v = call(
                exec,
                &account.devices[0],
                "coverage_mailbox_state",
                json!({"peer":peer}),
            )
            .await?;
            ready &= v["sources"]
                .as_array()
                .is_some_and(|sources| sources.iter().any(|s| s["published"] == true))
                && v["peerTicket"]["current"] == true
                && (v["peerTicket"]["ticket"] == true
                    || v["peerTicket"]["recoveredTicket"] == true);
            observations.push(v);
        }
        if ready {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "mailbox capability handoff did not finish: {observations:?}"
            ));
        }
        if tokio::time::Instant::now() >= next_foreground {
            for account in [a, b] {
                call(
                    exec,
                    &account.devices[0],
                    "coverage_foreground_mailbox",
                    json!({}),
                )
                .await?;
            }
            next_foreground = tokio::time::Instant::now() + Duration::from_secs(5);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // A direct receipt cannot stand in for real store custody in this setup.
    for (sender, recipient, peer) in [(a, b, bid), (b, a, aid)] {
        let mut endpoints = Vec::new();
        for device in &recipient.devices {
            if call(exec, device, "info", json!({})).await?["accountReady"] == true {
                endpoints.push(
                    call(exec, device, "fault_endpoint_id", json!({})).await?["endpointId"].clone(),
                );
            }
        }
        call(
            exec,
            &sender.devices[0],
            "coverage_deny",
            json!({"deny":endpoints}),
        )
        .await?;
        let result: Result<(), String> = async {
            let sent = call(
                exec,
                &sender.devices[0],
                "send_dm",
                json!({"peer":peer,"text":format!("coverage mailbox handoff {}",sender.id)}),
            )
            .await?;
            poll(exec, &sender.devices[0], "dm_activity", json!({}), |v| {
                v["items"].as_array().is_some_and(|items| {
                    items.iter().any(|i| {
                        i["deliveryId"] == sent["deliveryId"]
                            && i["localDelivery"]["mailboxStored"] == true
                    })
                })
            })
            .await?;
            Ok(())
        }
        .await;
        let restored = call(exec, &sender.devices[0], "coverage_deny", json!({})).await;
        result?;
        restored?;
    }
    Ok(())
}
