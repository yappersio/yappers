//! Diffs every device's dumped view against the ledger.
//!
//! The rules (also in `docs/operations/bot-swarm.md`):
//!
//! - **DMs**: an item that was sent (`ok`) shows on every device of both
//!   accounts, once, in the conversation with the other account, with its
//!   final text (the edit's, when the edit went through), its reactions
//!   (count per emoji over the accounts that reacted, and `reactedByMe`) and
//!   its files (names and sizes). A deleted item shows nowhere. The block
//!   probe never shows on the blocker's devices. An item whose send had no
//!   answer (`ambiguous`) is held to the same rules once any device of its
//!   sender shows it, and not checked otherwise; one sent while its pair was
//!   blocked is not checked: the blocker drops what the blocked one wrote
//!   between the block and the unblock, should it arrive late.
//! - **Spaces**: every member at the end (owner included; kicked and left
//!   accounts are not) lists the Space as a member, with the expected member
//!   set, history policy and role assignments. A message shows on every
//!   device of every member, in its channel, readable, with its final text,
//!   reactions, pin and files; a deleted one shows as deleted or not at all.
//!   In a `from_grant` Space a member's devices show only what was sent after
//!   the member joined: messages sent before the join started must not show,
//!   and those within `join_grace_ms` of the join are not checked.
//! - **Friends**: each device's accepted contacts are exactly the account's
//!   accepted friendships (the blocked pair counts only once befriended
//!   again); a declined request shows as ignored on the decliner's devices
//!   (soft).
//! - **Devices**: each device lists exactly its account's devices as active.
//! - **Files**: every expected file that was fetched on a device hashes to
//!   the SHA-256 of the bytes sent. A file whose author left or was kicked
//!   must stay fetchable when a member that stays opened it before the
//!   removal; one nobody else held is reported soft
//!   (`file_unheld_after_author_left`).
//! - Any marker in a view that the ledger does not hold is reported.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use super::{
    ledger::{ChangeRecord, ItemRecord, Ledger, SpaceRecord},
    plan::Plan,
};
use crate::{config::Config, nonce};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub category: String,
    /// A hard finding fails the run; a soft one is reported only.
    pub hard: bool,
    pub device: Option<String>,
    pub account: Option<String>,
    pub item: Option<String>,
    pub detail: String,
}

/// One attachment fetch on one device: `Ok((sha256, size))` or the error.
pub type AttachmentResults = BTreeMap<(String, String, String), Result<(String, u64), String>>;

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub findings: Vec<Finding>,
    /// Checks made, per category of what was checked.
    pub checks: BTreeMap<String, u64>,
    /// `(item nonce, device)` pairs expected visible on a device other than
    /// the sending one, for the latency.
    #[serde(skip)]
    pub visible: Vec<(String, String)>,
    /// Those of them the device shows, whose files can be fetched.
    #[serde(skip)]
    pub shown: Vec<(String, String)>,
}

impl Verification {
    #[must_use]
    pub fn hard_count(&self) -> usize {
        self.findings.iter().filter(|finding| finding.hard).count()
    }

    fn check(&mut self, what: &str) {
        *self.checks.entry(what.to_owned()).or_default() += 1;
    }

    #[allow(clippy::too_many_arguments)]
    fn find(
        &mut self,
        category: &str,
        hard: bool,
        device: &str,
        account: &str,
        item: Option<&ItemRecord>,
        detail: String,
    ) {
        self.findings.push(Finding {
            category: category.to_owned(),
            hard,
            device: Some(device.to_owned()),
            account: Some(account.to_owned()),
            item: item.map(|item| format!("{} ({})", item.key, item.nonce)),
            detail,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    Visible,
    /// Shows as deleted, or not at all.
    Deleted,
    Absent,
    Unknown,
}

fn text_of(message: &Value) -> Option<&str> {
    if let Some(content) = message.get("content") {
        return (content["kind"] == "available")
            .then(|| content["text"].as_str())
            .flatten();
    }
    message["text"].as_str()
}

fn ok(change: &ChangeRecord) -> bool {
    change.outcome == "ok"
}

fn ambiguous(change: &ChangeRecord) -> bool {
    change.outcome == "ambiguous"
}

/// The texts an item may show at the end: the edit's when it went through,
/// either when its outcome is unknown, else the original.
fn final_texts(item: &ItemRecord) -> Vec<String> {
    let edits: Vec<&ChangeRecord> = item
        .changes
        .iter()
        .filter(|change| change.kind == "edit")
        .collect();
    let mut texts = Vec::new();
    if let Some(edit) = edits.iter().rev().find(|change| ok(change)) {
        texts.push(edit.text.clone().unwrap_or_default());
    } else {
        texts.push(item.text.clone());
        for edit in edits.iter().filter(|change| ambiguous(change)) {
            texts.push(edit.text.clone().unwrap_or_default());
        }
    }
    texts
}

/// `emoji -> accounts that reacted` (certain) and the emojis whose outcome
/// is unknown.
fn expected_reactions(item: &ItemRecord) -> (BTreeMap<String, BTreeSet<String>>, BTreeSet<String>) {
    let mut certain: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unsure = BTreeSet::new();
    for change in item.changes.iter().filter(|change| change.kind == "react") {
        let emoji = change.emoji.clone().unwrap_or_default();
        if ok(change) {
            certain.entry(emoji).or_default().insert(change.by.clone());
        } else if ambiguous(change) {
            unsure.insert(emoji);
        }
    }
    (certain, unsure)
}

fn deletion(item: &ItemRecord) -> Option<bool> {
    let deletes: Vec<&ChangeRecord> = item
        .changes
        .iter()
        .filter(|change| change.kind == "delete")
        .collect();
    if deletes.iter().any(|change| ok(change)) {
        Some(true)
    } else if deletes.iter().any(|change| ambiguous(change)) {
        None
    } else {
        Some(false)
    }
}

fn pin(item: &ItemRecord) -> Option<bool> {
    let pins: Vec<&ChangeRecord> = item
        .changes
        .iter()
        .filter(|change| change.kind == "pin")
        .collect();
    if pins.iter().any(|change| ok(change)) {
        Some(true)
    } else if pins.iter().any(|change| ambiguous(change)) {
        None
    } else {
        Some(false)
    }
}

/// The accounts each account should list as accepted friends at the end.
fn expected_friends(ledger: &Ledger) -> BTreeMap<String, BTreeSet<String>> {
    let mut friends: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let block = ledger.block.as_ref();
    let is_block_pair = |a: &str, b: &str| {
        block.is_some_and(|block| {
            block.blocked_at.is_some()
                && ((block.blocker == a && block.blocked == b)
                    || (block.blocker == b && block.blocked == a))
        })
    };
    for record in ledger
        .friends
        .iter()
        .filter(|record| record.outcome == "accepted")
    {
        if is_block_pair(&record.requester, &record.target) && record.purpose != "refriend" {
            continue;
        }
        let (Some(a), Some(b)) = (
            ledger.account_id(&record.requester),
            ledger.account_id(&record.target),
        ) else {
            continue;
        };
        friends
            .entry(record.requester.clone())
            .or_default()
            .insert(b);
        friends.entry(record.target.clone()).or_default().insert(a);
    }
    friends
}

fn blocked_window(ledger: &Ledger, item: &ItemRecord) -> bool {
    let (Some(block), Some(to), Some(sent)) = (&ledger.block, &item.to, item.sent_at) else {
        return false;
    };
    let pair = (block.blocker == item.from && block.blocked == *to)
        || (block.blocker == *to && block.blocked == item.from);
    let Some(start) = block.blocked_at else {
        return false;
    };
    let end = ledger
        .friends
        .iter()
        .rev()
        .find(|friend| friend.purpose == "refriend")
        .and_then(|friend| friend.decided_at)
        .unwrap_or(u64::MAX);
    pair && sent + 2_000 >= start && sent <= end.saturating_add(2_000)
}

/// Space membership of `account` at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Membership {
    Member,
    Removed,
    Never,
}

fn membership(space: &SpaceRecord, account: &str) -> Membership {
    if space.removed.contains_key(account) {
        Membership::Removed
    } else if space.owner == account
        || space
            .members
            .get(account)
            .is_some_and(|member| member.joined_at.is_some())
    {
        Membership::Member
    } else {
        Membership::Never
    }
}

fn space_expect(config: &Config, space: &SpaceRecord, item: &ItemRecord, account: &str) -> Expect {
    if membership(space, account) != Membership::Member {
        return Expect::Unknown;
    }
    match item.outcome.as_str() {
        "ok" | "ambiguous" => {}
        "skipped" => return Expect::Absent,
        _ => return Expect::Unknown,
    }
    if space.history == "from_grant" && space.owner != account {
        let grace = config.verify.join_grace_ms;
        let member = space.members.get(account);
        let (Some(started), Some(joined), Some(sent)) = (
            member.and_then(|member| member.started_at),
            member.and_then(|member| member.joined_at),
            item.sent_at,
        ) else {
            return Expect::Unknown;
        };
        if sent + grace <= started {
            return Expect::Absent;
        }
        if sent < joined + grace {
            return Expect::Unknown;
        }
    }
    match deletion(item) {
        Some(true) => Expect::Deleted,
        None => Expect::Unknown,
        Some(false) => Expect::Visible,
    }
}

fn dm_expect(ledger: &Ledger, item: &ItemRecord, account: &str) -> Expect {
    let Some(to) = &item.to else {
        return Expect::Unknown;
    };
    if item.from != account && to != account {
        return Expect::Absent;
    }
    match item.outcome.as_str() {
        "ok" | "ambiguous" => {}
        "skipped" => return Expect::Absent,
        _ => return Expect::Unknown,
    }
    if item.forbidden_for_recipient {
        return if to == account {
            Expect::Absent
        } else {
            Expect::Unknown
        };
    }
    if blocked_window(ledger, item) {
        return Expect::Unknown;
    }
    match deletion(item) {
        Some(true) => Expect::Absent,
        None => Expect::Unknown,
        Some(false) => Expect::Visible,
    }
}

/// Item nonce -> where it shows in a view, as `(conversation or channel, message)`.
fn index<'a>(
    groups: impl Iterator<Item = (&'a str, &'a Value)>,
) -> BTreeMap<String, Vec<(String, &'a Value)>> {
    let mut found: BTreeMap<String, Vec<(String, &Value)>> = BTreeMap::new();
    for (group, message) in groups {
        if let Some(item) = text_of(message).and_then(nonce::item_of) {
            found
                .entry(item)
                .or_default()
                .push((group.to_owned(), message));
        }
    }
    found
}

/// Verifies every dump. `dumps` maps a plan device to its view or why it
/// could not be read.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn verify(
    config: &Config,
    plan: &Plan,
    ledger: &Ledger,
    dumps: &BTreeMap<String, Result<Value, String>>,
    attachments: Option<&AttachmentResults>,
) -> Verification {
    let mut result = Verification::default();
    let friends = expected_friends(ledger);
    // Ambiguous sends count once any device of the sender shows them.
    let mut shown_by_sender: BTreeSet<String> = BTreeSet::new();
    for device in &plan.devices {
        let Some(Ok(dump)) = dumps.get(&device.id) else {
            continue;
        };
        for conversation in dump["dms"].as_array().into_iter().flatten() {
            for message in conversation["messages"].as_array().into_iter().flatten() {
                if message["direction"] == "outgoing"
                    && let Some(item) = text_of(message).and_then(nonce::item_of)
                {
                    shown_by_sender.insert(item);
                }
            }
        }
        for detail in dump["spaceDetails"].as_array().into_iter().flatten() {
            for channel in detail["channels"].as_array().into_iter().flatten() {
                for message in channel["messages"].as_array().into_iter().flatten() {
                    if ledger.account_id(&device.account).as_deref()
                        == message["authorAccountId"].as_str()
                        && let Some(item) = text_of(message).and_then(nonce::item_of)
                    {
                        shown_by_sender.insert(item);
                    }
                }
            }
        }
    }
    let settle = |expect: Expect, item: &ItemRecord| -> Expect {
        if item.outcome == "ambiguous"
            && expect != Expect::Absent
            && !shown_by_sender.contains(&item.nonce)
        {
            Expect::Unknown
        } else {
            expect
        }
    };
    // Space messages by id, to recognize a deleted one (no text) as its item.
    let mut space_items_by_operation: BTreeMap<String, String> = BTreeMap::new();
    for device in &plan.devices {
        let Some(Ok(dump)) = dumps.get(&device.id) else {
            continue;
        };
        for detail in dump["spaceDetails"].as_array().into_iter().flatten() {
            for channel in detail["channels"].as_array().into_iter().flatten() {
                for message in channel["messages"].as_array().into_iter().flatten() {
                    if let (Some(item), Some(operation)) = (
                        text_of(message).and_then(nonce::item_of),
                        message["createOperationId"].as_str(),
                    ) {
                        space_items_by_operation.insert(operation.to_owned(), item);
                    }
                }
            }
        }
    }

    for device in &plan.devices {
        let account = device.account.as_str();
        let account_id = ledger.account_id(account);
        let dump = match dumps.get(&device.id) {
            Some(Ok(dump)) => dump,
            Some(Err(error)) => {
                result.find(
                    "dump_failed",
                    true,
                    &device.id,
                    account,
                    None,
                    error.clone(),
                );
                continue;
            }
            None => {
                result.find(
                    "dump_failed",
                    true,
                    &device.id,
                    account,
                    None,
                    "no dump".to_owned(),
                );
                continue;
            }
        };
        let Some(account_id) = account_id else {
            continue;
        };
        let snapshot_account = &dump["snapshot"]["account"];
        result.check("account");
        if snapshot_account["state"] != "ready"
            || snapshot_account["accountId"] != account_id.as_str()
        {
            result.find(
                "account_state",
                true,
                &device.id,
                account,
                None,
                format!(
                    "state {} account {} (expected {account_id})",
                    snapshot_account["state"], snapshot_account["accountId"]
                ),
            );
            continue;
        }

        // Devices.
        result.check("devices");
        let listed: BTreeSet<String> = snapshot_account["devices"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["status"] == "active")
            .filter_map(|item| item["deviceId"].as_str().map(str::to_owned))
            .collect();
        let expected_devices = ledger.device_ids_of(account);
        if listed != expected_devices {
            result.find(
                "devices_mismatch",
                true,
                &device.id,
                account,
                None,
                format!(
                    "missing {:?}, extra {:?}",
                    expected_devices.difference(&listed).collect::<Vec<_>>(),
                    listed.difference(&expected_devices).collect::<Vec<_>>()
                ),
            );
        }

        // Friends.
        result.check("friends");
        let contacts = snapshot_account["contacts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let accepted: BTreeSet<String> = contacts
            .iter()
            .filter(|contact| contact["state"] == "accepted")
            .filter_map(|contact| contact["accountId"].as_str().map(str::to_owned))
            .collect();
        let expected = friends.get(account).cloned().unwrap_or_default();
        if accepted != expected {
            result.find(
                "friends_mismatch",
                true,
                &device.id,
                account,
                None,
                format!(
                    "missing {:?}, extra {:?}",
                    expected.difference(&accepted).collect::<Vec<_>>(),
                    accepted.difference(&expected).collect::<Vec<_>>()
                ),
            );
        }
        for record in ledger
            .friends
            .iter()
            .filter(|record| record.outcome == "declined" && record.target == account)
        {
            result.check("decline_state");
            let Some(requester) = ledger.account_id(&record.requester) else {
                continue;
            };
            let state = contacts
                .iter()
                .find(|contact| contact["accountId"] == requester.as_str())
                .map(|contact| contact["state"].clone());
            if state.as_ref().is_none_or(|state| *state != "ignored") {
                result.find(
                    "decline_state",
                    false,
                    &device.id,
                    account,
                    None,
                    format!(
                        "declined request from {} shows as {state:?}",
                        record.requester
                    ),
                );
            }
        }
        if let Some(block) = &ledger.block
            && block.blocker == account
            && block.blocked_at.is_some()
            && block.unblocked_at.is_none()
        {
            result.check("block_state");
            let blocked = ledger.account_id(&block.blocked).unwrap_or_default();
            let blocked_state = contacts
                .iter()
                .find(|contact| contact["accountId"] == blocked.as_str())
                .map(|contact| contact["state"].clone());
            if blocked_state
                .as_ref()
                .is_none_or(|state| *state != "blocked")
            {
                result.find(
                    "block_state",
                    true,
                    &device.id,
                    account,
                    None,
                    format!("blocked account shows as {blocked_state:?}"),
                );
            }
        }

        // DMs.
        let dm_groups = dump["dms"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|conversation| {
                let peer = conversation["peer"].as_str().unwrap_or_default();
                conversation["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(move |message| (peer, message))
            });
        let dm_index = index(dm_groups);
        for conversation in dump["dms"].as_array().into_iter().flatten() {
            if conversation.get("error").is_some() {
                result.find(
                    "dm_read_failed",
                    true,
                    &device.id,
                    account,
                    None,
                    format!(
                        "conversation with {}: {}",
                        conversation["peer"], conversation["error"]
                    ),
                );
            }
        }
        for item in ledger.items.values().filter(|item| item.kind == "dm") {
            let expect = settle(dm_expect(ledger, item, account), item);
            let shown = dm_index.get(&item.nonce);
            match expect {
                Expect::Visible => {
                    result.check("dm_item");
                    if item.device.as_deref() != Some(device.id.as_str()) {
                        result.visible.push((item.nonce.clone(), device.id.clone()));
                    }
                    let Some(shown) = shown else {
                        result.find(
                            "dm_missing",
                            true,
                            &device.id,
                            account,
                            Some(item),
                            format!(
                                "from {} ({}) to {} sent at {:?} path {:?}; this device online at send: {}",
                                item.from,
                                item.device.clone().unwrap_or_default(),
                                item.to.clone().unwrap_or_default(),
                                item.sent_at,
                                item.delivery_path,
                                item.sent_at.is_some_and(|at| ledger.online_at(&device.id, at)),
                            ),
                        );
                        continue;
                    };
                    if shown.len() > 1 {
                        result.find(
                            "dm_duplicate",
                            true,
                            &device.id,
                            account,
                            Some(item),
                            format!(
                                "shows {} times (send attempts {})",
                                shown.len(),
                                item.attempts
                            ),
                        );
                    }
                    if item.device.as_deref() != Some(device.id.as_str()) {
                        result.shown.push((item.nonce.clone(), device.id.clone()));
                    }
                    let (peer, message) = &shown[0];
                    let other = if item.from == account {
                        item.to.clone().unwrap_or_default()
                    } else {
                        item.from.clone()
                    };
                    let other_id = ledger.account_id(&other).unwrap_or_default();
                    if *peer != other_id {
                        result.find(
                            "dm_wrong_conversation",
                            true,
                            &device.id,
                            account,
                            Some(item),
                            format!("shows in the conversation with {peer}, expected {other_id}"),
                        );
                    }
                    check_text(&mut result, &device.id, account, item, message);
                    check_reactions(
                        &mut result,
                        &device.id,
                        account,
                        item,
                        message,
                        ledger,
                        "dm",
                    );
                    check_files(
                        &mut result,
                        &device.id,
                        account,
                        item,
                        &message["attachments"],
                        "dm",
                    );
                }
                Expect::Absent | Expect::Deleted => {
                    result.check("dm_absent");
                    if shown.is_some() {
                        let category = if item.forbidden_for_recipient {
                            "block_leak"
                        } else if deletion(item) == Some(true) {
                            "dm_not_deleted"
                        } else {
                            "dm_unexpected"
                        };
                        result.find(
                            category,
                            true,
                            &device.id,
                            account,
                            Some(item),
                            format!("shows, but should not (outcome {})", item.outcome),
                        );
                    }
                }
                Expect::Unknown => {}
            }
        }
        for nonce_value in dm_index.keys() {
            if !ledger.items.contains_key(nonce_value) {
                result.find(
                    "unknown_item",
                    true,
                    &device.id,
                    account,
                    None,
                    format!("DM marker {nonce_value} is in no ledger entry"),
                );
            }
        }

        // Spaces.
        let listed_spaces: BTreeMap<String, &Value> = dump["spaces"]["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|space| space["spaceId"].as_str().map(|id| (id.to_owned(), space)))
            .collect();
        for space in ledger.spaces.values() {
            let Some(space_id) = &space.space_id else {
                continue;
            };
            let status = membership(space, account);
            let listed = listed_spaces.get(space_id);
            let listed_member = listed.is_some_and(|summary| summary["isMember"] == true);
            result.check("space_membership");
            match status {
                Membership::Member if !listed_member => {
                    let syncing = dump["spaces"]["syncing"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|syncing| syncing["spaceId"] == space_id.as_str())
                        .map(|syncing| syncing["state"].clone());
                    result.find(
                        "space_membership_missing",
                        true,
                        &device.id,
                        account,
                        None,
                        format!(
                            "{} ({space_id}) not listed as joined; listed {} syncing {syncing:?}",
                            space.plan_id,
                            listed.is_some()
                        ),
                    );
                    continue;
                }
                Membership::Removed | Membership::Never if listed_member => {
                    result.find(
                        "space_membership_unexpected",
                        true,
                        &device.id,
                        account,
                        None,
                        format!(
                            "{} still lists the account as a member ({})",
                            space.plan_id,
                            space
                                .removed
                                .get(account)
                                .map_or("never joined", |(kind, _)| kind.as_str())
                        ),
                    );
                    continue;
                }
                Membership::Member => {}
                _ => continue,
            }
            let Some(detail) = dump["spaceDetails"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|detail| detail["spaceId"] == space_id.as_str())
            else {
                result.find(
                    "space_detail_missing",
                    true,
                    &device.id,
                    account,
                    None,
                    space.plan_id.clone(),
                );
                continue;
            };
            // Members.
            result.check("space_members");
            let members: BTreeSet<String> = detail["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|member| member["accountId"].as_str().map(str::to_owned))
                .collect();
            let expected_members: BTreeSet<String> = std::iter::once(space.owner.clone())
                .chain(space.members.keys().cloned())
                .filter(|member| membership(space, member) == Membership::Member)
                .filter_map(|member| ledger.account_id(&member))
                .collect();
            if members != expected_members {
                result.find(
                    "space_members_mismatch",
                    true,
                    &device.id,
                    account,
                    None,
                    format!(
                        "{}: missing {:?}, extra {:?}",
                        space.plan_id,
                        expected_members.difference(&members).collect::<Vec<_>>(),
                        members.difference(&expected_members).collect::<Vec<_>>()
                    ),
                );
            }
            if space.history_set {
                result.check("space_join_policy");
                if detail["joinPolicy"] != space.join_policy.as_str() {
                    result.find(
                        "space_join_policy_mismatch",
                        true,
                        &device.id,
                        account,
                        None,
                        format!(
                            "{}: {} (expected {})",
                            space.plan_id, detail["joinPolicy"], space.join_policy
                        ),
                    );
                }
                result.check("space_history_policy");
                if detail["historyPolicy"] != space.history.as_str() {
                    result.find(
                        "space_history_policy_mismatch",
                        true,
                        &device.id,
                        account,
                        None,
                        format!(
                            "{}: {} (expected {})",
                            space.plan_id, detail["historyPolicy"], space.history
                        ),
                    );
                }
            }
            for (role_id, target, _) in &space.roles {
                if membership(space, target) != Membership::Member {
                    continue;
                }
                result.check("space_role");
                let target_id = ledger.account_id(target).unwrap_or_default();
                let holds = detail["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|member| member["accountId"] == target_id.as_str())
                    .is_some_and(|member| {
                        member["roleIds"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|role| role == role_id.as_str())
                    });
                if !holds {
                    result.find(
                        "space_role_mismatch",
                        true,
                        &device.id,
                        account,
                        None,
                        format!("{}: {target} does not hold role {role_id}", space.plan_id),
                    );
                }
            }
            for channel in detail["channels"].as_array().into_iter().flatten() {
                if channel.get("error").is_some() {
                    result.find(
                        "space_read_failed",
                        true,
                        &device.id,
                        account,
                        None,
                        format!(
                            "{} channel {}: {}",
                            space.plan_id, channel["channelId"], channel["error"]
                        ),
                    );
                }
            }
            // Messages, by marker; a deleted one (no text) by its id.
            let mut by_item: BTreeMap<String, Vec<(String, &Value)>> = BTreeMap::new();
            for channel in detail["channels"].as_array().into_iter().flatten() {
                let channel_id = channel["channelId"].as_str().unwrap_or_default();
                for message in channel["messages"].as_array().into_iter().flatten() {
                    let item = text_of(message).and_then(nonce::item_of).or_else(|| {
                        message["createOperationId"]
                            .as_str()
                            .and_then(|operation| space_items_by_operation.get(operation).cloned())
                    });
                    if let Some(item) = item {
                        by_item
                            .entry(item)
                            .or_default()
                            .push((channel_id.to_owned(), message));
                    }
                }
            }
            for item in ledger.items.values().filter(|item| {
                item.kind == "space" && item.space.as_deref() == Some(space.plan_id.as_str())
            }) {
                let expect = settle(space_expect(config, space, item, account), item);
                let shown = by_item.get(&item.nonce);
                match expect {
                    Expect::Visible => {
                        result.check("space_item");
                        if item.device.as_deref() != Some(device.id.as_str()) {
                            result.visible.push((item.nonce.clone(), device.id.clone()));
                        }
                        let Some(shown) = shown else {
                            result.find(
                                "space_missing",
                                true,
                                &device.id,
                                account,
                                Some(item),
                                format!(
                                    "{} by {} ({}) sent at {:?}; joined at {:?}; this device online at send: {}",
                                    space.plan_id,
                                    item.from,
                                    item.device.clone().unwrap_or_default(),
                                    item.sent_at,
                                    space.members.get(account).and_then(|member| member.joined_at),
                                    item.sent_at.is_some_and(|at| ledger.online_at(&device.id, at)),
                                ),
                            );
                            continue;
                        };
                        if shown.len() > 1 {
                            result.find(
                                "space_duplicate",
                                true,
                                &device.id,
                                account,
                                Some(item),
                                format!(
                                    "shows {} times (send attempts {})",
                                    shown.len(),
                                    item.attempts
                                ),
                            );
                        }
                        let (channel, message) = &shown[0];
                        if item.channel.as_deref() != Some(channel.as_str()) {
                            result.find(
                                "space_wrong_channel",
                                true,
                                &device.id,
                                account,
                                Some(item),
                                format!("in channel {channel}, expected {:?}", item.channel),
                            );
                        }
                        let kind = message["content"]["kind"].as_str().unwrap_or_default();
                        if kind != "available" {
                            result.find(
                                "space_unreadable",
                                true,
                                &device.id,
                                account,
                                Some(item),
                                format!("content is {kind}"),
                            );
                            continue;
                        }
                        if item.device.as_deref() != Some(device.id.as_str()) {
                            result.shown.push((item.nonce.clone(), device.id.clone()));
                        }
                        check_text(&mut result, &device.id, account, item, message);
                        let edited = item
                            .changes
                            .iter()
                            .any(|change| change.kind == "edit" && ok(change));
                        let unsure = item
                            .changes
                            .iter()
                            .any(|change| change.kind == "edit" && ambiguous(change));
                        if !unsure && message["edited"] != edited {
                            result.find(
                                "space_edited_flag",
                                false,
                                &device.id,
                                account,
                                Some(item),
                                format!("edited flag {} (expected {edited})", message["edited"]),
                            );
                        }
                        check_reactions(
                            &mut result,
                            &device.id,
                            account,
                            item,
                            message,
                            ledger,
                            "space",
                        );
                        if let Some(pinned) = pin(item) {
                            result.check("space_pin");
                            if message["pinned"] != pinned {
                                result.find(
                                    "space_pin_mismatch",
                                    true,
                                    &device.id,
                                    account,
                                    Some(item),
                                    format!("pinned {} (expected {pinned})", message["pinned"]),
                                );
                            }
                        }
                        check_files(
                            &mut result,
                            &device.id,
                            account,
                            item,
                            &message["content"]["attachments"],
                            "space",
                        );
                    }
                    Expect::Deleted => {
                        result.check("space_deleted");
                        if let Some(shown) = shown
                            && shown
                                .iter()
                                .any(|(_, message)| message["content"]["kind"] != "deleted")
                        {
                            result.find(
                                "space_not_deleted",
                                true,
                                &device.id,
                                account,
                                Some(item),
                                "still shows its content".to_owned(),
                            );
                        }
                    }
                    Expect::Absent => {
                        result.check("space_absent");
                        if let Some(shown) = shown {
                            let readable = shown
                                .iter()
                                .any(|(_, message)| message["content"]["kind"] == "available");
                            let category = if item.outcome == "skipped" {
                                "space_unexpected"
                            } else {
                                "space_history_leak"
                            };
                            result.find(
                                category,
                                readable,
                                &device.id,
                                account,
                                Some(item),
                                format!(
                                    "sent at {:?} before the join started at {:?}; shows (readable: {readable})",
                                    item.sent_at,
                                    space.members.get(account).and_then(|member| member.started_at)
                                ),
                            );
                        }
                    }
                    Expect::Unknown => {}
                }
            }
            for item_nonce in by_item.keys() {
                if !ledger.items.contains_key(item_nonce) {
                    result.find(
                        "unknown_item",
                        true,
                        &device.id,
                        account,
                        None,
                        format!("channel marker {item_nonce} is in no ledger entry"),
                    );
                }
            }
        }
    }

    // Files.
    if let Some(attachments) = attachments {
        // The departing authors' files members opened just before the
        // removal, the author still a member: a failure there is a member
        // who could not open a file (or one whose message had not reached
        // that device yet), reported soft.
        for space in ledger.spaces.values() {
            for prefetch in &space.prefetched {
                result.check("file_prefetch");
                if !prefetch.ok {
                    result.find(
                        "file_prefetch_failed",
                        false,
                        &prefetch.device,
                        &prefetch.account,
                        ledger.items.get(&prefetch.item),
                        format!(
                            "{} before {}'s removal: {}",
                            prefetch.file,
                            prefetch.author,
                            prefetch.error.as_deref().unwrap_or_default()
                        ),
                    );
                }
            }
        }
        for ((device, item_nonce, file), outcome) in attachments {
            let Some(item) = ledger.items.get(item_nonce) else {
                continue;
            };
            let Some(expected) = item.files.iter().find(|candidate| candidate.name == *file) else {
                continue;
            };
            let account = ledger
                .devices
                .get(device)
                .map(|record| record.account.clone())
                .unwrap_or_default();
            result.check("file_content");
            // A file of an author who left or was kicked: the members that
            // still are, and opened it just before (`prefetch_before_removal`),
            // are its holders.
            let departed = item
                .space
                .as_deref()
                .and_then(|space| ledger.spaces.get(space))
                .and_then(|space| {
                    let removal = space.removed.get(&item.from)?;
                    let holders: Vec<&str> = space
                        .prefetched
                        .iter()
                        .filter(|prefetch| {
                            prefetch.ok
                                && prefetch.item == *item_nonce
                                && prefetch.file == *file
                                && membership(space, &prefetch.account) == Membership::Member
                        })
                        .map(|prefetch| prefetch.device.as_str())
                        .collect();
                    Some((removal, holders))
                });
            if let Some((_, holders)) = &departed
                && !holders.is_empty()
                && !holders.contains(&device.as_str())
            {
                result.check("file_after_author_left");
            }
            match outcome {
                Ok((sha256, size)) => {
                    if *sha256 != expected.sha256 || *size != expected.size {
                        result.find(
                            "file_hash_mismatch",
                            true,
                            device,
                            &account,
                            Some(item),
                            format!(
                                "{file}: {size} bytes {sha256}, expected {} bytes {}",
                                expected.size, expected.sha256
                            ),
                        );
                    }
                }
                Err(error) => {
                    // Who could have served it: the sender, and whether it
                    // is still in the Space; after it left, the members that
                    // opened the file before.
                    let author = match (&departed, item.space.as_deref()) {
                        (Some(((kind, at), holders)), _) => format!(
                            "; author {} ({kind} at {at}), held since by {}",
                            item.from,
                            if holders.is_empty() {
                                "nobody".to_owned()
                            } else {
                                holders.join(", ")
                            }
                        ),
                        (None, Some(_)) => format!("; author {} still a member", item.from),
                        (None, None) => format!("; sender {}", item.from),
                    };
                    // Nobody but the departed author held it: no one can
                    // serve it, by design.
                    let unheld = departed
                        .as_ref()
                        .is_some_and(|(_, holders)| holders.is_empty());
                    result.find(
                        if unheld {
                            "file_unheld_after_author_left"
                        } else {
                            "file_fetch_failed"
                        },
                        !unheld,
                        device,
                        &account,
                        Some(item),
                        format!(
                            "{file} ({} bytes) sent from {}: {error}{author}",
                            expected.size,
                            item.device.clone().unwrap_or_default()
                        ),
                    );
                }
            }
        }
    }
    result
}

fn check_text(
    result: &mut Verification,
    device: &str,
    account: &str,
    item: &ItemRecord,
    message: &Value,
) {
    result.check("text");
    let shown = text_of(message).unwrap_or_default();
    let allowed = final_texts(item);
    if !allowed.iter().any(|text| text == shown) {
        let category = if item.changes.iter().any(|change| change.kind == "edit") {
            "edit_not_applied"
        } else {
            "text_mismatch"
        };
        result.find(
            category,
            true,
            device,
            account,
            Some(item),
            format!("shows {shown:?}, expected one of {allowed:?}"),
        );
    }
}

fn check_reactions(
    result: &mut Verification,
    device: &str,
    account: &str,
    item: &ItemRecord,
    message: &Value,
    _ledger: &Ledger,
    kind: &str,
) {
    let (certain, unsure) = expected_reactions(item);
    if certain.is_empty()
        && unsure.is_empty()
        && message["reactions"].as_array().is_none_or(Vec::is_empty)
    {
        return;
    }
    result.check("reactions");
    let shown: BTreeMap<String, (u64, bool)> = message["reactions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|reaction| {
            Some((
                reaction["emoji"].as_str()?.to_owned(),
                (
                    reaction["count"].as_u64().unwrap_or(0),
                    reaction["reactedByMe"].as_bool().unwrap_or(false),
                ),
            ))
        })
        .collect();
    let mut problems = Vec::new();
    for (emoji, accounts) in &certain {
        if unsure.contains(emoji) {
            continue;
        }
        let expected = (accounts.len() as u64, accounts.contains(account));
        match shown.get(emoji) {
            Some(found) if *found == expected => {}
            found => problems.push(format!("{emoji}: shows {found:?}, expected {expected:?}")),
        }
    }
    for emoji in shown.keys() {
        if !certain.contains_key(emoji) && !unsure.contains(emoji) {
            problems.push(format!("{emoji}: shows, expected none"));
        }
    }
    if !problems.is_empty() {
        result.find(
            &format!("{kind}_reactions_mismatch"),
            true,
            device,
            account,
            Some(item),
            problems.join("; "),
        );
    }
}

fn check_files(
    result: &mut Verification,
    device: &str,
    account: &str,
    item: &ItemRecord,
    listed: &Value,
    kind: &str,
) {
    if item.files.is_empty() && listed.as_array().is_none_or(Vec::is_empty) {
        return;
    }
    result.check("file_listing");
    let shown: BTreeSet<(String, u64)> = listed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            Some((
                file["fileName"].as_str()?.to_owned(),
                file["plaintextBytes"].as_u64().unwrap_or(0),
            ))
        })
        .collect();
    let expected: BTreeSet<(String, u64)> = item
        .files
        .iter()
        .map(|file| (file.name.clone(), file.size))
        .collect();
    // A Space attachment's `plaintextBytes` is its container's plaintext:
    // the file plus the channel object's identity prefix, by design
    // (`hub_app::ScopedMessageAttachmentReference::plaintext_bytes`); the
    // file's own size is checked when it is fetched and hashed.
    let matches = if kind == "space" {
        shown.len() == expected.len()
            && expected.iter().all(|(name, size)| {
                shown.iter().any(|(shown_name, shown_size)| {
                    shown_name == name && *shown_size >= *size && *shown_size <= size + 1_024
                })
            })
    } else {
        shown == expected
    };
    if !matches {
        result.find(
            &format!("{kind}_files_mismatch"),
            true,
            device,
            account,
            Some(item),
            format!("lists {shown:?}, expected {expected:?}"),
        );
    }
}

/// The `(device, item, file)` fetches to make: every file of every item
/// expected visible on a device other than the sending one, sampled.
#[must_use]
pub fn attachment_plan(
    config: &Config,
    ledger: &Ledger,
    verification: &Verification,
) -> BTreeMap<String, Vec<(String, String)>> {
    let mut plan: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut rng = crate::prng::Rng::stream(config.seed, "attachment-sample");
    for (item_nonce, device) in &verification.shown {
        let Some(item) = ledger.items.get(item_nonce) else {
            continue;
        };
        for file in &item.files {
            if config.verify.attachment_share < 1.0 && !rng.chance(config.verify.attachment_share) {
                continue;
            }
            plan.entry(device.clone())
                .or_default()
                .push((item_nonce.clone(), file.name.clone()));
        }
    }
    plan
}
