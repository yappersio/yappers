//! Rank 63 (`--coverage moderation-pack`): a member's timeout and the
//! Space's lockdown between real clients. The owner O runs a Space with
//! member B; C is outside it.
//!
//! 1. O puts B in timeout for a minute: B's honest client refuses to post,
//!    and B still reads what O posts.
//! 2. O lifts the timeout early: B posts again and O reads it.
//! 3. O locks the Space down: O's invite for C is refused.
//! 4. O lifts the lockdown: a fresh invite lets C in.
use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (o, b, _oid, bid) = pair(exec)?;
    let others: Vec<&PlanAccount> = exec
        .plan
        .accounts
        .iter()
        .filter(|account| account.id != o.id && account.id != b.id)
        .collect();
    let Some(c) = others.first() else {
        return Err("the moderation pack probe needs three accounts".into());
    };
    let cid = exec.real_account(&c.id).ok_or("C is not ready")?;
    let owner = &o.devices[0];
    let member = &b.devices[0];
    let seed = exec.config.seed;
    let (space, channel) = space_pair(exec, &o, &b, &bid).await?;

    // 1. A timeout: B may not post, but reads on.
    call(
        exec,
        owner,
        "timeout",
        json!({"spaceId": space, "accountId": bid, "durationMs": 60_000}),
    )
    .await?;
    poll_refused(
        exec,
        member,
        &space,
        &channel,
        seed,
        "timeout-refused",
        true,
    )
    .await?;
    let read = say(exec, owner, &space, &channel, seed, "moderation-pack-read").await?;
    let input = json!({"spaceId": space, "channelId": channel, "nonce": read});
    poll(exec, member, "space_find", input, |v| {
        v["content"]["kind"] == "available"
    })
    .await
    .map_err(|e| format!("B in timeout stopped reading the Space: {e}"))?;

    // 2. Lifted early: B posts again, and O reads it.
    call(
        exec,
        owner,
        "timeout",
        json!({"spaceId": space, "accountId": bid}),
    )
    .await?;
    let back = poll_refused(
        exec,
        member,
        &space,
        &channel,
        seed,
        "timeout-lifted",
        false,
    )
    .await?
    .ok_or("B's post after the lift carried no nonce")?;
    let input = json!({"spaceId": space, "channelId": channel, "nonce": back});
    poll(exec, owner, "space_find", input, |v| {
        v["content"]["kind"] == "available"
    })
    .await
    .map_err(|e| format!("O never read B's post after the lift: {e}"))?;

    // 3. Lockdown: no invite.
    call(
        exec,
        owner,
        "join_guard",
        json!({"spaceId": space, "lockdown": true}),
    )
    .await?;
    let input = json!({"spaceId": space, "targetAccountId": cid});
    if let Ok(invite) = call(exec, owner, "invite_link", input).await {
        return Err(format!("O invited C during the lockdown: {invite}"));
    }

    // 4. Lifted: C joins.
    call(
        exec,
        owner,
        "join_guard",
        json!({"spaceId": space, "lockdown": false}),
    )
    .await?;
    let input = json!({"spaceId": space, "targetAccountId": cid});
    let invite = call(exec, owner, "invite_link", input).await?;
    let input = json!({"linkText": invite["linkText"], "spaceId": space, "joinHistory": "all"});
    call(exec, &c.devices[0], "redeem_invite", input).await?;
    joined_membership(exec, &o, c, &cid, &space).await?;
    Ok(())
}

/// O sends one channel message keyed `key`; answers its nonce.
async fn say(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    seed: u64,
    key: &str,
) -> Result<String, String> {
    let nonce = crate::nonce::item_nonce(seed, key);
    let input = json!({"spaceId": space, "channelId": channel,
        "text": crate::nonce::item_marker(&nonce)});
    call(exec, device, "send_space", input).await?;
    Ok(nonce)
}

/// Tries to post from `device` until the send is refused (`refused`) or
/// goes through; answers the nonce of the post that went through.
async fn poll_refused(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    seed: u64,
    key: &str,
    refused: bool,
) -> Result<Option<String>, String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    for attempt in 0_u32.. {
        let key = format!("{key}-{attempt}");
        let sent = say(exec, device, space, channel, seed, &key).await;
        match (sent, refused) {
            (Err(_), true) => return Ok(None),
            (Ok(nonce), false) => return Ok(Some(nonce)),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{device}: sending was never {}",
                if refused { "refused" } else { "allowed" }
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    unreachable!("the attempt counter is unbounded")
}
