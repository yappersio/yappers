use super::spaces::{joined_membership, space_pair};
use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn hidden(exec: &Exec, space: &Value, incarnation: &Value) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let owner = &a.devices[0];
    let member = &b.devices[0];
    // Isolate a sibling from the owner while its account directory learns the removal.
    let (control, _) = space_pair(exec, &a, &b, &bid).await?;
    let sibling = &b.devices[1];
    let input = json!({"spaceId":space,"peer":aid});
    poll(exec, sibling, "space_session", input, |v| {
        v["connected"] == true
    })
    .await?;
    let slot = exec.fleet.slot(sibling).ok_or("missing hidden sibling")?;
    exec.fleet.quit(&slot, Duration::from_secs(3)).await;
    // Deliver the signed directory change ahead of Room governance, exactly
    // the replica-order state hidden Spaces are designed to protect.
    let fixture = call(
        exec,
        member,
        "coverage_directory_left",
        json!({"spaceId":space}),
    )
    .await?;
    if fixture["membershipOperationId"] != *incarnation {
        return Err("directory fixture named another membership".into());
    }
    online(exec, &b, true).await?;
    poll(exec, sibling, "spaces", json!({}), |v| {
        v["spaces"].as_array().is_some_and(|rows| {
            !rows
                .iter()
                .any(|r| r["spaceId"] == *space && r["isMember"] == true)
        })
    })
    .await?;
    let retained = call(exec, sibling, "members", json!({"spaceId":space}))
        .await
        .map_err(|e| format!("hidden fixture lost local membership before the guard check: {e}"))?;
    if !retained["members"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|r| r["accountId"] == bid && r["membershipOperationId"] == *incarnation)
    }) {
        return Err("hidden fixture did not retain the synchronized membership".into());
    }
    let input = json!({"spaceId":control,"peer":aid});
    poll(exec, sibling, "space_session", input, |v| {
        v["connected"] == true
    })
    .await?;
    poll(exec, owner, "members", json!({"spaceId":space}), |v| {
        v["members"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r["accountId"] == bid && r["membershipOperationId"] == *incarnation)
        })
    })
    .await?;
    poll(
        exec,
        sibling,
        "space_session",
        json!({"spaceId":space,"peer":aid}),
        |v| v["connected"] == false,
    )
    .await?;
    // The negative result must precede admission of the actual leave.
    let retained = call(exec, sibling, "members", json!({"spaceId":space})).await?;
    if !retained["members"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|r| r["accountId"] == bid && r["membershipOperationId"] == *incarnation)
    }) {
        return Err("hidden fixture admitted the leave during the guard check".into());
    }
    // The fixture kept Room governance live. End that incarnation once;
    // a concurrent leave and kick would test a different causal conflict.
    call(
        exec,
        owner,
        "kick",
        json!({"spaceId":space,"accountId":bid}),
    )
    .await?;
    poll(exec, owner, "members", json!({"spaceId":space}), |v| {
        v["members"]
            .as_array()
            .is_some_and(|rows| !rows.iter().any(|r| r["accountId"] == bid))
    })
    .await?;
    let input = json!({"spaceId":space,"targetAccountId":bid});
    let invite = call(exec, owner, "invite_link", input).await?;
    let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
    call(exec, member, "redeem_invite", input).await?;
    let rejoined = joined_membership(exec, &a, &b, &bid, space)
        .await
        .map_err(|e| format!("hidden-Space rejoin: {e}"))?;
    if rejoined == *incarnation {
        return Err("rejoin reused the departed incarnation".into());
    }
    let input = json!({"spaceId":space,"peer":aid});
    poll(exec, sibling, "space_session", input, |v| {
        v["connected"] == true
    })
    .await?;
    Ok(())
}
