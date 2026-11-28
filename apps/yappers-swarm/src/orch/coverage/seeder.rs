//! Opt-in coverage rank 41, multi-account Seeder (design `multiacct-seeder.md` section 8): an
//! account that is not in use keeps its Space and files available to others, authors nothing,
//! keeps its status hidden, and hands its store over to a full open without a lock left behind.
//!
//! 1. The owner W makes a Space S and invites the seeding account A2, the host account A, the
//!    late member L and K. A2 gets `mirror_space` and `manage_channels` (a manager, so a loss
//!    owes it a key rotation), A gets `kick` only (a moderator who rotates nothing). A2 mirrors
//!    S and turns its status sharing off; then its own process quits and the host bot A starts
//!    A2's seeder through the real inactive-runtime start in Seeder mode (`seeder_start`).
//! 2. L goes offline. W posts the history and the files; A2's seeder holds every file; W goes
//!    offline and A kicks K while A2 seeds: A2 records the owed rotation (a local row) and
//!    authors nothing. K goes offline.
//! 3. L comes back: it converges on S and fetches every file; of the members holding them only
//!    A2 is online.
//! 4. L and A see A2 present but never online, sampled through the convergence, and A2's own
//!    operations in S (every scope it holds, its writer lanes included) did not grow.
//! 5. While its seeder serves L a fetch, the host stops it and opens A2 in full in the same
//!    process at once, as the desktop's swap does (the store must be free); then A2's own
//!    process opens and pays the owed rotation.
//! 6. Scale: the host seeds 1, 4 and 8 fresh accounts; beyond one seeder's threads each more
//!    adds only its blob store's runtime (one per store, with a small fixed worker count, the
//!    vendored iroh-blobs' patch), every thread goes again at the stop, and eight seeders cost
//!    about twice the memory of four.
//!
//! Not driven here: the desktop host's own swap code (`AccountHost`, covered by its host tests
//! with a real store), a ticket join against A2, a pending leave or a checkpoint.
//!
//! Every measurement is written to the run's event log (`coverage_seeder_*`).

use super::spaces::joined_membership;
use super::{call, call_within, online, poll};
use crate::orch::{exec::Exec, ledger, plan::PlanAccount};
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};

/// The history W posts while L is offline.
const MESSAGES: usize = 300;
/// The files W posts with it.
const FILES: u64 = 20;
/// Each file's size.
const FILE_BYTES: u64 = 64 * 1024;
/// How long the seeder may take to hold every file, and L to converge.
const BOUND: Duration = Duration::from_secs(300);
/// The scale steps: seeders the host runs at once.
const SCALE: [u64; 3] = [1, 4, 8];
/// Threads the host may gain from one to eight seeders beyond one's and their blob store
/// runtimes: the pool's are shared, so only its blocking threads, which start on demand, may
/// still appear.
const THREAD_SLACK: i64 = 2;
/// Threads the host may keep after a step's seeders stopped and the hook waited past tokio's
/// blocking-thread keep-alive: only what other bot work started meanwhile.
const STOPPED_SLACK: i64 = 8;
/// A line's rotation coalescing window (hub-app `denial::IN_BATCH_ROTATION_WINDOW_MS`).
const ROTATION_WINDOW: Duration = Duration::from_secs(10 * 60);
/// How long a still-owed row waits for its watcher's next pass at most (hub-app
/// `SCOPED_SYNC_ANTI_ENTROPY_INTERVAL` plus the sweep's largest jitter).
const OWED_PASS_INTERVAL: Duration = Duration::from_secs(30 + 6);
/// The rotation's own commit and the probe's poll step.
const OWED_SLACK: Duration = Duration::from_secs(30);
/// How often A2's presence is sampled once L converged.
const PRESENCE_SAMPLES: usize = 3;
/// How far eight seeders' memory may grow beyond twice four seeders'. One seeder's growth is
/// about a megabyte, inside the working set's own noise (the OS trims and refills it), so it is
/// no baseline: the four and eight seeder steps are compared with each other. The real network
/// measured 6.0 MB for four and 14.6 MB for eight (2.4 x); a cost per seeder that grows with the
/// count still shows far beyond this.
const RSS_LINEAR: f64 = 1.25;

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let account = |index: usize| -> Result<PlanAccount, String> {
        exec.plan
            .accounts
            .get(index)
            .cloned()
            .ok_or_else(|| "the seeder probe needs five accounts".to_owned())
    };
    let (owner, host, seeding, late, kicked) = (
        account(0)?,
        account(1)?,
        account(2)?,
        account(3)?,
        account(4)?,
    );
    let id = |plan: &PlanAccount| {
        ledger::lock(&exec.ledger)
            .account_id(&plan.id)
            .ok_or_else(|| format!("{} has no account id", plan.id))
    };
    let (host_id, seeding_id, late_id, kicked_id) =
        (id(&host)?, id(&seeding)?, id(&late)?, id(&kicked)?);
    let w = owner.devices[0].as_str();
    let a = host.devices[0].as_str();

    // 1. The Space, its members, and A2's mirror with its status hidden.
    let space_created = tokio::time::Instant::now();
    let created = call(exec, w, "create_space", json!({"name":"seeder"})).await?;
    let space = created["spaceId"].clone();
    let channel = created["channels"][0]["channelId"].clone();
    for (member, member_id) in [
        (&host, &host_id),
        (&seeding, &seeding_id),
        (&late, &late_id),
        (&kicked, &kicked_id),
    ] {
        let invite = call(
            exec,
            w,
            "invite_link",
            json!({"spaceId":space,"targetAccountId":member_id}),
        )
        .await?;
        call(
            exec,
            &member.devices[0],
            "redeem_invite",
            json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
        )
        .await?;
        joined_membership(exec, &owner, member, member_id, &space).await?;
    }
    for (name, permissions, holder) in [
        (
            "Keepers",
            json!(["mirror_space", "manage_channels"]),
            &seeding_id,
        ),
        ("Moderators", json!(["kick"]), &host_id),
    ] {
        let role = call(
            exec,
            w,
            "define_role",
            json!({"spaceId":space,"name":name,"permissions":permissions}),
        )
        .await?;
        call(
            exec,
            w,
            "assign_role",
            json!({"spaceId":space,"roleId":role["roleId"],"accountId":holder}),
        )
        .await?;
    }
    poll(
        exec,
        &seeding.devices[0],
        "mirror_set",
        json!({"spaceId":space,"enabled":true}),
        |value| {
            value["spaceIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&space))
        },
    )
    .await?;
    call(
        exec,
        &seeding.devices[0],
        "presence_settings",
        json!({"shareStatus":false}),
    )
    .await?;
    online(exec, &seeding, false).await?;
    let data_dir = exec
        .fleet
        .slot(&seeding.devices[0])
        .ok_or("the seeding account has no slot")?
        .data_dir
        .to_string_lossy()
        .into_owned();
    let started = call(exec, a, "seeder_start", json!({"dataDir":data_dir})).await?;
    poll(
        exec,
        a,
        "seeder_mirrored",
        json!({"dataDir":data_dir,"spaceId":space}),
        |value| value["mirrored"] == true,
    )
    .await?;
    let own_before = own_operations(exec, a, &data_dir, &space).await?;
    exec.log.write(&json!({"event":"coverage_seeder_started",
        "spaceId":space, "startMs":started["startMs"], "ownOperations":own_before}));

    // 2. The history and files while L is offline; A2 holds them, then K is kicked and W and
    // K leave A2 alone online.
    online(exec, &late, false).await?;
    let mut nonces = Vec::new();
    for index in 0..MESSAGES {
        let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("seeder-text-{index}"));
        call(
            exec,
            w,
            "send_space",
            json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await?;
        nonces.push(nonce);
    }
    let mut files = Vec::new();
    for index in 0..FILES {
        let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("seeder-file-{index}"));
        let name = format!("seeder-{index}.bin");
        call(
            exec,
            w,
            "send_space_files",
            json!({
                "spaceId": space,
                "channelId": channel,
                "text": crate::nonce::item_marker(&nonce),
                "files": [{"name": name, "size": FILE_BYTES, "seed": index + 1}],
            }),
        )
        .await?;
        nonces.push(nonce.clone());
        files.push((
            nonce,
            name,
            crate::files::random_sha256(index + 1, FILE_BYTES),
        ));
    }
    // W's writer lane is one chain: the seeder holding the last file holds every earlier op.
    let held = wait_held(exec, a, &data_dir, &space, FILES * FILE_BYTES).await?;
    exec.log
        .write(&json!({"event":"coverage_seeder_held", "heldBytes":held}));
    // W (the owner, a manager too) goes first, so no other manager rotates for the kick.
    online(exec, &owner, false).await?;
    poll(
        exec,
        a,
        "kick",
        json!({"spaceId":space,"accountId":kicked_id}),
        |_| true,
    )
    .await?;
    let owed = poll(
        exec,
        a,
        "seeder_owed",
        json!({"dataDir":data_dir,"spaceId":space}),
        |value| value["dueAtMs"].is_u64(),
    )
    .await
    .map_err(|error| format!("the seeding manager recorded no owed rotation: {error}"))?;
    exec.log
        .write(&json!({"event":"coverage_seeder_owed", "owed":owed}));
    online(exec, &kicked, false).await?;

    // 3. L converges from A2 alone and fetches every file from it.
    online(exec, &late, true).await?;
    let l = late.devices[0].as_str();
    let missing = wait_converged(exec, l, &space, &nonces).await?;
    let mut samples = Vec::new();
    for _ in 0..PRESENCE_SAMPLES {
        for observer in [l, a] {
            samples.push(presence_of(exec, observer, &space, &seeding_id).await?);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    if !missing.is_empty() {
        return Err(format!(
            "{} of {} items missing on the late member with only the seeder online",
            missing.len(),
            nonces.len()
        ));
    }
    let (first, rest) = files.split_at(files.len() / 2);
    verify_files(exec, l, &space, &channel, first).await?;

    // 4. A2 stays hidden to L and A, and authored nothing, the owed rotation included.
    exec.log
        .write(&json!({"event":"coverage_seeder_presence", "samples":samples}));
    if let Some(shown) = samples.iter().find(|shown| shown["online"] == true) {
        return Err(format!(
            "the seeder shows online with its sharing off: {shown}"
        ));
    }
    let own_after = own_operations(exec, a, &data_dir, &space).await?;
    if own_after != own_before {
        return Err(format!(
            "the seeding account authored {} operations while it seeded",
            own_after.saturating_sub(own_before)
        ));
    }

    // 5. A2 opens in full while its seeder serves L the rest of the files.
    let fetches = verify_files(exec, l, &space, &channel, rest);
    let handover = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let opened = call(exec, a, "seeder_open_full", json!({"dataDir":data_dir})).await?;
        if opened["released"] != true {
            return Err("the host's full open still held the store".to_owned());
        }
        online(exec, &seeding, true).await?;
        Ok::<Value, String>(opened)
    };
    let (fetched, stopped) = tokio::join!(fetches, handover);
    let stopped = stopped.map_err(|error| format!("the full open after the seeder: {error}"))?;
    exec.log.write(&json!({"event":"coverage_seeder_handover",
        "stopMs":stopped["stopMs"], "openMs":stopped["openMs"], "restFetched":fetched.is_ok(),
        "restError":fetched.as_ref().err()}));
    fetched.map_err(|error| format!("the rest of the files after the handover: {error}"))?;
    // A2's own full open pays what it owed while it seeded. Every rotation path, the owed
    // one included, keeps the line's coalescing window (hub-app `denial`'s
    // `IN_BATCH_ROTATION_WINDOW_MS`, "coalesce every rotation" since 2026-11-25): a loss
    // inside ten minutes of the line's current epoch, here the Space's own first epoch,
    // rotates once that epoch is older. Its watcher passes the row again every sync interval
    // plus jitter, so the row is paid within one such interval of the window's end.
    let paid_by = space_created + ROTATION_WINDOW + OWED_PASS_INTERVAL + OWED_SLACK;
    let paid = loop {
        let owed = call(
            exec,
            &seeding.devices[0],
            "owed_rotation",
            json!({"spaceId":space}),
        )
        .await;
        if owed.as_ref().is_ok_and(|value| value["dueAtMs"].is_null()) {
            break Ok(());
        }
        if tokio::time::Instant::now() >= paid_by {
            break Err(format!(
                "the full open did not pay the owed rotation {}s after the Space's first \
                 epoch: {owed:?}",
                (tokio::time::Instant::now() - space_created).as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    paid?;
    exec.log.write(&json!({"event":"coverage_seeder_owed_paid",
        "afterEpochMs": u64::try_from(space_created.elapsed().as_millis()).unwrap_or(u64::MAX)}));

    // 6. The cost of 1, 4 and 8 seeders on one host.
    scale(exec, a).await
}

/// `subject`'s entry in `observer`'s presence of `space`; an error when it lists none.
async fn presence_of(
    exec: &Exec,
    observer: &str,
    space: &Value,
    subject: &str,
) -> Result<Value, String> {
    let presence = call(exec, observer, "presence", json!({"spaceId":space})).await?;
    presence["members"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|member| member["accountId"] == subject)
        .cloned()
        .ok_or_else(|| format!("{observer} lists no presence entry for the seeder: {presence}"))
}

/// How many operations the seeding account authored in `space`, read through its seeder.
async fn own_operations(
    exec: &Exec,
    host: &str,
    data_dir: &str,
    space: &Value,
) -> Result<u64, String> {
    call(
        exec,
        host,
        "seeder_own_ops",
        json!({"dataDir":data_dir,"spaceId":space}),
    )
    .await?["count"]
        .as_u64()
        .ok_or_else(|| "no own operation count".to_owned())
}

/// Waits until the seeder holds at least `bytes` of `space`'s files.
async fn wait_held(
    exec: &Exec,
    host: &str,
    data_dir: &str,
    space: &Value,
    bytes: u64,
) -> Result<u64, String> {
    let deadline = tokio::time::Instant::now() + BOUND;
    loop {
        let held = call(
            exec,
            host,
            "seeder_mirror_spaces",
            json!({"dataDir":data_dir}),
        )
        .await
        .ok()
        .and_then(|mirror| {
            mirror["status"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|status| status["spaceId"] == *space)
                .and_then(|status| status["heldBytes"].as_u64())
        })
        .unwrap_or(0);
        if held >= bytes {
            return Ok(held);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "the seeder holds {held} of {bytes} bytes after {}s",
                BOUND.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Waits until `device` shows every item of `nonces` in `space`; answers what it still lacks.
async fn wait_converged(
    exec: &Exec,
    device: &str,
    space: &Value,
    nonces: &[String],
) -> Result<Vec<String>, String> {
    let deadline = tokio::time::Instant::now() + BOUND;
    loop {
        let shown: BTreeSet<String> = call(exec, device, "mirror_view", json!({"spaceId":space}))
            .await
            .map(|view| {
                view["channels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|channel| channel["messages"].as_array().into_iter().flatten())
                    .filter_map(|message| message["text"].as_str().and_then(crate::nonce::item_of))
                    .collect()
            })
            .unwrap_or_default();
        let missing: Vec<String> = nonces
            .iter()
            .filter(|nonce| !shown.contains(*nonce))
            .cloned()
            .collect();
        if missing.is_empty() || tokio::time::Instant::now() >= deadline {
            return Ok(missing);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Fetches `files` on `device` and checks each against what was sent.
async fn verify_files(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    files: &[(String, String, String)],
) -> Result<(), String> {
    let items: Vec<Value> = files
        .iter()
        .map(|(nonce, name, _)| {
            json!({"key":name,"kind":"space","spaceId":space,"channelId":channel,
                "nonce":nonce,"fileName":name,"timeoutMs":180_000})
        })
        .collect();
    let answer = call_within(
        exec,
        device,
        "fetch_verify",
        json!({"items":items}),
        Duration::from_secs(240),
    )
    .await?;
    let results = answer["results"].as_array().cloned().unwrap_or_default();
    let mut failed = Vec::new();
    for ((_, name, sha256), result) in files.iter().zip(&results) {
        if result["ok"] != true {
            failed.push(format!("{name}: {} {}", result["error"], result["detail"]));
        } else if result["sha256"] != sha256.as_str() || result["size"].as_u64() != Some(FILE_BYTES)
        {
            failed.push(format!(
                "{name}: {} bytes {}",
                result["size"], result["sha256"]
            ));
        }
    }
    if results.len() < files.len() {
        failed.push(format!("{} of {} answered", results.len(), files.len()));
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} files failed with only the seeder online: {}",
            failed.len(),
            failed.join("; ")
        ))
    }
}

/// Seeds 1, 4 and 8 fresh accounts on the host: beyond one seeder only the blob store runtimes
/// add threads, every thread goes at the stop, and eight seeders cost about twice four's memory.
async fn scale(exec: &Exec, host: &str) -> Result<(), String> {
    let mut steps = Vec::new();
    for count in SCALE {
        let step = call_within(
            exec,
            host,
            "seeder_scale",
            json!({"count":count,"settleMs":10_000}),
            Duration::from_secs(300),
        )
        .await?;
        exec.log
            .write(&json!({"event":"coverage_seeder_scale", "step":step}));
        let grew = |key: &str| {
            let before = step["before"][key].as_i64();
            let seeding = step["seeding"][key].as_i64();
            before
                .zip(seeding)
                .map(|(before, seeding)| seeding - before)
        };
        let kept = step["before"]["threads"]
            .as_i64()
            .zip(step["stopped"]["threads"].as_i64())
            .map(|(before, stopped)| stopped - before);
        if let Some(kept) = kept
            && kept > STOPPED_SLACK
        {
            return Err(format!("{count} stopped seeders kept {kept} threads"));
        }
        let store_threads = step["storeThreads"].as_i64().unwrap_or(0);
        steps.push((count, grew("threads"), grew("rssBytes"), store_threads));
    }
    let (_, one_threads, _, _) = steps[0];
    for (count, threads, _, store_threads) in &steps[1..] {
        let more = *count as i64 - 1;
        if let (Some(one), Some(threads)) = (one_threads, threads)
            && *threads > one + more * store_threads + THREAD_SLACK
        {
            return Err(format!(
                "{count} seeders added {threads} threads, one added {one} \
                 ({store_threads} per blob store runtime)"
            ));
        }
    }
    // Memory: eight seeders cost about twice what four do (see `RSS_LINEAR`).
    let (four, eight) = (steps[1], steps[2]);
    if let (Some(four_rss), Some(eight_rss)) = (four.2, eight.2)
        && four_rss > 0
        && eight_rss as f64 > (eight.0 as f64 / four.0 as f64) * RSS_LINEAR * four_rss as f64
    {
        return Err(format!(
            "{} seeders added {eight_rss} resident bytes, {} added {four_rss}",
            eight.0, four.0
        ));
    }
    Ok(())
}
