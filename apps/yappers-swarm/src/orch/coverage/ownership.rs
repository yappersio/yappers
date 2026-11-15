//! Coverage 34 (OWN-01): a member that was offline during an ownership handover sees the new
//! owner once everyone has restarted, and a message the new owner sends after the handover.
use super::spaces::{joined_membership, space_pair};
use super::{call, online, pair, poll};
use crate::orch::{exec::Exec, ledger};
use serde_json::{Value, json};

pub(super) async fn offline_member_sees_handover(exec: &Exec) -> Result<(), String> {
    let (owner, friend, _owner_id, friend_id) = pair(exec)?;
    let offline = exec
        .plan
        .accounts
        .iter()
        .find(|account| account.id != owner.id && account.id != friend.id)
        .cloned()
        .ok_or("OWN-01 needs a third account")?;
    let offline_id = ledger::lock(&exec.ledger)
        .account_id(&offline.id)
        .ok_or("OWN-01 third account id missing")?;

    let (space, channel) = space_pair(exec, &owner, &friend, &friend_id).await?;
    let invite = call(
        exec,
        &owner.devices[0],
        "invite_link",
        json!({"spaceId":space,"targetAccountId":offline_id}),
    )
    .await?;
    call(
        exec,
        &offline.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    joined_membership(exec, &owner, &offline, &offline_id, &space).await?;

    online(exec, &offline, false).await?;
    let offer = call(
        exec,
        &owner.devices[0],
        "offer_owner",
        json!({"spaceId":space,"accountId":friend_id}),
    )
    .await?;
    let offer_id = offer["operationId"]
        .as_str()
        .ok_or("OWN-01 ownership offer id missing")?
        .to_owned();
    call(
        exec,
        &friend.devices[0],
        "accept_owner",
        json!({"spaceId":space,"offerId":offer_id}),
    )
    .await?;
    wait_owner(exec, &owner, &space, &friend_id, false).await?;
    wait_owner(exec, &friend, &space, &friend_id, true).await?;

    // The edge plan's "everyone restarts": both sides of the handover reopen, then the member
    // that missed it comes back.
    online(exec, &owner, false).await?;
    online(exec, &friend, false).await?;
    online(exec, &owner, true).await?;
    online(exec, &friend, true).await?;
    wait_owner(exec, &owner, &space, &friend_id, false).await?;
    wait_owner(exec, &friend, &space, &friend_id, true).await?;
    online(exec, &offline, true).await?;

    wait_owner(exec, &offline, &space, &friend_id, false).await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "own-01-after-handover");
    call(
        exec,
        &friend.devices[0],
        "send_space",
        json!({
            "spaceId":space,
            "channelId":channel,
            "text":crate::nonce::item_marker(&nonce)
        }),
    )
    .await?;
    poll(
        exec,
        &offline.devices[0],
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
        |value| value["content"]["kind"] == "available",
    )
    .await
    .map_err(|error| {
        format!("the returning member cannot read the new owner's message: {error}")
    })?;
    Ok(())
}

/// Waits until every device of `account` reads `owner_id` as the Space's owner and agrees
/// whether it is the owner itself.
async fn wait_owner(
    exec: &Exec,
    account: &crate::orch::plan::PlanAccount,
    space: &Value,
    owner_id: &str,
    is_owner: bool,
) -> Result<(), String> {
    for device in &account.devices {
        let wanted_space = space.clone();
        let wanted_owner = owner_id.to_owned();
        poll(exec, device, "spaces", json!({}), move |value| {
            value["spaces"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["spaceId"] == wanted_space
                        && row["ownerAccountId"] == wanted_owner
                        && row["isOwner"] == is_owner
                })
            })
        })
        .await
        .map_err(|error| format!("{device} did not read {owner_id} as owner: {error}"))?;
    }
    Ok(())
}
