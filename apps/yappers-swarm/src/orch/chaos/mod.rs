//! The chaos scenario (`--chaos`): seeded random activity from every online
//! device, and offline/online episodes after which every returning device
//! must catch up within a deadline.
//!
//! - [`plan`]: the schedule (`chaos-plan.json`), from the seed alone: the
//!   episodes, and the random actions written into the main plan, so the
//!   executor drives them, the ledger records them and the final
//!   verification judges them like any other.
//! - This module runs the episodes beside the activity window, on the
//!   executor's churn machinery (a graceful quit or a hard kill, a restart
//!   on the same data directory), and checks each returning device: from
//!   its ready event it reads the device's view (the `dump` the final
//!   verification reads) every `catch_up_poll_s` and judges it with
//!   [`verify_catch_up`] against the ledger as of that event, until it
//!   matches or `catch_up_deadline_s` passes. The catch-up latency is from
//!   the ready event to the end of the first matching read.
//! - [`analysis`]: each episode's verdict, the latency per kind and the
//!   report's "Chaos episodes" section.

pub mod analysis;
pub mod plan;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};

use self::plan::{ChaosPlan, Episode, EpisodeStep};
use super::{
    exec::Exec,
    ledger::{self, ChurnRecord, Ledger},
    verify::{CatchUpScope, Finding, verify_catch_up},
};
use crate::{config::Config, now_ms};

/// What one episode did.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeRecord {
    pub id: String,
    pub kind: String,
    pub account: String,
    pub space: Option<String>,
    pub started_at: Option<u64>,
    pub ended_at: Option<u64>,
    pub devices: Vec<DeviceCatchUp>,
}

/// One device's absence and its catch-up.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCatchUp {
    pub device: String,
    pub role: String,
    /// How it left: `kill` or `quit`.
    pub mode: String,
    /// The transport its app runs: `public`, `relay_only` or `local_only`.
    pub endpoint_mode: String,
    pub planned_down_ms: u64,
    pub planned_up_ms: u64,
    pub down_at: Option<u64>,
    pub restart_at: Option<u64>,
    pub ready_at: Option<u64>,
    /// The end of the first read of its view that matched.
    pub matched_at: Option<u64>,
    /// From the ready event to `matched_at`.
    pub latency_ms: Option<u64>,
    /// Matched within the deadline.
    pub in_time: bool,
    pub polls: u32,
    /// Items and state changes judged by the last read.
    pub items: usize,
    pub state: usize,
    /// What the last read before the deadline found, when none matched in
    /// time (hard, `catch_up_*`).
    pub findings: Vec<Finding>,
    /// For a device that missed the deadline: whether its view at the end
    /// of the run (the final convergence read) passed the same check.
    pub end_match: Option<bool>,
    pub end_findings: usize,
    /// Why it was not taken down, did not come back or could not be read.
    pub error: Option<String>,
}

/// The chaos episodes' runner (see the module doc).
pub struct Chaos {
    pub config: Config,
    pub plan: ChaosPlan,
    records: Mutex<Vec<EpisodeRecord>>,
}

impl Chaos {
    #[must_use]
    pub fn new(config: Config, plan: ChaosPlan) -> Arc<Self> {
        Arc::new(Self {
            config,
            plan,
            records: Mutex::new(Vec::new()),
        })
    }

    fn lock_records(&self) -> MutexGuard<'_, Vec<EpisodeRecord>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every episode's record so far.
    #[must_use]
    pub fn records(&self) -> Vec<EpisodeRecord> {
        self.lock_records().clone()
    }

    fn progress(exec: &Exec, message: &str) {
        println!("[{}] chaos: {message}", crate::orch::clock());
        exec.log.write(
            &json!({ "at": now_ms(), "event": "progress", "message": format!("chaos: {message}") }),
        );
    }

    /// Every episode at its time; started beside the activity window, it
    /// returns when the last returning device was checked.
    pub async fn run(self: Arc<Self>, exec: Arc<Exec>) {
        exec.activity_started().await;
        let mut tasks = tokio::task::JoinSet::new();
        for episode in self.plan.episodes.clone() {
            let chaos = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            tasks.spawn(async move { chaos.run_episode(exec, episode).await });
        }
        while tasks.join_next().await.is_some() {}
        Self::progress(&exec, "every episode ran");
    }

    async fn run_episode(self: Arc<Self>, exec: Arc<Exec>, episode: Episode) {
        let mut record = EpisodeRecord {
            id: episode.id.clone(),
            kind: episode.kind.clone(),
            account: episode.account.clone(),
            space: episode.space.clone(),
            ..EpisodeRecord::default()
        };
        // Departures and returns in time order; at equal times a return
        // first.
        let mut events: Vec<(u64, bool, usize)> = Vec::new();
        for (index, step) in episode.steps.iter().enumerate() {
            events.push((step.down_ms, true, index));
            events.push((step.up_ms, false, index));
        }
        events.sort_by_key(|(at, down, index)| (*at, *down, *index));
        let episode = Arc::new(episode);
        let mut downs: BTreeMap<usize, tokio::task::JoinHandle<ChurnRecord>> = BTreeMap::new();
        let mut checks = tokio::task::JoinSet::new();
        for (at, down, index) in events {
            exec.at(at).await;
            let step = episode.steps[index].clone();
            if down {
                if record.started_at.is_none() {
                    record.started_at = Some(now_ms());
                    Self::progress(
                        &exec,
                        &format!(
                            "{} {} on {}: {} device(s) leave",
                            episode.id,
                            episode.kind,
                            episode.account,
                            episode.steps.len()
                        ),
                    );
                }
                let exec = Arc::clone(&exec);
                downs.insert(
                    index,
                    tokio::spawn(async move {
                        let mut churn = ChurnRecord {
                            device: step.device.clone(),
                            mode: step.mode.clone(),
                            planned_at_ms: step.down_ms,
                            ..ChurnRecord::default()
                        };
                        exec.take_down(&mut churn).await;
                        churn
                    }),
                );
                continue;
            }
            if step.after_checks {
                // C returns once A and B were checked.
                while let Some(done) = checks.join_next().await {
                    if let Ok(done) = done {
                        record.devices.push(done);
                    }
                }
            }
            let departed = match downs.remove(&index) {
                Some(handle) => handle.await.ok(),
                None => None,
            };
            let chaos = Arc::clone(&self);
            let exec = Arc::clone(&exec);
            let episode = Arc::clone(&episode);
            checks.spawn(async move {
                chaos
                    .return_and_check(&exec, &episode, &step, departed)
                    .await
            });
        }
        while let Some(done) = checks.join_next().await {
            if let Ok(done) = done {
                record.devices.push(done);
            }
        }
        record.ended_at = Some(now_ms());
        let in_time = record
            .devices
            .iter()
            .filter(|device| device.in_time)
            .count();
        Self::progress(
            &exec,
            &format!(
                "{} done: {in_time} of {} devices caught up in time",
                record.id,
                record.devices.len()
            ),
        );
        exec.log
            .write(&json!({ "at": now_ms(), "event": "chaos_episode", "record": record }));
        self.lock_records().push(record);
    }

    /// Brings `step`'s device back, then checks its catch-up.
    async fn return_and_check(
        &self,
        exec: &Exec,
        episode: &Episode,
        step: &EpisodeStep,
        departed: Option<ChurnRecord>,
    ) -> DeviceCatchUp {
        let mut result = DeviceCatchUp {
            device: step.device.clone(),
            role: step.role.clone(),
            mode: step.mode.clone(),
            endpoint_mode: self.plan.endpoint_mode(&step.device).to_owned(),
            planned_down_ms: step.down_ms,
            planned_up_ms: step.up_ms,
            ..DeviceCatchUp::default()
        };
        let mut churn = departed.unwrap_or_else(|| ChurnRecord {
            device: step.device.clone(),
            mode: step.mode.clone(),
            planned_at_ms: step.down_ms,
            skipped: Some("departure task failed".to_owned()),
            ..ChurnRecord::default()
        });
        result.down_at = churn.down_at;
        let Some(down_at) = churn.down_at else {
            result.error = Some(format!(
                "not taken down: {}",
                churn.skipped.as_deref().unwrap_or("unknown")
            ));
            ledger::lock(&exec.ledger).churn.push(churn);
            return result;
        };
        exec.bring_up(&mut churn).await;
        result.restart_at = churn.restart_at;
        result.ready_at = churn.ready_at;
        let ready_at = churn.ready_at;
        let skipped = churn.skipped.clone();
        ledger::lock(&exec.ledger).churn.push(churn);
        let Some(ready_at) = ready_at else {
            result.error = Some(skipped.unwrap_or_else(|| {
                format!(
                    "not ready within {} s of its restart",
                    exec.config.timeouts.startup_s
                )
            }));
            return result;
        };
        self.catch_up(exec, episode, &mut result, down_at, ready_at)
            .await;
        let line = match (result.in_time, result.latency_ms) {
            (true, Some(ms)) => format!("caught up in {:.1} s", ms as f64 / 1_000.0),
            (false, Some(ms)) => format!(
                "caught up after {:.1} s, past the deadline",
                ms as f64 / 1_000.0
            ),
            _ => format!(
                "missed the {} s deadline ({} findings)",
                self.config.chaos.catch_up_deadline_s,
                result.findings.len()
            ),
        };
        Self::progress(exec, &format!("{} {}: {line}", episode.id, result.device));
        result
    }

    /// Reads the device's view every `catch_up_poll_s` from its ready
    /// event until it matches what changed while it was away, or the
    /// deadline passes.
    async fn catch_up(
        &self,
        exec: &Exec,
        episode: &Episode,
        result: &mut DeviceCatchUp,
        down_at: u64,
        ready_at: u64,
    ) {
        let chaos = &self.config.chaos;
        let deadline = ready_at + chaos.catch_up_deadline_s * 1_000;
        let label = format!("{} {}", episode.id, episode.kind);
        let Some(slot) = exec.fleet.slot(&result.device) else {
            result.error = Some("no such device".to_owned());
            return;
        };
        let peers: Vec<String> = ledger::lock(&exec.ledger)
            .accounts
            .values()
            .filter_map(|account| account.account_id.clone())
            .collect();
        let mut read_any_in_time = false;
        while now_ms() <= deadline {
            result.polls += 1;
            let answer = exec
                .fleet
                .call(
                    &slot,
                    "dump",
                    json!({ "peers": peers }),
                    Duration::from_secs(exec.config.timeouts.dump_s),
                )
                .await;
            match answer {
                Ok(answer) => {
                    let check = {
                        let ledger = ledger::lock(&exec.ledger);
                        verify_catch_up(
                            &self.config,
                            &ledger,
                            &CatchUpScope {
                                label: &label,
                                device: &result.device,
                                account: &episode.account,
                                away_from: down_at,
                                cutoff: ready_at,
                            },
                            &answer.result,
                        )
                    };
                    let in_time = answer.finished_ms <= deadline;
                    result.items = check.items;
                    result.state = check.state;
                    if check.findings.is_empty() {
                        result.matched_at = Some(answer.finished_ms);
                        result.latency_ms = Some(answer.finished_ms.saturating_sub(ready_at));
                        result.in_time = in_time;
                        if in_time {
                            result.findings.clear();
                        }
                        break;
                    }
                    if in_time || !read_any_in_time {
                        result.findings = check.findings;
                    }
                    read_any_in_time |= in_time;
                }
                Err(error) => {
                    result.error = Some(format!(
                        "dump: {} {}",
                        error.code(),
                        error.detail().unwrap_or_default()
                    ));
                }
            }
            tokio::time::sleep(Duration::from_secs(chaos.catch_up_poll_s.max(1))).await;
        }
        if !result.in_time && result.findings.is_empty() {
            result.findings.push(Finding {
                category: "catch_up_missing".to_owned(),
                hard: true,
                device: Some(result.device.clone()),
                account: Some(episode.account.clone()),
                item: None,
                detail: format!(
                    "{label}: no read of its view finished within the {} s deadline{}",
                    chaos.catch_up_deadline_s,
                    result
                        .error
                        .as_deref()
                        .map_or_else(String::new, |error| format!(" ({error})"))
                ),
            });
        }
    }

    /// Judges the devices that missed their deadline once more, on the
    /// views the final convergence read: whether they caught up in the end.
    pub fn end_check(&self, ledger: &Ledger, dumps: &BTreeMap<String, Result<Value, String>>) {
        let mut records = self.lock_records();
        for record in records.iter_mut() {
            let label = format!("{} {}", record.id, record.kind);
            for device in &mut record.devices {
                if device.in_time {
                    continue;
                }
                let (Some(down_at), Some(ready_at)) = (device.down_at, device.ready_at) else {
                    continue;
                };
                let Some(Ok(dump)) = dumps.get(&device.device) else {
                    device.end_match = Some(false);
                    continue;
                };
                let check = verify_catch_up(
                    &self.config,
                    ledger,
                    &CatchUpScope {
                        label: &label,
                        device: &device.device,
                        account: &record.account,
                        away_from: down_at,
                        cutoff: ready_at,
                    },
                    dump,
                );
                device.end_match = Some(check.findings.is_empty());
                device.end_findings = check.findings.len();
            }
        }
    }
}
