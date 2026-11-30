//! Rank 74: approval and open Space join with rules acceptance.
//!
//! The surface is detected at runtime instead of skipped unconditionally:
//! `HUB_SWARM_ONBOARDING=1` forces a run, `=0` forces a skip, otherwise the
//! repository's `room_onboarding.rs` marker decides. When absent the rank is
//! recorded as `skipped`, which is not a pass. The probe itself uses the
//! existing join-link/approval commands and refuses a link preview that does
//! not carry the onboarding rules object.
use super::spaces::joined_membership;
use super::{call, pair, poll};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Why this build cannot run the onboarding probe, if it cannot.
pub(super) fn skip_reason() -> Option<String> {
    match std::env::var("HUB_SWARM_ONBOARDING").ok().as_deref() {
        Some("1") => return None,
        Some("0") => return Some("disabled by HUB_SWARM_ONBOARDING=0".to_owned()),
        _ => {}
    }
    let Some(root) = super::bot_crons::repo_root() else {
        return Some("repository root not found for the Space onboarding marker".to_owned());
    };
    if root
        .join("crates/hub-core/src/room_onboarding.rs")
        .is_file()
    {
        None
    } else {
        Some(
            "feat/space-onboarding is not on this build (no crates/hub-core/src/room_onboarding.rs)"
                .to_owned(),
        )
    }
}

async fn rules_preview(exec: &Exec, device: &str, link: &Value) -> Result<Value, String> {
    let info = call(
        exec,
        device,
        "join_link_info",
        json!({"linkText":link["linkText"]}),
    )
    .await?;
    if info["ok"] != true || info["rules"].is_null() {
        return Err(format!(
            "the join-link preview carries no onboarding rules: {info}"
        ));
    }
    Ok(info["rules"].clone())
}

async fn open_join(
    exec: &Exec,
    owner: &PlanAccount,
    joiner: &PlanAccount,
    joiner_id: &str,
) -> Result<(), String> {
    let owner_device = &owner.devices[0];
    let joiner_device = &joiner.devices[0];
    let created = call(
        exec,
        owner_device,
        "create_space",
        json!({"name":"open onboarding"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let link = call(
        exec,
        owner_device,
        "join_link",
        json!({"spaceId":space,"requiresApproval":false,"maxUses":1}),
    )
    .await?;
    let rules = rules_preview(exec, joiner_device, &link).await?;
    call(
        exec,
        joiner_device,
        "redeem_join_link",
        json!({"linkText":link["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    joined_membership(exec, owner, joiner, joiner_id, &space).await?;
    exec.log.write(&json!({
        "event":"coverage_74_open_join",
        "space":space,
        "rules":rules,
    }));
    Ok(())
}

async fn approval_join(
    exec: &Exec,
    owner: &PlanAccount,
    joiner: &PlanAccount,
    joiner_id: &str,
) -> Result<(), String> {
    let owner_device = &owner.devices[0];
    let joiner_device = &joiner.devices[0];
    let created = call(
        exec,
        owner_device,
        "create_space",
        json!({"name":"approval onboarding"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let link = call(
        exec,
        owner_device,
        "join_link",
        json!({"spaceId":space,"requiresApproval":true,"maxUses":1}),
    )
    .await?;
    let rules = rules_preview(exec, joiner_device, &link).await?;
    call(
        exec,
        joiner_device,
        "redeem_join_link",
        json!({"linkText":link["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    poll(
        exec,
        owner_device,
        "pending_requests",
        json!({"spaceId":space}),
        |value| {
            value["requests"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["requesterAccountId"].as_str() == Some(joiner_id))
            })
        },
    )
    .await?;
    call(
        exec,
        owner_device,
        "approve_request",
        json!({"spaceId":space,"requester":joiner_id}),
    )
    .await?;
    joined_membership(exec, owner, joiner, joiner_id, &space).await?;
    exec.log.write(&json!({
        "event":"coverage_74_approval_join",
        "space":space,
        "rules":rules,
    }));
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    if let Some(reason) = skip_reason() {
        return Err(format!("onboarding rank was not skipped: {reason}"));
    }
    let (owner, joiner, _, joiner_id) = pair(exec)?;
    open_join(exec, &owner, &joiner, &joiner_id).await?;
    approval_join(exec, &owner, &joiner, &joiner_id).await?;
    Ok(())
}
