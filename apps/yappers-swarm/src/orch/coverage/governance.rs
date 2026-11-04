use super::hidden;
use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn governance(exec: &Exec) -> Result<(), String> {
    let (mut a, mut b, mut aid, mut bid) = pair(exec)?;
    if b.devices.len() < 2 {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut aid, &mut bid);
    }
    if b.devices.len() < 2 {
        return Err("hidden Space probe needs a paired member".into());
    }
    super::history::from_grant(exec, &a, &b, &bid).await?;
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let owner = &a.devices[0];
    let member = &b.devices[0];
    let input = json!({"spaceId":space});
    poll(exec, member, "space_channels", input, |v| {
        v["channels"].as_array().is_some_and(|r| !r.is_empty())
    })
    .await?;
    permissions(exec, owner, member, &space, &channel, &bid).await?;
    pins(exec, &a, &b, &space, &channel).await?;
    moderation(exec, owner, member, &space, &channel).await?;
    let incarnation = membership(exec, &space).await?;
    hidden::hidden(exec, &space, &incarnation).await
}

async fn permissions(
    exec: &Exec,
    owner: &str,
    member: &str,
    space: &Value,
    channel: &Value,
    bid: &str,
) -> Result<(), String> {
    // Permission denial must be a product rejection, not a transport timeout.
    let prune = json!({"spaceId":space,
        "channelIds":[channel],
        "beforeMs":crate::now_ms(),
        "keepPinned":true});
    if call(exec, member, "prune", prune.clone())
        .await
        .err()
        .as_deref()
        != Some("scoped_rejected")
    {
        return Err("plain member could prune, or refusal was not authorization".into());
    }
    let input = json!({"spaceId":space,
        "name":"reviewer",
        "permissions":["manage_channels",
        "delete_others_messages"]});
    let role = call(exec, owner, "define_role", input).await?;
    let input = json!({"spaceId":space,"roleId":role["roleId"],"accountId":bid});
    call(exec, owner, "assign_role", input).await?;
    poll(exec, member, "prune", prune.clone(), |_| true).await?;
    let input = json!({"spaceId":space,"roleId":role["roleId"],"accountId":bid});
    call(exec, owner, "unassign_role", input).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if call(exec, member, "prune", prune.clone())
            .await
            .err()
            .as_deref()
            == Some("scoped_rejected")
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("revoked permission stayed usable".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

async fn pins(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    space: &Value,
    channel: &Value,
) -> Result<(), String> {
    let owner = &a.devices[0];
    let member = &b.devices[0];
    let pinned = crate::nonce::item_nonce(exec.config.seed, "coverage-pinned");
    let ordinary = crate::nonce::item_nonce(exec.config.seed, "coverage-pruned");
    let mut prune_before = 0;
    for nonce in [&pinned, &ordinary] {
        let input =
            json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(nonce)});
        call(exec, owner, "send_space", input).await?;
        let input = json!({"spaceId":space,"channelId":channel,"nonce":nonce});
        let shown = poll(exec, member, "space_find", input, |_| true).await?;
        prune_before = prune_before.max(
            shown["createdAtMs"]
                .as_u64()
                .ok_or("message timestamp missing")?
                .saturating_add(1),
        );
    }
    let input = json!({"spaceId":space,"channelId":channel,"nonce":pinned});
    call(exec, owner, "pin_space", input).await?;
    call(
        exec,
        owner,
        "prune",
        json!({"spaceId":space,"channelIds":[channel],"beforeMs":prune_before,"keepPinned":true}),
    )
    .await?;
    for d in a.devices.iter().chain(&b.devices) {
        let input = json!({"spaceId":space,"channelId":channel});
        poll(exec, d, "pins", input, |v| v.to_string().contains(&pinned)).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            match call(
                exec,
                d,
                "space_find",
                json!({"spaceId":space,"channelId":channel,"nonce":ordinary}),
            )
            .await
            {
                Err(e) if e == "nonce_not_found" => break,
                Ok(v) if v["content"]["kind"] == "deleted" => break,
                _ => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "{d}: prune retained ordinary text below observed cutoff {prune_before}"
                ));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    let input = json!({"spaceId":space,"channelId":channel,"nonce":pinned});
    call(exec, owner, "unpin_space", input).await?;
    let input = json!({"spaceId":space,"channelId":channel});
    poll(exec, member, "pins", input, |v| {
        !v.to_string().contains(&pinned)
    })
    .await?;
    Ok(())
}

async fn moderation(
    exec: &Exec,
    owner: &str,
    member: &str,
    space: &Value,
    channel: &Value,
) -> Result<(), String> {
    call(
        exec,
        owner,
        "word_filter_set",
        json!({"spaceId":space,
        "entries":[{"text":"coverageheld",
        "matchMode":"word",
        "action":"hold"}],
        "holdDays":7}),
    )
    .await?;
    poll(exec, member, "word_filter", json!({"spaceId":space}), |v| {
        v.to_string().contains("coverageheld")
    })
    .await?;
    let input = json!({"spaceId":space,"channelId":channel,"text":"coverageheld reject-probe"});
    call(exec, member, "mod_send", input).await?;
    let input = json!({"spaceId":space});
    poll(exec, owner, "held_messages", input, |v| {
        v.to_string().contains("reject-probe")
    })
    .await?;
    let input = json!({"spaceId":space,"marker":"reject-probe"});
    call(exec, owner, "reject_held", input).await?;
    let input = json!({"spaceId":space});
    poll(exec, owner, "held_messages", input, |v| {
        !v.to_string().contains("reject-probe")
    })
    .await?;
    let report = call(
        exec,
        member,
        "report_submit",
        json!({"spaceId":space,
        "nonce":"53535353535353535353535353535353",
        "createdAtMs":crate::now_ms(),
        "targetKind":3,
        "targetAccount":null,
        "reason":1,
        "note":"coverage report",
        "evidence":[]}),
    )
    .await?;
    let report_id = &report["reportId"];
    if !report_id.is_string() {
        return Err("report ID missing".into());
    }
    poll(exec, owner, "reports", json!({"spaceId":space}), |v| {
        v["rows"]
            .as_array()
            .is_some_and(|r| r.iter().any(|i| i["reportId"] == *report_id))
    })
    .await?;
    let input = json!({"spaceId":space,"reportId":report_id,"state":"resolved"});
    call(exec, owner, "report_resolve", input).await?;
    poll(exec, owner, "reports", json!({"spaceId":space}), |v| {
        v["rows"].as_array().is_some_and(|r| {
            r.iter()
                .any(|i| i["reportId"] == *report_id && i["state"] == "resolved")
        })
    })
    .await?;
    Ok(())
}

async fn membership(exec: &Exec, space: &Value) -> Result<Value, String> {
    let (a, b, aid, bid) = pair(exec)?;
    let owner = &a.devices[0];
    let member = &b.devices[0];
    let input = json!({"spaceId":space,"accountId":bid});
    call(exec, owner, "spam_ban", input).await?;
    for d in &b.devices {
        poll(exec, d, "spaces", json!({}), |v| {
            v["spaces"].as_array().is_some_and(|r| {
                !r.iter()
                    .any(|s| s["spaceId"] == *space && s["isMember"] == true)
            })
        })
        .await?;
    }
    let input = json!({"spaceId":space,"accountId":bid});
    call(exec, owner, "unban", input).await?;
    let input = json!({"spaceId":space,"targetAccountId":bid});
    let invite = call(exec, owner, "invite_link", input).await?;
    let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
    call(exec, member, "redeem_invite", input).await?;
    let incarnation = joined_membership(exec, &a, &b, &bid, space).await?;
    let input = json!({"spaceId":space,"accountId":bid});
    call(exec, owner, "transfer_owner", input).await?;
    // Only the new owner may transfer it back; this checks authority, not just listing.
    let input = json!({"spaceId":space,"accountId":aid});
    poll(exec, member, "transfer_owner", input, |_| true).await?;
    Ok(incarnation)
}
