//! Coverage 95, `personal-sounds` ("My sounds", 2026-12-14): two friends, A and B.
//!
//! A adds a generated tone to A's own library once. Then, in three different calls -- Space X's
//! voice channel (A's Space), Space Y's (B's Space) and a DM call -- A plays that one personal
//! sound and B hears it:
//!
//! - **First play (Space X).** B has no clip: the play is dropped as missing, B's device
//!   fetches the clip by hash from A's device, and A's next play is heard.
//! - **Space Y.** B holds the clip now: A's first play there is heard at once, no new miss.
//! - **DM call.** The same sound plays in a direct call and B hears it.
//!
//! Every step's counters land in the run's report; `soundboard.jsonl` keeps each bot's plays.

use super::{call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

/// How soon a listener hears a play, command round trips included.
const HEAR_WITHIN: Duration = Duration::from_millis(1_500);
/// How long a missing clip may take to arrive by hash.
const FETCH_WITHIN: Duration = Duration::from_secs(30);
/// One spent play comes back in 2 s.
const REFILL: Duration = Duration::from_millis(2_100);

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _aid, bid) = pair(exec)?;
    let (a_dev, b_dev) = (a.devices[0].as_str(), b.devices[0].as_str());

    let added = call(
        exec,
        a_dev,
        "personal_sound_add",
        json!({"name":"Mine","durationMs":900}),
    )
    .await?;
    let hash = added["clipHash"]
        .as_str()
        .ok_or("personal_sound_add answered no clip hash")?
        .to_owned();
    let listed = call(exec, a_dev, "personal_sounds", json!({})).await?;
    if !listed["sounds"].as_array().is_some_and(|sounds| {
        sounds
            .iter()
            .any(|s| s["clipHash"] == hash && s["available"] == true)
    }) {
        return Err(format!("A's library does not list its sound: {listed}"));
    }
    let owner = crate::orch::ledger::lock(&exec.ledger)
        .account_id(&a.id)
        .ok_or("A's account id missing")?;
    let play = json!({"sound":{"kind":"personal","ownerAccountId":owner,"clipHash":hash}});

    // Space X, A's: the first play is missing at B, the clip comes by hash, the next is heard.
    let (space_x, voice_x) = super::soundboard::voice_space(exec, &a, &[&b]).await?;
    join_both(exec, [a_dev, b_dev], &space_x, &voice_x).await?;
    play_until_linked(exec, a_dev, &play).await?;
    within(exec, b_dev, FETCH_WITHIN, |c| {
        c["droppedMissing"].as_u64() >= Some(1)
    })
    .await?;
    let x_missing = counters(exec, b_dev).await?;
    let heard = heard_after_fetch(exec, a_dev, b_dev, &play).await?;
    let x_heard = counters(exec, b_dev).await?;
    tracing::info!(%space_x, %x_missing, %x_heard, "personal sound: Space X");
    leave_both(exec, [a_dev, b_dev]).await?;

    // Space Y, B's: B holds the clip now, so A's first play is heard with no new miss.
    let (space_y, voice_y) = super::soundboard::voice_space(exec, &b, &[&a]).await?;
    join_both(exec, [a_dev, b_dev], &space_y, &voice_y).await?;
    play_until_linked(exec, a_dev, &play).await?;
    within(exec, b_dev, HEAR_WITHIN, |c| c["heard"].as_u64() >= Some(1)).await?;
    let y = counters(exec, b_dev).await?;
    if y["droppedMissing"].as_u64().unwrap_or(0) != 0 {
        return Err(format!("B missed the clip again in Space Y: {y}"));
    }
    tracing::info!(%space_y, %y, heard_in_x = heard, "personal sound: Space Y");
    leave_both(exec, [a_dev, b_dev]).await?;

    // A DM call: the same sound plays there too.
    let start = call(exec, a_dev, "call_start", json!({"peer":bid,"video":false})).await?;
    let id = start["initiation"]["callId"].clone();
    poll(exec, b_dev, "call_state", json!({}), |v| {
        v["call"]["callId"] == id && v["call"]["phase"] == "ringing"
    })
    .await?;
    call(
        exec,
        b_dev,
        "call_accept",
        json!({"callId":id,"video":false}),
    )
    .await?;
    for device in [a_dev, b_dev] {
        poll(exec, device, "call_state", json!({}), |v| {
            v["call"]["callId"] == id && v["call"]["phase"] == "in_call"
        })
        .await?;
    }
    play_until_linked(exec, a_dev, &play).await?;
    within(exec, b_dev, HEAR_WITHIN, |c| c["heard"].as_u64() >= Some(1)).await?;
    let dm = counters(exec, b_dev).await?;
    tracing::info!(%dm, "personal sound: DM call");
    let _ = call(exec, a_dev, "call_hang_up", json!({"callId":id})).await;
    Ok(())
}

async fn join_both(
    exec: &Exec,
    devices: [&str; 2],
    space: &str,
    voice: &str,
) -> Result<(), String> {
    for device in devices {
        call(
            exec,
            device,
            "voice_join",
            json!({"spaceId":space,"channelId":voice}),
        )
        .await?;
    }
    poll(
        exec,
        devices[0],
        "voice_participants",
        json!({"spaceId":space,"channelId":voice}),
        |v| {
            let participants = v["participants"].as_array().map_or(&[][..], Vec::as_slice);
            participants.len() == 2
                && participants
                    .iter()
                    .all(|p| p["isLocal"] == true || p["link"]["state"] == "connected")
        },
    )
    .await
    .map(drop)
}

async fn leave_both(exec: &Exec, devices: [&str; 2]) -> Result<(), String> {
    for device in devices {
        call(exec, device, "voice_leave", json!({})).await?;
    }
    Ok(())
}

/// A plays again until B, whose device fetched the clip meanwhile, hears one; answers how
/// many plays that took.
async fn heard_after_fetch(
    exec: &Exec,
    a_dev: &str,
    b_dev: &str,
    play: &Value,
) -> Result<u64, String> {
    let deadline = tokio::time::Instant::now() + FETCH_WITHIN;
    let mut plays = 0;
    loop {
        tokio::time::sleep(REFILL).await;
        call(exec, a_dev, "soundboard_play_any", play.clone()).await?;
        plays += 1;
        if within(exec, b_dev, HEAR_WITHIN, |c| c["heard"].as_u64() >= Some(1))
            .await
            .is_ok()
        {
            return Ok(plays);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "B never heard the personal sound: {}",
                counters(exec, b_dev).await?
            ));
        }
    }
}

/// A's first play, sent again while the call answers `soundboard_unavailable` (nobody linked
/// yet).
async fn play_until_linked(exec: &Exec, device: &str, play: &Value) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        match call(exec, device, "soundboard_play_any", play.clone()).await {
            Ok(_) => return Ok(()),
            Err(code) if code == "soundboard_unavailable" => {
                if tokio::time::Instant::now() >= deadline {
                    return Err("the first play never reached the call".into());
                }
                tokio::time::sleep(REFILL).await;
            }
            Err(code) => return Err(format!("the first play failed: {code}")),
        }
    }
}

async fn counters(exec: &Exec, device: &str) -> Result<Value, String> {
    let state = call(exec, device, "soundboard_state", json!({})).await?;
    if state["counters"].is_null() {
        return Err(format!("{device} is in no call"));
    }
    Ok(state["counters"].clone())
}

async fn within(
    exec: &Exec,
    device: &str,
    wait: Duration,
    matches: impl Fn(&Value) -> bool,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let counters = counters(exec, device).await?;
        if matches(&counters) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device} did not match in time: {counters}"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
