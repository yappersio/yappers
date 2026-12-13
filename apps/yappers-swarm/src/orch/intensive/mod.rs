//! The intensive run (`--intensive`): about two hours on the real network
//! with every feature in use at once while the network misbehaves in waves,
//! and detectors looking for every kind of trouble. See
//! `docs/operations/bot-swarm.md`, "Intensive run".
//!
//! Beside the life loop and the seeded DMs (the ordinary executor), this
//! step runs, on the activity window's clock:
//!
//! - **waves** ([`plan`]): latency, jitter, loss bursts, bandwidth caps,
//!   link flaps, relay outages, mailbox outages, network changes and clock
//!   skew, each followed by a calm period, through the bots' in-process
//!   hooks (`impair`, `fault_switches`, `fault_relays`,
//!   `fault_network_change`, `clock_offset`, `attachment_throttle`);
//! - **samplers**: every device's process stats every `proc_every_s` and
//!   store sizes every `store_every_s`, and the call watch ([`watch`]) over
//!   every bot command;
//! - **a hang watchdog**: a command outstanding past its bound is recorded
//!   with the device's state read at that moment;
//! - **restarts** ([`integrity`]): a sample of devices quit or killed and
//!   restarted mid-run, each checked to reopen with what it showed;
//! - **coverage rotation**: the configured coverage ranks, one at a time on
//!   their own fresh fixtures, again and again until the window ends;
//! - **the governance checkpoint Space** ([`governance`]).
//!
//! After convergence it compares digests across devices and restarts a
//! final sample; after shutdown it checks every local store with redb. The
//! report's "Intensive" section ([`report`]) gives a verdict per detector.

pub mod analysis;
pub mod governance;
pub mod integrity;
pub mod plan;
mod report;
pub mod watch;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};

use self::{
    analysis::{ProcSample, StoreSample, finding},
    governance::GovRecord,
    integrity::RestartRecord,
    plan::{IntensivePlan, WavePlan},
    watch::CallWatch,
};
use super::{
    exec::Exec,
    ledger::{self, EventLog, Ledger, SharedLedger},
    life::Life,
    procs::Fleet,
    verify::Finding,
};
use crate::{config::Config, now_ms, prng::Rng};

pub use report::{analyze, attach};

/// One bot command with its own answer bound, outside the action ledger.
pub(super) async fn call(
    fleet: &Fleet,
    device: &str,
    cmd: &str,
    args: Value,
    timeout_s: u64,
) -> Result<Value, String> {
    let slot = fleet
        .slot(device)
        .ok_or_else(|| format!("no device {device}"))?;
    fleet
        .call(&slot, cmd, args, Duration::from_secs(timeout_s))
        .await
        .map(|answer| answer.result)
        .map_err(|error| match error.detail() {
            Some(detail) => format!("{} {detail}", error.code()),
            None => error.code(),
        })
}

pub(super) async fn sleep(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// One wave as it ran.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveRecord {
    pub plan: WavePlan,
    pub started_at: u64,
    pub ended_at: u64,
    pub devices: Vec<String>,
    /// Per device: the commands that failed applying or lifting it.
    pub errors: BTreeMap<String, Vec<String>>,
    pub flaps: u32,
    /// Per device: the impairment and fault counters read as it ended.
    pub counters: BTreeMap<String, Value>,
    pub exercised: bool,
    pub note: Option<String>,
    /// A relay outage: when the run's own relay went away.
    pub relay_cut_at: Option<u64>,
}

/// A command outstanding past its bound.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StuckRecord {
    pub device: String,
    pub cmd: String,
    pub started: u64,
    pub noticed: u64,
    pub state: Value,
}

/// One coverage rank's round.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageRound {
    pub round: u32,
    pub rank: u8,
    pub started: u64,
    pub finished: u64,
    pub pass: bool,
    pub detail: Option<String>,
    pub evidence: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Records {
    pub activity_start: u64,
    pub activity_end: u64,
    pub waves: Vec<WaveRecord>,
    #[serde(skip)]
    pub procs: Vec<ProcSample>,
    #[serde(skip)]
    pub stores: Vec<StoreSample>,
    pub stuck: Vec<StuckRecord>,
    pub restarts: Vec<RestartRecord>,
    pub coverage: Vec<CoverageRound>,
    pub governance: Option<GovRecord>,
    pub findings: Vec<Finding>,
    pub notes: Vec<String>,
}

pub struct Intensive {
    pub config: Config,
    pub plan: IntensivePlan,
    fleet: Arc<Fleet>,
    ledger: SharedLedger,
    log: EventLog,
    run_dir: PathBuf,
    life: Option<Arc<Life>>,
    busy: Option<Arc<super::busy::Busy>>,
    /// The mailbox stores' endpoint ids (hex), for mailbox outages.
    mailbox_endpoints: Vec<String>,
    pub watch: Arc<CallWatch>,
    records: Mutex<Records>,
    endpoints: Mutex<BTreeMap<String, String>>,
    stop: AtomicBool,
    /// The devices a restart or a governance step holds now; waves and
    /// restarts leave them alone.
    held: Mutex<BTreeSet<String>>,
}

/// Commands that legitimately take long; the rest are hung past `hang_s`.
const LONG_COMMANDS: &[&str] = &[
    "wait_ready",
    "approve_pairing",
    "start_device_pairing_from_code",
    "answer_pairing_words",
    "fetch_verify",
    "dump",
    "space_digest",
    "store_stats",
    "speed_fetch",
    "restore_begin",
    "restore_finish",
    "backup_now",
    "backup_export",
    "redeem_join_link",
    "redeem_invite",
    "join_space_by_code",
    "join_space_by_link",
    "send_dm_files",
    "send_space_files",
    "space_fetch_start",
    "dm_fetch_start",
];

impl Intensive {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: Config,
        plan: IntensivePlan,
        fleet: Arc<Fleet>,
        ledger: SharedLedger,
        log: EventLog,
        run_dir: PathBuf,
        life: Option<Arc<Life>>,
        busy: Option<Arc<super::busy::Busy>>,
        mailbox_endpoints: Vec<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            plan,
            fleet,
            ledger,
            log,
            run_dir,
            life,
            busy,
            mailbox_endpoints,
            watch: watch::install(),
            records: Mutex::default(),
            endpoints: Mutex::default(),
            stop: AtomicBool::new(false),
            held: Mutex::default(),
        })
    }

    pub(super) fn records(&self) -> MutexGuard<'_, Records> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn snapshot(&self) -> Records {
        self.records().clone()
    }

    pub(super) fn push_finding(&self, finding: Finding) {
        self.log.write(&json!({
            "at": now_ms(), "event": "intensive_finding", "category": finding.category,
            "hard": finding.hard, "device": finding.device, "detail": finding.detail,
        }));
        println!(
            "[{}] intensive: {} {}{}",
            super::clock(),
            if finding.hard { "HARD" } else { "soft" },
            finding.category,
            finding
                .device
                .as_deref()
                .map(|device| format!(" on {device}"))
                .unwrap_or_default()
        );
        self.records().findings.push(finding);
    }

    fn progress(&self, message: &str) {
        self.log
            .write(&json!({ "at": now_ms(), "event": "intensive", "message": message }));
        println!("[{}] intensive: {message}", super::clock());
    }

    pub(super) fn activity_start(&self) -> u64 {
        self.records().activity_start
    }

    pub(super) fn account_ids(&self) -> Vec<String> {
        ledger::lock(&self.ledger)
            .accounts
            .values()
            .filter_map(|account| account.account_id.clone())
            .collect()
    }

    fn hold(&self, device: &str, on: bool) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if on {
            held.insert(device.to_owned());
        } else {
            held.remove(device);
        }
    }

    fn is_held(&self, device: &str) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(device)
    }

    /// The plan's devices that are online and ready now.
    fn live_devices(&self, exec: &Exec) -> Vec<String> {
        let ledger = ledger::lock(&self.ledger);
        exec.plan
            .devices
            .iter()
            .filter(|device| {
                ledger
                    .devices
                    .get(&device.id)
                    .is_some_and(|record| record.device_id.is_some())
            })
            .filter(|device| {
                self.fleet
                    .slot(&device.id)
                    .is_some_and(|slot| slot.is_online())
            })
            .map(|device| device.id.clone())
            .collect()
    }

    /// A planned process restart would discard the live media counters
    /// that both scenarios still need to verify.
    fn in_voice(&self) -> BTreeSet<String> {
        let mut active: BTreeSet<String> = self
            .life
            .as_ref()
            .map(|life| {
                life.snapshot()
                    .voice
                    .iter()
                    .filter(|session| session.joined && !session.left)
                    .filter_map(|session| session.device.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(busy) = &self.busy {
            active.extend(busy.media_devices());
        }
        active
    }

    /// Everything the step runs during the activity window; returns once
    /// the window and its last tasks ended.
    pub async fn run(self: Arc<Self>, exec: Arc<Exec>) {
        exec.activity_started().await;
        let start = ledger::lock(&self.ledger)
            .activity_start
            .unwrap_or_else(now_ms);
        {
            let mut records = self.records();
            records.activity_start = start;
            records.activity_end = start + exec.plan.activity_ms;
        }
        self.progress(&format!(
            "{} waves ({}), {} coverage ranks in rotation, warm-up {} s",
            self.plan.waves.len(),
            self.plan
                .waves
                .iter()
                .map(|wave| wave.kind.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            self.config.intensive.coverage_ranks.len(),
            self.plan.warmup_ms / 1_000
        ));
        let samplers = [
            tokio::spawn(Arc::clone(&self).sample_procs(Arc::clone(&exec))),
            tokio::spawn(Arc::clone(&self).sample_stores(Arc::clone(&exec))),
            tokio::spawn(Arc::clone(&self).watchdog()),
        ];
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(Arc::clone(&self).waves(Arc::clone(&exec)));
        tasks.spawn(Arc::clone(&self).restarts(Arc::clone(&exec)));
        tasks.spawn(Arc::clone(&self).coverage_rotation(Arc::clone(&exec)));
        {
            let me = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            tasks.spawn(async move {
                exec.at(me.config.intensive.governance_at_s * 1_000).await;
                for account in governance::ACCOUNTS {
                    me.hold(&governance::device(account), true);
                }
                me.governance(&exec).await;
                for account in governance::ACCOUNTS {
                    me.hold(&governance::device(account), false);
                }
                let until = me.activity_start() + exec.plan.activity_ms;
                me.voice_pair(&exec, until).await;
            });
        }
        while tasks.join_next().await.is_some() {}
        exec.at(exec.plan.activity_ms).await;
        self.stop.store(true, Ordering::Release);
        for sampler in samplers {
            let _ = sampler.await;
        }
        self.progress("activity done");
    }

    async fn sample_procs(self: Arc<Self>, exec: Arc<Exec>) {
        let every = self.config.intensive.proc_every_s.max(5) * 1_000;
        while !self.stop.load(Ordering::Acquire) {
            let started = now_ms();
            let devices = self.live_devices(&exec);
            let mut tasks = tokio::task::JoinSet::new();
            for device in devices {
                let fleet = Arc::clone(&self.fleet);
                tasks.spawn(async move {
                    let answer = call(&fleet, &device, "proc_stats", json!({}), 20).await;
                    (device, answer)
                });
            }
            let at = now_ms();
            while let Some(joined) = tasks.join_next().await {
                if let Ok((device, Ok(stats))) = joined {
                    self.records().procs.push(ProcSample {
                        at,
                        device,
                        pid: stats["pid"].as_u64().unwrap_or(0),
                        rss: stats["rssBytes"].as_u64(),
                        private: stats["privateBytes"].as_u64(),
                        handles: stats["handles"].as_u64(),
                        threads: stats["threads"].as_u64(),
                    });
                }
            }
            self.pause_until(started + every).await;
        }
    }

    async fn sample_stores(self: Arc<Self>, exec: Arc<Exec>) {
        let every = self.config.intensive.store_every_s.max(30) * 1_000;
        while !self.stop.load(Ordering::Acquire) {
            let started = now_ms();
            let slots = Arc::new(tokio::sync::Semaphore::new(4));
            let mut tasks = tokio::task::JoinSet::new();
            for device in self.live_devices(&exec) {
                let fleet = Arc::clone(&self.fleet);
                let slots = Arc::clone(&slots);
                tasks.spawn(async move {
                    let _permit = slots.acquire_owned().await;
                    let answer = call(&fleet, &device, "store_stats", json!({}), 120).await;
                    let perf = call(&fleet, &device, "perf_stats", json!({"memory": false}), 60)
                        .await
                        .ok();
                    (device, now_ms(), answer.map(|stats| (stats, perf)))
                });
            }
            while let Some(joined) = tasks.join_next().await {
                if let Ok((device, at, Ok((stats, perf)))) = joined {
                    let mut components: BTreeMap<String, u64> = perf
                        .as_ref()
                        .and_then(|perf| perf["memory"]["components"].as_object())
                        .map(|components| {
                            components
                                .iter()
                                .filter_map(|(name, bytes)| Some((name.clone(), bytes.as_u64()?)))
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(cache) = perf
                        .as_ref()
                        .and_then(|perf| perf["memory"]["redbCache"]["usedBytes"].as_u64())
                    {
                        components.insert("redbCache".to_owned(), cache);
                    }
                    let parts = &stats["parts"];
                    let blobs = parts
                        .as_object()
                        .map(|parts| {
                            parts
                                .iter()
                                .filter(|(name, _)| name.starts_with("blobs"))
                                .filter_map(|(_, bytes)| bytes.as_u64())
                                .sum()
                        })
                        .unwrap_or(0);
                    let (stored, fragmented) = stats["tables"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .fold((0, 0), |(stored, fragmented), table| {
                            (
                                stored + table["stored"].as_u64().unwrap_or(0),
                                fragmented + table["fragmented"].as_u64().unwrap_or(0),
                            )
                        });
                    self.records().stores.push(StoreSample {
                        at,
                        device,
                        total: stats["total"].as_u64().unwrap_or(0),
                        redb: parts["hubRedb"].as_u64().unwrap_or(0),
                        blobs,
                        stored,
                        fragmented,
                        table_ms: stats["tableMs"].as_u64().unwrap_or(0),
                        components,
                    });
                }
            }
            self.pause_until(started + every).await;
        }
    }

    /// Sleeps until `at` (epoch ms) or the stop, whichever comes first.
    async fn pause_until(&self, at: u64) {
        while !self.stop.load(Ordering::Acquire) && now_ms() < at {
            sleep((at - now_ms()).min(2_000)).await;
        }
    }

    async fn watchdog(self: Arc<Self>) {
        let limits = self.config.intensive.thresholds.clone();
        let mut reported = BTreeSet::new();
        while !self.stop.load(Ordering::Acquire) {
            sleep(10_000).await;
            let now = now_ms();
            for call_now in self.watch.in_flight() {
                let bound = if LONG_COMMANDS.contains(&call_now.cmd.as_str()) {
                    limits.hang_long_s
                } else {
                    limits.hang_s
                } * 1_000;
                if now.saturating_sub(call_now.started) < bound || !reported.insert(call_now.token)
                {
                    continue;
                }
                let me = Arc::clone(&self);
                tokio::spawn(async move {
                    let state = json!({
                        "info": call(&me.fleet, &call_now.device, "info", json!({}), 20).await.ok(),
                        "perf": call(&me.fleet, &call_now.device, "perf_stats", json!({"memory": false}), 30)
                            .await
                            .ok(),
                        "impair": call(&me.fleet, &call_now.device, "impair_counters", json!({}), 20).await.ok(),
                    });
                    let start = me.activity_start();
                    let file = format!(
                        "intensive/stuck/{}-{}-{}.json",
                        call_now.device, call_now.cmd, call_now.token
                    );
                    let path = me.run_dir.join(&file);
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(
                        &path,
                        serde_json::to_vec_pretty(&state).unwrap_or_default(),
                    );
                    me.push_finding(finding(
                        "intensive_command_hung",
                        true,
                        Some(&call_now.device),
                        Some(&call_now.cmd),
                        format!(
                            "`{}` sent at {} was still unanswered {} s later; the device's state \
                             then is in {file}; look at the bot log around {}",
                            call_now.cmd,
                            analysis::at(start, call_now.started),
                            now.saturating_sub(call_now.started) / 1_000,
                            analysis::at(start, call_now.started)
                        ),
                    ));
                    me.records().stuck.push(StuckRecord {
                        device: call_now.device.clone(),
                        cmd: call_now.cmd.clone(),
                        started: call_now.started,
                        noticed: now,
                        state,
                    });
                });
            }
        }
    }

    async fn endpoint_of(&self, device: &str) -> Option<String> {
        if let Some(known) = self
            .endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(device)
        {
            return Some(known.clone());
        }
        let answer = call(&self.fleet, device, "fault_endpoint_id", json!({}), 20)
            .await
            .ok()?;
        let endpoint = answer["endpointId"].as_str()?.to_owned();
        self.endpoints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(device.to_owned(), endpoint.clone());
        Some(endpoint)
    }

    async fn waves(self: Arc<Self>, exec: Arc<Exec>) {
        // Learn every endpoint id before the first flap needs them.
        for device in self.live_devices(&exec) {
            let _ = self.endpoint_of(&device).await;
        }
        for wave in self.plan.waves.clone() {
            exec.at(wave.start_ms).await;
            let record = Arc::clone(&self).wave(&exec, &wave).await;
            self.progress(&format!(
                "wave {} {} on {} devices ended{}",
                wave.id,
                wave.kind,
                record.devices.len(),
                if record.exercised {
                    String::new()
                } else {
                    format!(
                        " NOT EXERCISED ({})",
                        record.note.clone().unwrap_or_default()
                    )
                }
            ));
            if !record.exercised {
                self.push_finding(finding(
                    "intensive_wave_not_exercised",
                    false,
                    None,
                    Some(&wave.id),
                    format!(
                        "wave {} ({}) did not take hold: {}; look at intensive-ledger.json waves",
                        wave.id,
                        wave.kind,
                        record.note.clone().unwrap_or_default()
                    ),
                ));
            }
            self.records().waves.push(record);
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn wave(self: Arc<Self>, exec: &Arc<Exec>, wave: &WavePlan) -> WaveRecord {
        let mut record = WaveRecord {
            plan: wave.clone(),
            started_at: now_ms(),
            ..WaveRecord::default()
        };
        let mut live: Vec<String> = self
            .live_devices(exec)
            .into_iter()
            .filter(|device| !self.is_held(device))
            .collect();
        let mut rng = Rng::stream(self.plan.seed, &wave.id);
        rng.shuffle(&mut live);
        let everyone = wave.kind == "mailbox_outage";
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let take = if everyone {
            live.len()
        } else {
            ((live.len() as f64 * wave.share).ceil() as usize).clamp(1, live.len().max(1))
        };
        live.truncate(take);
        record.devices.clone_from(&live);
        let end = self.activity_start() + wave.end_ms;
        let mailbox: Vec<String> = self.mailbox_endpoints.clone();
        if everyone && mailbox.is_empty() {
            record.note = Some("no mailbox endpoint is known for this mailbox catalog".to_owned());
            record.ended_at = now_ms();
            return record;
        }
        // A relay outage takes away a relay of the run's own that the devices were switched
        // to (a dead relay URL is refused up front by the relay settings' reachability
        // check): a plain-HTTP relay behind a proxy the wave cuts a third of the way in.
        let mut outage_relay = None;
        let mut relay_url = None;
        if wave.kind == "relay_outage" {
            if live
                .iter()
                .any(|device| self.fleet.slot(device).is_some_and(|slot| slot.is_remote()))
            {
                live.retain(|device| {
                    self.fleet
                        .slot(device)
                        .is_some_and(|slot| !slot.is_remote())
                });
                record.devices.clone_from(&live);
                record.note = Some(
                    "remote devices skipped: the run's own relay is on this machine's loopback"
                        .to_owned(),
                );
            }
            match self.outage_relay().await {
                Ok((server, proxy, url)) => {
                    outage_relay = Some((server, proxy));
                    relay_url = Some(url);
                }
                Err(error) => {
                    record.note = Some(format!("the run's own relay did not start: {error}"));
                    record.ended_at = now_ms();
                    return record;
                }
            }
        }
        let mut tasks = tokio::task::JoinSet::new();
        for device in live {
            let relay_url = relay_url.clone();
            let me = Arc::clone(&self);
            let wave = wave.clone();
            let mailbox = mailbox.clone();
            tasks.spawn(async move {
                let mut errors = Vec::new();
                let mut flaps = 0_u32;
                let mut note = |result: Result<Value, String>, what: &str| {
                    if let Err(error) = result {
                        errors.push(format!("{what}: {error}"));
                    }
                };
                let fleet = Arc::clone(&me.fleet);
                if wave.impairs() {
                    note(
                        call(
                            &fleet,
                            &device,
                            "impair",
                            json!({"delayMs": wave.delay_ms, "jitterMs": wave.jitter_ms,
                                   "lossPct": wave.loss_pct, "lossBurst": wave.loss_burst,
                                   "rateKbps": wave.rate_kbps}),
                            30,
                        )
                        .await,
                        "impair",
                    );
                    if wave.rate_kbps > 0 {
                        // One 16 KiB step per the cap's time for it.
                        let delay = 16 * 1024 * 8 / wave.rate_kbps.max(1);
                        note(
                            call(
                                &fleet,
                                &device,
                                "attachment_throttle",
                                json!({"stepBytes": 16 * 1024, "delayMs": delay}),
                                30,
                            )
                            .await,
                            "attachment_throttle",
                        );
                    }
                }
                match wave.kind.as_str() {
                    "relay_outage" => note(
                        call(
                            &fleet,
                            &device,
                            "fault_relays",
                            json!({"choice": "custom", "urls": [relay_url.unwrap_or_default()]}),
                            60,
                        )
                        .await,
                        "relay switch",
                    ),
                    "network_change" => note(
                        call(&fleet, &device, "fault_network_change", json!({}), 60).await,
                        "network change",
                    ),
                    "clock_skew" => note(
                        call(
                            &fleet,
                            &device,
                            "clock_offset",
                            json!({"offsetMs": wave.skew_ms}),
                            30,
                        )
                        .await,
                        "clock",
                    ),
                    "mailbox_outage" => note(
                        call(
                            &fleet,
                            &device,
                            "fault_switches",
                            json!({"deny": mailbox}),
                            30,
                        )
                        .await,
                        "mailbox deny",
                    ),
                    _ => {}
                }
                if wave.flaps() {
                    let mut rng = Rng::stream(me.plan.seed, &format!("{}-{device}", wave.id));
                    while now_ms() < end {
                        let gap = rng.range(wave.flap_gap_ms.0, wave.flap_gap_ms.1);
                        sleep(gap.min(end.saturating_sub(now_ms()))).await;
                        if now_ms() >= end {
                            break;
                        }
                        let mut deny: Vec<String> = me
                            .endpoints
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .iter()
                            .filter(|(other, _)| **other != device)
                            .map(|(_, endpoint)| endpoint.clone())
                            .collect();
                        deny.extend(mailbox.iter().cloned());
                        note(
                            call(&fleet, &device, "fault_switches", json!({"deny": deny}), 30)
                                .await,
                            "flap down",
                        );
                        flaps += 1;
                        let down = rng.range(wave.flap_down_ms.0, wave.flap_down_ms.1);
                        sleep(down).await;
                        note(
                            call(&fleet, &device, "fault_switches", json!({}), 30).await,
                            "flap up",
                        );
                    }
                }
                while now_ms() < end {
                    sleep((end - now_ms()).min(2_000)).await;
                }
                // Lift it.
                let counters = json!({
                    "impair": call(&fleet, &device, "impair_counters", json!({}), 30).await.ok(),
                    "faults": call(&fleet, &device, "fault_counters", json!({}), 30).await.ok(),
                });
                if wave.impairs() {
                    note(
                        call(&fleet, &device, "impair", json!({}), 30).await,
                        "impair off",
                    );
                    if wave.rate_kbps > 0 {
                        note(
                            call(
                                &fleet,
                                &device,
                                "attachment_throttle",
                                json!({"stepBytes": 0, "delayMs": 0}),
                                30,
                            )
                            .await,
                            "throttle off",
                        );
                    }
                }
                match wave.kind.as_str() {
                    "relay_outage" => note(
                        call(
                            &fleet,
                            &device,
                            "fault_relays",
                            json!({"choice": "default"}),
                            60,
                        )
                        .await,
                        "relay up",
                    ),
                    "clock_skew" => note(
                        call(&fleet, &device, "clock_offset", json!({"offsetMs": 0}), 30).await,
                        "clock back",
                    ),
                    "mailbox_outage" => note(
                        call(&fleet, &device, "fault_switches", json!({}), 30).await,
                        "mailbox back",
                    ),
                    _ => {}
                }
                if wave.flaps() {
                    note(
                        call(&fleet, &device, "fault_switches", json!({}), 30).await,
                        "flaps off",
                    );
                }
                (device, errors, flaps, counters)
            });
        }
        if let Some((server, proxy)) = outage_relay {
            let cut_at = record.started_at + (end.saturating_sub(record.started_at)) / 3;
            while now_ms() < cut_at {
                sleep((cut_at - now_ms()).min(2_000)).await;
            }
            proxy.cut();
            record.relay_cut_at = Some(now_ms());
            while let Some(joined) = tasks.join_next().await {
                if let Ok((device, errors, flaps, counters)) = joined {
                    record.flaps += flaps;
                    if !errors.is_empty() {
                        record.errors.insert(device.clone(), errors);
                    }
                    record.counters.insert(device, counters);
                }
            }
            drop(server);
        }
        while let Some(joined) = tasks.join_next().await {
            if let Ok((device, errors, flaps, counters)) = joined {
                record.flaps += flaps;
                if !errors.is_empty() {
                    record.errors.insert(device.clone(), errors);
                }
                record.counters.insert(device, counters);
            }
        }
        record.ended_at = now_ms();
        let (exercised, note) = exercised(wave, &record);
        record.exercised = exercised;
        if record.note.is_none() {
            record.note = note;
        }
        record
    }

    /// A relay of the run's own behind a cuttable proxy, and the proxy's URL.
    async fn outage_relay(
        &self,
    ) -> Result<
        (
            iroh_relay::server::Server,
            super::infra_off::Cuttable,
            String,
        ),
        String,
    > {
        let (server, direct) = super::infra_off::start_relay().await?;
        let direct: std::net::SocketAddr = direct
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .parse()
            .map_err(|error| format!("relay address: {error}"))?;
        let proxy = super::infra_off::Cuttable::start(direct).await?;
        let url = format!("http://{}/", proxy.address);
        Ok((server, proxy, url))
    }

    async fn restarts(self: Arc<Self>, exec: Arc<Exec>) {
        let every = self.config.intensive.restart_every_s.max(60) * 1_000;
        let mut at = self.plan.warmup_ms + every / 2;
        let mut round = 0_u64;
        while at + 120_000 < exec.plan.activity_ms {
            exec.at(at).await;
            let busy = self.in_voice();
            let mut candidates: Vec<String> = self
                .live_devices(&exec)
                .into_iter()
                // The governance accounts carry the voice pair's calls.
                .filter(|device| {
                    !busy.contains(device) && !self.is_held(device) && !device.starts_with("gv")
                })
                .collect();
            let mut rng = Rng::stream(self.plan.seed, &format!("restart-{round}"));
            rng.shuffle(&mut candidates);
            for (index, device) in candidates
                .into_iter()
                .take(self.config.intensive.restart_count as usize)
                .enumerate()
            {
                self.hold(&device, true);
                let kill = (round + index as u64) % 2 == 1;
                Arc::clone(&self)
                    .restart_check(&exec, &device, kill, "mid-run")
                    .await;
                self.hold(&device, false);
            }
            round += 1;
            at += every;
        }
    }

    async fn coverage_rotation(self: Arc<Self>, exec: Arc<Exec>) {
        let ranks = self.config.intensive.coverage_ranks.clone();
        if ranks.is_empty() {
            return;
        }
        // The first round waits for the warm-up, so the samplers have a baseline.
        exec.at(self.plan.warmup_ms).await;
        let end = self.activity_start() + exec.plan.activity_ms;
        // The fixtures' launch templates, the main fleet's with the restore fixture's
        // recovery words written (ranks 9, 20, 38, 93 read them). Every fixture bot is
        // sealed by a password (the rotation creates accounts for two hours, and the OS
        // keyring starts refusing, `platform_vault_unavailable`, under that churn), except
        // the restore ranks', whose restores from the words seal with the OS keystore. The
        // main fleet keeps the OS keystore.
        let Some(first) = exec.plan.devices.first() else {
            return;
        };
        let template = |password: bool| {
            let (events, _) = tokio::sync::mpsc::unbounded_channel();
            let mut env = vec![("HUB_SWARM_RESTORE_FIXTURE".to_owned(), "1".to_owned())];
            if password {
                env.push((
                    "HUB_SWARM_DATA_KEY_PASSWORD".to_owned(),
                    format!("swarm-intensive-coverage-{}", self.plan.seed),
                ));
            }
            exec.fleet.isolated(
                vec![(first.id.clone(), self.run_dir.join("bots").join(&first.id))],
                events,
                &env,
            )
        };
        let (sealed, keystore) = match (template(true), template(false)) {
            (Ok(sealed), Ok(keystore)) => (sealed, keystore),
            (Err(error), _) | (_, Err(error)) => {
                self.push_finding(finding(
                    "coverage_harness",
                    true,
                    None,
                    None,
                    format!("the coverage rotation's fleet template: {error}"),
                ));
                return;
            }
        };
        let mut round = 0_u32;
        for rank in ranks.iter().copied().cycle() {
            if end.saturating_sub(now_ms()) < self.config.intensive.coverage_min_left_s * 1_000 {
                break;
            }
            round += 1;
            let started = now_ms();
            self.progress(&format!("coverage round {round}: rank {rank}"));
            let mut config = self.config.clone();
            config.coverage = vec![rank];
            let base = Exec::new(
                config,
                exec.plan.clone(),
                Arc::clone(if matches!(rank, 9 | 20 | 38 | 93) {
                    &keystore
                } else {
                    &sealed
                }),
                Arc::new(Mutex::new(Ledger::default())),
                exec.log.clone(),
            );
            let findings = super::coverage::run(&base, None).await;
            let pass = findings.iter().all(|finding| !finding.hard);
            let evidence = self.park_fixture(&exec, rank, round, pass);
            let detail = findings.first().map(|finding| finding.detail.clone());
            for mut found in findings {
                found.detail = format!(
                    "round {round} (rank {rank}) at {}: {}; evidence in {evidence}",
                    analysis::at(self.activity_start(), started),
                    found.detail
                );
                self.push_finding(found);
            }
            self.records().coverage.push(CoverageRound {
                round,
                rank,
                started,
                finished: now_ms(),
                pass,
                detail,
                evidence,
            });
            if round as usize >= ranks.len() * 50 {
                break;
            }
        }
    }

    /// Moves a coverage round's fixture bots and evidence out of the way, so
    /// the next round of the rank starts on fresh devices; a passed round
    /// keeps its logs only.
    fn park_fixture(&self, exec: &Exec, rank: u8, round: u32, pass: bool) -> String {
        let relative = format!("intensive/coverage/r{round:03}-rank{rank}");
        let target = self.run_dir.join(&relative);
        let _ = std::fs::create_dir_all(&target);
        for device in super::coverage::fixture_devices(&exec.plan, rank) {
            let from = self.run_dir.join("bots").join(&device);
            let to = target.join(&device);
            if std::fs::rename(&from, &to).is_ok() && pass {
                let _ = std::fs::remove_dir_all(to.join("data"));
            }
        }
        for name in [
            format!("coverage-{rank}-ledger.json"),
            format!("coverage-{rank}-paths.json"),
        ] {
            let _ = std::fs::rename(self.run_dir.join(&name), target.join(&name));
        }
        // What a probe keeps beside the bots (91 and 92 hold their headless bots
        // in `cov<rank>-bots`): the next round of the rank starts without it.
        let prefix = format!("cov{rank:02}-");
        for folder in [self.run_dir.join("bots"), self.run_dir.clone()] {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) && entry.path().is_dir() {
                    let _ = std::fs::rename(entry.path(), target.join(&name));
                }
            }
        }
        // The restore fixture's recovery words are a secret; evidence keeps none.
        if let Ok(entries) = std::fs::read_dir(&target) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path().join("work").join("recovery-words"));
            }
        }
        relative
    }

    /// The end checks, after convergence: cross-device digests and the
    /// governance Space's end state.
    pub async fn end_check(self: &Arc<Self>, exec: &Arc<Exec>) {
        self.progress("end checks: digests and governance");
        let mut findings = self.space_digests(exec).await;
        findings.extend(self.governance_end(exec).await);
        let mut dumps = self.load_dumps();
        // A device the life loop removed from its account is no longer its sibling.
        let removed = ledger::lock(&self.ledger).life_removed_devices.clone();
        dumps.retain(|device, _| !removed.contains(device));
        findings.extend(integrity::compare_dms(&dumps));
        for finding in findings {
            self.push_finding(finding);
        }
    }

    /// After the file checks: every live device quit and reopened on its own
    /// store (four at a time), each held to what it showed before.
    pub async fn final_restarts(self: &Arc<Self>, exec: &Arc<Exec>) {
        let devices = self.live_devices(exec);
        self.progress(&format!("final restarts of {} devices", devices.len()));
        for batch in devices.chunks(4) {
            let mut tasks = tokio::task::JoinSet::new();
            for device in batch {
                let me = Arc::clone(self);
                let exec = Arc::clone(exec);
                let device = device.clone();
                tasks.spawn(async move { me.restart_check(&exec, &device, false, "final").await });
            }
            while tasks.join_next().await.is_some() {}
        }
    }

    fn load_dumps(&self) -> BTreeMap<String, Value> {
        let mut dumps = BTreeMap::new();
        let Ok(entries) = std::fs::read_dir(self.run_dir.join("dumps")) else {
            return dumps;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(device) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if let Ok(bytes) = std::fs::read(&path)
                && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                && value.get("error").is_none()
            {
                dumps.insert(device.to_owned(), value);
            }
        }
        dumps
    }

    #[must_use]
    pub fn run_dir(&self) -> &std::path::Path {
        &self.run_dir
    }

    #[must_use]
    pub fn life(&self) -> Option<&Arc<Life>> {
        self.life.as_ref()
    }
}

/// Whether a wave took hold, from its counters, and why not.
fn exercised(wave: &WavePlan, record: &WaveRecord) -> (bool, Option<String>) {
    if record.devices.is_empty() {
        return (false, Some("no device was online".to_owned()));
    }
    let sum = |section: &str, key: &str| -> u64 {
        record
            .counters
            .values()
            .filter_map(|counters| counters[section]["counters"][key].as_u64())
            .sum()
    };
    let failed_everywhere = record.errors.len() == record.devices.len();
    if failed_everywhere {
        return (
            false,
            Some("every device refused the wave's commands".to_owned()),
        );
    }
    if wave.kind == "relay_outage" && record.relay_cut_at.is_none() {
        return (false, Some("the run's own relay was never cut".to_owned()));
    }
    if wave.impairs() {
        let touched = sum("impair", "reliableDelayed")
            + sum("impair", "datagramsSeen")
            + sum("impair", "reliablePenalties");
        if touched == 0 {
            return (
                false,
                Some("no send passed the impairment on any device".to_owned()),
            );
        }
    }
    if wave.flaps() || wave.kind == "mailbox_outage" {
        let refused = record
            .counters
            .values()
            .filter_map(|counters| {
                Some(
                    counters["faults"]["counters"]["refusedDials"].as_u64()?
                        + counters["faults"]["counters"]["refusedAccepts"].as_u64()?,
                )
            })
            .sum::<u64>();
        if refused == 0 {
            return (
                false,
                Some("no dial or connection was refused while links were down".to_owned()),
            );
        }
    }
    (true, None)
}
