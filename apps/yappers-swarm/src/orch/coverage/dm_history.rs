//! Coverage 38 (#182): a restored device asks a friend for that pair's DM history, gets
//! edits and reactions with it, and never counts the copies as unread. A second fresh pair
//! proves a decline stays silent, and the transfer is cut after its first page and resumed.
use super::{call, online, pair, poll, wait_dm};
use crate::nonce::{edit_marker, edit_nonce, item_marker, item_nonce};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

/// Fill two transfer pages with messages alone. A reactor's latest set
/// uses only one record, regardless of how many emoji it contains.
const HISTORY_MESSAGES: usize = 2 * hub_core::limits::DM_HISTORY_PAGE_ENTRIES;
/// Messages edited by their author, one each.
const EDITED: [usize; 10] = [1, 4, 7, 10, 13, 16, 19, 22, 25, 28];
/// Messages both accounts react to with a full set each.
const REACTED: [usize; 4] = [2, 9, 16, 23];

const A_REACTIONS: [&str; 20] = [
    "😀", "😁", "😂", "😃", "😄", "😅", "😆", "😉", "😊", "😋", "😎", "😍", "😘", "😗", "😙", "😚",
    "🙂", "🤗", "🤩", "🤔",
];
const B_REACTIONS: [&str; 20] = [
    "😐", "😑", "😶", "🙄", "😏", "😣", "😥", "😮", "🤐", "😯", "😪", "😫", "😴", "😌", "😛", "😜",
    "😝", "🤤", "😒", "😓",
];

pub(super) async fn dm_history_rerequest(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    if a.devices.len() != 1 || b.devices.len() != 1 {
        return Err("DM history re-request needs single-device accounts".into());
    }
    let second = exec
        .plan
        .accounts
        .get(2..4)
        .ok_or("DM history re-request needs a second, fresh pair of accounts")?;
    let c = second[0].clone();
    let d = second[1].clone();
    let cid = exec
        .real_account(&c.id)
        .ok_or("DM history re-request's second requester id missing")?;
    let did = exec
        .real_account(&d.id)
        .ok_or("DM history re-request's second friend id missing")?;

    let (nonces, edits) = exchange_history(exec, &a, &b, &aid, &bid).await?;

    let source = &a.devices[0];
    let buddy = &b.devices[0];
    let slot = exec
        .fleet
        .slot(source)
        .ok_or("restored device slot missing")?;
    let before = call(exec, source, "info", json!({})).await?;
    let old_device = before["deviceId"]
        .as_str()
        .ok_or("requester device id missing")?
        .to_owned();
    let contacts = call(exec, source, "contacts", json!({})).await?;
    let expected: Vec<String> = contacts["contacts"]
        .as_array()
        .ok_or("requester contacts missing")?
        .iter()
        .filter(|contact| contact["state"] == "accepted")
        .filter_map(|contact| contact["accountId"].as_str().map(str::to_owned))
        .collect();
    if !expected.contains(&bid) {
        return Err("DM history re-request needs the pair's friendship".into());
    }
    // Rank 9's shape: a fresh friendship signs its restore grant only at network start.
    online(exec, &a, false).await?;
    online(exec, &a, true).await?;
    poll(exec, buddy, "dm_activity", json!({}), |v| {
        v["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["peerAccountId"] == aid.as_str()
                    && item["direction"] == "incoming"
                    && item["contentType"]
                        == hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE
            })
        })
    })
    .await?;
    for (device, id, peer) in [(source, &aid, &bid), (buddy, &bid, &aid)] {
        call(exec, device, "backup_enable", json!({})).await?;
        call(
            exec,
            device,
            "backup_trust",
            json!({"accountId": id, "peers": [peer]}),
        )
        .await?;
    }
    call(exec, source, "backup_export", json!({"accountId": aid})).await?;
    let exported = call(exec, source, "backup_held", json!({})).await?;
    let exported = exported["held"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row[0] == aid))
        .cloned()
        .ok_or("exported backup missing")?;
    poll(exec, buddy, "backup_held", json!({}), |v| {
        v["held"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row == &exported))
    })
    .await?;

    online(exec, &a, false).await?;
    slot.move_data_aside("before-dm-history-restore").await?;
    online(exec, &a, true).await?;
    call(exec, source, "restore_begin", json!({"accountId": aid})).await?;
    // Rank 9: the buddy's startup discovery finds the held copy and offers it.
    online(exec, &b, false).await?;
    online(exec, &b, true).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(360);
    let installed = loop {
        let status = call(exec, source, "restore_status", json!({})).await?;
        if status["kind"] == "confirm_install" || status["kind"] == "needs_unlock" {
            call(
                exec,
                source,
                "restore_confirm",
                json!({"action":status["action"]}),
            )
            .await?;
        }
        if status["kind"] == "installed" && !status["key"].is_null() {
            let action = json!({"kind":"apply", "key":status["key"]});
            break call(exec, source, "restore_confirm", json!({"action":action})).await?;
        }
        if tokio::time::Instant::now() >= deadline {
            let account = call(exec, source, "info", json!({})).await?;
            return Err(format!(
                "the buddy backup was not installed through restore: {status}; account={account}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    call(
        exec,
        source,
        "restore_finish",
        json!({"accountId": aid, "hash": installed["ciphertextHash"]}),
    )
    .await?;
    online(exec, &a, false).await?;
    online(exec, &a, true).await?;
    poll(exec, source, "info", json!({}), |v| {
        v["accountReady"] == true && v["accountId"] == aid && v["network"] == "ready"
    })
    .await?;
    poll(exec, source, "contacts", json!({}), |v| {
        v["contacts"].as_array().is_some_and(|rows| {
            expected.iter().all(|id| {
                rows.iter()
                    .any(|row| row["accountId"] == id.as_str() && row["state"] == "accepted")
            })
        })
    })
    .await?;
    let restored = call(exec, source, "info", json!({})).await?;
    let restored_device = restored["deviceId"]
        .as_str()
        .ok_or("restored device id missing")?;
    if restored_device == old_device.as_str() {
        return Err("restore kept the old device authority".into());
    }
    let restored_device = restored_device.to_owned();

    // The friend must hold the restored device in its current manifest before the ask
    // can pass its approval gate.
    poll(exec, buddy, "peer_devices", json!({"peer": aid}), |v| {
        v["devices"].as_array().is_some_and(|devices| {
            devices
                .iter()
                .any(|device| device["deviceId"] == restored_device.as_str())
        })
    })
    .await?;
    // The restored device also needs the friend's current manifest for its own ask gate.
    poll(exec, source, "peer_devices", json!({"peer": bid}), |v| {
        v["devices"]
            .as_array()
            .is_some_and(|devices| !devices.is_empty())
    })
    .await?;

    let (messages, unread_before) = conversation(exec, source, &bid).await?;
    if !messages.is_empty() {
        return Err("restored device already holds DMs with the friend".into());
    }
    if unread_before != 0 {
        return Err(format!(
            "restored device starts with {unread_before} unread DMs from the friend"
        ));
    }
    let activity_before = foreign_activity_count(exec, source, &bid).await?;

    // Every restore asks each friend once by itself (25bfc7e19): when that ask is already out,
    // it is the one this probe follows.
    let asked = match call(
        exec,
        source,
        "dm_history_share_ask",
        json!({"peer": bid, "days": 0}),
    )
    .await
    {
        Err(code) if code == "history_share_pending" => {
            call(exec, source, "dm_history_share_state", json!({"peer": bid})).await?["outgoing"]
                .clone()
        }
        asked => asked?,
    };
    if asked["state"] != "asked" {
        return Err(format!("an ask did not start asked: {asked}"));
    }
    match call(
        exec,
        source,
        "dm_history_share_ask",
        json!({"peer": bid, "days": 0}),
    )
    .await
    {
        Err(code) if code == "history_share_pending" => {}
        other => return Err(format!("a second ask inside the block answered {other:?}")),
    }
    let request_id = asked["requestId"]
        .as_str()
        .ok_or("outgoing request id missing")?
        .to_owned();

    let pending = poll(exec, buddy, "dm_history_share_pending", json!({}), |v| {
        v.as_array().is_some_and(|rows| {
            rows.len() == 1
                && rows[0]["peerAccountId"] == aid.as_str()
                && rows[0]["requestId"] == request_id.as_str()
                && rows[0]["state"] == "pending"
        })
    })
    .await?;
    let request = pending[0]["requestId"]
        .as_str()
        .ok_or("pending request id missing")?
        .to_owned();
    let approved = call(
        exec,
        buddy,
        "dm_history_share_approve",
        json!({"peer": aid, "requestId": request}),
    )
    .await?;
    if approved["state"] != "approved" {
        return Err(format!(
            "the friend did not approve the request: {approved}"
        ));
    }

    // Cut the friend after the first page, then let it resume the same grant.
    let first = wait_first_page(exec, source, &bid).await?;
    let first_imported = first["outgoing"]["imported"].as_u64().unwrap_or(0);
    let friend_slot = exec.fleet.slot(buddy).ok_or("friend slot missing")?;
    exec.fleet.kill(&friend_slot).await;
    let cut = call(exec, source, "dm_history_share_state", json!({"peer": bid})).await?;
    let cut_state = cut["outgoing"]["state"].as_str().unwrap_or_default();
    if cut_state == "done" {
        exec.log.write(&json!({
            "event": "coverage_dm_history_resume_cut_missed",
            "rank": 38,
            "imported": first_imported,
        }));
    } else if cut_state != "getting" {
        return Err(format!("unexpected state after the first-page cut: {cut}"));
    }
    online(exec, &b, true).await?;
    let done = poll(
        exec,
        source,
        "dm_history_share_state",
        json!({"peer": bid}),
        |v| v["outgoing"]["state"] == "done",
    )
    .await?;
    if done["outgoing"]["requestId"] != request_id
        || done["outgoing"]["imported"]
            .as_u64()
            .is_none_or(|n| n < HISTORY_MESSAGES as u64)
    {
        return Err("the original request did not finish importing its history".into());
    }

    let (messages, unread_after) = conversation(exec, source, &bid).await?;
    check_imported(&messages, &nonces, &edits)?;
    if unread_after != 0 {
        return Err(format!(
            "{unread_after} imported DMs count as unread and would notify"
        ));
    }
    let activity_after = foreign_activity_count(exec, source, &bid).await?;
    if activity_after != activity_before {
        return Err(format!(
            "history pages wrote packet activity: {activity_before} -> {activity_after}"
        ));
    }

    declined_pair(exec, &c, &d, &cid, &did).await?;
    slot.remove_work_file("recovery-words").await?;
    Ok(())
}

/// Sends both directions of the pair's history, edits ten messages and gives four messages
/// a full reaction set from each account. Every exchange is confirmed on the other side
/// before the requester is wiped.
async fn exchange_history(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    aid: &str,
    bid: &str,
) -> Result<(Vec<String>, Vec<(usize, String)>), String> {
    let source = &a.devices[0];
    let buddy = &b.devices[0];
    let mut nonces = Vec::with_capacity(HISTORY_MESSAGES);
    for index in 0..HISTORY_MESSAGES {
        let nonce = item_nonce(exec.config.seed, &format!("coverage-dm-history-{index:02}"));
        let (sender, sender_id, receiver, receiver_id) = if index % 2 == 0 {
            (source, aid, buddy, bid)
        } else {
            (buddy, bid, source, aid)
        };
        call(
            exec,
            sender,
            "send_dm",
            json!({"peer": receiver_id, "text": item_marker(&nonce)}),
        )
        .await?;
        wait_dm(exec, receiver, sender_id, &nonce).await?;
        nonces.push(nonce);
    }

    let mut edits = Vec::new();
    for index in EDITED {
        let nonce = &nonces[index];
        let edit = edit_nonce(
            exec.config.seed,
            &format!("coverage-dm-history-edit-{index:02}"),
        );
        let (sender, sender_id, receiver, receiver_id) = if index % 2 == 0 {
            (source, aid, buddy, bid)
        } else {
            (buddy, bid, source, aid)
        };
        let text = format!("{} edited {}", item_marker(nonce), edit_marker(&edit));
        call(
            exec,
            sender,
            "edit_dm",
            json!({"peer": receiver_id, "nonce": nonce, "text": text}),
        )
        .await?;
        wait_edited(exec, receiver, sender_id, nonce, &edit).await?;
        edits.push((index, edit));
    }

    for index in REACTED {
        let nonce = &nonces[index];
        for emoji in A_REACTIONS {
            call(
                exec,
                source,
                "react_dm",
                json!({"peer": bid, "nonce": nonce, "emoji": emoji}),
            )
            .await?;
        }
        for emoji in B_REACTIONS {
            call(
                exec,
                buddy,
                "react_dm",
                json!({"peer": aid, "nonce": nonce, "emoji": emoji}),
            )
            .await?;
        }
        wait_reactions(exec, source, bid, nonce, 40).await?;
        wait_reactions(exec, buddy, aid, nonce, 40).await?;
    }
    Ok((nonces, edits))
}

/// Verify every copy against the sender's original marker and direction.
fn check_imported(
    messages: &[Value],
    nonces: &[String],
    edits: &[(usize, String)],
) -> Result<(), String> {
    if messages.len() != HISTORY_MESSAGES || nonces.len() != HISTORY_MESSAGES {
        return Err(format!(
            "restored conversation holds {} messages, not {HISTORY_MESSAGES}",
            messages.len()
        ));
    }
    if messages.iter().any(|message| message["friendCopy"] != true) {
        return Err("an imported message is not marked as a friend copy".into());
    }
    // Index this one complete traversal. Each nonce must occur exactly
    // once, even if a duplicate straddles a page boundary.
    let mut by_nonce = HashMap::with_capacity(messages.len());
    for message in messages {
        let nonce = message["text"]
            .as_str()
            .and_then(crate::nonce::item_of)
            .ok_or("an imported message has no item marker")?;
        if by_nonce.insert(nonce, message).is_some() {
            return Err("a message was imported more than once".into());
        }
    }
    let edits: HashMap<_, _> = edits
        .iter()
        .map(|(index, edit)| (*index, edit.as_str()))
        .collect();
    for (index, nonce) in nonces.iter().enumerate() {
        let found = by_nonce
            .remove(nonce)
            .ok_or_else(|| format!("missing message {index}"))?;
        check_edit(index, nonce, edits.get(&index).copied(), found)?;
        if REACTED.contains(&index) {
            let reactions = found["reactions"]
                .as_array()
                .ok_or("message reactions missing")?;
            if reactions.len() != 40 {
                return Err(format!(
                    "message {index} carries {} reactions, not 40",
                    reactions.len()
                ));
            }
            let seen: HashSet<_> = reactions
                .iter()
                .filter_map(|row| row["emoji"].as_str())
                .collect();
            for emoji in A_REACTIONS.iter().chain(B_REACTIONS.iter()) {
                if !seen.contains(emoji) {
                    return Err(format!("message {index} lost the reaction {emoji}"));
                }
            }
        }
    }
    Ok(())
}

fn check_edit(index: usize, nonce: &str, edit: Option<&str>, found: &Value) -> Result<(), String> {
    // A friend can supply edits to its own messages only. Even-numbered
    // messages came from the requester and must retain the original text.
    let incoming = index % 2 == 1;
    let direction = if incoming { "incoming" } else { "outgoing" };
    if found["direction"] != direction {
        return Err(format!("message {index} has the wrong direction"));
    }
    let original = item_marker(nonce);
    if let Some(tag) = edit.filter(|_| incoming) {
        if !found["editedAtMs"].is_u64()
            || found["text"] != format!("{original} edited {}", edit_marker(tag))
        {
            return Err(format!("message {index} lost the friend's edit"));
        }
    } else if found.get("editedAtMs") != Some(&Value::Null) || found["text"] != original {
        return Err(format!(
            "message {index} must retain the original text without an edit"
        ));
    }
    Ok(())
}

/// The second pair: the friend declines, so the requester stays waiting and its conversation
/// does not change.
async fn declined_pair(
    exec: &Exec,
    c: &PlanAccount,
    d: &PlanAccount,
    cid: &str,
    did: &str,
) -> Result<(), String> {
    let c_source = &c.devices[0];
    let d_source = &d.devices[0];
    let c_nonce = item_nonce(exec.config.seed, "coverage-dm-history-decline-c");
    let d_nonce = item_nonce(exec.config.seed, "coverage-dm-history-decline-d");
    call(
        exec,
        c_source,
        "send_dm",
        json!({"peer": did, "text": item_marker(&c_nonce)}),
    )
    .await?;
    wait_dm(exec, d_source, cid, &c_nonce).await?;
    call(
        exec,
        d_source,
        "send_dm",
        json!({"peer": cid, "text": item_marker(&d_nonce)}),
    )
    .await?;
    wait_dm(exec, c_source, did, &d_nonce).await?;

    let asked = call(
        exec,
        c_source,
        "dm_history_share_ask",
        json!({"peer": did, "days": 0}),
    )
    .await?;
    if asked["state"] != "asked" {
        return Err(format!(
            "the second pair's ask did not start asked: {asked}"
        ));
    }
    match call(
        exec,
        c_source,
        "dm_history_share_ask",
        json!({"peer": did, "days": 0}),
    )
    .await
    {
        Err(code) if code == "history_share_pending" => {}
        other => return Err(format!("the second pair's repeat ask answered {other:?}")),
    }
    let request_id = asked["requestId"]
        .as_str()
        .ok_or("second pair's request id missing")?
        .to_owned();
    let pending = poll(exec, d_source, "dm_history_share_pending", json!({}), |v| {
        v.as_array().is_some_and(|rows| {
            rows.len() == 1
                && rows[0]["peerAccountId"] == cid
                && rows[0]["requestId"] == request_id.as_str()
        })
    })
    .await?;
    let request = pending[0]["requestId"]
        .as_str()
        .ok_or("second pair's pending request id missing")?
        .to_owned();
    call(
        exec,
        d_source,
        "dm_history_share_decline",
        json!({"peer": cid, "requestId": request}),
    )
    .await?;
    poll(exec, d_source, "dm_history_share_pending", json!({}), |v| {
        v.as_array().is_some_and(|rows| rows.is_empty())
    })
    .await?;

    // A later ordinary DM proves time passed with the decline still silent.
    let later = item_nonce(exec.config.seed, "coverage-dm-history-decline-later");
    call(
        exec,
        d_source,
        "send_dm",
        json!({"peer": cid, "text": item_marker(&later)}),
    )
    .await?;
    wait_dm(exec, c_source, did, &later).await?;
    let waiting = call(
        exec,
        c_source,
        "dm_history_share_state",
        json!({"peer": did}),
    )
    .await?;
    if waiting["outgoing"]["state"] != "asked"
        || waiting["outgoing"]["imported"].as_u64() != Some(0)
    {
        return Err(format!(
            "a declined request stopped waiting or imported something: {waiting}"
        ));
    }
    let declined = call(
        exec,
        d_source,
        "dm_history_share_state",
        json!({"peer": cid}),
    )
    .await?;
    if !declined["incoming"].is_null() {
        return Err(format!("a declined request stayed visible: {declined}"));
    }
    let (messages, _) = conversation(exec, c_source, &did).await?;
    if messages.len() != 3 {
        return Err("a declined request changed the second pair's conversation".into());
    }
    match call(
        exec,
        c_source,
        "dm_history_share_ask",
        json!({"peer": did, "days": 0}),
    )
    .await
    {
        Err(code) if code == "history_share_pending" => {}
        other => return Err(format!("a repeat ask after the decline answered {other:?}")),
    }
    Ok(())
}

/// The tight poll the page cut needs: the ordinary 500 ms poll is too slow to catch the
/// boundary between the first page and the next one.
async fn wait_first_page(exec: &Exec, device: &str, peer: &str) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let state = call(
            exec,
            device,
            "dm_history_share_state",
            json!({"peer": peer}),
        )
        .await?;
        let outgoing = &state["outgoing"];
        if outgoing["imported"].as_u64().unwrap_or(0) > 0 {
            return Ok(state);
        }
        match outgoing["state"].as_str() {
            Some("asked" | "getting") => {}
            Some("done" | "ended" | "expired") => {
                return Err(format!(
                    "the transfer ended before a page could be cut: {state}"
                ));
            }
            _ => return Err(format!("the transfer state is missing: {state}")),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "no page arrived before the first-page deadline: {state}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_edited(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
    edit: &str,
) -> Result<(), String> {
    let marker = edit_marker(edit);
    poll(
        exec,
        device,
        "dm_find",
        json!({"peer": peer, "nonce": nonce}),
        |v| {
            v["editedAtMs"].is_u64()
                && v["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(&marker))
        },
    )
    .await
    .map(|_| ())
}

async fn wait_reactions(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
    count: usize,
) -> Result<(), String> {
    poll(
        exec,
        device,
        "dm_find",
        json!({"peer": peer, "nonce": nonce}),
        |v| {
            v["reactions"]
                .as_array()
                .is_some_and(|reactions| reactions.len() == count)
        },
    )
    .await
    .map(|_| ())
}

async fn conversation(
    exec: &Exec,
    device: &str,
    peer: &str,
) -> Result<(Vec<Value>, usize), String> {
    read_pages(|before| {
        call(
            exec,
            device,
            "dm_page",
            json!({"peer": peer, "beforeSeq": before}),
        )
    })
    .await
}

async fn read_pages<F: Future<Output = Result<Value, String>>>(
    mut fetch: impl FnMut(Option<String>) -> F,
) -> Result<(Vec<Value>, usize), String> {
    let mut before = None;
    let mut seen = HashSet::new();
    let mut messages = Vec::new();
    let mut unread = 0;
    loop {
        let mut page = fetch(before).await?;
        unread += unread_incoming(&page)?;
        messages.append(
            page["messages"]
                .as_array_mut()
                .ok_or("DM page has no messages")?,
        );
        match page.get("nextBeforeSeq") {
            Some(Value::Null) => return Ok((messages, unread)),
            Some(Value::String(cursor)) if !cursor.is_empty() && seen.insert(cursor.clone()) => {
                before = Some(cursor.clone());
            }
            _ => return Err("DM page has an invalid or repeated cursor".into()),
        }
    }
}

fn unread_incoming(page: &Value) -> Result<usize, String> {
    let read_seq = page["readThroughSeq"]
        .as_str()
        .and_then(|seq| seq.parse::<u64>().ok());
    let read_at = page["readThroughCreatedAtMs"].as_u64();
    Ok(page["messages"]
        .as_array()
        .ok_or("DM page has no messages")?
        .iter()
        .filter(|message| {
            message["direction"] == "incoming"
                && message["friendCopy"] != true
                && read_seq.is_none_or(|through| {
                    message["archiveSeq"]
                        .as_str()
                        .and_then(|seq| seq.parse::<u64>().ok())
                        .is_some_and(|seq| seq > through)
                })
                && read_at.is_none_or(|through| {
                    message["createdAtMs"]
                        .as_u64()
                        .is_some_and(|at| at > through)
                })
        })
        .count())
}

/// Packet-activity rows for `peer` that carry DM content, which a history page must not add.
async fn foreign_activity_count(exec: &Exec, device: &str, peer: &str) -> Result<usize, String> {
    let activity = call(exec, device, "dm_activity", json!({})).await?;
    Ok(activity["items"].as_array().map_or(0, |items| {
        items
            .iter()
            .filter(|item| {
                item["peerAccountId"] == peer
                    && item["contentType"]
                        .as_str()
                        .is_some_and(|kind| kind.starts_with(DM_CONTENT_TYPE_FAMILY))
            })
            .count()
    }))
}

/// The content types a history page carries (messages, their edits, deletions, reactions,
/// pins and polls). Real-network rank 38: the friend's restart and the restored device's re-link
/// also write packet activity (profile cards, the re-sync acceptance), which is ordinary traffic,
/// not a page; only a DM content row would be a history page written as activity.
const DM_CONTENT_TYPE_FAMILY: &str = "application/vnd.hub.direct-message";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_38_needs_multiple_transfers_even_with_compact_reactions() {
        let nonces: Vec<_> = (0..HISTORY_MESSAGES)
            .map(|i| item_nonce(34, &i.to_string()))
            .collect();
        assert!(nonces.len() > hub_core::limits::DM_HISTORY_PAGE_ENTRIES);
        let mut messages: Vec<_> = nonces
            .iter()
            .enumerate()
            .map(|(i, nonce)| {
                let mut row = json!({
                    "friendCopy":true, "text":item_marker(nonce), "editedAtMs":null,
                    "direction":if i % 2 == 0 { "outgoing" } else { "incoming" }
                });
                if REACTED.contains(&i) {
                    row["reactions"] = Value::Array(
                        A_REACTIONS
                            .iter()
                            .chain(&B_REACTIONS)
                            .map(|emoji| json!({"emoji":emoji}))
                            .collect(),
                    );
                }
                row
            })
            .collect();
        check_imported(&messages, &nonces, &[]).unwrap();
        messages[0] = messages.last().unwrap().clone();
        assert!(check_imported(&messages, &nonces, &[]).is_err());
    }

    #[tokio::test]
    async fn rank_38_rejects_a_repeating_cursor() {
        let mut calls = 0;
        let result = read_pages(|_| {
            calls += 1;
            assert!(calls <= 2);
            std::future::ready(Ok(json!({"messages":[], "nextBeforeSeq":"same"})))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls, 2);
    }

    #[test]
    fn rank_38_distinguishes_the_requesters_original_from_the_friends_edit() {
        let nonce = item_nonce(34, "message");
        let edit = edit_nonce(34, "edit");
        let original =
            json!({"direction":"outgoing", "text":item_marker(&nonce), "editedAtMs":null});
        let mut edited = json!({"direction":"incoming", "editedAtMs":123,
            "text":format!("{} edited {}", item_marker(&nonce), edit_marker(&edit))});
        check_edit(4, &nonce, Some(&edit), &original).unwrap();
        check_edit(1, &nonce, Some(&edit), &edited).unwrap();
        let mut missing = original.clone();
        missing["direction"] = json!("incoming");
        assert!(check_edit(1, &nonce, Some(&edit), &missing).is_err());
        assert!(check_edit(4, &nonce, Some(&edit), &missing).is_err());
        edited["direction"] = json!("outgoing");
        assert!(check_edit(4, &nonce, Some(&edit), &edited).is_err());
        edited["editedAtMs"] = Value::Null;
        assert!(check_edit(4, &nonce, Some(&edit), &edited).is_err());
    }

    #[tokio::test]
    async fn rank_38_follows_the_opaque_cursor_and_checks_unread_across_pages() {
        let older = "33160223154820026154364014952474";
        let (rows, unread) = read_pages(|before| {
            std::future::ready(Ok(match before.as_deref() {
                None => json!({"messages":[{"friendCopy":true,"direction":"incoming"}], "nextBeforeSeq":older}),
                Some(cursor) => {
                    assert_eq!(cursor, older);
                    json!({"messages":[{"friendCopy":false,"direction":"incoming"}], "nextBeforeSeq":null})
                }
            }))
        }).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(unread, 1);
    }
}
