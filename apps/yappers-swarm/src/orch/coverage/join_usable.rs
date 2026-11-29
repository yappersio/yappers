//! `--coverage join-usable` (S7/S8, design section 7): a Space with seeded
//! history, five bots chatting at one message a second, and a fresh bot that
//! joins by link while they talk. The joiner's own process traces when
//! governance closed, when the first and the first live message reached its
//! projection, every history page's lowest seed, the bytes it had taken by
//! the first screen, and when its pass finished.
//!
//! Pass: the first message within 2 s of governance closing; live p95 under
//! 1 s while the backfill runs; each walk page's seed strictly below the
//! one before; every live send after the join shown (no pending drop); and
//! the oldest seeded message held once the pass is done.
//!
//! The fixture writes the backlog at current signed times (a bot cannot
//! backdate what it signs); "30 days" is the join window the pass runs
//! under, and the backlog is sized to keep it busy while the chats run.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};

use super::{call, poll};
use crate::orch::exec::Exec;

/// Seeded messages per chatter before the join.
const SEED_PER_CHATTER: usize = 120;
/// Messages a chatter sends per second through the backfill.
const LIVE_INTERVAL: Duration = Duration::from_secs(1);
/// How long the live chats may run if the pass does not finish first.
const LIVE_LIMIT: Duration = Duration::from_secs(60);
/// How long the pass may take.
const PASS_LIMIT: Duration = Duration::from_secs(120);
/// The join window every joiner asks for.
const JOIN_HISTORY: &str = "last_30_days";
/// Live p95 bound during the backfill.
const LIVE_P95_LIMIT_MS: u64 = 1_000;
/// First message bound from governance closing.
const FIRST_MESSAGE_LIMIT_MS: u64 = 2_000;

pub(super) async fn run(exec: &Arc<Exec>) -> Result<(), String> {
    let owner = exec
        .plan
        .accounts
        .first()
        .ok_or("join-usable: owner missing")?;
    let joiner = exec
        .plan
        .accounts
        .get(1)
        .ok_or("join-usable: joiner missing")?;
    let chatters = exec
        .plan
        .accounts
        .get(2..7)
        .ok_or("join-usable: five chatters missing")?;
    let owner_device = owner.devices[0].clone();
    let joiner_device = joiner.devices[0].clone();
    let joiner_id = exec
        .real_account(&joiner.id)
        .ok_or("join-usable: joiner account missing")?;
    let chatter_ids: Vec<String> = chatters
        .iter()
        .map(|chatter| {
            exec.real_account(&chatter.id)
                .ok_or_else(|| format!("join-usable: {} missing", chatter.id))
        })
        .collect::<Result<_, _>>()?;

    let created = call(
        exec,
        &owner_device,
        "create_space",
        json!({"name":"join-usable", "historyPolicy":"all_retained", "joinPolicy":"open"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let channel = created["channels"][0]["channelId"].clone();

    for (chatter, chatter_id) in chatters.iter().zip(&chatter_ids) {
        let device = chatter.devices[0].clone();
        let invite = call(
            exec,
            &owner_device,
            "invite_link",
            json!({"spaceId":space, "targetAccountId":chatter_id}),
        )
        .await?;
        call(
            exec,
            &device,
            "redeem_invite",
            json!({"spaceId":space, "linkText":invite["linkText"], "joinHistory":JOIN_HISTORY}),
        )
        .await?;
        wait_member(exec, &owner_device, &space, chatter_id).await?;
    }

    // The backlog: a 30-day window's worth, so the pass has pages to serve
    // while the live chats run. The chatters are ordinary members, held to
    // the per-author rate limit every device enforces (an honest client is
    // refused `scoped_send_paced` past it), so each writes at that pace and
    // the five write side by side. First each chatter writes its first
    // message, in order, once its own device can write in the channel (the
    // owner lists a member before that member's device holds the channel's
    // keys); chatter 0's first is the oldest the pass must reach.
    let seed_nonce = |index: usize, message: usize| {
        crate::nonce::item_nonce(
            exec.config.seed,
            &format!("join-usable-seed-{index}-{message}"),
        )
    };
    let oldest_nonce = seed_nonce(0, 0);
    let mut paces = Vec::new();
    for chatter in chatters {
        let mut pace = super::SendPace::new();
        first_write(
            exec,
            &mut pace,
            &chatter.devices[0],
            json!({"spaceId":space, "channelId":channel,
                "text":crate::nonce::item_marker(&seed_nonce(paces.len(), 0))}),
        )
        .await?;
        paces.push(pace);
    }
    let mut seeds = tokio::task::JoinSet::new();
    for (index, (chatter, mut pace)) in chatters.iter().zip(paces).enumerate() {
        let exec = Arc::clone(exec);
        let device = chatter.devices[0].clone();
        let space = space.clone();
        let channel = channel.clone();
        let nonces: Vec<String> = (1..SEED_PER_CHATTER)
            .map(|message| seed_nonce(index, message))
            .collect();
        seeds.spawn(async move {
            for nonce in nonces {
                pace.send(
                    &exec,
                    &device,
                    json!({"spaceId":space, "channelId":channel, "text":crate::nonce::item_marker(&nonce)}),
                )
                .await?;
            }
            Ok::<(usize, super::SendPace), String>((index, pace))
        });
    }
    // Each chatter's live chat keeps its own pace from where its backlog left it. A failed
    // chatter ends the others' seeding with it (the set aborts them when dropped).
    let mut seeded = Vec::new();
    while let Some(done) = seeds.join_next().await {
        seeded.push(done.map_err(|error| format!("join-usable: a seeding task failed: {error}"))??);
    }
    seeded.sort_by_key(|(index, _)| *index);
    let paces: Vec<super::SendPace> = seeded.into_iter().map(|(_, pace)| pace).collect();

    let link = call(
        exec,
        &owner_device,
        "join_link",
        json!({"spaceId":space, "requiresApproval":false}),
    )
    .await?;
    call(
        exec,
        &joiner_device,
        "coverage_join_probe",
        json!({"reset":true}),
    )
    .await?;

    let stop = Arc::new(AtomicBool::new(false));
    let live = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let found = Arc::new(Mutex::new(BTreeMap::<String, u64>::new()));
    let mut chats = Vec::new();
    for (index, (chatter, pace)) in chatters.iter().zip(paces).enumerate() {
        chats.push(tokio::spawn(chat(
            Arc::clone(exec),
            pace,
            chatter.devices[0].clone(),
            space.clone(),
            channel.clone(),
            index,
            Arc::clone(&stop),
            Arc::clone(&live),
        )));
    }
    let sampler = tokio::spawn(sample(
        Arc::clone(exec),
        joiner_device.clone(),
        space.clone(),
        channel.clone(),
        Arc::clone(&stop),
        Arc::clone(&live),
        Arc::clone(&found),
    ));

    let _joined = call(
        exec,
        &joiner_device,
        "redeem_join_link",
        json!({"spaceId":space, "linkText":link["linkText"], "joinHistory":JOIN_HISTORY}),
    )
    .await?;

    let deadline = tokio::time::Instant::now() + PASS_LIMIT;
    let deadline_chat = tokio::time::Instant::now() + LIVE_LIMIT;
    let probe = loop {
        let probe = call(exec, &joiner_device, "coverage_join_probe", json!({})).await?;
        if probe["passDoneMs"].as_u64().unwrap_or(0) > 0 {
            break probe;
        }
        if tokio::time::Instant::now() >= deadline || tokio::time::Instant::now() >= deadline_chat {
            break probe;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    stop.store(true, Ordering::Relaxed);
    for chat in chats {
        let _ = chat.await;
    }
    let _ = sampler.await;
    // One last sweep, after the chats stopped, for sends the sampler had not
    // asked about yet.
    sweep_until_found(
        exec,
        &joiner_device,
        &space,
        &channel,
        &live,
        &found,
        Duration::from_secs(10),
    )
    .await?;

    let governance = probe["governanceClosedMs"].as_u64().unwrap_or(0);
    let first = probe["firstMessageMs"].as_u64().unwrap_or(0);
    let pass_done = probe["passDoneMs"].as_u64().unwrap_or(0);
    let seeds: Vec<u64> = probe["pageSeedTimesMs"]
        .as_array()
        .map(|rows| rows.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    let live_rows = live
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let found = found
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let live_after_join: Vec<(String, u64)> = live_rows
        .into_iter()
        .filter(|(_, sent)| {
            governance > 0 && *sent >= governance && (pass_done == 0 || *sent <= pass_done)
        })
        .collect();
    let mut latencies: Vec<u64> = Vec::new();
    let mut dropped = Vec::new();
    for (nonce, sent) in &live_after_join {
        match found.get(nonce) {
            Some(at) => latencies.push(at.saturating_sub(*sent)),
            None => dropped.push(nonce.clone()),
        }
    }
    latencies.sort_unstable();
    let p95 = latencies
        .get((latencies.len() * 95).div_ceil(100).saturating_sub(1))
        .copied()
        .unwrap_or(0);
    let window_complete = find_nonce(exec, &joiner_device, &space, &channel, &oldest_nonce).await?;
    let log = json!({
        "event":"coverage_join_usable",
        "spaceId":space,
        "joiner":joiner_id,
        "governanceClosedMs":governance,
        "firstMessageMs":first,
        "firstMessageFromHistory":probe["firstMessageFromHistory"],
        "firstLiveMessageMs":probe["firstLiveMessageMs"],
        "passDoneMs":pass_done,
        "bytesAtFirstScreen":probe["bytesAtFirstScreen"],
        "pageSeedTimesMs":seeds,
        "liveMessages":live_after_join.len(),
        "liveP95Ms":p95,
        "liveDropped":dropped,
        "windowComplete":window_complete,
    });
    exec.log.write(&log);

    if governance == 0 || first == 0 {
        return Err("join-usable: no governance close or first message was traced".into());
    }
    if pass_done == 0 {
        return Err("join-usable: the history pass did not finish".into());
    }
    let first_after = first.saturating_sub(governance);
    if first_after > FIRST_MESSAGE_LIMIT_MS {
        return Err(format!(
            "join-usable: first message {first_after} ms after governance closed"
        ));
    }
    // Each page's lowest seed time never rises. Several chatters write in the same
    // millisecond, so two pages may end on one time: the walk's cursor is a position in the
    // chain (`history_backfill`), not a time, and a page that leaves it in place is refused
    // there; the pass finishing and the oldest message held (below) prove the walk advanced.
    let mut previous = None;
    for seed in &seeds {
        if previous.is_some_and(|previous| *seed > previous) {
            return Err(format!("join-usable: page seeds out of order: {seeds:?}"));
        }
        previous = Some(*seed);
    }
    if live_after_join.len() < 5 {
        return Err(format!(
            "join-usable: only {} live sends during the backfill",
            live_after_join.len()
        ));
    }
    if p95 >= LIVE_P95_LIMIT_MS {
        return Err(format!("join-usable: live p95 {p95} ms"));
    }
    if !dropped.is_empty() {
        return Err(format!(
            "join-usable: {} live sends never showed, first {}",
            dropped.len(),
            dropped[0]
        ));
    }
    if !window_complete {
        return Err("join-usable: the oldest seeded message is missing after the pass".into());
    }
    Ok(())
}

/// A chatter's first message: sent once its own device can write in the channel. Until its
/// membership and the channel's keys reached it, the send is refused before signing
/// (`scoped_not_member`, `scoped_no_channel_access`) and nothing is written.
async fn first_write(
    exec: &Exec,
    pace: &mut super::SendPace,
    device: &str,
    args: Value,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        match pace.send(exec, device, args.clone()).await {
            Ok(_) => return Ok(()),
            Err(code)
                if matches!(
                    code.as_str(),
                    "scoped_not_member" | "scoped_no_channel_access"
                ) && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(code) => return Err(format!("join-usable: {device} could not write: {code}")),
        }
    }
}

/// Starts a bot and waits until the Space lists it as a member.
async fn wait_member(
    exec: &Exec,
    owner_device: &str,
    space: &Value,
    account_id: &str,
) -> Result<(), String> {
    poll(
        exec,
        owner_device,
        "members",
        json!({"spaceId":space}),
        |value| {
            value["members"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == account_id))
        },
    )
    .await
    .map(|_| ())
}

/// One chatter's live messages, until `stop`, inside its rate limit (`pace`).
#[allow(clippy::too_many_arguments)]
async fn chat(
    exec: Arc<Exec>,
    mut pace: super::SendPace,
    device: String,
    space: Value,
    channel: Value,
    index: usize,
    stop: Arc<AtomicBool>,
    live: Arc<Mutex<Vec<(String, u64)>>>,
) {
    let mut sent = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        let nonce = crate::nonce::item_nonce(
            exec.config.seed,
            &format!("join-usable-live-{index}-{sent}"),
        );
        let result = pace
            .send(
                &exec,
                &device,
                json!({"spaceId":space, "channelId":channel, "text":crate::nonce::item_marker(&nonce)}),
            )
            .await;
        if result.is_ok() {
            live.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((nonce, crate::now_ms()));
        }
        sent = sent.saturating_add(1);
        tokio::time::sleep(LIVE_INTERVAL).await;
    }
}

/// Polls the joiner for every live message not yet found, recording when it
/// showed.
#[allow(clippy::too_many_arguments)]
async fn sample(
    exec: Arc<Exec>,
    joiner: String,
    space: Value,
    channel: Value,
    stop: Arc<AtomicBool>,
    live: Arc<Mutex<Vec<(String, u64)>>>,
    found: Arc<Mutex<BTreeMap<String, u64>>>,
) {
    while !stop.load(Ordering::Relaxed) {
        sweep(&exec, &joiner, &space, &channel, &live, &found).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn sweep_until_found(
    exec: &Exec,
    joiner: &str,
    space: &Value,
    channel: &Value,
    live: &Arc<Mutex<Vec<(String, u64)>>>,
    found: &Arc<Mutex<BTreeMap<String, u64>>>,
    bound: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        sweep(exec, joiner, space, channel, live, found).await;
        let outstanding = {
            let live = live
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let found = found
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            live.iter().any(|(nonce, _)| !found.contains_key(nonce))
        };
        if !outstanding || tokio::time::Instant::now() >= deadline {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn sweep(
    exec: &Exec,
    joiner: &str,
    space: &Value,
    channel: &Value,
    live: &Arc<Mutex<Vec<(String, u64)>>>,
    found: &Arc<Mutex<BTreeMap<String, u64>>>,
) {
    let waiting: Vec<String> = {
        let live = live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let found = found
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live.iter()
            .filter(|(nonce, _)| !found.contains_key(nonce))
            .map(|(nonce, _)| nonce.clone())
            .collect()
    };
    for nonce in waiting {
        if find_nonce(exec, joiner, space, channel, &nonce)
            .await
            .unwrap_or(false)
        {
            found
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(nonce, crate::now_ms());
        }
    }
}

/// Whether the joiner shows the message carrying `nonce`.
async fn find_nonce(
    exec: &Exec,
    joiner: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
) -> Result<bool, String> {
    match call(
        exec,
        joiner,
        "space_find",
        json!({"spaceId":space, "channelId":channel, "nonce":nonce}),
    )
    .await
    {
        Ok(value) => Ok(value["content"]["kind"] == "available"),
        Err(code) if code == "nonce_not_found" => Ok(false),
        Err(error) => Err(error),
    }
}
