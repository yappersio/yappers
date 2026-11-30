//! Rank 72: the clock matrix. B runs two minutes ahead and C two minutes
//! behind while DMs, Space messages, a governance act and a Yapp update
//! cross. Every device must agree on the signed order, the clock notice must
//! name the skew, and a far-future message must wait without wedging its
//! sender.
use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const TIMEOUT: Duration = Duration::from_secs(15 * 60);
const TWO_MINUTES_MS: i64 = 2 * 60 * 1_000;
const THREE_HOURS_MS: i64 = 3 * 60 * 60 * 1_000;
const THIRTY_HOURS_MS: i64 = 30 * 60 * 60 * 1_000;

async fn set_clock(exec: &Exec, device: &str, offset_ms: i64) -> Result<(), String> {
    call(exec, device, "clock_offset", json!({"offsetMs":offset_ms})).await?;
    Ok(())
}

async fn clock_notice(exec: &Exec, device: &str, offset: Option<i64>) -> Result<Value, String> {
    let args = match offset {
        Some(offset) => json!({"offsetMs":offset}),
        None => json!({"offsetMs":null}),
    };
    call(exec, device, "clock_notice", args).await
}

async fn wait_space_stamp(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
    wanted: u64,
) -> Result<(), String> {
    poll(
        exec,
        device,
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
        |value| {
            value["content"]["kind"] == "available" && value["createdAtMs"].as_u64() == Some(wanted)
        },
    )
    .await
    .map(|_| ())
    .map_err(|error| format!("{device} shows a different stamp for {nonce}: {error}"))
}

async fn converge_payloads(
    exec: &Exec,
    devices: &[&str],
    target: &Value,
    expected: &[&str],
) -> Result<(), String> {
    let mut wanted: Vec<&str> = expected.to_vec();
    wanted.sort_unstable();
    for device in devices {
        poll(
            exec,
            device,
            "webxdc_channel_payloads",
            target.clone(),
            |value| {
                value["payloads"].as_array().is_some_and(|payloads| {
                    let mut held: Vec<&str> = payloads.iter().filter_map(Value::as_str).collect();
                    held.sort_unstable();
                    held == wanted
                })
            },
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .iter()
        .find(|account| account.id != a.id && account.id != b.id)
        .ok_or("clock skew grid needs a third account")?;
    let cid = exec.real_account(&c.id).ok_or("third account missing")?;
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let invite = call(
        exec,
        &a.devices[0],
        "invite_link",
        json!({"spaceId":space,"targetAccountId":cid}),
    )
    .await?;
    call(
        exec,
        &c.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    joined_membership(exec, &a, c, &cid, &space).await?;
    let devices = [&a.devices[0], &b.devices[0], &c.devices[0]];
    let device_refs = [
        devices[0].as_str(),
        devices[1].as_str(),
        devices[2].as_str(),
    ];

    set_clock(exec, &b.devices[0], TWO_MINUTES_MS).await?;
    set_clock(exec, &c.devices[0], -TWO_MINUTES_MS).await?;

    // DMs from both skewed devices, and per-sender order on the receiver.
    let mut b_dms = Vec::new();
    let mut c_dms = Vec::new();
    for index in 0..3 {
        let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("clock-dm-b-{index}"));
        call(
            exec,
            &b.devices[0],
            "send_dm",
            json!({"peer":aid,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        wait_dm(exec, &a.devices[0], &bid, &nonce).await?;
        b_dms.push(nonce);
        let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("clock-dm-c-{index}"));
        call(
            exec,
            &c.devices[0],
            "send_dm",
            json!({"peer":aid,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        wait_dm(exec, &a.devices[0], &cid, &nonce).await?;
        c_dms.push(nonce);
    }
    for (peer, nonces) in [(&bid, &b_dms), (&cid, &c_dms)] {
        let page = call(exec, &a.devices[0], "dm_page", json!({"peer":peer})).await?;
        let messages = page["messages"].as_array().ok_or("DM page missing")?;
        let mut last = 0;
        let mut seen = 0;
        for nonce in nonces {
            let stamp = messages
                .iter()
                .find(|message| {
                    message["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(nonce.as_str()))
                })
                .and_then(|message| message["createdAtMs"].as_u64())
                .ok_or_else(|| format!("a skewed DM from {peer} is missing"))?;
            if stamp < last {
                return Err(format!(
                    "a skewed sender's DM order went backwards: {stamp} < {last}"
                ));
            }
            last = stamp;
            seen += 1;
        }
        if seen != nonces.len() {
            return Err("a skewed sender lost a DM".into());
        }
    }

    // Space messages from both skewed senders; every device must show the
    // same signed stamp for each one.
    for (sender, sender_id, label) in [(&b, &bid, "b"), (&c, &cid, "c")] {
        let mut last = 0;
        for index in 0..3 {
            let nonce =
                crate::nonce::item_nonce(exec.config.seed, &format!("clock-space-{label}-{index}"));
            let sent = call(
                exec,
                &sender.devices[0],
                "send_space",
                json!({"spaceId":space,"channelId":channel,
                    "text":crate::nonce::item_marker(&nonce)}),
            )
            .await?;
            let stamp = sent["createdAtMs"]
                .as_u64()
                .ok_or("the Space send has no signed stamp")?;
            if stamp < last {
                return Err(format!("{sender_id}'s Space order went backwards"));
            }
            last = stamp;
            for device in device_refs {
                wait_space_stamp(exec, device, &space, &channel, &nonce, stamp).await?;
            }
        }
    }

    // Governance from the normal-clock owner still reaches both skewed bots.
    let role = call(
        exec,
        &a.devices[0],
        "define_role",
        json!({"spaceId":space,"name":"clock role",
            "permissions":["delete_others_messages"]}),
    )
    .await?;
    call(
        exec,
        &a.devices[0],
        "assign_role",
        json!({"spaceId":space,"roleId":role["roleId"],"accountId":bid}),
    )
    .await?;
    for device in device_refs {
        poll(exec, device, "members", json!({"spaceId":space}), |value| {
            value["members"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["accountId"].as_str() == Some(bid.as_str())
                        && row["roleIds"]
                            .as_array()
                            .is_some_and(|roles| roles.contains(&role["roleId"]))
                })
            })
        })
        .await?;
    }

    // A Yapp updated by both skewed members converges as one payload set.
    let app = call(
        exec,
        &a.devices[0],
        "webxdc_send_channel_app",
        json!({"spaceId":space,"channelId":channel}),
    )
    .await?;
    let operation = app["operationId"].clone();
    let target = json!({"spaceId":space,"channelId":channel,
        "operationId":operation});
    call(
        exec,
        &b.devices[0],
        "webxdc_channel_update",
        json!({"spaceId":space,"channelId":channel,"operationId":operation,
            "payload":"{\"clock\":\"b\"}"}),
    )
    .await?;
    call(
        exec,
        &c.devices[0],
        "webxdc_channel_update",
        json!({"spaceId":space,"channelId":channel,"operationId":operation,
            "payload":"{\"clock\":\"c\"}"}),
    )
    .await?;
    converge_payloads(
        exec,
        &device_refs,
        &target,
        &["{\"clock\":\"b\"}", "{\"clock\":\"c\"}"],
    )
    .await?;

    // The swarm-only server estimate raises the clock notice on exactly the
    // skewed devices.
    let unnotified = clock_notice(exec, &a.devices[0], Some(0)).await?;
    if !unnotified["noticeMs"].is_null() {
        return Err(format!(
            "A raised a clock notice at a zero offset: {unnotified}"
        ));
    }
    let ahead = clock_notice(exec, &b.devices[0], Some(-TWO_MINUTES_MS)).await?;
    if ahead["noticeMs"].as_i64() != Some(-TWO_MINUTES_MS) {
        return Err(format!("B did not raise its clock notice: {ahead}"));
    }
    let behind = clock_notice(exec, &c.devices[0], Some(TWO_MINUTES_MS)).await?;
    if behind["noticeMs"].as_i64() != Some(TWO_MINUTES_MS) {
        return Err(format!("C did not raise its clock notice: {behind}"));
    }
    for device in device_refs {
        let _ = clock_notice(exec, device, None).await?;
    }

    // Far future: the message waits, the sender stays responsive.
    set_clock(exec, &b.devices[0], THIRTY_HOURS_MS).await?;
    let future_nonce = crate::nonce::item_nonce(exec.config.seed, "clock-far-future");
    let far_future = call(
        exec,
        &b.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,
            "text":crate::nonce::item_marker(&future_nonce)}),
    )
    .await;
    // The honest client may hold the record or refuse it locally; either way
    // the receiver must not show it and the sender must not wedge.
    tokio::time::sleep(Duration::from_secs(10)).await;
    if call(
        exec,
        &a.devices[0],
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":future_nonce}),
    )
    .await
    .is_ok()
    {
        return Err("a message from 30 hours ahead was shown before it was due".into());
    }
    let far_future_refused = far_future.is_err();
    let responsive = call(exec, &b.devices[0], "info", json!({})).await?;
    if responsive["accountReady"] != true {
        return Err(format!("the far-future sender wedged: {responsive}"));
    }
    set_clock(exec, &b.devices[0], 0).await?;
    let normal_nonce = crate::nonce::item_nonce(exec.config.seed, "clock-far-future-recovered");
    call(
        exec,
        &b.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,
            "text":crate::nonce::item_marker(&normal_nonce)}),
    )
    .await?;
    poll(
        exec,
        &a.devices[0],
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":normal_nonce}),
        |value| value["content"]["kind"] == "available",
    )
    .await?;

    // Far past: a three-hour-old DM is still admitted, and C keeps working.
    set_clock(exec, &c.devices[0], -THREE_HOURS_MS).await?;
    let past_nonce = crate::nonce::item_nonce(exec.config.seed, "clock-far-past");
    call(
        exec,
        &c.devices[0],
        "send_dm",
        json!({"peer":aid,"text":crate::nonce::item_marker(&past_nonce)}),
    )
    .await?;
    wait_dm(exec, &a.devices[0], &cid, &past_nonce).await?;
    let responsive = call(exec, &c.devices[0], "info", json!({})).await?;
    if responsive["accountReady"] != true {
        return Err(format!("the far-past sender wedged: {responsive}"));
    }
    set_clock(exec, &c.devices[0], 0).await?;

    exec.log.write(&json!({
        "event":"coverage_72_clock_skew_grid",
        "bOffsetMs":TWO_MINUTES_MS,
        "cOffsetMs":-TWO_MINUTES_MS,
        "noticeA":unnotified,
        "noticeB":ahead,
        "noticeC":behind,
        "farFutureRefused":far_future_refused,
        "farFutureRecovered":true,
        "farPastDelivered":true,
    }));
    Ok(())
}
