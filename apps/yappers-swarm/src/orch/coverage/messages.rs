use super::spaces::space_pair;
use super::{call, online, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::Duration;

pub(super) async fn reactions(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    for scoped in [false, true] {
        let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("coverage-react-{scoped}"));
        let mut args = json!({"peer":bid,
            "spaceId":space,
            "channelId":channel,
            "nonce":nonce,
            "text":crate::nonce::item_marker(&nonce),
            "emoji":"x"});
        call(
            exec,
            &a.devices[0],
            if scoped { "send_space" } else { "send_dm" },
            args.clone(),
        )
        .await?;
        if !scoped {
            wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
        }
        let away = b.devices.last().ok_or("recipient missing")?;
        for (round, present) in [true, false, true, false].into_iter().enumerate() {
            if round == 1 {
                let slot = exec.fleet.slot(away).ok_or("recipient slot missing")?;
                exec.fleet.quit(&slot, Duration::from_secs(3)).await;
                let input = json!({"duplicate":true,"delayMs":25});
                call(exec, &a.devices[0], "fault_switches", input).await?;
            }
            args["present"] = json!(present);
            call(
                exec,
                &a.devices[0],
                if scoped { "react_space" } else { "react_dm" },
                args.clone(),
            )
            .await?;
            for account in [&a, &b] {
                for d in &account.devices {
                    if round > 0 && d == away {
                        continue;
                    }
                    let mut query = args.clone();
                    query["peer"] = json!(if account.id == a.id { &bid } else { &aid });
                    wait_reaction(exec, d, scoped, query, present, account.id == a.id).await?;
                }
            }
        }
        call(exec, &a.devices[0], "fault_switches", json!({})).await?;
        online(exec, &b, true).await?;
        let mut query = args.clone();
        query["peer"] = json!(aid);
        wait_reaction(exec, away, scoped, query, false, false).await?;
    }
    Ok(())
}

pub(super) async fn file_safety(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    for photo in [true, false] {
        let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("coverage-photo-{photo}"));
        let name = if photo { "private.jpg" } else { "large.bin" };
        let sent = call(
            exec,
            &a.devices[0],
            "send_dm_files",
            json!({"peer":bid,
            "text":crate::nonce::item_marker(&nonce),
            "files":[{"name":name,
            "kind":if photo {"jpg_exif"}else{"bin"},
            "seed":exec.config.seed,
            "size":if photo {65536}else{8*1024*1024+1}}]}),
        )
        .await?;
        wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
        let got = call(
            exec,
            &b.devices[0],
            "file_safety_probe",
            json!({"peer":aid,
            "nonce":nonce,
            "kind":"dm",
            "fileName":name,
            "sanitizedPhoto":photo,
            "oversized":!photo}),
        )
        .await?;
        if got["sha256"] != sent["files"][0]["sha256"] {
            return Err("manual fetch content differs from sent file".into());
        }
    }
    Ok(())
}

pub(super) async fn logs(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-logs");
    let canary = "private swarm log text";
    let input = json!({"peer":bid,"text":format!("{canary} {}",crate::nonce::item_marker(&nonce))});
    call(exec, &a.devices[0], "send_dm", input).await?;
    wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let input = json!({"spaceId":space,
        "channelId":channel,
        "text":format!("{canary} {}",
        crate::nonce::item_marker(&nonce))});
    call(exec, &a.devices[0], "send_space", input).await?;
    let input = json!({"spaceId":space,"channelId":channel,"nonce":nonce});
    poll(exec, &b.devices[0], "space_find", input, |_| true).await?;
    for d in [&a.devices[0], &b.devices[0]] {
        call(exec, d, "log_export_probe", json!({"messageCanary":canary})).await?;
    }
    Ok(())
}

pub(super) async fn mentions(exec: &Exec) -> Result<(), String> {
    let (mut a, mut b, mut aid, mut bid) = pair(exec)?;
    if b.devices.len() < 2 {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut aid, &mut bid);
    }
    if b.devices.len() < 2 {
        return Err("mention resolution needs a paired recipient".into());
    }
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-mention");
    call(
        exec,
        &a.devices[0],
        "send_space",
        json!({"spaceId":space,
        "channelId":channel,
        "text":format!("@{} {}",
        b.display_name,
        crate::nonce::item_marker(&nonce)),
        "mentions":[bid]}),
    )
    .await?;
    for d in &b.devices {
        poll(exec, d, "dashboard", json!({"spaceId":space}), |v| {
            v["mentionCount"].as_u64().is_some_and(|n| n > 0)
        })
        .await?;
    }
    let sibling = exec.fleet.slot(&b.devices[1]).ok_or("missing sibling")?;
    exec.fleet.quit(&sibling, Duration::from_secs(3)).await;
    call(exec, &b.devices[0], "mark_read", json!({"spaceId":space})).await?;
    online(exec, &b, true).await?;
    for d in &b.devices {
        let read_here = d == &b.devices[0];
        poll(exec, d, "dashboard", json!({"spaceId":space}), |v| {
            if read_here {
                v["mentionCount"] == 0 && v["unreadCount"] == 0
            } else {
                v["mentionCount"].as_u64().is_some_and(|n| n > 0)
                    && v["unreadCount"].as_u64().is_some_and(|n| n > 0)
            }
        })
        .await?;
        if !read_here {
            call(exec, d, "mark_read", json!({"spaceId":space})).await?;
            poll(exec, d, "dashboard", json!({"spaceId":space}), |v| {
                v["mentionCount"] == 0 && v["unreadCount"] == 0
            })
            .await?;
        }
    }
    Ok(())
}

async fn wait_reaction(
    exec: &Exec,
    device: &str,
    scoped: bool,
    query: serde_json::Value,
    present: bool,
    own: bool,
) -> Result<(), String> {
    // The app's periodic reaction repair runs every sixty seconds.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(70);
    loop {
        let view = call(
            exec,
            device,
            if scoped { "space_find" } else { "dm_find" },
            query.clone(),
        )
        .await;
        let matched = view
            .as_ref()
            .ok()
            .and_then(|v| v["reactions"].as_array())
            .is_some_and(|rows| {
                let reaction = rows.iter().find(|r| r["emoji"] == "x");
                if present {
                    reaction.is_some_and(|r| r["count"] == 1 && r["reactedByMe"] == own)
                } else {
                    reaction.is_none()
                }
            });
        if matched {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "latest reaction did not converge: device={device}, \
                scoped={scoped}, present={present}, last={view:?}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
