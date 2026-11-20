//! Coverage 48 (`--coverage ban-invites`): kick and ban between real clients, and the invites a
//! ban must void. The owner O runs a Space with members B and K; C is outside it.
//!
//! 1. O gives B the `invite` permission; B makes an invite for C, and O makes a second invite
//!    for B, both before anything else happens.
//! 2. O kicks K: K's devices leave the Space and never show a message O sends after the kick.
//!    A fresh invite lets K back in, and K then reads O's next message (a kick is not a ban).
//! 3. O bans B: B's devices leave the Space and never show O's later message.
//! 4. B's old invite from O does not bring B back, and B's invite for C does not let C in.
//! 5. A fresh invite from O lets C in, so step 4 failed for the ban and not for C.
use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::time::Duration;

/// How long a voided invite or a removed member is watched before the probe calls it shut out.
const SHUT_OUT: Duration = Duration::from_secs(30);

pub(super) async fn ban_invites(exec: &Exec) -> Result<(), String> {
    let (o, b, _oid, bid) = pair(exec)?;
    let others: Vec<&PlanAccount> = exec
        .plan
        .accounts
        .iter()
        .filter(|account| account.id != o.id && account.id != b.id)
        .collect();
    let [k, c] = others.as_slice() else {
        return Err("the ban probe needs four accounts".into());
    };
    let kid = exec.real_account(&k.id).ok_or("K is not ready")?;
    let cid = exec.real_account(&c.id).ok_or("C is not ready")?;
    let owner = &o.devices[0];
    let seed = exec.config.seed;
    let (space, channel) = space_pair(exec, &o, &b, &bid).await?;
    join(exec, &o, k, &kid, &space, owner).await?;

    // 1. Invites made before the ban.
    let role = call(
        exec,
        owner,
        "define_role",
        json!({"spaceId": space, "name": "inviter", "permissions": ["invite"]}),
    )
    .await?;
    let input = json!({"spaceId": space, "roleId": role["roleId"], "accountId": bid});
    call(exec, owner, "assign_role", input).await?;
    let for_c = poll(
        exec,
        &b.devices[0],
        "invite_link",
        json!({"spaceId": space, "targetAccountId": cid}),
        |v| v["linkText"].is_string(),
    )
    .await
    .map_err(|e| format!("B could not invite after O gave it the permission: {e}"))?;
    let input = json!({"spaceId": space, "targetAccountId": bid});
    let for_b = call(exec, owner, "invite_link", input).await?;

    // 2. A kick removes K until a fresh invite.
    call(
        exec,
        owner,
        "kick",
        json!({"spaceId": space, "accountId": kid}),
    )
    .await?;
    wait_member(exec, k, &space, false).await?;
    let kicked = say(
        exec,
        owner,
        &space,
        &channel,
        seed,
        "ban-invites-after-kick",
    )
    .await?;
    tokio::time::sleep(SHUT_OUT).await;
    never_shown(exec, k, &space, &channel, &kicked).await?;
    join(exec, &o, k, &kid, &space, owner).await?;
    let back = say(exec, owner, &space, &channel, seed, "ban-invites-kick-back").await?;
    for device in &k.devices {
        let input = json!({"spaceId": space, "channelId": channel, "nonce": back});
        poll(exec, device, "space_find", input, |v| {
            v["content"]["kind"] == "available"
        })
        .await
        .map_err(|e| format!("the re-invited K did not read the Space again: {e}"))?;
    }

    // 3. A ban removes B.
    call(
        exec,
        owner,
        "spam_ban",
        json!({"spaceId": space, "accountId": bid}),
    )
    .await?;
    wait_member(exec, &b, &space, false).await?;
    let banned = say(exec, owner, &space, &channel, seed, "ban-invites-after-ban").await?;

    // 4. The invites made before the ban are void.
    let input = json!({"linkText": for_b["linkText"], "spaceId": space, "joinHistory": "all"});
    let b_retry = call(exec, &b.devices[0], "redeem_invite", input).await;
    let input = json!({"linkText": for_c["linkText"], "spaceId": space, "joinHistory": "all"});
    let c_try = call(exec, &c.devices[0], "redeem_invite", input).await;
    exec.log
        .write(&json!({"event": "coverage_ban_invites_redeemed",
        "bannedRetry": format!("{b_retry:?}"), "bannedMembersInvite": format!("{c_try:?}")}));
    tokio::time::sleep(SHUT_OUT).await;
    never_shown(exec, &b, &space, &channel, &banned).await?;
    for (account, id, what) in [(&b, &bid, "B's old invite"), (*c, &cid, "B's invite for C")] {
        if is_member(exec, &account.devices[0], &space).await? {
            return Err(format!("{what} still worked after the ban"));
        }
        let listed = call(exec, owner, "members", json!({"spaceId": space})).await?;
        if listed["members"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == *id))
        {
            return Err(format!("{what} still worked after the ban: {listed}"));
        }
    }

    // 5. C itself can join with a valid invite.
    join(exec, &o, c, &cid, &space, owner).await?;
    Ok(())
}

/// O invites `account` and waits until every device agrees it joined.
async fn join(
    exec: &Exec,
    o: &PlanAccount,
    account: &PlanAccount,
    id: &str,
    space: &Value,
    owner: &str,
) -> Result<(), String> {
    let input = json!({"spaceId": space, "targetAccountId": id});
    let invite = call(exec, owner, "invite_link", input).await?;
    let input = json!({"linkText": invite["linkText"], "spaceId": space, "joinHistory": "all"});
    call(exec, &account.devices[0], "redeem_invite", input).await?;
    joined_membership(exec, o, account, id, space).await?;
    Ok(())
}

/// O sends one channel message keyed `key`; answers its nonce.
async fn say(
    exec: &Exec,
    owner: &str,
    space: &Value,
    channel: &Value,
    seed: u64,
    key: &str,
) -> Result<String, String> {
    let nonce = crate::nonce::item_nonce(seed, key);
    let input = json!({"spaceId": space, "channelId": channel,
        "text": crate::nonce::item_marker(&nonce)});
    call(exec, owner, "send_space", input).await?;
    Ok(nonce)
}

async fn is_member(exec: &Exec, device: &str, space: &Value) -> Result<bool, String> {
    let listed = call(exec, device, "spaces", json!({})).await?;
    Ok(listed["spaces"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["spaceId"] == *space && row["isMember"] == true)
    }))
}

/// Waits until every device of `account` is (`member`) or is not a member of `space`.
async fn wait_member(
    exec: &Exec,
    account: &PlanAccount,
    space: &Value,
    member: bool,
) -> Result<(), String> {
    for device in &account.devices {
        poll(exec, device, "spaces", json!({}), |v| {
            v["spaces"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["spaceId"] == *space && row["isMember"] == true)
                    == member
            })
        })
        .await
        .map_err(|e| format!("{device} membership never became {member}: {e}"))?;
    }
    Ok(())
}

/// Fails when a device of `account` reads the channel message carrying `nonce`.
async fn never_shown(
    exec: &Exec,
    account: &PlanAccount,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    for device in &account.devices {
        let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
        if let Ok(found) = call(exec, device, "space_find", input).await
            && found["content"]["kind"] == "available"
        {
            return Err(format!(
                "{device} read a message sent after it was removed: {found}"
            ));
        }
    }
    Ok(())
}
