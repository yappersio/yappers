//! The bloat scenario (`--bloat`, `--bloat-quick`): one Space grows for an
//! hour under realistic heavy use while its owner bans a member every minute
//! and a fresh account joins in its place; the report shows what every
//! device holds, how it grew, and how fast the members kept up.
//!
//! - [`plan`]: the people, the friends, the Space and the hour's timeline,
//!   from the seed alone (`bloat-plan.json`).
//! - This module runs it on the executor's setup (accounts, pairing,
//!   friends, the Space and its first members) and its actions (every send,
//!   edit, delete, reaction, ban and join is an executor action, recorded in
//!   the ledger), its churn (a quit or a hard kill, then a restart), and the
//!   fault switches (a flaky link refuses every peer for a few seconds). It
//!   samples the stores (`store_stats`), the sentinels before every ban, the
//!   run's own mailbox queue and the disk; the disk guard stops attachments,
//!   then traffic, when the budget or the volume runs short. After the
//!   window every live device must show the owner's Space (`space_digest`).
//!   It reads every live device's own measurements (`perf_stats`) at the
//!   window's start and after its drain, around the send burst, at the
//!   start and end of the idle window that follows the drain, every few
//!   seconds after a device returns or a replacement joins, and each
//!   replacement's once it caught up; each process's first reading also
//!   brings what its start cost.
//! - [`analysis`]: the report's "Bloat" section from these records and the
//!   devices' first-seen events; [`perf`] its CPU, write churn, catch-up
//!   and memory parts, [`angles`] its CPU from every angle.

pub mod analysis;
pub mod angles;
pub mod perf;
pub mod plan;
pub mod sample;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use self::{
    perf::{CatchUpRow, PerfSample, SpikeRecord, StartupRecord},
    plan::{
        BloatBan, BloatDm, BloatDownload, BloatFlaky, BloatFollowup, BloatMessage, BloatOffline,
        BloatPlan,
    },
    sample::{Csv, StoreSample},
};
use super::{
    exec::{Act, Exec, Retry},
    ledger::{self, ChurnRecord, EventLog, SharedLedger},
    procs::{Fleet, sample_process},
    resources::dir_size,
};
use crate::{config::Config, now_ms, prng::fnv1a};

/// Store samples taken at once.
const SAMPLE_PARALLEL: usize = 6;
/// How often the disk guard and the mailbox sampler look.
const GUARD_EVERY: Duration = Duration::from_secs(60);
const MAILBOX_EVERY: Duration = Duration::from_secs(30);
/// How long the sentinels are watched for a ban to show.
const BAN_SHOW_S: u64 = 180;
/// How often a replacement is polled while it catches up (its data
/// directory measured, its Space digested): every [`CATCH_UP_FAST`] for the
/// first [`CATCH_UP_FAST_FOR`] after its join, when most catch up, so the
/// time it took reads to the second; then every [`CATCH_UP_SAMPLE`].
const CATCH_UP_FAST: Duration = Duration::from_secs(1);
const CATCH_UP_FAST_FOR: Duration = Duration::from_secs(30);
const CATCH_UP_SAMPLE: Duration = Duration::from_secs(15);
/// How long the window's last actions may run on after it, at least (a
/// ban's record waits for its replacement's catch-up too).
const DRAIN: Duration = Duration::from_secs(300);
/// How long a returning device or a replacement is read after its return,
/// and how often.
const SPIKE_WATCH: Duration = Duration::from_secs(150);
const SPIKE_EVERY: Duration = Duration::from_secs(5);
/// How long after the send burst's start its receivers are read again.
const BURST_TAIL: Duration = Duration::from_secs(20);
/// How long a download waits for its message to show on the downloading
/// device before it fetches (`message_not_arrived` past that).
const MESSAGE_WAIT: Duration = Duration::from_secs(120);

/// When a replacement's next catch-up poll starts, after the one that
/// started at `polled`, `since_join` after its join, and ended at `ended`:
/// one interval after that one started, or one after it ended when it took
/// longer, so polls never run back to back.
fn next_catch_up_poll(polled: Instant, since_join: Duration, ended: Instant) -> Instant {
    let every = if since_join < CATCH_UP_FAST_FOR {
        CATCH_UP_FAST
    } else {
        CATCH_UP_SAMPLE
    };
    if ended < polled + every {
        polled + every
    } else {
        ended + every
    }
}

/// When the bots' own measurements are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PerfPoint {
    WindowStart,
    WindowEnd,
    BurstStart,
    BurstEnd,
    IdleStart,
    IdleEnd,
}

/// What one planned action did.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRecord {
    pub key: String,
    pub nonce: String,
    pub kind: String,
    pub channel: Option<usize>,
    pub author: String,
    pub device: Option<String>,
    pub planned_at: u64,
    pub started_at: Option<u64>,
    pub sent_at: Option<u64>,
    pub ok: bool,
    pub error: Option<String>,
    pub skipped: Option<String>,
    pub replied: bool,
    pub files: Vec<SentFile>,
}

/// A sent file as the send carried it (a JPEG without its metadata).
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// The generated file's own SHA-256 when the send changed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowupRecord {
    pub kind: String,
    pub message: String,
    pub by: String,
    pub device: String,
    pub at: u64,
    pub done_at: Option<u64>,
    pub ok: bool,
    pub error: Option<String>,
    pub skipped: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRecord {
    pub message: String,
    pub file: String,
    /// The sent file's size (the plan's when it was not sent).
    pub size: u64,
    pub device: String,
    pub at: u64,
    /// How long the fetch took, to its outcome or error, and how much of it
    /// waited for the message to show (`MESSAGE_WAIT`).
    pub ms: Option<u64>,
    pub waited_ms: Option<u64>,
    pub ok: bool,
    pub sha_matches: Option<bool>,
    pub error: Option<String>,
    pub skipped: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineRecord {
    pub class: String,
    pub churn: ChurnRecord,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlakyRecord {
    pub device: String,
    pub rebind: bool,
    pub down_at: Option<u64>,
    pub healed_at: Option<u64>,
    pub denied: usize,
    pub error: Option<String>,
    pub skipped: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BanRecord {
    pub index: u32,
    pub target: String,
    pub target_devices: Vec<String>,
    pub replacement: String,
    pub via: String,
    pub planned_at: u64,
    pub started_at: Option<u64>,
    pub done_at: Option<u64>,
    pub ok: bool,
    pub error: Option<String>,
    /// When each sentinel member listed the target gone (ms after the ban
    /// was done), None when it did not within three minutes.
    pub shown_on: BTreeMap<String, Option<u64>>,
    /// The banned devices' stores before they quit for good.
    pub left: Vec<StoreSample>,
    /// What a banned device still showed of the Space.
    pub left_digest: BTreeMap<String, Value>,
    pub quit_at: Option<u64>,
    pub join: JoinRecord,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRecord {
    pub started_at: Option<u64>,
    pub ready_at: Option<u64>,
    pub account_at: Option<u64>,
    pub joined_at: Option<u64>,
    pub error: Option<String>,
    /// `(at, data directory bytes)` while it catches up.
    pub dir_bytes: Vec<(u64, u64)>,
    /// The owner's message count per channel at the join, and when the
    /// replacement first showed at least as many in every channel.
    pub reference_counts: BTreeMap<String, u64>,
    pub caught_up_at: Option<u64>,
    /// `(at, messages it showed over all channels)` while it catches up.
    pub shown_messages: Vec<(u64, u64)>,
    /// The history its process received, read once it caught up (or its
    /// deadline passed).
    pub received: Option<CatchUpRow>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxSample {
    pub at_s: u64,
    pub resident_items: u64,
    pub retained_identities: u64,
    pub terminal_bytes: u64,
    pub record_bytes: u64,
    pub control_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskSample {
    pub at_s: u64,
    pub run_dir_bytes: u64,
    pub free_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DigestRound {
    pub at_s: u64,
    pub devices: usize,
    pub equal: usize,
    pub failed: usize,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Records {
    pub window_started_at: Option<u64>,
    pub window_ended_at: Option<u64>,
    pub sends: BTreeMap<String, SendRecord>,
    pub dms: BTreeMap<String, SendRecord>,
    pub followups: Vec<FollowupRecord>,
    pub downloads: Vec<DownloadRecord>,
    pub offline: Vec<OfflineRecord>,
    pub flaky: Vec<FlakyRecord>,
    pub bans: Vec<BanRecord>,
    pub late_friendships: usize,
    pub samples: Vec<StoreSample>,
    pub sentinel: Vec<StoreSample>,
    pub finals: BTreeMap<String, StoreSample>,
    /// Data directory bytes of every device at the end, live or not.
    pub final_dirs: BTreeMap<String, u64>,
    pub mailbox: Vec<MailboxSample>,
    pub disk: Vec<DiskSample>,
    pub guard: Vec<String>,
    pub read_markers: u64,
    pub read_marker_errors: u64,
    pub typing: u64,
    pub digest_rounds: Vec<DigestRound>,
    pub digests: BTreeMap<String, Value>,
    /// Account ids a digest showed that the swarm did not create; membership
    /// checks ignore them.
    pub outside_members: BTreeSet<String>,
    pub converged_after_ms: Option<u64>,
    pub reference: Option<String>,
    pub cleanup: Vec<String>,
    /// The blob store's data file sizes per device (files of 16 KiB and
    /// more; smaller ones live in its database), read before the cleanup.
    pub blob_sizes: BTreeMap<String, Vec<u64>>,
    /// Every live device's own measurements at the window's start and
    /// after its drain (`perf_stats`).
    pub perf_start: BTreeMap<String, PerfSample>,
    pub perf_end: BTreeMap<String, PerfSample>,
    /// Around the send burst, and around the idle window.
    pub burst_start: BTreeMap<String, PerfSample>,
    pub burst_end: BTreeMap<String, PerfSample>,
    pub idle_start: BTreeMap<String, PerfSample>,
    pub idle_end: BTreeMap<String, PerfSample>,
    pub burst_started_at: Option<u64>,
    /// What each process's start cost, by `device#pid`.
    pub startups: BTreeMap<String, StartupRecord>,
    /// The readings after each return and each replacement's join.
    pub spikes: Vec<SpikeRecord>,
}

pub struct Bloat {
    pub config: Config,
    pub plan: BloatPlan,
    run_dir: PathBuf,
    fleet: Arc<Fleet>,
    ledger: SharedLedger,
    log: EventLog,
    mailbox: Option<Arc<hub_mailbox::Service>>,
    mailbox_endpoint: Option<String>,
    records: Mutex<Records>,
    t0: OnceLock<Instant>,
    stop_traffic: AtomicBool,
    no_files: AtomicBool,
    window_over: AtomicBool,
    banned: Mutex<BTreeSet<String>>,
    endpoints: Mutex<BTreeMap<String, String>>,
    tables_csv: Csv,
    growth_csv: Csv,
    sends_done: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Bloat {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: Config,
        plan: BloatPlan,
        run_dir: PathBuf,
        fleet: Arc<Fleet>,
        ledger: SharedLedger,
        log: EventLog,
        mailbox: Option<Arc<hub_mailbox::Service>>,
        mailbox_endpoint: Option<String>,
    ) -> Arc<Self> {
        let tables_csv = Csv::create(&run_dir.join("tables.csv"), sample::TABLES_HEADER);
        let growth_csv = Csv::create(&run_dir.join("growth.csv"), sample::GROWTH_HEADER);
        Arc::new(Self {
            config,
            plan,
            run_dir,
            fleet,
            ledger,
            log,
            mailbox,
            mailbox_endpoint,
            records: Mutex::new(Records::default()),
            t0: OnceLock::new(),
            stop_traffic: AtomicBool::new(false),
            no_files: AtomicBool::new(false),
            window_over: AtomicBool::new(false),
            banned: Mutex::new(BTreeSet::new()),
            endpoints: Mutex::new(BTreeMap::new()),
            tables_csv,
            growth_csv,
            sends_done: AtomicU64::new(0),
        })
    }

    pub fn records(&self) -> MutexGuard<'_, Records> {
        lock(&self.records)
    }

    fn progress(&self, message: &str) {
        println!("[{}] bloat: {message}", crate::orch::clock());
        self.log
            .write(&json!({ "at": now_ms(), "event": "bloat", "message": message }));
    }

    fn t0(&self) -> Instant {
        *self.t0.get().expect("window started")
    }

    async fn at(&self, offset_ms: u64) {
        tokio::time::sleep_until(self.t0() + Duration::from_millis(offset_ms)).await;
    }

    fn window_s(&self) -> u64 {
        self.t0.get().map_or(0, |t0| t0.elapsed().as_secs())
    }

    fn is_banned(&self, account: &str) -> bool {
        lock(&self.banned).contains(account)
    }

    fn space_id(&self) -> Option<String> {
        ledger::lock(&self.ledger)
            .spaces
            .get(plan::SPACE)
            .and_then(|space| space.space_id.clone())
    }

    fn channel_id(&self, channel: usize) -> Option<String> {
        ledger::lock(&self.ledger)
            .spaces
            .get(plan::SPACE)
            .and_then(|space| space.channels.get(channel).cloned().flatten())
    }

    fn account_id(&self, account: &str) -> Option<String> {
        ledger::lock(&self.ledger).account_id(account)
    }

    /// Whether `account` is a member now: one of the first, or a
    /// replacement that joined, and not banned.
    fn member_now(&self, account: &str) -> bool {
        if self.is_banned(account) {
            return false;
        }
        if account == self.plan.admin {
            return true;
        }
        ledger::lock(&self.ledger)
            .spaces
            .get(plan::SPACE)
            .and_then(|space| space.members.get(account))
            .is_some_and(|member| member.joined_at.is_some())
    }

    /// The devices of accounts that are members now.
    fn live_devices(&self) -> Vec<String> {
        let ledger = ledger::lock(&self.ledger);
        let accounts: Vec<String> = ledger.accounts.keys().cloned().collect();
        drop(ledger);
        let mut devices = Vec::new();
        for account in accounts {
            if !self.member_now(&account) {
                continue;
            }
            let ledger = ledger::lock(&self.ledger);
            devices.extend(
                ledger
                    .devices
                    .iter()
                    .filter(|(_, record)| record.account == account)
                    .map(|(id, _)| id.clone()),
            );
        }
        devices.sort();
        devices
    }

    fn online(&self, device: &str) -> bool {
        self.fleet.slot(device).is_some_and(|slot| slot.is_online())
    }

    // -- The flow ------------------------------------------------------------

    /// The whole scenario after the run started its mailbox and pkarr relay.
    #[allow(clippy::cast_precision_loss)]
    pub async fn flow(self: &Arc<Self>, exec: &Arc<Exec>) {
        let phase = |name: &str| ledger::lock(&self.ledger).begin_phase(name);
        phase("startup");
        self.progress(&format!(
            "{} messages, {} files ({:.1} GB unique, estimate {:.1} GB of {:.0} GB), {} DMs, {} bans, {} offline periods, {} flaky drops",
            self.plan.messages.len(),
            self.plan.estimate.files,
            self.plan.estimate.unique_attachment_bytes as f64 / 1e9,
            self.plan.estimate.total_bytes as f64 / 1e9,
            self.config.bloat.disk_budget_gb,
            self.plan.dms.len(),
            self.plan.bans.len(),
            self.plan.offline.len(),
            self.plan.flaky.len(),
        ));
        exec.start_all().await;
        phase("accounts");
        exec.accounts().await;
        phase("friends");
        exec.friends_setup().await;
        phase("spaces");
        exec.spaces_setup().await;
        exec.share_plan_spaces().await;
        if self.space_id().is_none() {
            self.progress("the Space was not created; stopping");
            return;
        }
        for device in self.live_devices() {
            self.learn_endpoint(&device).await;
        }
        phase("activity");
        let _ = self.t0.set(Instant::now());
        self.records().window_started_at = Some(now_ms());
        self.sample_all("live").await;
        self.perf_all(PerfPoint::WindowStart).await;
        let mut tasks = tokio::task::JoinSet::new();
        let background = self.spawn_background(exec);
        self.dispatch(exec, &mut tasks).await;
        self.window_over.store(true, Ordering::Release);
        self.records().window_ended_at = Some(now_ms());
        self.progress(&format!(
            "window over; {} actions still running",
            tasks.len()
        ));
        let drained = tokio::time::timeout(self.drain(), async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
        if drained.is_err() {
            self.progress(&format!("{} actions cut after the drain", tasks.len()));
            tasks.abort_all();
        }
        for handle in background {
            handle.abort();
        }
        self.perf_all(PerfPoint::WindowEnd).await;
        phase("quiesce");
        self.bring_live_up().await;
        tokio::time::sleep(Duration::from_secs(self.config.convergence.settle_s)).await;
        if self.config.bloat.idle_s > 0 {
            phase("idle");
            self.progress(&format!(
                "idle for {} s, no traffic",
                self.config.bloat.idle_s
            ));
            self.perf_all(PerfPoint::IdleStart).await;
            tokio::time::sleep(Duration::from_secs(self.config.bloat.idle_s)).await;
            self.perf_all(PerfPoint::IdleEnd).await;
        }
        phase("convergence");
        self.converge().await;
        phase("measure");
        self.final_measure().await;
        phase("shutdown");
        self.fleet.stop_all(true).await;
        self.cleanup();
        ledger::lock(&self.ledger).end_phases();
    }

    /// Starts every planned action at its time; answers when the window
    /// ends (or the disk guard stopped the traffic).
    async fn dispatch(self: &Arc<Self>, exec: &Arc<Exec>, tasks: &mut tokio::task::JoinSet<()>) {
        enum Step<'a> {
            Message(&'a BloatMessage),
            Followup(&'a BloatFollowup),
            Download(&'a BloatDownload),
            Dm(&'a BloatDm),
            Offline(&'a BloatOffline),
            Flaky(&'a BloatFlaky),
            Ban(&'a BloatBan),
            Friend(&'a crate::orch::plan::PlanFriendship),
        }
        let plan = &self.plan;
        let mut steps: Vec<(u64, Step<'_>)> = Vec::new();
        steps.extend(
            plan.messages
                .iter()
                .map(|step| (step.at_ms, Step::Message(step))),
        );
        steps.extend(
            plan.followups
                .iter()
                .map(|step| (step.at_ms, Step::Followup(step))),
        );
        steps.extend(
            plan.downloads
                .iter()
                .map(|step| (step.at_ms, Step::Download(step))),
        );
        steps.extend(plan.dms.iter().map(|step| (step.at_ms, Step::Dm(step))));
        steps.extend(
            plan.offline
                .iter()
                .map(|step| (step.at_ms, Step::Offline(step))),
        );
        steps.extend(
            plan.flaky
                .iter()
                .map(|step| (step.at_ms, Step::Flaky(step))),
        );
        steps.extend(plan.bans.iter().map(|step| (step.at_ms, Step::Ban(step))));
        steps.extend(
            plan.late_friendships
                .iter()
                .map(|step| (step.at_ms.unwrap_or(0), Step::Friend(step))),
        );
        let duration = self.config.bloat.duration_s * 1_000;
        // Nothing planned at or past the window's end runs.
        steps.retain(|(at, _)| *at < duration);
        steps.sort_by_key(|(at, _)| *at);
        let mut last_report = 0;
        for (at, step) in steps {
            self.at(at).await;
            if self.stop_traffic.load(Ordering::Acquire) {
                break;
            }
            if at / 300_000 > last_report {
                last_report = at / 300_000;
                self.progress(&format!(
                    "{} min: {} sends done, {} running",
                    at / 60_000,
                    self.sends_done.load(Ordering::Acquire),
                    tasks.len()
                ));
            }
            while tasks.try_join_next().is_some() {}
            let me = Arc::clone(self);
            let exec = Arc::clone(exec);
            match step {
                Step::Message(message) => {
                    let message = message.clone();
                    tasks.spawn(async move { me.send_message(&exec, &message).await });
                }
                Step::Followup(followup) => {
                    let followup = followup.clone();
                    tasks.spawn(async move { me.followup(&exec, &followup).await });
                }
                Step::Download(download) => {
                    let download = download.clone();
                    tasks.spawn(async move { me.download(&download).await });
                }
                Step::Dm(dm) => {
                    let dm = dm.clone();
                    tasks.spawn(async move { me.send_dm(&exec, &dm).await });
                }
                Step::Offline(period) => {
                    let period = period.clone();
                    tasks.spawn(async move { me.offline(&exec, &period).await });
                }
                Step::Flaky(drop) => {
                    let drop = drop.clone();
                    tasks.spawn(async move { me.flaky(&drop).await });
                }
                Step::Ban(ban) => {
                    let ban = ban.clone();
                    tasks.spawn(async move { me.ban(&exec, &ban).await });
                }
                Step::Friend(friendship) => {
                    let friendship = friendship.clone();
                    tasks.spawn(async move {
                        if me.member_now(&friendship.requester) {
                            exec.befriend(&friendship, "befriend").await;
                            me.records().late_friendships += 1;
                        }
                    });
                }
            }
        }
        if !self.stop_traffic.load(Ordering::Acquire) {
            self.at(duration).await;
        }
    }

    /// The samplers, the read markers, the disk guard and the send burst.
    fn spawn_background(self: &Arc<Self>, exec: &Arc<Exec>) -> Vec<tokio::task::JoinHandle<()>> {
        let mut handles = Vec::new();
        if self.config.bloat.burst_messages > 0 {
            let me = Arc::clone(self);
            let exec = Arc::clone(exec);
            handles.push(tokio::spawn(async move { me.burst(&exec).await }));
        }
        let me = Arc::clone(self);
        handles.push(tokio::spawn(async move {
            let every = Duration::from_secs(me.config.bloat.sample_interval_s.max(10));
            loop {
                tokio::time::sleep(every).await;
                me.sample_all("live").await;
            }
        }));
        let me = Arc::clone(self);
        handles.push(tokio::spawn(async move { me.sentinels().await }));
        let me = Arc::clone(self);
        handles.push(tokio::spawn(async move { me.guard().await }));
        if self.mailbox.is_some() {
            let me = Arc::clone(self);
            handles.push(tokio::spawn(async move {
                loop {
                    me.sample_mailbox();
                    tokio::time::sleep(MAILBOX_EVERY).await;
                }
            }));
        }
        if self.config.bloat.read_markers {
            let devices: Vec<String> = ledger::lock(&self.ledger).devices.keys().cloned().collect();
            for device in devices {
                let me = Arc::clone(self);
                handles.push(tokio::spawn(async move { me.read_markers(&device).await }));
            }
        }
        handles
    }

    // -- Actions --------------------------------------------------------------

    fn record_send(&self, record: SendRecord, dm: bool) {
        let mut records = self.records();
        if dm {
            records.dms.insert(record.nonce.clone(), record);
        } else {
            records.sends.insert(record.nonce.clone(), record);
        }
    }

    fn file_args(&self, files: &[plan::BloatFile]) -> Vec<Value> {
        files
            .iter()
            .map(|file| json!({ "name": file.name, "kind": file.kind, "size": file.size, "seed": file.seed }))
            .collect()
    }

    fn sent_files(answer: &Value) -> Vec<SentFile> {
        answer["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|file| SentFile {
                name: file["name"].as_str().unwrap_or_default().to_owned(),
                size: file["size"].as_u64().unwrap_or(0),
                sha256: file["sha256"].as_str().unwrap_or_default().to_owned(),
                source_sha256: file["sourceSha256"].as_str().map(str::to_owned),
            })
            .collect()
    }

    async fn send_message(&self, exec: &Exec, message: &BloatMessage) {
        let mut record = SendRecord {
            key: message.key.clone(),
            nonce: message.nonce.clone(),
            kind: "space".to_owned(),
            channel: Some(message.channel),
            author: message.author.clone(),
            device: Some(message.device.clone()),
            planned_at: message.at_ms,
            ..SendRecord::default()
        };
        let (Some(space), Some(channel)) = (self.space_id(), self.channel_id(message.channel))
        else {
            record.skipped = Some("channel_unknown".to_owned());
            return self.record_send(record, false);
        };
        if self.is_banned(&message.author) || !self.member_now(&message.author) {
            record.skipped = Some("not_member".to_owned());
            return self.record_send(record, false);
        }
        if !self.online(&message.device) {
            record.skipped = Some("device_offline".to_owned());
            return self.record_send(record, false);
        }
        let with_file = message.file.is_some() && !self.no_files.load(Ordering::Acquire);
        if message.file.is_some() && !with_file {
            record.skipped = Some("disk_guard_dropped_file".to_owned());
        }
        if self.config.bloat.typing
            && let Some(slot) = self.fleet.slot(&message.device)
        {
            let _ = self
                .fleet
                .call(
                    &slot,
                    "bloat_typing",
                    json!({ "spaceId": space, "channelId": channel, "typing": true }),
                    Duration::from_secs(10),
                )
                .await;
            self.records().typing += 1;
            let pause = 1_000 + fnv1a(message.key.as_bytes()) % 2_000;
            tokio::time::sleep(Duration::from_millis(pause)).await;
        }
        let mentions: Vec<String> = message
            .mentions
            .iter()
            .filter_map(|account| self.account_id(account))
            .collect();
        let files = if with_file {
            self.file_args(message.file.as_slice())
        } else {
            Vec::new()
        };
        let timeout = if with_file {
            Duration::from_secs(self.config.timeouts.attachment_s)
        } else {
            exec.command_timeout()
        };
        let result = exec
            .act(Act {
                kind: "bloat_send",
                key: &message.key,
                account: &message.author,
                pref: 0,
                device: Some(&message.device),
                cmd: "bloat_send",
                args: json!({
                    "spaceId": space,
                    "channelId": channel,
                    "text": message.text,
                    "replyTo": message.reply_to,
                    "mentions": mentions,
                    "files": files,
                }),
                timeout,
                retry: Retry::Safe,
            })
            .await;
        match result {
            Ok(done) => {
                record.ok = true;
                record.device = Some(done.device);
                record.started_at = Some(done.answer.started_ms);
                record.sent_at = Some(done.answer.finished_ms);
                record.replied = done.answer.result["replied"] == true;
                record.files = Self::sent_files(&done.answer.result);
            }
            Err(failed) => {
                record.error = Some(failed.error.code());
            }
        }
        self.sends_done.fetch_add(1, Ordering::AcqRel);
        self.record_send(record, false);
    }

    async fn followup(&self, exec: &Exec, followup: &BloatFollowup) {
        let mut record = FollowupRecord {
            kind: followup.kind.clone(),
            message: followup.message.clone(),
            by: followup.by.clone(),
            device: followup.device.clone(),
            at: now_ms(),
            ..FollowupRecord::default()
        };
        let sent = self
            .records()
            .sends
            .get(&followup.message)
            .is_some_and(|send| send.ok);
        let ids = (self.space_id(), self.channel_id(followup.channel));
        let skip = if !sent {
            Some("message_not_sent")
        } else if !self.member_now(&followup.by) {
            Some("not_member")
        } else if !self.online(&followup.device) {
            Some("device_offline")
        } else {
            None
        };
        if let Some(skip) = skip {
            record.skipped = Some(skip.to_owned());
            self.records().followups.push(record);
            return;
        }
        let (Some(space), Some(channel)) = ids else {
            return;
        };
        let (cmd, args) = match followup.kind.as_str() {
            "edit" => (
                "edit_space",
                json!({ "spaceId": space, "channelId": channel, "nonce": followup.message, "text": followup.text }),
            ),
            "delete" => (
                "delete_space",
                json!({ "spaceId": space, "channelId": channel, "nonce": followup.message }),
            ),
            kind => (
                "react_space",
                json!({
                    "spaceId": space, "channelId": channel, "nonce": followup.message,
                    "emoji": followup.emoji, "present": kind == "react",
                }),
            ),
        };
        let key = format!("{}/{}", followup.message, followup.kind);
        let result = exec
            .act(Act {
                kind: "bloat_followup",
                key: &key,
                account: &followup.by,
                pref: 0,
                device: Some(&followup.device),
                cmd,
                args,
                timeout: exec.command_timeout(),
                retry: Retry::Safe,
            })
            .await;
        match result {
            Ok(done) => {
                record.ok = true;
                record.done_at = Some(done.answer.finished_ms);
            }
            Err(failed) => record.error = Some(failed.error.code()),
        }
        self.records().followups.push(record);
    }

    async fn download(&self, download: &BloatDownload) {
        let mut record = DownloadRecord {
            message: download.message.clone(),
            file: download.file.clone(),
            size: download.size,
            device: download.device.clone(),
            at: now_ms(),
            ..DownloadRecord::default()
        };
        let (expected, deleted) = {
            let records = self.records();
            let expected = records
                .sends
                .get(&download.message)
                .filter(|send| send.ok)
                .and_then(|send| send.files.iter().find(|file| file.name == download.file))
                .map(|file| (file.sha256.clone(), file.size));
            let deleted = records.followups.iter().any(|followup| {
                followup.kind == "delete" && followup.ok && followup.message == download.message
            });
            (expected, deleted)
        };
        if let Some((_, size)) = &expected {
            record.size = *size;
        }
        let account = BloatPlan::account_of(&download.device).to_owned();
        let skip = if expected.is_none() {
            Some("file_not_sent")
        } else if deleted {
            Some("deleted")
        } else if !self.member_now(&account) {
            Some("not_member")
        } else if !self.online(&download.device) {
            Some("device_offline")
        } else {
            None
        };
        let (Some(space), Some(channel), Some(slot)) = (
            self.space_id(),
            self.channel_id(download.channel),
            self.fleet.slot(&download.device),
        ) else {
            return;
        };
        if let Some(skip) = skip {
            record.skipped = Some(skip.to_owned());
            self.records().downloads.push(record);
            return;
        }
        let timeout = Duration::from_secs(self.config.timeouts.attachment_s);
        let item = json!({
            "key": format!("{}/{}", download.message, download.file),
            "kind": "space",
            "spaceId": space,
            "channelId": channel,
            "nonce": download.message,
            "fileName": download.file,
            "timeoutMs": u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            "messageWaitMs": u64::try_from(MESSAGE_WAIT.as_millis()).unwrap_or(u64::MAX),
        });
        let started = now_ms();
        let answer = self
            .fleet
            .call(
                &slot,
                "fetch_verify",
                json!({ "items": [item] }),
                MESSAGE_WAIT + timeout + Duration::from_secs(30),
            )
            .await;
        record.ms = Some(now_ms().saturating_sub(started));
        match answer {
            Ok(answer) => {
                let result = &answer.result["results"][0];
                record.waited_ms = result["waitedMs"].as_u64();
                if result["ok"] == true {
                    record.ok = true;
                    let expected = expected.map(|(sha256, _)| sha256);
                    record.sha_matches = Some(result["sha256"].as_str() == expected.as_deref());
                } else {
                    record.error = Some(format!(
                        "{} {}",
                        result["error"].as_str().unwrap_or_default(),
                        result["detail"].as_str().unwrap_or_default()
                    ));
                }
            }
            Err(error) => record.error = Some(format!("fetch_verify: {}", error.code())),
        }
        self.records().downloads.push(record);
    }

    async fn send_dm(&self, exec: &Exec, dm: &BloatDm) {
        let mut record = SendRecord {
            key: dm.key.clone(),
            nonce: dm.nonce.clone(),
            kind: "dm".to_owned(),
            author: dm.from.clone(),
            device: Some(dm.device.clone()),
            planned_at: dm.at_ms,
            ..SendRecord::default()
        };
        let Some(peer) = self.account_id(&dm.to) else {
            record.skipped = Some("peer_unknown".to_owned());
            return self.record_send(record, true);
        };
        if !self.member_now(&dm.from) || !self.member_now(&dm.to) {
            record.skipped = Some("not_member".to_owned());
            return self.record_send(record, true);
        }
        if !self.online(&dm.device) {
            record.skipped = Some("device_offline".to_owned());
            return self.record_send(record, true);
        }
        let with_files = !dm.files.is_empty() && !self.no_files.load(Ordering::Acquire);
        let (cmd, args, timeout) = if with_files {
            (
                "send_dm_files",
                json!({ "peer": peer, "text": dm.text, "files": self.file_args(&dm.files) }),
                Duration::from_secs(self.config.timeouts.attachment_s),
            )
        } else {
            (
                "send_dm",
                json!({ "peer": peer, "text": dm.text }),
                exec.command_timeout(),
            )
        };
        let result = exec
            .act(Act {
                kind: "bloat_dm",
                key: &dm.key,
                account: &dm.from,
                pref: 0,
                device: Some(&dm.device),
                cmd,
                args,
                timeout,
                retry: Retry::Safe,
            })
            .await;
        match result {
            Ok(done) => {
                record.ok = true;
                record.started_at = Some(done.answer.started_ms);
                record.sent_at = Some(done.answer.finished_ms);
                record.files = Self::sent_files(&done.answer.result);
            }
            Err(failed) => record.error = Some(failed.error.code()),
        }
        self.record_send(record, true);
    }

    async fn offline(&self, exec: &Exec, period: &BloatOffline) {
        let mut record = OfflineRecord {
            class: period.class.clone(),
            churn: ChurnRecord {
                device: period.device.clone(),
                mode: period.mode.clone(),
                planned_at_ms: period.at_ms,
                ..ChurnRecord::default()
            },
        };
        if self.is_banned(BloatPlan::account_of(&period.device)) {
            record.churn.skipped = Some("banned".to_owned());
            self.records().offline.push(record);
            return;
        }
        if exec.take_down(&mut record.churn).await {
            tokio::time::sleep(Duration::from_millis(period.down_ms)).await;
            if self.is_banned(BloatPlan::account_of(&period.device)) {
                record.churn.skipped = Some("banned_while_down".to_owned());
            } else {
                exec.bring_up(&mut record.churn).await;
            }
        }
        let ready_at = record.churn.ready_at;
        self.records().offline.push(record);
        if let Some(ready_at) = ready_at {
            let spike = self
                .watch_spike(
                    &period.device,
                    format!("return after {}", period.class),
                    ready_at,
                    period.down_ms,
                )
                .await;
            self.records().spikes.push(spike);
        }
    }

    async fn learn_endpoint(&self, device: &str) {
        let Some(slot) = self.fleet.slot(device) else {
            return;
        };
        if let Ok(answer) = self
            .fleet
            .call(
                &slot,
                "fault_endpoint_id",
                json!({}),
                Duration::from_secs(20),
            )
            .await
            && let Some(endpoint) = answer.result["endpointId"].as_str()
        {
            lock(&self.endpoints).insert(device.to_owned(), endpoint.to_owned());
        }
    }

    async fn flaky(&self, drop: &BloatFlaky) {
        let mut record = FlakyRecord {
            device: drop.device.clone(),
            rebind: drop.rebind,
            ..FlakyRecord::default()
        };
        let Some(slot) = self.fleet.slot(&drop.device) else {
            return;
        };
        if self.is_banned(BloatPlan::account_of(&drop.device)) || !slot.is_online() {
            record.skipped = Some("not_online".to_owned());
            self.records().flaky.push(record);
            return;
        }
        let timeout = Duration::from_secs(30);
        let (down, up) = if drop.rebind {
            (
                (
                    "fault_relays",
                    json!({ "choice": "custom", "urls": ["http://127.0.0.1:9/"] }),
                ),
                ("fault_relays", json!({ "choice": "default" })),
            )
        } else {
            let mut deny: Vec<String> = lock(&self.endpoints)
                .iter()
                .filter(|(device, _)| **device != drop.device)
                .map(|(_, endpoint)| endpoint.clone())
                .collect();
            deny.extend(self.mailbox_endpoint.clone());
            record.denied = deny.len();
            (
                ("fault_switches", json!({ "deny": deny })),
                ("fault_switches", json!({})),
            )
        };
        record.down_at = Some(now_ms());
        if let Err(error) = self.fleet.call(&slot, down.0, down.1, timeout).await {
            record.error = Some(error.code());
        }
        tokio::time::sleep(Duration::from_millis(drop.down_ms)).await;
        match self.fleet.call(&slot, up.0, up.1, timeout).await {
            Ok(_) => record.healed_at = Some(now_ms()),
            Err(error) => record.error = Some(error.code()),
        }
        if drop.rebind {
            // A network restart binds a new endpoint.
            self.learn_endpoint(&drop.device).await;
        }
        self.records().flaky.push(record);
    }

    async fn ban(self: &Arc<Self>, exec: &Arc<Exec>, ban: &BloatBan) {
        let target_devices: Vec<String> = ledger::lock(&self.ledger)
            .devices
            .iter()
            .filter(|(_, record)| record.account == ban.target)
            .map(|(id, _)| id.clone())
            .collect();
        let mut record = BanRecord {
            index: ban.index,
            target: ban.target.clone(),
            target_devices: target_devices.clone(),
            replacement: ban.replacement.clone(),
            via: ban.via.clone(),
            planned_at: ban.at_ms,
            ..BanRecord::default()
        };
        let (Some(space), Some(target_id)) = (self.space_id(), self.account_id(&ban.target)) else {
            record.error = Some("target_unknown".to_owned());
            self.records().bans.push(record);
            return;
        };
        record.started_at = Some(now_ms());
        let banned = exec
            .act(Act {
                kind: "bloat_ban",
                key: &format!("ban{}", ban.index),
                account: &self.plan.admin,
                pref: 0,
                device: Some(&self.plan.admin_device),
                cmd: "spam_ban",
                args: json!({ "spaceId": space, "accountId": target_id }),
                timeout: exec.command_timeout(),
                retry: Retry::Always,
            })
            .await;
        match banned {
            Ok(done) => {
                record.ok = true;
                record.done_at = Some(done.answer.finished_ms);
            }
            Err(failed) => record.error = Some(failed.error.code()),
        }
        if record.ok {
            lock(&self.banned).insert(ban.target.clone());
            if let Some(space) = ledger::lock(&self.ledger).spaces.get_mut(plan::SPACE) {
                space
                    .removed
                    .insert(ban.target.clone(), ("ban".to_owned(), now_ms()));
            }
        }
        let done_at = record.done_at.unwrap_or_else(now_ms);
        // The replacement joins at once; the sentinels watch the ban land;
        // the banned devices linger, are measured, and quit.
        let me = Arc::clone(self);
        let exec_join = Arc::clone(exec);
        let replacement = ban.clone();
        let join = tokio::spawn(async move { me.replace(&exec_join, &replacement).await });
        let me = Arc::clone(self);
        let watched = target_id.clone();
        let space_watch = space.clone();
        let shown =
            tokio::spawn(async move { me.watch_ban(&space_watch, &watched, done_at).await });
        tokio::time::sleep(Duration::from_secs(self.config.bloat.ban_linger_s)).await;
        for device in &target_devices {
            let Some(slot) = self.fleet.slot(device) else {
                continue;
            };
            if slot.is_online() {
                if let Ok(answer) = self
                    .fleet
                    .call(&slot, "store_stats", json!({}), Duration::from_secs(120))
                    .await
                {
                    record.left.push(StoreSample::from_answer(
                        &answer.result,
                        now_ms(),
                        self.window_s(),
                        device,
                        "banned",
                        false,
                    ));
                }
                if let Ok(answer) = self
                    .fleet
                    .call(
                        &slot,
                        "space_digest",
                        json!({ "spaceId": space, "maxPages": 1 }),
                        Duration::from_secs(120),
                    )
                    .await
                {
                    record.left_digest.insert(device.clone(), answer.result);
                }
            }
            if record.ok {
                self.fleet.quit(&slot, Duration::from_secs(30)).await;
            }
        }
        if record.ok {
            record.quit_at = Some(now_ms());
        }
        record.shown_on = shown.await.unwrap_or_default();
        record.join = join.await.unwrap_or_default();
        self.records().bans.push(record);
    }

    /// When each sentinel member stops listing `target` (ms after `from`).
    async fn watch_ban(
        &self,
        space: &str,
        target: &str,
        from: u64,
    ) -> BTreeMap<String, Option<u64>> {
        let watchers: Vec<String> = self
            .plan
            .sentinels
            .iter()
            .filter(|device| **device != self.plan.admin_device)
            .cloned()
            .collect();
        let mut shown: BTreeMap<String, Option<u64>> = watchers
            .iter()
            .map(|device| (device.clone(), None))
            .collect();
        let deadline = Instant::now() + Duration::from_secs(BAN_SHOW_S);
        while Instant::now() < deadline && shown.values().any(Option::is_none) {
            for device in &watchers {
                if shown[device].is_some() {
                    continue;
                }
                let Some(slot) = self.fleet.slot(device) else {
                    continue;
                };
                let Ok(answer) = self
                    .fleet
                    .call(
                        &slot,
                        "members",
                        json!({ "spaceId": space }),
                        Duration::from_secs(30),
                    )
                    .await
                else {
                    continue;
                };
                let listed = answer.result["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|member| member["accountId"] == target);
                if !listed {
                    shown.insert(
                        device.clone(),
                        Some(answer.finished_ms.saturating_sub(from)),
                    );
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        shown
    }

    /// Starts the replacement's bot, creates its account, joins it, and
    /// measures its data directory while it catches up.
    async fn replace(&self, exec: &Arc<Exec>, ban: &BloatBan) -> JoinRecord {
        let mut record = JoinRecord {
            started_at: Some(now_ms()),
            ..JoinRecord::default()
        };
        let Some(account) = exec
            .plan
            .accounts
            .iter()
            .find(|account| account.id == ban.replacement)
            .cloned()
        else {
            record.error = Some("replacement_unknown".to_owned());
            return record;
        };
        let device = account.devices[0].clone();
        let Some(slot) = self.fleet.slot(&device) else {
            record.error = Some("replacement_slot_missing".to_owned());
            return record;
        };
        if let Err(error) = self.fleet.start(&slot).await {
            record.error = Some(format!("spawn: {error}"));
            return record;
        }
        if !self
            .fleet
            .wait_online(&slot, Duration::from_secs(self.config.timeouts.startup_s))
            .await
        {
            record.error = Some("not_ready".to_owned());
            return record;
        }
        record.ready_at = Some(now_ms());
        exec.account_setup(&account).await;
        if self.account_id(&account.id).is_none() {
            record.error = Some("account_not_created".to_owned());
            return record;
        }
        record.account_at = Some(now_ms());
        let space = exec.plan.spaces[0].clone();
        let Some(member) = space
            .members
            .iter()
            .find(|member| member.account == account.id)
            .cloned()
        else {
            record.error = Some("member_unplanned".to_owned());
            return record;
        };
        exec.join(&space, &member).await;
        let (joined, error) = {
            let ledger = ledger::lock(&self.ledger);
            let member = ledger
                .spaces
                .get(plan::SPACE)
                .and_then(|space| space.members.get(&account.id));
            (
                member.and_then(|member| member.joined_at),
                member.and_then(|member| member.error.clone()),
            )
        };
        record.joined_at = joined;
        record.error = error;
        if joined.is_none() {
            return record;
        }
        self.learn_endpoint(&device).await;
        // The history to catch up: the owner's counts at the join.
        let space_id = self.space_id().unwrap_or_default();
        let counts = |digest: &Value| -> BTreeMap<String, u64> {
            digest["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|channel| {
                    (
                        channel["channelId"].as_str().unwrap_or_default().to_owned(),
                        channel["messages"].as_u64().unwrap_or(0),
                    )
                })
                .collect()
        };
        let timeout = Duration::from_secs(self.config.timeouts.dump_s);
        if let Some(owner) = self.fleet.slot(&self.plan.admin_device)
            && let Ok(answer) = self
                .fleet
                .call(
                    &owner,
                    "space_digest",
                    json!({ "spaceId": space_id }),
                    timeout,
                )
                .await
        {
            record.reference_counts = counts(&answer.result);
        }
        let joined_at = joined.unwrap_or_else(now_ms);
        let spike = self.watch_spike(&device, "replacement".to_owned(), joined_at, 0);
        let deadline = Instant::now() + Duration::from_secs(self.config.bloat.catch_up_deadline_s);
        let catch_up = async {
            while Instant::now() < deadline {
                let polled = Instant::now();
                let since_join = Duration::from_millis(now_ms().saturating_sub(joined_at));
                record.dir_bytes.push((now_ms(), dir_size(&slot.data_dir)));
                if !record.reference_counts.is_empty()
                    && let Ok(answer) = self
                        .fleet
                        .call(
                            &slot,
                            "space_digest",
                            json!({ "spaceId": space_id }),
                            timeout,
                        )
                        .await
                {
                    let shown = counts(&answer.result);
                    record
                        .shown_messages
                        .push((answer.finished_ms, shown.values().sum()));
                    let caught_up = record.reference_counts.iter().all(|(channel, count)| {
                        shown.get(channel).is_some_and(|shown| shown >= count)
                    });
                    if caught_up {
                        record.caught_up_at = Some(answer.finished_ms);
                        break;
                    }
                }
                tokio::time::sleep_until(next_catch_up_poll(polled, since_join, Instant::now()))
                    .await;
            }
        };
        let ((), spike) = tokio::join!(catch_up, spike);
        self.records().spikes.push(spike);
        record.dir_bytes.push((now_ms(), dir_size(&slot.data_dir)));
        record.received = self
            .perf_device(&device, false)
            .await
            .map(|sample| sample.catch_up);
        record
    }

    async fn read_markers(&self, device: &str) {
        let bloat = &self.config.bloat;
        let mut rng = crate::prng::Rng::stream(self.config.seed, &format!("bloat.read.{device}"));
        let account = BloatPlan::account_of(device).to_owned();
        loop {
            let pause = rng.range(bloat.read_marker_min_s, bloat.read_marker_max_s.max(1));
            tokio::time::sleep(Duration::from_secs(pause)).await;
            let channel = rng.index(self.plan.channels);
            if self.window_over.load(Ordering::Acquire) {
                return;
            }
            if !self.member_now(&account) || !self.online(device) {
                continue;
            }
            let (Some(space), Some(channel), Some(slot)) = (
                self.space_id(),
                self.channel_id(channel),
                self.fleet.slot(device),
            ) else {
                continue;
            };
            let marked = self
                .fleet
                .call(
                    &slot,
                    "bloat_mark_read",
                    json!({ "spaceId": space, "channelId": channel }),
                    Duration::from_secs(60),
                )
                .await;
            let mut records = self.records();
            if marked.is_ok() {
                records.read_markers += 1;
            } else {
                records.read_marker_errors += 1;
            }
        }
    }

    // -- Measurements ---------------------------------------------------------

    async fn sample_device(&self, device: &str, role: &str, keep_all: bool) -> Option<StoreSample> {
        let slot = self.fleet.slot(device)?;
        if !slot.is_online() {
            return None;
        }
        let answer = self
            .fleet
            .call(&slot, "store_stats", json!({}), Duration::from_secs(180))
            .await
            .ok()?;
        let at_s = self.window_s();
        self.tables_csv
            .write(&sample::table_lines(&answer.result, at_s, device));
        let sample = StoreSample::from_answer(
            &answer.result,
            answer.finished_ms,
            at_s,
            device,
            role,
            keep_all,
        );
        self.growth_csv.write(&sample::growth_line(&sample));
        Some(sample)
    }

    /// `device`'s own measurements (its heap by allocation site only with
    /// `memory`) with its process's CPU time and memory as the OS reports
    /// them right after; the first reading of a process keeps what its
    /// start cost.
    async fn perf_device(&self, device: &str, memory: bool) -> Option<PerfSample> {
        let slot = self.fleet.slot(device)?;
        if !slot.is_online() {
            return None;
        }
        let answer = self
            .fleet
            .call(
                &slot,
                "perf_stats",
                json!({ "memory": memory }),
                Duration::from_secs(60),
            )
            .await
            .ok()?;
        let pid = slot.pid();
        let process = sample_process(pid);
        let sample =
            PerfSample::from_answer(&answer.result, device, answer.finished_ms, pid, process);
        if let Some(startup) = &sample.startup {
            self.records()
                .startups
                .entry(format!("{device}#{pid}"))
                .or_insert_with(|| StartupRecord {
                    device: device.to_owned(),
                    pid,
                    row: startup.clone(),
                });
        }
        Some(sample)
    }

    /// `device` read every [`SPIKE_EVERY`] for [`SPIKE_WATCH`] from its
    /// return (or join) at `from`, after `away_ms` away; ends early when it
    /// goes down again.
    async fn watch_spike(
        &self,
        device: &str,
        kind: String,
        from: u64,
        away_ms: u64,
    ) -> SpikeRecord {
        let mut record = SpikeRecord {
            kind,
            device: device.to_owned(),
            from,
            away_ms,
            samples: Vec::new(),
        };
        let until = Instant::now() + SPIKE_WATCH;
        while Instant::now() < until {
            let Some(sample) = self.perf_device(device, false).await else {
                break;
            };
            record.samples.push(sample);
            tokio::time::sleep(SPIKE_EVERY).await;
        }
        record
    }

    /// The send burst: `burst_messages` channel messages in the first
    /// channel within `burst_s`, from the members whose device is up in
    /// turn, with every live device read before it and after its tail.
    async fn burst(self: &Arc<Self>, exec: &Arc<Exec>) {
        let bloat = &self.config.bloat;
        let at_s = if bloat.burst_at_s == 0 {
            bloat.duration_s / 2
        } else {
            bloat.burst_at_s
        };
        let at_ms = at_s * 1_000;
        self.at(at_ms).await;
        if self.stop_traffic.load(Ordering::Acquire) || self.window_over.load(Ordering::Acquire) {
            return;
        }
        self.perf_all(PerfPoint::BurstStart).await;
        let authors: Vec<(String, String)> = self
            .live_devices()
            .into_iter()
            .filter(|device| self.online(device))
            .map(|device| (BloatPlan::account_of(&device).to_owned(), device))
            .collect();
        if authors.is_empty() {
            return;
        }
        self.records().burst_started_at = Some(now_ms());
        let started = Instant::now();
        let spacing =
            Duration::from_millis(bloat.burst_s * 1_000 / u64::from(bloat.burst_messages.max(1)));
        let mut sends = tokio::task::JoinSet::new();
        for index in 0..bloat.burst_messages {
            let (author, device) = authors[index as usize % authors.len()].clone();
            let key = format!("burst/{index}");
            let nonce = crate::nonce::item_nonce(self.config.seed, &key);
            let message = BloatMessage {
                text: format!(
                    "{} burst message {index}",
                    crate::nonce::item_marker(&nonce)
                ),
                key,
                nonce,
                at_ms: at_ms + u64::try_from((spacing * index).as_millis()).unwrap_or(0),
                channel: 0,
                author,
                device,
                reply_to: None,
                mentions: Vec::new(),
                file: None,
                burst: 0,
            };
            tokio::time::sleep_until(started + spacing * index).await;
            let me = Arc::clone(self);
            let exec = Arc::clone(exec);
            sends.spawn(async move { me.send_message(&exec, &message).await });
        }
        tokio::time::sleep_until(started + Duration::from_secs(bloat.burst_s) + BURST_TAIL).await;
        self.perf_all(PerfPoint::BurstEnd).await;
        while sends.join_next().await.is_some() {}
    }

    /// Every live device's own measurements at `point`, `SAMPLE_PARALLEL` at
    /// once; the heap's allocation sites only after the window's drain.
    async fn perf_all(self: &Arc<Self>, point: PerfPoint) {
        let slots = Arc::new(tokio::sync::Semaphore::new(SAMPLE_PARALLEL));
        let mut tasks = tokio::task::JoinSet::new();
        for device in self.live_devices() {
            let me = Arc::clone(self);
            let slots = Arc::clone(&slots);
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                me.perf_device(&device, point == PerfPoint::WindowEnd).await
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Ok(Some(sample)) = joined {
                let mut records = self.records();
                let samples = match point {
                    PerfPoint::WindowStart => &mut records.perf_start,
                    PerfPoint::WindowEnd => &mut records.perf_end,
                    PerfPoint::BurstStart => &mut records.burst_start,
                    PerfPoint::BurstEnd => &mut records.burst_end,
                    PerfPoint::IdleStart => &mut records.idle_start,
                    PerfPoint::IdleEnd => &mut records.idle_end,
                };
                samples.insert(sample.device.clone(), sample);
            }
        }
    }

    /// Every live device's store, `SAMPLE_PARALLEL` at once.
    async fn sample_all(self: &Arc<Self>, role: &str) {
        let devices = self.live_devices();
        let slots = Arc::new(tokio::sync::Semaphore::new(SAMPLE_PARALLEL));
        let mut tasks = tokio::task::JoinSet::new();
        for device in devices {
            let me = Arc::clone(self);
            let slots = Arc::clone(&slots);
            let role = if self
                .plan
                .replacements
                .iter()
                .any(|account| *account == BloatPlan::account_of(&device))
            {
                "replacement".to_owned()
            } else {
                role.to_owned()
            };
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                me.sample_device(&device, &role, false).await
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Ok(Some(sample)) = joined {
                self.records().samples.push(sample);
            }
        }
    }

    /// The sentinels 5 s before every ban (or every `sentinel_interval_s`
    /// without bans).
    async fn sentinels(&self) {
        let times: Vec<(Option<u32>, u64)> = if self.plan.bans.is_empty() {
            let every = self.config.bloat.sentinel_interval_s.max(10) * 1_000;
            (1..)
                .map(|index| (None, index * every))
                .take_while(|(_, at)| *at < self.config.bloat.duration_s * 1_000)
                .collect()
        } else {
            self.plan
                .bans
                .iter()
                .map(|ban| (Some(ban.index), ban.at_ms.saturating_sub(5_000)))
                .chain(std::iter::once((
                    None,
                    self.config.bloat.duration_s * 1_000,
                )))
                .collect()
        };
        for (ban, at) in times {
            self.at(at).await;
            for device in self.plan.sentinels.clone() {
                if let Some(mut sample) = self.sample_device(&device, "sentinel", true).await {
                    sample.ban = ban;
                    self.records().sentinel.push(sample);
                }
            }
        }
    }

    fn sample_mailbox(&self) {
        let Some(health) = &self.mailbox else {
            return;
        };
        let Ok(snapshot) = health.statistics() else {
            return;
        };
        let sample = MailboxSample {
            at_s: self.window_s(),
            resident_items: snapshot.store.resident_items,
            retained_identities: snapshot.store.retained_identities,
            terminal_bytes: snapshot.store.terminal_bytes,
            record_bytes: snapshot.store.record_bytes,
            control_bytes: snapshot.store.control_bytes,
        };
        self.records().mailbox.push(sample);
    }

    /// The disk guard: past the budget or under the free floor no more
    /// attachments; under the stop floor no more traffic.
    async fn guard(&self) {
        let bloat = &self.config.bloat;
        loop {
            tokio::time::sleep(GUARD_EVERY).await;
            let run_dir = self.run_dir.clone();
            let used = tokio::task::spawn_blocking(move || dir_size(&run_dir))
                .await
                .unwrap_or(0);
            let free = sample::free_bytes(&self.run_dir);
            self.records().disk.push(DiskSample {
                at_s: self.window_s(),
                run_dir_bytes: used,
                free_bytes: free,
            });
            #[allow(clippy::cast_precision_loss)]
            let used_gb = used as f64 / 1e9;
            #[allow(clippy::cast_precision_loss)]
            let free_gb = free.map_or(f64::INFINITY, |free| free as f64 / 1e9);
            if free_gb < bloat.disk_stop_free_gb && !self.stop_traffic.swap(true, Ordering::AcqRel)
            {
                let note = format!(
                    "{} s: {free_gb:.1} GB free, under {:.0} GB: traffic stopped",
                    self.window_s(),
                    bloat.disk_stop_free_gb
                );
                self.progress(&note);
                self.records().guard.push(note);
            }
            if (used_gb > bloat.disk_budget_gb || free_gb < bloat.disk_min_free_gb)
                && !self.no_files.swap(true, Ordering::AcqRel)
            {
                let note = format!(
                    "{} s: run directory {used_gb:.1} GB (budget {:.0} GB), {free_gb:.1} GB free: no more attachments",
                    self.window_s(),
                    bloat.disk_budget_gb
                );
                self.progress(&note);
                self.records().guard.push(note);
            }
        }
    }

    // -- After the window -----------------------------------------------------

    /// Starts every live device that is down (an offline period cut short
    /// by the window's end).
    async fn bring_live_up(&self) {
        let mut tasks = tokio::task::JoinSet::new();
        for device in self.live_devices() {
            let Some(slot) = self.fleet.slot(&device) else {
                continue;
            };
            if slot.is_online() {
                continue;
            }
            let fleet = Arc::clone(&self.fleet);
            let startup = Duration::from_secs(self.config.timeouts.startup_s);
            tasks.spawn(async move {
                let _ = fleet.start(&slot).await;
                fleet.wait_online(&slot, startup).await
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    async fn digests(self: &Arc<Self>, devices: &[String], space: &str) -> BTreeMap<String, Value> {
        let known: Vec<String> = ledger::lock(&self.ledger)
            .known_account_ids()
            .into_iter()
            .collect();
        let slots = Arc::new(tokio::sync::Semaphore::new(8));
        let mut tasks = tokio::task::JoinSet::new();
        for device in devices {
            let me = Arc::clone(self);
            let slots = Arc::clone(&slots);
            let device = device.clone();
            let space = space.to_owned();
            let known = known.clone();
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                let Some(slot) = me.fleet.slot(&device) else {
                    return (device, json!({ "error": "no_slot" }));
                };
                if !me.fleet.wait_online(&slot, Duration::from_secs(60)).await {
                    return (device, json!({ "error": "offline" }));
                }
                let answer = me
                    .fleet
                    .call(
                        &slot,
                        "space_digest",
                        json!({ "spaceId": space, "knownAccounts": known }),
                        Duration::from_secs(me.config.timeouts.dump_s),
                    )
                    .await;
                (
                    device,
                    answer.map_or_else(
                        |error| json!({ "error": error.code() }),
                        |answer| answer.result,
                    ),
                )
            });
        }
        let mut digests = BTreeMap::new();
        let mut outside = BTreeSet::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok((device, digest)) = joined {
                outside.extend(
                    digest["outsideMembers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned),
                );
                digests.insert(device, digest);
            }
        }
        if !outside.is_empty() {
            self.records().outside_members.extend(outside);
        }
        digests
    }

    /// Digest rounds until every live device shows the owner's Space.
    async fn converge(self: &Arc<Self>) {
        let Some(space) = self.space_id() else {
            return;
        };
        let started = Instant::now();
        let deadline = started + Duration::from_secs(self.config.bloat.digest_timeout_s);
        let devices = self.live_devices();
        let reference = self.plan.admin_device.clone();
        self.records().reference = Some(reference.clone());
        loop {
            let digests = self.digests(&devices, &space).await;
            let equal = digests
                .values()
                .filter(|digest| analysis::digest_matches(digest, digests.get(&reference)))
                .count();
            let failed = digests
                .values()
                .filter(|digest| digest.get("error").is_some())
                .count();
            self.progress(&format!(
                "digest round: {equal}/{} devices show the owner's Space, {failed} failed",
                devices.len()
            ));
            {
                let mut records = self.records();
                records.digest_rounds.push(DigestRound {
                    at_s: self.window_s(),
                    devices: devices.len(),
                    equal,
                    failed,
                });
                records.digests = digests;
                if equal == devices.len() {
                    records.converged_after_ms =
                        Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                }
            }
            if equal == devices.len()
                || Instant::now() + Duration::from_secs(self.config.bloat.digest_poll_s) >= deadline
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(self.config.bloat.digest_poll_s)).await;
        }
    }

    async fn final_measure(self: &Arc<Self>) {
        let devices = self.live_devices();
        let slots = Arc::new(tokio::sync::Semaphore::new(SAMPLE_PARALLEL));
        let mut tasks = tokio::task::JoinSet::new();
        for device in devices {
            let me = Arc::clone(self);
            let slots = Arc::clone(&slots);
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                me.sample_device(&device, "final", true).await
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Ok(Some(sample)) = joined {
                self.records().finals.insert(sample.device.clone(), sample);
            }
        }
        // The sampled devices' full views.
        let peers: Vec<String> = ledger::lock(&self.ledger)
            .accounts
            .values()
            .filter_map(|account| account.account_id.clone())
            .collect();
        let dumps = self.run_dir.join("dumps");
        let _ = std::fs::create_dir_all(&dumps);
        let mut sampled: Vec<String> = vec![self.plan.admin_device.clone()];
        sampled.extend(self.plan.sentinels.iter().skip(1).cloned());
        sampled.extend(
            self.plan
                .replacements
                .iter()
                .rev()
                .filter(|account| self.member_now(account))
                .map(|account| format!("{account}-d1")),
        );
        sampled.dedup();
        sampled.truncate(self.config.bloat.dump_sample as usize);
        for device in sampled {
            let Some(slot) = self.fleet.slot(&device) else {
                continue;
            };
            if let Ok(answer) = self
                .fleet
                .call(
                    &slot,
                    "dump",
                    json!({ "peers": peers }),
                    Duration::from_secs(self.config.timeouts.dump_s),
                )
                .await
                && let Ok(bytes) = serde_json::to_vec(&answer.result)
            {
                let _ = std::fs::write(dumps.join(format!("{device}.json")), bytes);
            }
        }
    }

    /// Deletes the generated and exported files every bot left in its work
    /// directory (and the blob stores' data files with `prune_blobs`), after
    /// the data directories were measured.
    /// How long the window's last actions may run on after it: a download's
    /// whole call too, so none is cut before it records.
    fn drain(&self) -> Duration {
        let bloat = &self.config.bloat;
        let download = MESSAGE_WAIT + Duration::from_secs(self.config.timeouts.attachment_s + 30);
        DRAIN
            .max(Duration::from_secs(
                bloat.ban_linger_s + bloat.catch_up_deadline_s + 120,
            ))
            .max(download)
    }

    fn cleanup(&self) {
        let mut notes = Vec::new();
        let mut final_dirs = BTreeMap::new();
        let mut blob_sizes = BTreeMap::new();
        for slot in self.fleet.slots() {
            final_dirs.insert(slot.id.clone(), dir_size(&slot.data_dir));
            let blobs = slot.data_dir.join("content-blobs").join("data");
            let mut sizes: Vec<u64> = std::fs::read_dir(&blobs)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().ends_with(".data"))
                .filter_map(|entry| entry.metadata().ok().map(|metadata| metadata.len()))
                .collect();
            sizes.sort_unstable();
            blob_sizes.insert(slot.id.clone(), sizes);
            for part in ["out", "verify"] {
                let path = slot.work_dir.join(part);
                if path.exists() {
                    let bytes = dir_size(&path);
                    if std::fs::remove_dir_all(&path).is_ok() && bytes > 0 {
                        notes.push(format!("{}: removed {part}/ ({bytes} bytes)", slot.id));
                    }
                }
            }
            if self.config.bloat.prune_blobs {
                let path = slot.data_dir.join("content-blobs").join("data");
                if path.exists() {
                    let bytes = dir_size(&path);
                    if std::fs::remove_dir_all(&path).is_ok() {
                        notes.push(format!(
                            "{}: pruned content-blobs/data ({bytes} bytes)",
                            slot.id
                        ));
                    }
                }
            }
        }
        let mut records = self.records();
        records.final_dirs = final_dirs;
        records.cleanup = notes;
        records.blob_sizes = blob_sizes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replacement_is_polled_every_second_at_first_and_never_back_to_back() {
        let polled = Instant::now();
        let ms = Duration::from_millis;
        // The first 30 s after the join: every second, from start to start.
        assert_eq!(
            next_catch_up_poll(polled, ms(0), polled + ms(200)),
            polled + ms(1_000)
        );
        assert_eq!(
            next_catch_up_poll(polled, ms(29_999), polled + ms(999)),
            polled + ms(1_000)
        );
        // A poll that took longer waits a second after it ended.
        assert_eq!(
            next_catch_up_poll(polled, ms(5_000), polled + ms(1_500)),
            polled + ms(2_500)
        );
        // Then every 15 s.
        assert_eq!(
            next_catch_up_poll(polled, ms(30_000), polled + ms(200)),
            polled + ms(15_000)
        );
        assert_eq!(
            next_catch_up_poll(polled, ms(400_000), polled + ms(16_000)),
            polled + ms(31_000)
        );
    }
}
