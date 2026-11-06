use super::{call, online, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::Duration;

pub(super) async fn push(
    exec: &Exec,
    gateway: Option<&crate::push::RecordingGateway>,
) -> Result<(), String> {
    if exec.config.network.mailbox != "local" {
        return Err("synthetic_push_local_only".into());
    }
    let gateway = gateway.ok_or("recording gateway missing")?;
    let (a, b, aid, bid) = pair(exec)?;
    // Accepted projection precedes the asynchronous capability exchange. Prove
    // both directions usable before testing offline custody and provider work.
    for (sender, receiver, from, to) in [(&a, &b, &aid, &bid), (&b, &a, &bid, &aid)] {
        let nonce = crate::nonce::item_nonce(
            exec.config.seed,
            &format!("coverage-push-ready-{}", sender.id),
        );
        call(
            exec,
            &sender.devices[0],
            "send_dm",
            json!({"peer":to,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        wait_dm(exec, &receiver.devices[0], from, &nonce).await?;
    }
    // Establish P-only custody while the recipient can still publish the
    // asynchronous contact capabilities. Direct DMs alone do not prove that.
    let mut endpoints = Vec::new();
    for device in &b.devices {
        endpoints
            .push(call(exec, device, "fault_endpoint_id", json!({})).await?["endpointId"].clone());
    }
    call(
        exec,
        &a.devices[0],
        "coverage_deny",
        json!({"deny":endpoints}),
    )
    .await?;
    let warm_nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-push-mailbox-ready");
    let warm = call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":bid,"text":crate::nonce::item_marker(&warm_nonce)}),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut next_fetch = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let activity = call(exec, &a.devices[0], "dm_activity", json!({})).await?;
        if activity["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["deliveryId"] == warm["deliveryId"]
                    && item["localDelivery"]["mailboxStored"] == true
            })
        }) {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "push fixture never obtained mailbox custody: {activity}"
            ));
        }
        if tokio::time::Instant::now() >= next_fetch {
            online(exec, &a, false).await?;
            online(exec, &a, true).await?;
            next_fetch = tokio::time::Instant::now() + Duration::from_secs(10);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    call(exec, &a.devices[0], "coverage_deny", json!({})).await?;
    online(exec, &b, false).await?;
    online(exec, &b, true).await?;
    wait_dm(exec, &b.devices[0], &aid, &warm_nonce).await?;
    for generation in 1..=2 {
        let token = format!("swarm-{}-{}-{generation}", exec.config.seed, b.id);
        if generation == 2 {
            *gateway
                .recorder
                .retry_token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(token.as_bytes().to_vec());
        }
        let input = json!({"token":token});
        call(exec, &b.devices[0], "push_test_register", input).await?;
        online(exec, &b, false).await?;
        let nonce =
            crate::nonce::item_nonce(exec.config.seed, &format!("coverage-wake-{generation}"));
        let input = json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)});
        let sent = call(exec, &a.devices[0], "send_dm", input).await?;
        poll(exec, &a.devices[0], "dm_activity", json!({}), |v| {
            v["items"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["deliveryId"] == sent["deliveryId"]
                        && item["localDelivery"]["progress"] == "sent"
                })
            })
        })
        .await?;
        // m12: the app rereads a message's tick on a `delivery` invalidation. Mailbox custody
        // must publish one, or the sender's screen keeps the clock while the peer is offline.
        poll(
            exec,
            &a.devices[0],
            "delivery_invalidated",
            json!({"deliveryId": sent["deliveryId"]}),
            |v| v["invalidated"] == true,
        )
        .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let attempts = gateway.attempts(token.as_bytes());
            // R5 RATE_LIMITED is explicitly dropped, and RETRY only permits
            // a retry. Do not demand SENT after deliberately injecting RETRY
            // through the unchanged gateway's recipient rate limiter.
            let observed = attempts.iter().any(|(class, sent)| {
                *class == hub_core::push::PushWakeClass::MESSAGE.0 && *sent == (generation == 1)
            });
            if observed {
                exec.log.write(&json!({"event":"coverage_push_attempts",
                    "generation":generation,
                    "attempts":attempts}));
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "mailbox custody confirmed but expected provider outcome absent: generation={generation}, current-token attempts (class, sent)={attempts:?}"
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        online(exec, &b, true).await?;
        call(exec, &b.devices[0], "push_test_wake", json!({})).await?;
        for d in &b.devices {
            wait_dm(exec, d, &aid, &nonce).await?;
        }
        // m12: the sender's one tick ("sent", mailbox custody, checked above) turns into two
        // ("delivered") once the woken receiver fetched the copy and receipted it.
        poll(exec, &a.devices[0], "dm_activity", json!({}), |v| {
            v["items"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["deliveryId"] == sent["deliveryId"]
                        && matches!(
                            item["localDelivery"]["progress"].as_str(),
                            Some("delivered" | "read")
                        )
                })
            })
        })
        .await?;
        exec.log
            .write(&json!({"event":"coverage_push_delivered", "generation":generation}));
        // Duplicate weak wakes must not create a duplicate logical message.
        call(exec, &b.devices[0], "push_test_wake", json!({})).await?;
        let page = call(exec, &b.devices[0], "dm_page", json!({"peer":aid})).await?;
        if page["messages"]
            .as_array()
            .ok_or("messages missing")?
            .iter()
            .filter(|m| m["text"].as_str().is_some_and(|t| t.contains(&nonce)))
            .count()
            != 1
        {
            return Err("duplicate wake duplicated message".into());
        }
    }
    call(exec, &b.devices[0], "push_test_register", json!({})).await?;
    let token = format!("swarm-{}-{}-2", exec.config.seed, b.id);
    let before = gateway.count(token.as_bytes());
    online(exec, &b, false).await?;
    let input = json!({"peer":bid,"text":"coverage wake disabled"});
    let disabled = call(exec, &a.devices[0], "send_dm", input).await?;
    poll(exec, &a.devices[0], "dm_activity", json!({}), |v| {
        v["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["deliveryId"] == disabled["deliveryId"]
                    && item["localDelivery"]["mailboxStored"] == true
            })
        })
    })
    .await?;
    tokio::time::sleep(Duration::from_secs(10)).await;
    online(exec, &b, true).await?;
    if gateway.count(token.as_bytes()) != before {
        return Err("disabled registration was woken".into());
    }
    if exec.config.activity.duration_s > 150 {
        sibling_wake(exec, Some(gateway)).await?;
        call(exec, &a.devices[0], "coverage_push_buckets", json!({})).await?;
    }
    Ok(())
}

pub(super) async fn sibling_wake(
    exec: &Exec,
    gateway: Option<&crate::push::RecordingGateway>,
) -> Result<(), String> {
    if exec.config.network.mailbox != "local" {
        return Err("synthetic_push_local_only".into());
    }
    let gateway = gateway.ok_or("recording gateway missing")?;
    let (a, b, _, bid) = pair(exec)?;
    let (space, channel) = super::spaces::space_pair(exec, &a, &b, &bid).await?;
    let phone = &b.devices[0];
    let desktop = b.devices.get(1).ok_or("desktop sibling missing")?;
    // This message arrives after the sibling's first admission, so catch-up keeps it unread.
    // Read it explicitly before testing a distinct, later wake.
    let prior_nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-sibling-prior-history");
    call(
        exec,
        &a.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,
        "text":crate::nonce::item_marker(&prior_nonce)}),
    )
    .await?;
    let prior = poll(
        exec,
        desktop,
        "space_find",
        json!({"spaceId":space,"channelId":channel,
        "nonce":prior_nonce}),
        |_| true,
    )
    .await?;
    call(exec, desktop, "mark_read", json!({"spaceId":space})).await?;
    poll(
        exec,
        desktop,
        "coverage_sibling_interests",
        json!({"inspect":true}),
        |v| {
            v["reads"].as_array().is_some_and(|reads| {
                reads.iter().any(|r| {
                    r["spaceId"] == space
                        && r["channelId"] == channel
                        && r["createdAtMs"].as_u64().is_some_and(|at| {
                            prior["createdAtMs"]
                                .as_u64()
                                .is_some_and(|created| at >= created)
                        })
                })
            })
        },
    )
    .await?;
    let token = format!("swarm-{}-{}-first-slot", exec.config.seed, b.id);
    call(exec, phone, "push_test_register", json!({"token":token})).await?;
    call(
        exec,
        phone,
        "coverage_sibling_interests",
        json!({"spaceId":space}),
    )
    .await?;
    poll(
        exec,
        desktop,
        "coverage_sibling_interests",
        json!({}),
        |v| v["ready"] == true,
    )
    .await?;
    let before = gateway.count(token.as_bytes());
    let slot = exec.fleet.slot(phone).ok_or("phone missing")?;
    exec.fleet.quit(&slot, Duration::from_secs(3)).await;
    call(
        exec,
        &a.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,
        "text":"coverage first-slot sibling wake"}),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while gateway.count(token.as_bytes()) == before {
        if tokio::time::Instant::now() >= deadline {
            return Err("sibling Space message did not wake the first phone slot".into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    online(exec, &b, true).await?;
    call(exec, phone, "push_test_register", json!({})).await?;
    Ok(())
}
