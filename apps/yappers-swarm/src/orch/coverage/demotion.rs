//! Rank 57: a demotion cuts a moderator's concurrent stale moderation.
//!
//! A moderator deletes one message (kept), is demoted by the owner, and races
//! that demotion with a stale delete and ban from its own device. Every member
//! must converge on the observed delete and on both stale actions losing
//! effect; the demoted account stays a member.
use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll};
use crate::orch::{exec::Exec, ledger};
use serde_json::{Value, json};

/// Whether `nonce` reads as deleted, including a lookup that no longer finds
/// the original text after its tombstone.
async fn wait_deleted(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match call(
            exec,
            device,
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
        )
        .await
        {
            Ok(v) if v["content"]["kind"] == "deleted" => return Ok(()),
            Err(code) if code == "nonce_not_found" => return Ok(()),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device}: {nonce} did not settle as deleted"));
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// Whether `nonce` still reads as present (not deleted).
async fn wait_not_deleted(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if let Ok(v) = call(
            exec,
            device,
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
        )
        .await
            && v["content"]["kind"] != "deleted"
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device}: {nonce} was cut by the demotion"));
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _aid, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .get(2)
        .ok_or("rank 57 needs a third account")?;
    let cid = ledger::lock(&exec.ledger)
        .account_id(&c.id)
        .ok_or("third account missing")?;
    let owner = &a.devices[0];
    let moderator = &b.devices[0];
    let third = &c.devices[0];
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let invite = call(
        exec,
        owner,
        "invite_link",
        json!({"spaceId":space,"targetAccountId":cid}),
    )
    .await?;
    call(
        exec,
        third,
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    joined_membership(exec, &a, c, &cid, &space).await?;
    let role = call(
        exec,
        owner,
        "define_role",
        json!({"spaceId":space,
            "name":"coverage moderator",
            "permissions":["ban","delete_others_messages"]}),
    )
    .await?;
    call(
        exec,
        owner,
        "assign_role",
        json!({"spaceId":space,"roleId":role["roleId"],"accountId":bid}),
    )
    .await?;
    // The moderator must learn its role before the observed delete.
    poll(exec, moderator, "members", json!({"spaceId":space}), |v| {
        v["members"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| {
                row["accountId"] == json!(bid)
                    && row["roleIds"]
                        .as_array()
                        .is_some_and(|roles| roles.contains(&role["roleId"]))
            })
        })
    })
    .await?;

    let kept_nonce = crate::nonce::item_nonce(exec.config.seed, "demotion-kept");
    let stale_nonce = crate::nonce::item_nonce(exec.config.seed, "demotion-stale");
    for nonce in [&kept_nonce, &stale_nonce] {
        call(
            exec,
            third,
            "send_space",
            json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(nonce)}),
        )
        .await?;
        poll(
            exec,
            moderator,
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
            |_| true,
        )
        .await?;
    }
    call(
        exec,
        moderator,
        "delete_space",
        json!({"spaceId":space,"channelId":channel,"nonce":kept_nonce}),
    )
    .await?;
    for device in a.devices.iter().chain(&b.devices).chain(&c.devices) {
        wait_deleted(exec, device, &space, &channel, &kept_nonce).await?;
    }

    // The owner's demotion and the moderator's stale actions race.
    let demote = call(
        exec,
        owner,
        "unassign_role",
        json!({"spaceId":space,"roleId":role["roleId"],"accountId":bid}),
    );
    let stale_delete = call(
        exec,
        moderator,
        "delete_space",
        json!({"spaceId":space,"channelId":channel,"nonce":stale_nonce}),
    );
    let stale_ban = call(
        exec,
        moderator,
        "spam_ban",
        json!({"spaceId":space,"accountId":cid}),
    );
    let (demoted, deleted, banned) = tokio::join!(demote, stale_delete, stale_ban);
    demoted?;
    let _ = (deleted, banned);

    // Every device converges: the kept delete stays, the stale delete and ban
    // never take effect, and the demoted account remains a member.
    for device in a.devices.iter().chain(&b.devices).chain(&c.devices) {
        wait_deleted(exec, device, &space, &channel, &kept_nonce).await?;
        wait_not_deleted(exec, device, &space, &channel, &stale_nonce).await?;
        poll(exec, device, "members", json!({"spaceId":space}), |v| {
            v["members"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == json!(cid)))
        })
        .await?;
    }
    exec.log.write(&json!({
        "event":"coverage_demotion",
        "spaceId":space,
        "kept":kept_nonce,
        "stale":stale_nonce,
    }));
    Ok(())
}
