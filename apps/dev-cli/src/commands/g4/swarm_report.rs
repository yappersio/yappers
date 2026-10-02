//! `g4 swarm-report <results-root>`: one summary of a swarm run
//! (`docs/operations/g4-real-network-kit.md`, "Swarm watch") from every
//! bot's `result.json` under the root, copied together from however many
//! machines ran bots. It rebuilds the relay tree from each viewer's last
//! parent, and prints and writes `swarm-summary.txt` and
//! `swarm-summary.json`: each viewer's frame rate, bitrate, gaps, jitter,
//! time to the first frame and end reasons, the depth distribution, the
//! watches refused as full, and -- with a `g4 share` sharer's result, whose
//! capture stamps are wall-clock time -- one-way latency.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::Value;

use super::{
    G4Error,
    swarm::{RESULT_FILE, SWARM_FORMAT_VERSION, Spread},
    swarm_share::{CAPTURE_CLOCK_UNIX_US, ShareResult},
    swarm_watch::WatchResult,
};

/// The summary files the report writes into the results root.
const SUMMARY_TEXT_FILE: &str = "swarm-summary.txt";
const SUMMARY_JSON_FILE: &str = "swarm-summary.json";
/// How deep under the root result files are looked for: the root's own
/// bots, and one or two levels of per-machine folders above them.
const MAX_SEARCH_DEPTH: usize = 4;
/// The longest chain of parents followed to a depth.
const MAX_CHAIN: usize = 64;

pub fn run_swarm_report(root: &Path) -> Result<(), G4Error> {
    let mut files = Vec::new();
    find_results(root, 0, &mut files)?;
    files.sort();
    let mut watchers = Vec::new();
    let mut sharers = Vec::new();
    for path in &files {
        let value: Value = serde_json::from_slice(&fs::read(path)?)?;
        let version = value.get("format_version").and_then(Value::as_u64);
        if version != Some(u64::from(SWARM_FORMAT_VERSION)) {
            eprintln!(
                "g4: {} is no swarm result of this version; skipped",
                path.display()
            );
            continue;
        }
        match value.get("role").and_then(Value::as_str) {
            Some("watch") => watchers.push(serde_json::from_value::<WatchResult>(value)?),
            Some("share") => sharers.push(serde_json::from_value::<ShareResult>(value)?),
            _ => eprintln!("g4: {} names no swarm role; skipped", path.display()),
        }
    }
    if watchers.is_empty() {
        return Err(format!("no watch results under {}", root.display()).into());
    }
    let summary = SwarmSummary::new(&watchers, &sharers);
    let text = summary.text();
    print!("{text}");
    fs::write(root.join(SUMMARY_TEXT_FILE), &text)?;
    let mut json = serde_json::to_vec_pretty(&summary)?;
    json.push(b'\n');
    fs::write(root.join(SUMMARY_JSON_FILE), json)?;
    println!(
        "g4: summary in {} and {}",
        root.join(SUMMARY_TEXT_FILE).display(),
        root.join(SUMMARY_JSON_FILE).display()
    );
    Ok(())
}

/// Every `result.json` under `dir`, at most [`MAX_SEARCH_DEPTH`] down.
fn find_results(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) -> Result<(), G4Error> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if depth < MAX_SEARCH_DEPTH {
                find_results(&path, depth + 1, found)?;
            }
        } else if path.file_name().is_some_and(|name| name == RESULT_FILE) {
            found.push(path);
        }
    }
    Ok(())
}

/// One viewer's line of the summary.
#[derive(Clone, Debug, Serialize)]
struct ViewerRow {
    label: String,
    network: String,
    help_relay: bool,
    /// The parent's label, `sharer`, or the start of an unknown account id.
    parent: Option<String>,
    depth: Option<u8>,
    children: usize,
    frames: u64,
    sequence_gaps: u64,
    frames_missing: u64,
    fps: Spread,
    bitrate_bps: Spread,
    jitter_us: Spread,
    latency_us: Spread,
    /// From the first watch's start to its first frame.
    first_frame_ms: Option<u64>,
    watches: u64,
    ends: BTreeMap<String, u64>,
    parent_path: Option<String>,
    parent_rtt_ms: Spread,
    reparents: u32,
    relayed_frames: u64,
    error: Option<String>,
}

/// The sharer's part of the summary, from a `g4 share` result.
#[derive(Clone, Debug, Serialize)]
struct SharerRow {
    label: String,
    frames_pushed: u64,
    frames_dropped: u64,
    keyframes_wanted: u64,
    max_viewers: usize,
    final_viewers: usize,
    target_changes: usize,
    last_bitrate_bps: Option<u32>,
    notices: BTreeMap<String, u64>,
    end: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct SwarmSummary {
    viewers: Vec<ViewerRow>,
    sharers: Vec<SharerRow>,
    /// Viewers placed at each depth at the end; `unplaced` counts the rest.
    depths: BTreeMap<u8, usize>,
    unplaced: usize,
    /// Watches refused as full, and the viewers that saw one.
    full_refusals: u64,
    viewers_refused_full: usize,
    ends: BTreeMap<String, u64>,
    /// Whether the latency columns mean anything: a `g4 share` sharer
    /// stamped wall-clock capture times.
    latency_valid: bool,
}

impl SwarmSummary {
    fn new(watchers: &[WatchResult], sharers: &[ShareResult]) -> Self {
        let mut labels: BTreeMap<&str, &str> = BTreeMap::new();
        for watcher in watchers {
            labels.insert(&watcher.header.local_account_id, &watcher.header.label);
        }
        for sharer in sharers {
            labels.insert(&sharer.header.local_account_id, &sharer.header.label);
        }
        let parents: BTreeMap<&str, Option<&str>> = watchers
            .iter()
            .map(|watcher| {
                let parent = watcher
                    .samples
                    .last()
                    .and_then(|sample| sample.parent_account_id.as_deref());
                (watcher.header.local_account_id.as_str(), parent)
            })
            .collect();
        let mut viewers = Vec::new();
        let mut depths = BTreeMap::new();
        let mut unplaced = 0;
        let mut ends: BTreeMap<String, u64> = BTreeMap::new();
        for watcher in watchers {
            let last = watcher.samples.last();
            let parent = last.and_then(|sample| {
                let account = sample.parent_account_id.as_deref()?;
                Some(if sample.parent_is_sharer {
                    "sharer".to_owned()
                } else {
                    labels
                        .get(account)
                        .map_or_else(|| short(account), |label| (*label).to_owned())
                })
            });
            let depth = last
                .and_then(|sample| sample.depth)
                .or_else(|| chain_depth(&parents, &watcher.header.local_account_id));
            match depth {
                Some(depth) if parent.is_some() => *depths.entry(depth).or_default() += 1,
                _ => unplaced += 1,
            }
            for (end, count) in &watcher.ends {
                *ends.entry(end.clone()).or_default() += count;
            }
            viewers.push(ViewerRow {
                label: watcher.header.label.clone(),
                network: watcher.header.network.clone(),
                help_relay: watcher.header.help_relay,
                parent,
                depth,
                children: last.map_or(0, |sample| sample.children.len()),
                frames: watcher.frames.frames,
                sequence_gaps: watcher.frames.sequence_gaps,
                frames_missing: watcher.frames.frames_missing,
                fps: watcher.frames.fps,
                bitrate_bps: watcher.frames.bitrate_bps,
                jitter_us: watcher.frames.jitter_us,
                latency_us: watcher.frames.latency_us,
                first_frame_ms: watcher
                    .attempts
                    .iter()
                    .find_map(|attempt| attempt.first_frame_ms),
                watches: watcher.attempts_total,
                ends: watcher.ends.clone(),
                parent_path: last.and_then(|sample| sample.parent_path.clone()),
                parent_rtt_ms: watcher.parent_rtt_ms,
                reparents: last.map_or(0, |sample| sample.reparents),
                relayed_frames: last.map_or(0, |sample| sample.relayed_frames),
                error: watcher.error.clone(),
            });
        }
        let sharer_rows = sharers
            .iter()
            .map(|sharer| SharerRow {
                label: sharer.header.label.clone(),
                frames_pushed: sharer.frames_pushed,
                frames_dropped: sharer.frames_dropped,
                keyframes_wanted: sharer.keyframes_wanted,
                max_viewers: sharer.max_viewers,
                final_viewers: sharer.viewers.len(),
                target_changes: sharer.targets.len().saturating_sub(1),
                last_bitrate_bps: sharer.targets.last().map(|targets| targets.bitrate_bps),
                notices: sharer.notices.clone(),
                end: sharer.end.clone(),
            })
            .collect();
        Self {
            depths,
            unplaced,
            full_refusals: ends.get("full").copied().unwrap_or(0),
            viewers_refused_full: watchers
                .iter()
                .filter(|watcher| watcher.ends.contains_key("full"))
                .count(),
            ends,
            latency_valid: sharers
                .iter()
                .any(|sharer| sharer.capture_clock == CAPTURE_CLOCK_UNIX_US),
            viewers,
            sharers: sharer_rows,
        }
    }

    fn text(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "swarm: {} viewer(s)", self.viewers.len());
        for sharer in &self.sharers {
            let _ = writeln!(
                text,
                "sharer {}: {} frames pushed, {} dropped, {} keyframes asked, at most {} \
                 viewer(s), {} at the end, {} target change(s), last {} kbit/s, notices {:?}, \
                 end {}",
                sharer.label,
                sharer.frames_pushed,
                sharer.frames_dropped,
                sharer.keyframes_wanted,
                sharer.max_viewers,
                sharer.final_viewers,
                sharer.target_changes,
                option_text(sharer.last_bitrate_bps.map(|bps| u64::from(bps / 1_000))),
                sharer.notices,
                sharer.end.as_deref().unwrap_or("-")
            );
        }
        let _ = writeln!(text, "{}", table_row(&TABLE_HEADER.map(str::to_owned)));
        for row in &self.viewers {
            let cells = [
                row.label.clone(),
                row.network.clone(),
                row.parent.clone().unwrap_or_else(|| "-".to_owned()),
                option_text(row.depth.map(u64::from)),
                row.children.to_string(),
                row.frames.to_string(),
                format!("{}/{}", row.sequence_gaps, row.frames_missing),
                format!("{}/{}", option_text(row.fps.p5), option_text(row.fps.p50)),
                option_text(row.bitrate_bps.p50.map(|bps| bps / 1_000)),
                format!(
                    "{}/{}/{}",
                    option_text(row.jitter_us.p50.map(|us| us / 1_000)),
                    option_text(row.jitter_us.p95.map(|us| us / 1_000)),
                    option_text(row.jitter_us.p99.map(|us| us / 1_000))
                ),
                option_text(row.first_frame_ms),
                row.parent_path.clone().unwrap_or_else(|| "-".to_owned()),
                option_text(row.parent_rtt_ms.p50),
            ];
            let _ = writeln!(text, "{}", table_row(&cells));
        }
        let depths = self
            .depths
            .iter()
            .map(|(depth, count)| format!("{depth}: {count}"));
        let _ = writeln!(
            text,
            "depths: {} (unplaced: {})",
            list_text(depths),
            self.unplaced
        );
        let _ = writeln!(
            text,
            "full: {} refusal(s), {} viewer(s) refused at least once",
            self.full_refusals, self.viewers_refused_full
        );
        let ends = self
            .ends
            .iter()
            .map(|(end, count)| format!("{end}: {count}"));
        let _ = writeln!(text, "watch ends: {}", list_text(ends));
        if self.latency_valid {
            let _ = writeln!(
                text,
                "one-way latency ms p50/p95/p99/max (needs NTP-synced clocks on every machine):"
            );
            for row in &self.viewers {
                let _ = writeln!(text, "  {:<16} {}", row.label, row.latency_us.text(1_000));
            }
        } else {
            let _ = writeln!(
                text,
                "one-way latency: needs a g4 share sharer's result (wall-clock capture stamps)"
            );
        }
        for row in &self.viewers {
            if let Some(error) = &row.error {
                let _ = writeln!(text, "error {}: {error}", row.label);
            }
        }
        let placed = self
            .viewers
            .iter()
            .filter(|row| row.parent.is_some())
            .count();
        let _ = writeln!(
            text,
            "placed at the end: {placed} of {}",
            self.viewers.len()
        );
        text
    }
}

/// The viewer table's columns: each one's title, width and whether it
/// aligns left.
const TABLE_HEADER: [&str; 13] = [
    "viewer",
    "network",
    "parent",
    "depth",
    "kids",
    "frames",
    "gaps/miss",
    "fps p5/p50",
    "kbit/s p50",
    "jitter ms 50/95/99",
    "ttff ms",
    "path",
    "rtt ms",
];
const TABLE_COLUMNS: [(usize, bool); 13] = [
    (16, true),
    (10, true),
    (16, true),
    (5, false),
    (4, false),
    (7, false),
    (9, false),
    (10, false),
    (10, false),
    (18, false),
    (7, false),
    (7, true),
    (6, false),
];

fn table_row(cells: &[String; 13]) -> String {
    cells
        .iter()
        .zip(TABLE_COLUMNS)
        .map(|(cell, (width, left))| {
            if left {
                format!("{cell:<width$}")
            } else {
                format!("{cell:>width$}")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end()
        .to_owned()
}

/// `items` joined by commas, `-` for none.
fn list_text(items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.collect();
    if items.is_empty() {
        "-".to_owned()
    } else {
        items.join(", ")
    }
}

fn option_text(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

/// The first twelve characters of an account id.
fn short(account: &str) -> String {
    account.chars().take(12).collect()
}

/// `account`'s depth by following parents among the viewers until one
/// with no viewer parent: the sharer's child is at depth 1.
fn chain_depth(parents: &BTreeMap<&str, Option<&str>>, account: &str) -> Option<u8> {
    let mut current = account;
    for depth in 1..=MAX_CHAIN {
        let parent = (*parents.get(current)?)?;
        if !parents.contains_key(parent) {
            return u8::try_from(depth).ok();
        }
        current = parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::g4::{
        swarm::BotHeader,
        swarm_watch::{FrameReport, NoticeReport, StatusSample},
    };

    fn header(label: &str, account: &str, role: &str) -> BotHeader {
        BotHeader {
            format_version: SWARM_FORMAT_VERSION,
            role: role.to_owned(),
            label: label.to_owned(),
            started_at_utc: String::new(),
            local_account_id: account.to_owned(),
            network: "public".to_owned(),
            relays: "default".to_owned(),
            help_relay: true,
            upload_estimate_bps: 10_000_000,
            planned_duration_s: 60,
        }
    }

    fn watcher(label: &str, account: &str, parent: &str, sharer: bool, full: u64) -> WatchResult {
        let mut ends = BTreeMap::new();
        if full > 0 {
            ends.insert("full".to_owned(), full);
        }
        WatchResult {
            header: header(label, account, "watch"),
            join_ms: Some(1_000),
            measured_ms: 60_000,
            interrupted: false,
            error: None,
            sharer_account_id: Some("5555".to_owned()),
            stream: None,
            frames: FrameReport::default(),
            attempts: Vec::new(),
            attempts_total: full + 1,
            ends,
            watch_errors: 0,
            notices: NoticeReport::default(),
            path_seconds: BTreeMap::new(),
            parent_rtt_ms: Spread::default(),
            samples: vec![StatusSample {
                at_ms: 59_000,
                parent_account_id: Some(parent.to_owned()),
                parent_is_sharer: sharer,
                depth: None,
                children: Vec::new(),
                measured_bps: None,
                parent_path: Some("direct".to_owned()),
                parent_rtt_ms: Some(20),
                received_frames: 0,
                received_bytes: 0,
                skipped_frames: 0,
                late_frames: 0,
                reparents: 0,
                relayed_frames: 0,
                relay_dropped: 0,
                relay_skips: 0,
            }],
        }
    }

    #[test]
    fn g4_swarm_report_rebuilds_the_tree_and_counts_full_refusals() {
        let watchers = [
            watcher("a", "aaaa", "5555", true, 0),
            watcher("b", "bbbb", "aaaa", false, 2),
            watcher("c", "cccc", "bbbb", false, 0),
        ];
        let summary = SwarmSummary::new(&watchers, &[]);
        let parents: Vec<Option<&str>> = summary
            .viewers
            .iter()
            .map(|row| row.parent.as_deref())
            .collect();
        assert_eq!(parents, [Some("sharer"), Some("a"), Some("b")]);
        let depths: Vec<Option<u8>> = summary.viewers.iter().map(|row| row.depth).collect();
        assert_eq!(depths, [Some(1), Some(2), Some(3)]);
        assert_eq!(summary.depths, BTreeMap::from([(1, 1), (2, 1), (3, 1)]));
        assert_eq!(
            (summary.full_refusals, summary.viewers_refused_full),
            (2, 1)
        );
        assert!(!summary.latency_valid);
        assert!(
            summary
                .text()
                .contains("full: 2 refusal(s), 1 viewer(s) refused at least once")
        );
    }

    #[test]
    fn g4_swarm_report_finds_results_one_machine_folder_down() {
        let root = tempfile::tempdir().unwrap();
        let bot = root.path().join("machine-a").join("bot-1");
        fs::create_dir_all(&bot).unwrap();
        fs::write(bot.join(RESULT_FILE), b"{}").unwrap();
        fs::write(root.path().join("notes.txt"), b"x").unwrap();
        let mut found = Vec::new();
        find_results(root.path(), 0, &mut found).unwrap();
        assert_eq!(found, [bot.join(RESULT_FILE)]);
    }
}
