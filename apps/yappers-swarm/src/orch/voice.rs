//! Voice verification: who was in which voice channel (the ledger's
//! segments) against what member devices listed (the census), and what each
//! listener received from its channel's speaker while both were in the
//! channel (each bot's `voice.jsonl`, written by the synthetic audio backend
//! beside the real media handle).
//!
//! Per listener window -- a listener's stay in a channel overlapping the
//! speaker's, minus `join_grace_ms` at the start and a second at the end:
//!
//! - **expected**: voiced frames the speaker's media queued in the window;
//! - **received / lost / late**: the listener session's receive totals, which
//!   the voice engine sums from the transport's receiver reports (frames
//!   counted by sequence number: received, missing, arrived too late to play);
//!   received also holds the quiet frames the encoder sends before DTX;
//! - **heard**: loud frames the listener's playout mix gave out (voiced
//!   frames decoded, FEC-recovered or concealed);
//! - **loss**: the larger of lost / (received + lost) and the shortfall of
//!   heard against expected beyond a few frames of edge skew;
//! - **longest gap**: between two loud played frames (the signal pauses
//!   400 ms every 2 s by design; the excess over that is the loss you hear);
//! - **latency**: a played burst onset minus the speaker's burst start on
//!   the bot's own clock (remote hosts keep their skew; the report records
//!   each host's offset), mouth to ear including the jitter buffer;
//! - **path**: the listener's voice link to the speaker's device, as the
//!   census saw it (`connected:direct`, `connected:relayed`, ...).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::{
    ledger::{Ledger, VoiceSegment},
    verify::Finding,
};
use crate::config::Config;

/// The signal pauses this long between bursts (synthetic backend).
const DESIGNED_PAUSE_MS: u64 = 400;
/// Receive totals advance once per receiver report (500 ms): the shortfall
/// against the speaker's count tolerates this many frames.
const REPORT_TOLERANCE_FRAMES: u64 = 50;
/// Heard against expected: both counters are read every 200 ms on two
/// machines' threads, and playout trails capture by the mouth-to-ear delay.
const HEARD_TOLERANCE_FRAMES: u64 = 25;
/// A heard onset matches a burst started at most this long before.
const ONSET_MATCH_MS: u64 = 1_800;

/// One line of a bot's `voice.jsonl` (see `swarm_hooks::SyntheticVoice`);
/// every field is read by tooling over `voice.json`, not all by the verdict.
#[derive(Clone, Debug, Default, Deserialize)]
#[allow(dead_code)]
pub struct StatLine {
    pub t: u64,
    pub pid: u32,
    pub s: u64,
    #[serde(default)]
    pub spk: bool,
    pub sent: u64,
    #[serde(default)]
    pub drop: u64,
    #[serde(default, rename = "mut")]
    pub muted: u64,
    pub rx: u64,
    pub lost: u64,
    pub late: u64,
    #[serde(default)]
    pub jit: u64,
    #[serde(default)]
    pub play: u64,
    #[serde(default)]
    pub loud: u64,
    #[serde(default)]
    pub gap: u64,
    #[serde(default)]
    pub on: Vec<u64>,
    #[serde(default)]
    pub seg: Vec<u64>,
    #[serde(default)]
    pub end: bool,
}

/// Every device's stats lines, in time order.
#[must_use]
pub fn load_stats(
    bots_dir: &Path,
    hosts_dir: &Path,
    devices: &[String],
    clock_offsets: &BTreeMap<String, i64>,
) -> BTreeMap<String, Vec<StatLine>> {
    let mut stats = BTreeMap::new();
    for device in devices {
        let offset = clock_offsets.get(device).copied().unwrap_or(0);
        let local = bots_dir.join(device).join("work").join("voice.jsonl");
        let path = if local.is_file() {
            local
        } else {
            let Some(collected) = std::fs::read_dir(hosts_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|host| host.path().join(device).join("work").join("voice.jsonl"))
                .find(|path| path.is_file())
            else {
                continue;
            };
            collected
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut lines: Vec<StatLine> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        for line in &mut lines {
            line.t = super::hosts::to_local_ms(line.t, offset);
            for onset in &mut line.on {
                *onset = super::hosts::to_local_ms(*onset, offset);
            }
            for start in &mut line.seg {
                *start = super::hosts::to_local_ms(*start, offset);
            }
        }
        lines.sort_by_key(|line| line.t);
        stats.insert(device.clone(), lines);
    }
    stats
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceWindow {
    pub listener: String,
    pub speaker: String,
    pub space: String,
    pub channel: String,
    pub start: u64,
    pub end: u64,
    pub seconds: f64,
    pub expected: u64,
    pub received: u64,
    pub lost: u64,
    pub late: u64,
    /// Loud (voiced) frames the listener's playout gave out.
    pub heard: u64,
    pub loss_pct: f64,
    pub transport_loss_pct: f64,
    pub shortfall_pct: f64,
    pub longest_gap_ms: u64,
    pub excess_gap_ms: u64,
    pub latency_samples: usize,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub latency_max_ms: Option<u64>,
    pub max_jitter_ms: u64,
    pub path: String,
    /// `ok`, `fail`, `warn` or `skipped`.
    pub verdict: String,
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MembershipMismatch {
    pub observer: String,
    pub space: String,
    pub channel: String,
    pub device: String,
    /// `missing` (in the channel, not listed) or `extra` (listed, not in).
    pub kind: String,
    pub first_at: u64,
    pub last_at: u64,
    pub count: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceReport {
    pub segments: Vec<VoiceSegment>,
    pub windows: Vec<VoiceWindow>,
    pub mismatches: Vec<MembershipMismatch>,
    pub census_rounds: usize,
    pub census_errors: usize,
    /// Failed census reads by `(observer, error)`: count.
    pub census_error_kinds: BTreeMap<String, usize>,
    /// `(kind, path, ms)` samples for the latency table: `voice_join`
    /// (command), `voice_seen` (first listed by another member device),
    /// `voice_first_audio` (a listener's first received frame),
    /// `voice_mouth_to_ear` (per window median).
    pub latencies: Vec<(String, String, u64)>,
    pub after_leave: Vec<String>,
    /// `observer device at`: a census within `missed_change_s` of a change
    /// the observer was down for, still showing the old state (not judged).
    pub missed_change_lags: Vec<String>,
    /// Censuses read on an observer that was down or had come back less
    /// than `membership_converge_s` before (not judged).
    pub restarting_censuses: usize,
}

fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (percent * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

/// The last line at or before `at` in the same media session as `like`.
fn value_at(lines: &[StatLine], at: u64, session: (u32, u64)) -> Option<&StatLine> {
    lines
        .iter()
        .filter(|line| (line.pid, line.s) == session && line.t <= at)
        .next_back()
}

fn finding(category: &str, hard: bool, device: &str, detail: String) -> Finding {
    Finding {
        category: category.to_owned(),
        hard,
        device: Some(device.to_owned()),
        account: None,
        item: None,
        detail,
    }
}

/// Analyzes the voice window; `now` ends segments still open.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn analyze(
    config: &Config,
    ledger: &Ledger,
    stats: &BTreeMap<String, Vec<StatLine>>,
    now: u64,
) -> (VoiceReport, Vec<Finding>) {
    let voice = &config.voice;
    let mut report = VoiceReport {
        segments: ledger.voice.clone(),
        census_rounds: ledger.voice_census.len(),
        census_errors: ledger
            .voice_census
            .iter()
            .filter(|census| census.error.is_some())
            .count(),
        ..VoiceReport::default()
    };
    for census in &ledger.voice_census {
        if let Some(error) = &census.error {
            *report
                .census_error_kinds
                .entry(format!("{} {error}", census.observer))
                .or_default() += 1;
        }
    }
    let mut findings = Vec::new();
    let segments = &ledger.voice;
    let end_of = |segment: &VoiceSegment| segment.left_at.unwrap_or(now);

    // Joins and leaves.
    for segment in segments {
        if let Some(error) = &segment.join_error {
            // A device that never listed the Space could not have offered the
            // join; the Space's slow arrival there is the finding, not the
            // refused join.
            let (category, hard, why) = if segment.space_listed_after_ms.is_none() {
                (
                    "voice_space_not_listed",
                    false,
                    " (the device still did not list the Space as joined after 120 s)",
                )
            } else {
                ("voice_join_failed", true, "")
            };
            findings.push(finding(
                category,
                hard,
                &segment.device,
                format!(
                    "{} {} into {}/{}: {error}{why}",
                    segment.role, segment.session, segment.space, segment.channel
                ),
            ));
        }
        if let Some(error) = &segment.leave_error {
            findings.push(finding(
                "voice_leave_failed",
                true,
                &segment.device,
                format!(
                    "{} {} from {}/{}: {error}",
                    segment.role, segment.session, segment.space, segment.channel
                ),
            ));
        }
        if let Some(joined) = segment.joined_at {
            report.latencies.push((
                "voice_join".to_owned(),
                if segment.by_switch { "switch" } else { "join" }.to_owned(),
                joined.saturating_sub(segment.join_started_at),
            ));
        }
    }

    // Membership: every census against who was really in the channel. An
    // observer that was down within `converge` of a change gets
    // `missed_change_s` for it instead.
    let converge = voice.membership_converge_s * 1_000;
    let missed = voice.missed_change_s.max(voice.membership_converge_s) * 1_000;
    let was_down_near = |observer: &str, change: u64| {
        ledger.churn.iter().any(|churn| {
            churn.device == observer
                && churn.down_at.is_some_and(|down| down <= change + converge)
                && churn
                    .ready_at
                    .is_none_or(|ready| ready + converge >= change)
        })
    };
    // An observer that was itself down, or came back less than `converge`
    // ago, has not had the time any change gets: its sessions and the voice
    // state reach it after its start, so that census is not judged.
    let restarting = |observer: &str, at: u64| {
        ledger.churn.iter().any(|churn| {
            churn.device == observer
                && churn.down_at.is_some_and(|down| down <= at)
                && churn.ready_at.is_none_or(|ready| at < ready + converge)
        })
    };
    let mut mismatches: BTreeMap<(String, String, String, String), MembershipMismatch> =
        BTreeMap::new();
    for census in ledger
        .voice_census
        .iter()
        .filter(|census| census.error.is_none())
    {
        let at = census.at;
        if restarting(&census.observer, at) {
            report.restarting_censuses += 1;
            continue;
        }
        let in_channel: Vec<&VoiceSegment> = segments
            .iter()
            .filter(|segment| segment.space == census.space && segment.channel == census.channel)
            .collect();
        let mut truth = BTreeSet::new();
        let mut uncertain = BTreeSet::new();
        // Device id -> really in the channel now, for changes this observer
        // may still lag because it was down around them.
        let mut lagging: BTreeMap<String, bool> = BTreeMap::new();
        for segment in &in_channel {
            let Some(device) = &segment.device_id else {
                continue;
            };
            let near = |change: u64| at.abs_diff(change) < converge;
            let missed_it = |change: u64| {
                at >= change && at - change < missed && was_down_near(&census.observer, change)
            };
            match segment.joined_at {
                Some(joined) => {
                    let left = segment.left_at;
                    let inside = joined <= at && left.is_none_or(|left| at <= left);
                    if near(joined)
                        || left.is_some_and(near)
                        || (segment.join_started_at <= at && at < joined)
                    {
                        uncertain.insert(device.clone());
                    } else if missed_it(joined) || left.is_some_and(missed_it) {
                        lagging.insert(device.clone(), inside);
                    } else if inside {
                        truth.insert(device.clone());
                    }
                }
                None => {
                    // A failed join may show for a while.
                    if near(segment.join_started_at) {
                        uncertain.insert(device.clone());
                    }
                }
            }
        }
        let listed: BTreeSet<String> = census.devices.iter().cloned().collect();
        for (device, inside) in &lagging {
            if listed.contains(device) != *inside {
                report
                    .missed_change_lags
                    .push(format!("{} {} {at}", census.observer, device));
            }
        }
        for (kind, devices) in [
            (
                "missing",
                truth.difference(&listed).cloned().collect::<Vec<_>>(),
            ),
            (
                "extra",
                listed.difference(&truth).cloned().collect::<Vec<_>>(),
            ),
        ] {
            for device in devices {
                if uncertain.contains(&device) || lagging.contains_key(&device) {
                    continue;
                }
                let key = (
                    census.observer.clone(),
                    census.channel.clone(),
                    device.clone(),
                    kind.to_owned(),
                );
                let entry = mismatches.entry(key).or_insert_with(|| MembershipMismatch {
                    observer: census.observer.clone(),
                    space: census.space.clone(),
                    channel: census.channel.clone(),
                    device: device.clone(),
                    kind: kind.to_owned(),
                    first_at: at,
                    last_at: at,
                    count: 0,
                });
                entry.last_at = at;
                entry.count += 1;
            }
        }
    }
    for mismatch in mismatches.values() {
        let who = segments
            .iter()
            .find(|segment| segment.device_id.as_deref() == Some(mismatch.device.as_str()))
            .map_or_else(
                || mismatch.device.chars().take(12).collect(),
                |segment| segment.device.clone(),
            );
        findings.push(finding(
            "voice_membership_mismatch",
            true,
            &mismatch.observer,
            format!(
                "{}/{}: {who} {} on {} censuses from {} to {} (more than {}s after any change)",
                mismatch.space,
                mismatch.channel,
                mismatch.kind,
                mismatch.count,
                mismatch.first_at,
                mismatch.last_at,
                voice.membership_converge_s
            ),
        ));
    }
    report.mismatches = mismatches.into_values().collect();

    // First listed by another member device.
    for segment in segments {
        let (Some(joined), Some(device)) = (segment.joined_at, &segment.device_id) else {
            continue;
        };
        let seen = ledger
            .voice_census
            .iter()
            .filter(|census| {
                census.space == segment.space
                    && census.channel == segment.channel
                    && census.observer != segment.device
                    && census.at >= joined
                    && census.at <= end_of(segment)
                    && census.devices.contains(device)
            })
            .map(|census| census.at)
            .min();
        if let Some(seen) = seen {
            report.latencies.push((
                "voice_seen".to_owned(),
                "member".to_owned(),
                seen.saturating_sub(joined),
            ));
        }
    }

    // Speakers send.
    let grace = voice.join_grace_ms;
    for speaker in segments.iter().filter(|segment| segment.role == "speaker") {
        let Some(joined) = speaker.joined_at else {
            continue;
        };
        let (start, end) = (joined + grace, end_of(speaker).saturating_sub(1_000));
        if end <= start {
            continue;
        }
        let lines = stats
            .get(&speaker.device)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let Some(first) = lines.iter().find(|line| line.t >= start) else {
            findings.push(finding(
                "voice_speaker_not_sending",
                true,
                &speaker.device,
                format!(
                    "{}/{}: no audio stats from the speaker",
                    speaker.space, speaker.channel
                ),
            ));
            continue;
        };
        let session = (first.pid, first.s);
        let sent =
            value_at(lines, end, session).map_or(0, |line| line.sent.saturating_sub(first.sent));
        // Half the voiced frames a clean stay queues.
        let floor = (end - start) / 20 * 80 / 100 / 2;
        if sent < floor {
            findings.push(finding(
                "voice_speaker_not_sending",
                true,
                &speaker.device,
                format!(
                    "{}/{}: the speaker's media queued {sent} voiced frames in {}s",
                    speaker.space,
                    speaker.channel,
                    (end - start) / 1_000
                ),
            ));
        }
    }

    // Listener windows.
    for listener in segments.iter().filter(|segment| segment.role == "listener") {
        let Some(listener_joined) = listener.joined_at else {
            continue;
        };
        let listener_end = end_of(listener);
        let lines = stats
            .get(&listener.device)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // First audio.
        if let Some(first) = lines.iter().find(|line| line.t >= listener_joined)
            && let Some(heard) = lines.iter().find(|line| {
                line.t > first.t && (line.pid, line.s) == (first.pid, first.s) && line.rx > first.rx
            })
        {
            report.latencies.push((
                "voice_first_audio".to_owned(),
                "listener".to_owned(),
                heard.t.saturating_sub(listener_joined),
            ));
        }
        // Stops receiving after a leave.
        if listener.ended_by == "leave"
            && let Some(left) = listener.left_at
            && let Some(before) = lines.iter().filter(|line| line.t <= left).next_back()
        {
            let session = (before.pid, before.s);
            let after: Vec<&StatLine> = lines
                .iter()
                .filter(|line| (line.pid, line.s) == session && line.t > left + 3_000)
                .collect();
            if after
                .iter()
                .any(|line| !line.end || line.rx > before.rx + REPORT_TOLERANCE_FRAMES)
            {
                let detail = format!(
                    "{}/{}: media still ran {} ms after leaving (received {} more frames)",
                    listener.space,
                    listener.channel,
                    after.last().map_or(0, |line| line.t.saturating_sub(left)),
                    after
                        .last()
                        .map_or(0, |line| line.rx.saturating_sub(before.rx))
                );
                report
                    .after_leave
                    .push(format!("{}: {detail}", listener.device));
                findings.push(finding(
                    "voice_receives_after_leave",
                    true,
                    &listener.device,
                    detail,
                ));
            }
        }
        for speaker in segments.iter().filter(|segment| {
            segment.role == "speaker"
                && segment.space == listener.space
                && segment.channel == listener.channel
        }) {
            let Some(speaker_joined) = speaker.joined_at else {
                continue;
            };
            let start = listener_joined.max(speaker_joined) + grace;
            let end = listener_end.min(end_of(speaker)).saturating_sub(1_000);
            let mut window = VoiceWindow {
                listener: listener.device.clone(),
                speaker: speaker.device.clone(),
                space: listener.space.clone(),
                channel: listener.channel.clone(),
                start,
                end,
                ..VoiceWindow::default()
            };
            if end <= start || end - start < voice.min_window_s * 1_000 {
                window.verdict = "skipped".to_owned();
                window.note = "shorter than the minimum window".to_owned();
                report.windows.push(window);
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            {
                window.seconds = (end - start) as f64 / 1_000.0;
            }
            let in_window: Vec<&StatLine> = lines
                .iter()
                .filter(|line| line.t >= start && line.t <= end)
                .collect();
            let Some(first) = in_window.first().copied() else {
                window.verdict = "fail".to_owned();
                window.note = "no audio stats from the listener".to_owned();
                findings.push(finding(
                    "voice_window_silent",
                    true,
                    &listener.device,
                    format!(
                        "{}/{} from {}: no audio stats at all",
                        listener.space, listener.channel, speaker.device
                    ),
                ));
                report.windows.push(window);
                continue;
            };
            let session = (first.pid, first.s);
            let last = in_window
                .iter()
                .copied()
                .filter(|line| (line.pid, line.s) == session)
                .next_back()
                .unwrap_or(first);
            window.received = last.rx.saturating_sub(first.rx);
            window.lost = last.lost.saturating_sub(first.lost);
            window.late = last.late.saturating_sub(first.late);
            window.heard = last.loud.saturating_sub(first.loud);
            window.max_jitter_ms = in_window.iter().map(|line| line.jit).max().unwrap_or(0);
            window.longest_gap_ms = in_window
                .iter()
                .filter(|line| line.t > first.t && (line.pid, line.s) == session)
                .map(|line| line.gap)
                .max()
                .unwrap_or(0);
            window.excess_gap_ms = window.longest_gap_ms.saturating_sub(DESIGNED_PAUSE_MS);
            let speaker_lines = stats
                .get(&speaker.device)
                .map(Vec::as_slice)
                .unwrap_or_default();
            if let Some(speaker_first) = speaker_lines
                .iter()
                .filter(|line| line.t <= first.t)
                .next_back()
            {
                let speaker_session = (speaker_first.pid, speaker_first.s);
                window.expected = value_at(speaker_lines, last.t, speaker_session)
                    .map_or(0, |line| line.sent.saturating_sub(speaker_first.sent));
            }
            // Latency: heard onsets against the speaker's burst starts.
            let onsets: Vec<u64> = in_window
                .iter()
                .filter(|line| (line.pid, line.s) == session)
                .flat_map(|line| line.on.iter().copied())
                .collect();
            let starts: Vec<u64> = speaker_lines
                .iter()
                .filter(|line| line.t + ONSET_MATCH_MS >= start && line.t <= end + ONSET_MATCH_MS)
                .flat_map(|line| line.seg.iter().copied())
                .collect();
            let mut latencies: Vec<u64> = onsets
                .iter()
                .filter_map(|onset| {
                    starts
                        .iter()
                        .filter(|begun| **begun <= *onset && onset - **begun <= ONSET_MATCH_MS)
                        .max()
                        .map(|begun| onset - begun)
                })
                .collect();
            latencies.sort_unstable();
            window.latency_samples = latencies.len();
            window.latency_p50_ms = percentile(&latencies, 50);
            window.latency_p95_ms = percentile(&latencies, 95);
            window.latency_max_ms = latencies.last().copied();
            if let Some(median) = window.latency_p50_ms {
                report.latencies.push((
                    "voice_mouth_to_ear".to_owned(),
                    "p50 per window".to_owned(),
                    median,
                ));
            }
            // Path: the listener's link to the speaker's device.
            let mut paths: BTreeMap<String, usize> = BTreeMap::new();
            if let Some(speaker_id) = &speaker.device_id {
                for census in ledger.voice_census.iter().filter(|census| {
                    census.observer == listener.device
                        && census.channel == listener.channel
                        && census.at >= start
                        && census.at <= end
                }) {
                    if let Some(link) = census.links.get(speaker_id) {
                        *paths.entry(link.clone()).or_default() += 1;
                    }
                }
            }
            window.path = paths
                .iter()
                .max_by_key(|(_, count)| **count)
                .map_or_else(|| "unobserved".to_owned(), |(path, _)| path.clone());
            #[allow(clippy::cast_precision_loss)]
            {
                let heard = window.received + window.lost;
                window.transport_loss_pct = if heard == 0 {
                    0.0
                } else {
                    window.lost as f64 * 100.0 / heard as f64
                };
                window.shortfall_pct = if window.expected == 0 {
                    0.0
                } else {
                    window
                        .expected
                        .saturating_sub(window.heard + HEARD_TOLERANCE_FRAMES)
                        as f64
                        * 100.0
                        / window.expected as f64
                };
            }
            window.loss_pct = window.transport_loss_pct.max(window.shortfall_pct);
            let relayed = window.path.contains("relay");
            let threshold = if relayed {
                voice.max_loss_pct_relay
            } else {
                voice.max_loss_pct_direct
            };
            if window.expected >= REPORT_TOLERANCE_FRAMES && window.received == 0 {
                window.verdict = "fail".to_owned();
                window.note = "nothing received".to_owned();
                findings.push(finding(
                    "voice_window_silent",
                    true,
                    &listener.device,
                    format!(
                        "{}/{} from {}: {} frames expected over {:.0}s, none received (path {})",
                        listener.space,
                        listener.channel,
                        speaker.device,
                        window.expected,
                        window.seconds,
                        window.path
                    ),
                ));
            } else if window.loss_pct > threshold {
                let hard = !relayed || voice.fail_on_relay_loss;
                window.verdict = if hard { "fail" } else { "warn" }.to_owned();
                window.note = format!("loss above {threshold}%");
                findings.push(finding(
                    "voice_loss",
                    hard,
                    &listener.device,
                    format!(
                        "{}/{} from {}: {:.1}% loss ({} expected, {} heard, {} received, {} lost, {} late) over {:.0}s on {}",
                        listener.space,
                        listener.channel,
                        speaker.device,
                        window.loss_pct,
                        window.expected,
                        window.heard,
                        window.received,
                        window.lost,
                        window.late,
                        window.seconds,
                        window.path
                    ),
                ));
            } else {
                window.verdict = "ok".to_owned();
            }
            report.windows.push(window);
        }
    }
    (report, findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orch::ledger::{ChurnRecord, VoiceCensus};

    fn line(t: u64, sent: u64, rx: u64, lost: u64) -> StatLine {
        StatLine {
            t,
            pid: 1,
            s: 1,
            sent,
            rx,
            lost,
            ..StatLine::default()
        }
    }

    #[test]
    fn cross_host_window_subtracts_the_clock_offset() {
        let temp = tempfile::TempDir::new().unwrap();
        let work = temp.path().join("bots").join("mac-d1").join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(
            work.join("voice.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({
                    "t": 100_000, "pid": 1, "s": 1, "sent": 0, "rx": 0,
                    "lost": 0, "late": 0, "on": [100_500], "seg": [101_000]
                })
            ),
        )
        .unwrap();
        let stats = load_stats(
            &temp.path().join("bots"),
            &temp.path().join("hosts"),
            &["mac-d1".to_owned()],
            &BTreeMap::from([("mac-d1".to_owned(), 90_000)]),
        );
        assert_eq!(stats["mac-d1"][0].t, 10_000);
        assert_eq!(stats["mac-d1"][0].on, [10_500]);
        assert_eq!(stats["mac-d1"][0].seg, [11_000]);
    }

    #[test]
    fn a_window_counts_what_the_speaker_sent_and_the_listener_received() {
        let mut config = Config::smoke();
        config.voice.join_grace_ms = 0;
        config.voice.min_window_s = 1;
        let mut ledger = Ledger::default();
        for (role, device, id) in [("speaker", "s", "S"), ("listener", "l", "L")] {
            ledger.voice.push(VoiceSegment {
                session: role.to_owned(),
                role: role.to_owned(),
                device: device.to_owned(),
                device_id: Some(id.to_owned()),
                space: "s1".to_owned(),
                channel: "general-voice".to_owned(),
                join_started_at: 0,
                joined_at: Some(1_000),
                left_at: Some(31_000),
                ended_by: "leave".to_owned(),
                ..VoiceSegment::default()
            });
        }
        let mut stats = BTreeMap::new();
        stats.insert(
            "s".to_owned(),
            (0..=31)
                .map(|second| line(second * 1_000, second * 40, 0, 0))
                .collect(),
        );
        stats.insert(
            "l".to_owned(),
            (0..=31)
                .map(|second| StatLine {
                    loud: second * 38,
                    ..line(second * 1_000, 0, second * 38, second)
                })
                .collect(),
        );
        let (report, findings) = analyze(&config, &ledger, &stats, 40_000);
        let window = &report.windows[0];
        assert_eq!(window.expected, 29 * 40);
        assert_eq!(window.received, 29 * 38);
        assert_eq!(window.lost, 29);
        assert_eq!(window.heard, 29 * 38);
        assert!(
            window.loss_pct > 2.0 && window.loss_pct < 3.0,
            "{}",
            window.loss_pct
        );
        assert_eq!(window.verdict, "ok");
        assert!(findings.is_empty(), "{findings:?}");
    }

    /// The full run of 2026-11-22: an observer killed long after a member
    /// joined lists nobody on its first census 213 ms after it came back,
    /// and everyone 5 s later. Censuses within the convergence time of the
    /// restart are not judged; a later one still missing the member is.
    #[test]
    fn a_census_right_after_the_observers_own_restart_is_not_judged() {
        let config = Config::smoke();
        let mut ledger = Ledger::default();
        ledger.voice.push(VoiceSegment {
            session: "listener".to_owned(),
            role: "listener".to_owned(),
            device: "m".to_owned(),
            device_id: Some("M".to_owned()),
            space: "s1".to_owned(),
            channel: "general-voice".to_owned(),
            join_started_at: 0,
            joined_at: Some(1_000),
            left_at: Some(600_000),
            ended_by: "leave".to_owned(),
            ..VoiceSegment::default()
        });
        ledger.churn.push(ChurnRecord {
            device: "o".to_owned(),
            mode: "kill".to_owned(),
            down_at: Some(200_000),
            restart_at: Some(299_000),
            ready_at: Some(300_000),
            ..ChurnRecord::default()
        });
        let census = |at: u64, devices: &[&str]| VoiceCensus {
            at,
            observer: "o".to_owned(),
            space: "s1".to_owned(),
            channel: "general-voice".to_owned(),
            devices: devices.iter().map(|device| (*device).to_owned()).collect(),
            links: BTreeMap::new(),
            error: None,
        };
        ledger.voice_census = vec![
            census(100_000, &["M"]),
            census(300_213, &[]),
            census(330_000, &["M"]),
        ];
        let (report, findings) = analyze(&config, &ledger, &BTreeMap::new(), 700_000);
        assert_eq!(report.restarting_censuses, 1);
        assert!(
            !findings
                .iter()
                .any(|finding| finding.category == "voice_membership_mismatch"),
            "{findings:?}"
        );
        // Past the convergence time after the restart, a miss is judged.
        let converged = 300_000 + config.voice.membership_converge_s * 1_000 + 1;
        ledger.voice_census.push(census(converged, &[]));
        let (report, findings) = analyze(&config, &ledger, &BTreeMap::new(), 700_000);
        assert_eq!(report.restarting_censuses, 1);
        assert!(
            findings
                .iter()
                .any(|finding| finding.category == "voice_membership_mismatch"),
            "{findings:?}"
        );
    }
}
