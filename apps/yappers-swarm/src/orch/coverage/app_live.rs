//! `--coverage app-live` (rank 58): Yapps realtime in group and Space text channels over the
//! real network (`hub_app`'s `scoped_room::app_live`), the watch-together path.
//!
//! 1. A five-member group: the first member sends a Yapp, all five open it and join its live
//!    session; 200 frames from the first reach the other four, in order; the median and worst
//!    latency and the loss are logged (`coverage_app_live`).
//! 2. A Space text channel with every fixture account as a member: `HUB_SWARM_APP_LIVE_DEVICES`
//!    of them (default 12) join; each sends a burst, and every frame reaches every other live
//!    device, at a median under one second. One member views the channel without joining and is
//!    handed no frame at all (its sessions' count stays zero).
//! 3. One live member is in a voice call of another channel the whole time.
//! 4. A hostile member turns its own bucket off and sends far over budget: every other device
//!    drops what is over, and the room stays live for an honest frame after it.
//!
//! The fixture's size is `HUB_SWARM_APP_LIVE_ACCOUNTS` (default 14), so a run on the swarm's
//! hosts can put 300 members in the Space and 12 or 50 live devices in it. Sender and receiver
//! stamp frames with their own wall clocks: latency is within the hosts' clock skew.

use super::{call, call_within, poll, spaces};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

/// The fixture's account count.
pub(super) fn fixture_accounts() -> usize {
    std::env::var("HUB_SWARM_APP_LIVE_ACCOUNTS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(14)
        .max(6)
}

/// How many devices join the Space channel's live session.
fn live_devices(accounts: usize) -> usize {
    std::env::var("HUB_SWARM_APP_LIVE_DEVICES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(12)
        .clamp(3, accounts - 2)
}

/// The hostile switch (`hub_app::swarm_hooks::SKIP_REALTIME_BUCKET`).
const SKIP_REALTIME_BUCKET: u64 = 1 << 3;

/// One sender's frames as one receiver holds them: sequence and latency, in arrival order.
fn frames_of(received: &Value, tag: &str) -> Vec<(u64, i64)> {
    received["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|frame| {
            let name = frame[0].as_str()?;
            let at = frame[1].as_i64()?;
            let mut parts = name.split(':');
            if parts.next()? != tag {
                return None;
            }
            let sequence = parts.next()?.parse().ok()?;
            let sent: i64 = parts.next()?.parse().ok()?;
            Some((sequence, at - sent))
        })
        .collect()
}

fn median(values: &mut [i64]) -> i64 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

async fn received(exec: &Exec, account: &PlanAccount) -> Result<Value, String> {
    call(exec, &account.devices[0], "webxdc_live_received", json!({})).await
}

/// Every account of `accounts` holds the Yapp `target` names, and joins its live session.
async fn join_all(exec: &Exec, accounts: &[&PlanAccount], target: &Value) -> Result<(), String> {
    for account in accounts {
        poll(
            exec,
            &account.devices[0],
            "webxdc_channel_payloads",
            target.clone(),
            |v| v["payloads"].is_array(),
        )
        .await?;
        call(
            exec,
            &account.devices[0],
            "webxdc_live_join",
            target.clone(),
        )
        .await?;
    }
    Ok(())
}

/// Sends warm-up frames from `sender` until every other account of `accounts` received one:
/// the sessions' live notices and the cover's dials settle first.
async fn warm_up(
    exec: &Exec,
    sender: &PlanAccount,
    accounts: &[&PlanAccount],
) -> Result<(), String> {
    let tag = format!("warm-{}", sender.id);
    for _ in 0..60 {
        call(
            exec,
            &sender.devices[0],
            "webxdc_live_burst",
            json!({"tag":tag,"count":1}),
        )
        .await?;
        let mut everyone = true;
        for account in accounts.iter().filter(|account| account.id != sender.id) {
            everyone &= !frames_of(&received(exec, account).await?, &tag).is_empty();
        }
        if everyone {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(format!(
        "{}'s warm-up frame never reached every live device",
        sender.id
    ))
}

/// What every receiver of `accounts` holds of `sender`'s burst `tag` of `count` frames: the
/// latencies, and the frames lost; an out-of-order or repeated frame is an error.
async fn measure(
    exec: &Exec,
    sender: &PlanAccount,
    accounts: &[&PlanAccount],
    tag: &str,
    count: u64,
) -> Result<(Vec<i64>, u64), String> {
    let mut latencies = Vec::new();
    let mut lost = 0;
    for account in accounts.iter().filter(|account| account.id != sender.id) {
        let frames = frames_of(&received(exec, account).await?, tag);
        if frames.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(format!("{} got {tag} out of order or twice", account.id));
        }
        lost += count.saturating_sub(frames.len() as u64);
        latencies.extend(frames.iter().map(|(_, latency)| *latency));
    }
    Ok((latencies, lost))
}

fn report(exec: &Exec, phase: &str, devices: usize, latencies: &mut [i64], lost: u64, total: u64) {
    let samples = latencies.len();
    let median_ms = median(latencies);
    let worst_ms = latencies.iter().copied().max().unwrap_or(0);
    exec.log.write(&json!({"event":"coverage_app_live",
        "phase":phase,
        "liveDevices":devices,
        "samples":samples,
        "medianMs":median_ms,
        "worstMs":worst_ms,
        "lost":lost,
        "expected":total}));
}

async fn group_phase(exec: &Exec, members: &[&PlanAccount]) -> Result<(), String> {
    let owner = members[0];
    let ids: Vec<String> = members[1..]
        .iter()
        .map(|account| exec.real_account(&account.id).ok_or("account not ready"))
        .collect::<Result<_, _>>()?;
    let input = json!({"name":"coverage watch party","members":ids});
    let made = call(exec, &owner.devices[0], "group_create", input).await?;
    let group = made["group"]["groupId"].clone();
    let channel = made["group"]["textChannelId"].clone();
    for (index, account) in members[1..].iter().enumerate() {
        if made["invitations"][index]["failed"] != false {
            return Err("group invitation failed".into());
        }
        let input = json!({"linkText":made["invitations"][index]["linkText"],
            "spaceId":group,
            "joinHistory":"all"});
        call(exec, &account.devices[0], "redeem_invite", input).await?;
    }
    let count = members.len();
    for account in members {
        poll(
            exec,
            &account.devices[0],
            "group_info",
            json!({"groupId":group}),
            |v| v["memberCount"] == count && v["syncing"] == false,
        )
        .await?;
    }
    let sent = call(
        exec,
        &owner.devices[0],
        "webxdc_send_channel_app",
        json!({"spaceId":group,"channelId":channel}),
    )
    .await?;
    let target = json!({"spaceId":group,"channelId":channel,"operationId":sent["operationId"]});
    join_all(exec, members, &target).await?;
    warm_up(exec, owner, members).await?;
    let frames = 200;
    // 20 ms apart: a 50 Hz stream, far faster than a watch-together page's 1 Hz beat.
    call_within(
        exec,
        &owner.devices[0],
        "webxdc_live_burst",
        json!({"tag":"group","count":frames,"intervalMs":20,"bytes":120}),
        Duration::from_secs(120),
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let (mut latencies, lost) = measure(exec, owner, members, "group", frames).await?;
    let total = frames * (count as u64 - 1);
    report(exec, "group", count, &mut latencies, lost, total);
    if lost * 100 > total {
        return Err(format!("the group lost {lost} of {total} frames"));
    }
    if median(&mut latencies) >= 1_000 {
        return Err("the group's median frame latency is a second or more".into());
    }
    for account in members {
        call(exec, &account.devices[0], "webxdc_live_leave", json!({})).await?;
    }
    Ok(())
}

async fn space_phase(exec: &Exec, accounts: &[&PlanAccount]) -> Result<(), String> {
    let owner = accounts[0];
    let created = call(
        exec,
        &owner.devices[0],
        "create_space",
        json!({"name":"coverage live space"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let channel = created["channels"][0]["channelId"].clone();
    let voice = created["voiceChannels"][0]["channelId"].clone();
    for account in &accounts[1..] {
        let id = exec.real_account(&account.id).ok_or("account not ready")?;
        let input = json!({"spaceId":space,"targetAccountId":id});
        let invite = call(exec, &owner.devices[0], "invite_link", input).await?;
        let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
        call(exec, &account.devices[0], "redeem_invite", input).await?;
        spaces::joined_membership(exec, owner, account, &id, &space).await?;
    }
    let sent = call(
        exec,
        &owner.devices[0],
        "webxdc_send_channel_app",
        json!({"spaceId":space,"channelId":channel}),
    )
    .await?;
    let target = json!({"spaceId":space,"channelId":channel,"operationId":sent["operationId"]});
    let devices = live_devices(accounts.len());
    let live: Vec<&PlanAccount> = accounts[..devices].to_vec();
    let viewer = accounts[devices];
    let hostile = accounts[devices + 1];

    // 3. One live member stays in a call of another channel the whole time.
    if !voice.is_null() {
        call(
            exec,
            &live[1].devices[0],
            "voice_join",
            json!({"spaceId":space,"channelId":voice}),
        )
        .await?;
    }
    join_all(exec, &live, &target).await?;
    // The viewer opens the channel and the Yapp, without joining.
    poll(
        exec,
        &viewer.devices[0],
        "webxdc_channel_payloads",
        target.clone(),
        |v| v["payloads"].is_array(),
    )
    .await?;
    let seen_before = received(exec, viewer).await?["seen"].as_u64().unwrap_or(0);
    for sender in &live {
        warm_up(exec, sender, &live).await?;
    }

    // 2. Every live device sends a burst; each frame reaches every other live device.
    let frames = 20;
    for sender in &live {
        call_within(
            exec,
            &sender.devices[0],
            "webxdc_live_burst",
            json!({"tag":format!("space-{}", sender.id),"count":frames,"intervalMs":50,"bytes":120}),
            Duration::from_secs(60),
        )
        .await?;
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut latencies = Vec::new();
    let mut lost = 0;
    let mut per_sender = BTreeMap::new();
    for sender in &live {
        let (mut got, missing) =
            measure(exec, sender, &live, &format!("space-{}", sender.id), frames).await?;
        per_sender.insert(
            sender.id.clone(),
            json!({"median":median(&mut got),"lost":missing}),
        );
        latencies.extend(got);
        lost += missing;
    }
    let total = frames * (devices as u64) * (devices as u64 - 1);
    exec.log
        .write(&json!({"event":"coverage_app_live_senders","senders":per_sender}));
    report(exec, "space", devices, &mut latencies, lost, total);
    if lost * 100 > total {
        return Err(format!("the Space lost {lost} of {total} frames"));
    }
    if median(&mut latencies) >= 1_000 {
        return Err("the Space's median frame latency is a second or more".into());
    }
    let seen_after = received(exec, viewer).await?["seen"].as_u64().unwrap_or(0);
    if seen_after != seen_before {
        return Err(format!(
            "a viewer that never joined was handed {} live frames",
            seen_after - seen_before
        ));
    }

    // 4. A hostile member sends far over its budget: everyone drops what is over.
    join_all(exec, &[hostile], &target).await?;
    let mut with_hostile = live.clone();
    with_hostile.push(hostile);
    warm_up(exec, hostile, &with_hostile).await?;
    call(
        exec,
        &hostile.devices[0],
        "spam_modified_client",
        json!({"flags":SKIP_REALTIME_BUCKET}),
    )
    .await?;
    // 64 frames of 15,000 bytes at once: 960,000 bytes against a 128 KiB burst.
    let flood = 64;
    call_within(
        exec,
        &hostile.devices[0],
        "webxdc_live_burst",
        json!({"tag":"flood","count":flood,"intervalMs":0,"bytes":15_000}),
        Duration::from_secs(60),
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    for account in &live {
        let taken = frames_of(&received(exec, account).await?, "flood").len();
        // The burst and a few seconds' refill at most: well under the flood.
        if taken > 20 {
            return Err(format!("{} took {taken} of a hostile flood", account.id));
        }
    }
    let after = "after-flood";
    call(
        exec,
        &live[0].devices[0],
        "webxdc_live_burst",
        json!({"tag":after,"count":1}),
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    for account in &live[1..] {
        if frames_of(&received(exec, account).await?, after).is_empty() {
            return Err(format!(
                "{} lost the room after a hostile flood",
                account.id
            ));
        }
    }
    call(
        exec,
        &hostile.devices[0],
        "spam_modified_client",
        json!({"flags":0}),
    )
    .await?;
    for account in &with_hostile {
        call(exec, &account.devices[0], "webxdc_live_leave", json!({})).await?;
    }
    if !voice.is_null() {
        call(exec, &live[1].devices[0], "voice_leave", json!({})).await?;
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let accounts: Vec<&PlanAccount> = exec
        .plan
        .accounts
        .iter()
        .filter(|account| !exec.plan.deferred_accounts.contains(&account.id))
        .collect();
    if accounts.len() < 6 {
        return Err("app-live needs at least six accounts".into());
    }
    group_phase(exec, &accounts[..5]).await?;
    space_phase(exec, &accounts).await
}
