//! The bloat scenario's report section: whether every live device shows the
//! owner's Space, what every device holds (by category and by part) and how
//! it grew, what each ban cost the members, what the banned devices left
//! behind, how the replacements caught up, how fast messages reached the
//! members per channel and after a return, the run's own mailbox queue, the
//! downloads, and the two open questions the design asked this run to
//! answer: whether a person's other devices fetch the files that person
//! sent, and how long a ban takes to land under load; then CPU by path,
//! write churn and memory ([`super::perf`]) and CPU from every angle
//! ([`super::angles`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Bloat, DownloadRecord, Records,
    angles::{self, AnglesReport},
    perf::{self, CatchUpBreakdown, PerfReport},
    plan::BloatPlan,
    sample::StoreSample,
};
use crate::orch::{ledger::Ledger, verify::Finding};

/// The rows a ban may add to a member's own key tables per rotated channel
/// and own device (the grant-row fix: own rows only), with headroom.
const GRANT_ROWS_PER_DEVICE_CHANNEL: u64 = 2;
/// A record lands a moment after what it records (a command answers after
/// the app acted).
const RECORD_SLACK_MS: u64 = 2_000;
/// A planned quit may take this long after its record before the bot is
/// gone (the fleet's quit grace).
const QUIT_GRACE_MS: u64 = 30_000;
/// A download that waited for a holder failed on the app only when a holder
/// was reachable at least this long of the wait.
const HOLDER_REACHABLE_MS: u64 = 30_000;
/// A stored blob is a file's ciphertext: the file plus a container prefix
/// and a tag per MiB chunk; a blob matches a file of `size` within this.
fn ciphertext_matches(blob: u64, size: u64) -> bool {
    let chunks = size.div_ceil(1_048_576).max(1);
    blob >= size + 100 && blob <= size + 800 + 16 * chunks
}

/// Takes one entry matching `blob` out of `sizes`.
fn take_match(sizes: &mut Vec<u64>, blob: u64) -> bool {
    match sizes
        .iter()
        .position(|size| ciphertext_matches(blob, *size))
    {
        Some(index) => {
            sizes.swap_remove(index);
            true
        }
        None => false,
    }
}

/// One device's blobs by what they are.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobCensus {
    pub device: String,
    pub blobs: usize,
    pub bytes: u64,
    /// Blobs of files this device sent or fetched itself.
    pub own: usize,
    /// More blobs of a file it sent than sends of it: a refused send attempt
    /// that left its ciphertext behind.
    pub duplicate_own: usize,
    pub duplicate_bytes: u64,
    /// Blobs of files the account's other devices sent.
    pub sibling: usize,
    pub sibling_bytes: u64,
    pub other: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Percentiles {
    pub n: usize,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub p99_ms: Option<u64>,
    pub max_ms: Option<u64>,
    pub never: usize,
}

impl Percentiles {
    fn of(mut values: Vec<u64>, never: usize) -> Self {
        values.sort_unstable();
        let at = |percent: usize| {
            if values.is_empty() {
                return None;
            }
            let rank = (percent * values.len()).div_ceil(100).max(1);
            values.get(rank - 1).copied()
        };
        Self {
            n: values.len(),
            p50_ms: at(50),
            p95_ms: at(95),
            p99_ms: at(99),
            max_ms: values.last().copied(),
            never,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDisk {
    pub device: String,
    /// `live`, `banned` or `replacement`.
    pub role: String,
    pub total: u64,
    pub hub_redb: u64,
    pub blobs_data: u64,
    pub blobs_other: u64,
    pub messages: u64,
    pub attachments: u64,
    pub keys_grants: u64,
    pub governance: u64,
    pub indexes: u64,
    pub other: u64,
    pub fragmented: u64,
    pub final_dir: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrowthRow {
    pub at_s: u64,
    pub devices: usize,
    pub total: u64,
    pub median: u64,
    pub blobs: u64,
    pub messages: u64,
    pub keys_grants: u64,
    pub governance: u64,
    pub indexes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BanCost {
    pub device: String,
    pub own_devices: u64,
    pub intervals: usize,
    /// Rows added per ban to the own-row key tables (key grants and seal
    /// recipients), mean and max.
    pub grant_rows_mean: f64,
    pub grant_rows_max: u64,
    pub grant_rows_bound: u64,
    /// Bytes added per ban to keys and grants, governance, and the signed
    /// operations table (which holds the messages too).
    pub keys_bytes_mean: f64,
    pub governance_bytes_mean: f64,
    pub operations_bytes_mean: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementRow {
    pub account: String,
    pub via: String,
    pub join_ms: Option<u64>,
    pub history_expected: usize,
    pub history_seen: usize,
    pub catch_up_ms: Option<u64>,
    pub first_new_ms: Option<u64>,
    pub bytes_at_catch_up: Option<u64>,
    /// What its process received of the history, once it caught up.
    pub received: Option<CatchUpBreakdown>,
    pub final_dir: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BloatReport {
    pub pass: bool,
    pub profile: String,
    pub live_devices: usize,
    pub equal_devices: usize,
    /// Accounts the swarm did not create that a digest showed; membership
    /// checks ignore them.
    pub outside_members: BTreeSet<String>,
    pub converged_after_ms: Option<u64>,
    pub mismatches: BTreeMap<String, Vec<String>>,
    pub reference_channels: Vec<Value>,
    pub sends: BTreeMap<String, u64>,
    pub dms: BTreeMap<String, u64>,
    pub followups: BTreeMap<String, u64>,
    /// Downloads that succeeded or were skipped, by outcome; those the plan
    /// ended (see [`expected_failure`]), by why and error code; the rest, the
    /// failures, by error code.
    pub downloads: BTreeMap<String, u64>,
    pub downloads_expected: BTreeMap<String, u64>,
    pub downloads_failed: BTreeMap<String, u64>,
    pub download_ms: Percentiles,
    pub sent_file_bytes: u64,
    pub disk: Vec<DeviceDisk>,
    pub disk_totals: BTreeMap<String, u64>,
    pub growth: Vec<GrowthRow>,
    pub ban_ms: Percentiles,
    pub ban_shown_ms: Percentiles,
    pub bans_failed: usize,
    pub ban_costs: Vec<BanCost>,
    pub banned_left: Vec<DeviceDisk>,
    pub replacements: Vec<ReplacementRow>,
    pub latency_by_channel: BTreeMap<String, Percentiles>,
    pub latency_by_path: BTreeMap<String, Percentiles>,
    /// DM latency by recipient device path: `online` ran from the send to
    /// the read, `offline` was away for some of it.
    pub dm_latency_by_path: BTreeMap<String, Percentiles>,
    pub catch_up: BTreeMap<String, Percentiles>,
    pub catch_up_missing: BTreeMap<String, usize>,
    pub mailbox_peak_resident_items: u64,
    pub mailbox_peak_record_bytes: u64,
    pub blob_census: Vec<BlobCensus>,
    pub sibling_verdict: String,
    pub duplicate_verdict: String,
    pub paced_send_retries: usize,
    pub action_failures: BTreeMap<String, u64>,
    pub action_total: u64,
    pub disk_peak_run_dir: u64,
    pub disk_min_free: Option<u64>,
    pub estimate_total: u64,
    pub guard: Vec<String>,
    pub read_markers: u64,
    pub typing: u64,
    pub perf: PerfReport,
    pub angles: AnglesReport,
    pub findings: Vec<Finding>,
}

/// Whether `digest` shows the same Space as `reference`: every channel's
/// message digest and count, and the governance digest.
#[must_use]
pub fn digest_matches(digest: &Value, reference: Option<&Value>) -> bool {
    let Some(reference) = reference else {
        return false;
    };
    mismatch(digest, reference).is_empty()
}

fn channel_key(channel: &Value) -> (String, String, u64) {
    (
        channel["channelId"].as_str().unwrap_or_default().to_owned(),
        channel["digest"].as_str().unwrap_or_default().to_owned(),
        channel["messages"].as_u64().unwrap_or(0),
    )
}

fn mismatch(digest: &Value, reference: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(error) = digest.get("error") {
        out.push(format!("no digest: {error}"));
        return out;
    }
    if digest["isMember"] != true {
        out.push("not a member".to_owned());
        return out;
    }
    if digest["governanceDigest"] != reference["governanceDigest"] {
        out.push(format!(
            "governance ({} members, the owner shows {})",
            digest["members"], reference["members"]
        ));
    }
    let channels = |value: &Value| -> BTreeMap<String, (String, u64)> {
        value["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|channel| {
                let (id, digest, count) = channel_key(channel);
                (id, (digest, count))
            })
            .collect()
    };
    let own = channels(digest);
    for (id, (expected, count)) in channels(reference) {
        match own.get(&id) {
            None => out.push(format!("channel {id} missing")),
            Some((found, found_count)) if *found != expected => out.push(format!(
                "channel {id}: {found_count} messages, the owner shows {count}"
            )),
            Some(_) => {}
        }
    }
    out
}

fn disk_row(sample: &StoreSample, role: &str, final_dir: u64) -> DeviceDisk {
    DeviceDisk {
        device: sample.device.clone(),
        role: role.to_owned(),
        total: sample.total,
        hub_redb: sample.part("hubRedb"),
        blobs_data: sample.part("blobs.data"),
        blobs_other: sample.part("blobs.blobsDb")
            + sample.part("blobs.outboard")
            + sample.part("blobs.temp")
            + sample.part("blobs.other"),
        messages: sample.stored("messages"),
        attachments: sample.stored("attachments"),
        keys_grants: sample.stored("keysGrants"),
        governance: sample.stored("governance"),
        indexes: sample.stored("indexes"),
        other: sample.stored("other"),
        fragmented: sample.categories.values().map(|row| row.fragmented).sum(),
        final_dir,
    }
}

fn median(values: &mut [u64]) -> u64 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

/// When each account was a member: (joined, banned).
fn spans(
    bloat: &Bloat,
    records: &Records,
    ledger: &Ledger,
) -> BTreeMap<String, (u64, Option<u64>)> {
    let mut spans = BTreeMap::new();
    spans.insert(bloat.plan.admin.clone(), (0, None));
    if let Some(space) = ledger.spaces.get(super::plan::SPACE) {
        for (account, member) in &space.members {
            if let Some(joined) = member.joined_at {
                spans.insert(account.clone(), (joined, None));
            }
        }
    }
    for ban in records.bans.iter().filter(|ban| ban.ok) {
        if let Some(span) = spans.get_mut(&ban.target) {
            span.1 = ban.done_at;
        }
    }
    spans
}

fn devices_of(ledger: &Ledger, account: &str) -> Vec<String> {
    ledger
        .devices
        .iter()
        .filter(|(_, record)| record.account == account)
        .map(|(id, _)| id.clone())
        .collect()
}

/// When `account` was banned, if it was.
fn banned_at(records: &Records, account: &str) -> Option<u64> {
    records
        .bans
        .iter()
        .filter(|ban| ban.ok && ban.target == account)
        .find_map(|ban| ban.done_at)
}

/// When `device` could serve no file: down for a planned quit or kill (until
/// it was ready again), off its link (a flaky drop), or banned.
fn unreachable(records: &Records, device: &str) -> Vec<(u64, u64)> {
    let churn = records
        .offline
        .iter()
        .filter(|period| period.churn.device == device)
        .filter_map(|period| {
            Some((
                period.churn.down_at?,
                period.churn.ready_at.unwrap_or(u64::MAX),
            ))
        });
    let drops = records
        .flaky
        .iter()
        .filter(|drop| drop.device == device)
        .filter_map(|drop| Some((drop.down_at?, drop.healed_at?)));
    let ban = banned_at(records, BloatPlan::account_of(device)).map(|at| (at, u64::MAX));
    churn.chain(drops).chain(ban).collect()
}

/// How long, from `download`'s start to `end`, some other device that held
/// its file was reachable: the sending device from the send on, every device
/// that fetched it from that fetch's end on.
fn holder_reachable_ms(records: &Records, download: &DownloadRecord, end: u64) -> u64 {
    let start = download.at;
    let sender = records
        .sends
        .get(&download.message)
        .and_then(|send| Some((send.device.as_deref()?, send.sent_at?)));
    let fetchers = records
        .downloads
        .iter()
        .filter(|other| other.ok && other.message == download.message)
        .filter(|other| other.file == download.file)
        .map(|other| (other.device.as_str(), other.at + other.ms.unwrap_or(0)));
    let holders: Vec<(u64, Vec<(u64, u64)>)> = sender
        .into_iter()
        .chain(fetchers)
        .filter(|(device, _)| *device != download.device)
        .map(|(device, from)| (from, unreachable(records, device)))
        .collect();
    let mut cuts = vec![start, end];
    for (from, gaps) in &holders {
        cuts.push(*from);
        cuts.extend(gaps.iter().flat_map(|(down, up)| [*down, *up]));
    }
    cuts.retain(|cut| (start..=end).contains(cut));
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter(|span| {
            holders.iter().any(|(from, gaps)| {
                *from <= span[0]
                    && !gaps
                        .iter()
                        .any(|(down, up)| *down <= span[0] && span[1] <= *up)
            })
        })
        .map(|span| span[1] - span[0])
        .sum()
}

/// Why a download that failed was the plan's doing, not the app's, if it was
/// (each cause only with the errors it produces):
/// - `deleted`: its message was deleted before the fetch ended;
/// - `downloader_banned`: the downloading account was banned before then;
/// - `downloader_churn`: a planned quit or kill ended the downloading bot;
/// - `no_holder`: it waited for a holder, and none was reachable for
///   [`HOLDER_REACHABLE_MS`] of the wait (the author banned or away, nobody
///   else had fetched the file).
fn expected_failure(records: &Records, download: &DownloadRecord) -> Option<&'static str> {
    let error = download.error.as_deref()?;
    let code = error_code(error);
    let end = download.at + download.ms.unwrap_or(0);
    let by = end + RECORD_SLACK_MS;
    let holder_wait = error.starts_with("fetch_hung") && error.ends_with("waits for a holder");
    // What a message gone from under the fetch, or from the downloader's view, ends it with.
    let message_gone = holder_wait
        || matches!(
            code,
            "nonce_not_found"
                | "message_not_arrived"
                | "attachment_not_listed"
                | "scoped_attachment_wait_ended"
                | "scoped_rejected"
        );
    let deleted = records.followups.iter().any(|followup| {
        followup.kind == "delete"
            && followup.ok
            && followup.message == download.message
            && followup.done_at.is_some_and(|at| at <= by)
    });
    if deleted && message_gone {
        return Some("deleted");
    }
    let banned =
        banned_at(records, BloatPlan::account_of(&download.device)).is_some_and(|at| at <= by);
    if banned && (message_gone || matches!(code, "scoped_no_channel_access" | "bot_exited")) {
        return Some("downloader_banned");
    }
    let churned = records.offline.iter().any(|period| {
        period.churn.device == download.device
            && period
                .churn
                .down_at
                .is_some_and(|at| at + QUIT_GRACE_MS >= download.at && at <= by)
    });
    if churned && matches!(code, "bot_exited" | "bot_offline") {
        return Some("downloader_churn");
    }
    let settled = error.starts_with("scoped_attachment_wait_ended")
        && error.ends_with("reads not_downloaded");
    if (holder_wait || settled) && holder_reachable_ms(records, download, end) < HOLDER_REACHABLE_MS
    {
        return Some("no_holder");
    }
    None
}

/// A download error's code: `fetch_hung no outcome ...` and
/// `fetch_verify: bot_exited` read `fetch_hung` and `bot_exited`.
fn error_code(error: &str) -> &str {
    let error = error.strip_prefix("fetch_verify: ").unwrap_or(error);
    error.split(' ').next().unwrap_or(error)
}

/// Keep planned deletions, downloader bans/churn and unavailable holders named
/// separately. Every other failed fetch is a product failure and fails the run.
fn record_download_failure(report: &mut BloatReport, records: &Records, download: &DownloadRecord) {
    let error = download.error.as_deref().unwrap_or_default();
    if let Some(why) = expected_failure(records, download) {
        *report
            .downloads_expected
            .entry(format!("{why} ({})", error_code(error)))
            .or_default() += 1;
        return;
    }
    *report
        .downloads_failed
        .entry(error_code(error).to_owned())
        .or_default() += 1;
    report.findings.push(Finding {
        category: "bloat_download_failed".to_owned(),
        hard: true,
        device: Some(download.device.clone()),
        account: None,
        item: Some(download.message.clone()),
        detail: format!("{}: {error}", download.file),
    });
}

#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
#[must_use]
pub fn analyze(bloat: &Bloat, ledger: &Ledger) -> BloatReport {
    let records = bloat.records();
    let plan = &bloat.plan;
    let config = &bloat.config.bloat;
    let mut report = BloatReport {
        profile: config.profile.clone(),
        converged_after_ms: records.converged_after_ms,
        outside_members: records.outside_members.clone(),
        estimate_total: plan.estimate.total_bytes,
        guard: records.guard.clone(),
        read_markers: records.read_markers,
        typing: records.typing,
        ..BloatReport::default()
    };
    let spans = spans(bloat, &records, ledger);
    let deleted: BTreeSet<&str> = records
        .followups
        .iter()
        .filter(|followup| followup.kind == "delete" && followup.ok)
        .map(|followup| followup.message.as_str())
        .collect();

    // Space state.
    let reference = records
        .reference
        .as_ref()
        .and_then(|device| records.digests.get(device));
    report.live_devices = records.digests.len();
    for (device, digest) in &records.digests {
        let differences = reference.map_or_else(
            || vec!["no reference digest".to_owned()],
            |reference| mismatch(digest, reference),
        );
        if differences.is_empty() {
            report.equal_devices += 1;
        } else {
            report.findings.push(Finding {
                category: "bloat_space_state".to_owned(),
                hard: true,
                device: Some(device.clone()),
                account: Some(BloatPlan::account_of(device).to_owned()),
                item: None,
                detail: differences.join("; "),
            });
            report.mismatches.insert(device.clone(), differences);
        }
    }
    if let Some(reference) = reference {
        report.reference_channels = reference["channels"]
            .as_array()
            .cloned()
            .unwrap_or_default();
    }
    if records.converged_after_ms.is_none() {
        report.findings.push(Finding {
            category: "bloat_not_converged".to_owned(),
            hard: true,
            device: None,
            account: None,
            item: None,
            detail: format!(
                "{} of {} live devices showed the owner's Space when the digest rounds ended",
                report.equal_devices, report.live_devices
            ),
        });
    }

    // Actions.
    let outcome = |ok: bool, skipped: &Option<String>, error: &Option<String>| -> String {
        if ok {
            "ok".to_owned()
        } else if let Some(skipped) = skipped {
            format!("skipped:{skipped}")
        } else {
            format!("failed:{}", error.clone().unwrap_or_default())
        }
    };
    for send in records.sends.values() {
        *report
            .sends
            .entry(outcome(send.ok, &send.skipped, &send.error))
            .or_default() += 1;
        report.sent_file_bytes += send.files.iter().map(|file| file.size).sum::<u64>();
    }
    for dm in records.dms.values() {
        *report
            .dms
            .entry(outcome(dm.ok, &dm.skipped, &dm.error))
            .or_default() += 1;
    }
    for followup in &records.followups {
        *report
            .followups
            .entry(format!(
                "{} {}",
                followup.kind,
                outcome(followup.ok, &followup.skipped, &followup.error)
            ))
            .or_default() += 1;
    }
    let mut download_ms = Vec::new();
    for download in &records.downloads {
        if download.ok || download.skipped.is_some() {
            *report
                .downloads
                .entry(outcome(download.ok, &download.skipped, &download.error))
                .or_default() += 1;
        } else {
            record_download_failure(&mut report, &records, download);
        }
        if download.sha_matches == Some(false) {
            report.findings.push(Finding {
                category: "bloat_file_corrupt".to_owned(),
                hard: true,
                device: Some(download.device.clone()),
                account: None,
                item: Some(download.message.clone()),
                detail: format!(
                    "{} fetched with another SHA-256 than its sender's",
                    download.file
                ),
            });
        }
        if let Some(ms) = download.ms.filter(|_| download.ok) {
            download_ms.push(ms.saturating_sub(download.waited_ms.unwrap_or(0)));
        }
    }
    report.download_ms = Percentiles::of(download_ms, 0);
    for action in ledger
        .actions
        .iter()
        .filter(|action| action.kind.starts_with("bloat_"))
    {
        report.action_total += 1;
        if !action.ok {
            *report
                .action_failures
                .entry(format!(
                    "{} {}",
                    action.kind,
                    action.error.clone().unwrap_or_default()
                ))
                .or_default() += 1;
        }
    }
    let failed: u64 = report.action_failures.values().sum();
    if report.action_total > 0 && failed * 100 > report.action_total {
        report.findings.push(Finding {
            category: "bloat_action_failures".to_owned(),
            hard: false,
            device: None,
            account: None,
            item: None,
            detail: format!(
                "{failed} of {} actions failed (over 1%)",
                report.action_total
            ),
        });
    }

    // Disk: live devices at the end, banned devices before they quit.
    for (device, sample) in &records.finals {
        let role = if plan
            .replacements
            .iter()
            .any(|account| account == BloatPlan::account_of(device))
        {
            "replacement"
        } else {
            "live"
        };
        let final_dir = records.final_dirs.get(device).copied().unwrap_or(0);
        report.disk.push(disk_row(sample, role, final_dir));
    }
    for ban in &records.bans {
        for sample in &ban.left {
            let final_dir = records.final_dirs.get(&sample.device).copied().unwrap_or(0);
            report
                .banned_left
                .push(disk_row(sample, "banned", final_dir));
        }
    }
    for row in report.disk.iter().chain(report.banned_left.iter()) {
        for (key, value) in [
            ("total", row.total),
            ("hubRedb", row.hub_redb),
            ("blobsData", row.blobs_data),
            ("messages", row.messages),
            ("keysGrants", row.keys_grants),
            ("governance", row.governance),
            ("indexes", row.indexes),
        ] {
            *report.disk_totals.entry(key.to_owned()).or_default() += value;
        }
    }
    report
        .disk_totals
        .insert("allDataDirs".to_owned(), records.final_dirs.values().sum());

    // Growth: each live sampling round.
    let mut rounds: BTreeMap<u64, Vec<&StoreSample>> = BTreeMap::new();
    for sample in &records.samples {
        // A round's samples land within a few minutes; bucket by minute.
        rounds.entry(sample.at_s / 60).or_default().push(sample);
    }
    for (minute, samples) in rounds {
        let mut totals: Vec<u64> = samples.iter().map(|sample| sample.total).collect();
        report.growth.push(GrowthRow {
            at_s: minute * 60,
            devices: samples.len(),
            total: totals.iter().sum(),
            median: median(&mut totals),
            blobs: samples.iter().map(|sample| sample.part("blobs.data")).sum(),
            messages: samples.iter().map(|sample| sample.stored("messages")).sum(),
            keys_grants: samples
                .iter()
                .map(|sample| sample.stored("keysGrants"))
                .sum(),
            governance: samples
                .iter()
                .map(|sample| sample.stored("governance"))
                .sum(),
            indexes: samples.iter().map(|sample| sample.stored("indexes")).sum(),
        });
    }

    // Bans: their time, when the members saw them, and their cost on the
    // sentinels.
    let mut ban_ms = Vec::new();
    let mut shown_ms = Vec::new();
    let mut shown_never = 0;
    for ban in &records.bans {
        if !ban.ok {
            report.bans_failed += 1;
            continue;
        }
        if let (Some(started), Some(done)) = (ban.started_at, ban.done_at) {
            ban_ms.push(done.saturating_sub(started));
        }
        for shown in ban.shown_on.values() {
            match shown {
                Some(ms) => shown_ms.push(*ms),
                None => shown_never += 1,
            }
        }
    }
    report.ban_ms = Percentiles::of(ban_ms, 0);
    report.ban_shown_ms = Percentiles::of(shown_ms, shown_never);
    if report.bans_failed > 0 {
        report.findings.push(Finding {
            category: "bloat_ban_failed".to_owned(),
            hard: false,
            device: None,
            account: None,
            item: None,
            detail: format!("{} bans failed", report.bans_failed),
        });
    }
    let mut by_sentinel: BTreeMap<&str, Vec<&StoreSample>> = BTreeMap::new();
    for sample in &records.sentinel {
        by_sentinel
            .entry(sample.device.as_str())
            .or_default()
            .push(sample);
    }
    let rows =
        |sample: &StoreSample, table: &str| sample.tables.get(table).map_or(0, |row| row.entries);
    let bytes = |sample: &StoreSample, table: &str| {
        sample
            .tables
            .get(table)
            .map_or(0, |row| row.stored + row.metadata)
    };
    for (device, mut samples) in by_sentinel {
        samples.sort_by_key(|sample| sample.at);
        let own_devices = devices_of(ledger, BloatPlan::account_of(device)).len() as u64;
        let mut grant_rows = Vec::new();
        let mut keys = Vec::new();
        let mut governance = Vec::new();
        let mut operations = Vec::new();
        for pair in samples.windows(2) {
            let (before, after) = (pair[0], pair[1]);
            // Only intervals that hold one ban.
            if before.ban.is_none() {
                continue;
            }
            let grants = |sample: &StoreSample| {
                rows(sample, "room_scoped_key_grants") + rows(sample, "room_scoped_seal_recipients")
            };
            grant_rows.push(grants(after).saturating_sub(grants(before)));
            keys.push(
                after
                    .stored("keysGrants")
                    .saturating_sub(before.stored("keysGrants")),
            );
            governance.push(
                after
                    .stored("governance")
                    .saturating_sub(before.stored("governance")),
            );
            operations.push(
                bytes(after, "room_scoped_durable_operations")
                    .saturating_sub(bytes(before, "room_scoped_durable_operations")),
            );
        }
        if grant_rows.is_empty() {
            continue;
        }
        let mean = |values: &[u64]| values.iter().sum::<u64>() as f64 / values.len().max(1) as f64;
        let bound = GRANT_ROWS_PER_DEVICE_CHANNEL * own_devices * plan.channels as u64;
        let cost = BanCost {
            device: device.to_owned(),
            own_devices,
            intervals: grant_rows.len(),
            grant_rows_mean: mean(&grant_rows),
            grant_rows_max: grant_rows.iter().copied().max().unwrap_or(0),
            grant_rows_bound: bound,
            keys_bytes_mean: mean(&keys),
            governance_bytes_mean: mean(&governance),
            operations_bytes_mean: mean(&operations),
        };
        if device != plan.admin_device && cost.grant_rows_mean > bound as f64 {
            report.findings.push(Finding {
                category: "bloat_grant_rows".to_owned(),
                hard: false,
                device: Some(device.to_owned()),
                account: None,
                item: None,
                detail: format!(
                    "a ban adds {:.1} key grant and seal rows on this member (max {}), over {bound} ({own_devices} own devices x {} channels x {GRANT_ROWS_PER_DEVICE_CHANNEL})",
                    cost.grant_rows_mean, cost.grant_rows_max, plan.channels
                ),
            });
        }
        report.ban_costs.push(cost);
    }

    // Latency per channel and path: every member device of another account
    // than the author's, from the send to its first read.
    let mut by_channel: BTreeMap<String, (Vec<u64>, usize)> = BTreeMap::new();
    let mut by_path: BTreeMap<String, (Vec<u64>, usize)> = BTreeMap::new();
    let end = records.window_ended_at.unwrap_or(u64::MAX);
    for send in records.sends.values().filter(|send| send.ok) {
        let Some(sent) = send.sent_at else { continue };
        let channel = format!("chat-{}", send.channel.unwrap_or(0) + 1);
        for (account, (joined, banned)) in &spans {
            if *account == send.author || *joined > sent {
                continue;
            }
            if banned.is_some_and(|banned| banned < sent + 60_000) {
                continue;
            }
            for device in devices_of(ledger, account) {
                let seen = ledger
                    .seen
                    .get(&(device.clone(), send.nonce.clone()))
                    .copied();
                let path = if ledger.online_throughout(&device, sent, seen) {
                    "online"
                } else {
                    "offline"
                };
                match seen {
                    Some(seen) => {
                        let latency = seen.saturating_sub(sent);
                        by_path.entry(path.to_owned()).or_default().0.push(latency);
                        if path == "online" {
                            by_channel
                                .entry(channel.clone())
                                .or_default()
                                .0
                                .push(latency);
                        }
                    }
                    None if !deleted.contains(send.nonce.as_str()) && sent + 60_000 < end => {
                        by_path.entry(path.to_owned()).or_default().1 += 1;
                        if path == "online" {
                            by_channel.entry(channel.clone()).or_default().1 += 1;
                        }
                    }
                    None => {}
                }
            }
        }
    }
    report.latency_by_channel = by_channel
        .into_iter()
        .map(|(channel, (values, never))| (channel, Percentiles::of(values, never)))
        .collect();
    report.latency_by_path = by_path
        .into_iter()
        .map(|(path, (values, never))| (path, Percentiles::of(values, never)))
        .collect();
    let mut dm_by_path: BTreeMap<String, (Vec<u64>, usize)> = BTreeMap::new();
    for dm in records.dms.values().filter(|dm| dm.ok) {
        let (Some(sent), Some(plan_dm)) = (
            dm.sent_at,
            plan.dms.iter().find(|item| item.nonce == dm.nonce),
        ) else {
            continue;
        };
        for device in devices_of(ledger, &plan_dm.to) {
            let seen = ledger
                .seen
                .get(&(device.clone(), dm.nonce.clone()))
                .copied();
            let path = if ledger.online_throughout(&device, sent, seen) {
                "online"
            } else {
                "offline"
            };
            match seen {
                Some(seen) => dm_by_path
                    .entry(path.to_owned())
                    .or_default()
                    .0
                    .push(seen.saturating_sub(sent)),
                None if sent + 60_000 < end && ledger.online_at(&device, end) => {
                    dm_by_path.entry(path.to_owned()).or_default().1 += 1;
                }
                None => {}
            }
        }
    }
    report.dm_latency_by_path = dm_by_path
        .into_iter()
        .map(|(path, (values, never))| (path, Percentiles::of(values, never)))
        .collect();

    // Catch-up after a return: from the device's ready (or its healed link)
    // to its first read of the last channel message sent while it was away.
    let mut catch_up: BTreeMap<String, (Vec<u64>, usize)> = BTreeMap::new();
    let mut away: Vec<(String, String, u64, u64)> = records
        .offline
        .iter()
        .filter_map(|period| {
            Some((
                period.class.clone(),
                period.churn.device.clone(),
                period.churn.down_at?,
                period.churn.ready_at?,
            ))
        })
        .collect();
    away.extend(records.flaky.iter().filter_map(|drop| {
        Some((
            if drop.rebind { "rebind" } else { "flaky" }.to_owned(),
            drop.device.clone(),
            drop.down_at?,
            drop.healed_at?,
        ))
    }));
    for (class, device, down, back) in away {
        let account = BloatPlan::account_of(&device);
        let missed: Vec<&super::SendRecord> = records
            .sends
            .values()
            .filter(|send| {
                send.ok
                    && send.author != account
                    && send
                        .sent_at
                        .is_some_and(|sent| sent >= down && sent <= back)
                    && !deleted.contains(send.nonce.as_str())
            })
            .collect();
        if missed.is_empty() {
            continue;
        }
        let seen: Vec<Option<u64>> = missed
            .iter()
            .map(|send| {
                ledger
                    .seen
                    .get(&(device.clone(), send.nonce.clone()))
                    .copied()
            })
            .collect();
        let entry = catch_up.entry(class.clone()).or_default();
        if seen.iter().all(Option::is_some) {
            let last = seen.iter().flatten().copied().max().unwrap_or(back);
            entry.0.push(last.saturating_sub(back));
        } else {
            entry.1 += 1;
            *report.catch_up_missing.entry(class).or_default() +=
                seen.iter().filter(|seen| seen.is_none()).count();
        }
    }
    report.catch_up = catch_up
        .into_iter()
        .map(|(class, (values, never))| (class, Percentiles::of(values, never)))
        .collect();

    // Replacements: the join, the history before it, the first new message.
    let history = config.history == "all_retained";
    for ban in records.bans.iter().filter(|ban| ban.ok) {
        let join = &ban.join;
        let device = format!("{}-d1", ban.replacement);
        let mut row = ReplacementRow {
            account: ban.replacement.clone(),
            via: ban.via.clone(),
            join_ms: join
                .joined_at
                .zip(join.started_at)
                .map(|(joined, started)| joined.saturating_sub(started)),
            final_dir: records.final_dirs.get(&device).copied().unwrap_or(0),
            error: join.error.clone(),
            ..ReplacementRow::default()
        };
        if let Some(joined) = join.joined_at {
            let before: Vec<&super::SendRecord> = records
                .sends
                .values()
                .filter(|send| {
                    send.ok
                        && send.sent_at.is_some_and(|sent| sent < joined)
                        && !deleted.contains(send.nonce.as_str())
                })
                .collect();
            let seen: Vec<u64> = before
                .iter()
                .filter_map(|send| {
                    ledger
                        .seen
                        .get(&(device.clone(), send.nonce.clone()))
                        .copied()
                })
                .collect();
            row.received = join
                .received
                .as_ref()
                .map(|received| perf::catch_up_breakdown(joined, received));
            row.history_expected = if history { before.len() } else { 0 };
            row.history_seen = seen.len();
            // Caught up: the first digest showing at least the owner's count
            // in every channel as of the join (the watcher's first reads
            // miss history it pages past, so they only count what it read).
            if history && let Some(caught) = join.caught_up_at {
                row.catch_up_ms = Some(caught.saturating_sub(joined));
                row.bytes_at_catch_up = join
                    .dir_bytes
                    .iter()
                    .find(|(at, _)| *at >= caught)
                    .or_else(|| join.dir_bytes.last())
                    .map(|(_, bytes)| *bytes);
            }
            row.first_new_ms = records
                .sends
                .values()
                .filter(|send| send.ok && send.sent_at.is_some_and(|sent| sent > joined))
                .min_by_key(|send| send.sent_at)
                .and_then(|send| ledger.seen.get(&(device.clone(), send.nonce.clone())))
                .map(|seen| seen.saturating_sub(joined));
            if history
                && row
                    .catch_up_ms
                    .is_none_or(|ms| ms > config.catch_up_deadline_s * 1_000)
            {
                report.findings.push(Finding {
                    category: "bloat_replacement_catch_up".to_owned(),
                    hard: false,
                    device: Some(device.clone()),
                    account: Some(ban.replacement.clone()),
                    item: None,
                    detail: format!(
                        "{} the owner's channel counts as of its join within {} s ({} of its {} earlier messages read)",
                        row.catch_up_ms.map_or_else(
                            || "never showed".to_owned(),
                            |ms| format!("took {:.0} s to show", ms as f64 / 1_000.0)
                        ),
                        config.catch_up_deadline_s,
                        row.history_seen,
                        row.history_expected,
                    ),
                });
            }
        }
        report.replacements.push(row);
    }

    // Current resident count and encrypted record charges.
    report.mailbox_peak_resident_items = records
        .mailbox
        .iter()
        .map(|sample| sample.resident_items)
        .max()
        .unwrap_or(0);
    report.mailbox_peak_record_bytes = records
        .mailbox
        .iter()
        .map(|sample| sample.record_bytes)
        .max()
        .unwrap_or(0);

    // Do a person's other devices fetch the files that person sent? Every
    // stored blob matched by size against the files the device sent and
    // fetched, then against its siblings' sends.
    let mut sent_by: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for send in records
        .sends
        .values()
        .chain(records.dms.values())
        .filter(|send| send.ok)
    {
        if let Some(device) = &send.device {
            sent_by
                .entry(device.clone())
                .or_default()
                .extend(send.files.iter().map(|file| file.size));
        }
    }
    let mut fetched_by: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for download in records.downloads.iter().filter(|download| download.ok) {
        fetched_by
            .entry(download.device.clone())
            .or_default()
            .push(download.size);
    }
    for (device, blobs) in &records.blob_sizes {
        if blobs.is_empty() {
            continue;
        }
        let account = BloatPlan::account_of(device);
        let sent = sent_by.get(device).cloned().unwrap_or_default();
        let mut own: Vec<u64> = sent.clone();
        own.extend(fetched_by.get(device).cloned().unwrap_or_default());
        let siblings: Vec<u64> = sent_by
            .iter()
            .filter(|(other, _)| *other != device && BloatPlan::account_of(other) == account)
            .flat_map(|(_, sizes)| sizes.iter().copied())
            .collect();
        let mut census = BlobCensus {
            device: device.clone(),
            blobs: blobs.len(),
            bytes: blobs.iter().sum(),
            ..BlobCensus::default()
        };
        for blob in blobs {
            if take_match(&mut own, *blob) {
                census.own += 1;
            } else if sent.iter().any(|size| ciphertext_matches(*blob, *size)) {
                census.duplicate_own += 1;
                census.duplicate_bytes += blob;
            } else if siblings.iter().any(|size| ciphertext_matches(*blob, *size)) {
                census.sibling += 1;
                census.sibling_bytes += blob;
            } else {
                census.other += 1;
            }
        }
        report.blob_census.push(census);
    }
    let multi: Vec<&BlobCensus> = report
        .blob_census
        .iter()
        .filter(|census| {
            plan.multi_device
                .iter()
                .any(|account| account == BloatPlan::account_of(&census.device))
        })
        .collect();
    let sibling_blobs: usize = multi.iter().map(|census| census.sibling).sum();
    report.sibling_verdict = if multi.is_empty() {
        "not measured (no multi-device member's blobs were read)".to_owned()
    } else if sibling_blobs == 0 {
        format!(
            "no: the {} devices of multi-device members hold no blob of a file their siblings sent",
            multi.len()
        )
    } else {
        format!(
            "yes: {sibling_blobs} blobs ({}) of files a sibling sent, on {} of {} devices of multi-device members",
            gb(multi.iter().map(|census| census.sibling_bytes).sum()),
            multi.iter().filter(|census| census.sibling > 0).count(),
            multi.len()
        )
    };
    report.paced_send_retries = ledger
        .actions
        .iter()
        .filter(|action| {
            action.kind == "bloat_send"
                && action
                    .retried
                    .iter()
                    .any(|code| code == "scoped_send_paced")
        })
        .count();
    let duplicates: usize = report
        .blob_census
        .iter()
        .map(|census| census.duplicate_own)
        .sum();
    report.duplicate_verdict = format!(
        "{duplicates} blobs ({}) are extra copies of a file their own device sent; {} sends were retried after `scoped_send_paced`",
        gb(report
            .blob_census
            .iter()
            .map(|census| census.duplicate_bytes)
            .sum()),
        report.paced_send_retries
    );
    if duplicates > 0 {
        report.findings.push(Finding {
            category: "bloat_orphan_send_blobs".to_owned(),
            hard: false,
            device: None,
            account: None,
            item: None,
            detail: report.duplicate_verdict.clone(),
        });
    }

    // Disk over the run.
    report.disk_peak_run_dir = records
        .disk
        .iter()
        .map(|sample| sample.run_dir_bytes)
        .max()
        .unwrap_or(0);
    report.disk_min_free = records
        .disk
        .iter()
        .filter_map(|sample| sample.free_bytes)
        .min();
    if !records.guard.is_empty() {
        report.findings.push(Finding {
            category: "bloat_disk_guard".to_owned(),
            hard: false,
            device: None,
            account: None,
            item: None,
            detail: records.guard.join("; "),
        });
    }
    // CPU, write churn and memory over the window: per message, the
    // channel messages and DMs sent in it.
    let messages = records
        .sends
        .values()
        .chain(records.dms.values())
        .filter(|send| send.ok)
        .count() as u64;
    report.perf = perf::analyze(
        &records.perf_start,
        &records.perf_end,
        messages,
        &records.finals,
    );

    // CPU from every angle: per receiving device, every ok message's
    // receivers among the devices read after the window (a channel
    // message's: every other account's; a DM's: its recipient's), and the
    // send burst's delivery to other members' devices.
    let receivers = |account: &str, own: bool| {
        records
            .perf_end
            .keys()
            .filter(|device| (BloatPlan::account_of(device) == account) == own)
            .count() as u64
    };
    let mut deliveries = 0;
    for send in records.sends.values().filter(|send| send.ok) {
        deliveries += receivers(&send.author, false);
    }
    for dm in records.dms.values().filter(|dm| dm.ok) {
        if let Some(plan_dm) = plan.dms.iter().find(|item| item.nonce == dm.nonce) {
            deliveries += receivers(&plan_dm.to, true);
        }
    }
    let mut burst_values = Vec::new();
    let mut burst_never = 0;
    for send in records
        .sends
        .values()
        .filter(|send| send.ok && send.key.starts_with("burst/"))
    {
        let Some(sent) = send.sent_at else { continue };
        for (account, (joined, banned)) in &spans {
            if *account == send.author
                || *joined > sent
                || banned.is_some_and(|banned| banned < sent + 60_000)
            {
                continue;
            }
            for device in devices_of(ledger, account) {
                match ledger.seen.get(&(device.clone(), send.nonce.clone())) {
                    Some(seen) => burst_values.push(seen.saturating_sub(sent)),
                    None if ledger.online_at(&device, end) => burst_never += 1,
                    None => {}
                }
            }
        }
    }
    let burst_latency = Percentiles::of(burst_values, burst_never);
    report.angles = angles::analyze(&angles::Inputs {
        steady_start: &records.perf_start,
        steady_end: &records.perf_end,
        idle_start: &records.idle_start,
        idle_end: &records.idle_end,
        burst_start: &records.burst_start,
        burst_end: &records.burst_end,
        startups: &records.startups,
        spikes: &records.spikes,
        burst: records.burst_started_at.map(|_| {
            (
                config.burst_messages,
                config.burst_s,
                burst_latency.p50_ms,
                burst_latency.p95_ms,
                burst_latency.never,
            )
        }),
        members: plan.members.len() as u64,
        messages,
        deliveries,
    });
    report.pass = report.findings.iter().all(|finding| !finding.hard);
    report
}

fn gb(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let value = bytes as f64 / 1e9;
    if value >= 10.0 {
        format!("{value:.1} GB")
    } else {
        #[allow(clippy::cast_precision_loss)]
        let mb = bytes as f64 / 1e6;
        format!("{mb:.1} MB")
    }
}

fn seconds(ms: Option<u64>) -> String {
    #[allow(clippy::cast_precision_loss)]
    ms.map_or_else(
        || "-".to_owned(),
        |ms| format!("{:.1}s", ms as f64 / 1_000.0),
    )
}

fn percentile_cells(row: &Percentiles) -> String {
    format!(
        "{} | {} | {} | {} | {} | {}",
        row.n,
        seconds(row.p50_ms),
        seconds(row.p95_ms),
        seconds(row.p99_ms),
        seconds(row.max_ms),
        row.never
    )
}

impl BloatReport {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn markdown(&self, plan: &BloatPlan, records: &Records) -> String {
        let mut md = String::new();
        let _ = writeln!(
            md,
            "\n## Bloat ({} profile): {}\n",
            self.profile,
            if self.pass { "PASS" } else { "FAIL" }
        );
        let _ = writeln!(
            md,
            "One Space with {} text channels, {} members and the owner, a ban every minute with a replacement joining; planned {} messages, {} files ({} unique), {} DMs, {} bans. Estimate {} before the run.\n",
            plan.channels,
            plan.members.len(),
            plan.messages.len(),
            plan.estimate.files,
            gb(plan.estimate.unique_attachment_bytes),
            plan.dms.len(),
            plan.bans.len(),
            gb(plan.estimate.total_bytes)
        );
        for note in &plan.notes {
            let _ = writeln!(md, "- plan: {note}");
        }
        let _ = writeln!(
            md,
            "{}\n### Space state\n\n{} of {} live devices show the owner's Space{}.\n",
            self.findings
                .iter()
                .map(|finding| format!(
                    "- {} `{}`{}: {}\n",
                    if finding.hard { "HARD" } else { "soft" },
                    finding.category,
                    finding
                        .device
                        .as_ref()
                        .map(|device| format!(" on `{device}`"))
                        .unwrap_or_default(),
                    finding.detail
                ))
                .collect::<String>(),
            self.equal_devices,
            self.live_devices,
            self.converged_after_ms
                .map(|ms| format!(" ({} after the window)", seconds(Some(ms))))
                .unwrap_or_else(|| ", the rounds ended first".to_owned())
        );
        let _ = writeln!(md, "| channel | messages | by kind |\n|---|---|---|");
        for channel in &self.reference_channels {
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                channel["name"].as_str().unwrap_or_default(),
                channel["messages"],
                channel["byKind"]
            );
        }
        let outside = if self.outside_members.is_empty() {
            "none".to_owned()
        } else {
            self.outside_members
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = writeln!(md, "\nOutside members (ignored by convergence): {outside}");
        for (device, differences) in &self.mismatches {
            let _ = writeln!(md, "- `{device}`: {}", differences.join("; "));
        }
        let _ = writeln!(md, "\n### Actions\n");
        for (title, counts) in [
            ("channel messages", &self.sends),
            ("DMs", &self.dms),
            ("follow-ups", &self.followups),
            ("downloads", &self.downloads),
            (
                "downloads the plan ended (non-fatal)",
                &self.downloads_expected,
            ),
            ("downloads failed", &self.downloads_failed),
        ] {
            let list: Vec<String> = counts
                .iter()
                .map(|(key, count)| format!("{key} {count}"))
                .collect();
            let list = if list.is_empty() {
                "none".to_owned()
            } else {
                list.join(", ")
            };
            let _ = writeln!(md, "- {title}: {list}");
        }
        let _ = writeln!(
            md,
            "- files sent: {}; download time p50 {} p95 {}; typing notices {}, read markers {}",
            gb(self.sent_file_bytes),
            seconds(self.download_ms.p50_ms),
            seconds(self.download_ms.p95_ms),
            self.typing,
            self.read_markers
        );
        let failed: u64 = self.action_failures.values().sum();
        let _ = writeln!(
            md,
            "- executor actions: {}, failed {failed}",
            self.action_total
        );
        let mut failures: Vec<(&String, &u64)> = self.action_failures.iter().collect();
        failures.sort_by(|a, b| b.1.cmp(a.1));
        for (key, count) in failures.into_iter().take(15) {
            let _ = writeln!(md, "  - {key}: {count}");
        }

        let _ = writeln!(
            md,
            "\n### Disk per device\n\nStored bytes by category come from the database's own table statistics; parts are file sizes in the data directory. Totals: {}.\n",
            self.disk_totals
                .iter()
                .map(|(key, value)| format!("{key} {}", gb(*value)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let _ = writeln!(
            md,
            "| device | role | total | hub.redb | blobs | blob db+outboard | messages | attachments idx | keys+grants | governance | indexes | other | fragmented | data dir at end |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
        );
        for row in self.disk.iter().chain(self.banned_left.iter()) {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                row.device,
                row.role,
                gb(row.total),
                gb(row.hub_redb),
                gb(row.blobs_data),
                gb(row.blobs_other),
                gb(row.messages),
                gb(row.attachments),
                gb(row.keys_grants),
                gb(row.governance),
                gb(row.indexes),
                gb(row.other),
                gb(row.fragmented),
                gb(row.final_dir)
            );
        }

        let _ = writeln!(
            md,
            "\n### Growth (live devices, `growth.csv` and `tables.csv` hold every sample)\n\n| minute | devices | total | median device | blobs | messages | keys+grants | governance | indexes |\n|---|---|---|---|---|---|---|---|---|"
        );
        for row in &self.growth {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                row.at_s / 60,
                row.devices,
                gb(row.total),
                gb(row.median),
                gb(row.blobs),
                gb(row.messages),
                gb(row.keys_grants),
                gb(row.governance),
                gb(row.indexes)
            );
        }

        let _ = writeln!(
            md,
            "\n### Bans\n\nBan command on the owner's device: p50 {} p95 {} max {} ({} failed). The sentinel members stopped listing the banned account after p50 {} p95 {} max {} ({} never within 3 min).\n",
            seconds(self.ban_ms.p50_ms),
            seconds(self.ban_ms.p95_ms),
            seconds(self.ban_ms.max_ms),
            self.bans_failed,
            seconds(self.ban_shown_ms.p50_ms),
            seconds(self.ban_shown_ms.p95_ms),
            seconds(self.ban_shown_ms.max_ms),
            self.ban_shown_ms.never
        );
        let _ = writeln!(
            md,
            "Per-ban growth on the sentinels (5 s before each ban to 5 s before the next; the operations table holds the messages of that minute too):\n\n| sentinel | own devices | bans | grant+seal rows/ban (mean, max, bound) | keys+grants bytes/ban | governance bytes/ban | operations bytes/minute |\n|---|---|---|---|---|---|---|"
        );
        for cost in &self.ban_costs {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {:.1}, {}, {} | {:.0} | {:.0} | {:.0} |",
                cost.device,
                cost.own_devices,
                cost.intervals,
                cost.grant_rows_mean,
                cost.grant_rows_max,
                cost.grant_rows_bound,
                cost.keys_bytes_mean,
                cost.governance_bytes_mean,
                cost.operations_bytes_mean
            );
        }
        let _ = writeln!(
            md,
            "\nWhat the banned devices still showed before they quit:\n"
        );
        for ban in &records.bans {
            for (device, digest) in &ban.left_digest {
                let _ = writeln!(
                    md,
                    "- ban {} `{device}`: listed {}, member {}, archived {}",
                    ban.index, digest["listed"], digest["isMember"], digest["archived"]
                );
            }
        }

        let _ = writeln!(
            md,
            "\n### Replacements\n\nCaught up: the first poll (every second for the first 30 s after the join, then every 15 s) at which the replacement showed at least the owner's message count in every channel as of the join (`all_retained` with `all` history; nothing expected under `from_grant`). Earlier messages read: the watcher's first reads of messages sent before the join and not deleted (it pages back only while a page is all new, so this is a lower bound). Received: what its process took of the history until then, ranged history pages and pull answers: the first after the join, the time between pages and their bytes.\n\n| account | via | join | earlier messages read | caught up after | first new message after join | first page after join | pages (history + pull) | per page | received | data dir at catch-up | at end | error |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|"
        );
        for row in &self.replacements {
            let received = row.received.unwrap_or_default();
            let _ = writeln!(
                md,
                "| {} | {} | {} | {}/{} | {} | {} | {} | {} ({} + {}) | {} | {} | {} | {} | {} |",
                row.account,
                row.via,
                seconds(row.join_ms),
                row.history_seen,
                row.history_expected,
                seconds(row.catch_up_ms),
                seconds(row.first_new_ms),
                seconds(received.first_page_ms),
                received.pages,
                received.history_pages,
                received.pull_answers,
                received
                    .ms_per_page
                    .map_or_else(|| "-".to_owned(), |ms| format!("{ms:.0} ms")),
                gb(received.bytes),
                row.bytes_at_catch_up.map_or_else(|| "-".to_owned(), gb),
                gb(row.final_dir),
                row.error.clone().unwrap_or_default()
            );
        }

        let _ = writeln!(
            md,
            "\n### Latency (send to first read)\n\nMember devices of other accounts; `online` ran from the send to the read.\n\n| channel | n | p50 | p95 | p99 | max | never |\n|---|---|---|---|---|---|---|"
        );
        for (channel, row) in &self.latency_by_channel {
            let _ = writeln!(md, "| {channel} | {} |", percentile_cells(row));
        }
        for (path, row) in &self.latency_by_path {
            let _ = writeln!(md, "| all, {path} | {} |", percentile_cells(row));
        }
        for (path, row) in &self.dm_latency_by_path {
            let _ = writeln!(md, "| DMs, {path} | {} |", percentile_cells(row));
        }
        let _ = writeln!(
            md,
            "\nCatch-up after a return (from ready, or the healed link, to the last missed channel message read; `never` counts returns that never showed everything):\n\n| class | n | p50 | p95 | p99 | max | never |\n|---|---|---|---|---|---|---|"
        );
        for (class, row) in &self.catch_up {
            let _ = writeln!(md, "| {class} | {} |", percentile_cells(row));
        }

        let _ = writeln!(md, "\n### Mailbox custody\n");
        if records.mailbox.is_empty() {
            let _ = writeln!(
                md,
                "Not measured: only the run's own mailbox (`--mailbox local`) exposes current custody counters."
            );
        } else {
            let _ = writeln!(
                md,
                "Peak {} resident bodies; peak encrypted record charge {}.\n\n| minute | resident bodies | retained identities | terminal reservation | record charge | control charge |\n|---|---|---|---|---|---|",
                self.mailbox_peak_resident_items,
                gb(self.mailbox_peak_record_bytes)
            );
            let mut last_minute = None;
            for sample in &records.mailbox {
                let minute = sample.at_s / 300;
                if last_minute == Some(minute) {
                    continue;
                }
                last_minute = Some(minute);
                let _ = writeln!(
                    md,
                    "| {} | {} | {} | {} | {} | {} |",
                    sample.at_s / 60,
                    sample.resident_items,
                    sample.retained_identities,
                    gb(sample.terminal_bytes),
                    gb(sample.record_bytes),
                    gb(sample.control_bytes)
                );
            }
        }

        let _ = writeln!(
            md,
            "\n### Open questions\n\n- Do a person's other devices fetch the files that person sent? {}",
            self.sibling_verdict
        );
        let _ = writeln!(
            md,
            "- Extra copies of sent files: {}",
            self.duplicate_verdict
        );
        let _ = writeln!(
            md,
            "\n| device | blobs | bytes | own | extra own copies | siblings' | other |\n|---|---|---|---|---|---|---|"
        );
        for census in &self.blob_census {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} ({}) | {} ({}) | {} |",
                census.device,
                census.blobs,
                gb(census.bytes),
                census.own,
                census.duplicate_own,
                gb(census.duplicate_bytes),
                census.sibling,
                gb(census.sibling_bytes),
                census.other
            );
        }
        let _ = writeln!(
            md,
            "- Ban time under load: the owner's ban command p95 {}, members saw it p95 {} (see Bans).",
            seconds(self.ban_ms.p95_ms),
            seconds(self.ban_shown_ms.p95_ms)
        );
        let _ = writeln!(
            md,
            "\n### Disk over the run\n\nRun directory peak {}, lowest free space {}; the plan estimated {}.",
            gb(self.disk_peak_run_dir),
            self.disk_min_free.map_or_else(|| "-".to_owned(), gb),
            gb(self.estimate_total)
        );
        for note in &self.guard {
            let _ = writeln!(md, "- guard: {note}");
        }
        for note in records.cleanup.iter().take(10) {
            let _ = writeln!(md, "- cleanup: {note}");
        }
        if records.cleanup.len() > 10 {
            let _ = writeln!(md, "- cleanup: {} more", records.cleanup.len() - 10);
        }
        md.push_str(&self.perf.markdown());
        md.push_str(&self.angles.markdown());
        md
    }
}

/// Adds the detailed section. Findings must already have gone through `report::build`.
pub fn attach(
    bloat: &Bloat,
    report: &BloatReport,
    pass: &mut bool,
    json_report: &mut Value,
    markdown: &mut String,
) {
    let section = {
        let records = bloat.records();
        report.markdown(&bloat.plan, &records)
    };
    attach_section(report, &section, pass, json_report, markdown);
}

fn attach_section(
    report: &BloatReport,
    section: &str,
    pass: &mut bool,
    json_report: &mut Value,
    markdown: &mut String,
) {
    if !report.pass && *pass {
        *pass = false;
        json_report["summary"]["verdict"] = json!("FAIL");
        *markdown = markdown.replacen("# Yappers bot swarm: PASS", "# Yappers bot swarm: FAIL", 1);
    }
    json_report["summary"]["bloatVerdict"] = json!(if report.pass { "PASS" } else { "FAIL" });
    json_report["bloat"] = serde_json::to_value(report).unwrap_or(Value::Null);
    match markdown.find("\n## Phases") {
        Some(at) => markdown.insert_str(at, &format!("\n{section}")),
        None => markdown.push_str(section),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_compare_by_channel_and_governance() {
        let reference = json!({
            "isMember": true, "governanceDigest": "g", "members": 3,
            "channels": [
                { "channelId": "c1", "digest": "x", "messages": 5 },
                { "channelId": "c2", "digest": "y", "messages": 2 },
            ],
        });
        assert!(digest_matches(&reference.clone(), Some(&reference)));
        let mut behind = reference.clone();
        behind["channels"][1]["digest"] = json!("z");
        behind["channels"][1]["messages"] = json!(1);
        let differences = mismatch(&behind, &reference);
        assert_eq!(
            differences,
            vec!["channel c2: 1 messages, the owner shows 2"]
        );
        let mut other = reference.clone();
        other["governanceDigest"] = json!("h");
        assert!(!digest_matches(&other, Some(&reference)));
        assert!(!digest_matches(
            &json!({ "error": "offline" }),
            Some(&reference)
        ));
        assert!(!digest_matches(&reference, None));
    }

    /// `a01-d1` sent `m1` at 0 s; `r01-d1` fetched it from 100 s to 700 s.
    fn waited(error: &str) -> (Records, DownloadRecord) {
        let mut records = Records::default();
        records.sends.insert(
            "m1".to_owned(),
            super::super::SendRecord {
                device: Some("a01-d1".to_owned()),
                sent_at: Some(0),
                ok: true,
                ..Default::default()
            },
        );
        let download = DownloadRecord {
            message: "m1".to_owned(),
            file: "m1.jpg".to_owned(),
            device: "r01-d1".to_owned(),
            at: 100_000,
            ms: Some(600_000),
            error: Some(error.to_owned()),
            ..DownloadRecord::default()
        };
        (records, download)
    }

    fn down(device: &str, from_s: u64, to_s: Option<u64>) -> super::super::OfflineRecord {
        super::super::OfflineRecord {
            churn: crate::orch::ledger::ChurnRecord {
                device: device.to_owned(),
                down_at: Some(from_s * 1_000),
                ready_at: to_s.map(|to| to * 1_000),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn ban(account: &str, at_s: u64) -> super::super::BanRecord {
        super::super::BanRecord {
            target: account.to_owned(),
            ok: true,
            done_at: Some(at_s * 1_000),
            ..Default::default()
        }
    }

    const HUNG: &str = "fetch_hung no outcome within 600 s, stuck in space file waits for a holder";

    #[test]
    fn a_wait_with_no_reachable_holder_is_the_plans_doing() {
        // The author was away for the whole wait.
        let (mut records, download) = waited(HUNG);
        records.offline.push(down("a01-d1", 90, Some(800)));
        assert_eq!(expected_failure(&records, &download), Some("no_holder"));
        // Banned 10 s into the wait.
        let (mut records, download) = waited(HUNG);
        records.bans.push(ban("a01", 110));
        assert_eq!(expected_failure(&records, &download), Some("no_holder"));
        // Back for the last 43 s: a holder was there.
        let (mut records, download) = waited(HUNG);
        records.offline.push(down("a01-d1", 90, Some(657)));
        assert_eq!(expected_failure(&records, &download), None);
        // Away, but another member had fetched it before the wait.
        let (mut records, download) = waited(HUNG);
        records.offline.push(down("a01-d1", 90, None));
        records.downloads.push(DownloadRecord {
            message: "m1".to_owned(),
            file: "m1.jpg".to_owned(),
            device: "a02-d1".to_owned(),
            at: 50_000,
            ms: Some(1_000),
            ok: true,
            ..DownloadRecord::default()
        });
        assert_eq!(expected_failure(&records, &download), None);
        // Back, but off its link for all of it but 20 s.
        let settled = "scoped_attachment_wait_ended m1.jpg reads not_downloaded";
        let (mut records, download) = waited(settled);
        records.offline.push(down("a01-d1", 90, Some(400)));
        records.flaky.push(super::super::FlakyRecord {
            device: "a01-d1".to_owned(),
            down_at: Some(420_000),
            healed_at: Some(800_000),
            ..Default::default()
        });
        assert_eq!(expected_failure(&records, &download), Some("no_holder"));
        assert_eq!(holder_reachable_ms(&records, &download, 700_000), 20_000);
        // A wait that settled anything but "not downloaded" is no holder's doing.
        let mut invalid = download.clone();
        invalid.error = Some("scoped_attachment_wait_ended m1.jpg reads invalid".to_owned());
        assert_eq!(expected_failure(&records, &invalid), None);
    }

    #[test]
    fn deletes_bans_and_churn_of_the_downloader_are_the_plans_doing() {
        let (mut records, download) = waited("nonce_not_found no channel message carries m1");
        assert_eq!(expected_failure(&records, &download), None);
        records.followups.push(super::super::FollowupRecord {
            kind: "delete".to_owned(),
            message: "m1".to_owned(),
            ok: true,
            done_at: Some(300_000),
            ..Default::default()
        });
        assert_eq!(expected_failure(&records, &download), Some("deleted"));

        let (mut records, download) = waited("scoped_no_channel_access Scoped(NoChannelAccess)");
        records.bans.push(ban("r01", 800));
        assert_eq!(
            expected_failure(&records, &download),
            None,
            "banned after it failed"
        );
        records.bans[0].done_at = Some(650_000);
        assert_eq!(
            expected_failure(&records, &download),
            Some("downloader_banned")
        );

        let (mut records, download) = waited("fetch_verify: bot_exited");
        assert_eq!(
            expected_failure(&records, &download),
            None,
            "an unplanned exit"
        );
        records.offline.push(down("r01-d1", 700, Some(900)));
        assert_eq!(
            expected_failure(&records, &download),
            Some("downloader_churn")
        );
        // A call that raced a quit begun 20 s before it.
        let (mut records, download) = waited("fetch_verify: bot_offline");
        records.offline.push(down("r01-d1", 80, Some(900)));
        assert_eq!(
            expected_failure(&records, &download),
            Some("downloader_churn")
        );
        // A real failure stays one, whatever else happened to the author.
        let (mut records, download) = waited("message_not_arrived not shown within 120000 ms");
        records.offline.push(down("a01-d1", 90, None));
        assert_eq!(expected_failure(&records, &download), None);
        let (mut records, download) = waited("fetch_hung no outcome within 600 s, stuck in hash");
        records.offline.push(down("a01-d1", 90, None));
        assert_eq!(expected_failure(&records, &download), None);
        // ... and whatever happened to its message or its downloader.
        records.followups.push(super::super::FollowupRecord {
            kind: "delete".to_owned(),
            message: "m1".to_owned(),
            ok: true,
            done_at: Some(300_000),
            ..Default::default()
        });
        assert_eq!(expected_failure(&records, &download), None, "deleted");
        records.bans.push(ban("r01", 650));
        assert_eq!(expected_failure(&records, &download), None, "banned");
        assert_eq!(error_code("fetch_verify: bot_exited"), "bot_exited");
        assert_eq!(error_code(HUNG), "fetch_hung");
    }

    #[test]
    fn unexpected_download_failures_are_hard() {
        for error in [HUNG, "fetch_hung no outcome within 600 s, stuck in hash"] {
            let (records, download) = waited(error);
            let mut report = BloatReport::default();
            record_download_failure(&mut report, &records, &download);
            assert_eq!(report.downloads_failed["fetch_hung"], 1);
            assert!(report.downloads_expected.is_empty());
            assert_eq!(report.findings.len(), 1);
            let finding = &report.findings[0];
            assert!(finding.hard);
            assert_eq!(finding.category, "bloat_download_failed");
            assert_eq!(finding.device.as_deref(), Some("r01-d1"));
            assert_eq!(finding.item.as_deref(), Some("m1"));
        }
    }

    #[test]
    fn planned_download_failures_stay_named_and_nonfatal() {
        for (error, why) in [
            (HUNG, "no_holder"),
            ("nonce_not_found no channel message carries m1", "deleted"),
            ("scoped_no_channel_access", "downloader_banned"),
            ("fetch_verify: bot_exited", "downloader_churn"),
        ] {
            let (mut records, download) = waited(error);
            match why {
                "no_holder" => records.offline.push(down("a01-d1", 90, Some(800))),
                "deleted" => records.followups.push(super::super::FollowupRecord {
                    kind: "delete".into(),
                    message: "m1".into(),
                    ok: true,
                    done_at: Some(300_000),
                    ..Default::default()
                }),
                "downloader_banned" => records.bans.push(ban("r01", 650)),
                "downloader_churn" => records.offline.push(down("r01-d1", 700, Some(900))),
                _ => unreachable!(),
            }
            let mut report = BloatReport::default();
            record_download_failure(&mut report, &records, &download);
            assert_eq!(
                report.downloads_expected[&format!("{why} ({})", error_code(error))],
                1
            );
            assert!(report.downloads_failed.is_empty());
            assert!(report.findings.is_empty(), "{why} must not fail the run");
        }
    }

    fn finding(category: &str, hard: bool) -> Finding {
        Finding {
            category: category.into(),
            hard,
            device: None,
            account: None,
            item: None,
            detail: "report fixture".into(),
        }
    }

    fn assembled_report(existing: Vec<Finding>, findings: Vec<Finding>) -> (bool, Value, String) {
        use crate::orch::{plan, report, verify::Verification, voice::VoiceReport};
        let config = crate::config::Config::smoke();
        let plan = plan::generate(&config);
        let verification = Verification {
            findings: existing,
            ..Verification::default()
        };
        let bloat = BloatReport {
            pass: findings.iter().all(|finding| !finding.hard),
            findings,
            ..BloatReport::default()
        };
        let (mut pass, mut json, mut markdown) = report::build(&report::ReportInput {
            config: &config,
            plan: &plan,
            ledger: &Ledger::default(),
            verification: &verification,
            resources: &BTreeMap::new(),
            converged_after_ms: Some(0),
            convergence_rounds: 1,
            run_id: "bloat-report-test",
            interrupted: false,
            extra_findings: &bloat.findings,
            warnings: &[],
            voice: &VoiceReport::default(),
            hosts: None,
        });
        attach_section(
            &bloat,
            "## Bloat fixture\n",
            &mut pass,
            &mut json,
            &mut markdown,
        );
        (pass, json, markdown)
    }

    #[test]
    fn bloat_findings_share_totals_categories_and_table_without_double_counting() {
        let (pass, json, markdown) = assembled_report(
            vec![finding("shared", false)],
            vec![
                finding("bloat_download_failed", true),
                finding("shared", true),
                finding("bloat_action_failures", false),
            ],
        );
        assert!(!pass);
        assert_eq!(json["summary"]["verdict"], "FAIL");
        assert_eq!(json["summary"]["bloatVerdict"], "FAIL");
        assert_eq!(json["summary"]["hardFindings"], 2);
        assert_eq!(json["summary"]["softFindings"], 2);
        assert_eq!(json["findings"].as_array().unwrap().len(), 4);
        assert_eq!(
            json["findingCategories"],
            json!({
                "shared": [2, true], "bloat_download_failed": [1, true],
                "bloat_action_failures": [1, false],
            })
        );
        assert!(markdown.contains(&crate::orch::report::findings_line(2, 2)));
        for row in [
            "| shared | 2 | yes |",
            "| bloat_download_failed | 1 | yes |",
            "| bloat_action_failures | 1 | no |",
        ] {
            assert_eq!(markdown.matches(row).count(), 1);
        }
    }

    #[test]
    fn soft_bloat_findings_populate_an_empty_summary_and_preserve_existing_failure() {
        for existing_hard in [false, true] {
            let existing = if existing_hard {
                vec![finding("existing", true)]
            } else {
                Vec::new()
            };
            let (pass, json, markdown) =
                assembled_report(existing, vec![finding("bloat_action_failures", false)]);
            assert_eq!(pass, !existing_hard);
            assert_eq!(json["summary"]["bloatVerdict"], "PASS");
            assert_eq!(
                json["summary"]["verdict"],
                if existing_hard { "FAIL" } else { "PASS" }
            );
            assert_eq!(json["summary"]["hardFindings"], u64::from(existing_hard));
            assert_eq!(json["summary"]["softFindings"], 1);
            assert_eq!(
                json["findingCategories"]["bloat_action_failures"],
                json!([1, false])
            );
            assert_eq!(
                markdown
                    .matches("| bloat_action_failures | 1 | no |")
                    .count(),
                1
            );
            assert!(!markdown.contains("## Findings by category\n\nNone."));
        }
    }

    #[test]
    fn percentiles_rank_up() {
        let row = Percentiles::of(vec![5, 1, 3, 2, 4], 2);
        assert_eq!(row.n, 5);
        assert_eq!(row.p50_ms, Some(3));
        assert_eq!(row.p95_ms, Some(5));
        assert_eq!(row.max_ms, Some(5));
        assert_eq!(row.never, 2);
        assert_eq!(Percentiles::of(Vec::new(), 0).p50_ms, None);
    }
}

/// Optional regression gate over the already collected samples; no extra load or waits.
pub fn budgets(
    report: &mut BloatReport,
    config: &crate::config::BloatConfig,
    resources: &BTreeMap<String, super::super::resources::DeviceResources>,
) {
    let rss = (!resources.is_empty() && resources.values().all(|r| r.samples > 0)).then(|| {
        resources
            .values()
            .map(|r| r.peak_rss_bytes)
            .max()
            .unwrap_or(0)
    });
    let store = report
        .disk
        .iter()
        .chain(&report.banned_left)
        .map(|d| d.total)
        .max();
    let writes = (!report.perf.write_churn.is_empty() && report.perf.messages > 0).then(|| {
        report
            .perf
            .write_churn
            .iter()
            .map(|r| u128::from(r.bytes))
            .sum::<u128>()
            .div_ceil(u128::from(report.perf.messages))
    });
    for (metric, value, budget) in [
        ("peak_rss", rss.map(u128::from), config.max_rss_bytes),
        (
            "settled_store",
            store.map(u128::from),
            config.max_store_bytes,
        ),
        (
            "write_bytes_per_message",
            writes,
            config.max_write_bytes_per_message,
        ),
    ] {
        if !within_budget(value, budget) {
            report.findings.push(Finding {
                category: format!("bloat_budget_{metric}"),
                hard: true,
                device: None,
                account: None,
                item: None,
                detail: format!(
                    "observed {value:?}, budget {budget:?}; absent measurements or budgets fail"
                ),
            });
        }
    }
    report.pass = report.findings.iter().all(|f| !f.hard);
}
fn within_budget(value: Option<u128>, budget: Option<u64>) -> bool {
    matches!((value,budget),(Some(value),Some(budget)) if value<=u128::from(budget))
}
#[cfg(test)]
mod budget_tests {
    #[test]
    fn missing_samples_and_over_budget_fail() {
        assert!(super::within_budget(Some(10), Some(10)));
        assert!(!super::within_budget(Some(11), Some(10)));
        assert!(!super::within_budget(None, Some(10)));
        assert!(!super::within_budget(Some(10), None));
    }
}
