//! The intensive run's corruption checks:
//!
//! - **Restarts** ([`Intensive::restart_check`]): a device is read (`dump`),
//!   quit gracefully or killed, started on the same data, and must be ready
//!   within `reopen_s` with the same account and every item it showed
//!   before (less what was deleted meanwhile). A graceful quit that needs
//!   the kill is a shutdown hang.
//! - **Cross-device digests** at the end: siblings of one account must show
//!   every DM conversation and every Space channel the same (items, text,
//!   reactions); the two sides of a DM and the members of an all-retained
//!   Space should too (soft: a block drops what the blocked side wrote); every
//!   member of a Space must show the same governance (`space_digest`).
//! - **Store integrity** after shutdown ([`store_check`]): every local
//!   device's `hub.redb` opened with redb and its `check_integrity` run.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Intensive, analysis::finding, call};
use crate::{
    now_ms,
    orch::{exec::Exec, ledger, verify::Finding},
};

/// Every `[n:<12 hex>]` item marker in `text`.
#[must_use]
pub fn markers(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(index) = rest.find("[n:") {
        let tail = &rest[index + 3..];
        if tail.len() >= 13
            && tail.as_bytes()[12] == b']'
            && tail[..12].bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            found.insert(tail[..12].to_owned());
        }
        rest = &rest[index + 3..];
    }
    found
}

/// One message's line in a digest: its marker, its text's hash and its
/// reaction counts.
fn message_line(message: &Value) -> Option<String> {
    let text = message.to_string();
    let marker = markers(&text).into_iter().next()?;
    let body = message["text"]
        .as_str()
        .or_else(|| message["content"]["text"].as_str())
        .unwrap_or_default();
    let mut reactions: Vec<String> = message["reactions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|reaction| {
            format!(
                "{}:{}",
                reaction["emoji"].as_str().unwrap_or_default(),
                reaction["count"].as_u64().unwrap_or(0)
            )
        })
        .collect();
    reactions.sort();
    let hash: String = Sha256::digest(body.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(format!("{marker}|{hash}|{}", reactions.join(",")))
}

/// A dump's DM conversations: peer account id to its message lines.
#[must_use]
pub fn dm_lines(dump: &Value) -> BTreeMap<String, BTreeSet<String>> {
    let mut out = BTreeMap::new();
    for conversation in dump["dms"].as_array().into_iter().flatten() {
        let (Some(peer), Some(messages)) = (
            conversation["peer"].as_str(),
            conversation["messages"].as_array(),
        ) else {
            continue;
        };
        if conversation["complete"] == false {
            continue;
        }
        out.insert(
            peer.to_owned(),
            messages.iter().filter_map(message_line).collect(),
        );
    }
    out
}

/// The account id a dump belongs to.
#[must_use]
pub fn dump_account(dump: &Value) -> Option<String> {
    dump["snapshot"]["account"]["accountId"]
        .as_str()
        .map(str::to_owned)
}

fn short(set: &BTreeSet<String>) -> String {
    set.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
}

/// One device's DM conversations: peer to message lines.
type DmLines = BTreeMap<String, BTreeSet<String>>;

/// Compares the DM digests of every device's dump: siblings (hard), and
/// the two sides of a conversation (soft).
#[must_use]
pub fn compare_dms(dumps: &BTreeMap<String, Value>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut by_account: BTreeMap<String, Vec<(&String, DmLines)>> = BTreeMap::new();
    for (device, dump) in dumps {
        if let Some(account) = dump_account(dump) {
            by_account
                .entry(account)
                .or_default()
                .push((device, dm_lines(dump)));
        }
    }
    for (account, devices) in &by_account {
        let Some((first_device, first)) = devices.first() else {
            continue;
        };
        for (device, lines) in devices.iter().skip(1) {
            for peer in first.keys().chain(lines.keys()).collect::<BTreeSet<_>>() {
                let (a, b) = (
                    first.get(peer).cloned().unwrap_or_default(),
                    lines.get(peer).cloned().unwrap_or_default(),
                );
                if a != b {
                    let only_a: BTreeSet<String> = a.difference(&b).cloned().collect();
                    let only_b: BTreeSet<String> = b.difference(&a).cloned().collect();
                    findings.push(finding(
                        "intensive_sibling_divergence",
                        true,
                        Some(device),
                        None,
                        format!(
                            "{device} and its sibling {first_device} (account {account}) show the \
                             DM with {peer} differently at the end: only on {first_device} [{}], \
                             only on {device} [{}] (marker|text hash|reactions); look at dumps/",
                            short(&only_a),
                            short(&only_b)
                        ),
                    ));
                }
            }
        }
        // One side against the other: account's first device vs the peer's first.
        for (peer, lines) in first {
            let Some(peer_devices) = by_account.get(peer) else {
                continue;
            };
            let Some((peer_device, peer_lines)) = peer_devices.first() else {
                continue;
            };
            if account > peer {
                continue;
            }
            let theirs = peer_lines.get(account).cloned().unwrap_or_default();
            if *lines != theirs {
                let mine: BTreeSet<String> = lines.difference(&theirs).cloned().collect();
                let other: BTreeSet<String> = theirs.difference(lines).cloned().collect();
                findings.push(finding(
                    "intensive_dm_sides_differ",
                    false,
                    Some(first_device),
                    None,
                    format!(
                        "{first_device} and {peer_device} show their DM differently: only on \
                         {first_device} [{}], only on {peer_device} [{}] (a block legitimately \
                         drops what the blocked side wrote); look at dumps/",
                        short(&mine),
                        short(&other)
                    ),
                ));
            }
        }
    }
    findings
}

/// One restart check.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestartRecord {
    pub device: String,
    pub mode: String,
    pub phase: String,
    pub at: u64,
    pub items_before: usize,
    pub items_after: usize,
    pub missing: Vec<String>,
    pub quit_ms: Option<u64>,
    pub ready_ms: Option<u64>,
    pub account_kept: bool,
    pub error: Option<String>,
}

/// The redb checks after shutdown.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreCheck {
    pub device: String,
    pub path: String,
    pub ok: bool,
    pub repaired: bool,
    pub error: Option<String>,
    pub ms: u64,
}

impl Intensive {
    /// Restarts `device` (`kill`: a hard kill, else a graceful quit) and
    /// checks it reopens with what it showed.
    pub(super) async fn restart_check(
        self: &Arc<Self>,
        exec: &Arc<Exec>,
        device: &str,
        kill: bool,
        phase: &str,
    ) {
        let mut record = RestartRecord {
            device: device.to_owned(),
            mode: if kill { "kill" } else { "quit" }.to_owned(),
            phase: phase.to_owned(),
            at: now_ms(),
            ..RestartRecord::default()
        };
        let result = self.restart_steps(exec, device, kill, &mut record).await;
        let start = self.activity_start();
        if let Err(error) = &result {
            record.error = Some(error.clone());
            self.push_finding(finding(
                "intensive_restart_failed",
                true,
                Some(device),
                None,
                format!(
                    "the {phase} {} restart at {} failed: {error}; look at the device's bot log \
                     and events.jsonl",
                    record.mode,
                    super::analysis::at(start, record.at)
                ),
            ));
        } else if !record.missing.is_empty() {
            self.push_finding(finding(
                "intensive_restart_lost",
                true,
                Some(device),
                record.missing.first().map(String::as_str),
                format!(
                    "after its {phase} {} restart at {} the device no longer shows {} of the {} \
                     items it showed before ({}); look at intensive/restarts and the bot log",
                    record.mode,
                    super::analysis::at(start, record.at),
                    record.missing.len(),
                    record.items_before,
                    record
                        .missing
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        } else if !record.account_kept {
            self.push_finding(finding(
                "intensive_restart_account",
                true,
                Some(device),
                None,
                format!(
                    "after its {phase} restart at {} the device shows another account",
                    super::analysis::at(start, record.at)
                ),
            ));
        }
        if !kill
            && record
                .quit_ms
                .is_some_and(|quit| quit >= SHUTDOWN_GRACE.as_millis() as u64)
        {
            self.push_finding(finding(
                "intensive_shutdown_hang",
                false,
                Some(device),
                None,
                format!(
                    "a graceful quit at {} did not end the process within {} s and it was \
                     killed; look at the bot log's last lines before the quit",
                    super::analysis::at(start, record.at),
                    SHUTDOWN_GRACE.as_secs()
                ),
            ));
        }
        self.records().restarts.push(record);
    }

    async fn restart_steps(
        &self,
        exec: &Arc<Exec>,
        device: &str,
        kill: bool,
        record: &mut RestartRecord,
    ) -> Result<(), String> {
        let fleet = &exec.fleet;
        let slot = fleet.slot(device).ok_or("no slot")?;
        let peers = self.account_ids();
        let before = call(fleet, device, "dump", json!({ "peers": peers }), 300).await?;
        let before_at = now_ms();
        let account = dump_account(&before);
        let shown = markers(&before.to_string());
        record.items_before = shown.len();
        let quit = Instant::now();
        if kill {
            fleet.kill(&slot).await;
        } else {
            fleet.quit(&slot, SHUTDOWN_GRACE).await;
        }
        record.quit_ms = Some(u64::try_from(quit.elapsed().as_millis()).unwrap_or(u64::MAX));
        let started = Instant::now();
        fleet.start(&slot).await?;
        let reopen = Duration::from_secs(self.config.intensive.thresholds.reopen_s);
        if !fleet.wait_online(&slot, reopen).await {
            return Err(format!("not online within {} s", reopen.as_secs()));
        }
        loop {
            let info = call(fleet, device, "info", json!({}), 30).await;
            if info.as_ref().is_ok_and(|info| info["accountReady"] == true) {
                break;
            }
            if started.elapsed() >= reopen {
                return Err(format!(
                    "account not ready within {} s: {info:?}",
                    reopen.as_secs()
                ));
            }
            super::sleep(1_000).await;
        }
        record.ready_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        let after = call(fleet, device, "dump", json!({ "peers": peers }), 300).await?;
        record.account_kept = dump_account(&after) == account;
        let now_shown = markers(&after.to_string());
        record.items_after = now_shown.len();
        let deleted = self.deleted_since(exec, before_at.saturating_sub(5_000));
        record.missing = shown
            .difference(&now_shown)
            .filter(|nonce| !deleted.contains(*nonce))
            .cloned()
            .collect();
        Ok(())
    }

    /// The items a delete was sent for at or after `since`.
    fn deleted_since(&self, exec: &Exec, since: u64) -> BTreeSet<String> {
        let ledger = ledger::lock(&exec.ledger);
        ledger
            .items
            .values()
            .filter(|item| {
                item.changes
                    .iter()
                    .any(|change| change.kind == "delete" && change.at.is_none_or(|at| at >= since))
            })
            .map(|item| item.nonce.clone())
            .collect()
    }

    /// The Space digests at the end: governance on every member device;
    /// channels between siblings (hard) and, in all-retained Spaces, between
    /// members (soft). Retried while they differ, for three minutes.
    pub(super) async fn space_digests(self: &Arc<Self>, exec: &Arc<Exec>) -> Vec<Finding> {
        let Some(life) = self.life.as_ref() else {
            return Vec::new();
        };
        let snapshot = life.snapshot();
        let known: Vec<String> = snapshot.account_ids.values().cloned().collect();
        let mut findings = Vec::new();
        for (name, space) in &snapshot.spaces {
            let Some(space_id) = &space.space_id else {
                continue;
            };
            let members = snapshot.members(name);
            let mut devices: Vec<(String, String)> = Vec::new();
            for account in &members {
                for device in snapshot.devices.get(account).into_iter().flatten() {
                    if exec.fleet.slot(device).is_some_and(|slot| slot.is_online()) {
                        devices.push((account.clone(), device.clone()));
                    }
                }
            }
            if devices.len() < 2 {
                continue;
            }
            let deadline = now_ms() + 180_000;
            loop {
                let mut digests: Vec<(String, String, Value)> = Vec::new();
                for (account, device) in &devices {
                    let digest = call(
                        &exec.fleet,
                        device,
                        "space_digest",
                        json!({"spaceId": space_id, "knownAccounts": known}),
                        300,
                    )
                    .await
                    .unwrap_or_else(|error| json!({ "error": error }));
                    digests.push((account.clone(), device.clone(), digest));
                }
                let found = compare_space(name, space.history == "all_retained", &digests);
                if found.is_empty() || now_ms() >= deadline {
                    findings.extend(found);
                    break;
                }
                super::sleep(20_000).await;
            }
        }
        findings
    }

    /// Opens every local device's store after shutdown and runs redb's
    /// integrity check.
    pub fn store_check(&self) -> Vec<Finding> {
        let mut findings = Vec::new();
        let mut checks = Vec::new();
        for slot in self.fleet.slots() {
            if slot.is_remote() {
                continue;
            }
            for path in redb_files(&slot.data_dir, 3) {
                let started = Instant::now();
                let mut check = StoreCheck {
                    device: slot.id.clone(),
                    path: path.display().to_string(),
                    ..StoreCheck::default()
                };
                match redb::Database::open(&path)
                    .map_err(|error| error.to_string())
                    .and_then(|mut database| {
                        database
                            .check_integrity()
                            .map_err(|error| error.to_string())
                    }) {
                    Ok(clean) => {
                        check.ok = true;
                        check.repaired = !clean;
                    }
                    Err(error) => check.error = Some(error),
                }
                check.ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                if !check.ok || check.repaired {
                    findings.push(finding(
                        "intensive_store_integrity",
                        true,
                        Some(&slot.id),
                        None,
                        format!(
                            "{} {} after the run's graceful shutdown; look at the store file and \
                             the device's last bot log lines",
                            check.path,
                            check
                                .error
                                .clone()
                                .unwrap_or_else(|| "needed a repair".to_owned())
                        ),
                    ));
                }
                checks.push(check);
            }
        }
        self.records().store_checks = checks;
        findings
    }
}

/// A graceful quit's grace before the kill.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(20);

fn redb_files(directory: &Path, depth: u32) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                found.extend(redb_files(&path, depth - 1));
            }
        } else if path.file_name().is_some_and(|name| name == "hub.redb") {
            found.push(path);
        }
    }
    found
}

/// One Space's digests across member devices: `(account, device, digest)`.
#[must_use]
pub fn compare_space(
    name: &str,
    all_retained: bool,
    digests: &[(String, String, Value)],
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let member_rows: Vec<&(String, String, Value)> = digests
        .iter()
        .filter(|(_, _, digest)| digest["listed"] == true && digest["isMember"] == true)
        .collect();
    let governance: BTreeSet<&str> = member_rows
        .iter()
        .filter_map(|(_, _, digest)| digest["governanceDigest"].as_str())
        .collect();
    if governance.len() > 1 {
        findings.push(finding(
            "intensive_governance_divergence",
            true,
            None,
            Some(name),
            format!(
                "the members of {name} end with {} different governance states: {}; look at \
                 space_digest on each device",
                governance.len(),
                member_rows
                    .iter()
                    .map(|(_, device, digest)| format!(
                        "{device}={}",
                        digest["governanceDigest"].as_str().unwrap_or("?")
                    ))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        ));
    }
    let channels = |digest: &Value| -> BTreeMap<String, String> {
        digest["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|channel| channel["complete"] != false)
            .filter_map(|channel| {
                Some((
                    channel["channelId"].as_str()?.to_owned(),
                    channel["digest"].as_str()?.to_owned(),
                ))
            })
            .collect()
    };
    type Channels = BTreeMap<String, String>;
    let mut by_account: BTreeMap<&str, Vec<(&str, Channels)>> = BTreeMap::new();
    for (account, device, digest) in &member_rows {
        by_account
            .entry(account.as_str())
            .or_default()
            .push((device.as_str(), channels(digest)));
    }
    for (account, devices) in &by_account {
        if let Some((first, reference)) = devices.first() {
            for (device, view) in devices.iter().skip(1) {
                for (channel, digest) in view {
                    if reference.get(channel).is_some_and(|other| other != digest) {
                        findings.push(finding(
                            "intensive_sibling_divergence",
                            true,
                            Some(device),
                            Some(name),
                            format!(
                                "{device} and its sibling {first} (account {account}) show channel \
                                 {channel} of {name} differently at the end; look at space_digest \
                                 and dumps/"
                            ),
                        ));
                    }
                }
            }
        }
    }
    if all_retained {
        let firsts: Vec<(&str, &BTreeMap<String, String>)> = by_account
            .values()
            .filter_map(|devices| devices.first().map(|(device, view)| (*device, view)))
            .collect();
        if let Some((reference_device, reference)) = firsts.first() {
            for (device, view) in firsts.iter().skip(1) {
                for (channel, digest) in *view {
                    if reference.get(channel).is_some_and(|other| other != digest) {
                        findings.push(finding(
                            "intensive_member_divergence",
                            false,
                            Some(device),
                            Some(name),
                            format!(
                                "{device} and {reference_device} show channel {channel} of the \
                                 all-retained {name} differently at the end; look at space_digest"
                            ),
                        ));
                        break;
                    }
                }
            }
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_read_out_of_any_text() {
        let text =
            r#"{"text":"hello [n:0123456789ab] [e:aaaaaaaaaaaa]","x":"[n:zz] [n:fedcba987654]"}"#;
        let found = markers(text);
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            vec!["0123456789ab".to_owned(), "fedcba987654".to_owned()]
        );
    }

    fn dump(account: &str, peer: &str, texts: &[(&str, u64)]) -> Value {
        json!({
            "snapshot": {"account": {"accountId": account}},
            "dms": [{
                "peer": peer,
                "complete": true,
                "messages": texts.iter().map(|(text, likes)| json!({
                    "text": text,
                    "reactions": if *likes > 0 { json!([{"emoji": "👍", "count": likes}]) } else { json!([]) },
                })).collect::<Vec<_>>(),
            }],
        })
    }

    #[test]
    fn siblings_must_agree_and_the_two_sides_should() {
        let mut dumps = BTreeMap::new();
        dumps.insert(
            "a-d1".to_owned(),
            dump("A", "B", &[("x [n:000000000001]", 1)]),
        );
        dumps.insert(
            "a-d2".to_owned(),
            dump("A", "B", &[("x [n:000000000001]", 1)]),
        );
        dumps.insert(
            "b-d1".to_owned(),
            dump("B", "A", &[("x [n:000000000001]", 1)]),
        );
        assert!(compare_dms(&dumps).is_empty());
        // The sibling misses the reaction: hard.
        dumps.insert(
            "a-d2".to_owned(),
            dump("A", "B", &[("x [n:000000000001]", 0)]),
        );
        let findings = compare_dms(&dumps);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].hard && findings[0].category == "intensive_sibling_divergence");
        // The peer misses an item: soft.
        dumps.insert(
            "a-d2".to_owned(),
            dump("A", "B", &[("x [n:000000000001]", 1)]),
        );
        dumps.insert("b-d1".to_owned(), dump("B", "A", &[]));
        let findings = compare_dms(&dumps);
        assert_eq!(findings.len(), 1);
        assert!(!findings[0].hard && findings[0].category == "intensive_dm_sides_differ");
    }

    #[test]
    fn space_governance_must_agree_and_channels_between_siblings() {
        let row = |account: &str, device: &str, governance: &str, channel: &str| {
            (
                account.to_owned(),
                device.to_owned(),
                json!({"listed": true, "isMember": true, "governanceDigest": governance,
                       "channels": [{"channelId": "c1", "digest": channel, "complete": true}]}),
            )
        };
        let same = vec![
            row("A", "a1", "g", "x"),
            row("A", "a2", "g", "x"),
            row("B", "b1", "g", "x"),
        ];
        assert!(compare_space("s", true, &same).is_empty());
        let split = vec![
            row("A", "a1", "g", "x"),
            row("A", "a2", "g", "y"),
            row("B", "b1", "h", "x"),
        ];
        let findings = compare_space("s", false, &split);
        let categories: BTreeSet<&str> = findings.iter().map(|f| f.category.as_str()).collect();
        assert!(categories.contains("intensive_governance_divergence"));
        assert!(categories.contains("intensive_sibling_divergence"));
        let member = vec![row("A", "a1", "g", "x"), row("B", "b1", "g", "y")];
        assert!(compare_space("s", false, &member).is_empty());
        let findings = compare_space("s", true, &member);
        assert_eq!(findings.len(), 1);
        assert!(!findings[0].hard);
    }
}
