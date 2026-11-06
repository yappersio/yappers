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
    categories(exec, owner, member, &space).await?;
    pins(exec, &a, &b, &space, &channel).await?;
    moderation(exec, owner, member, &space, &channel).await?;
    approve_held(exec, owner, member, &space, &channel).await?;
    staff_report(exec, member, &space, &aid).await?;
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

/// ADR 0061 (0.0.1 test #39): a category's override reaches a channel only
/// while its latest sync names that category; a move alone never changes a
/// channel's permissions; a sync does; keeping its own changes nothing for
/// members. Each step is read on the member's device, over the network.
async fn categories(exec: &Exec, owner: &str, member: &str, space: &Value) -> Result<(), String> {
    let new_category = |name: &'static str| {
        let input = json!({"spaceId":space,"name":name});
        async move {
            call(exec, owner, "create_category", input)
                .await
                .map(|v| v["categoryId"].clone())
        }
    };
    let category = new_category("coverage-category").await?;
    let other = new_category("coverage-other").await?;
    let mut channels = Vec::new();
    for name in ["cat-synced", "cat-own"] {
        let input = json!({"spaceId":space,"name":name});
        let channel = call(exec, owner, "create_channel", input).await?["channelId"].clone();
        let input = json!({"spaceId":space,"channelId":channel,"categoryId":category});
        call(exec, owner, "move_channel", input).await?;
        channels.push(channel);
    }
    let (synced, own) = (&channels[0], &channels[1]);
    // A channel created in a category starts synced through its creator's sync.
    call(
        exec,
        owner,
        "sync_channel",
        json!({"spaceId":space,"channelId":synced}),
    )
    .await?;
    let held = |v: &Value, name: &str| {
        v["permissions"]
            .as_array()
            .is_some_and(|p| p.iter().any(|x| x == name))
    };
    let read = |channel: &Value| json!({"spaceId":space,"channelId":channel});
    poll(exec, member, "channel_permissions", read(synced), |v| {
        v["synced"] == true && v["source"]["categoryId"] == category
    })
    .await?;
    // Without a sync the channel keeps its own, wherever it sits.
    poll(exec, member, "channel_permissions", read(own), |v| {
        v["synced"] == false && v["source"].is_null() && v["categoryId"] == category
    })
    .await?;
    let input = json!({"spaceId":space,"channelId":own,
        "target":{"kind":"everyone"},"allow":[],"deny":["add_reactions"]});
    call(exec, owner, "set_channel_override", input).await?;
    let input = json!({"spaceId":space,"categoryId":category,
        "target":{"kind":"everyone"},"allow":[],"deny":["attach_files"]});
    call(exec, owner, "set_category_override", input).await?;
    poll(exec, member, "channel_permissions", read(synced), |v| {
        !held(v, "attach_files") && held(v, "add_reactions")
    })
    .await?;
    poll(exec, member, "channel_permissions", read(own), |v| {
        held(v, "attach_files") && !held(v, "add_reactions")
    })
    .await?;
    // A plain member changes no category.
    let input = json!({"spaceId":space,"categoryId":category,
        "target":{"kind":"everyone"},"allow":["attach_files"],"deny":[]});
    if call(exec, member, "set_category_override", input)
        .await
        .is_ok()
    {
        return Err("plain member changed a category's permissions".into());
    }
    // A move alone changes nothing: the moved channel still follows its
    // first category.
    let input = json!({"spaceId":space,"channelId":synced,"categoryId":other});
    call(exec, owner, "move_channel", input).await?;
    poll(exec, member, "channel_permissions", read(synced), |v| {
        v["categoryId"] == other
            && v["synced"] == false
            && v["source"]["categoryId"] == category
            && !held(v, "attach_files")
    })
    .await?;
    // A sync to the new category does change it.
    call(exec, owner, "sync_channel", read(synced)).await?;
    poll(exec, member, "channel_permissions", read(synced), |v| {
        v["synced"] == true && v["source"]["categoryId"] == other && held(v, "attach_files")
    })
    .await?;
    // Sync sets the channel's own overrides aside for the category's.
    call(exec, owner, "sync_channel", read(own)).await?;
    poll(exec, member, "channel_permissions", read(own), |v| {
        v["synced"] == true && !held(v, "attach_files") && held(v, "add_reactions")
    })
    .await?;
    // Keeping its own copies what applies: members see no change.
    call(exec, owner, "keep_own_channel", read(own)).await?;
    poll(exec, member, "channel_permissions", read(own), |v| {
        v["source"].is_null() && !held(v, "attach_files") && held(v, "add_reactions")
    })
    .await?;
    Ok(())
}

/// #49: the owner (and every moderator) cannot be reported as a member.
async fn staff_report(exec: &Exec, member: &str, space: &Value, aid: &str) -> Result<(), String> {
    let refused = call(
        exec,
        member,
        "report_submit",
        json!({"spaceId":space,
        "nonce":"49494949494949494949494949494949",
        "createdAtMs":crate::now_ms(),
        "targetKind":2,
        "targetAccount":aid,
        "reason":1,
        "note":"coverage staff report",
        "evidence":[]}),
    )
    .await;
    match refused {
        Err(code) if code == "scoped_report_target_staff" => Ok(()),
        other => Err(format!(
            "report of the owner was not refused as staff: {other:?}"
        )),
    }
}

/// #51: a held message stays hidden from a member until a moderator
/// approves it from the queue, then shows.
async fn approve_held(
    exec: &Exec,
    owner: &str,
    member: &str,
    space: &Value,
    channel: &Value,
) -> Result<(), String> {
    let input = json!({"spaceId":space,"channelId":channel,"text":"coverageheld approve-probe"});
    call(exec, owner, "mod_send", input).await?;
    let input = json!({"spaceId":space});
    poll(exec, owner, "held_messages", input, |v| {
        v.to_string().contains("approve-probe")
    })
    .await?;
    let input = json!({"spaceId":space,"markers":["approve-probe"]});
    let before = call(exec, member, "mod_find", input.clone()).await?;
    if before["found"]["approve-probe"]
        .to_string()
        .contains("coverageheld approve-probe")
    {
        return Err("member read a held message before approval".into());
    }
    let approve = json!({"spaceId":space,"marker":"approve-probe"});
    call(exec, owner, "approve_held", approve).await?;
    poll(exec, member, "mod_find", input, |v| {
        v["found"]["approve-probe"]
            .to_string()
            .contains("coverageheld approve-probe")
    })
    .await?;
    let input = json!({"spaceId":space});
    poll(exec, owner, "held_messages", input, |v| {
        !v.to_string().contains("approve-probe")
    })
    .await?;
    Ok(())
}
