//! Coverage 50: the Yapp trust gate. A bundle shared into a Space app room
//! opens and verifies on both members; a stored bundle that no longer hashes
//! to the instance meta's `bundle_hash` is refused `webxdc_bundle_mismatch`;
//! an open naming the old hash after a pin upgrade is refused
//! `webxdc_bundle_changed`; a manifest asking for `[yappers] min_api = 2` is
//! refused `webxdc_needs_newer_app`. A DM Yapp takes the same verify path.

use super::{call, pair, poll, refused, spaces};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

fn opened_with(opened: &Value, bundle_hash: &str) -> bool {
    opened["ok"] == true && opened["bundleHash"] == bundle_hash
}

async fn wait_instance(
    exec: &Exec,
    device: &str,
    peer: &str,
    bundle_hash: &str,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        if let Ok(found) = call(
            exec,
            device,
            "webxdc_find_dm_instance",
            json!({"peer":peer,"bundleHash":bundle_hash}),
        )
        .await
        {
            return Ok(found);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("the receiver never archived the DM Yapp".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn fetch_room_bundle(exec: &Exec, device: &str, room: &Value) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        if let Ok(fetched) = call(
            exec,
            device,
            "webxdc_fetch_room_bundle",
            json!({"spaceId":room["spaceId"],"channelId":room["channelId"]}),
        )
        .await
            && fetched["fetched"] == true
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("the member never fetched the app room bundle".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let (space, _) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let made = call(
        exec,
        &a.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"coverage yapp"}),
    )
    .await?;
    let room = json!({"spaceId":space,"channelId":made["channelId"]});
    let set = call(
        exec,
        &a.devices[0],
        "webxdc_set_room_app_bundle",
        json!({"spaceId":room["spaceId"],"channelId":room["channelId"],"kind":"plain"}),
    )
    .await?;
    let v1 = set["bundleHash"]
        .as_str()
        .ok_or("plain bundle hash")?
        .to_owned();
    poll(
        exec,
        &b.devices[0],
        "webxdc_room_payloads",
        room.clone(),
        |v| v["epoch"] == 1,
    )
    .await?;
    fetch_room_bundle(exec, &b.devices[0], &room).await?;

    let a_open = call(exec, &a.devices[0], "webxdc_open_probe", room.clone()).await?;
    let b_open = call(exec, &b.devices[0], "webxdc_open_probe", room.clone()).await?;
    for (who, opened) in [("owner", &a_open), ("member", &b_open)] {
        if !opened_with(opened, &v1) {
            return Err(format!("{who} did not open the shared Yapp: {opened}"));
        }
    }

    // The stored instance now claims a hash the bundle bytes do not name.
    let tampered = call(
        exec,
        &a.devices[0],
        "webxdc_tamper_room_bundle",
        json!({"spaceId":room["spaceId"],"channelId":room["channelId"]}),
    )
    .await?;
    let instance = tampered["instance"].clone();
    let mismatch = refused(
        call(
            exec,
            &a.devices[0],
            "webxdc_open_probe",
            json!({"instance":instance.clone()}),
        )
        .await,
    )?;
    if mismatch != "webxdc_bundle_mismatch" {
        return Err(format!("a tampered room bundle opened as {mismatch}"));
    }

    // A pin upgrade changes the hash; the stale-hash check runs on its own,
    // fresh room so it never inherits the tampered record above.
    let upgrade_made = call(
        exec,
        &a.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"coverage upgrade yapp"}),
    )
    .await?;
    let upgrade = json!({"spaceId":space,"channelId":upgrade_made["channelId"]});
    let upgrade_set = call(
        exec,
        &a.devices[0],
        "webxdc_set_room_app_bundle",
        json!({"spaceId":upgrade["spaceId"],"channelId":upgrade["channelId"],"kind":"plain"}),
    )
    .await?;
    let upgrade_v1 = upgrade_set["bundleHash"]
        .as_str()
        .ok_or("upgrade v1 bundle hash")?
        .to_owned();
    let upgrade_open = call(exec, &a.devices[0], "webxdc_open_probe", upgrade.clone()).await?;
    if !opened_with(&upgrade_open, &upgrade_v1) {
        return Err(format!(
            "the fresh upgrade room did not open: {upgrade_open}"
        ));
    }
    let set_v2 = call(
        exec,
        &a.devices[0],
        "webxdc_set_room_app_bundle",
        json!({"spaceId":upgrade["spaceId"],"channelId":upgrade["channelId"],"kind":"plain_v2"}),
    )
    .await?;
    let v2 = set_v2["bundleHash"]
        .as_str()
        .ok_or("v2 bundle hash")?
        .to_owned();
    let changed = refused(
        call(
            exec,
            &a.devices[0],
            "webxdc_open_probe",
            json!({
                "spaceId":upgrade["spaceId"],
                "channelId":upgrade["channelId"],
                "expectedBundleHash":upgrade_v1,
            }),
        )
        .await,
    )?;
    if changed != "webxdc_bundle_changed" {
        return Err(format!("a stale expected hash opened as {changed}"));
    }
    let upgraded = call(exec, &a.devices[0], "webxdc_open_probe", upgrade.clone()).await?;
    if !opened_with(&upgraded, &v2) {
        return Err(format!("the upgraded room bundle did not open: {upgraded}"));
    }

    // The manifest gate asks for a newer host.
    let newer = call(
        exec,
        &a.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"coverage future yapp"}),
    )
    .await?;
    call(
        exec,
        &a.devices[0],
        "webxdc_set_room_app_bundle",
        json!({
            "spaceId":space,
            "channelId":newer["channelId"],
            "kind":"min_api_2",
        }),
    )
    .await?;
    let needs_newer = refused(
        call(
            exec,
            &a.devices[0],
            "webxdc_open_probe",
            json!({"spaceId":space,"channelId":newer["channelId"]}),
        )
        .await,
    )?;
    if needs_newer != "webxdc_needs_newer_app" {
        return Err(format!("a min_api = 2 Yapp opened as {needs_newer}"));
    }

    // The DM path uses the same bundle verification; no AppHandle is needed.
    let bundle = call(
        exec,
        &a.devices[0],
        "webxdc_probe_bundle",
        json!({"kind":"plain"}),
    )
    .await?;
    let sent = call(
        exec,
        &a.devices[0],
        "webxdc_send_dm_app",
        json!({"peer":bid,"bundle":bundle["bundle"]}),
    )
    .await?;
    let dm_hash = sent["bundleHash"]
        .as_str()
        .ok_or("DM bundle hash")?
        .to_owned();
    let peer = exec.real_account(&a.id).ok_or("sender missing")?;
    let found = wait_instance(exec, &b.devices[0], &peer, &dm_hash).await?;
    let info = call(
        exec,
        &b.devices[0],
        "webxdc_instance_info",
        json!({"instance":found["instance"]}),
    )
    .await?;
    if info["context"] != "dm" || info["bundleHash"] != dm_hash {
        return Err(format!(
            "the DM instance info differs from its meta: {info}"
        ));
    }
    call(
        exec,
        &b.devices[0],
        "webxdc_fetch_dm_bundle",
        json!({"instance":found["instance"]}),
    )
    .await?;
    let dm_open = call(
        exec,
        &b.devices[0],
        "webxdc_open_probe",
        json!({"instance":found["instance"]}),
    )
    .await?;
    if !opened_with(&dm_open, &dm_hash) {
        return Err(format!("the receiver did not open the DM Yapp: {dm_open}"));
    }

    exec.log.write(&json!({
        "event": "coverage_50_yapp_gate",
        "room": room,
        "plainHash": v1,
        "upgradedHash": v2,
        "upgradeRoom": upgrade,
        "tamperedOpen": mismatch,
        "staleHashOpen": changed,
        "minApiOpen": needs_newer,
        "dmHash": dm_hash,
        "dmOpen": dm_open,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::opened_with;
    use serde_json::json;

    #[test]
    fn an_open_needs_the_expected_hash() {
        let ok = json!({"ok":true,"bundleHash":"aa"});
        assert!(opened_with(&ok, "aa"));
        assert!(!opened_with(&ok, "bb"));
        assert!(!opened_with(&json!({"ok":false}), "aa"));
    }
}
