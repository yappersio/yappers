//! `--coverage app-durability` (Yapps lane 1, rank 61): an app room over the real network keeps
//! every update the rules admit, cuts a flood at the pace the same way everywhere, and a
//! compaction converges.
//!
//! 1. Three members write 3,000 updates in all (each at its pace, a burst then one a second);
//!    a fourth joins late and holds exactly the same 3,000 payloads.
//! 2. One member turns into a modified client (the hostile switch skips its own pace refusal)
//!    and publishes 500 updates at once: every other member holds at most a burst of them, and
//!    the same ones.
//! 3. The owner compacts: every member holds the carried state alone in the new epoch, and a
//!    write after it reaches all four.

use super::{call, pair, poll, spaces};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

/// Updates each of the three writers sends in step 1.
const PER_WRITER: usize = 1_000;
/// Updates the modified client floods in step 2.
const FLOOD: usize = 500;
/// The pace's burst (`APP_UPDATE_PACE`).
const BURST: usize = 60;

/// Writes `payload`, waiting out the author's own pace refusal: an honest client is refused
/// before signing and writes again once the window has room.
async fn write_paced(
    exec: &Exec,
    account: &PlanAccount,
    room: &Value,
    payload: &str,
) -> Result<(), String> {
    let mut update = room.clone();
    update["payload"] = json!(payload);
    for _ in 0..120 {
        match call(
            exec,
            &account.devices[0],
            "webxdc_room_update",
            update.clone(),
        )
        .await
        {
            Ok(_) => return Ok(()),
            Err(error) if error.contains("scoped_send_paced") => {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            Err(error) => return Err(error),
        }
    }
    Err(format!("{} never got room to write", account.id))
}

/// Every device of `accounts` in `epoch` holds payloads matching `matches`; returns the
/// first device's sorted set.
async fn hold(
    exec: &Exec,
    accounts: &[&PlanAccount],
    room: &Value,
    epoch: u64,
    matches: impl Fn(&[String]) -> bool + Copy,
) -> Result<Vec<Vec<String>>, String> {
    let mut sets = Vec::new();
    for account in accounts {
        for device in &account.devices {
            let value = poll(exec, device, "webxdc_room_payloads", room.clone(), |v| {
                v["epoch"].as_u64() == Some(epoch)
                    && v["payloads"]
                        .as_array()
                        .is_some_and(|payloads| matches(&sorted(payloads)))
            })
            .await?;
            sets.push(sorted(value["payloads"].as_array().ok_or("no payloads")?));
        }
    }
    Ok(sets)
}

fn sorted(payloads: &[Value]) -> Vec<String> {
    let mut held: Vec<String> = payloads
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    held.sort_unstable();
    held
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let others: Vec<&PlanAccount> = exec
        .plan
        .accounts
        .iter()
        .filter(|c| c.id != a.id && c.id != b.id && !exec.plan.deferred_accounts.contains(&c.id))
        .collect();
    let [c, d] = others.as_slice() else {
        return Err("rank 61 needs four accounts".into());
    };
    let (space, _) = spaces::space_pair(exec, &a, &b, &bid).await?;
    for member in [c] {
        let id = exec.real_account(&member.id).ok_or("member not ready")?;
        let input = json!({"spaceId":space,"targetAccountId":id});
        let invite = call(exec, &a.devices[0], "invite_link", input).await?;
        let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
        call(exec, &member.devices[0], "redeem_invite", input).await?;
        spaces::joined_membership(exec, &a, member, &id, &space).await?;
    }
    let made = call(
        exec,
        &a.devices[0],
        "webxdc_create_app_room",
        json!({"spaceId":space,"name":"durability room"}),
    )
    .await?;
    let room = json!({"spaceId":space,"channelId":made["channelId"]});
    let mut input = room.clone();
    input["version"] = json!("1");
    input["reset"] = json!("false");
    call(exec, &a.devices[0], "webxdc_set_room_app", input).await?;
    hold(exec, &[&a, &b, c], &room, 1, <[String]>::is_empty).await?;

    // 1. 3,000 updates from three writers, each at its pace.
    // Each writer writes on its own; the three run side by side.
    let writer = |account: &PlanAccount| {
        let room = room.clone();
        let account = account.clone();
        async move {
            for n in 0..PER_WRITER {
                let payload = format!("{{\"w\":\"{}\",\"n\":{n}}}", account.id);
                write_paced(exec, &account, &room, &payload).await?;
            }
            Ok::<(), String>(())
        }
    };
    tokio::try_join!(writer(&a), writer(&b), writer(c))?;
    let total = 3 * PER_WRITER;
    let id = exec.real_account(&d.id).ok_or("late member not ready")?;
    let input = json!({"spaceId":space,"targetAccountId":id});
    let invite = call(exec, &a.devices[0], "invite_link", input).await?;
    let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
    call(exec, &d.devices[0], "redeem_invite", input).await?;
    spaces::joined_membership(exec, &a, d, &id, &space).await?;
    let sets = hold(exec, &[&a, &b, c, d], &room, 1, |held| held.len() == total).await?;
    if sets.windows(2).any(|pair| pair[0] != pair[1]) {
        return Err("the members hold different update sets".into());
    }

    // 2. A modified client floods past its pace.
    call(
        exec,
        &b.devices[0],
        "spam_modified_client",
        json!({"flags":1}),
    )
    .await?;
    let mut update = room.clone();
    for n in 0..FLOOD {
        update["payload"] = json!(format!("{{\"flood\":{n}}}"));
        call(exec, &b.devices[0], "webxdc_room_update", update.clone()).await?;
    }
    call(
        exec,
        &b.devices[0],
        "spam_modified_client",
        json!({"flags":0}),
    )
    .await?;
    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    let flooded = |held: &[String]| {
        let count = held
            .iter()
            .filter(|payload| payload.contains("flood"))
            .count();
        count > 0 && count <= BURST && held.len() == total + count
    };
    let sets = hold(exec, &[&a, c, d], &room, 1, flooded).await?;
    if sets.windows(2).any(|pair| pair[0] != pair[1]) {
        return Err("the flood was cut differently on different members".into());
    }

    // 3. Compaction: one carried state, then a write after it reaches all four.
    let state = r#"{"compacted":true}"#;
    let mut input = room.clone();
    input["state"] = json!(state);
    call(exec, &a.devices[0], "webxdc_room_compact", input).await?;
    let only = |held: &[String]| held == [state.to_owned()];
    hold(exec, &[&a, &b, c, d], &room, 2, only).await?;
    write_paced(exec, c, &room, r#"{"after":"carry"}"#).await?;
    let after = |held: &[String]| held.len() == 2 && held.contains(&state.to_owned());
    hold(exec, &[&a, &b, c, d], &room, 2, after).await?;
    Ok(())
}
