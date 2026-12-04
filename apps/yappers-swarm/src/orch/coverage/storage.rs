//! Coverage 84, `storage` (2026-12-04): Settings > Storage on real files. A sends B a DM file
//! and a Space file; B manages its copies.
//!
//! - **Listed.** B's storage snapshot lists both received files.
//! - **Last copy.** Deleting the DM file without confirming is refused `storage_last_copy`
//!   (the peer may need it); A deleting its own Space upload without confirming is refused the
//!   same way.
//! - **Deleted, then fetched again.** Confirmed, B's DM copy goes and the snapshot lists it no
//!   more; B fetches it again from A, byte for byte.
//! - **Unshared.** B unshares the Space and the snapshot says so; sharing again clears it.
//! - **Pruned.** A dry run of the Space counts B's copy and deletes nothing; the prune then
//!   removes it.
//! - **Cache cleared.** After `clear_content_cache` B still fetches the DM file again.

use super::{call, pair, poll, refused, spaces, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

fn row(snapshot: &Value, name: &str) -> Option<Value> {
    snapshot["files"]
        .as_array()?
        .iter()
        .find(|row| row["name"] == name)
        .cloned()
}

fn item(row: &Value) -> Value {
    json!({
        "key": row["key"],
        "name": row["name"],
        "mediaType": row["mediaType"],
        "bytes": row["bytes"],
    })
}

async fn fetched(exec: &Exec, device: &str, item: Value, sha256: &Value) -> Result<(), String> {
    let got = call(exec, device, "fetch_verify", json!({"items": [item]})).await?;
    let result = &got["results"][0];
    if result["ok"] != true || result["sha256"] != *sha256 {
        return Err(format!(
            "{device} did not fetch the file byte for byte: {result}"
        ));
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let (sender, device) = (&a.devices[0], &b.devices[0]);
    let seed = exec.config.seed;

    // The DM file.
    let nonce = crate::nonce::item_nonce(seed, "coverage-84-dm");
    let dm_name = format!("storage-dm-{}.bin", &nonce[..8]);
    let sent = call(
        exec,
        sender,
        "send_dm_files",
        json!({
            "peer": bid,
            "text": crate::nonce::item_marker(&nonce),
            "files": [{"name": dm_name, "size": 48_000, "seed": seed ^ 0x84}],
        }),
    )
    .await?;
    let dm_sha = sent["files"][0]["sha256"].clone();
    wait_dm(exec, device, &aid, &nonce).await?;
    let dm_item = json!({"kind": "dm", "peer": aid, "nonce": nonce, "fileName": dm_name});
    fetched(exec, device, dm_item.clone(), &dm_sha).await?;

    // The Space file.
    let (space, channel) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let space_nonce = crate::nonce::item_nonce(seed, "coverage-84-space");
    let space_name = format!("storage-space-{}.bin", &space_nonce[..8]);
    let sent = call(
        exec,
        sender,
        "send_space_files",
        json!({
            "spaceId": space,
            "channelId": channel,
            "text": crate::nonce::item_marker(&space_nonce),
            "files": [{"name": space_name, "size": 36_000, "seed": seed ^ 0x48}],
        }),
    )
    .await?;
    let space_sha = sent["files"][0]["sha256"].clone();
    let space_item = json!({
        "kind": "space", "spaceId": space, "channelId": channel,
        "nonce": space_nonce, "fileName": space_name, "messageWaitMs": 60_000,
    });
    fetched(exec, device, space_item.clone(), &space_sha).await?;

    let snapshot = poll(exec, device, "storage_snapshot", json!({}), |v| {
        row(v, &dm_name).is_some() && row(v, &space_name).is_some()
    })
    .await
    .map_err(|error| format!("B's storage does not list both files: {error}"))?;
    let dm_row = row(&snapshot, &dm_name).ok_or("DM row")?;
    let space_row = row(&snapshot, &space_name).ok_or("Space row")?;

    // The last-copy guard.
    let refusal = refused(
        call(
            exec,
            device,
            "storage_delete",
            json!({"items": [item(&dm_row)]}),
        )
        .await,
    )?;
    if refusal != "storage_last_copy" {
        return Err(format!("an unconfirmed DM delete was refused {refusal}"));
    }
    let own = poll(exec, sender, "storage_snapshot", json!({}), |v| {
        row(v, &space_name).is_some_and(|row| row["ownUpload"] == true)
    })
    .await?;
    let own_row = row(&own, &space_name).ok_or("A's own upload row")?;
    let refusal = refused(
        call(
            exec,
            sender,
            "storage_delete",
            json!({"items": [item(&own_row)]}),
        )
        .await,
    )?;
    if refusal != "storage_last_copy" {
        return Err(format!(
            "A's unconfirmed delete of its only upload was refused {refusal}"
        ));
    }

    // Confirmed: gone, then fetched again.
    let deleted = call(
        exec,
        device,
        "storage_delete",
        json!({"items": [item(&dm_row)], "confirmLastCopy": true}),
    )
    .await?;
    if deleted["removed"] != 1 {
        return Err(format!("the confirmed delete answered {deleted}"));
    }
    poll(exec, device, "storage_snapshot", json!({}), |v| {
        v["files"].is_array() && row(v, &dm_name).is_none()
    })
    .await?;
    fetched(exec, device, dm_item.clone(), &dm_sha).await?;

    // Unshared and shared again.
    let scope = space_row["scopeKey"].clone();
    for unshared in [true, false] {
        call(
            exec,
            device,
            "storage_unshare",
            json!({"kind": "chat", "key": scope, "unshared": unshared}),
        )
        .await?;
        let snapshot = call(exec, device, "storage_snapshot", json!({})).await?;
        let listed = snapshot["unsharedScopes"]
            .as_array()
            .is_some_and(|scopes| scopes.contains(&scope));
        if listed != unshared {
            return Err(format!("unshare {unshared} left {snapshot}"));
        }
    }

    // Pruned: the dry run deletes nothing, the prune removes B's Space copy.
    let dry = call(
        exec,
        device,
        "storage_prune",
        json!({"input": {"olderThanAgeMs": 0, "scopeKey": scope, "dryRun": true}}),
    )
    .await?;
    let snapshot = call(exec, device, "storage_snapshot", json!({})).await?;
    if dry["removed"].as_u64().unwrap_or(0) < 1 || row(&snapshot, &space_name).is_none() {
        return Err(format!("the dry run answered {dry} and left {snapshot}"));
    }
    let pruned = call(
        exec,
        device,
        "storage_prune",
        json!({"input": {"olderThanAgeMs": 0, "scopeKey": scope}}),
    )
    .await?;
    if pruned["removed"].as_u64().unwrap_or(0) < 1 {
        return Err(format!("the prune answered {pruned}"));
    }
    poll(exec, device, "storage_snapshot", json!({}), |v| {
        v["files"].is_array() && row(v, &space_name).is_none()
    })
    .await?;
    fetched(exec, device, space_item, &space_sha).await?;

    // The content cache cleared; the DM file still comes back.
    let cleared = call(exec, device, "clear_content_cache", json!({})).await?;
    exec.log
        .write(&json!({"event":"coverage_84_cache","cleared":cleared}));
    fetched(exec, device, dm_item, &dm_sha).await?;
    exec.log
        .write(&json!({"event":"coverage_84","spaceId":space}));
    Ok(())
}
