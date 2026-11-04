use super::friends::wait_contact;
use super::{call, poll};
use crate::mailbox::coverage::Stores;
use crate::orch::exec::Exec;
use serde_json::{Value, json};

pub(super) async fn ready(exec: &Exec, device: &str, count: usize) -> Result<Value, String> {
    poll(exec, device, "coverage_mailbox_state", json!({}), |v| {
        v["certificate"] == true
            && v["sources"].as_array().is_some_and(|sources| {
                sources.len() == count && sources.iter().all(|s| s["published"] == true)
            })
    })
    .await
}

pub(super) async fn late_store(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let a = &exec.plan.accounts[0];
    let b = &exec.plan.accounts[1];
    let aid = exec.real_account(&a.id).ok_or("sender missing")?;
    let bid = exec.real_account(&b.id).ok_or("recipient missing")?;
    ready(exec, &a.devices[0], 1).await?;
    ready(exec, &b.devices[0], 1).await?;
    let code = call(exec, &b.devices[0], "friend_code", json!({"kind":"invite"})).await?;
    call(
        exec,
        &a.devices[0],
        "request_friend",
        json!({"kind":"invite", "code":code["code"],
        "displayName":a.display_name, "expectedAccountId":bid}),
    )
    .await?;
    wait_contact(exec, &b.devices[0], &aid, "pending").await?;
    stores.up(1).await?;
    for account in [a, b] {
        poll(
            exec,
            &account.devices[0],
            "coverage_mailbox_state",
            json!({}),
            |v| v["certificate"] == true && v["sources"].as_array().map(Vec::len) == Some(2),
        )
        .await?;
        // Opening the normal share UI confirms the new record; it never resends the pending R.
        call(
            exec,
            &account.devices[0],
            "friend_code",
            json!({"kind":"invite"}),
        )
        .await?;
        ready(exec, &account.devices[0], 2).await?;
    }
    call(exec, &b.devices[0], "accept_friend", json!({"peer":aid})).await?;
    wait_contact(exec, &a.devices[0], &bid, "accepted").await?;
    wait_contact(exec, &b.devices[0], &aid, "accepted").await
}

// The recipient's manifest changes while its second store cannot publish.
pub(super) async fn manifest_outage(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let (a, b, aid, bid) = super::pair(exec)?;
    ready(exec, &a.devices[0], 2).await?;
    ready(exec, &b.devices[0], 2).await?;
    stores.down(1).await?;
    exec.pair(&b, &b.devices[0], &b.devices[1], Some(&bid))
        .await;
    poll(exec, &b.devices[1], "info", json!({}), |v| {
        v["accountReady"] == true && v["accountId"] == bid
    })
    .await?;
    wait_contact(exec, &b.devices[1], &aid, "accepted").await?;
    super::mailbox::confirm_handoff(exec, &a, &b, &aid, &bid).await?;
    offline_delivery(exec).await
}

pub(super) async fn offline_delivery(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = super::pair(exec)?;
    super::online(exec, &b, false).await?;
    let nonce = crate::nonce::item_nonce(
        exec.config.seed,
        &format!("coverage-store-{}", exec.plan.coverage[0]),
    );
    let sent = call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    poll(exec, &a.devices[0], "dm_activity", json!({}), |v| {
        v["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["deliveryId"] == sent["deliveryId"]
                    && item["localDelivery"]["progress"] == "sent"
            })
        })
    })
    .await?;
    super::online(exec, &a, false).await?;
    super::online(exec, &b, true).await?;
    for device in &b.devices {
        super::wait_dm(exec, device, &aid, &nonce).await?;
    }
    Ok(())
}

pub(super) async fn pair_before_signup(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let account = &exec.plan.accounts[0];
    for device in &account.devices {
        let state = call(exec, device, "coverage_mailbox_state", json!({})).await?;
        if state["certificate"] != false {
            return Err("pair-before-signup fixture already has mailbox access".into());
        }
    }
    stores.up(0).await?;
    stores.up(1).await?;
    for device in &account.devices {
        ready(exec, device, 2).await?;
        poll(exec, device, "mailbox_status", json!({}), |v| {
            v["status"] == "configured" && v["configuredStores"].as_array().map(Vec::len) == Some(2)
        })
        .await?;
    }
    Ok(())
}

pub(super) async fn custom_store(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let (a, b, _, _) = super::pair(exec)?;
    ready(exec, &b.devices[0], 2).await?;
    // The sender must independently trust the third service's pin before it can route there.
    std::fs::write(
        &stores.catalog,
        serde_json::to_vec(&stores.sources).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    super::online(exec, &a, false).await?;
    super::online(exec, &a, true).await?;
    let source = &stores.sources[2];
    let id: hub_core::mailbox::ids::StoreId =
        serde_json::from_value(source["storeId"].clone()).map_err(|e| e.to_string())?;
    let store_id = crate::hex(id.as_bytes());
    call(
        exec,
        &b.devices[0],
        "mailbox_set",
        json!({"choice":"custom", "sources":[source]}),
    )
    .await?;
    poll(
        exec,
        &b.devices[0],
        "coverage_mailbox_state",
        json!({}),
        |v| {
            v["sources"].as_array().is_some_and(|rows| {
                rows.len() == 1 && rows[0]["storeId"] == store_id && rows[0]["published"] == true
            })
        },
    )
    .await?;
    poll(exec, &b.devices[0], "mailbox_status", json!({}), |v| {
        v["choice"] == "custom"
            && v["status"] == "configured"
            && v["customSources"] == json!([source])
            && v["configuredStores"]
                .as_array()
                .is_some_and(|ids| ids.contains(&json!(store_id)))
    })
    .await?;
    let aid = exec.real_account(&a.id).ok_or("sender missing")?;
    let bid = exec.real_account(&b.id).ok_or("recipient missing")?;
    // A provider preference does not rewrite a previously issued signed ticket.
    // Fresh R is the supported authenticated re-sync of an established contact.
    let invite = call(exec, &a.devices[0], "friend_code", json!({"kind":"invite"})).await?;
    call(
        exec,
        &b.devices[0],
        "request_friend",
        json!({"kind":"invite","code":invite["code"],
        "displayName":b.display_name,"expectedAccountId":aid}),
    )
    .await?;
    poll(
        exec,
        &a.devices[0],
        "coverage_mailbox_state",
        json!({"peer":bid}),
        |v| v["peerTicket"]["sources"] == json!([store_id]),
    )
    .await?;
    super::mailbox::confirm_handoff(exec, &a, &b, &aid, &bid).await?;
    stores.down(0).await?;
    stores.down(1).await?;
    offline_delivery(exec).await?;
    poll(exec, &b.devices[0], "mailbox_status", json!({}), |v| {
        v["status"] == "configured" && v["deliveryHealth"] == "healthy"
    })
    .await?;
    Ok(())
}

pub(super) async fn write_recovery(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let (a, b, _, bid) = super::pair(exec)?;
    ready(exec, &a.devices[0], 2).await?;
    ready(exec, &b.devices[0], 2).await?;
    stores.down(1).await?;
    super::online(exec, &b, false).await?;
    let hits = stores.fail_next_write(0)?;
    call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":bid,"text":"coverage I/O trigger"}),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while hits.load(std::sync::atomic::Ordering::SeqCst) != 1 {
        if tokio::time::Instant::now() >= deadline {
            return Err("write fault was never exercised".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    // Neither store is reopened: the next independent write must recover in place.
    offline_delivery(exec).await
}
