//! Coverage 89, `creation-flood` (2026-12-04, hostile audit B1.3 and SP-1): channel creations
//! counted per author device. A owns the Space; B (honest) and C (a modified client) hold
//! `manage_channels`.
//!
//! - **Trusted use.** B creates a whole burst
//!   (`hub_core::limits::ROOM_CHANNEL_CREATION_BURST`, 512) in one go: every one is created,
//!   its client opening a new creation bucket (`CREATION_BUCKET_OPENED`) before the first
//!   fills, and A shows all of them. Its next creation within the hour is refused before it
//!   is signed, never signed into a creation without effect.
//! - **Flood.** C skips both client refusals (`SKIP_CREATION_LIMITS`) and signs past the
//!   burst: every device, C's own too, shows exactly a burst of C's channels and no more.

use super::{call, call_within, pair, poll, spaces};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

/// `hub_core::limits::ROOM_CHANNEL_CREATION_BURST`.
const BURST: u64 = hub_core::limits::ROOM_CHANNEL_CREATION_BURST as u64;
/// How far past the burst the flood signs.
const FLOOD_EXTRA: u64 = 24;
/// `hub_app::swarm_hooks::SKIP_CREATION_LIMITS`.
const SKIP_CREATION_LIMITS: u64 = hub_app::swarm_hooks::SKIP_CREATION_LIMITS as u64;
const CREATE_BOUND: Duration = Duration::from_secs(20 * 60);

async fn shows(
    exec: &Exec,
    device: &str,
    space: &Value,
    prefix: &str,
    count: u64,
) -> Result<(), String> {
    poll(
        exec,
        device,
        "channel_names",
        json!({"spaceId": space, "prefix": prefix}),
        |v| v["count"] == count,
    )
    .await
    .map(drop)
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .get(2)
        .cloned()
        .ok_or("the flood probe needs a third account")?;
    let cid = exec.real_account(&c.id).ok_or("C is not ready")?;
    let (owner, honest, flooder) = (&a.devices[0], &b.devices[0], &c.devices[0]);
    let (space, _) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let invite = call(
        exec,
        owner,
        "invite_link",
        json!({"spaceId": space, "targetAccountId": cid}),
    )
    .await?;
    call(
        exec,
        flooder,
        "redeem_invite",
        json!({"linkText": invite["linkText"], "spaceId": space, "joinHistory": "all"}),
    )
    .await?;
    spaces::joined_membership(exec, &a, &c, &cid, &space).await?;
    let role = call(
        exec,
        owner,
        "define_role",
        json!({"spaceId": space, "name": "builders", "permissions": ["manage_channels"]}),
    )
    .await?;
    for account in [&bid, &cid] {
        call(
            exec,
            owner,
            "assign_role",
            json!({"spaceId": space, "roleId": role["roleId"], "accountId": account}),
        )
        .await?;
    }
    for device in [honest, flooder] {
        poll(exec, device, "spaces", json!({}), |v| {
            v["spaces"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["spaceId"] == space
                        && row["permissions"]
                            .as_array()
                            .is_some_and(|p| p.contains(&json!("manage_channels")))
                })
            })
        })
        .await?;
    }

    // Trusted use: a whole burst, all of it effective.
    let made = call_within(
        exec,
        honest,
        "create_channels",
        json!({"spaceId": space, "prefix": "honest", "count": BURST}),
        CREATE_BOUND,
    )
    .await?;
    if made["created"] != BURST {
        return Err(format!("an honest burst was not created whole: {made}"));
    }
    for device in [owner, honest] {
        shows(exec, device, &space, "honest-", BURST).await?;
    }
    let next = call(
        exec,
        honest,
        "create_channels",
        json!({"spaceId": space, "prefix": "honest-next", "count": 1}),
    )
    .await?;
    if next["created"] != 0 {
        return Err(format!(
            "a creation past the hour's burst was signed by an honest client: {next}"
        ));
    }

    // The flood: signed past the burst, effective up to it.
    call(
        exec,
        flooder,
        "spam_modified_client",
        json!({"flags": SKIP_CREATION_LIMITS}),
    )
    .await?;
    let flood = call_within(
        exec,
        flooder,
        "create_channels",
        json!({"spaceId": space, "prefix": "flood", "count": BURST + FLOOD_EXTRA}),
        CREATE_BOUND,
    )
    .await;
    call(exec, flooder, "spam_modified_client", json!({"flags": 0})).await?;
    let flood = flood?;
    if flood["created"].as_u64().unwrap_or(0) <= BURST {
        return Err(format!(
            "the modified client did not sign past the burst: {flood}"
        ));
    }
    for device in [owner, honest, flooder] {
        shows(exec, device, &space, "flood-", BURST).await?;
    }
    // Still a burst once everything landed.
    tokio::time::sleep(Duration::from_secs(10)).await;
    for device in [owner, honest, flooder] {
        let shown = call(
            exec,
            device,
            "channel_names",
            json!({"spaceId": space, "prefix": "flood-"}),
        )
        .await?;
        if shown["count"] != BURST {
            return Err(format!("{device} shows {shown} of the flood's channels"));
        }
    }
    exec.log.write(&json!({
        "event":"coverage_89",
        "spaceId":space,
        "honestNext":next,
        "flood":flood,
    }));
    Ok(())
}
