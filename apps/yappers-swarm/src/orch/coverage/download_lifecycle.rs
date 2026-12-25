//! Coverage 55: attachment download lifecycle for a 64 MiB Space file and a
//! 64 MiB DM file. Cancel mid-download then download again; restart the
//! downloader mid-download; the only holder goes away and comes back; two
//! holders with one gone mid-download; a network change on the downloader;
//! and removing a downloaded local copy before downloading it again. Every
//! completed run hashes to the sent SHA-256 and leaves no running download
//! entry behind.

use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

const FILE_BYTES: u64 = 64 * 1024 * 1024;
const THROTTLE_STEP: u64 = 1024 * 1024;
const THROTTLE_MS: u64 = 120;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Space,
    Dm,
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    nonce: String,
    file_name: String,
    sha256: String,
    space: String,
    channel: String,
    peer_name: String,
}

fn file_name(label: &str) -> String {
    format!("lifecycle-{label}.bin")
}

async fn send_space(
    exec: &Exec,
    owner: &str,
    space: &str,
    channel: &str,
    receiver: &str,
    label: &str,
) -> Result<Item, String> {
    let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("coverage-download-{label}"));
    let name = file_name(label);
    let sent = call(
        exec,
        owner,
        "send_space_files",
        json!({
            "spaceId":space,
            "channelId":channel,
            "text":crate::nonce::item_marker(&nonce),
            "files":[{
                "name":name,
                "kind":"bin",
                "seed":exec.config.seed,
                "size":FILE_BYTES,
            }],
        }),
    )
    .await?;
    poll(
        exec,
        receiver,
        "space_find",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
        |_| true,
    )
    .await?;
    Ok(Item {
        kind: Kind::Space,
        nonce,
        file_name: name,
        sha256: sent["files"][0]["sha256"]
            .as_str()
            .ok_or("space file hash")?
            .to_owned(),
        space: space.to_owned(),
        channel: channel.to_owned(),
        peer_name: String::new(),
    })
}

async fn send_dm(
    exec: &Exec,
    sender: &str,
    peer: &str,
    peer_name: &str,
    receiver: &str,
    label: &str,
) -> Result<Item, String> {
    let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("coverage-download-{label}"));
    let name = file_name(label);
    let sent = call(
        exec,
        sender,
        "send_dm_files",
        json!({
            "peer":peer,
            "text":crate::nonce::item_marker(&nonce),
            "files":[{
                "name":name,
                "kind":"bin",
                "seed":exec.config.seed,
                "size":FILE_BYTES,
            }],
        }),
    )
    .await?;
    super::wait_dm(exec, receiver, peer_name, &nonce).await?;
    Ok(Item {
        kind: Kind::Dm,
        nonce,
        file_name: name,
        sha256: sent["files"][0]["sha256"]
            .as_str()
            .ok_or("DM file hash")?
            .to_owned(),
        space: String::new(),
        channel: String::new(),
        peer_name: peer_name.to_owned(),
    })
}

async fn attachment(exec: &Exec, device: &str, item: &Item) -> Result<Value, String> {
    match item.kind {
        Kind::Space => {
            let message = call(
                exec,
                device,
                "space_find",
                json!({
                    "spaceId":item.space,
                    "channelId":item.channel,
                    "nonce":item.nonce,
                }),
            )
            .await?;
            message["content"]["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| row["fileName"].as_str() == Some(item.file_name.as_str()))
                .cloned()
                .ok_or_else(|| "Space attachment missing".to_owned())
        }
        Kind::Dm => {
            let message = call(
                exec,
                device,
                "dm_find",
                json!({"peer":item.peer_name,"nonce":item.nonce}),
            )
            .await?;
            message["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| row["fileName"].as_str() == Some(item.file_name.as_str()))
                .cloned()
                .ok_or_else(|| "DM attachment missing".to_owned())
        }
    }
}

async fn state_of(exec: &Exec, device: &str, item: &Item) -> Result<String, String> {
    Ok(attachment(exec, device, item).await?["state"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

fn progress_id(item: &Item, attachment: &Value) -> String {
    match item.kind {
        Kind::Space => attachment["originOperationId"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        Kind::Dm => attachment["contentId"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    }
}

async fn progress_entry(exec: &Exec, device: &str, id: &str) -> Result<Option<Value>, String> {
    let rows = call(exec, device, "attachment_progress", json!({})).await?;
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["id"] == id)
        .cloned())
}

async fn fetch_status(exec: &Exec, device: &str, item: &Item) -> Result<Value, String> {
    call(
        exec,
        device,
        "fetch_status",
        json!({"nonce":item.nonce,"fileName":item.file_name}),
    )
    .await
}

async fn fetch_error(exec: &Exec, device: &str, item: &Item) -> Result<Option<String>, String> {
    let status = fetch_status(exec, device, item).await?;
    if status["state"] == "error" {
        return Ok(status["code"].as_str().map(str::to_owned));
    }
    Ok(None)
}

fn state_is_active(kind: Kind, state: &str) -> bool {
    match kind {
        Kind::Space => matches!(state, "waiting" | "pending" | "downloading"),
        Kind::Dm => matches!(state, "waiting" | "downloading"),
    }
}

fn state_is_settled(kind: Kind, state: &str) -> bool {
    match kind {
        Kind::Space => matches!(state, "not_downloaded" | "invalid"),
        Kind::Dm => matches!(state, "not_downloaded" | "failed"),
    }
}

async fn wait_progress(
    exec: &Exec,
    device: &str,
    item: &Item,
    at_least: u64,
    below: u64,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(code) = fetch_error(exec, device, item).await?
            && code != "attachment_fetch_cancelled"
        {
            return Err(code);
        }
        let row = attachment(exec, device, item).await?;
        let id = progress_id(item, &row);
        if let Some(entry) = progress_entry(exec, device, &id).await? {
            let received = entry["receivedBytes"].as_u64().unwrap_or(0);
            if received >= at_least && received < below {
                return Ok(entry);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "the download never showed progress for {}",
                item.file_name
            ));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_progress_or_done(
    exec: &Exec,
    device: &str,
    item: &Item,
    at_least: u64,
    below: u64,
) -> Result<Option<Value>, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if state_of(exec, device, item).await? == "available" {
            return Ok(None);
        }
        if let Some(code) = fetch_error(exec, device, item).await?
            && code != "attachment_fetch_cancelled"
        {
            return Err(code);
        }
        let row = attachment(exec, device, item).await?;
        let id = progress_id(item, &row);
        if let Some(entry) = progress_entry(exec, device, &id).await? {
            let received = entry["receivedBytes"].as_u64().unwrap_or(0);
            if received >= at_least && received < below {
                return Ok(Some(entry));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "the download never showed progress or finished for {}",
                item.file_name
            ));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_state(exec: &Exec, device: &str, item: &Item, wanted: &str) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(240);
    loop {
        if state_of(exec, device, item).await? == wanted {
            return Ok(());
        }
        if wanted == "available"
            && let Some(code) = fetch_error(exec, device, item).await?
            && code != "attachment_fetch_cancelled"
        {
            return Err(code);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{} never read {wanted}: {}",
                item.file_name,
                state_of(exec, device, item).await?
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn wait_cancelled(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        let state = state_of(exec, device, item).await?;
        let row = attachment(exec, device, item).await?;
        let id = progress_id(item, &row);
        let progress = progress_entry(exec, device, &id).await?.is_some();
        if !progress && state_is_settled(item.kind, &state) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{} did not settle after cancel: state {state}, progress {progress}",
                item.file_name
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn wait_transfer_stopped(exec: &Exec, device: &str, item: &Item) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        let state = state_of(exec, device, item).await?;
        let row = attachment(exec, device, item).await?;
        let id = progress_id(item, &row);
        let progress = progress_entry(exec, device, &id).await?.is_some();
        if !progress && state != "downloading" {
            return Ok(state);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{} stayed in flight with no holder: state {state}, progress {progress}",
                item.file_name
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn no_ghost(exec: &Exec, device: &str) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let rows = call(exec, device, "attachment_progress", json!({})).await?;
        if rows.as_array().is_some_and(Vec::is_empty) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("a download entry stayed behind: {rows}"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn verify(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    let mut input = json!({"nonce":item.nonce,"fileName":item.file_name});
    match item.kind {
        Kind::Space => {
            input["kind"] = json!("space");
            input["spaceId"] = json!(item.space);
            input["channelId"] = json!(item.channel);
        }
        Kind::Dm => {
            input["kind"] = json!("dm");
            input["peer"] = json!(item.peer_name);
        }
    }
    let got = call(exec, device, "fetch_verify", json!({"items":[input]})).await?;
    let result = &got["results"][0];
    if result["ok"] != true || result["sha256"] != item.sha256 {
        return Err(format!("final bytes differ: {result}"));
    }
    no_ghost(exec, device).await?;
    exec.log.write(&json!({
        "event": "coverage_55_verified",
        "file": item.file_name,
        "sha256": result["sha256"],
        "size": result["size"],
    }));
    Ok(())
}

async fn start(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    let args = match item.kind {
        Kind::Space => json!({
            "spaceId":item.space,
            "channelId":item.channel,
            "nonce":item.nonce,
            "fileName":item.file_name,
        }),
        Kind::Dm => json!({
            "peer":item.peer_name,
            "nonce":item.nonce,
            "fileName":item.file_name,
        }),
    };
    let command = match item.kind {
        Kind::Space => "space_fetch_start",
        Kind::Dm => "dm_fetch_start",
    };
    call(exec, device, command, args).await.map(|_| ())
}

async fn cancel(exec: &Exec, device: &str, item: &Item) -> Result<bool, String> {
    match item.kind {
        Kind::Space => {
            let row = attachment(exec, device, item).await?;
            let origin = row["originOperationId"]
                .as_str()
                .ok_or("origin missing")?
                .to_owned();
            let cancelled = call(
                exec,
                device,
                "space_fetch_cancel",
                json!({
                    "spaceId":item.space,
                    "channelId":item.channel,
                    "originOperationId":origin,
                }),
            )
            .await?["cancelled"]
                .as_bool()
                .unwrap_or(false);
            Ok(cancelled)
        }
        Kind::Dm => {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            loop {
                let row = call(
                    exec,
                    device,
                    "dm_find",
                    json!({"peer":item.peer_name,"nonce":item.nonce}),
                )
                .await?;
                let file = row["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|row| row["fileName"].as_str() == Some(item.file_name.as_str()))
                    .cloned()
                    .ok_or_else(|| "DM attachment missing".to_owned())?;
                if let Some(cancel_id) = file["fetchCancelId"].as_str() {
                    let cancelled = call(
                        exec,
                        device,
                        "dm_fetch_cancel",
                        json!({
                            "peer":item.peer_name,
                            "deliveryId":row["deliveryId"],
                            "contentId":file["contentId"],
                            "fetchCancelId":cancel_id,
                        }),
                    )
                    .await?["cancelled"]
                        .as_bool()
                        .unwrap_or(false);
                    return Ok(cancelled);
                }
                if file["state"] == "waiting" {
                    let cancelled = call(
                        exec,
                        device,
                        "dm_wait_cancel",
                        json!({
                            "peer":item.peer_name,
                            "deliveryId":row["deliveryId"],
                            "contentId":file["contentId"],
                        }),
                    )
                    .await?["cancelled"]
                        .as_bool()
                        .unwrap_or(false);
                    return Ok(cancelled);
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err("the DM download never published a fetch cancel id".into());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn remove(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    let row = attachment(exec, device, item).await?;
    let expected = json!({
        "fileName":row["fileName"],
        "mediaType":row["mediaType"],
        "plaintextBytes":row["plaintextBytes"],
    });
    let target = match item.kind {
        Kind::Space => {
            let message = call(
                exec,
                device,
                "space_find",
                json!({
                    "spaceId":item.space,
                    "channelId":item.channel,
                    "nonce":item.nonce,
                }),
            )
            .await?;
            json!({"space":[
                item.space,
                item.channel,
                message["createOperationId"],
                row["originOperationId"],
            ]})
        }
        Kind::Dm => {
            let message = call(
                exec,
                device,
                "dm_find",
                json!({"peer":item.peer_name,"nonce":item.nonce}),
            )
            .await?;
            json!({"dm":[item.peer_name,message["deliveryId"],row["contentId"]]})
        }
    };
    call(
        exec,
        device,
        "remove_download",
        json!({"target":target,"expected":expected}),
    )
    .await?;
    wait_state(exec, device, item, "not_downloaded").await?;
    Ok(())
}

async fn reset_downloader(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    let state = state_of(exec, device, item).await?;
    let row = attachment(exec, device, item).await?;
    let id = progress_id(item, &row);
    let progress = progress_entry(exec, device, &id).await?.is_some();
    if state == "available" {
        remove(exec, device, item).await?;
    } else if progress || state_is_active(item.kind, &state) {
        let _ = cancel(exec, device, item).await?;
        wait_cancelled(exec, device, item).await?;
    }
    no_ghost(exec, device).await?;
    Ok(())
}

async fn throttle(exec: &Exec, device: &str) -> Result<(), String> {
    call(
        exec,
        device,
        "attachment_throttle",
        json!({"stepBytes":THROTTLE_STEP,"delayMs":THROTTLE_MS}),
    )
    .await
    .map(|_| ())
}

async fn unthrottle(exec: &Exec, device: &str) -> Result<(), String> {
    call(
        exec,
        device,
        "attachment_throttle",
        json!({"stepBytes":0,"delayMs":0}),
    )
    .await
    .map(|_| ())
}

async fn cancel_then_again(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    reset_downloader(exec, device, item).await?;
    throttle(exec, device).await?;
    start(exec, device, item).await?;
    let before = wait_progress(exec, device, item, 1, FILE_BYTES).await?;
    let cancelled = cancel(exec, device, item).await?;
    if !cancelled {
        return Err("the mid-download cancel answered false".into());
    }
    wait_cancelled(exec, device, item).await?;
    no_ghost(exec, device).await?;
    start(exec, device, item).await?;
    let first = wait_progress_or_done(exec, device, item, 0, FILE_BYTES).await?;
    let resumed = first
        .as_ref()
        .and_then(|entry| entry["receivedBytes"].as_u64())
        .is_some_and(|received| received > 0);
    wait_state(exec, device, item, "available").await?;
    unthrottle(exec, device).await?;
    verify(exec, device, item).await?;
    exec.log.write(&json!({
        "event": "coverage_55_cancel",
        "file": item.file_name,
        "cancelledAt": before["receivedBytes"],
        "resumed": resumed,
    }));
    Ok(())
}

async fn restart_then_again(
    exec: &Exec,
    device: &str,
    item: &Item,
    account: &crate::orch::plan::PlanAccount,
) -> Result<(), String> {
    reset_downloader(exec, device, item).await?;
    throttle(exec, device).await?;
    start(exec, device, item).await?;
    let before = wait_progress(exec, device, item, 1, FILE_BYTES).await?;
    let slot = exec.fleet.slot(device).ok_or("downloader slot")?;
    exec.fleet.kill(&slot).await;
    online(exec, account, true).await?;
    throttle(exec, device).await?;
    start(exec, device, item).await?;
    let first = wait_progress_or_done(exec, device, item, 0, FILE_BYTES).await?;
    let resumed = first
        .as_ref()
        .and_then(|entry| entry["receivedBytes"].as_u64())
        .is_some_and(|received| received > 0);
    wait_state(exec, device, item, "available").await?;
    unthrottle(exec, device).await?;
    verify(exec, device, item).await?;
    exec.log.write(&json!({
        "event": "coverage_55_restart",
        "file": item.file_name,
        "killedAt": before["receivedBytes"],
        "resumed": resumed,
    }));
    Ok(())
}

async fn holder_offline(
    exec: &Exec,
    device: &str,
    item: &Item,
    holder: &crate::orch::plan::PlanAccount,
    holder_device: &str,
) -> Result<(), String> {
    reset_downloader(exec, device, item).await?;
    throttle(exec, device).await?;
    start(exec, device, item).await?;
    wait_progress(exec, device, item, 1, FILE_BYTES).await?;
    let slot = exec.fleet.slot(holder_device).ok_or("holder slot")?;
    exec.fleet.quit(&slot, Duration::from_secs(3)).await;
    // The transfer must stop while no holder exists; `waiting`/`pending` is
    // only accepted once the progress entry is gone. Then the app must bring
    // the fetch back itself when the holder returns, so a fetch left
    // stuck in its retry wait fails here.
    let stopped = wait_transfer_stopped(exec, device, item).await?;
    if stopped == "available" {
        return Err("the file completed after its only holder was killed".into());
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    if state_of(exec, device, item).await? == "available" {
        return Err("the file completed while its only holder was still offline".into());
    }
    online(exec, holder, true).await?;
    wait_state(exec, device, item, "available").await?;
    unthrottle(exec, device).await?;
    verify(exec, device, item).await?;
    exec.log.write(&json!({
        "event": "coverage_55_holder_offline",
        "file": item.file_name,
        "holder": holder_device,
    }));
    Ok(())
}

async fn wait_after_a_restart(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    for attempt in 0..3 {
        match wait_state(exec, device, item, "available").await {
            Ok(()) => return Ok(()),
            // A DM transfer that lost its holder may fail its first new GET
            // while the holder's session comes back; a person asks again.
            Err(code)
                if item.kind == Kind::Dm
                    && code == "dm_attachment_transfer_failed"
                    && attempt < 2 =>
            {
                tokio::time::sleep(Duration::from_secs(2)).await;
                start(exec, device, item).await?;
            }
            Err(code) => return Err(code),
        }
    }
    Err("the restarted download never settled".into())
}

async fn two_holders(
    exec: &Exec,
    device: &str,
    item: &Item,
    holder_device: &str,
) -> Result<(), String> {
    reset_downloader(exec, device, item).await?;
    throttle(exec, device).await?;
    start(exec, device, item).await?;
    wait_progress(exec, device, item, 1, FILE_BYTES).await?;
    let slot = exec.fleet.slot(holder_device).ok_or("second holder slot")?;
    exec.fleet.quit(&slot, Duration::from_secs(3)).await;
    wait_state(exec, device, item, "available").await?;
    unthrottle(exec, device).await?;
    verify(exec, device, item).await?;
    exec.log.write(&json!({
        "event": "coverage_55_two_holders",
        "file": item.file_name,
        "offlineHolder": holder_device,
    }));
    Ok(())
}

async fn network_change(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    reset_downloader(exec, device, item).await?;
    throttle(exec, device).await?;
    start(exec, device, item).await?;
    wait_progress(exec, device, item, 1, FILE_BYTES).await?;
    call(exec, device, "fault_network_change", json!({})).await?;
    tokio::time::sleep(Duration::from_secs(5)).await;
    if state_of(exec, device, item).await? != "available" {
        start(exec, device, item).await?;
    }
    wait_after_a_restart(exec, device, item).await?;
    unthrottle(exec, device).await?;
    verify(exec, device, item).await?;
    exec.log.write(&json!({
        "event": "coverage_55_network_change",
        "file": item.file_name,
    }));
    Ok(())
}

async fn remove_then_again(exec: &Exec, device: &str, item: &Item) -> Result<(), String> {
    start(exec, device, item).await?;
    wait_state(exec, device, item, "available").await?;
    verify(exec, device, item).await?;
    remove(exec, device, item).await?;
    start(exec, device, item).await?;
    wait_state(exec, device, item, "available").await?;
    verify(exec, device, item).await?;
    exec.log.write(&json!({
        "event": "coverage_55_remove",
        "file": item.file_name,
    }));
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let c = &exec.plan.accounts[2];
    let a_d2 = a.devices.get(1).ok_or("second author device")?;
    let b_d2 = b.devices.get(1).ok_or("second recipient device")?;

    // The DM first, while the fixture's contact authority is quiet; a Space
    // setup's sync traffic right after the pair can race a large DM send.
    let cancel_dm = send_dm(exec, &a.devices[0], &bid, &aid, &b.devices[0], "cancel-dm").await?;
    let (space, channel) = super::spaces::space_pair(exec, &a, &b, &bid).await?;
    let space_id = space.as_str().ok_or("space id")?.to_owned();
    let channel_id = channel.as_str().ok_or("channel id")?.to_owned();
    let input = json!({"spaceId":space_id.clone(),"targetAccountId":exec.real_account(&c.id).ok_or("C id")?});
    let invite = call(exec, &a.devices[0], "invite_link", input).await?;
    call(
        exec,
        &c.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space_id.clone(),"joinHistory":"all"}),
    )
    .await?;
    super::spaces::joined_membership(
        exec,
        &a,
        c,
        &exec.real_account(&c.id).ok_or("C id")?,
        &space,
    )
    .await?;
    let cancel_space = send_space(
        exec,
        &a.devices[0],
        &space_id,
        &channel_id,
        &b.devices[0],
        "cancel-space",
    )
    .await?;
    let b_device = &b.devices[0];

    cancel_then_again(exec, b_device, &cancel_space).await?;
    cancel_then_again(exec, b_device, &cancel_dm).await?;

    let restart_space = send_space(
        exec,
        &a.devices[0],
        &space_id,
        &channel_id,
        &b.devices[0],
        "restart-space",
    )
    .await?;
    let restart_dm = send_dm(exec, &a.devices[0], &bid, &aid, &b.devices[0], "restart-dm").await?;
    restart_then_again(exec, b_device, &restart_space, &b).await?;
    restart_then_again(exec, b_device, &restart_dm, &b).await?;

    // Only A-d1 holds these; A-d2 stays offline for the DM case.
    let holder_space = send_space(
        exec,
        &a.devices[0],
        &space_id,
        &channel_id,
        &b.devices[0],
        "holder-space",
    )
    .await?;
    holder_offline(exec, b_device, &holder_space, &a, &a.devices[0]).await?;
    // The Space retry restarted both author devices; keep the DM's second
    // device out of the only-holder window too, and only then send its file.
    let a_d2_slot = exec.fleet.slot(a_d2).ok_or("second author slot")?;
    exec.fleet.quit(&a_d2_slot, Duration::from_secs(3)).await;
    let holder_dm = send_dm(exec, &a.devices[0], &bid, &aid, &b.devices[0], "holder-dm").await?;
    holder_offline(exec, b_device, &holder_dm, &a, &a.devices[0]).await?;
    online(exec, &a, true).await?;

    // A second holder exists for each of these, then goes offline mid-download.
    let two_space = send_space(
        exec,
        &a.devices[0],
        &space_id,
        &channel_id,
        &b.devices[0],
        "two-space",
    )
    .await?;
    let two_dm = send_dm(exec, &a.devices[0], &bid, &aid, &b.devices[0], "two-dm").await?;
    let c_holder = &c.devices[0];
    poll(
        exec,
        c_holder,
        "space_find",
        json!({"spaceId":space_id,"channelId":channel_id,"nonce":two_space.nonce.clone()}),
        |_| true,
    )
    .await?;
    start(exec, c_holder, &two_space).await?;
    wait_state(exec, c_holder, &two_space, "available").await?;
    poll(
        exec,
        b_d2,
        "dm_find",
        json!({"peer":aid,"nonce":two_dm.nonce.clone()}),
        |_| true,
    )
    .await?;
    start(exec, b_d2, &two_dm).await?;
    wait_state(exec, b_d2, &two_dm, "available").await?;
    two_holders(exec, b_device, &two_space, c_holder).await?;
    two_holders(exec, b_device, &two_dm, b_d2).await?;

    let net_space = send_space(
        exec,
        &a.devices[0],
        &space_id,
        &channel_id,
        &b.devices[0],
        "net-space",
    )
    .await?;
    let net_dm = send_dm(exec, &a.devices[0], &bid, &aid, &b.devices[0], "net-dm").await?;
    network_change(exec, b_device, &net_space).await?;
    network_change(exec, b_device, &net_dm).await?;

    let remove_space = send_space(
        exec,
        &a.devices[0],
        &space_id,
        &channel_id,
        &b.devices[0],
        "remove-space",
    )
    .await?;
    let remove_dm = send_dm(exec, &a.devices[0], &bid, &aid, &b.devices[0], "remove-dm").await?;
    remove_then_again(exec, b_device, &remove_space).await?;
    remove_then_again(exec, b_device, &remove_dm).await?;

    exec.log.write(&json!({
        "event": "coverage_55_summary",
        "spaceSha256": remove_space.sha256,
        "dmSha256": remove_dm.sha256,
        "spaceFile": remove_space.file_name,
        "dmFile": remove_dm.file_name,
        "fileBytes": FILE_BYTES,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Kind, state_is_active, state_is_settled};

    #[test]
    fn a_space_wait_is_active_and_only_a_terminal_state_is_settled() {
        assert!(state_is_active(Kind::Space, "waiting"));
        assert!(state_is_active(Kind::Space, "pending"));
        assert!(!state_is_active(Kind::Space, "not_downloaded"));
        assert!(!state_is_active(Kind::Space, "available"));
        assert!(state_is_settled(Kind::Space, "not_downloaded"));
        assert!(!state_is_settled(Kind::Space, "waiting"));
        assert!(!state_is_settled(Kind::Space, "available"));
        assert!(state_is_active(Kind::Dm, "waiting"));
        assert!(!state_is_settled(Kind::Dm, "waiting"));
    }
}
