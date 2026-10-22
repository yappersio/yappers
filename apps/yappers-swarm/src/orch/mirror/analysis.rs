//! The report's "Mirror" section: every step with its outcome and time, the
//! latencies, what the mirror held, the unread counts around the grant, the
//! live presence verdicts, the protocol-error session ends, the newcomer's
//! serving, and every finding (hard ones fail the run).

use std::fmt::Write as _;

use serde::Serialize;
use serde_json::{Value, json};

use super::{Mirror, MirrorRecord, presence_verdicts};
use crate::orch::verify::Finding;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorReport {
    pub pass: bool,
    pub record: MirrorRecord,
    /// Files and chatter messages the step sent, delivered.
    pub files_sent: usize,
    pub chatter_sent: usize,
    /// `observer subject` -> `[judged, wrong]`.
    pub presence: Vec<(String, u32, u32)>,
    pub findings: Vec<Finding>,
}

/// The section's data from the step's record and findings.
#[must_use]
pub fn analyze(mirror: &Mirror) -> MirrorReport {
    let record = mirror.record();
    let findings = mirror.findings();
    let delivered = |chatter: bool, file: bool| {
        record
            .sent
            .values()
            .filter(|sent| {
                sent.outcome == "ok" && sent.chatter == chatter && sent.file.is_some() == file
            })
            .count()
    };
    let presence = presence_verdicts(&record.presence)
        .into_iter()
        .map(|((observer, subject), (judged, wrong))| {
            (format!("{observer} {subject}"), judged, wrong)
        })
        .collect();
    MirrorReport {
        pass: !findings.iter().any(|finding| finding.hard),
        files_sent: delivered(false, true),
        chatter_sent: delivered(true, false),
        presence,
        findings,
        record,
    }
}

fn seconds(ms: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let seconds = ms as f64 / 1_000.0;
    format!("{seconds:.1}s")
}

impl MirrorReport {
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut md = String::new();
        let record = &self.record;
        let _ = writeln!(
            md,
            "## Mirror\n\nVerdict: **{}**. A Space mirror on six dedicated bots (owner `mo`, uploaders `mu1` and `mu2`, mirror `mm`, plain member `mp` hiding its status, newcomer `mn`): the mirror request refused without the standing, granted by a role with `mirror_space`, every file held without the mirror device opening one, the second wave held after it came back, the newcomer served the whole history and every file by the mirror alone, the role taken again. `mirror-ledger.json` holds the record.\n",
            if self.pass { "PASS" } else { "FAIL" }
        );
        let started = record.steps.first().map_or(0, |step| step.started_at);
        md.push_str("| step | outcome | at | took | detail |\n|---|---|---|---|---|\n");
        for step in &record.steps {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} |",
                step.name,
                step.outcome,
                seconds(step.started_at.saturating_sub(started)),
                seconds(step.done_at.saturating_sub(step.started_at)),
                step.detail.clone().unwrap_or_default().replace('|', "/"),
            );
        }
        let _ = writeln!(
            md,
            "\n- Sent: {} files, {} chatter messages while the mirror worked, {} messages in all",
            self.files_sent,
            self.chatter_sent,
            record
                .sent
                .values()
                .filter(|sent| sent.outcome == "ok")
                .count()
        );
        let _ = writeln!(
            md,
            "- Latencies: {}",
            if record.latencies.is_empty() {
                "none".to_owned()
            } else {
                record
                    .latencies
                    .iter()
                    .map(|(name, ms)| format!("{name} {}", seconds(*ms)))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        for phase in ["first_wave", "after_reconnect"] {
            if let Some(last) = record
                .held
                .iter()
                .rev()
                .find(|sample| sample.phase == phase)
            {
                let _ = writeln!(
                    md,
                    "- Held ({phase}, last read): {} of {} files available, {} of {} bytes{}",
                    last.available_files,
                    last.expected_files,
                    last.held_bytes
                        .map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
                    last.expected_bytes,
                    if last.paused_for_disk {
                        ", paused for disk"
                    } else {
                        ""
                    }
                );
            }
        }
        for unread in &record.unread {
            let _ = writeln!(
                md,
                "- Unread on the mirror device, channel `{}`: {} -> {} ({} new from others), mentions {} -> {}",
                unread.channel_id,
                unread.before_unread,
                unread.after_unread,
                unread.others_sent,
                unread.before_mentions,
                unread.after_mentions
            );
        }
        let judged: u32 = self.presence.iter().map(|(_, judged, _)| judged).sum();
        let wrong: u32 = self.presence.iter().map(|(_, _, wrong)| wrong).sum();
        let _ = writeln!(
            md,
            "- Live presence: {} samples, {judged} judged, {wrong} wrong",
            record.presence.len()
        );
        let _ = writeln!(
            md,
            "- Protocol-error session ends from the grant on: {} ({})",
            record.protocol_ends.values().sum::<u64>(),
            record
                .protocol_ends
                .iter()
                .filter(|(_, count)| **count > 0)
                .map(|(device, count)| format!("{device} {count}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let serving = &record.serving;
        let _ = writeln!(
            md,
            "- Serving (offline: {}): {} of {} messages, {} files opened, {} failed",
            serving.offline_holders.join(", "),
            serving.shown_messages,
            serving.expected_messages,
            serving.files_ok,
            serving.files_failed.len()
        );
        let _ = writeln!(md, "- Revocation told {} times", record.revoked_at.len());
        if !self.findings.is_empty() {
            let _ = writeln!(md, "\n{} findings:\n", self.findings.len());
            for finding in self.findings.iter().take(40) {
                let _ = writeln!(
                    md,
                    "- {} `{}` {}: {}",
                    if finding.hard { "HARD" } else { "soft" },
                    finding.category,
                    finding.account.clone().unwrap_or_default(),
                    finding.detail
                );
            }
        }
        md
    }
}

/// Adds the section to the report: its verdict to the summary, its data to
/// `report.json`, its text before "Phases". The findings are already the
/// run's.
pub fn attach(report: &MirrorReport, pass: &mut bool, json: &mut Value, markdown: &mut String) {
    if !report.pass && *pass {
        *pass = false;
        json["summary"]["verdict"] = json!("FAIL");
        *markdown = markdown.replacen("# Yappers bot swarm: PASS", "# Yappers bot swarm: FAIL", 1);
    }
    json["summary"]["mirrorVerdict"] = json!(if report.pass { "PASS" } else { "FAIL" });
    json["mirror"] = serde_json::to_value(report).unwrap_or(Value::Null);
    let section = report.markdown();
    match markdown.find("\n## Phases") {
        Some(at) => markdown.insert_str(at, &format!("\n{section}")),
        None => markdown.push_str(&section),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orch::mirror::{StepRecord, UnreadRecord};

    #[test]
    fn the_section_lists_the_steps_and_fails_the_run_on_a_hard_finding() {
        let record = MirrorRecord {
            steps: vec![StepRecord {
                name: "grant".to_owned(),
                started_at: 1_000,
                done_at: 4_000,
                outcome: "ok".to_owned(),
                detail: None,
            }],
            unread: vec![UnreadRecord {
                channel_id: "c1".to_owned(),
                after_unread: 3,
                others_sent: 3,
                ..UnreadRecord::default()
            }],
            ..MirrorRecord::default()
        };
        let report = MirrorReport {
            pass: false,
            record,
            files_sent: 9,
            chatter_sent: 40,
            presence: vec![("mo mu1".to_owned(), 3, 0)],
            findings: vec![Finding {
                category: "mirror_files_not_held".to_owned(),
                hard: true,
                device: Some("mm-d1".to_owned()),
                account: Some("mm".to_owned()),
                item: None,
                detail: "mx-file-02 not_downloaded".to_owned(),
            }],
        };
        let markdown = report.markdown();
        assert!(markdown.starts_with("## Mirror"));
        assert!(markdown.contains("Verdict: **FAIL**"));
        assert!(markdown.contains("| grant | ok | 0.0s | 3.0s |  |"));
        assert!(markdown.contains("channel `c1`: 0 -> 3 (3 new from others)"));
        assert!(markdown.contains("HARD `mirror_files_not_held` mm"));
        let mut json = json!({ "summary": { "verdict": "PASS" } });
        let mut text = "# Yappers bot swarm: PASS\n\n## Phases\n".to_owned();
        let mut pass = true;
        attach(&report, &mut pass, &mut json, &mut text);
        assert!(!pass);
        assert_eq!(json["summary"]["mirrorVerdict"], "FAIL");
        assert!(text.find("## Mirror") < text.find("## Phases"));
    }
}
