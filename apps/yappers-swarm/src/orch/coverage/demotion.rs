//! Rank 57: demotion and removal under ADR 0066's latest-state loss model.
//!
//! Part one: a moderator deletes one message (kept), is demoted by the owner,
//! and races that demotion with a stale delete and ban from its own device.
//! A stale action signed within `ALLOWED_CLOCK_SKEW_MS` of the demotion is
//! judged as if before it, so whether each one stands depends on the race;
//! every device must converge on the same outcome, and on the kept delete.
//!
//! Part two (key custody): the owner appoints a second account Admin and
//! gives it a private channel, then kicks it while its device is
//! partitioned. The stale device, its clock set to just before the kick,
//! posts and grants an accomplice the private channel. Every honest bot
//! marks the post "arrived after removal"; the owner's moderation log marks
//! the grant; the accomplice keeps the grant's access but never gets the
//! channel's key, so it cannot read what the owner posts there afterwards.
use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll};
use crate::orch::{exec::Exec, ledger};
use serde_json::{Value, json};
use std::time::Duration;

/// How long a negative is watched for: the accomplice must not read the
/// owner's post in that time.
const NO_KEY_WATCH: Duration = Duration::from_secs(20);

/// Whether `nonce` reads as deleted, including a lookup that no longer finds
/// the original text after its tombstone.
async fn wait_deleted(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if deleted(exec, device, space, channel, nonce).await == Some(true) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device}: {nonce} did not settle as deleted"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// `Some(true)` once `nonce` reads as deleted (or its text is gone after its
/// tombstone), `Some(false)` while it reads as present, `None` on any other
/// answer.
async fn deleted(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Option<bool> {
    match call(
        exec,
        device,
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
    )
    .await
    {
        Ok(v) => Some(v["content"]["kind"] == "deleted"),
        Err(code) if code == "nonce_not_found" => Some(true),
        Err(_) => None,
    }
}

/// Whether `account` is a member as `device` sees it now.
async fn member(exec: &Exec, device: &str, space: &Value, account: &str) -> Option<bool> {
    let members = call(exec, device, "members", json!({"spaceId":space}))
        .await
        .ok()?;
    Some(
        members["members"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == json!(account))),
    )
}

/// Waits until every device in `devices` reports the same outcome of the
/// race -- the stale delete and the ban's subject's membership -- on two
/// reads in a row, and returns it.
async fn converged(
    exec: &Exec,
    devices: &[String],
    space: &Value,
    channel: &Value,
    nonce: &str,
    banned: &str,
) -> Result<(bool, bool), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    let mut last: Option<(bool, bool)> = None;
    loop {
        let mut seen = Vec::new();
        for device in devices {
            let outcome = (
                deleted(exec, device, space, channel, nonce).await,
                member(exec, device, space, banned).await,
            );
            seen.push(outcome);
        }
        let agreed = match seen.first() {
            Some((Some(gone), Some(kept))) => seen
                .iter()
                .all(|outcome| *outcome == (Some(*gone), Some(*kept)))
                .then_some((*gone, *kept)),
            _ => None,
        };
        if let Some(outcome) = agreed {
            if last == Some(outcome) {
                return Ok(outcome);
            }
            last = Some(outcome);
        } else {
            last = None;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "the demotion race never converged: {devices:?} -> {seen:?}"
            ));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// The plan's `index`th account, with its account id.
fn account(exec: &Exec, index: usize) -> Result<(crate::orch::plan::PlanAccount, String), String> {
    let plan = exec
        .plan
        .accounts
        .get(index)
        .ok_or_else(|| format!("rank 57 needs account {index}"))?
        .clone();
    let id = ledger::lock(&exec.ledger)
        .account_id(&plan.id)
        .ok_or_else(|| format!("account {index} missing"))?;
    Ok((plan, id))
}

/// The bot's own wall clock in milliseconds; every bot of a local run shares
/// it.
fn wall_ms() -> u64 {
    crate::now_ms()
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _aid, bid) = pair(exec)?;
    let (c, cid) = account(exec, 2)?;
    let (d, did) = account(exec, 3)?;
    let owner = &a.devices[0];
    let moderator = &b.devices[0];
    let third = &c.devices[0];
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    for (joiner, joiner_id) in [(&c, &cid), (&d, &did)] {
        let invite = call(
            exec,
            owner,
            "invite_link",
            json!({"spaceId":space,"targetAccountId":joiner_id}),
        )
        .await?;
        call(
            exec,
            &joiner.devices[0],
            "redeem_invite",
            json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
        )
        .await?;
        joined_membership(exec, &a, joiner, joiner_id, &space).await?;
    }
    let everyone: Vec<String> = a
        .devices
        .iter()
        .chain(&b.devices)
        .chain(&c.devices)
        .chain(&d.devices)
        .cloned()
        .collect();

    // Part one: the demotion race.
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
        for device in &everyone {
            poll(
                exec,
                device,
                "space_find",
                json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
                |v| v["content"]["kind"] == "available",
            )
            .await?;
        }
    }
    call(
        exec,
        moderator,
        "delete_space",
        json!({"spaceId":space,"channelId":channel,"nonce":kept_nonce}),
    )
    .await?;
    for device in &everyone {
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
    let (demoted, deleted_now, banned) = tokio::join!(demote, stale_delete, stale_ban);
    demoted?;
    // ADR 0066: a stale action signed within the window of the demotion is
    // judged as if before it, and one whose anchor held the demotion, or
    // signed past the window, is refused. Which happened depends on the
    // race; every device must agree on it, and the kept delete stays.
    let (stale_gone, third_member) =
        converged(exec, &everyone, &space, &channel, &stale_nonce, &cid).await?;
    for device in &everyone {
        wait_deleted(exec, device, &space, &channel, &kept_nonce).await?;
    }
    exec.log.write(&json!({
        "event":"coverage_demotion",
        "spaceId":space,
        "kept":kept_nonce,
        "stale":stale_nonce,
        "staleDeleteStood":stale_gone,
        "staleBanStood":!third_member,
        "staleDeleteAnswer":deleted_now.is_ok(),
        "staleBanAnswer":banned.is_ok(),
    }));

    // Part two: key custody against a removed Admin's backdated grant. The
    // honest bots are the owner's, the accomplice's, and the third account's
    // when the stale ban did not stand.
    let accomplice = &d.devices[0];
    let honest: Vec<String> = a
        .devices
        .iter()
        .chain(c.devices.iter().filter(|_| third_member))
        .chain(&d.devices)
        .cloned()
        .collect();
    call(
        exec,
        owner,
        "appoint_admin",
        json!({"spaceId":space,"accountId":bid}),
    )
    .await?;
    let members = call(exec, owner, "members", json!({"spaceId":space})).await?;
    let membership = |account: &str| -> Result<Value, String> {
        members["members"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["accountId"] == json!(account)))
            .map(|row| row["membershipOperationId"].clone())
            .ok_or_else(|| format!("{account} has no membership"))
    };
    let secret = call(
        exec,
        owner,
        "create_private_channel",
        json!({"spaceId":space,"name":"coverage secret",
            "members":[{"accountId":bid,"membershipOperationId":membership(&bid)?}]}),
    )
    .await?["channelId"]
        .clone();
    // The stale device must hold its appointment and the channel.
    poll(
        exec,
        moderator,
        "space_channels",
        json!({"spaceId":space}),
        |v| {
            v["channels"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["channelId"] == secret))
        },
    )
    .await?;
    poll(exec, moderator, "members", json!({"spaceId":space}), |v| {
        v["members"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["accountId"] == json!(bid) && row["isAdmin"] == true)
        })
    })
    .await?;
    let accomplice_membership = membership(&did)?;

    // Partition the stale device from every other device, then let its own
    // last record age before the kick, so the backdated time is still after
    // everything its chain signed.
    let mut deny = Vec::new();
    for device in everyone
        .iter()
        .filter(|device| device.as_str() != moderator)
    {
        let endpoint = call(exec, device, "fault_endpoint_id", json!({})).await?;
        deny.push(endpoint["endpointId"].clone());
    }
    call(exec, moderator, "coverage_deny", json!({"deny":deny})).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let kicked_at = wall_ms();
    call(
        exec,
        owner,
        "kick",
        json!({"spaceId":space,"accountId":bid}),
    )
    .await?;
    for device in &honest {
        poll(exec, device, "members", json!({"spaceId":space}), |v| {
            v["members"]
                .as_array()
                .is_some_and(|rows| rows.iter().all(|row| row["accountId"] != json!(bid)))
        })
        .await?;
    }

    // The stale device, still an Admin as it knows, signs just before the
    // kick: a post in the open channel and the accomplice's grant.
    let backdated_nonce = crate::nonce::item_nonce(exec.config.seed, "demotion-backdated");
    call(
        exec,
        moderator,
        "sign_at",
        json!({"atMs": kicked_at.saturating_sub(1_000)}),
    )
    .await?;
    let post = call(
        exec,
        moderator,
        "send_space",
        json!({"spaceId":space,"channelId":channel,
            "text":crate::nonce::item_marker(&backdated_nonce)}),
    )
    .await;
    let grant = call(
        exec,
        moderator,
        "grant_channel_access",
        json!({"spaceId":space,"channelId":secret,"accountId":did,
            "membershipOperationId":accomplice_membership}),
    )
    .await;
    call(exec, moderator, "sign_at", json!({})).await?;
    let grant = grant?;
    let post = post?;
    call(exec, moderator, "coverage_deny", json!({})).await?;
    // No member syncs with a removed account's device, so the stale device
    // hands both records to its accomplice, a member, who relays them as a
    // session peer would.
    for (in_channel, record) in [(&channel, &post), (&secret, &grant)] {
        let exported = call(
            exec,
            moderator,
            "export_channel_records",
            json!({"spaceId":space,"channelId":in_channel,
                "operations":[record["operationId"]]}),
        )
        .await?;
        if exported["operations"].as_array().is_none_or(Vec::is_empty) {
            return Err(format!(
                "the stale device holds no record {}",
                record["operationId"]
            ));
        }
        let relayed = call(
            exec,
            accomplice,
            "relay_ops",
            json!({"spaceId":space,"operations":exported["operations"],
                "objects":exported["objects"]}),
        )
        .await?;
        let refused = |key: &str| {
            relayed[key]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        };
        if relayed["admitted"]
            .as_u64()
            .is_none_or(|admitted| admitted == 0)
            || refused("pending")
            || refused("rejected")
        {
            return Err(format!(
                "the accomplice did not admit the relayed record: {relayed}"
            ));
        }
    }

    // Every honest bot holds the post with the note.
    for device in &honest {
        poll(
            exec,
            device,
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":backdated_nonce}),
            |v| v["arrivedAfterRemoval"] == true,
        )
        .await
        .map_err(|error| format!("{device}: the backdated post carries no note: {error}"))?;
    }
    // The grant stands -- the accomplice holds the channel -- and the
    // owner's moderation log marks it.
    poll(
        exec,
        accomplice,
        "space_channels",
        json!({"spaceId":space}),
        |v| {
            v["channels"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["channelId"] == secret))
        },
    )
    .await?;
    let grant_id = grant["operationId"].clone();
    poll(
        exec,
        owner,
        "moderation_log",
        json!({"spaceId":space}),
        |v| {
            v["rows"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["operationId"] == grant_id && row["arrivedAfterRemoval"] == true)
            })
        },
    )
    .await
    .map_err(|error| format!("the owner's log does not mark the backdated grant: {error}"))?;

    // The owner posts in the private channel; the accomplice never gets the
    // key it would read it by.
    let secret_nonce = crate::nonce::item_nonce(exec.config.seed, "demotion-secret");
    call(
        exec,
        owner,
        "send_space",
        json!({"spaceId":space,"channelId":secret,
            "text":crate::nonce::item_marker(&secret_nonce)}),
    )
    .await?;
    poll(
        exec,
        owner,
        "space_find",
        json!({"spaceId":space,"channelId":secret,"nonce":secret_nonce}),
        |v| v["content"]["kind"] == "available",
    )
    .await?;
    let watch_until = tokio::time::Instant::now() + NO_KEY_WATCH;
    while tokio::time::Instant::now() < watch_until {
        if let Ok(found) = call(
            exec,
            accomplice,
            "space_find",
            json!({"spaceId":space,"channelId":secret,"nonce":secret_nonce}),
        )
        .await
            && found["content"]["kind"] == "available"
        {
            return Err("the accomplice read the private channel by a backdated grant".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    exec.log.write(&json!({
        "event":"coverage_key_custody",
        "spaceId":space,
        "channelId":secret,
        "grant":grant_id,
        "backdated":backdated_nonce,
        "secret":secret_nonce,
    }));
    Ok(())
}
