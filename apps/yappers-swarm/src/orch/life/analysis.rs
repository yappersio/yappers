//! The life section of the report: what the loop did, what the oracle
//! checked, the findings, and the resource budgets.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Life, ledger::LifeLedger};
use crate::orch::{resources::DeviceResources, verify::Finding};

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeActionStats {
    pub count: u64,
    pub failed: u64,
    pub skipped: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeReport {
    pub pass: bool,
    pub actions: BTreeMap<String, LifeActionStats>,
    pub messages: usize,
    pub links: usize,
    pub joins: usize,
    pub blocks: usize,
    pub removals: usize,
    pub checkpoints: usize,
    pub required_actions: usize,
    pub required_not_run: usize,
    /// Accounts the swarm did not create that a member list showed; they are
    /// ignored by the membership checks.
    pub outside_members: BTreeSet<String>,
    pub findings: Vec<Finding>,
}

#[must_use]
pub fn analyze(
    life: &Life,
    ledger: &LifeLedger,
    resources: &BTreeMap<String, DeviceResources>,
) -> LifeReport {
    let mut seen = std::collections::BTreeSet::new();
    let mut findings: Vec<Finding> = ledger
        .findings
        .iter()
        .filter(|finding| {
            seen.insert((
                finding.category.clone(),
                finding.device.clone(),
                finding.account.clone(),
                finding.item.clone(),
                finding.detail.clone(),
            ))
        })
        .cloned()
        .collect();
    for (device, use_) in resources {
        if use_.peak_rss_bytes > life.config.life.max_rss_bytes {
            findings.push(super::ledger::hard(
                "life_resource_growth",
                Some(device),
                None,
                None,
                format!(
                    "{} peak RSS {} MiB is over the {} MiB life budget",
                    device,
                    use_.peak_rss_bytes / (1024 * 1024),
                    life.config.life.max_rss_bytes / (1024 * 1024)
                ),
            ));
        }
        if use_.data_dir_bytes > life.config.life.max_data_bytes {
            findings.push(super::ledger::hard(
                "life_resource_growth",
                Some(device),
                None,
                None,
                format!(
                    "{} data directory {} MiB is over the {} MiB life budget",
                    device,
                    use_.data_dir_bytes / (1024 * 1024),
                    life.config.life.max_data_bytes / (1024 * 1024)
                ),
            ));
        }
    }
    let mut actions: BTreeMap<String, LifeActionStats> = BTreeMap::new();
    for action in &ledger.actions {
        let entry = actions.entry(action.kind.clone()).or_default();
        entry.count += 1;
        match action.outcome.as_str() {
            "failed" | "ambiguous" => entry.failed += 1,
            "skipped" => entry.skipped += 1,
            _ => {}
        }
    }
    let required_actions = ledger
        .actions
        .iter()
        .filter(|action| action.required)
        .count();
    let required_not_run = ledger
        .actions
        .iter()
        // A skipped one is judged by its finding: hard when the probe could not run
        // for the product's reasons, soft when the device had no network or was
        // restarting under it (the intensive run's waves and restarts).
        .filter(|action| action.required && !matches!(action.outcome.as_str(), "ok" | "skipped"))
        .count();
    for action in ledger
        .actions
        .iter()
        .filter(|action| action.required && action.outcome.is_empty())
    {
        findings.push(super::ledger::hard(
            "life_probe_not_run",
            None,
            None,
            None,
            format!(
                "required {} never finished; the run ended while it was still waiting",
                action.kind
            ),
        ));
    }
    let pass = !findings.iter().any(|finding| finding.hard) && required_not_run == 0;
    LifeReport {
        pass,
        actions,
        messages: ledger.messages.len(),
        links: ledger.links.len(),
        joins: ledger.joins.len(),
        blocks: ledger.blocks.len(),
        removals: ledger.removals.len(),
        checkpoints: ledger.checkpoints.len(),
        required_actions,
        required_not_run,
        outside_members: ledger.outside_members.clone(),
        findings,
    }
}

pub fn attach(
    report: &LifeReport,
    life: &Life,
    pass: &mut bool,
    json_report: &mut Value,
    markdown: &mut String,
) {
    *pass &= report.pass;
    json_report["life"] = json!({
        "profile": life.config.life.profile,
        "actionKinds": super::plan::ACTION_KINDS,
        "pass": report.pass,
        "messages": report.messages,
        "links": report.links,
        "joins": report.joins,
        "blocks": report.blocks,
        "removals": report.removals,
        "checkpoints": report.checkpoints,
        "requiredActions": report.required_actions,
        "requiredNotRun": report.required_not_run,
        "outsideMembers": report.outside_members,
        "actions": report.actions,
        "findings": report.findings,
    });
    let _ = writeln!(markdown, "\n## Life mode\n");
    let _ = writeln!(
        markdown,
        "Profile `{}`, seed {}. The loop made {} messages, {} links, {} link joins, {} block episodes and {} removals over {} checkpoint(s).",
        life.config.life.profile,
        life.config.seed,
        report.messages,
        report.links,
        report.joins,
        report.blocks,
        report.removals,
        report.checkpoints
    );
    let _ = writeln!(
        markdown,
        "\nThe oracle checks each bot's own answers at the checkpoints and at the end: a blocked account's DM never reaches the blocker and its code cannot befriend it; a kicked or banned member reads nothing posted after the removal; a banned member's old link is void and a new link works after the unban; every online member shows the same member, role and channel lists; every message reaches every eligible device of every reader, including devices that were offline at send, after they return, and no outsider receives it; a join through a link found in a message lands in the right Space with the right history window. Accounts the swarm did not create (a person who joined from the real app) are outside members: membership checks ignore them. Resource growth is checked against the configured budgets.\n"
    );
    let outside = if report.outside_members.is_empty() {
        "none".to_owned()
    } else {
        report
            .outside_members
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(
        markdown,
        "Outside members (ignored by membership checks): {outside}\n"
    );
    let _ = writeln!(
        markdown,
        "| action | count | failed | skipped |\n|---|---|---|---|"
    );
    for (kind, stats) in &report.actions {
        let _ = writeln!(
            markdown,
            "| {kind} | {} | {} | {} |",
            stats.count, stats.failed, stats.skipped
        );
    }
    let _ = writeln!(
        markdown,
        "\nLife findings: {} hard, {} soft.",
        report
            .findings
            .iter()
            .filter(|finding| finding.hard)
            .count(),
        report
            .findings
            .iter()
            .filter(|finding| !finding.hard)
            .count()
    );
    for finding in &report.findings {
        let _ = writeln!(
            markdown,
            "- **{}** {} {}{}",
            finding.category,
            if finding.hard { "HARD" } else { "soft" },
            finding
                .device
                .as_deref()
                .map_or_else(String::new, |device| format!("on {device} ")),
            finding.detail
        );
    }
}
