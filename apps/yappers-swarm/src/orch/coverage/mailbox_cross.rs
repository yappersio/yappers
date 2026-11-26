//! Coverage 54: two bots homed on different mailbox stores from the run's
//! two-entry test catalog. A DM written while the receiver is offline lands in
//! its own store and is delivered when it comes back. Runs on the public
//! network with an external `file:` catalog, and locally on the run-owned pair.

use super::{call, online, pair, poll, wait_dm};
use crate::mailbox::coverage::Stores;
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

async fn sources(exec: &Exec, stores: Option<&mut Stores>) -> Result<Vec<Value>, String> {
    if let Some(stores) = stores {
        return Ok(stores.sources.iter().take(2).cloned().collect());
    }
    // The external file:<catalog> path goes through the product reader the
    // bot's mailbox setup uses, including its versioned envelope.
    let answer = call(
        exec,
        &exec.plan.accounts[0].devices[0],
        "mailbox_sources",
        json!({}),
    )
    .await?;
    answer["sources"]
        .as_array()
        .cloned()
        .ok_or_else(|| "mailbox_sources answered no store list".to_owned())
}

fn two_distinct_stores(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && a != b
}

async fn home(exec: &Exec, device: &str, source: &Value, store_id: &str) -> Result<(), String> {
    let checked = call(
        exec,
        device,
        "mailbox_check",
        json!({"choice":"custom","sources":[source]}),
    )
    .await?;
    if checked
        .as_array()
        .is_none_or(|rows| rows.is_empty() || rows.iter().any(|row| row["reason"].is_string()))
    {
        return Err(format!("mailbox check refused the store: {checked}"));
    }
    call(
        exec,
        device,
        "mailbox_confirm",
        json!({
            "settings":{"choice":"custom","sources":[source]},
            "confirmation":"I know what I'm doing",
            "language":"en",
        }),
    )
    .await?;
    poll(exec, device, "coverage_mailbox_state", json!({}), |state| {
        state["sources"].as_array().is_some_and(|rows| {
            rows.len() == 1 && rows[0]["storeId"] == store_id && rows[0]["published"] == true
        })
    })
    .await?;
    Ok(())
}

fn store_id(source: &Value) -> Result<String, String> {
    let id: hub_core::mailbox::ids::StoreId =
        serde_json::from_value(source["storeId"].clone()).map_err(|error| error.to_string())?;
    Ok(crate::hex(id.as_bytes()))
}

pub(super) async fn run(exec: &Exec, stores: Option<&mut Stores>) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let sources = sources(exec, stores).await?;
    if sources.len() < 2 {
        return Err(format!(
            "mailbox_cross needs a two-store catalog, got {}",
            sources.len()
        ));
    }
    let a_store = store_id(&sources[0])?;
    let b_store = store_id(&sources[1])?;
    if !two_distinct_stores(&a_store, &b_store) {
        return Err("the two catalog entries do not name two stores".into());
    }
    home(exec, &a.devices[0], &sources[0], &a_store).await?;
    home(exec, &b.devices[0], &sources[1], &b_store).await?;
    for (device, peer, wanted) in [
        (&a.devices[0], &bid, &a_store),
        (&b.devices[0], &aid, &b_store),
    ] {
        let status = call(exec, device, "mailbox_status", json!({})).await?;
        if status["configuredStores"].as_array().map(Vec::len) != Some(1)
            || status["configuredStores"][0].as_str() != Some(wanted.as_str())
        {
            return Err(format!("{device} is not homed on its store: {status}"));
        }
        poll(
            exec,
            device,
            "coverage_mailbox_state",
            json!({"peer":peer}),
            |state| state["peerTicket"]["ticket"] == true,
        )
        .await?;
    }

    online(exec, &b, false).await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-mailbox-cross");
    let sent = call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while super::mailbox::progress(exec, &a.devices[0], &sent["deliveryId"]).await? != "sent" {
        if tokio::time::Instant::now() >= deadline {
            return Err("the offline DM never reached the sender's mailbox Sent".into());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    online(exec, &b, true).await?;
    wait_dm(exec, &b.devices[0], &aid, &nonce).await?;

    exec.log.write(&json!({
        "event": "coverage_54_mailbox_cross",
        "aStore": a_store,
        "bStore": b_store,
        "offlineDelivery": nonce,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::two_distinct_stores;

    #[test]
    fn two_store_ids_must_be_present_and_different() {
        assert!(two_distinct_stores("61", "62"));
        assert!(!two_distinct_stores("61", "61"));
        assert!(!two_distinct_stores("", "62"));
    }
}
