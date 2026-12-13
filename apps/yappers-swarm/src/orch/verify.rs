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
//!   set, history policy, role assignments and the channels created during
//!   the activity window (`--chaos`). A message shows on every
//!   device of every member, in its channel, readable, with its final text,
//!   reactions, pin and files; a deleted one shows as deleted or not at all.
//!   A channel with an anchored history shows content signed at or after
//!   its actual membership or grant anchor. Both times come from
//!   admitted operations; no wall-clock uncertainty window is excluded.
//! - **Friends**: each device's accepted contacts are exactly the account's
//!   accepted friendships (the blocked pair counts only once befriended
//!   again); a declined request (ignored, then retired) shows no contact
//!   entry on the decliner's devices, or `ignored` while its retirement is
//!   deferred; any other state is reported (soft).
//! - **Devices**: each device lists exactly its account's devices as active.
//! - **Files**: every expected file that was fetched on a device hashes to
//!   the SHA-256 of the bytes sent. A file whose author left or was kicked
//!   must stay fetchable when a member that stays opened it before the
//!   removal; one nobody else held is reported soft
//!   (`file_unheld_after_author_left`).
//! - Any marker in a view that the ledger does not hold is reported.
//! - **Catch-up** (`--chaos`, [`verify_catch_up`]): a device back from an
//!   episode is judged by the same rules on what changed while it was away
//!   (items sent or changed, members joining or removed, roles, channels,
//!   friends), as of its ready event, plus the order of what it lists.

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
    /// People in the Space under check that the swarm did not create (a share
    /// link joiner, the owner's watch client). They can add a reaction of
    /// their own, so a count may exceed the plan by up to this many.
    #[serde(skip)]
    pub outside_reactors: u64,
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
/// is unknown. In a Space (`space`), a reaction counts only while its
/// reactor is a member at the end: a leave, kick or ban removes its
/// reactions everywhere (owner decision 2026-10-19, #51), and one who
/// rejoined is counted for what it reacted after the rejoin.
fn expected_reactions(
    item: &ItemRecord,
    space: Option<&SpaceRecord>,
) -> (BTreeMap<String, BTreeSet<String>>, BTreeSet<String>) {
    let mut certain: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unsure = BTreeSet::new();
    for change in item
        .changes
        .iter()
        .filter(|change| change.kind == "react")
        .filter(|change| space.is_none_or(|space| reaction_stands(space, change)))
    {
        let emoji = change.emoji.clone().unwrap_or_default();
        if ok(change) {
            let accounts = certain.entry(emoji).or_default();
            if change.present.unwrap_or(true) {
                accounts.insert(change.by.clone());
            } else {
                accounts.remove(&change.by);
            }
        } else if ambiguous(change) {
            unsure.insert(emoji);
        }
    }
    certain.retain(|_, accounts| !accounts.is_empty());
    (certain, unsure)
}

/// Whether a Space reaction `change` still stands at the end: its reactor is
/// a member then and, if it was ever removed, rejoined before reacting.
fn reaction_stands(space: &SpaceRecord, change: &ChangeRecord) -> bool {
    let joined = space
        .members
        .get(&change.by)
        .and_then(|member| member.joined_at);
    match space.removed.get(&change.by) {
        None => space.owner == change.by || joined.is_some(),
        Some((_, removed_at)) => joined
            .is_some_and(|joined| joined > *removed_at && change.at.is_some_and(|at| at >= joined)),
    }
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

fn expects_live_account(ledger: &Ledger, device: &str) -> bool {
    !(ledger.life && ledger.life_removed_devices.contains(device))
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

/// Whether a declined request's requester shows on the decliner's devices
/// as the app intends: a decline is the app's IGNORE, which retires the
/// ended pair at once (`hub-app` `FriendPrivateDecisionAuthoring::ignore`,
/// then `retire_ended_best_effort`), and a retired peer has no contact entry
/// at all (the desktop's `assert_retired_ignored`: the contacts list is
/// empty). An `ignored` entry is the same decision whose retirement was
/// deferred (best effort: the signed history stays), so it passes too;
/// anything else (`pending`, `accepted`, `blocked`) did not take the decline.
fn decline_shown_as_intended(state: Option<&Value>) -> bool {
    state.is_none_or(|state| *state == "ignored")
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

pub use super::history::entitles as history_entitles;
pub use super::history::judges as history_judges;

fn history_view(
    result: &mut Verification,
    detail: &Value,
    device: &str,
    account: &str,
    space: &SpaceRecord,
) -> Option<BTreeMap<String, super::history::ChannelHistory>> {
    let histories = super::history::channels(&detail["history"]).and_then(|histories| {
        // The plan creates public channels; the UI also lists only channels it can read.
        let listed = detail["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|channel| channel["channelId"].as_str());
        for channel in space
            .channels
            .iter()
            .filter_map(Option::as_deref)
            .chain(listed)
        {
            match histories.get(channel) {
                None => return Err(format!("no signed history evidence for channel {channel}")),
                Some(super::history::ChannelHistory::NoAccess) => {
                    return Err(format!(
                        "member cannot read public/listed channel {channel}"
                    ));
                }
                _ => {}
            }
        }
        Ok(histories)
    });
    match histories {
        Ok(histories) => Some(histories),
        Err(error) => {
            result.find(
                "space_history_evidence",
                true,
                device,
                account,
                None,
                format!("{}: {error}; {}", space.plan_id, detail["historyError"]),
            );
            None
        }
    }
}

fn space_expect(
    result: &mut Verification,
    device: &str,
    space: &SpaceRecord,
    item: &ItemRecord,
    account: &str,
    history: Option<&super::history::ChannelHistory>,
) -> Expect {
    use super::history::ChannelHistory;
    if membership(space, account) != Membership::Member {
        return Expect::Unknown;
    }
    match item.outcome.as_str() {
        "ok" | "ambiguous" => {}
        "skipped" => return Expect::Absent,
        _ => return Expect::Unknown,
    }
    let visible = match history {
        Some(ChannelHistory::NoAccess) => Some(false),
        Some(ChannelHistory::AllRetained) => Some(true),
        Some(history) => match item.created_at_ms.map(|created| history.judges(created)) {
            // Signed inside the history floor's skew window: it may show either way.
            Some(None) => return Expect::Unknown,
            judged => judged.flatten(),
        },
        None => None,
    };
    let Some(visible) = visible else {
        result.find(
            "space_history_evidence",
            true,
            device,
            account,
            Some(item),
            "missing signed channel history or create time".into(),
        );
        return Expect::Unknown;
    };
    if !visible {
        return Expect::Absent;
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
    let space_items_by_operation =
        operations_index(
            plan.devices
                .iter()
                .filter_map(|device| match dumps.get(&device.id) {
                    Some(Ok(dump)) => Some(dump),
                    _ => None,
                }),
        );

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
        // A planned spare that never paired has no account; the life oracle
        // reports a base account that never became ready.
        if ledger.life && ledger.life_unpaired.contains(&device.id) {
            continue;
        }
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

        // Devices. A device removed during the run still lists itself active
        // in its own stale snapshot; only the account's remaining devices
        // can show the removal or the final account-wide friend set.
        let live_account = expects_live_account(ledger, &device.id);
        if live_account {
            result.check("devices");
            let listed: BTreeSet<String> = snapshot_account["devices"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["status"] == "active")
                .filter_map(|item| item["deviceId"].as_str().map(str::to_owned))
                .collect();
            let expected_devices = if ledger.life {
                ledger
                    .life_devices
                    .get(account)
                    .cloned()
                    .unwrap_or_default()
            } else {
                ledger.device_ids_of(account)
            };
            // A failed spare pairing can leave a half-registered active id
            // on the account. It belongs to no planned device, so it is not
            // compared as one; every expected device still is.
            let listed: BTreeSet<String> = if ledger.life {
                listed
                    .difference(&ledger.life_ignored_device_ids)
                    .cloned()
                    .collect()
            } else {
                listed
            };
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
        }

        // Friends.
        if live_account {
            result.check("friends");
        }
        let contacts = snapshot_account["contacts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let accepted: BTreeSet<String> = contacts
            .iter()
            .filter(|contact| contact["state"] == "accepted")
            .filter_map(|contact| contact["accountId"].as_str().map(str::to_owned))
            .filter(|account_id| !ledger.allow_outside_accounts || ledger.knows_account(account_id))
            .collect();
        let expected = if ledger.life {
            ledger
                .life_friends
                .get(account)
                .cloned()
                .unwrap_or_default()
        } else {
            friends.get(account).cloned().unwrap_or_default()
        };
        if live_account && accepted != expected {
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
            if !decline_shown_as_intended(state.as_ref()) {
                result.find(
                    "decline_state",
                    false,
                    &device.id,
                    account,
                    None,
                    format!(
                        "declined request from {} shows as {state:?} (a retired decline shows no entry, one whose retirement waits shows `ignored`)",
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
        let dm_index = dm_view(dump);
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
            judge_dm(
                &mut result,
                ledger,
                &device.id,
                account,
                item,
                expect,
                dm_index.get(&item.nonce),
            );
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
            let mut members: BTreeSet<String> = detail["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|member| member["accountId"].as_str().map(str::to_owned))
                .collect();
            if ledger.allow_outside_accounts {
                members.retain(|account_id| ledger.knows_account(account_id));
            }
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
            for channel in &space.created_channels {
                result.check("space_channel");
                if !channel_listed(detail, &channel.channel_id) {
                    result.find(
                        "space_channel_missing",
                        true,
                        &device.id,
                        account,
                        None,
                        format!(
                            "{}: channel {} ({}) created at {} is not listed",
                            space.plan_id, channel.name, channel.channel_id, channel.at
                        ),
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
            let Some(histories) = history_view(&mut result, detail, &device.id, account, space)
            else {
                continue;
            };
            let by_item = space_view(detail, &space_items_by_operation);
            for item in ledger.items.values().filter(|item| {
                item.kind == "space" && item.space.as_deref() == Some(space.plan_id.as_str())
            }) {
                let history = item.channel.as_deref().and_then(|id| histories.get(id));
                let expect = settle(
                    space_expect(&mut result, &device.id, space, item, account, history),
                    item,
                );
                result.outside_reactors = outside_member_count(ledger, detail);
                judge_space(
                    &mut result,
                    ledger,
                    space,
                    &device.id,
                    account,
                    item,
                    expect,
                    history,
                    by_item.get(&item.nonce),
                );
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
                    // Life mode ends what a DM file needs by design: the life
                    // loop removed the sending device (the only holder until
                    // someone fetches), or the two accounts are no longer
                    // friends at the end (a block, an unfriend), and the app
                    // fetches DM files from contacts only.
                    let life_ended = if item.space.is_none() && ledger.life {
                        life_dm_file_ended(ledger, item)
                    } else {
                        None
                    };
                    let removed = ledger.life && ledger.life_removed_devices.contains(device);
                    let (category, hard) = match (unheld, life_ended) {
                        (true, _) => ("file_unheld_after_author_left", false),
                        (false, Some(category)) => (category, false),
                        // A removed device is no longer the account's: it fetches nothing.
                        (false, None) if removed => ("file_on_removed_device", false),
                        (false, None) => ("file_fetch_failed", true),
                    };
                    result.find(
                        category,
                        hard,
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

/// Why a life run legitimately cannot fetch a DM file at the end, if it cannot:
/// the sending device was removed from its account, or the two accounts are
/// not friends any more.
fn life_dm_file_ended(ledger: &Ledger, item: &ItemRecord) -> Option<&'static str> {
    if item
        .device
        .as_ref()
        .is_some_and(|device| ledger.life_removed_devices.contains(device))
    {
        return Some("file_unheld_after_sender_device_removed");
    }
    let to = item.to.as_deref()?;
    let to_id = ledger.account_id(to)?;
    let friends = ledger
        .life_friends
        .get(&item.from)
        .is_some_and(|friends| friends.contains(&to_id));
    (!friends).then_some("file_after_friendship_ended")
}

/// Item nonce -> where a device's view shows it among its conversations, as
/// `(peer, message)`.
fn dm_view(dump: &Value) -> BTreeMap<String, Vec<(String, &Value)>> {
    let groups = dump["dms"]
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
    index(groups)
}

/// Every Space message's create operation id -> its item, over `dumps`, to
/// recognize a deleted message (no text) as its item.
fn operations_index<'a>(dumps: impl Iterator<Item = &'a Value>) -> BTreeMap<String, String> {
    let mut items = BTreeMap::new();
    for dump in dumps {
        for detail in dump["spaceDetails"].as_array().into_iter().flatten() {
            for channel in detail["channels"].as_array().into_iter().flatten() {
                for message in channel["messages"].as_array().into_iter().flatten() {
                    if let (Some(item), Some(operation)) = (
                        text_of(message).and_then(nonce::item_of),
                        message["createOperationId"].as_str(),
                    ) {
                        items.insert(operation.to_owned(), item);
                    }
                }
            }
        }
    }
    items
}

/// Item nonce -> where a Space's detail shows it, as `(channel, message)`:
/// by marker, a deleted one (no text) by its create operation id.
fn space_view<'a>(
    detail: &'a Value,
    by_operation: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<(String, &'a Value)>> {
    let mut by_item: BTreeMap<String, Vec<(String, &Value)>> = BTreeMap::new();
    for channel in detail["channels"].as_array().into_iter().flatten() {
        let channel_id = channel["channelId"].as_str().unwrap_or_default();
        for message in channel["messages"].as_array().into_iter().flatten() {
            let item = text_of(message).and_then(nonce::item_of).or_else(|| {
                message["createOperationId"]
                    .as_str()
                    .and_then(|operation| by_operation.get(operation).cloned())
            });
            if let Some(item) = item {
                by_item
                    .entry(item)
                    .or_default()
                    .push((channel_id.to_owned(), message));
            }
        }
    }
    by_item
}

fn channel_listed(detail: &Value, channel_id: &str) -> bool {
    detail["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|channel| channel["channelId"] == channel_id)
}

/// Judges DM `item` on `device` (of `account`) by `expect`, against where
/// the device's view shows it (`shown`, see [`dm_view`]).
fn judge_dm(
    result: &mut Verification,
    ledger: &Ledger,
    device: &str,
    account: &str,
    item: &ItemRecord,
    expect: Expect,
    shown: Option<&Vec<(String, &Value)>>,
) {
    match expect {
        Expect::Visible => {
            result.check("dm_item");
            if item.device.as_deref() != Some(device) {
                result.visible.push((item.nonce.clone(), device.to_owned()));
            }
            let Some(shown) = shown else {
                // A device the life loop removed from its account gets nothing
                // sent after the removal, by design.
                let removed = ledger.life && ledger.life_removed_devices.contains(device);
                result.find(
                    if removed {
                        "dm_missing_on_removed_device"
                    } else {
                        "dm_missing"
                    },
                    !removed,
                    device,
                    account,
                    Some(item),
                    format!(
                        "from {} ({}) to {} sent at {:?} path {:?}; this device online at send: {}",
                        item.from,
                        item.device.clone().unwrap_or_default(),
                        item.to.clone().unwrap_or_default(),
                        item.sent_at,
                        item.delivery_path,
                        item.sent_at.is_some_and(|at| ledger.online_at(device, at)),
                    ),
                );
                return;
            };
            if shown.len() > 1 {
                result.find(
                    "dm_duplicate",
                    true,
                    device,
                    account,
                    Some(item),
                    format!(
                        "shows {} times (send attempts {})",
                        shown.len(),
                        item.attempts
                    ),
                );
            }
            if item.device.as_deref() != Some(device) {
                result.shown.push((item.nonce.clone(), device.to_owned()));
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
                    device,
                    account,
                    Some(item),
                    format!("shows in the conversation with {peer}, expected {other_id}"),
                );
            }
            check_text(result, device, account, item, message);
            check_reactions(result, device, account, item, message, None, "dm");
            check_files(result, device, account, item, &message["attachments"], "dm");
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
                    device,
                    account,
                    Some(item),
                    format!("shows, but should not (outcome {})", item.outcome),
                );
            }
        }
        Expect::Unknown => {}
    }
}

/// Judges channel message `item` of `space` on `device` (of `account`) by
/// `expect`, against where the device's view shows it (`shown`, see
/// [`space_view`]).
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn judge_space(
    result: &mut Verification,
    ledger: &Ledger,
    space: &SpaceRecord,
    device: &str,
    account: &str,
    item: &ItemRecord,
    expect: Expect,
    history: Option<&super::history::ChannelHistory>,
    shown: Option<&Vec<(String, &Value)>>,
) {
    match expect {
        Expect::Visible => {
            result.check("space_item");
            if item.device.as_deref() != Some(device) {
                result.visible.push((item.nonce.clone(), device.to_owned()));
            }
            let Some(shown) = shown else {
                result.find(
                    "space_missing",
                    true,
                    device,
                    account,
                    Some(item),
                    format!(
                        "{} by {} ({}) sent at {:?}; joined at {:?}; this device online at send: {}",
                        space.plan_id,
                        item.from,
                        item.device.clone().unwrap_or_default(),
                        item.sent_at,
                        space
                            .members
                            .get(account)
                            .and_then(|member| member.joined_at),
                        item.sent_at.is_some_and(|at| ledger.online_at(device, at)),
                    ),
                );
                return;
            };
            if shown.len() > 1 {
                result.find(
                    "space_duplicate",
                    true,
                    device,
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
                    device,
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
                    device,
                    account,
                    Some(item),
                    format!("content is {kind}"),
                );
                return;
            }
            if item.device.as_deref() != Some(device) {
                result.shown.push((item.nonce.clone(), device.to_owned()));
            }
            check_text(result, device, account, item, message);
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
                    device,
                    account,
                    Some(item),
                    format!("edited flag {} (expected {edited})", message["edited"]),
                );
            }
            check_reactions(result, device, account, item, message, Some(space), "space");
            if let Some(pinned) = pin(item) {
                result.check("space_pin");
                if message["pinned"] != pinned {
                    result.find(
                        "space_pin_mismatch",
                        true,
                        device,
                        account,
                        Some(item),
                        format!("pinned {} (expected {pinned})", message["pinned"]),
                    );
                }
            }
            check_files(
                result,
                device,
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
                    device,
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
                    device,
                    account,
                    Some(item),
                    format!(
                        "signed at {:?}, channel history {history:?}; shows (readable: {readable})",
                        item.created_at_ms
                    ),
                );
            }
        }
        Expect::Unknown => {}
    }
}

/// Space membership of `account` as of `at`: the owner from the start, a
/// member once its join answered, removed once the kick or leave was made.
fn membership_at(space: &SpaceRecord, account: &str, at: u64) -> Membership {
    if space
        .removed
        .get(account)
        .is_some_and(|(_, removed_at)| *removed_at <= at)
    {
        Membership::Removed
    } else if space.owner == account
        || space
            .members
            .get(account)
            .and_then(|member| member.joined_at)
            .is_some_and(|joined| joined <= at)
    {
        Membership::Member
    } else {
        Membership::Never
    }
}

/// The accounts `account` should list as accepted friends as of `at`:
/// [`expected_friends`] over the decisions made by then.
fn friends_at(ledger: &Ledger, account: &str, at: u64) -> BTreeSet<String> {
    let view = Ledger {
        accounts: ledger.accounts.clone(),
        friends: ledger
            .friends
            .iter()
            .filter(|record| record.decided_at.is_some_and(|decided| decided <= at))
            .cloned()
            .collect(),
        block: ledger.block.clone().map(|mut block| {
            if block.blocked_at.is_some_and(|blocked| blocked > at) {
                block.blocked_at = None;
            }
            block
        }),
        ..Ledger::default()
    };
    expected_friends(&view).remove(account).unwrap_or_default()
}

/// One returning device's catch-up check (`--chaos`): the items sent or
/// changed while it was away and the Space and friend state that changed
/// meanwhile, judged on its view alone by the rules above.
pub struct CatchUpScope<'a> {
    /// Names the episode in every finding.
    pub label: &'a str,
    pub device: &'a str,
    pub account: &'a str,
    /// When its process went down.
    pub away_from: u64,
    /// Its ready event after the return. A change that finished later may
    /// or may not show yet: either is accepted, and items sent later are not
    /// judged.
    pub cutoff: u64,
}

/// What one catch-up check found.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpCheck {
    /// Hard findings only: `catch_up_missing`, `catch_up_extra` or
    /// `catch_up_mismatch`, the rule that failed in the detail.
    pub findings: Vec<Finding>,
    /// Items sent or changed while away that were judged.
    pub items: usize,
    /// Membership, member, role, channel and friend changes judged.
    pub state: usize,
}

/// Whether a rule's category is about something missing, something extra,
/// or something wrong.
fn catch_up_category(category: &str) -> &'static str {
    if category.ends_with("_missing") || category == "dump_failed" {
        "catch_up_missing"
    } else if category.ends_with("_duplicate")
        || category.ends_with("_unexpected")
        || category.ends_with("_not_deleted")
        || category.ends_with("_leak")
        || category.ends_with("_extra")
    {
        "catch_up_extra"
    } else {
        "catch_up_mismatch"
    }
}

/// See [`CatchUpScope`]. `dump` is the device's view, read as the final
/// verification reads it.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn verify_catch_up(ledger: &Ledger, scope: &CatchUpScope<'_>, dump: &Value) -> CatchUpCheck {
    let mut raw = Verification::default();
    let mut check = CatchUpCheck::default();
    let (device, account) = (scope.device, scope.account);
    let Some(account_id) = ledger.account_id(account) else {
        return check;
    };
    let away = |at: u64| at >= scope.away_from && at <= scope.cutoff;
    let snapshot_account = &dump["snapshot"]["account"];
    if snapshot_account["state"] != "ready" || snapshot_account["accountId"] != account_id.as_str()
    {
        raw.find(
            "account_state",
            true,
            device,
            account,
            None,
            format!(
                "state {} account {} (expected {account_id})",
                snapshot_account["state"], snapshot_account["accountId"]
            ),
        );
        check.findings = catch_up_findings(scope, raw);
        return check;
    }
    // The items its account sees that were sent or changed while it was
    // away, as of the cutoff: a change that finished after it counts as
    // ambiguous (either state is accepted). An item whose send outcome is
    // unknown is left to the end of the run.
    let spaces_seen: BTreeSet<&str> = ledger
        .spaces
        .values()
        .filter(|space| space.owner == account || space.members.contains_key(account))
        .map(|space| space.plan_id.as_str())
        .collect();
    let mut items = BTreeMap::new();
    for item in ledger.items.values() {
        let Some(sent) = item.sent_at else { continue };
        if sent > scope.cutoff || item.outcome != "ok" {
            continue;
        }
        if !away(sent)
            && !item
                .changes
                .iter()
                .any(|change| change.at.is_some_and(away))
        {
            continue;
        }
        let relevant = if item.kind == "dm" {
            item.from == account || item.to.as_deref() == Some(account)
        } else {
            item.space
                .as_deref()
                .is_some_and(|space| spaces_seen.contains(space))
        };
        if !relevant {
            continue;
        }
        let mut item = item.clone();
        for change in &mut item.changes {
            if ok(change)
                && change
                    .done_at
                    .or(change.at)
                    .is_none_or(|done| done > scope.cutoff)
            {
                "ambiguous".clone_into(&mut change.outcome);
            }
        }
        items.insert(item.nonce.clone(), item);
    }
    let mut as_of = Ledger {
        accounts: ledger.accounts.clone(),
        devices: ledger.devices.clone(),
        friends: ledger.friends.clone(),
        block: ledger.block.clone(),
        spaces: ledger.spaces.clone(),
        items,
        ..Ledger::default()
    };
    super::history::record_dump(&mut as_of, device, dump);
    // DMs.
    let dm_index = dm_view(dump);
    for item in as_of.items.values().filter(|item| item.kind == "dm") {
        let expect = dm_expect(&as_of, item, account);
        if expect == Expect::Unknown {
            continue;
        }
        check.items += 1;
        judge_dm(
            &mut raw,
            &as_of,
            device,
            account,
            item,
            expect,
            dm_index.get(&item.nonce),
        );
    }
    // Spaces.
    let listed_spaces: BTreeMap<String, &Value> = dump["spaces"]["spaces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|space| space["spaceId"].as_str().map(|id| (id.to_owned(), space)))
        .collect();
    let by_operation = operations_index(std::iter::once(dump));
    let mut channel_groups: Vec<(String, Vec<&Value>)> = Vec::new();
    for space in ledger.spaces.values() {
        let Some(space_id) = &space.space_id else {
            continue;
        };
        let listed = listed_spaces
            .get(space_id)
            .is_some_and(|summary| summary["isMember"] == true);
        let before = membership_at(space, account, scope.away_from);
        let then = membership_at(space, account, scope.cutoff);
        let now = membership(space, account);
        if before != then && then == now {
            check.state += 1;
            match then {
                Membership::Member if !listed => raw.find(
                    "space_membership_missing",
                    true,
                    device,
                    account,
                    None,
                    format!(
                        "{} ({space_id}) joined while away, not listed as joined",
                        space.plan_id
                    ),
                ),
                Membership::Removed | Membership::Never if listed => raw.find(
                    "space_membership_unexpected",
                    true,
                    device,
                    account,
                    None,
                    format!(
                        "{} still lists the account as a member after it left while away",
                        space.plan_id
                    ),
                ),
                _ => {}
            }
        }
        if then != Membership::Member || now != Membership::Member {
            continue;
        }
        // What changed in this Space while away: the items, other members
        // joining or removed (unless that changed again since), roles
        // assigned and channels created.
        let space_items: Vec<&ItemRecord> = as_of
            .items
            .values()
            .filter(|item| {
                item.kind == "space" && item.space.as_deref() == Some(space.plan_id.as_str())
            })
            .collect();
        let others: BTreeSet<&String> = std::iter::once(&space.owner)
            .chain(space.members.keys())
            .chain(space.removed.keys())
            .filter(|other| other.as_str() != account)
            .collect();
        let member_changes: Vec<(&String, Membership)> = others
            .into_iter()
            .filter_map(|other| {
                let then = membership_at(space, other, scope.cutoff);
                (membership_at(space, other, scope.away_from) != then
                    && membership(space, other) == then)
                    .then_some((other, then))
            })
            .collect();
        let roles: Vec<&(String, String, u64)> = space
            .roles
            .iter()
            .filter(|(_, target, at)| away(*at) && membership(space, target) == Membership::Member)
            .collect();
        let channels: Vec<&super::ledger::CreatedChannel> = space
            .created_channels
            .iter()
            .filter(|channel| away(channel.at))
            .collect();
        if space_items.is_empty()
            && member_changes.is_empty()
            && roles.is_empty()
            && channels.is_empty()
        {
            continue;
        }
        if !listed {
            check.state += 1;
            raw.find(
                "space_membership_missing",
                true,
                device,
                account,
                None,
                format!(
                    "{} ({space_id}) not listed as joined; {} items and {} changes made while away",
                    space.plan_id,
                    space_items.len(),
                    member_changes.len() + roles.len() + channels.len()
                ),
            );
            continue;
        }
        let Some(detail) = dump["spaceDetails"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|detail| detail["spaceId"] == space_id.as_str())
        else {
            check.state += 1;
            raw.find(
                "space_detail_missing",
                true,
                device,
                account,
                None,
                space.plan_id.clone(),
            );
            continue;
        };
        let Some(histories) = history_view(&mut raw, detail, device, account, space) else {
            continue;
        };
        let by_item = space_view(detail, &by_operation);
        for item in space_items {
            let history = item.channel.as_deref().and_then(|id| histories.get(id));
            let expect = space_expect(&mut raw, device, space, item, account, history);
            if expect == Expect::Unknown {
                continue;
            }
            check.items += 1;
            raw.outside_reactors = outside_member_count(ledger, detail);
            judge_space(
                &mut raw,
                &as_of,
                space,
                device,
                account,
                item,
                expect,
                history,
                by_item.get(&item.nonce),
            );
        }
        let members: BTreeSet<&str> = detail["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|member| member["accountId"].as_str())
            .collect();
        for (other, status) in member_changes {
            check.state += 1;
            let other_id = ledger.account_id(other).unwrap_or_default();
            let shown = members.contains(other_id.as_str());
            if status == Membership::Member && !shown {
                raw.find(
                    "space_member_missing",
                    true,
                    device,
                    account,
                    None,
                    format!("{}: {other} joined while away, not listed", space.plan_id),
                );
            } else if status != Membership::Member && shown {
                raw.find(
                    "space_member_extra",
                    true,
                    device,
                    account,
                    None,
                    format!(
                        "{}: {other} was removed while away ({}), still listed",
                        space.plan_id,
                        space
                            .removed
                            .get(other.as_str())
                            .map_or("never joined", |(kind, _)| kind.as_str())
                    ),
                );
            }
        }
        for (role_id, target, at) in roles {
            check.state += 1;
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
                raw.find(
                    "space_role_missing",
                    true,
                    device,
                    account,
                    None,
                    format!(
                        "{}: {target} does not hold role {role_id}, assigned at {at} while away",
                        space.plan_id
                    ),
                );
            }
        }
        for channel in channels {
            check.state += 1;
            if !channel_listed(detail, &channel.channel_id) {
                raw.find(
                    "space_channel_missing",
                    true,
                    device,
                    account,
                    None,
                    format!(
                        "{}: channel {} ({}) created at {} while away is not listed",
                        space.plan_id, channel.name, channel.channel_id, channel.at
                    ),
                );
            }
        }
        for channel in detail["channels"].as_array().into_iter().flatten() {
            channel_groups.push((
                format!(
                    "{} channel {}",
                    space.plan_id,
                    channel["channelId"].as_str().unwrap_or_default()
                ),
                channel["messages"]
                    .as_array()
                    .map(|messages| messages.iter().collect())
                    .unwrap_or_default(),
            ));
        }
    }
    // Friends accepted or ended while away (unless that changed again since).
    let before = friends_at(ledger, account, scope.away_from);
    let then = friends_at(ledger, account, scope.cutoff);
    let now = expected_friends(ledger).remove(account).unwrap_or_default();
    let accepted: BTreeSet<&str> = snapshot_account["contacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|contact| contact["state"] == "accepted")
        .filter_map(|contact| contact["accountId"].as_str())
        .collect();
    for peer in before.symmetric_difference(&then) {
        let friends = then.contains(peer);
        if friends != now.contains(peer) {
            continue;
        }
        check.state += 1;
        if friends && !accepted.contains(peer.as_str()) {
            raw.find(
                "friend_missing",
                true,
                device,
                account,
                None,
                format!("{peer} became a friend while away, not listed as accepted"),
            );
        } else if !friends && accepted.contains(peer.as_str()) {
            raw.find(
                "friend_extra",
                true,
                device,
                account,
                None,
                format!("{peer} stopped being a friend while away, still listed as accepted"),
            );
        }
    }
    // Order, in every conversation and in the channels of the Spaces above.
    let mut groups: Vec<(String, Vec<&Value>)> = dump["dms"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|conversation| {
            (
                format!(
                    "conversation with {}",
                    conversation["peer"].as_str().unwrap_or_default()
                ),
                conversation["messages"]
                    .as_array()
                    .map(|messages| messages.iter().collect())
                    .unwrap_or_default(),
            )
        })
        .collect();
    groups.extend(channel_groups);
    for (group, messages) in &groups {
        check_order(&mut raw, ledger, &as_of, device, account, group, messages);
    }
    check.findings = catch_up_findings(scope, raw);
    check
}

/// Items written one after the other -- the first's send answered at least
/// a second before the second's began, on the one clock every bot shares --
/// list in that order: a view lists newest first, by when each message was
/// written. Judged for every pair in one conversation or channel with an
/// item of the catch-up scope (`in_scope`), each item shown once.
fn check_order(
    result: &mut Verification,
    ledger: &Ledger,
    in_scope: &Ledger,
    device: &str,
    account: &str,
    group: &str,
    messages: &[&Value],
) {
    let mut listed: Vec<(&ItemRecord, usize)> = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (position, message) in messages.iter().enumerate() {
        let Some(nonce_value) = text_of(message).and_then(nonce::item_of) else {
            continue;
        };
        *counts.entry(nonce_value.clone()).or_default() += 1;
        if let Some(item) = ledger.items.get(&nonce_value)
            && item.outcome == "ok"
            && item.sent_at.is_some()
            && item.done_at.is_some()
        {
            listed.push((item, position));
        }
    }
    listed.retain(|(item, _)| counts.get(&item.nonce) == Some(&1));
    for (later, later_at) in &listed {
        if !in_scope.items.contains_key(&later.nonce) {
            continue;
        }
        let Some(written) = later.sent_at else {
            continue;
        };
        // An item written at least a second before `later` lists after it.
        let misplaced = listed.iter().find(|(earlier, earlier_at)| {
            earlier.done_at.is_some_and(|done| done + 1_000 <= written) && earlier_at < later_at
        });
        if let Some((earlier, _)) = misplaced {
            result.check("order");
            result.find(
                "order_mismatch",
                true,
                device,
                account,
                Some(later),
                format!(
                    "{group}: lists {} as newer than {}, written {} ms later",
                    earlier.key,
                    later.key,
                    written.saturating_sub(earlier.done_at.unwrap_or(written))
                ),
            );
        }
    }
    // Pairs where only the earlier item is in scope.
    for (earlier, earlier_at) in &listed {
        if !in_scope.items.contains_key(&earlier.nonce) {
            continue;
        }
        let Some(done) = earlier.done_at else {
            continue;
        };
        let misplaced = listed.iter().find(|(later, later_at)| {
            !in_scope.items.contains_key(&later.nonce)
                && later.sent_at.is_some_and(|written| done + 1_000 <= written)
                && earlier_at < later_at
        });
        if let Some((later, _)) = misplaced {
            result.check("order");
            result.find(
                "order_mismatch",
                true,
                device,
                account,
                Some(earlier),
                format!(
                    "{group}: lists {} as newer than {}, written {} ms later",
                    earlier.key,
                    later.key,
                    later.sent_at.unwrap_or(done).saturating_sub(done)
                ),
            );
        }
    }
}

/// The hard findings of a catch-up check, in its categories.
fn catch_up_findings(scope: &CatchUpScope<'_>, raw: Verification) -> Vec<Finding> {
    raw.findings
        .into_iter()
        .filter(|finding| finding.hard)
        .map(|finding| Finding {
            category: catch_up_category(&finding.category).to_owned(),
            hard: true,
            device: finding.device,
            account: finding.account,
            item: finding.item,
            detail: format!("{}: {}: {}", scope.label, finding.category, finding.detail),
        })
        .collect()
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

/// Members of a Space detail whose account the swarm did not create; only
/// counted in a run that lets outside people join.
fn outside_member_count(ledger: &Ledger, detail: &Value) -> u64 {
    if !ledger.allow_outside_accounts {
        return 0;
    }
    detail["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|member| member["accountId"].as_str())
        .filter(|account_id| !ledger.knows_account(account_id))
        .count() as u64
}

fn check_reactions(
    result: &mut Verification,
    device: &str,
    account: &str,
    item: &ItemRecord,
    message: &Value,
    space: Option<&SpaceRecord>,
    kind: &str,
) {
    let (certain, unsure) = expected_reactions(item, space);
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
    let outside = result.outside_reactors;
    let mut problems = Vec::new();
    let mut outside_seen = Vec::new();
    for (emoji, accounts) in &certain {
        if unsure.contains(emoji) {
            continue;
        }
        let expected = (accounts.len() as u64, accounts.contains(account));
        match shown.get(emoji) {
            Some(found) if *found == expected => {}
            Some((count, mine))
                if *mine == expected.1 && *count > expected.0 && *count <= expected.0 + outside =>
            {
                outside_seen.push(format!("{emoji}: {count} shown, {} planned", expected.0));
            }
            found => problems.push(format!("{emoji}: shows {found:?}, expected {expected:?}")),
        }
    }
    for (emoji, (count, mine)) in &shown {
        if !certain.contains_key(emoji) && !unsure.contains(emoji) {
            if !mine && *count <= outside {
                outside_seen.push(format!("{emoji}: {count} shown, none planned"));
            } else {
                problems.push(format!("{emoji}: shows, expected none"));
            }
        }
    }
    if !outside_seen.is_empty() {
        result.find(
            "outside_reactions",
            false,
            device,
            account,
            Some(item),
            format!(
                "outside members reacted ({outside} outside): {}",
                outside_seen.join("; ")
            ),
        );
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::orch::ledger::MemberRecord;

    #[test]
    fn a_declined_request_shows_retired_or_ignored() {
        assert!(decline_shown_as_intended(None));
        assert!(decline_shown_as_intended(Some(&json!("ignored"))));
        for state in ["pending", "accepted", "blocked"] {
            assert!(!decline_shown_as_intended(Some(&json!(state))), "{state}");
        }
    }

    fn anchored_history_fixture() -> (
        SpaceRecord,
        ItemRecord,
        super::super::history::ChannelHistory,
    ) {
        let space = SpaceRecord {
            owner: "owner".into(),
            history: "from_grant".into(),
            members: BTreeMap::from([(
                "member".into(),
                MemberRecord {
                    joined_at: Some(1_000_400),
                    ..MemberRecord::default()
                },
            )]),
            ..SpaceRecord::default()
        };
        // Signed one millisecond before the history floor (the anchor less the clock skew).
        let item = ItemRecord {
            outcome: "ok".into(),
            sent_at: Some(996_000),
            created_at_ms: Some(ANCHOR - SKEW - 1),
            ..ItemRecord::default()
        };
        let anchor = super::super::history::ChannelHistory::FromAnchor {
            created_at_ms: ANCHOR,
            operation_id: "membership".into(),
        };
        (space, item, anchor)
    }

    /// The fixture's anchor time, and the product's floor allowance below it.
    const ANCHOR: u64 = 1_000_200 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    const SKEW: u64 = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;

    /// The product floor (`ScopedHistoryAnchor::floor_ms`) is the anchor less the clock skew:
    /// before it an item never shows, from the anchor on it always does, and between the two it
    /// may show either way.
    #[test]
    fn signed_history_checks_every_millisecond_even_when_send_started_earlier() {
        let (space, mut item, anchor) = anchored_history_fixture();
        let all = super::super::history::ChannelHistory::AllRetained;
        for (created, history, expected) in [
            (ANCHOR - SKEW - 1, &anchor, Expect::Absent),
            (ANCHOR - SKEW, &anchor, Expect::Unknown),
            (ANCHOR - 1, &anchor, Expect::Unknown),
            (ANCHOR, &anchor, Expect::Visible),
            (ANCHOR + 1, &anchor, Expect::Visible),
            (1, &all, Expect::Visible),
        ] {
            item.created_at_ms = Some(created);
            let mut result = Verification::default();
            assert_eq!(
                space_expect(
                    &mut result,
                    "device",
                    &space,
                    &item,
                    "member",
                    Some(history)
                ),
                expected
            );
            assert!(result.findings.is_empty());
        }
    }

    #[test]
    fn a_readable_message_one_millisecond_before_the_history_floor_is_a_hard_leak() {
        let (space, item, anchor) = anchored_history_fixture();
        let message = json!({"content":{"kind":"available","text":"before the floor"}});
        let shown = vec![("channel".into(), &message)];
        let mut result = Verification::default();
        let expect = space_expect(
            &mut result,
            "device",
            &space,
            &item,
            "member",
            Some(&anchor),
        );
        judge_space(
            &mut result,
            &Ledger::default(),
            &space,
            "device",
            "member",
            &item,
            expect,
            Some(&anchor),
            Some(&shown),
        );
        assert!(
            result
                .findings
                .iter()
                .any(|finding| finding.category == "space_history_leak" && finding.hard)
        );
    }

    #[test]
    fn missing_signed_history_evidence_fails_the_probe() {
        for history in [
            Value::Null,
            json!({"channels":{"channel":{"kind":"from_anchor",
                "createdAtMs":u64::MAX,"operationId":"unresolved"}}}),
            json!({"channels":{"channel":{"kind":"no_access"}}}),
        ] {
            let detail = json!({"history":history,"channels":[{"channelId":"channel"}]});
            let mut result = Verification::default();
            assert!(
                history_view(
                    &mut result,
                    &detail,
                    "device",
                    "member",
                    &SpaceRecord::default()
                )
                .is_none()
            );
            assert_eq!(result.hard_count(), 1);
            assert_eq!(result.findings[0].category, "space_history_evidence");
        }
        let private = json!({"history":{"channels":{"hidden":{"kind":"no_access"}}},"channels":[]});
        let mut result = Verification::default();
        assert!(
            history_view(
                &mut result,
                &private,
                "device",
                "member",
                &SpaceRecord::default()
            )
            .is_some()
        );
        let (space, mut item, anchor) = anchored_history_fixture();
        item.created_at_ms = None;
        let mut result = Verification::default();
        assert_eq!(
            space_expect(
                &mut result,
                "device",
                &space,
                &item,
                "member",
                Some(&anchor)
            ),
            Expect::Unknown
        );
        assert_eq!(result.hard_count(), 1);
    }

    /// #51, owner decision 2026-10-19: a departed reactor's reactions are
    /// expected nowhere; one who rejoined is expected for what followed.
    #[test]
    fn a_departed_reactors_reactions_are_not_expected() {
        let react = |by: &str, at: u64| ChangeRecord {
            kind: "react".to_owned(),
            by: by.to_owned(),
            at: Some(at),
            outcome: "ok".to_owned(),
            emoji: Some("\u{1f44d}".to_owned()),
            ..ChangeRecord::default()
        };
        let member = |account: &str, joined: u64| MemberRecord {
            account: account.to_owned(),
            joined_at: Some(joined),
            ..MemberRecord::default()
        };
        let mut space = SpaceRecord {
            owner: "a00".to_owned(),
            ..SpaceRecord::default()
        };
        space.members.insert("a01".to_owned(), member("a01", 10));
        space.members.insert("a02".to_owned(), member("a02", 10));
        space.members.insert("a03".to_owned(), member("a03", 500));
        space
            .removed
            .insert("a02".to_owned(), ("kick".to_owned(), 300));
        space
            .removed
            .insert("a03".to_owned(), ("leave".to_owned(), 300));
        assert!(reaction_stands(&space, &react("a00", 100)));
        assert!(reaction_stands(&space, &react("a01", 100)));
        assert!(!reaction_stands(&space, &react("a02", 100)), "kicked");
        assert!(
            !reaction_stands(&space, &react("a03", 100)),
            "before the rejoin"
        );
        assert!(
            reaction_stands(&space, &react("a03", 600)),
            "after the rejoin"
        );
        assert!(
            !reaction_stands(&space, &react("a09", 100)),
            "never a member"
        );
    }
}

#[cfg(test)]
mod latest_reaction_tests {
    use super::*;
    #[test]
    fn removes_and_readds_do_not_accumulate() {
        let mut item = ItemRecord::default();
        for present in [true, false, true, false] {
            item.changes.push(ChangeRecord {
                kind: "react".into(),
                by: "a".into(),
                emoji: Some("x".into()),
                present: Some(present),
                outcome: "ok".into(),
                ..ChangeRecord::default()
            });
            let (shown, uncertain) = expected_reactions(&item, None);
            assert!(uncertain.is_empty());
            assert_eq!(shown.contains_key("x"), present);
        }
    }
}

#[cfg(test)]
mod life_dm_file_tests {
    use super::*;
    use crate::orch::ledger::AccountRecord;

    fn ledger() -> Ledger {
        let mut ledger = Ledger {
            life: true,
            ..Ledger::default()
        };
        for (plan, id) in [("a00", "id-a00"), ("a08", "id-a08")] {
            ledger.accounts.insert(
                plan.to_owned(),
                AccountRecord {
                    account_id: Some(id.to_owned()),
                    ..AccountRecord::default()
                },
            );
        }
        ledger
    }

    fn dm(from: &str, device: &str, to: &str) -> ItemRecord {
        ItemRecord {
            from: from.to_owned(),
            device: Some(device.to_owned()),
            to: Some(to.to_owned()),
            ..ItemRecord::default()
        }
    }

    #[test]
    fn a_revoked_snapshot_is_not_a_live_account_projection() {
        let mut ledger = ledger();
        ledger.life_removed_devices.insert("a00-d2".into());
        assert!(!expects_live_account(&ledger, "a00-d2"));
        assert!(expects_live_account(&ledger, "a00-d1"));
        ledger.life = false;
        assert!(expects_live_account(&ledger, "a00-d2"));
    }

    #[test]
    fn a_removed_sender_device_or_an_ended_friendship_ends_a_dm_file_by_design() {
        // smoke 2026-12-04 (seed 7): dm0003 from a00-d2, which the life loop removed;
        // dm0013 from a08 to a00 after a08 blocked and unblocked a00 (no longer friends).
        let mut ledger = ledger();
        ledger.life_removed_devices.insert("a00-d2".to_owned());
        assert_eq!(
            life_dm_file_ended(&ledger, &dm("a00", "a00-d2", "a08")),
            Some("file_unheld_after_sender_device_removed")
        );
        assert_eq!(
            life_dm_file_ended(&ledger, &dm("a08", "a08-d1", "a00")),
            Some("file_after_friendship_ended")
        );
        ledger
            .life_friends
            .insert("a08".to_owned(), BTreeSet::from(["id-a00".to_owned()]));
        assert_eq!(
            life_dm_file_ended(&ledger, &dm("a08", "a08-d1", "a00")),
            None
        );
    }
}
