//! Rank 67 (`--coverage dm-poke`): the opt-in, live-only poke between real
//! clients.
//!
//! 1. Off (the default): the opt-in is symmetric (a sender pokes only while its
//!    own profile accepts pokes too), so the sender's Poke is refused locally as
//!    `self_off`, writes no frame, and the receiver sees nothing. With the
//!    sender's own opt-in on and the receiver still off it is refused as
//!    `peer_does_not_accept`, again with nothing sent.
//! 2. The receiver republishes its profile with pokes on. The sender learns the
//!    flag from the profile card it already fetches; one poke arrives as an
//!    event.
//! 3. A scripted modified client floods fresh pokes right after the accepted one:
//!    the receiver's pre-authority check drops every one inside the friend's
//!    30-second cooldown before any authority work and without touching its
//!    per-friend state (`DmPokeRegistry::precheck`, since the admission hardening
//!    784c23e8b: the claimed sender is not verified yet, so counting its drops
//!    would let a forger get a friend auto-muted). Nothing more is delivered.
//! 4. With the receiver offline the sender reports no live connection, and the
//!    receiver sees nothing new when it returns (no offline queue).
//! 5. After the friendship ends, the modified client's poke is dropped by the
//!    accepted-contact admission and changes nothing.
use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

/// How soon after the accepted poke the flood must start: inside the receiver's 30-second
/// per-friend cooldown (hub-app `dm_poke::SEND_COOLDOWN`), with room for the burst itself.
const FLOOD_WITHIN: Duration = Duration::from_secs(20);

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let sender = &a.devices[0];
    let receiver = &b.devices[0];

    // 1. Off means no poke at all: refused before any frame, first for the sender's own
    // opt-in, then, with it on, for the receiver's.
    let off = call(exec, sender, "send_poke", json!({"peer": bid})).await?;
    if off["outcome"] != "self_off" {
        return Err(format!("a poke was sent while both were off: {off}"));
    }
    call(exec, sender, "poke_accept", json!({"enabled": true})).await?;
    let peer_off = call(exec, sender, "send_poke", json!({"peer": bid})).await?;
    if peer_off["outcome"] != "peer_does_not_accept" {
        return Err(format!(
            "a poke was sent while the friend was off: {peer_off}"
        ));
    }
    let stats = stats_of(exec, receiver, &aid).await?;
    if stats["delivered"].as_u64().unwrap_or(0) != 0 {
        return Err(format!("a poke arrived while off: {stats}"));
    }

    // 2. On: the flag rides the ordinary profile card, then one poke lands.
    call(exec, receiver, "poke_accept", json!({"enabled": true})).await?;
    poll(exec, sender, "contacts", json!({}), |v| {
        v["contacts"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| {
                row["accountId"] == bid
                    && row["state"] == "accepted"
                    && row["profile"]["acceptsPokes"] == true
            })
        })
    })
    .await?;
    // A poke rides a live DM connection only, and the friend channel closes after 30 s
    // idle (`CONNECTION_IDLE_TIMEOUT`), longer than the card took to arrive: the sender
    // writes to its friend first, as a person pokes from a chat in use, until its Poke is
    // offered (`poke_state.online`).
    live_channel(exec, sender, &bid, "accepted").await?;
    let sent = call(exec, sender, "send_poke", json!({"peer": bid})).await?;
    let accepted_at = std::time::Instant::now();
    if sent["outcome"] != "written" {
        return Err(format!("the first accepted poke did not go out: {sent}"));
    }
    let delivered = poll(exec, receiver, "poke_stats", json!({"peer": aid}), |v| {
        v["delivered"].as_u64().unwrap_or(0) >= 1
    })
    .await?;
    if delivered["delivered"].as_u64().unwrap_or(0) != 1 {
        return Err(format!(
            "the receiver did not show exactly one poke: {delivered}"
        ));
    }

    // 3. A modified client's burst inside the cooldown: nothing more delivered, no state.
    live_channel(exec, sender, &bid, "flood").await?;
    if accepted_at.elapsed() >= FLOOD_WITHIN {
        return Err(format!(
            "the flood started {}s after the accepted poke, past the cooldown it probes",
            accepted_at.elapsed().as_secs()
        ));
    }
    let flood = call(
        exec,
        sender,
        "poke_flood",
        json!({"peer": bid, "count": 30}),
    )
    .await?;
    if flood["written"].as_u64().unwrap_or(0) == 0 {
        return Err(format!("the scripted client wrote no poke: {flood}"));
    }
    // Every flooded poke is answered (the stream ends) once the receiver judged it.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let capped = stats_of(exec, receiver, &aid).await?;
    if capped["delivered"] != delivered["delivered"] {
        return Err(format!(
            "a flood inside the cooldown delivered more pokes: {delivered} -> {capped}"
        ));
    }
    if capped["dropped"].as_u64().unwrap_or(0) != 0 || capped["autoMuted"] == true {
        return Err(format!(
            "unverified flooded pokes changed the friend's poke state: {capped}"
        ));
    }

    // 4. Offline leaves no queue: the receiver's counts do not move after it returns.
    // The sender's own 30-second cooldown since the accepted poke is judged before the
    // connection (`dm_poke::send`): wait it out, so the refusal seen is the missing connection.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while call(exec, sender, "poke_state", json!({"peer": bid})).await?["cooldownMs"]
        .as_u64()
        .unwrap_or(0)
        > 0
    {
        if tokio::time::Instant::now() >= deadline {
            return Err("the sender's poke cooldown never ended".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    online(exec, &b, false).await?;
    let offline = call(exec, sender, "send_poke", json!({"peer": bid})).await?;
    if offline["outcome"] != "no_live_connection" {
        return Err(format!("an offline poke did not fail locally: {offline}"));
    }
    online(exec, &b, true).await?;
    // The receiver's counts live in its process, which the restart began afresh: a queued
    // poke would be the only one it counts.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after = stats_of(exec, receiver, &aid).await?;
    if after["delivered"].as_u64().unwrap_or(0) != 0 {
        return Err(format!("an offline poke was queued: {capped} -> {after}"));
    }

    // 5. A non-friend's forced poke changes nothing on the receiver.
    // The scripted client also pokes over a live connection only: open one while still
    // friends, then the receiver ends the friendship.
    live_channel(exec, sender, &bid, "forced").await?;
    call(exec, receiver, "unfriend", json!({"peer": aid})).await?;
    poll(exec, receiver, "contacts", json!({}), |v| {
        v["contacts"].as_array().is_some_and(|rows| {
            !rows
                .iter()
                .any(|row| row["accountId"] == aid && row["state"] == "accepted")
        })
    })
    .await?;
    let before = stats_of(exec, receiver, &aid).await?;
    let forced = call(
        exec,
        sender,
        "poke_forced",
        json!({"peer": bid, "atMs": unix_now_ms()}),
    )
    .await?;
    if forced["outcome"] != "written" {
        return Err(format!(
            "the modified client could not reach the receiver: {forced}"
        ));
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = stats_of(exec, receiver, &aid).await?;
    if after != before {
        return Err(format!(
            "a non-friend's poke changed receiver state: {before} -> {after}"
        ));
    }
    Ok(())
}

/// Opens `device`'s live DM connection to `peer` with an ordinary message and waits until
/// its Poke action sees it (`poke_state.online`).
async fn live_channel(exec: &Exec, device: &str, peer: &str, step: &str) -> Result<(), String> {
    let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("dm-poke-live-{step}"));
    call(
        exec,
        device,
        "send_dm",
        json!({"peer": peer, "text": crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    poll(exec, device, "poke_state", json!({"peer": peer}), |v| {
        v["online"] == true
    })
    .await
    .map(|_| ())
}

async fn stats_of(exec: &Exec, device: &str, peer: &str) -> Result<Value, String> {
    call(exec, device, "poke_stats", json!({"peer": peer})).await
}

fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |value| {
            u64::try_from(value.as_millis()).unwrap_or(u64::MAX).max(1)
        })
}
