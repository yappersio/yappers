//! Rank 71: lifetime stress past the old bounds. One spare device is paired
//! and removed 66 times (past 2x the 32-device bound), one friendship is
//! ended and remade 130 times (past 2x the 64-event lane bound), and 4,200
//! fresh strangers ask to be A's friend (past the 4,096 pending window).
//! A real friend is added after the flood. The rank fails on a wedge, a lane
//! fork or superlinear cycle cost; a refusal at the current 64-event lane
//! bound is recorded and the account-health checks still run.
use super::{call, call_within, load, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::{Duration, Instant};

pub(super) const TIMEOUT: Duration = Duration::from_secs(4 * 60 * 60);
const DEVICE_CYCLES: usize = 66;
const FRIEND_CYCLES: usize = 130;
const STRANGERS: usize = 4_200;

fn roughly_linear(millis: &[u64]) -> bool {
    if millis.len() < 20 {
        return true;
    }
    let first: u64 = millis.iter().take(10).sum();
    let last: u64 = millis.iter().rev().take(10).sum();
    last <= first.saturating_mul(5).saturating_add(60_000)
}

fn median(mut millis: Vec<u64>) -> u64 {
    if millis.is_empty() {
        return 0;
    }
    millis.sort_unstable();
    millis[millis.len() / 2]
}

async fn wait_revoked(exec: &Exec, device: &str) -> Result<(), String> {
    poll(exec, device, "info", json!({}), |value| {
        value["devices"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["isLocal"] == true && row["status"] == "revoked")
        })
    })
    .await
    .map(|_| ())
    .map_err(|error| format!("{device} never showed its removal: {error}"))
}

async fn contact_state(exec: &Exec, device: &str, peer: &str) -> Result<Option<String>, String> {
    let contacts = call(exec, device, "contacts", json!({})).await?;
    Ok(contacts["contacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["accountId"].as_str() == Some(peer))
        .and_then(|row| row["state"].as_str())
        .map(str::to_owned))
}

async fn wait_contact_state(
    exec: &Exec,
    device: &str,
    peer: &str,
    wanted: &str,
    budget: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if contact_state(exec, device, peer).await?.as_deref() == Some(wanted) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device} never showed {peer} as {wanted}"));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

pub(super) async fn run(exec: &std::sync::Arc<Exec>) -> Result<(), String> {
    let a = &exec.plan.accounts[0];
    let b = &exec.plan.accounts[1];
    let c = &exec.plan.accounts[2];
    let aid = exec.real_account(&a.id).ok_or("A missing")?;
    let bid = exec.real_account(&b.id).ok_or("B missing")?;
    let cid = exec.real_account(&c.id).ok_or("C missing")?;
    let spare = a
        .devices
        .get(1)
        .cloned()
        .ok_or("lifetime stress needs A's spare device")?;

    let mut device_ms = Vec::new();
    let mut last_generation = 0_u64;
    for cycle in 0..DEVICE_CYCLES {
        let started = Instant::now();
        load::restart_blank(exec, &spare).await?;
        exec.pair(a, &a.devices[0], &spare, Some(&aid)).await;
        let pairing_error = crate::orch::ledger::lock(&exec.ledger)
            .pairings
            .iter()
            .rev()
            .find(|pairing| pairing.account == a.id && pairing.device == spare)
            .and_then(|pairing| pairing.error.clone());
        if let Some(error) = pairing_error {
            return Err(format!("device pairing cycle {cycle} failed: {error}"));
        }
        let info = call(exec, &spare, "info", json!({})).await?;
        let device_id = info["deviceId"].clone();
        let generation = info["deviceGeneration"].as_u64().unwrap_or(0);
        if device_id.is_null() || generation == 0 {
            return Err(format!(
                "cycle {cycle}: the paired device has no identity: {info}"
            ));
        }
        call(
            exec,
            &a.devices[0],
            "remove_devices",
            json!({"devices":[{"deviceId":device_id,"deviceGeneration":generation}]}),
        )
        .await?;
        wait_revoked(exec, &spare).await?;
        last_generation = generation;
        device_ms.push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    }
    if last_generation <= 64 {
        return Err(format!(
            "only device generation {last_generation} was reached after {DEVICE_CYCLES} cycles"
        ));
    }

    let code = call(
        exec,
        &b.devices[0],
        "friend_code",
        json!({"kind":"permanent"}),
    )
    .await?["code"]
        .as_str()
        .ok_or("B has no permanent code")?
        .to_owned();
    let mut friend_ms = Vec::new();
    let mut accepted = 0_usize;
    let mut refused = 0_usize;
    let mut first_refusal = None;
    for cycle in 0..FRIEND_CYCLES {
        let started = Instant::now();
        let _ = call(exec, &a.devices[0], "unfriend", json!({"peer":bid})).await;
        let requested = call(
            exec,
            &a.devices[0],
            "request_friend",
            json!({"kind":"permanent","code":code,"displayName":a.display_name,
                "expectedAccountId":bid}),
        )
        .await;
        let outcome = match requested {
            Ok(_) => match call(exec, &b.devices[0], "accept_friend", json!({"peer":aid})).await {
                Ok(_) => {
                    let budget = Duration::from_secs(10);
                    let a_state = wait_contact_state(exec, &a.devices[0], &bid, "accepted", budget)
                        .await
                        .err();
                    let b_state = wait_contact_state(exec, &b.devices[0], &aid, "accepted", budget)
                        .await
                        .err();
                    if a_state.is_none() && b_state.is_none() {
                        accepted += 1;
                        friend_ms
                            .push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                        Ok(())
                    } else {
                        Err(format!(
                            "contacts did not converge: A {a_state:?}, B {b_state:?}"
                        ))
                    }
                }
                Err(error) => Err(format!("accept: {error}")),
            },
            Err(error) => Err(format!("request: {error}")),
        };
        if let Err(error) = outcome {
            refused += 1;
            first_refusal.get_or_insert_with(|| format!("cycle {cycle}: {error}"));
        }
        // Every cycle starts from no friendship, whether the remake worked
        // or the lane bound refused it.
        let _ = call(exec, &a.devices[0], "unfriend", json!({"peer":bid})).await;
        let _ = call(exec, &b.devices[0], "unfriend", json!({"peer":aid})).await;
    }
    let evidence = call(
        exec,
        &b.devices[0],
        "relationship_lane_evidence",
        json!({"peer":aid}),
    )
    .await?;
    if evidence["forks"]
        .as_array()
        .is_some_and(|forks| !forks.is_empty())
    {
        return Err(format!("the relationship lane forked: {evidence}"));
    }

    let spill = exec
        .plan
        .accounts
        .iter()
        .skip(3)
        .take(load::SLOTS)
        .map(|account| {
            account
                .devices
                .first()
                .cloned()
                .ok_or("stranger slot has no device")
        })
        .collect::<Result<Vec<_>, _>>()?;
    if spill.len() != load::SLOTS {
        return Err(format!("the fixture has {} stranger slots", spill.len()));
    }
    let strangers = load::count("HUB_SWARM_LIFETIME_STRANGERS", STRANGERS);
    let burst = load::burst(
        exec,
        &spill,
        &a.devices[0],
        &aid,
        strangers,
        "lifetime-stranger",
    )
    .await;
    let pending = call_within(
        exec,
        &a.devices[0],
        "coverage_pending_friend_requests",
        json!({}),
        Duration::from_secs(180),
    )
    .await?["pending"]
        .as_u64()
        .unwrap_or(0);
    if pending < 4_096 {
        return Err(format!(
            "the pending window held {pending}, below 4096, after {} stranger requests ({} sent)",
            burst.attempted, burst.sent
        ));
    }

    // A real friend after the flood: the stranger fleet must not close A.
    let code = call(
        exec,
        &a.devices[0],
        "friend_code",
        json!({"kind":"permanent"}),
    )
    .await?["code"]
        .as_str()
        .ok_or("A has no fresh code")?
        .to_owned();
    call_within(
        exec,
        &c.devices[0],
        "request_friend",
        json!({"kind":"permanent","code":code,"displayName":c.display_name,
            "expectedAccountId":aid}),
        Duration::from_secs(180),
    )
    .await?;
    poll(exec, &a.devices[0], "contacts", json!({}), |value| {
        value["contacts"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| {
                row["accountId"].as_str() == Some(cid.as_str())
                    && matches!(row["state"].as_str(), Some("pending" | "accepted"))
            })
        })
    })
    .await?;
    call(exec, &a.devices[0], "accept_friend", json!({"peer":cid})).await?;
    for (device, peer) in [(&a.devices[0], &cid), (&c.devices[0], &aid)] {
        poll(exec, device, "contacts", json!({}), |value| {
            value["contacts"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["accountId"].as_str() == Some(peer.as_str()) && row["state"] == "accepted"
                })
            })
        })
        .await?;
    }

    // The account still works in both directions after every bound was
    // crossed.
    let direct = crate::nonce::item_nonce(exec.config.seed, "lifetime-health-in");
    call(
        exec,
        &c.devices[0],
        "send_dm",
        json!({"peer":aid,"text":crate::nonce::item_marker(&direct)}),
    )
    .await?;
    wait_dm(exec, &a.devices[0], &cid, &direct).await?;
    let outward = crate::nonce::item_nonce(exec.config.seed, "lifetime-health-out");
    call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":cid,"text":crate::nonce::item_marker(&outward)}),
    )
    .await?;
    wait_dm(exec, &c.devices[0], &aid, &outward).await?;

    let device_linear = roughly_linear(&device_ms);
    let friend_linear = roughly_linear(&friend_ms);
    let evidence_events = evidence["events"].as_u64().unwrap_or(0);
    exec.log.write(&json!({
        "event":"coverage_71_lifetime",
        "deviceCycles":DEVICE_CYCLES,
        "lastDeviceGeneration":last_generation,
        "deviceMedianMs":median(device_ms.clone()),
        "deviceLinear":device_linear,
        "friendCycles":FRIEND_CYCLES,
        "friendAccepted":accepted,
        "friendRefused":refused,
        "firstRefusal":first_refusal,
        "friendMedianMs":median(friend_ms.clone()),
        "friendLinear":friend_linear,
        "laneEvents":evidence_events,
        "laneForks":evidence["forks"],
        "strangerAttempted":burst.attempted,
        "strangerSent":burst.sent,
        "strangerFailed":burst.failed,
        "strangerErrors":burst.errors,
        "strangerElapsedMs":burst.elapsed_ms,
        "pending":pending,
        "realFriendAccepted":true,
    }));
    if accepted == 0 {
        return Err("no friend/unfriend cycle completed".into());
    }
    if !device_linear || !friend_linear {
        return Err("the lifetime cycle cost is not roughly linear".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::roughly_linear;

    #[test]
    fn linear_cost_rejects_a_late_slowdown() {
        let flat = vec![1_000_u64; 40];
        assert!(roughly_linear(&flat));
        let mut slow = flat.clone();
        for value in slow.iter_mut().rev().take(10) {
            *value = 20_000;
        }
        assert!(!roughly_linear(&slow));
        assert!(roughly_linear(&[1_000; 10]));
    }
}
