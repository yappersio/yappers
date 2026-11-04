//! Rank 31: real private-home switching, offline friend rendezvous and return to Yappers.
use super::{call, enrollment, online, poll, wait_dm};
use crate::{mailbox::coverage::Stores, orch::exec::Exec};
use serde_json::{Value, json};

fn checks_pass(value: &Value) -> bool {
    value.as_array().is_some_and(|rows| {
        !rows.is_empty()
            && rows
                .iter()
                .all(|row| row["passed"] == 63 && row["reason"].is_null())
    })
}

async fn send_stored(exec: &Exec, device: &str, peer: &str, nonce: &str) -> Result<(), String> {
    let sent = call(
        exec,
        device,
        "send_dm",
        json!({"peer":peer,"text":crate::nonce::item_marker(nonce)}),
    )
    .await?;
    poll(exec, device, "dm_activity", json!({}), |value| {
        value["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["deliveryId"] == sent["deliveryId"]
                    && item["localDelivery"]["progress"] == "sent"
            })
        })
    })
    .await?;
    Ok(())
}

pub(super) async fn run(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    if !exec.config.local_only() {
        return Err("mailbox switching coverage is local only".into());
    }
    let owner = &exec.plan.accounts[0];
    let bob = &exec.plan.accounts[1];
    let carol = &exec.plan.accounts[2];
    let owner_id = exec.real_account(&owner.id).ok_or("owner missing")?;
    let owner_bytes: [u8; 32] = data_encoding::HEXLOWER
        .decode(owner_id.as_bytes())
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "owner ID length")?;
    let original_catalog = std::fs::read(&stores.catalog).map_err(|e| e.to_string())?;
    for account in &exec.plan.accounts {
        enrollment::ready(exec, &account.devices[0], 2).await?;
    }
    // The fixture just accepted these friendships. Acceptance and its mailbox
    // ticket are separate durable controls; finish that initial exchange before
    // taking an established friend offline for the provider-change scenario.
    for friend in [bob, carol] {
        let friend_id = exec.real_account(&friend.id).ok_or("friend missing")?;
        for (device, peer) in [
            (&owner.devices[0], &friend_id),
            (&friend.devices[0], &owner_id),
        ] {
            poll(
                exec,
                device,
                "coverage_mailbox_state",
                json!({"peer":peer}),
                |state| state["peerTicket"]["ticket"] == true,
            )
            .await?;
        }
    }
    stores
        .allow_only(2, hub_core::ids::AccountId::from_bytes(owner_bytes))
        .await?;
    let desired = json!({"choice":"custom","sources":[stores.sources[2]]});
    let refused = call(exec, &bob.devices[0], "mailbox_check", desired.clone()).await?;
    if refused.as_array().is_none_or(|rows| {
        rows.iter()
            .all(|row| row["reason"] != "account_not_allowed")
    }) {
        return Err("private home service did not refuse the unlisted friend".into());
    }
    online(exec, carol, false).await?;
    let checked = call(exec, &owner.devices[0], "mailbox_check", desired.clone()).await?;
    if !checks_pass(&checked) {
        return Err(format!("home checks failed: {checked}"));
    }
    if call(
        exec,
        &owner.devices[0],
        "mailbox_confirm",
        json!({"settings":desired,"confirmation":"yes","language":"en"}),
    )
    .await
    .is_ok()
    {
        return Err("mailbox changed without typed confirmation".into());
    }
    let before = call(exec, &owner.devices[0], "coverage_mailbox_state", json!({})).await?;
    if before["sources"].as_array().map(Vec::len) != Some(2) {
        return Err("failed confirmation changed providers".into());
    }
    call(
        exec,
        &owner.devices[0],
        "mailbox_confirm",
        json!({"settings":desired,"confirmation":"I know what I'm doing","language":"en"}),
    )
    .await?;
    let mut expected = Vec::new();
    for index in 0..3 {
        let nonce =
            crate::nonce::item_nonce(exec.config.seed, &format!("coverage-switch-during-{index}"));
        call(
            exec,
            &bob.devices[0],
            "send_dm",
            json!({"peer":owner_id,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        expected.push((bob.clone(), nonce));
    }
    // Resume from real settings/probe/friend journals after an owner restart.
    online(exec, owner, false).await?;
    online(exec, owner, true).await?;
    let active = poll(
        exec,
        &owner.devices[0],
        "coverage_mailbox_state",
        json!({}),
        |state| {
            state["sources"].as_array().map(Vec::len) == Some(1)
                && state["updates"]["stored"] == 2
                && state["owned"].as_array().is_some_and(|owned| {
                    owned.iter().filter(|row| row["closed"] == true).count() == 2
                        && owned
                            .iter()
                            .filter(|row| row["closed"] == true)
                            .all(|row| row["finalRead"] == true)
                })
        },
    )
    .await?;
    if active["generation"].as_u64().unwrap_or(0) <= before["generation"].as_u64().unwrap_or(0) {
        return Err("provider generation did not advance".into());
    }
    online(exec, owner, false).await?;
    online(exec, carol, true).await?;
    for friend in [bob, carol] {
        let nonce = crate::nonce::item_nonce(
            exec.config.seed,
            &format!("coverage-switch-offline-{}", friend.id),
        );
        send_stored(exec, &friend.devices[0], &owner_id, &nonce).await?;
        expected.push((friend.clone(), nonce));
    }
    // Both friends write through their grant although only the owner may sign up at C.
    online(exec, owner, true).await?;
    for (friend, nonce) in &expected {
        let peer = exec.real_account(&friend.id).ok_or("friend missing")?;
        wait_dm(exec, &owner.devices[0], &peer, nonce).await?;
    }
    // The reverse choice needs new checks and a new typed confirmation too.
    let defaults = json!({"choice":"operator"});
    if !checks_pass(&call(exec, &owner.devices[0], "mailbox_check", defaults.clone()).await?) {
        return Err("return checks failed".into());
    }
    call(
        exec,
        &owner.devices[0],
        "mailbox_confirm",
        json!({"settings":defaults,"confirmation":"I know what I'm doing","language":"en"}),
    )
    .await?;
    poll(
        exec,
        &owner.devices[0],
        "mailbox_status",
        json!({}),
        |state| state["choice"] == "operator" && state["status"] == "configured",
    )
    .await?;
    poll(
        exec,
        &owner.devices[0],
        "coverage_mailbox_state",
        json!({}),
        |state| {
            state["sources"].as_array().map(Vec::len) == Some(2)
                && state["updates"]["stored"] == 2
                && state["owned"].as_array().is_some_and(|owned| {
                    owned
                        .iter()
                        .any(|row| row["closed"] == true && row["finalRead"] == true)
                })
        },
    )
    .await?;
    online(exec, owner, false).await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-switch-return-offline");
    send_stored(exec, &bob.devices[0], &owner_id, &nonce).await?;
    online(exec, owner, true).await?;
    let peer = exec.real_account(&bob.id).ok_or("friend missing")?;
    wait_dm(exec, &owner.devices[0], &peer, &nonce).await?;
    if std::fs::read(&stores.catalog).map_err(|e| e.to_string())? != original_catalog {
        return Err("switch rewrote friends' global catalog".into());
    }
    Ok(())
}
