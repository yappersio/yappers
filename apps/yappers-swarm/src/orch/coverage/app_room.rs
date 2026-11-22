//! `--coverage app-room` (webxdc S6, rank 43): a Space app room over the real network. The
//! owner creates the room and sets its app; a member resolves the same app from the pin and
//! the published bundle, and both write; a third member who joins late gets the bundle and the
//! whole epoch on first open. An upgrade keeps the state everywhere; a reset starts every
//! device on an empty new epoch. All three then join the room's live session (S7r2): a frame
//! one sends reaches the other two, and leaving leaves the stored state as it was. Then the
//! member is kicked, and an update it writes after the kick reaches no other device.

use super::{call, pair, poll, spaces};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

/// Every device of `accounts` runs the room's app in `epoch` holding exactly `expected`, in
/// any order: outside ledger mode (this room is not one) each device numbers updates in the
/// order they reached it, so a member that joined late may hold the second writer's first
/// (real-network rank 43).
async fn converge(
    exec: &Exec,
    accounts: &[&PlanAccount],
    room: &Value,
    epoch: u32,
    expected: &[&str],
) -> Result<(), String> {
    let mut wanted: Vec<&str> = expected.to_vec();
    wanted.sort_unstable();
    for account in accounts {
        for d in &account.devices {
            poll(exec, d, "webxdc_room_payloads", room.clone(), |v| {
                v["epoch"] == epoch
                    && v["payloads"].as_array().is_some_and(|payloads| {
                        let mut held: Vec<&str> =
                            payloads.iter().filter_map(Value::as_str).collect();
                        held.sort_unstable();
                        held.len() == payloads.len() && held == wanted
                    })
            })
            .await?;
        }
    }
    Ok(())
}

async fn write(
    exec: &Exec,
    account: &PlanAccount,
    room: &Value,
    payload: &str,
) -> Result<(), String> {
    let mut update = room.clone();
    update["payload"] = json!(payload);
    call(exec, &account.devices[0], "webxdc_room_update", update)
        .await
        .map(|_| ())
}

async fn set_app(
    exec: &Exec,
    owner: &PlanAccount,
    room: &Value,
    version: &str,
    reset: bool,
) -> Result<(), String> {
    let mut input = room.clone();
    input["version"] = json!(version);
    input["reset"] = json!(if reset { "true" } else { "false" });
    call(exec, &owner.devices[0], "webxdc_set_room_app", input)
        .await
        .map(|_| ())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .iter()
        .find(|c| c.id != a.id && c.id != b.id && !exec.plan.deferred_accounts.contains(&c.id))
        .ok_or("third app room account missing")?;
    let cid = exec.real_account(&c.id).ok_or("third account not ready")?;
    let (space, _) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let made = call(
        exec,
        &a.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"coverage app room"}),
    )
    .await?;
    let room = json!({"spaceId":space,"channelId":made["channelId"]});

    set_app(exec, &a, &room, "1", false).await?;
    converge(exec, &[&a, &b], &room, 1, &[]).await?;
    write(exec, &a, &room, r#"{"from":"a"}"#).await?;
    converge(exec, &[&b], &room, 1, &[r#"{"from":"a"}"#]).await?;
    write(exec, &b, &room, r#"{"from":"b"}"#).await?;
    let both = [r#"{"from":"a"}"#, r#"{"from":"b"}"#];
    converge(exec, &[&a, &b], &room, 1, &both).await?;

    // A late joiner fetches the pinned bundle's message and the whole epoch on first open.
    let input = json!({"spaceId":space,"targetAccountId":cid});
    let invite = call(exec, &a.devices[0], "invite_link", input).await?;
    let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
    call(exec, &c.devices[0], "redeem_invite", input).await?;
    spaces::joined_membership(exec, &a, c, &cid, &space).await?;
    converge(exec, &[c], &room, 1, &both).await?;

    // An upgrade (same epoch) keeps the state; a reset starts a new, empty epoch everywhere.
    set_app(exec, &a, &room, "2", false).await?;
    converge(exec, &[&a, &b, c], &room, 1, &both).await?;
    set_app(exec, &a, &room, "3", true).await?;
    converge(exec, &[&a, &b, c], &room, 2, &[]).await?;
    write(exec, &a, &room, r#"{"epoch":2}"#).await?;
    converge(exec, &[&a, &b, c], &room, 2, &[r#"{"epoch":2}"#]).await?;

    // S7r2: the live session. Every device joins; what one sends reaches the others over
    // the voice links, nothing of it is stored, and after leaving the room's state is intact.
    for account in [&a, &b, c] {
        let joined = call(
            exec,
            &account.devices[0],
            "webxdc_room_realtime_join",
            room.clone(),
        )
        .await?;
        if joined["outcome"] != "joined" {
            return Err(format!("the live session refused a member: {joined}"));
        }
    }
    let mut send = room.clone();
    send["payload"] = json!("rt-from-a");
    let mut delivered = false;
    // The voice links come up after the joins: send again until both others hold it.
    for _ in 0..30 {
        let _ = call(
            exec,
            &a.devices[0],
            "webxdc_room_realtime_send",
            send.clone(),
        )
        .await;
        let mut everyone = true;
        for account in [&b, c] {
            let got = call(
                exec,
                &account.devices[0],
                "webxdc_room_realtime_received",
                json!({}),
            )
            .await?;
            everyone &= got["frames"]
                .as_array()
                .is_some_and(|frames| frames.iter().any(|frame| frame == "rt-from-a"));
        }
        if everyone {
            delivered = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    if !delivered {
        return Err("a live session frame never reached every member".to_owned());
    }
    for account in [&a, &b, c] {
        call(
            exec,
            &account.devices[0],
            "webxdc_room_realtime_leave",
            room.clone(),
        )
        .await?;
    }
    converge(exec, &[&a, &b, c], &room, 2, &[r#"{"epoch":2}"#]).await?;

    // A kick stops the member's later writes everywhere else.
    call(
        exec,
        &a.devices[0],
        "kick",
        json!({"spaceId":space,"accountId":bid}),
    )
    .await?;
    // The kicked member may already refuse locally; either way nothing may arrive.
    let _ = write(exec, &b, &room, r#"{"from":"b","after":"kick"}"#).await;
    // Give an update that would (wrongly) arrive the time to, before the check below.
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    converge(exec, &[&a, c], &room, 2, &[r#"{"epoch":2}"#]).await?;
    Ok(())
}
