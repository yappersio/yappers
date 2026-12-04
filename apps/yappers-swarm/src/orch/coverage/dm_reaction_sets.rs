//! Coverage 88, `dm-reaction-sets` (2026-12-04, retired-peers D1-01): DM reactions as one
//! latest-state set per reacting account. A has two devices, B one; B sends the message and
//! A reacts from both devices.
//!
//! - **In turn.** A1 adds one emoji, A2 another, A1 takes its first back: after each step all
//!   three devices show the same set, each emoji once.
//! - **At once.** A1 and A2 each add an emoji at the same moment: the three devices converge
//!   on one set that keeps the earlier emoji and at least one of the two new ones.
//! - **Restarted.** A2 and B restart: each comes back showing the converged set.
//!
//! The read-receipt `adopts` link (ext field 6) a device retirement writes is not driven here:
//! it needs the retirement checkpoint (fix/gov-checkpoint, fix/retired-peers), not yet on this
//! branch.

use super::{call, online, pair, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};

/// The reaction set a device shows: every emoji with its count, which must be 1 (A alone
/// reacts).
fn set(message: &Value) -> Option<BTreeSet<String>> {
    let rows = message["reactions"].as_array()?;
    let mut set = BTreeSet::new();
    for row in rows {
        if row["count"] != 1 {
            return None;
        }
        set.insert(row["emoji"].as_str()?.to_owned());
    }
    Some(set)
}

/// Waits until every device of `devices` shows one same set, `accept`ed; answers it.
async fn converged(
    exec: &Exec,
    devices: &[(&str, &str)],
    nonce: &str,
    accept: impl Fn(&BTreeSet<String>) -> bool,
) -> Result<BTreeSet<String>, String> {
    // The app's periodic reaction repair runs every sixty seconds.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let mut seen = Vec::new();
        for (device, peer) in devices {
            let shown = call(
                exec,
                device,
                "dm_find",
                json!({"peer": peer, "nonce": nonce}),
            )
            .await;
            seen.push(shown.ok().as_ref().and_then(set));
        }
        if let Some(Some(first)) = seen.first()
            && seen.iter().all(|other| other.as_ref() == Some(first))
            && accept(first)
        {
            return Ok(first.clone());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("the reaction sets did not converge: {seen:?}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn react(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
    emoji: &str,
    present: bool,
) -> Result<Value, String> {
    call(
        exec,
        device,
        "react_dm",
        json!({"peer": peer, "nonce": nonce, "emoji": emoji, "present": present}),
    )
    .await
}

fn of(emojis: &[&str]) -> BTreeSet<String> {
    emojis.iter().map(|emoji| (*emoji).to_owned()).collect()
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let [a1, a2] = [
        &a.devices[0],
        a.devices.get(1).ok_or("A needs two devices")?,
    ];
    let b1 = &b.devices[0];
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-88");
    call(
        exec,
        b1,
        "send_dm",
        json!({"peer": aid, "text": crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    for device in [a1, a2] {
        wait_dm(exec, device, &bid, &nonce).await?;
    }
    let all = [
        (a1.as_str(), bid.as_str()),
        (a2.as_str(), bid.as_str()),
        (b1.as_str(), aid.as_str()),
    ];

    // In turn.
    react(exec, a1, &bid, &nonce, "👍", true).await?;
    converged(exec, &all, &nonce, |set| *set == of(&["👍"])).await?;
    react(exec, a2, &bid, &nonce, "🎉", true).await?;
    converged(exec, &all, &nonce, |set| *set == of(&["👍", "🎉"])).await?;
    react(exec, a1, &bid, &nonce, "👍", false).await?;
    converged(exec, &all, &nonce, |set| *set == of(&["🎉"])).await?;

    // At once.
    let (first, second) = tokio::join!(
        react(exec, a1, &bid, &nonce, "🔥", true),
        react(exec, a2, &bid, &nonce, "🚀", true),
    );
    first?;
    second?;
    let settled = converged(exec, &all, &nonce, |set| {
        set.contains("🎉") && (set.contains("🔥") || set.contains("🚀"))
    })
    .await?;

    // Restarted.
    let restarted = [&a, &b]
        .into_iter()
        .map(|account| {
            let mut account = account.clone();
            account.devices.retain(|device| device != a1);
            account
        })
        .collect::<Vec<_>>();
    for account in &restarted {
        online(exec, account, false).await?;
    }
    for account in &restarted {
        online(exec, account, true).await?;
    }
    converged(exec, &all, &nonce, |set| *set == settled).await?;
    exec.log.write(&json!({
        "event":"coverage_88",
        "settled":settled.iter().collect::<Vec<_>>(),
    }));
    Ok(())
}
