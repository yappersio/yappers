//! `--coverage webxdc-lane` (webxdc S5, rank 42): a mini app in a three-member group over the
//! real network. The first member sends an app into the group's text channel; every device
//! resolves the same app from the message; the first two members write updates, and a third
//! member that was offline while they wrote catches up through the channel's own sync. Then
//! the second member is kicked, and an update it writes after the kick reaches no other device.

use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

/// Every device of `accounts` holds exactly `expected` in the app, in any order: each device
/// numbers the updates it holds in the order they reached it, as webxdc's serials do, so a
/// member that caught up later may hold the second writer's update first (real-network rank
/// 42). Only an app room in ledger mode has one order for all.
async fn converge(
    exec: &Exec,
    accounts: &[&crate::orch::plan::PlanAccount],
    target: &Value,
    expected: &[&str],
) -> Result<(), String> {
    let mut wanted: Vec<&str> = expected.to_vec();
    wanted.sort_unstable();
    for account in accounts {
        for d in &account.devices {
            poll(exec, d, "webxdc_channel_payloads", target.clone(), |v| {
                v["payloads"].as_array().is_some_and(|payloads| {
                    let mut held: Vec<&str> = payloads.iter().filter_map(Value::as_str).collect();
                    held.sort_unstable();
                    held.len() == payloads.len() && held == wanted
                })
            })
            .await?;
        }
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .iter()
        .find(|c| c.id != a.id && c.id != b.id && !exec.plan.deferred_accounts.contains(&c.id))
        .ok_or("third group account missing")?;
    let cid = exec.real_account(&c.id).ok_or("third account not ready")?;
    let input = json!({"name":"coverage mini app","members":[bid,cid]});
    let made = call(exec, &a.devices[0], "group_create", input).await?;
    let group = made["group"]["groupId"].clone();
    let channel = made["group"]["textChannelId"].clone();
    for (index, account) in [&b, c].iter().enumerate() {
        if made["invitations"][index]["failed"] != false {
            return Err("group invitation failed".into());
        }
        let input = json!({"linkText":made["invitations"][index]["linkText"],
            "spaceId":group,
            "joinHistory":"all"});
        call(exec, &account.devices[0], "redeem_invite", input).await?;
    }
    for account in [&a, &b, c] {
        for d in &account.devices {
            poll(exec, d, "group_info", json!({"groupId":group}), |v| {
                v["memberCount"] == 3 && v["syncing"] == false
            })
            .await?;
        }
    }
    let sent = call(
        exec,
        &a.devices[0],
        "webxdc_send_channel_app",
        json!({"spaceId":group,"channelId":channel}),
    )
    .await?;
    let target = json!({"spaceId":group,"channelId":channel,"operationId":sent["operationId"]});
    converge(exec, &[&a, &b, c], &target, &[]).await?;

    // The third member is away while the others write.
    online(exec, c, false).await?;
    let mut update = target.clone();
    update["payload"] = json!(r#"{"from":"a"}"#);
    call(exec, &a.devices[0], "webxdc_channel_update", update.clone()).await?;
    converge(exec, &[&b], &target, &[r#"{"from":"a"}"#]).await?;
    update["payload"] = json!(r#"{"from":"b"}"#);
    call(exec, &b.devices[0], "webxdc_channel_update", update.clone()).await?;
    let both = [r#"{"from":"a"}"#, r#"{"from":"b"}"#];
    converge(exec, &[&a, &b], &target, &both).await?;
    online(exec, c, true).await?;
    converge(exec, &[c], &target, &both).await?;

    // A kick stops the member's later writes everywhere else.
    let input = json!({"groupId":group,"action":"kick","accountId":bid});
    call(exec, &a.devices[0], "group_action", input).await?;
    poll(
        exec,
        &a.devices[0],
        "group_info",
        json!({"groupId":group}),
        |v| v["memberCount"] == 2,
    )
    .await?;
    update["payload"] = json!(r#"{"from":"b","after":"kick"}"#);
    // The kicked member may already refuse locally; either way nothing may arrive.
    let _ = call(exec, &b.devices[0], "webxdc_channel_update", update).await;
    // Give an update that would (wrongly) arrive the time to, before the check below.
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    converge(exec, &[&a, c], &target, &both).await?;
    Ok(())
}
