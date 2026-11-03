use super::{call, online, pair, wait_dm};
use crate::orch::exec::Exec;
use serde_json::json;

pub(super) async fn known_contacts(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    // Warm both route directions, then force a fresh inbound connection.
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-pressure-warm");
    call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
    online(exec, &a, false).await?;
    let held = super::poll(
        exec,
        &b.devices[0],
        "coverage_inbound_pressure",
        json!({"enabled":true}),
        |_| true,
    )
    .await?;
    let count = held["held"].as_u64().unwrap_or(0);
    if count == 0 || Some(count) != held["limit"].as_u64() || held["unknownRefused"] != true {
        return Err(format!("inbound pressure not established: {held}"));
    }
    let result = async {
        online(exec, &a, true).await?;
        // Refuse both mailboxes, so mailbox fallback cannot hide a failed inbound path.
        let catalog = call(exec, &a.devices[0], "mailbox_catalog", json!({})).await?;
        let deny: Vec<_> = catalog["stores"]
            .as_array()
            .ok_or("stores missing")?
            .iter()
            .flat_map(|store| store["endpoints"].as_array().into_iter().flatten().cloned())
            .collect();
        call(exec, &a.devices[0], "coverage_deny", json!({"deny":deny})).await?;
        let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-pressure-known");
        call(
            exec,
            &a.devices[0],
            "send_dm",
            json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
        Ok(())
    }
    .await;
    let released = call(
        exec,
        &b.devices[0],
        "coverage_inbound_pressure",
        json!({"enabled":false}),
    )
    .await?;
    if released["released"] != held["held"] {
        return Err("inbound pressure disappeared before delivery completed".into());
    }
    result
}

pub(super) async fn network_restart(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let device = &a.devices[0];
    super::poll(exec, device, "info", json!({}), |v| v["network"] == "ready").await?;
    call(
        exec,
        device,
        "coverage_network_start_fault",
        json!({"arm":true}),
    )
    .await?;
    let urls: Vec<_> = hub_net::default_relay_map()
        .urls::<Vec<_>>()
        .iter()
        .map(ToString::to_string)
        .collect();
    // One settings action only: neither a second restart command nor process restart may recover it.
    let _ = call(
        exec,
        device,
        "fault_relays",
        json!({"choice":"custom", "urls":urls}),
    )
    .await;
    super::poll(
        exec,
        device,
        "coverage_network_start_fault",
        json!({}),
        |v| v["attempts"].as_u64().is_some_and(|n| n >= 2),
    )
    .await?;
    super::poll(exec, device, "info", json!({}), |v| v["network"] == "ready").await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-restart-recovered");
    call(
        exec,
        device,
        "send_dm",
        json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
    Ok(())
}
