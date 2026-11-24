//! Coverage 53: a skewed bot clock. A +10 minute bot's revocation still ends
//! trust, its grant is refused as far future, rolling its clock back does not
//! revive an old replayed grant, and DMs between a +3 and a -3 minute bot
//! deliver and keep each sender's order.

use super::{call, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

const TEN_MINUTES_MS: i64 = 10 * 60 * 1_000;

async fn buddy(exec: &Exec, device: &str, peer: &str) -> Result<Option<Value>, String> {
    let status = call(exec, device, "backup_status", json!({})).await?;
    Ok(status["buddies"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["accountId"] == peer)
        .cloned())
}

async fn wait_trusts_back(
    exec: &Exec,
    device: &str,
    peer: &str,
    wanted: bool,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let row = buddy(exec, device, peer).await?;
        if row.as_ref().is_some_and(|row| row["trustsBack"] == wanted) {
            return Ok(row.unwrap_or(Value::Null));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "backup trust with {peer} never read trustsBack={wanted}: {row:?}"
            ));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = super::pair(exec)?;
    for device in [&a.devices[0], &b.devices[0]] {
        call(exec, device, "backup_enable", json!({})).await?;
    }
    // A normal-clock mutual trust first, so the fast-clock statement has one
    // to beat and B still has a reason to meet A after its revocation.
    call(
        exec,
        &a.devices[0],
        "backup_trust",
        json!({"accountId":aid,"peers":[bid]}),
    )
    .await?;
    call(
        exec,
        &b.devices[0],
        "backup_trust",
        json!({"accountId":bid,"peers":[aid]}),
    )
    .await?;
    wait_trusts_back(exec, &a.devices[0], &bid, true).await?;
    let old_grant = call(
        exec,
        &b.devices[0],
        "backup_trust_statement",
        json!({"peer":aid}),
    )
    .await?;

    call(
        exec,
        &b.devices[0],
        "clock_offset",
        json!({"offsetMs":TEN_MINUTES_MS}),
    )
    .await?;
    call(
        exec,
        &b.devices[0],
        "backup_untrust",
        json!({"accountId":bid,"peers":[aid]}),
    )
    .await?;
    let b_after_revoke = call(
        exec,
        &b.devices[0],
        "backup_trust_standing",
        json!({"peer":aid}),
    )
    .await?;
    exec.log.write(&json!({
        "event": "coverage_53_revoke_local",
        "standing": b_after_revoke,
    }));
    // Force the meeting the runtime would otherwise schedule.
    call(exec, &b.devices[0], "backup_wake", json!({})).await?;
    let revoked = wait_trusts_back(exec, &a.devices[0], &bid, false).await?;
    let revoked_sequence = call(
        exec,
        &a.devices[0],
        "backup_trust_standing",
        json!({"peer":bid}),
    )
    .await?["peer"]["sequence"]
        .clone();

    // A fresh grant from the fast clock is beyond A's allowed skew.
    call(
        exec,
        &b.devices[0],
        "backup_trust",
        json!({"accountId":bid,"peers":[aid]}),
    )
    .await?;
    // Wake the backup runtime into a meeting; an offer refused for its
    // ahead clock does not change the trust statement this checks.
    let _ = call(exec, &b.devices[0], "backup_now", json!({"accountId":bid})).await;
    let own_after_fast_grant = call(
        exec,
        &b.devices[0],
        "backup_trust_standing",
        json!({"peer":aid}),
    )
    .await?;
    if own_after_fast_grant["own"]["granted"] != true {
        return Err(format!(
            "the +10 minute bot did not sign a grant: {own_after_fast_grant}"
        ));
    }
    tokio::time::sleep(Duration::from_secs(12)).await;
    let after_fast_grant = call(
        exec,
        &a.devices[0],
        "backup_trust_standing",
        json!({"peer":bid}),
    )
    .await?;
    if after_fast_grant["peer"]["granted"] != false {
        return Err(format!(
            "a +10 minute grant was accepted: {after_fast_grant}"
        ));
    }
    if after_fast_grant["peer"]["sequence"] != revoked_sequence {
        return Err(format!(
            "the refused grant changed the held statement: {after_fast_grant}"
        ));
    }

    // Clock back, then the old grant arrives again: it cannot revive trust.
    call(exec, &b.devices[0], "clock_offset", json!({"offsetMs":0})).await?;
    let replay = call(
        exec,
        &a.devices[0],
        "backup_trust_replay",
        json!({"statement":old_grant["statement"],"receivedAtMs":crate::now_ms()}),
    )
    .await?;
    if !replay["outcome"]
        .as_str()
        .is_some_and(|outcome| outcome.contains("Stale"))
    {
        return Err(format!("the replayed old grant was not stale: {replay}"));
    }
    let after_replay = call(
        exec,
        &a.devices[0],
        "backup_trust_standing",
        json!({"peer":bid}),
    )
    .await?;
    if after_replay["peer"]["granted"] != false {
        return Err(format!(
            "the replayed old grant revived trust: {after_replay}"
        ));
    }

    // DMs between a +3 and a -3 minute clock.
    call(
        exec,
        &a.devices[0],
        "clock_offset",
        json!({"offsetMs":3 * 60 * 1_000}),
    )
    .await?;
    call(
        exec,
        &b.devices[0],
        "clock_offset",
        json!({"offsetMs":-3 * 60 * 1_000}),
    )
    .await?;
    let mut a_nonces = Vec::new();
    let mut b_nonces = Vec::new();
    let mut first_a_delay_ms = 0;
    for index in 0..3 {
        let a_nonce =
            crate::nonce::item_nonce(exec.config.seed, &format!("coverage-skew-a-{index}"));
        call(
            exec,
            &a.devices[0],
            "send_dm",
            json!({"peer":bid,"text":crate::nonce::item_marker(&a_nonce)}),
        )
        .await?;
        let started = std::time::Instant::now();
        // OR-12 holds a peer DM written more than ALLOWED_CLOCK_SKEW_MS
        // ahead of this device's clock until it is due. A +3/-3 pair is a
        // six-minute relative skew, so the first row appears when the
        // receiver's clock catches up.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
        loop {
            if call(
                exec,
                &b.devices[0],
                "dm_find",
                json!({"peer":aid,"nonce":a_nonce}),
            )
            .await
            .is_ok()
            {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "the +3 minute DM never became due on the -3 minute receiver: {a_nonce}"
                ));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if index == 0 {
            first_a_delay_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        }
        a_nonces.push(a_nonce);
        let b_nonce =
            crate::nonce::item_nonce(exec.config.seed, &format!("coverage-skew-b-{index}"));
        call(
            exec,
            &b.devices[0],
            "send_dm",
            json!({"peer":aid,"text":crate::nonce::item_marker(&b_nonce)}),
        )
        .await?;
        wait_dm(exec, &a.devices[0], &bid, &b_nonce).await?;
        b_nonces.push(b_nonce);
    }
    let page = call(exec, &a.devices[0], "dm_page", json!({"peer":bid})).await?;
    let messages = page["messages"].as_array().ok_or("DM page")?;
    let created = |nonce: &str| -> Option<u64> {
        messages
            .iter()
            .find(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(nonce))
            })
            .and_then(|message| message["createdAtMs"].as_u64())
    };
    let b_stamps: Vec<u64> = b_nonces.iter().filter_map(|nonce| created(nonce)).collect();
    if b_stamps.len() != b_nonces.len() {
        return Err("a skewed DM is missing from the page".into());
    }
    if !b_stamps.windows(2).all(|pair| pair[0] <= pair[1]) {
        return Err(format!("a sender's DM order is not sane: {b_stamps:?}"));
    }
    // A's own messages from B's page are the other direction.
    let page_b = call(exec, &b.devices[0], "dm_page", json!({"peer":aid})).await?;
    let messages_b = page_b["messages"].as_array().ok_or("DM page B")?;
    let stamps_a: Vec<u64> = a_nonces
        .iter()
        .filter_map(|nonce| {
            messages_b
                .iter()
                .find(|message| {
                    message["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(nonce))
                })
                .and_then(|message| message["createdAtMs"].as_u64())
        })
        .collect();
    if stamps_a.len() != a_nonces.len() || !stamps_a.windows(2).all(|pair| pair[0] <= pair[1]) {
        return Err(format!("A's skewed DM order is not sane: {stamps_a:?}"));
    }
    for device in [&a.devices[0], &b.devices[0]] {
        call(exec, device, "clock_offset", json!({"offsetMs":0})).await?;
    }

    exec.log.write(&json!({
        "event": "coverage_53_clock_skew",
        "revocationAccepted": revoked,
        "revokedSequence": revoked_sequence,
        "fastGrantHeld": after_fast_grant,
        "replay": replay,
        "afterReplay": after_replay,
        "aStamps": stamps_a,
        "bStamps": b_stamps,
        "firstADeliveryDelayMs": first_a_delay_ms,
    }));
    Ok(())
}
