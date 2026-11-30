//! Rank 70: a real mailbox change with two run-owned production-style
//! stores. A starts on both, switches to one, and returns to both. Online and
//! offline friends learn the new ticket; a DM queued before the switch is
//! retried to the new store exactly once, the old store gains nothing after
//! the change, and a shared Space keeps carrying messages.
use super::enrollment;
use super::spaces::{joined_membership, space_pair};
use super::{call, online, poll};
use crate::mailbox::coverage::Stores;
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const TIMEOUT: Duration = Duration::from_secs(20 * 60);

fn checks_pass(value: &Value) -> bool {
    value.as_array().is_some_and(|rows| {
        !rows.is_empty()
            && rows
                .iter()
                .all(|row| row["passed"] == 63 && row["reason"].is_null())
    })
}

fn stores_from(state: &Value) -> Vec<Value> {
    state["sources"]
        .as_array()
        .map(|rows| rows.iter().map(|row| row["storeId"].clone()).collect())
        .unwrap_or_default()
}

async fn wait_ticket(
    exec: &Exec,
    device: &str,
    peer: &str,
    expected: &[Value],
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        let state = call(exec, device, "coverage_mailbox_state", json!({"peer":peer})).await?;
        let sources = state["peerTicket"]["sources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if state["peerTicket"]["ticket"] == true
            && sources.len() == expected.len()
            && expected.iter().all(|store| sources.contains(store))
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{device} never learned the mailbox of {peer}: expected {expected:?}, state {state}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn wait_progress(
    exec: &Exec,
    device: &str,
    delivery: &Value,
    wanted: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if super::mailbox::progress(exec, device, delivery).await? == wanted {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device}'s delivery never became {wanted}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn wait_dm_within(
    exec: &Exec,
    device: &str,
    peer: &str,
    nonce: &str,
    budget: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if call(exec, device, "dm_find", json!({"peer":peer,"nonce":nonce}))
            .await
            .is_ok()
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "{device} never received the DM {nonce} from {peer}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn dm_count(exec: &Exec, device: &str, peer: &str, nonce: &str) -> Result<usize, String> {
    let page = call(exec, device, "dm_page", json!({"peer":peer})).await?;
    Ok(page["messages"]
        .as_array()
        .ok_or("DM page missing")?
        .iter()
        .filter(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(nonce))
        })
        .count())
}

fn counter(stats: &Value, field: &str) -> u64 {
    stats[field].as_u64().unwrap_or(0)
}

fn any_growth(before: &Value, after: &Value) -> bool {
    ["recordBytes", "residentItems", "retainedIdentities"]
        .iter()
        .any(|field| counter(after, field) > counter(before, field))
}

pub(super) async fn run(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    if !exec.config.local_only() || exec.config.network.mailbox != "local" {
        return Err("mailbox-change requires --network local_only --mailbox local".into());
    }
    let owner = &exec.plan.accounts[0];
    let bob = &exec.plan.accounts[1];
    let carol = &exec.plan.accounts[2];
    let owner_id = exec.real_account(&owner.id).ok_or("owner missing")?;
    let bob_id = exec.real_account(&bob.id).ok_or("bob missing")?;
    let carol_id = exec.real_account(&carol.id).ok_or("carol missing")?;
    for account in &exec.plan.accounts {
        enrollment::ready(exec, &account.devices[0], 2).await?;
    }
    let before = call(exec, &owner.devices[0], "coverage_mailbox_state", json!({})).await?;
    let old_stores = stores_from(&before);
    if old_stores.len() != 2 {
        return Err(format!("the fixture did not start on two stores: {before}"));
    }
    for friend in [bob, carol] {
        let friend_id = exec.real_account(&friend.id).ok_or("friend missing")?;
        wait_ticket(exec, &friend.devices[0], &owner_id, &old_stores).await?;
        wait_ticket(exec, &owner.devices[0], &friend_id, &old_stores).await?;
    }
    let (space, channel) = space_pair(exec, owner, bob, &bob_id).await?;
    let invite = call(
        exec,
        &owner.devices[0],
        "invite_link",
        json!({"spaceId":space,"targetAccountId":carol_id}),
    )
    .await?;
    call(
        exec,
        &carol.devices[0],
        "redeem_invite",
        json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
    )
    .await?;
    joined_membership(exec, owner, carol, &carol_id, &space).await?;

    // The consent is the product's typed confirmation, and the switch resumes
    // from it after a restart. A is offline while B queues the first DM.
    let desired = json!({"choice":"custom","sources":[stores.sources[1]]});
    if !checks_pass(&call(exec, &owner.devices[0], "mailbox_check", desired.clone()).await?) {
        return Err("the new store did not pass its mailbox checks".into());
    }
    call(
        exec,
        &owner.devices[0],
        "mailbox_confirm",
        json!({"settings":desired,"confirmation":"I know what I'm doing","language":"en"}),
    )
    .await?;
    // Keep the new store down until the pre-switch DM is accepted so the
    // sender's queued copy demonstrably sits on the old store.
    stores.down(1).await?;
    online(exec, owner, false).await?;
    let queued_nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-mailbox-change-queued");
    let queued = call(
        exec,
        &bob.devices[0],
        "send_dm",
        json!({"peer":owner_id,"text":crate::nonce::item_marker(&queued_nonce)}),
    )
    .await?;
    wait_progress(exec, &bob.devices[0], &queued, "sent").await?;
    online(exec, bob, false).await?;
    stores.up(1).await?;
    online(exec, owner, true).await?;
    let active = poll(
        exec,
        &owner.devices[0],
        "coverage_mailbox_state",
        json!({}),
        |state| {
            stores_from(state).len() == 1
                && stores_from(state)[0] == json!(stores.sources[1]["storeId"])
                && state["owned"].as_array().is_some_and(|owned| {
                    owned.iter().any(|row| row["closed"] == true)
                        && owned
                            .iter()
                            .filter(|row| row["closed"] == true)
                            .all(|row| row["finalRead"] == true)
                })
        },
    )
    .await?;
    let generation = active["generation"].as_u64().unwrap_or(0);
    if generation <= before["generation"].as_u64().unwrap_or(0) {
        return Err("the mailbox generation did not advance".into());
    }
    let new_store = stores_from(&active)[0].clone();
    let old_before = stores.statistics(0)?;
    let new_before = stores.statistics(1)?;

    // B's client holds the pre-switch delivery until it sees A's new ticket.
    online(exec, bob, true).await?;
    wait_ticket(
        exec,
        &bob.devices[0],
        &owner_id,
        std::slice::from_ref(&new_store),
    )
    .await?;
    wait_dm_within(
        exec,
        &owner.devices[0],
        &bob_id,
        &queued_nonce,
        Duration::from_secs(180),
    )
    .await?;
    if dm_count(exec, &owner.devices[0], &bob_id, &queued_nonce).await? != 1 {
        return Err("the queued DM was duplicated on A".into());
    }
    let old_after_queued = stores.statistics(0)?;
    let new_after_queued = stores.statistics(1)?;
    if !any_growth(&new_before, &new_after_queued) {
        return Err(format!(
            "the queued DM did not reach the new store: before {new_before}, after {new_after_queued}"
        ));
    }
    if any_growth(&old_before, &old_after_queued) {
        return Err(format!(
            "the queued DM was written to the old store: before {old_before}, after {old_after_queued}"
        ));
    }

    online(exec, carol, true).await?;
    for friend in [bob, carol] {
        wait_ticket(
            exec,
            &friend.devices[0],
            &owner_id,
            std::slice::from_ref(&new_store),
        )
        .await?;
    }

    // New DMs on both online friends and a Space message from each prove the
    // new ticket is used for mail and the Space session keeps working.
    for (friend, friend_id, label) in [(bob, &bob_id, "online"), (carol, &carol_id, "was-offline")]
    {
        let nonce = crate::nonce::item_nonce(
            exec.config.seed,
            &format!("coverage-mailbox-change-{label}"),
        );
        call(
            exec,
            &friend.devices[0],
            "send_dm",
            json!({"peer":owner_id,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        wait_dm_within(
            exec,
            &owner.devices[0],
            friend_id,
            &nonce,
            Duration::from_secs(120),
        )
        .await?;
        if dm_count(exec, &owner.devices[0], friend_id, &nonce).await? != 1 {
            return Err(format!("A holds more than one copy of {label}'s DM"));
        }
        let nonce =
            crate::nonce::item_nonce(exec.config.seed, &format!("coverage-mailbox-space-{label}"));
        call(
            exec,
            &friend.devices[0],
            "send_space",
            json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        poll(
            exec,
            &owner.devices[0],
            "space_find",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
            |value| value["content"]["kind"] == "available",
        )
        .await?;
    }
    let old_after = stores.statistics(0)?;
    let new_after = stores.statistics(1)?;
    if any_growth(&old_after_queued, &old_after) {
        return Err(format!(
            "the old store gained records after the switch: before {old_after_queued}, after {old_after}"
        ));
    }
    if !any_growth(&new_after_queued, &new_after) {
        return Err("the new store did not grow with the post-switch messages".into());
    }

    // Back to both stores; a message from the friend who was offline during
    // the first change still arrives once.
    let defaults = json!({"choice":"operator"});
    if !checks_pass(&call(exec, &owner.devices[0], "mailbox_check", defaults.clone()).await?) {
        return Err("the return checks failed".into());
    }
    call(
        exec,
        &owner.devices[0],
        "mailbox_confirm",
        json!({"settings":defaults,"confirmation":"I know what I'm doing","language":"en"}),
    )
    .await?;
    poll(
        exec,
        &owner.devices[0],
        "mailbox_status",
        json!({}),
        |state| state["choice"] == "operator" && state["status"] == "configured",
    )
    .await?;
    poll(
        exec,
        &owner.devices[0],
        "coverage_mailbox_state",
        json!({}),
        |state| stores_from(state).len() == 2,
    )
    .await?;
    for friend in [bob, carol] {
        wait_ticket(exec, &friend.devices[0], &owner_id, &old_stores).await?;
    }
    let returned = crate::nonce::item_nonce(exec.config.seed, "coverage-mailbox-change-returned");
    call(
        exec,
        &carol.devices[0],
        "send_dm",
        json!({"peer":owner_id,"text":crate::nonce::item_marker(&returned)}),
    )
    .await?;
    wait_dm_within(
        exec,
        &owner.devices[0],
        &carol_id,
        &returned,
        Duration::from_secs(120),
    )
    .await?;
    if dm_count(exec, &owner.devices[0], &carol_id, &returned).await? != 1 {
        return Err("the returned mailbox duplicated a DM".into());
    }
    exec.log.write(&json!({
        "event":"coverage_70_mailbox_change",
        "oldStores":old_stores,
        "newStore":new_store,
        "generation":generation,
        "oldBefore":old_before,
        "oldAfterQueued":old_after_queued,
        "oldAfter":old_after,
        "newBefore":new_before,
        "newAfterQueued":new_after_queued,
        "newAfter":new_after,
    }));
    Ok(())
}
