//! Coverage 85, `group-admin` (2026-12-04): a small group's settings, approvals, admin role,
//! removal and leave (rank 11 covers the group's messages). A owns the group; B is in it; C
//! and D are A's friends B invites.
//!
//! - **Settings.** A lets everyone invite, keeps edits to admins, asks for approval and keeps
//!   full history; B's device shows each.
//! - **Approved.** B invites C: the invite waits for approval; A sees it in the approvals and
//!   approves it; C joins with the approved invite.
//! - **Denied.** B invites D; A denies it and the request leaves the approvals.
//! - **Admin.** A makes B an admin: B's device says so and B renames the group, which A sees.
//!   A takes it back: B is no admin and its rename is refused.
//! - **Removed and left.** A removes C; B leaves; A is alone.

use super::{call, pair, poll, refused};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

fn account(exec: &Exec, index: usize) -> Result<(PlanAccount, String), String> {
    let account = exec
        .plan
        .accounts
        .get(index)
        .cloned()
        .ok_or("the group probe needs four accounts")?;
    let id = exec.real_account(&account.id).ok_or("account not ready")?;
    Ok((account, id))
}

fn approval<'a>(list: &'a Value, target: &str) -> Option<&'a Value> {
    list.as_array()?
        .iter()
        .find(|row| row["kind"] == "invite" && row["target"] == target)
}

async fn count(exec: &Exec, device: &str, group: &Value, members: usize) -> Result<(), String> {
    poll(exec, device, "group_info", json!({"groupId": group}), |v| {
        v["memberCount"] == members && v["syncing"] == false
    })
    .await
    .map(drop)
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let (c, cid) = account(exec, 2)?;
    let (_, did) = account(exec, 3)?;
    let (owner, member) = (&a.devices[0], &b.devices[0]);
    let made = call(
        exec,
        owner,
        "group_create",
        json!({"name": "admin group", "members": [bid]}),
    )
    .await?;
    let group = made["group"]["groupId"].clone();
    call(
        exec,
        member,
        "redeem_invite",
        json!({"linkText": made["invitations"][0]["linkText"], "spaceId": group, "joinHistory": "all"}),
    )
    .await?;
    for device in [owner, member] {
        count(exec, device, &group, 2).await?;
    }

    // Settings.
    call(
        exec,
        owner,
        "group_settings",
        json!({
            "groupId": group, "everyoneInvites": true, "everyoneEdits": false,
            "approval": true, "fullHistory": true,
        }),
    )
    .await?;
    poll(exec, member, "group_info", json!({"groupId": group}), |v| {
        v["everyoneInvites"] == true
            && v["everyoneEdits"] == false
            && v["requiresApproval"] == true
            && v["history"] == "full"
            && v["canInvite"] == true
            && v["canEditInfo"] == false
    })
    .await?;

    // B's invite of C waits for A's approval.
    let invited = call(
        exec,
        member,
        "group_invite",
        json!({"groupId": group, "accountId": cid}),
    )
    .await?;
    if invited["pendingApproval"] != true || !invited["linkText"].is_null() {
        return Err(format!(
            "a member's invite did not wait for approval: {invited}"
        ));
    }
    let list = poll(
        exec,
        owner,
        "group_approvals",
        json!({"groupId": group}),
        |v| approval(v, &cid).is_some(),
    )
    .await?;
    let request = approval(&list, &cid).ok_or("C's request")?.clone();
    let approved = call(
        exec,
        owner,
        "group_approve",
        json!({"groupId": group, "operationId": request["operationId"], "kind": "invite"}),
    )
    .await?;
    let link = approved["linkText"].clone();
    if !link.is_string() {
        return Err(format!("the approval made no invite: {approved}"));
    }
    call(
        exec,
        &c.devices[0],
        "redeem_invite",
        json!({"linkText": link, "spaceId": group, "joinHistory": "all"}),
    )
    .await?;
    count(exec, owner, &group, 3).await?;

    // B's invite of D is denied.
    call(
        exec,
        member,
        "group_invite",
        json!({"groupId": group, "accountId": did}),
    )
    .await?;
    let list = poll(
        exec,
        owner,
        "group_approvals",
        json!({"groupId": group}),
        |v| approval(v, &did).is_some(),
    )
    .await?;
    let request = approval(&list, &did).ok_or("D's request")?.clone();
    call(
        exec,
        owner,
        "group_deny",
        json!({"groupId": group, "operationId": request["operationId"]}),
    )
    .await?;
    poll(
        exec,
        owner,
        "group_approvals",
        json!({"groupId": group}),
        |v| v.is_array() && approval(v, &did).is_none(),
    )
    .await?;

    // The admin role, given and taken back.
    call(
        exec,
        owner,
        "group_action",
        json!({"groupId": group, "action": "appoint_admin", "accountId": bid}),
    )
    .await?;
    poll(exec, member, "group_info", json!({"groupId": group}), |v| {
        v["isAdmin"] == true && v["canEditInfo"] == true
    })
    .await?;
    call(
        exec,
        member,
        "group_update",
        json!({"groupId": group, "name": "named by an admin"}),
    )
    .await?;
    poll(exec, owner, "group_info", json!({"groupId": group}), |v| {
        v["name"] == "named by an admin"
    })
    .await?;
    call(
        exec,
        owner,
        "group_action",
        json!({"groupId": group, "action": "remove_admin", "accountId": bid}),
    )
    .await?;
    poll(exec, member, "group_info", json!({"groupId": group}), |v| {
        v["isAdmin"] == false && v["canEditInfo"] == false
    })
    .await?;
    refused(
        call(
            exec,
            member,
            "group_update",
            json!({"groupId": group, "name": "named by a member"}),
        )
        .await,
    )
    .map_err(|error| format!("a former admin renamed the group: {error}"))?;

    // Removed, then left.
    call(
        exec,
        owner,
        "group_action",
        json!({"groupId": group, "action": "kick", "accountId": cid}),
    )
    .await?;
    count(exec, owner, &group, 2).await?;
    poll(exec, &c.devices[0], "groups", json!({}), |v| {
        v.as_array().is_some_and(|rows| {
            !rows
                .iter()
                .any(|row| row["groupId"] == group && row["archived"] == false)
        })
    })
    .await?;
    call(
        exec,
        member,
        "group_action",
        json!({"groupId": group, "action": "leave"}),
    )
    .await?;
    count(exec, owner, &group, 1).await?;
    exec.log
        .write(&json!({"event":"coverage_85","groupId":group}));
    Ok(())
}
