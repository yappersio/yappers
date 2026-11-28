//! Rank 67 (`--coverage dm-poke`): the opt-in, live-only poke between real
//! clients.
//!
//! 1. Off (the default): the sender's Poke is refused locally and the receiver
//!    sees nothing.
//! 2. The receiver republishes its profile with pokes on. The sender learns the
//!    flag from the profile card it already fetches; one poke arrives as an
//!    event.
//! 3. A scripted modified client floods fresh pokes: the receiver's per-friend
//!    bucket caps delivery and auto-mutes the flooder.
//! 4. With the receiver offline the sender reports no live connection, and the
//!    receiver sees nothing new when it returns (no offline queue).
//! 5. After the friendship ends, the modified client's poke is dropped by the
//!    accepted-contact admission and changes nothing.
use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let sender = &a.devices[0];
    let receiver = &b.devices[0];

    // 1. Off means no poke at all.
    let off = call(exec, sender, "send_poke", json!({"peer": bid})).await;
    if off.is_ok() {
        return Err(format!("a poke was sent while the friend was off: {off:?}"));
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
    let sent = call(exec, sender, "send_poke", json!({"peer": bid})).await?;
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

    // 3. A modified client's burst: delivered once, dropped often, then muted.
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
    let capped = poll(exec, receiver, "poke_stats", json!({"peer": aid}), |v| {
        v["dropped"].as_u64().unwrap_or(0) > 0 && v["autoMuted"] == true
    })
    .await?;
    if capped["autoMuted"] != true {
        return Err(format!("the flood was not auto-muted: {capped}"));
    }
    if capped["delivered"].as_u64().unwrap_or(0) > 6 {
        return Err(format!(
            "the receiver delivered too many flood pokes: {capped}"
        ));
    }

    // 4. Offline leaves no queue: the receiver's counts do not move after it returns.
    online(exec, &b, false).await?;
    let offline = call(exec, sender, "send_poke", json!({"peer": bid})).await?;
    if offline["outcome"] != "no_live_connection" {
        return Err(format!("an offline poke did not fail locally: {offline}"));
    }
    online(exec, &b, true).await?;
    let after = stats_of(exec, receiver, &aid).await?;
    if after["delivered"].as_u64().unwrap_or(0) != capped["delivered"].as_u64().unwrap_or(0) {
        return Err(format!("an offline poke was queued: {capped} -> {after}"));
    }

    // 5. A non-friend's forced poke changes nothing on the receiver.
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
