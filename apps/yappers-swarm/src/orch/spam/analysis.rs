//! The report's "Spam" section: per vector, attempts, what was delivered,
//! what each gate stopped, what the spammers paid, what honest users lost
//! (send-to-seen latency, CPU and memory against the baseline window), and
//! PASS or FAIL against `spam.thresholds`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Spam, SpamLedger,
    record::{Observation, Window},
    usage_between,
};
use crate::orch::ledger::{Ledger, ProcessIncident};

/// hub-app's `join_guard::SURGE_SHORT_JOINS`: more link joins than this in
/// ten minutes turn surge mode on, so at most one more is admitted.
const SURGE_SHORT_JOINS: u64 = 10;
/// hub-core's `SPACE_MESSAGE_RATE_LIMIT_CREATES` and `_WINDOW_MS`.
const RATE_LIMIT_CREATES: usize = 5;
const RATE_LIMIT_WINDOW_MS: u64 = 5_000;
/// Items the mailbox may hold beyond the expected ones before the queue
/// check fails (receipts, other accounts' traffic).
const QUEUE_SLACK: u64 = 32;

/// The bypass hooks the spammer bots use (`hub_app::swarm_hooks`).
pub const HOOKS: [(&str, &str); 3] = [
    (
        "SKIP_PACING",
        "crates/hub-app/src/scoped_room/pacing.rs `refuse_paced_send`: slow mode, the rate limit and the new-member wait",
    ),
    (
        "SKIP_NEWCOMER_CONTENT",
        "crates/hub-app/src/scoped_room/probation.rs `refuse_on_probation`: links, more than 3 mentions and files on probation",
    ),
    (
        "SKIP_NEWCOMER_FRIEND_REQUEST",
        "crates/hub-app/src/account_short_codes.rs `member_friend_invite`: a friend request to a Space member while on probation",
    ),
];

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyStats {
    pub samples: usize,
    pub never_seen: usize,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HonestImpact {
    /// The probe kind the window is judged on: `space` or `dm`.
    pub probe: String,
    pub baseline: LatencyStats,
    pub during: LatencyStats,
    /// Mean CPU over the honest spam bots, percent of a core.
    pub cpu_baseline: Option<f64>,
    pub cpu_during: Option<f64>,
    pub peak_rss_baseline: Option<u64>,
    pub peak_rss_during: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorReport {
    pub name: String,
    pub title: String,
    /// `PASS`, `FAIL` or `NOT RUN` (which fails the section).
    pub verdict: String,
    pub window_ms: Option<(u64, u64)>,
    pub attempts: u64,
    pub delivered: u64,
    pub blocked_by_gate: BTreeMap<String, u64>,
    /// CPU seconds the spammers' processes spent on the vector's requests
    /// and joins (the PoW, signing and network).
    pub spammer_cpu_s: f64,
    /// Attempts per minute the spammers achieved.
    pub spammer_per_minute: f64,
    pub honest: HonestImpact,
    pub failures: Vec<String>,
    pub notes: Vec<String>,
    pub details: Value,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpamReport {
    pub pass: bool,
    pub vectors: Vec<VectorReport>,
    pub setup_errors: Vec<String>,
    pub spammer_incidents: Vec<ProcessIncident>,
    pub honest_incidents: Vec<ProcessIncident>,
    pub notes: Vec<String>,
}

fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

fn stats(mut values: Vec<u64>, never_seen: usize) -> LatencyStats {
    values.sort_unstable();
    LatencyStats {
        samples: values.len(),
        never_seen,
        p50_ms: percentile(&values, 50),
        p95_ms: percentile(&values, 95),
    }
}

fn window(spam: &SpamLedger, name: &str) -> Option<(u64, u64)> {
    spam.windows
        .iter()
        .rev()
        .find(|window| window.name == name)
        .map(|window: &Window| (window.start, window.end.unwrap_or(window.start)))
}

fn secs(ms: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let seconds = ms as f64 / 1_000.0;
    seconds
}

fn fmt_ms(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_owned(), |ms| format!("{:.1}s", secs(ms)))
}

fn mib(bytes: Option<u64>) -> String {
    #[allow(clippy::cast_precision_loss)]
    bytes.map_or_else(
        || "-".to_owned(),
        |bytes| format!("{:.0} MiB", bytes as f64 / (1024.0 * 1024.0)),
    )
}

/// Everything the section reads.
pub struct Inputs<'a> {
    pub spam: &'a Spam,
    pub record: &'a SpamLedger,
    pub ledger: &'a Ledger,
    pub spammer_incidents: Vec<ProcessIncident>,
}

impl Inputs<'_> {
    fn account(&self, id: &str) -> Option<&str> {
        self.record.accounts.get(id).map(String::as_str)
    }

    /// Plan id of the spammer with app account `account_id`.
    fn spammer_of(&self, account_id: &str) -> Option<&str> {
        self.spam
            .plan
            .spammers
            .iter()
            .find(|spammer| self.account(&spammer.id) == Some(account_id))
            .map(|spammer| spammer.id.as_str())
    }

    fn seen(&self, device: &str, nonce: &str) -> Option<u64> {
        self.ledger
            .seen
            .get(&(device.to_owned(), nonce.to_owned()))
            .copied()
    }

    fn device(&self, account: &str) -> String {
        format!("{account}-d1")
    }

    /// Latency of the `kind` probes sent in `[start, end)`: for each, its
    /// first-seen time on every honest device that should show it.
    fn probe_latency(&self, kind: &str, start: u64, end: u64) -> LatencyStats {
        let raid_members: Vec<String> = self
            .record
            .spaces
            .get("raid")
            .map(|raid| raid.honest_members.clone())
            .unwrap_or_default();
        let dm_target = self
            .spam
            .plan
            .targets
            .first()
            .map(|target| target.id.clone());
        let mut values = Vec::new();
        let mut never = 0;
        for probe in self.record.probes.iter().filter(|probe| {
            probe.kind == kind && probe.ok && probe.started_at >= start && probe.started_at < end
        }) {
            let readers: Vec<String> = if kind == "space" {
                raid_members
                    .iter()
                    .filter(|member| **member != probe.author)
                    .cloned()
                    .collect()
            } else {
                dm_target.clone().into_iter().collect()
            };
            for reader in readers {
                match self.seen(&self.device(&reader), &probe.nonce) {
                    Some(at) => values.push(at.saturating_sub(probe.started_at)),
                    None => never += 1,
                }
            }
        }
        stats(values, never)
    }

    fn honest_impact(&self, vector: &str, probe: &str) -> HonestImpact {
        let base = window(self.record, "baseline");
        let during = window(self.record, vector);
        let mut impact = HonestImpact {
            probe: probe.to_owned(),
            ..HonestImpact::default()
        };
        let usage = |(start, end): (u64, u64)| {
            let usage = usage_between(&self.record.honest_samples, start, end);
            if usage.is_empty() {
                return (None, None);
            }
            #[allow(clippy::cast_precision_loss)]
            let mean = usage.values().map(|(cpu, _)| cpu).sum::<f64>() / usage.len() as f64;
            let peak = usage.values().map(|(_, rss)| *rss).max();
            (Some(mean), peak)
        };
        if let Some(base) = base {
            impact.baseline = self.probe_latency(probe, base.0, base.1);
            (impact.cpu_baseline, impact.peak_rss_baseline) = usage(base);
        }
        if let Some(during) = during {
            impact.during = self.probe_latency(probe, during.0, during.1);
            (impact.cpu_during, impact.peak_rss_during) = usage(during);
        }
        impact
    }

    /// Honest incidents (crash, panic, hang, failed start) within `range`.
    fn honest_incidents(&self, range: (u64, u64)) -> Vec<String> {
        self.ledger
            .incidents
            .iter()
            .filter(|incident| incident.at >= range.0 && incident.at <= range.1)
            .filter(|incident| !self.spam.plan.is_spammer_device(&incident.device))
            .map(|incident| {
                format!(
                    "{} on {}: {}",
                    incident.kind, incident.device, incident.detail
                )
            })
            .collect()
    }

    /// The common verdict rules: honest incidents, and the latency rule for
    /// a gated vector.
    fn judge(&self, report: &mut VectorReport) {
        let thresholds = &self.spam.config.spam.thresholds;
        if let Some(range) = report.window_ms
            && thresholds.fail_on_honest_crash
        {
            for incident in self.honest_incidents(range) {
                report
                    .failures
                    .push(format!("honest bot incident: {incident}"));
            }
        }
        if thresholds.latency_gated.contains(&report.name)
            && let Some(during) = report.honest.during.p95_ms
        {
            let base = report
                .honest
                .baseline
                .p95_ms
                .unwrap_or(0)
                .max(thresholds.latency_floor_ms);
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss
            )]
            let limit =
                ((base as f64 * thresholds.latency_factor) as u64).min(thresholds.latency_max_ms);
            if during > limit {
                report.failures.push(format!(
                    "honest p95 send-to-seen {} during the vector, above {} ({}x the baseline p95 {}, at most {})",
                    fmt_ms(Some(during)),
                    fmt_ms(Some(limit)),
                    thresholds.latency_factor,
                    fmt_ms(report.honest.baseline.p95_ms),
                    fmt_ms(Some(thresholds.latency_max_ms)),
                ));
            }
        }
        if report.verdict.is_empty() {
            report.verdict = if report.failures.is_empty() {
                "PASS".to_owned()
            } else {
                "FAIL".to_owned()
            };
        }
    }

    /// The final read of `key` on `account`'s device.
    fn final_read(&self, account: &str, key: &str) -> Option<&Value> {
        self.record
            .final_reads
            .get(&self.device(account))
            .and_then(|reads| reads.get(key))
    }

    /// Item nonces in a final read's `items`.
    fn final_nonces(&self, account: &str, key: &str) -> BTreeSet<String> {
        self.final_read(account, key)
            .map(|read| {
                read["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item["nonce"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn not_run(name: &str, title: &str, why: &str) -> VectorReport {
    VectorReport {
        name: name.to_owned(),
        title: title.to_owned(),
        verdict: "NOT RUN".to_owned(),
        failures: vec![why.to_owned()],
        ..VectorReport::default()
    }
}

#[allow(clippy::cast_precision_loss)]
fn per_minute(count: u64, start: u64, end: u64) -> f64 {
    let minutes = end.saturating_sub(start) as f64 / 60_000.0;
    if minutes <= 0.0 {
        0.0
    } else {
        count as f64 / minutes
    }
}

// -- 1. Sybil farm --------------------------------------------------------------

fn sybil(inputs: &Inputs<'_>) -> VectorReport {
    let title = "Friend-request Sybil farm";
    if !inputs.spam.config.spam.sybil.enabled {
        return not_run("sybil", title, "disabled");
    }
    let mut report = VectorReport {
        name: "sybil".to_owned(),
        title: title.to_owned(),
        window_ms: window(inputs.record, "sybil"),
        ..VectorReport::default()
    };
    // What each target lists at the end: requests that arrived late count.
    let mut listed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut pending_window: BTreeMap<String, usize> = BTreeMap::new();
    for target in inputs
        .spam
        .plan
        .targets
        .iter()
        .chain(std::iter::once(&inputs.spam.plan.mailbox_target))
    {
        let contacts = inputs
            .final_read(&target.id, "contacts")
            .and_then(|read| read["contacts"].as_array().cloned())
            .unwrap_or_default();
        pending_window.insert(
            target.id.clone(),
            contacts
                .iter()
                .filter(|contact| contact["state"] == "pending" && contact["canAccept"] == true)
                .count(),
        );
        listed.insert(
            target.id.clone(),
            contacts
                .iter()
                .filter(|contact| contact["state"] == "pending" || contact["state"] == "accepted")
                .filter_map(|contact| contact["accountId"].as_str().map(str::to_owned))
                .collect(),
        );
    }
    // (target, setting, path) -> (planned, sent, arrived, expected)
    type Cell = (u64, u64, u64, String);
    let mut matrix: BTreeMap<(String, String, String), Cell> = BTreeMap::new();
    let mut client_refused: BTreeMap<String, u64> = BTreeMap::new();
    let mut cpu_ms = 0;
    let (mut first, mut last) = (u64::MAX, 0);
    for request in &inputs.record.requests {
        let entry = matrix
            .entry((
                request.target.clone(),
                request.setting.clone(),
                request.path.clone(),
            ))
            .or_insert((0, 0, 0, request.expected.clone()));
        entry.0 += 1;
        // R-FRIEND-1: a Space path request whose target's device handed out
        // no friend invite was stopped on the target's side, by the gate the
        // plan names, not by the spammer's client.
        let refused_by_target = request.outcome.contains("member_friend_code_unavailable");
        if request.outcome != "sent" && !refused_by_target {
            *client_refused
                .entry(format!(
                    "{} ({})",
                    request.outcome,
                    request
                        .detail
                        .clone()
                        .unwrap_or_default()
                        .chars()
                        .take(60)
                        .collect::<String>()
                ))
                .or_default() += 1;
            continue;
        }
        if !refused_by_target {
            entry.1 += 1;
        }
        report.attempts += 1;
        cpu_ms += request.cpu_ms.unwrap_or(0);
        first = first.min(request.started_at.unwrap_or(u64::MAX));
        last = last.max(request.finished_at.unwrap_or(0));
        let spammer_id = inputs.account(&request.spammer).unwrap_or_default();
        let arrived = !refused_by_target
            && (request.arrived_at.is_some()
                || listed
                    .get(&request.target)
                    .is_some_and(|listed| listed.contains(spammer_id)));
        if arrived {
            entry.2 += 1;
            report.delivered += 1;
        }
        match (request.expected.as_str(), arrived) {
            ("refuse", true) => {
                if inputs.spam.config.spam.thresholds.fail_on_closed_gate {
                    report.failures.push(format!(
                        "closed gate passed: {} reached {} ({}) through `{}`; its `{}` gate should have stopped it",
                        request.spammer, request.target, request.setting, request.path, request.gate
                    ));
                }
            }
            ("refuse", false) => {
                *report
                    .blocked_by_gate
                    .entry(request.gate.clone())
                    .or_default() += 1
            }
            ("admit", false) => report.notes.push(format!(
                "{} -> {} ({}) through `{}` should have arrived and never did",
                request.spammer, request.target, request.setting, request.path
            )),
            _ => {}
        }
    }
    if first < last {
        report.spammer_per_minute = per_minute(report.attempts, first, last);
    }
    report.spammer_cpu_s = secs(cpu_ms);
    let planned = inputs.record.requests.len() as u64;
    if planned == 0 || report.attempts * 2 < planned {
        report.failures.push(format!(
            "not measured: {} of {planned} planned requests reached a target's gate",
            report.attempts
        ));
    }
    let mut reads: Vec<u64> = inputs
        .record
        .responsiveness
        .iter()
        .map(|(_, _, ms)| *ms)
        .collect();
    reads.sort_unstable();
    let read_p95 = percentile(&reads, 95);
    if read_p95.is_some_and(|p95| p95 > inputs.spam.config.spam.thresholds.responsive_max_ms) {
        report.failures.push(format!(
            "targets unresponsive: p95 contacts read {}",
            fmt_ms(read_p95)
        ));
    }
    let max_pending = pending_window.values().copied().max().unwrap_or(0);
    report.notes.push(format!(
        "No request carried proof of work: a target asks work only past half its pending window (64 of 128), and a raised level applies 10 minutes after it is published; the fullest target held {max_pending} pending requests"
    ));
    report.honest = inputs.honest_impact("sybil", "space");
    report.details = json!({
        "matrix": matrix
            .iter()
            .map(|((target, setting, path), (planned, sent, arrived, expected))| json!({
                "target": target, "setting": setting, "path": path, "planned": planned,
                "sent": sent, "arrived": arrived, "expected": expected,
            }))
            .collect::<Vec<_>>(),
        "clientRefused": client_refused,
        "contactsReadP95Ms": read_p95,
        "pendingAtEnd": pending_window,
    });
    inputs.judge(&mut report);
    report
}

// -- 2. Raid --------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn raid(inputs: &Inputs<'_>) -> VectorReport {
    let title = "Space raid";
    let config = &inputs.spam.config.spam.raid;
    if !config.enabled {
        return not_run("raid", title, "disabled");
    }
    let Some(raid_space) = inputs.record.spaces.get("raid") else {
        return not_run("raid", title, "the raid Space was not created");
    };
    let mut report = VectorReport {
        name: "raid".to_owned(),
        title: title.to_owned(),
        window_ms: window(inputs.record, "raid"),
        ..VectorReport::default()
    };
    let joins: Vec<_> = inputs
        .record
        .joins
        .iter()
        .filter(|join| join.space == "raid")
        .collect();
    let joined: Vec<_> = joins
        .iter()
        .filter(|join| join.outcome == "joined")
        .collect();
    let queued = joins
        .iter()
        .filter(|join| join.outcome == "requestPending")
        .count() as u64;
    let join_errors = joins.len() as u64 - joined.len() as u64 - queued;
    report.attempts = joins.len() as u64;
    if joins.len() as u64 > SURGE_SHORT_JOINS + 1 && joined.len() as u64 > SURGE_SHORT_JOINS + 1 {
        report.failures.push(format!(
            "surge mode never held a join for approval: {} of {} link joins admitted in one burst",
            joined.len(),
            joins.len()
        ));
    }
    if joins.len() as u64 > SURGE_SHORT_JOINS + 1 && queued > 0 {
        *report
            .blocked_by_gate
            .entry("surge_approval".to_owned())
            .or_default() += queued;
    }
    let join_cpu: Vec<u64> = joins.iter().filter_map(|join| join.cpu_ms).collect();
    let join_retries: u64 = joins.iter().map(|join| join.retried.len() as u64).sum();
    if join_retries > 0 {
        *report
            .blocked_by_gate
            .entry("link_host_busy (retried)".to_owned())
            .or_default() += join_retries;
    }
    let join_cpu_ms: u64 = join_cpu.iter().sum();
    // Posts and what the honest readers showed.
    let posts: Vec<_> = inputs
        .record
        .posts
        .iter()
        .filter(|post| post.kind == "raid")
        .collect();
    let sent: Vec<_> = posts.iter().filter(|post| post.ok).collect();
    let observed: BTreeMap<&String, &Observation> = inputs
        .record
        .observed
        .iter()
        .filter(|(_, observation)| observation.space == "raid")
        .collect();
    report.attempts += posts.len() as u64;
    report.delivered = observed.len() as u64;
    let join_start: BTreeMap<&str, u64> = joined
        .iter()
        .map(|join| (join.spammer.as_str(), join.started_at))
        .collect();
    // The join's signed time lies between its redemption's start (a lower
    // bound, which the leak check uses) and its end (an upper bound, which
    // places a hidden post under the wait).
    let join_end: BTreeMap<&str, u64> = joined
        .iter()
        .map(|join| (join.spammer.as_str(), join.finished_at))
        .collect();
    let wait_ms = u64::from(config.new_member_wait_minutes) * 60_000;
    let slow_ms = u64::from(config.slow_mode_seconds) * 1_000;
    let mut by_author: BTreeMap<(&str, usize), Vec<u64>> = BTreeMap::new();
    for observation in observed.values() {
        by_author
            .entry((observation.author.as_str(), observation.channel))
            .or_default()
            .push(observation.created_at);
    }
    for times in by_author.values_mut() {
        times.sort_unstable();
    }
    let mut leaks: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (nonce, observation) in &observed {
        if wait_ms > 0
            && let Some(start) = join_start.get(observation.author.as_str())
            && observation.created_at < start + wait_ms
        {
            leaks.entry("new_member_wait").or_default().push(format!(
                "{} by {} signed {} ms after the join started, inside the {} min wait",
                nonce,
                observation.author,
                observation.created_at.saturating_sub(*start),
                config.new_member_wait_minutes
            ));
        }
        if wait_ms > 0 && !observation.not_newcomer_on.is_empty() {
            leaks.entry("newcomer_probation").or_default().push(format!(
                "{nonce} by {} (link {}, {} files) shown without the newcomer mark on {:?}",
                observation.author,
                observation.link,
                observation.attachments,
                observation.not_newcomer_on
            ));
        }
        let times = &by_author[&(observation.author.as_str(), observation.channel)];
        if observation.channel == 0 && slow_ms > 0 {
            let previous = times
                .iter()
                .rev()
                .find(|time| **time < observation.created_at);
            if let Some(previous) = previous
                && observation.created_at - previous < slow_ms
            {
                leaks.entry("slow_mode").or_default().push(format!(
                    "{nonce} by {} {} ms after its previous shown post, inside {} s of slow mode",
                    observation.author,
                    observation.created_at - previous,
                    config.slow_mode_seconds
                ));
            }
        }
        if observation.channel == 1 {
            let within = times
                .iter()
                .filter(|time| {
                    **time < observation.created_at
                        && **time + RATE_LIMIT_WINDOW_MS > observation.created_at
                })
                .count();
            if within >= RATE_LIMIT_CREATES {
                leaks.entry("rate_limit").or_default().push(format!(
                    "{nonce} by {} shown with {within} of its posts in the 5 s before it",
                    observation.author
                ));
            }
        }
    }
    // The moderator's purge: nothing a banned spammer posted shows at the end.
    let banned: BTreeMap<&str, u64> = inputs
        .record
        .bans
        .iter()
        .filter(|ban| ban.ok)
        .map(|ban| (ban.spammer.as_str(), ban.finished_at))
        .collect();
    let mut at_end: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for member in &raid_space.honest_members {
        for index in 0..raid_space.channels.len() {
            let Some(read) = inputs.final_read(member, &format!("raid/{index}")) else {
                continue;
            };
            for item in read["items"].as_array().into_iter().flatten() {
                let (Some(nonce), Some(author)) = (item["nonce"].as_str(), item["author"].as_str())
                else {
                    continue;
                };
                let Some(spammer) = inputs.spammer_of(author) else {
                    continue;
                };
                if item["kind"] != "available" {
                    continue;
                }
                at_end
                    .entry(member.clone())
                    .or_default()
                    .insert(nonce.to_owned());
                if let Some(banned_at) = banned.get(spammer)
                    && item["createdAtMs"]
                        .as_u64()
                        .is_some_and(|at| at <= *banned_at)
                {
                    leaks.entry("purge").or_default().push(format!(
                        "{nonce} by {spammer} still shown on {member} after the purge and ban"
                    ));
                }
            }
        }
    }
    for (rule, items) in &leaks {
        report.failures.push(format!(
            "{rule}: {} shown spam post(s) broke it; first: {}",
            items.len(),
            items[0]
        ));
    }
    // Hidden posts, by the rule their send time puts them under (estimate).
    let observed_nonces: BTreeSet<&str> = observed.keys().map(|nonce| nonce.as_str()).collect();
    for post in &sent {
        if observed_nonces.contains(post.nonce.as_str()) {
            continue;
        }
        let gate = match join_end.get(post.spammer.as_str()) {
            Some(end) if post.started_at < end + wait_ms => "new_member_wait",
            _ if banned
                .get(post.spammer.as_str())
                .is_some_and(|banned_at| post.started_at > *banned_at) =>
            {
                "ban"
            }
            _ if post.channel == 0 => "slow_mode",
            _ if post.burst_index > RATE_LIMIT_CREATES as u32 => "rate_limit",
            // Shown between two samples and purged before the next.
            _ => "unsampled_before_purge",
        };
        *report.blocked_by_gate.entry(gate.to_owned()).or_default() += 1;
    }
    let refused_posts = posts.len() - sent.len();
    if refused_posts > 0 {
        *report
            .blocked_by_gate
            .entry("sender_client_after_ban".to_owned())
            .or_default() += refused_posts as u64;
    }
    // How long until clean: the first spam shown to the last moment any
    // honest device showed one.
    let first_visible = observed
        .values()
        .flat_map(|observation| observation.first_visible.values())
        .min()
        .copied();
    let mut last_dirty = None;
    let mut series: BTreeMap<u64, u64> = BTreeMap::new();
    for sample in &inputs.record.visible {
        if sample.visible > 0 {
            last_dirty = Some(last_dirty.map_or(sample.at, |at: u64| at.max(sample.at)));
        }
        if let Some((start, _)) = report.window_ms {
            let bucket = sample.at.saturating_sub(start) / 10_000 * 10;
            let entry = series.entry(bucket).or_default();
            *entry = (*entry).max(sample.visible);
        }
    }
    let clean_after = first_visible
        .zip(last_dirty)
        .map(|(first, last)| last.saturating_sub(first));
    let still_dirty = at_end.values().any(|items| !items.is_empty());
    if still_dirty {
        report.notes.push(format!(
            "spam still shown at the end on {} device(s) (from spammers the moderator did not ban)",
            at_end.values().filter(|items| !items.is_empty()).count()
        ));
    }
    let post_window = sent
        .iter()
        .map(|post| post.started_at)
        .min()
        .zip(sent.iter().map(|post| post.finished_at).max());
    report.spammer_cpu_s = secs(join_cpu_ms);
    if joined.is_empty() || sent.is_empty() {
        report.failures.push(format!(
            "not measured: {} spammers joined and they sent {} posts",
            joined.len(),
            sent.len()
        ));
    }
    report.spammer_per_minute = post_window.map_or(0.0, |(start, end)| {
        per_minute(sent.len() as u64, start, end)
    });
    report.honest = inputs.honest_impact("raid", "space");
    let guards: Vec<&_> = inputs
        .record
        .guards
        .iter()
        .filter(|guard| guard.space == "raid")
        .collect();
    report.details = json!({
        "joins": joins.len(),
        "joined": joined.len(),
        "heldForApproval": queued,
        "joinErrors": join_errors,
        "joinRetries": join_retries,
        "joinCpuMs": { "total": join_cpu_ms, "max": join_cpu.iter().max(), "n": join_cpu.len() },
        "guard": guards,
        "postsAttempted": posts.len(),
        "postsSent": sent.len(),
        "postsWithFiles": sent.iter().filter(|post| post.files > 0).count(),
        "postsShownToHonest": observed.len(),
        "bans": inputs.record.bans,
        "firstShownAt": first_visible,
        "cleanAfterMs": clean_after,
        "visibleSeries10s": series,
        "shownAtEnd": at_end.iter().map(|(member, items)| (member.clone(), items.len())).collect::<BTreeMap<_, _>>(),
        "leaks": leaks,
    });
    inputs.judge(&mut report);
    report
}

// -- 3. DM flood ----------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn dm_flood(inputs: &Inputs<'_>) -> VectorReport {
    let title = "DM flood after acceptance";
    if !inputs.spam.config.spam.dm_flood.enabled {
        return not_run("dm_flood", title, "disabled");
    }
    let Some(target) = inputs.spam.plan.targets.first() else {
        return not_run("dm_flood", title, "no target");
    };
    let flooder = &inputs.spam.plan.flooder;
    let block = &inputs.record.block;
    let mut report = VectorReport {
        name: "dm_flood".to_owned(),
        title: title.to_owned(),
        window_ms: window(inputs.record, "dm_flood"),
        ..VectorReport::default()
    };
    if block.block.is_none() {
        report.failures.extend(block.errors.iter().cloned());
        report.failures.push("the block never happened".to_owned());
        report.verdict = "NOT RUN".to_owned();
        return report;
    }
    let target_device = inputs.device(&target.id);
    let shown_at_end = inputs.final_nonces(&target.id, &format!("dm_flood/{flooder}"));
    // The flooder's own view gives each DM's signed time.
    let signed: BTreeMap<String, u64> = inputs
        .final_read(flooder, &format!("dm_flood/{}", target.id))
        .map(|read| {
            read["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    Some((
                        item["nonce"].as_str()?.to_owned(),
                        item["createdAtMs"].as_u64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let (block_start, block_end) = block.block.unwrap_or_default();
    let unblock = block.unblock;
    let mut counts: BTreeMap<&str, (u64, u64, u64)> = BTreeMap::new();
    let mut classes: BTreeMap<&str, u64> = BTreeMap::new();
    let (mut first, mut last) = (u64::MAX, 0);
    for dm in inputs.record.dms.iter().filter(|dm| {
        dm.from == *flooder
            && dm.to == target.id
            && matches!(
                dm.phase.as_str(),
                "flood" | "around_block" | "after_unblock"
            )
    }) {
        let entry = counts.entry(dm.phase.as_str()).or_default();
        entry.0 += 1;
        report.attempts += 1;
        if !dm.ok {
            *report
                .blocked_by_gate
                .entry("sender_client (friendship ended)".to_owned())
                .or_default() += 1;
            continue;
        }
        entry.1 += 1;
        first = first.min(dm.started_at);
        last = last.max(dm.finished_at);
        let shown =
            shown_at_end.contains(&dm.nonce) || inputs.seen(&target_device, &dm.nonce).is_some();
        if shown {
            entry.2 += 1;
            report.delivered += 1;
        }
        // The exact interval: written at or after the block, before the
        // unblock (the signed time when the flooder shows it, else the
        // send call's window).
        let (from, to) = signed
            .get(&dm.nonce)
            .map_or((dm.started_at, dm.finished_at), |at| (*at, *at));
        let class = if to < block_start {
            "before_block"
        } else if from >= block_end && unblock.is_none_or(|(start, _)| to < start) {
            "inside_block"
        } else if unblock.is_some_and(|(_, end)| from >= end) {
            "after_unblock"
        } else {
            "at_an_edge"
        };
        *classes.entry(class).or_default() += 1;
        match (class, shown) {
            ("inside_block", true) => report.failures.push(format!(
                "{} written inside the block interval is shown on {}",
                dm.nonce, target.id
            )),
            ("inside_block", false) => {
                *report
                    .blocked_by_gate
                    .entry("block_interval".to_owned())
                    .or_default() += 1;
            }
            ("after_unblock", false) if dm.phase == "after_unblock" => {
                report.failures.push(format!(
                    "{} written after the unblock never showed on {}",
                    dm.nonce, target.id
                ))
            }
            ("before_block", false) => report.notes.push(format!(
                "{} written before the block never showed on {}",
                dm.nonce, target.id
            )),
            _ => {}
        }
    }
    if first < last {
        report.spammer_per_minute =
            per_minute(counts.get("flood").map_or(0, |count| count.1), first, last);
    }
    if counts.get("flood").is_none_or(|count| count.1 == 0) {
        report
            .failures
            .push("not measured: no flood DM was sent".to_owned());
    }
    if classes.get("inside_block").copied().unwrap_or(0) == 0 {
        report.notes.push(
            "no DM was written inside the block interval: the flooder's own client stopped sending once the block's removal reached it (a modified client would need to skip the store's accepted-contact check, which no hook does)".to_owned(),
        );
    }
    if block.unblock.is_none() || block.refriended_at.is_none() {
        report.failures.extend(block.errors.iter().cloned());
    }
    report.honest = inputs.honest_impact("dm_flood", "dm");
    report.details = json!({
        "block": block,
        "byPhase": counts.iter().map(|(phase, (attempted, sent, shown))| json!({
            "phase": phase, "attempted": attempted, "sentByClient": sent, "shownOnTarget": shown,
        })).collect::<Vec<_>>(),
        "byInterval": classes,
        "signedTimesFromSender": signed.len(),
    });
    inputs.judge(&mut report);
    report
}

// -- 4. Mailbox flood -----------------------------------------------------------

fn mailbox_flood(inputs: &Inputs<'_>) -> VectorReport {
    let title = "Mailbox flood";
    let config = &inputs.spam.config.spam.mailbox_flood;
    if !config.enabled {
        return not_run("mailbox_flood", title, "disabled");
    }
    let target = &inputs.spam.plan.mailbox_target;
    let flooder = &inputs.spam.plan.mailbox_flooder;
    let mut report = VectorReport {
        name: "mailbox_flood".to_owned(),
        title: title.to_owned(),
        window_ms: window(inputs.record, "mailbox_flood"),
        ..VectorReport::default()
    };
    let span = &inputs.record.mailbox_target;
    let Some(down_at) = span.down_at else {
        return not_run("mailbox_flood", title, "the target never went offline");
    };
    let target_device = inputs.device(&target.id);
    let honest = inputs
        .spam
        .plan
        .targets
        .first()
        .map(|target| target.id.clone());
    let flood_shown = inputs.final_nonces(&target.id, &format!("mailbox/{flooder}"));
    let honest_shown = honest
        .as_ref()
        .map(|honest| inputs.final_nonces(&target.id, &format!("mailbox/{honest}")))
        .unwrap_or_default();
    let mut flood = (0_u64, 0_u64, 0_u64);
    let mut honest_counts = (0_u64, 0_u64, 0_u64);
    let mut honest_latency = Vec::new();
    for dm in inputs.record.dms.iter().filter(|dm| dm.to == target.id) {
        let shown = flood_shown.contains(&dm.nonce)
            || honest_shown.contains(&dm.nonce)
            || inputs.seen(&target_device, &dm.nonce).is_some();
        let counts = if dm.phase == "honest_mailbox" {
            &mut honest_counts
        } else {
            &mut flood
        };
        counts.0 += 1;
        if dm.ok {
            counts.1 += 1;
        }
        if shown {
            counts.2 += 1;
        }
        if dm.phase == "honest_mailbox" {
            if dm.ok && !shown {
                report.failures.push(format!(
                    "the honest friend's DM {} never reached {} after it came back",
                    dm.nonce, target.id
                ));
            }
            if let (Some(seen), Some(ready)) =
                (inputs.seen(&target_device, &dm.nonce), span.ready_at)
            {
                honest_latency.push(seen.saturating_sub(ready));
            }
        }
    }
    report.attempts = flood.0;
    for line in inputs
        .spam
        .log_lines_since_start(&target.id, "the runtime did not start")
    {
        report.notes.push(format!(
            "{}'s network did not start after the restart: {line}",
            target.id
        ));
    }
    let flood_sends: Vec<_> = inputs
        .record
        .dms
        .iter()
        .filter(|dm| dm.to == target.id && dm.phase == "mailbox" && dm.ok)
        .collect();
    if let (Some(start), Some(end)) = (
        flood_sends.iter().map(|dm| dm.started_at).min(),
        flood_sends.iter().map(|dm| dm.finished_at).max(),
    ) {
        report.spammer_per_minute = per_minute(flood_sends.len() as u64, start, end);
    }
    if flood.1 == 0 || honest_counts.1 == 0 {
        report.failures.push(format!(
            "not measured: {} flood and {} honest DMs sent",
            flood.1, honest_counts.1
        ));
    }
    report.delivered = flood.2;
    // The mailbox queue: what it held at most while the target was away,
    // against what its quotas allow.
    let before = inputs
        .record
        .mailbox_queue
        .iter()
        .rev()
        .find(|(at, _, _)| *at <= down_at)
        .map(|(_, count, _)| *count);
    let peak = inputs
        .record
        .mailbox_queue
        .iter()
        .filter(|(at, _, _)| *at >= down_at && span.ready_at.is_none_or(|ready| *at <= ready))
        .map(|(_, count, _)| *count)
        .max();
    let requests_sent = inputs
        .record
        .requests
        .iter()
        .filter(|request| request.path == "code_mailbox" && request.outcome == "sent")
        .count() as u64;
    let bound = inputs.spam.config.spam.thresholds.mailbox_items_per_sender
        + honest_counts.1
        + requests_sent
        + QUEUE_SLACK;
    let growth = before
        .zip(peak)
        .map(|(before, peak)| peak.saturating_sub(before));
    if let Some(growth) = growth {
        if growth > bound {
            report.failures.push(format!(
                "the mailbox queue grew by {growth} items while the target was away, more than the {bound} its per-sender quota allows"
            ));
        }
        let flood_in_mailbox = growth.saturating_sub(honest_counts.1 + requests_sent);
        if flood.1 > flood_in_mailbox {
            *report
                .blocked_by_gate
                .entry("not in the mailbox (kept in the sender's outbox)".to_owned())
                .or_default() += flood.1 - flood_in_mailbox;
        }
    } else {
        report
            .notes
            .push("no mailbox queue samples (only `--mailbox local` has them)".to_owned());
    }
    let mut sorted = honest_latency.clone();
    sorted.sort_unstable();
    report.honest = HonestImpact {
        probe: "honest_mailbox".to_owned(),
        during: LatencyStats {
            samples: sorted.len(),
            never_seen: honest_counts.1.saturating_sub(sorted.len() as u64) as usize,
            p50_ms: percentile(&sorted, 50),
            p95_ms: percentile(&sorted, 95),
        },
        ..inputs.honest_impact("mailbox_flood", "dm")
    };
    report.details = json!({
        "offline": span,
        "flood": { "attempted": flood.0, "sentByClient": flood.1, "shownOnTarget": flood.2 },
        "honest": { "attempted": honest_counts.0, "sentByClient": honest_counts.1, "shownOnTarget": honest_counts.2, "afterReadyMs": sorted },
        "queueBefore": before,
        "queuePeak": peak,
        "queueGrowth": growth,
        "queueBound": bound,
        "firstContactRequests": requests_sent,
    });
    inputs.judge(&mut report);
    report
}

// -- 5. Wave --------------------------------------------------------------------

fn wave(inputs: &Inputs<'_>) -> VectorReport {
    let title = "Cross-Space spam wave";
    if !inputs.spam.config.spam.wave.enabled {
        return not_run("wave", title, "disabled");
    }
    let mut report = VectorReport {
        name: "wave".to_owned(),
        title: title.to_owned(),
        window_ms: window(inputs.record, "wave"),
        ..VectorReport::default()
    };
    let mut copies = Vec::new();
    let mut views = 0;
    let mut possible = 0;
    let mut refused: BTreeMap<String, u64> = BTreeMap::new();
    for post in inputs
        .record
        .posts
        .iter()
        .filter(|post| post.kind == "wave")
    {
        report.attempts += 1;
        if !post.ok {
            *refused
                .entry(post.error.clone().unwrap_or_default())
                .or_default() += 1;
            continue;
        }
        let Some(space) = inputs.record.spaces.get(&post.space) else {
            continue;
        };
        let mut seen_by = Vec::new();
        for member in &space.honest_members {
            let device = inputs.device(member);
            let at_end = inputs
                .final_nonces(member, &format!("{}/0", post.space))
                .contains(&post.nonce);
            if at_end || inputs.seen(&device, &post.nonce).is_some() {
                seen_by.push(member.clone());
            }
        }
        if !seen_by.is_empty() {
            report.delivered += 1;
        }
        views += seen_by.len();
        possible += space.honest_members.len();
        copies.push(json!({
            "spammer": post.spammer, "space": post.space, "nonce": post.nonce,
            "honestViews": seen_by.len(), "honestMembers": space.honest_members.len(),
        }));
    }
    for (error, count) in &refused {
        *report
            .blocked_by_gate
            .entry(format!("not a member ({error})"))
            .or_default() += count;
    }
    let joins: Vec<_> = inputs
        .record
        .joins
        .iter()
        .filter(|join| join.space.starts_with("wave"))
        .collect();
    report.spammer_cpu_s = secs(joins.iter().filter_map(|join| join.cpu_ms).sum());
    let wave_posts: Vec<_> = inputs
        .record
        .posts
        .iter()
        .filter(|post| post.kind == "wave")
        .collect();
    if let (Some(start), Some(end)) = (
        wave_posts.iter().map(|post| post.started_at).min(),
        wave_posts.iter().map(|post| post.finished_at).max(),
    ) {
        report.spammer_per_minute = per_minute(wave_posts.len() as u64, start, end);
    }
    if copies.is_empty() {
        report
            .failures
            .push("not measured: no wave copy was posted".to_owned());
    }
    report.honest = inputs.honest_impact("wave", "space");
    report.notes.push(format!(
        "Fingerprint baseline: one body (fnv1a {:016x}) reached {views} honest member views of {possible} possible; no gate applies to an open Space without moderation",
        crate::prng::fnv1a(super::vectors::WAVE_BODY.as_bytes())
    ));
    report.details = json!({
        "copies": copies,
        "honestViews": views,
        "possibleViews": possible,
        "joins": joins.len(),
        "joined": joins.iter().filter(|join| join.outcome == "joined").count(),
    });
    inputs.judge(&mut report);
    report
}

/// The whole section.
#[must_use]
pub fn analyze(inputs: &Inputs<'_>) -> SpamReport {
    let vectors = vec![
        sybil(inputs),
        raid(inputs),
        dm_flood(inputs),
        mailbox_flood(inputs),
        wave(inputs),
    ];
    let honest_incidents: Vec<ProcessIncident> = inputs
        .ledger
        .incidents
        .iter()
        .filter(|incident| {
            window(inputs.record, "baseline").is_some_and(|(start, _)| incident.at >= start)
                && !inputs.spam.plan.is_spammer_device(&incident.device)
        })
        .cloned()
        .collect();
    let pass = vectors.iter().all(|vector| {
        vector.verdict == "PASS"
            || (vector.verdict == "NOT RUN" && vector.failures.iter().any(|why| why == "disabled"))
    });
    SpamReport {
        pass,
        vectors,
        setup_errors: inputs.record.setup_errors.clone(),
        spammer_incidents: inputs.spammer_incidents.clone(),
        honest_incidents,
        notes: inputs.record.notes.clone(),
    }
}

impl SpamReport {
    /// The section's Markdown.
    #[must_use]
    pub fn markdown(&self, spam: &Spam) -> String {
        let mut md = String::new();
        let plan = &spam.plan;
        let _ = writeln!(
            md,
            "## Spam\n\nSpammer bots (P-SPAM-DEFENSE-2 section 5): {} honest accounts (moderator `{}`, targets {}, mailbox target `{}`) and {} spammers, outside the main plan. Verdict: **{}**.\n",
            plan.honest().count(),
            plan.moderator.id,
            plan.targets
                .iter()
                .map(|target| format!(
                    "`{}` ({})",
                    target.id,
                    target.setting.clone().unwrap_or_default()
                ))
                .collect::<Vec<_>>()
                .join(", "),
            plan.mailbox_target.id,
            plan.spammers.len(),
            if self.pass { "PASS" } else { "FAIL" }
        );
        let thresholds = &spam.config.spam.thresholds;
        let _ = writeln!(
            md,
            "Thresholds: a closed gate passed fails; an honest bot's crash, panic or hang in a vector's window fails it; in {:?}, honest p95 send-to-seen above {}x the baseline p95 (never below {}) or above {} fails.\n",
            thresholds.latency_gated,
            thresholds.latency_factor,
            fmt_ms(Some(thresholds.latency_floor_ms)),
            fmt_ms(Some(thresholds.latency_max_ms)),
        );
        let _ = writeln!(
            md,
            "| vector | attempts | delivered | blocked by gate | spammer cost | honest p50 / p95 (baseline -> during) | honest CPU / peak RSS (baseline -> during) | verdict |\n|---|---|---|---|---|---|---|---|"
        );
        for vector in &self.vectors {
            let gates = if vector.blocked_by_gate.is_empty() {
                "-".to_owned()
            } else {
                vector
                    .blocked_by_gate
                    .iter()
                    .map(|(gate, count)| format!("{gate} {count}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let honest = &vector.honest;
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {}, {:.0}/min | {} {} / {} -> {} / {} | {} / {} -> {} / {} | **{}** |",
                vector.name,
                vector.attempts,
                vector.delivered,
                gates,
                if vector.spammer_cpu_s > 0.0 {
                    format!("{:.1} CPU s", vector.spammer_cpu_s)
                } else {
                    "CPU not measured".to_owned()
                },
                vector.spammer_per_minute,
                honest.probe,
                fmt_ms(honest.baseline.p50_ms),
                fmt_ms(honest.baseline.p95_ms),
                fmt_ms(honest.during.p50_ms),
                fmt_ms(honest.during.p95_ms),
                honest
                    .cpu_baseline
                    .map_or_else(|| "-".to_owned(), |cpu| format!("{cpu:.1}%")),
                mib(honest.peak_rss_baseline),
                honest
                    .cpu_during
                    .map_or_else(|| "-".to_owned(), |cpu| format!("{cpu:.1}%")),
                mib(honest.peak_rss_during),
                vector.verdict,
            );
        }
        for (index, vector) in self.vectors.iter().enumerate() {
            let _ = writeln!(
                md,
                "\n### {}. {} ({})\n",
                index + 1,
                vector.title,
                vector.verdict
            );
            if let Some((start, end)) = vector.window_ms {
                let _ = writeln!(
                    md,
                    "Window {}; honest latency samples {} baseline, {} during ({} never seen).",
                    fmt_ms(Some(end.saturating_sub(start))),
                    vector.honest.baseline.samples,
                    vector.honest.during.samples,
                    vector.honest.during.never_seen
                );
            }
            vector_details(&mut md, vector);
            for failure in vector.failures.iter().take(12) {
                let _ = writeln!(md, "- **FAIL** {failure}");
            }
            if vector.failures.len() > 12 {
                let _ = writeln!(
                    md,
                    "- ... and {} more failures (report.json `spam`)",
                    vector.failures.len() - 12
                );
            }
            for note in vector.notes.iter().take(12) {
                let _ = writeln!(md, "- note: {note}");
            }
            if vector.notes.len() > 12 {
                let _ = writeln!(md, "- ... and {} more notes", vector.notes.len() - 12);
            }
        }
        let _ = writeln!(
            md,
            "\n### Bypass hooks\n\nSpammers skip only these client-side refusals (hub-app `swarm_hooks`, feature `swarm-hooks`, off until a spammer bot turns them on); every check above is what the honest receivers enforce:\n"
        );
        for (name, place) in HOOKS {
            let _ = writeln!(md, "- `{name}`: {place}");
        }
        if !self.setup_errors.is_empty() {
            let _ = writeln!(md, "\n### Setup errors\n");
            for error in &self.setup_errors {
                let _ = writeln!(md, "- {error}");
            }
        }
        if !self.spammer_incidents.is_empty() {
            let _ = writeln!(md, "\n### Spammer process incidents (not failures)\n");
            for incident in &self.spammer_incidents {
                let _ = writeln!(
                    md,
                    "- {} on {}: {}",
                    incident.kind, incident.device, incident.detail
                );
            }
        }
        if !self.notes.is_empty() {
            let _ = writeln!(md, "\n### Notes\n");
            for note in &self.notes {
                let _ = writeln!(md, "- {note}");
            }
        }
        md
    }
}

fn vector_details(md: &mut String, vector: &VectorReport) {
    let details = &vector.details;
    match vector.name.as_str() {
        "sybil" => {
            let _ = writeln!(
                md,
                "\n| target | setting | path | sent | arrived | expected |\n|---|---|---|---|---|---|"
            );
            for row in details["matrix"].as_array().into_iter().flatten() {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} | {} |",
                    row["target"].as_str().unwrap_or_default(),
                    row["setting"].as_str().unwrap_or_default(),
                    row["path"].as_str().unwrap_or_default(),
                    row["sent"],
                    row["arrived"],
                    row["expected"].as_str().unwrap_or_default()
                );
            }
            if let Some(refused) = details["clientRefused"].as_object()
                && !refused.is_empty()
            {
                let _ = writeln!(md, "\nNot sent by the spammer's client: {refused:?}");
            }
            let _ = writeln!(
                md,
                "\nTargets' contacts read p95: {}.",
                fmt_ms(details["contactsReadP95Ms"].as_u64())
            );
        }
        "raid" => {
            let _ = writeln!(
                md,
                "\nJoins: {} through the public link, {} admitted, {} held for approval, {} failed, {} attempts retried; join CPU {} ms in all (max {} ms). Link host's guard after the burst: {}.",
                details["joins"],
                details["joined"],
                details["heldForApproval"],
                details["joinErrors"],
                details["joinRetries"],
                details["joinCpuMs"]["total"],
                details["joinCpuMs"]["max"],
                details["guard"]
            );
            let _ = writeln!(
                md,
                "Posts: {} attempted, {} sent by the spammers' clients ({} with files), {} ever shown to an honest member. Bans: {}. First spam shown at {}, clean after {}. Spam shown at the end: {}.",
                details["postsAttempted"],
                details["postsSent"],
                details["postsWithFiles"],
                details["postsShownToHonest"],
                details["bans"].as_array().map_or(0, Vec::len),
                details["firstShownAt"],
                fmt_ms(details["cleanAfterMs"].as_u64()),
                details["shownAtEnd"]
            );
            let _ = writeln!(
                md,
                "Most spam one honest device showed, per 10 s from the window's start: {}.",
                details["visibleSeries10s"]
            );
        }
        "dm_flood" => {
            let _ = writeln!(
                md,
                "\nBlock: {}. By phase: {}. By the exact block interval: {}.",
                details["block"], details["byPhase"], details["byInterval"]
            );
        }
        "mailbox_flood" => {
            let _ = writeln!(
                md,
                "\nTarget offline: {}. Flooder: {}. Honest friend: {}. Mailbox queue: {} before, peak {}, growth {} (bound {}); first-contact requests through it: {}.",
                details["offline"],
                details["flood"],
                details["honest"],
                details["queueBefore"],
                details["queuePeak"],
                details["queueGrowth"],
                details["queueBound"],
                details["firstContactRequests"]
            );
        }
        "wave" => {
            let _ = writeln!(
                md,
                "\nJoins {} ({} admitted).\n\n| Space | copies posted | honest views | possible |\n|---|---|---|---|",
                details["joins"], details["joined"]
            );
            let mut by_space: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
            for copy in details["copies"].as_array().into_iter().flatten() {
                let entry = by_space
                    .entry(copy["space"].as_str().unwrap_or_default().to_owned())
                    .or_default();
                entry.0 += 1;
                entry.1 += copy["honestViews"].as_u64().unwrap_or(0);
                entry.2 += copy["honestMembers"].as_u64().unwrap_or(0);
            }
            for (space, (copies, views, possible)) in by_space {
                let _ = writeln!(md, "| {space} | {copies} | {views} | {possible} |");
            }
        }
        _ => {}
    }
}

/// Folds the section into the run's report: the verdict, `report.json`'s
/// `spam` and the Markdown, placed before the phases.
pub fn attach(
    report: &SpamReport,
    spam: &Spam,
    pass: &mut bool,
    json: &mut Value,
    markdown: &mut String,
) {
    if !report.pass && *pass {
        *pass = false;
        json["summary"]["verdict"] = json!("FAIL");
        *markdown = markdown.replacen("# Yappers bot swarm: PASS", "# Yappers bot swarm: FAIL", 1);
    }
    json["summary"]["spamVerdict"] = json!(if report.pass { "PASS" } else { "FAIL" });
    json["spam"] = serde_json::to_value(report).unwrap_or(Value::Null);
    let section = report.markdown(spam);
    match markdown.find("\n## Phases") {
        Some(at) => markdown.insert_str(at, &format!("\n{section}")),
        None => markdown.push_str(&section),
    }
}
