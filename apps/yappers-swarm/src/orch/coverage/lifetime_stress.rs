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

fn median(mut values: Vec<u64>) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    values[values.len() / 2]
}

fn median_slice(values: &[u64]) -> u64 {
    median(values.to_vec())
}

/// Work, not wall time: the first and last ten cycles' medians may differ
/// by at most 2x. A zero first median permits only zero later work.
pub(super) fn work_is_linear(work: &[u64]) -> bool {
    if work.len() < 20 {
        return true;
    }
    let first = median_slice(&work[..10]);
    let last = median_slice(&work[work.len() - 10..]);
    if first == 0 {
        last == 0
    } else {
        last <= first.saturating_mul(2)
    }
}

async fn relationship_work(exec: &Exec, device: &str) -> Result<u64, String> {
    Ok(
        call(exec, device, "coverage_relationship_events", json!({})).await?["events"]
            .as_u64()
            .unwrap_or(0),
    )
}

async fn pair_work(exec: &Exec, a: &str, b: &str) -> Result<u64, String> {
    Ok(relationship_work(exec, a).await? + relationship_work(exec, b).await?)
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

async fn wait_not_friends(
    exec: &Exec,
    device: &str,
    peer: &str,
    budget: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if contact_state(exec, device, peer).await?.as_deref() != Some("accepted") {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device} still shows {peer} as accepted"));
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
    let mut failures = Vec::new();

    let mut device_work = Vec::new();
    let mut device_ms = Vec::new();
    let mut last_generation = 0_u64;
    for cycle in 0..DEVICE_CYCLES {
        let started = Instant::now();
        let before = relationship_work(exec, &a.devices[0]).await?;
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
        let after = relationship_work(exec, &a.devices[0]).await?;
        device_work.push(after.saturating_sub(before));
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
    let mut friend_work = Vec::new();
    let mut friend_ms = Vec::new();
    let mut accepted = 0_usize;
    let mut first_refusal = None;
    for cycle in 0..FRIEND_CYCLES {
        let started = Instant::now();
        let before = pair_work(exec, &a.devices[0], &b.devices[0]).await?;
        let outcome: Result<(), String> = async {
            call(exec, &a.devices[0], "unfriend", json!({"peer":bid})).await?;
            wait_not_friends(exec, &a.devices[0], &bid, Duration::from_secs(10)).await?;
            wait_not_friends(exec, &b.devices[0], &aid, Duration::from_secs(10)).await?;
            call(
                exec,
                &a.devices[0],
                "request_friend",
                json!({"kind":"permanent","code":code,"displayName":a.display_name,
                    "expectedAccountId":bid}),
            )
            .await?;
            call(exec, &b.devices[0], "accept_friend", json!({"peer":aid})).await?;
            wait_contact_state(
                exec,
                &a.devices[0],
                &bid,
                "accepted",
                Duration::from_secs(10),
            )
            .await?;
            wait_contact_state(
                exec,
                &b.devices[0],
                &aid,
                "accepted",
                Duration::from_secs(10),
            )
            .await
        }
        .await;
        let after = pair_work(exec, &a.devices[0], &b.devices[0]).await?;
        friend_work.push(after.saturating_sub(before));
        match outcome {
            Ok(()) => {
                accepted += 1;
                friend_ms.push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            }
            Err(error) => {
                first_refusal = Some(format!("cycle {cycle}: {error}"));
                break;
            }
        }
    }
    let mut final_friends = contact_state(exec, &a.devices[0], &bid).await?.as_deref()
        == Some("accepted")
        && contact_state(exec, &b.devices[0], &aid).await?.as_deref() == Some("accepted");
    if !final_friends {
        let remade: Result<(), String> = async {
            wait_not_friends(exec, &a.devices[0], &bid, Duration::from_secs(10)).await?;
            wait_not_friends(exec, &b.devices[0], &aid, Duration::from_secs(10)).await?;
            call(
                exec,
                &a.devices[0],
                "request_friend",
                json!({"kind":"permanent","code":code,"displayName":a.display_name,
                    "expectedAccountId":bid}),
            )
            .await?;
            call(exec, &b.devices[0], "accept_friend", json!({"peer":aid})).await?;
            wait_contact_state(
                exec,
                &a.devices[0],
                &bid,
                "accepted",
                Duration::from_secs(10),
            )
            .await?;
            wait_contact_state(
                exec,
                &b.devices[0],
                &aid,
                "accepted",
                Duration::from_secs(10),
            )
            .await
        }
        .await;
        final_friends = remade.is_ok()
            && contact_state(exec, &a.devices[0], &bid).await?.as_deref() == Some("accepted")
            && contact_state(exec, &b.devices[0], &aid).await?.as_deref() == Some("accepted");
        if !final_friends {
            failures.push(format!(
                "the final friend remake did not end accepted on both sides: {remade:?}"
            ));
        }
    }
    if let Some(error) = first_refusal.as_ref() {
        failures.push(format!("a friend cycle was refused: {error}"));
    }
    if !final_friends {
        failures.push("the friend pair was left inconsistent".to_owned());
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
    if strangers < 4_096 {
        return Err(format!(
            "HUB_SWARM_LIFETIME_STRANGERS={strangers} cannot fill the 4096 window"
        ));
    }
    let burst = load::burst(
        exec,
        &spill,
        &a.devices[0],
        &aid,
        strangers,
        "lifetime-stranger",
    )
    .await;
    let pending = poll(
        exec,
        &a.devices[0],
        "coverage_pending_friend_requests",
        json!({}),
        |value| value["pending"].as_u64() == Some(4_096),
    )
    .await?["pending"]
        .as_u64()
        .unwrap_or(0);
    if pending != 4_096 {
        return Err(format!(
            "the pending window held {pending}, not exactly 4096, after {} stranger requests ({} sent)",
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

    let device_linear = work_is_linear(&device_work);
    let friend_linear = work_is_linear(&friend_work);
    let evidence_events = evidence["events"].as_u64().unwrap_or(0);
    exec.log.write(&json!({
        "event":"coverage_71_lifetime",
        "deviceCycles":DEVICE_CYCLES,
        "lastDeviceGeneration":last_generation,
        "deviceWork":device_work,
        "deviceMedianMs":median(device_ms.clone()),
        "deviceLinearWork":device_linear,
        "friendCycles":FRIEND_CYCLES,
        "friendAccepted":accepted,
        "friendWork":friend_work,
        "firstRefusal":first_refusal,
        "friendMedianMs":median(friend_ms.clone()),
        "friendLinearWork":friend_linear,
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
        failures.push("no friend/unfriend cycle completed".to_owned());
    }
    if !device_linear || !friend_linear {
        failures.push("the lifetime cycle work is not roughly linear".into());
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::work_is_linear;

    #[test]
    fn work_linearity_compares_medians_and_includes_zero_work_cycles() {
        assert!(work_is_linear(&[2_u64; 40]));
        let mut slow = vec![2_u64; 40];
        for value in slow.iter_mut().rev().take(10) {
            *value = 5;
        }
        assert!(!work_is_linear(&slow));
        assert!(work_is_linear(&[0; 40]));
        assert!(!work_is_linear(
            &[0_u64; 10].into_iter().chain([3; 30]).collect::<Vec<_>>()
        ));
    }
}
