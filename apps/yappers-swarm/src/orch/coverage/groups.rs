use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::json;

pub(super) async fn groups(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .iter()
        .find(|c| c.id != a.id && c.id != b.id && !exec.plan.deferred_accounts.contains(&c.id))
        .ok_or("third group account missing")?;
    let cid = exec.real_account(&c.id).ok_or("third account not ready")?;
    let input = json!({"name":"coverage group","members":[bid,cid]});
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
    // Issuing an invite does not join its target. Redeem both invitations
    // before expecting the three-member state on any device.
    for account in [&a, &b, c] {
        for d in &account.devices {
            poll(exec, d, "group_info", json!({"groupId":group}), |v| {
                v["memberCount"] == 3 && v["syncing"] == false
            })
            .await?;
        }
    }
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-group-message");
    let mut args = json!({"spaceId":group,
        "channelId":channel,
        "nonce":nonce,
        "text":crate::nonce::item_marker(&nonce)});
    call(exec, &a.devices[0], "send_space", args.clone()).await?;
    for d in &b.devices {
        poll(exec, d, "space_find", args.clone(), |v| {
            v["content"]["text"]
                .as_str()
                .is_some_and(|t| t.contains(&nonce))
        })
        .await?;
    }
    online(exec, c, false).await?;
    args["text"] = json!(format!("edited {}", crate::nonce::item_marker(&nonce)));
    call(exec, &a.devices[0], "edit_space", args.clone()).await?;
    args["emoji"] = json!("x");
    call(exec, &b.devices[0], "react_space", args.clone()).await?;
    online(exec, c, true).await?;
    for account in [&a, &b, c] {
        for d in &account.devices {
            poll(exec, d, "space_find", args.clone(), |v| {
                v["content"]["text"] == args["text"]
                    && v["reactions"]
                        .as_array()
                        .is_some_and(|r| r.iter().any(|r| r["emoji"] == "x" && r["count"] == 1))
            })
            .await?;
        }
    }
    call(exec, &a.devices[0], "delete_space", args.clone()).await?;
    for account in [&a, &b, c] {
        for d in &account.devices {
            let input = json!({"spaceId":group,"markers":[nonce]});
            poll(exec, d, "mod_find", input, |v| {
                v["found"][nonce.as_str()]
                    .as_array()
                    .is_none_or(Vec::is_empty)
            })
            .await?;
        }
    }
    let input = json!({"groupId":group,"action":"kick","accountId":cid});
    call(exec, &a.devices[0], "group_action", input).await?;
    let input = json!({"groupId":group});
    poll(exec, &b.devices[0], "group_info", input, |v| {
        v["memberCount"] == 2
    })
    .await?;
    let input = json!({"groupId":group,"action":"leave"});
    call(exec, &b.devices[0], "group_action", input).await?;
    let input = json!({"groupId":group});
    poll(exec, &a.devices[0], "group_info", input, |v| {
        v["memberCount"] == 1
    })
    .await?;
    for account in [&b, c] {
        for d in &account.devices {
            poll(exec, d, "groups", json!({}), |v| {
                v.as_array().is_some_and(|rows| {
                    !rows
                        .iter()
                        .any(|r| r["groupId"] == group && r["archived"] == false)
                })
            })
            .await?;
        }
    }
    Ok(())
}
