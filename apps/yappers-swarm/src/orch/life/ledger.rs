//! The life loop's ground truth: every decision, message, link, join,
//! block, removal and device change the loop actually carried out, plus the
//! expected state the oracle checks the bots against. Kept apart from the
//! main ledger so the life flow can have its own membership, friendship and
//! block rules without disturbing the fixed scenario.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use serde::Serialize;

use crate::orch::verify::Finding;

pub type SharedLifeLedger = Arc<Mutex<LifeLedger>>;

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeLedger {
    pub seed: u64,
    /// Plan account -> app account id, seeded after setup.
    pub account_ids: BTreeMap<String, String>,
    /// Account ids a bot's member list showed that the swarm did not create
    /// (a person who joined from the real app); membership checks ignore
    /// them and the report lists them.
    pub outside_members: BTreeSet<String>,
    pub actions: Vec<LifeActionRecord>,
    /// Accepted friend pairs, canonical.
    pub friends: BTreeSet<(String, String)>,
    /// Directed pending requests, keyed by `pending_key`.
    pub pending: BTreeMap<String, PendingRecord>,
    /// Canonical blocked pairs.
    pub blocked: BTreeSet<(String, String)>,
    pub blocks: Vec<BlockRecord>,
    /// Link message nonces whose share was skipped because the pair was not
    /// an accepted friendship, so the planned join is not a violation.
    pub skipped_links: BTreeSet<String>,
    pub spaces: BTreeMap<String, LifeSpace>,
    pub groups: BTreeMap<String, LifeGroup>,
    pub messages: Vec<MessageRecord>,
    /// Keyed by the message nonce that carried the link.
    pub links: BTreeMap<String, LinkRecord>,
    pub joins: Vec<JoinRecord>,
    pub removals: Vec<RemovalRecord>,
    /// Space -> account -> (role name, role id).
    pub roles: BTreeMap<String, BTreeMap<String, (String, String)>>,
    pub voice: Vec<VoiceRecord>,
    pub polls: BTreeMap<String, PollRecord>,
    /// Account -> its active plan devices at the end of the loop.
    pub devices: BTreeMap<String, BTreeSet<String>>,
    /// Every plan device ever seen, including removed ones, so a seen event
    /// can still be attributed.
    pub device_accounts: BTreeMap<String, String>,
    /// Plan devices a `remove_device` took out of the account. Their own
    /// snapshots still list themselves active; the oracle does not compare
    /// that stale list, but still checks their messages and contacts.
    pub removed_devices: BTreeSet<String>,
    /// App device ids a failed spare pairing left half-registered on the
    /// account. They are not expected devices; ignoring them is not a pass
    /// for any planned device.
    pub ignored_device_ids: BTreeSet<String>,
    /// Bot clock minus this machine's clock, by plan device. Empty on one
    /// host; the multihost fleet hook fills it before comparisons.
    pub clock_offsets: BTreeMap<String, i64>,
    pub findings: Vec<Finding>,
    pub checkpoints: Vec<CheckpointRecord>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeActionRecord {
    pub id: String,
    pub kind: String,
    pub actor: String,
    pub device: Option<String>,
    pub planned_at: u64,
    pub started_at: Option<u64>,
    pub done_at: Option<u64>,
    /// `ok`, `skipped`, `failed` or `ambiguous`.
    pub outcome: String,
    pub detail: Option<String>,
    /// A required oracle probe; a non-ok outcome is a hard coverage finding.
    pub required: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRecord {
    pub requester: String,
    pub target: String,
    pub method: String,
    pub requested_at: u64,
    pub message_nonce: Option<String>,
    pub ignored: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockRecord {
    pub id: String,
    pub blocker: String,
    pub blocked: String,
    /// The blocker device that issued the block and the code the blocked
    /// account tries afterwards.
    pub device: Option<String>,
    pub blocked_at: Option<u64>,
    pub probe_nonce: String,
    pub probe_at: Option<u64>,
    /// `refused`, `sent` or `failed`.
    pub probe_outcome: String,
    pub friend_request_refused: Option<bool>,
    pub unblocked_at: Option<u64>,
    pub after_unblock_nonce: Option<String>,
    pub after_unblock_at: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeSpace {
    pub life_id: String,
    pub space_id: Option<String>,
    pub owner: String,
    pub name: String,
    pub history: String,
    pub join_policy: String,
    pub channels: Vec<(String, String)>,
    pub voice_channels: Vec<(String, String)>,
    pub members: BTreeMap<String, MemberState>,
    pub created_at: Option<u64>,
    pub error: Option<String>,
    /// Copied from the main ledger at life start (a busy Space). Busy keeps
    /// changing its members, roles and channels, so life does not judge it.
    #[serde(default)]
    pub seeded: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifeGroup {
    pub life_id: String,
    pub group_id: Option<String>,
    pub owner: String,
    pub name: String,
    pub text_channel_id: Option<String>,
    pub voice_channel_id: Option<String>,
    pub history: String,
    pub members: BTreeMap<String, MemberState>,
    pub created_at: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberState {
    pub joined_at: Option<u64>,
    pub left_at: Option<u64>,
    pub removed_at: Option<u64>,
    /// `kick` or `ban`.
    pub removal_kind: Option<String>,
    pub via: String,
    pub history: String,
    pub link_message: Option<String>,
}

impl MemberState {
    #[must_use]
    pub fn current(&self) -> bool {
        self.joined_at.is_some()
            && self
                .removed_at
                .into_iter()
                .chain(self.left_at)
                .max()
                .is_none_or(|left| self.joined_at.is_some_and(|joined| joined > left))
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRecord {
    pub nonce: String,
    /// `dm`, `space` or `group`.
    pub kind: String,
    pub from: String,
    /// The DM peer.
    pub to: Option<String>,
    pub space: Option<String>,
    pub channel: Option<String>,
    pub sent_at: u64,
    /// Each expected reader and the devices that account had then.
    pub readers: BTreeMap<String, BTreeSet<String>>,
    pub text: String,
    pub files: Vec<String>,
    pub reply_to: Option<String>,
    pub forbidden_for: BTreeSet<String>,
    /// `ok`, `failed`, `ambiguous` or `skipped`.
    pub outcome: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRecord {
    pub message_nonce: String,
    /// `join_link` or `invite_link`.
    pub kind: String,
    pub group: bool,
    pub from: String,
    /// The Space or group owner whose device makes the link and decides an
    /// approval request.
    pub admin: String,
    pub peer: String,
    pub space: String,
    pub approval: bool,
    pub approve: bool,
    pub history: String,
    pub link_text: Option<String>,
    pub created_at: u64,
    pub used_by: Option<String>,
    pub used_at: Option<u64>,
    /// The link message was posted in the group chat, not a DM.
    pub in_group: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRecord {
    pub message_nonce: String,
    pub account: String,
    pub space: String,
    pub group: bool,
    pub history: String,
    pub attempted_at: Option<u64>,
    pub joined_at: Option<u64>,
    pub device: Option<String>,
    /// `joined`, `pending_approved`, `pending_rejected`, `refused`, `failed`
    /// or `skipped`.
    pub outcome: String,
    pub link_found: bool,
    /// What the plan expected, independent of what the bot did.
    pub expected_join: bool,
    pub admin_decision: Option<String>,
    pub error: Option<String>,
    pub pre_join_nonce: Option<String>,
    pub pre_join_visible: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalRecord {
    pub id: String,
    pub space: String,
    pub account: String,
    /// `kick` or `ban`.
    pub kind: String,
    pub at: Option<u64>,
    pub sentinel_nonce: Option<String>,
    pub sentinel_at: Option<u64>,
    pub sentinel_visible: Option<bool>,
    pub old_link_nonce: Option<String>,
    pub old_link_attempted_at: Option<u64>,
    pub old_link_joined: Option<bool>,
    pub unbanned_at: Option<u64>,
    pub new_link_nonce: Option<String>,
    pub new_joined_at: Option<u64>,
    pub new_joined: Option<bool>,
    /// The plan expects a successful new-link rejoin.
    pub new_expected: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceRecord {
    pub id: String,
    pub account: String,
    pub device: Option<String>,
    pub space: String,
    pub channel: String,
    pub join_at: Option<u64>,
    pub leave_at: Option<u64>,
    pub joined: bool,
    pub left: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollRecord {
    pub nonce: String,
    pub space: String,
    pub channel: String,
    pub question: String,
    pub options: Vec<String>,
    pub created_at: Option<u64>,
    pub votes: BTreeMap<String, u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRecord {
    pub at: u64,
    pub checks: u64,
    pub findings: Vec<Finding>,
}

impl LifeLedger {
    #[must_use]
    pub fn friend(&self, a: &str, b: &str) -> bool {
        self.friends.contains(&pair(a, b))
    }

    pub(super) fn require_friend(&self, a: &str, b: &str) -> Result<(), String> {
        self.friend(a, b)
            .then_some(())
            .ok_or_else(|| "not_friends".to_owned())
    }

    pub fn add_friend(&mut self, a: &str, b: &str) {
        self.friends.insert(pair(a, b));
    }

    pub fn remove_friend(&mut self, a: &str, b: &str) {
        self.friends.remove(&pair(a, b));
    }

    pub fn skip_link(&mut self, nonce: &str) {
        self.skipped_links.insert(nonce.to_owned());
    }

    #[must_use]
    pub fn link_skipped(&self, nonce: &str) -> bool {
        self.skipped_links.contains(nonce)
    }

    pub fn block(&mut self, a: &str, b: &str) {
        self.blocked.insert(pair(a, b));
        self.remove_friend(a, b);
    }

    pub fn unblock(&mut self, a: &str, b: &str) {
        self.blocked.remove(&pair(a, b));
    }

    #[must_use]
    pub fn member(&self, space: &str, account: &str) -> bool {
        self.spaces
            .get(space)
            .and_then(|space| space.members.get(account))
            .is_some_and(MemberState::current)
            || self
                .groups
                .get(space)
                .and_then(|group| group.members.get(account))
                .is_some_and(MemberState::current)
    }

    #[must_use]
    pub fn departure(&self, space: &str, account: &str) -> Option<u64> {
        let member = self
            .spaces
            .get(space)
            .and_then(|s| s.members.get(account))
            .or_else(|| self.groups.get(space)?.members.get(account))?;
        if member.current() {
            return None;
        }
        member.left_at.into_iter().chain(member.removed_at).max()
    }

    #[must_use]
    pub fn members(&self, space: &str) -> BTreeSet<String> {
        self.spaces
            .get(space)
            .map(|space| {
                space
                    .members
                    .iter()
                    .filter(|(_, member)| member.current())
                    .map(|(account, _)| account.clone())
                    .collect()
            })
            .or_else(|| {
                self.groups.get(space).map(|group| {
                    group
                        .members
                        .iter()
                        .filter(|(_, member)| member.current())
                        .map(|(account, _)| account.clone())
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    #[must_use]
    pub fn device_set(&self, account: &str) -> BTreeSet<String> {
        self.devices.get(account).cloned().unwrap_or_default()
    }

    pub fn action_done(
        &mut self,
        id: &str,
        device: Option<String>,
        outcome: &str,
        detail: Option<String>,
        at: u64,
    ) {
        if let Some(action) = self.actions.iter_mut().find(|action| action.id == id) {
            action.device = device;
            action.done_at = Some(at);
            action.outcome = outcome.to_owned();
            action.detail = detail;
        }
    }
}

pub fn pair(a: &str, b: &str) -> (String, String) {
    if a < b {
        (a.to_owned(), b.to_owned())
    } else {
        (b.to_owned(), a.to_owned())
    }
}

#[must_use]
pub fn pending_key(requester: &str, target: &str) -> String {
    format!("{requester}>{target}")
}

/// A hard finding with the evidence the brief asks for: who, what, when,
/// expected and seen.
pub fn soft(
    category: &str,
    device: Option<&str>,
    account: Option<&str>,
    item: Option<&str>,
    detail: String,
) -> Finding {
    Finding {
        category: category.to_owned(),
        hard: false,
        device: device.map(str::to_owned),
        account: account.map(str::to_owned),
        item: item.map(str::to_owned),
        detail,
    }
}

pub fn hard(
    category: &str,
    device: Option<&str>,
    account: Option<&str>,
    item: Option<&str>,
    detail: String,
) -> Finding {
    Finding {
        category: category.to_owned(),
        hard: true,
        device: device.map(str::to_owned),
        account: account.map(str::to_owned),
        item: item.map(str::to_owned),
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_and_space_departures_end_delivery_only_for_the_reader_who_left() {
        let mut life = LifeLedger::default();
        let group = life.groups.entry("g1".into()).or_default();
        let reader = group.members.entry("a09".into()).or_default();
        reader.joined_at = Some(100);
        reader.left_at = Some(2_147);
        assert_eq!(life.departure("g1", "a09"), Some(2_147));
        assert_eq!(life.departure("g1", "a08"), None);
        let member = life
            .spaces
            .entry("s1".into())
            .or_default()
            .members
            .entry("a09".into())
            .or_default();
        member.joined_at = Some(100);
        member.removed_at = Some(250);
        assert_eq!(life.departure("s1", "a09"), Some(250));
        life.spaces
            .get_mut("s1")
            .unwrap()
            .members
            .get_mut("a09")
            .unwrap()
            .joined_at = Some(500);
        assert_eq!(life.departure("s1", "a09"), None);
    }

    #[test]
    fn only_confirmed_friendships_can_be_removed() {
        let mut life = LifeLedger::default();
        assert_eq!(life.require_friend("a04", "a07"), Err("not_friends".into()));
        life.pending
            .insert(pending_key("a08", "a00"), PendingRecord::default());
        assert!(life.require_friend("a00", "a08").is_err());
        life.add_friend("a08", "a00");
        assert!(life.require_friend("a00", "a08").is_ok());
        life.remove_friend("a00", "a08");
        assert!(life.require_friend("a00", "a08").is_err());
    }

    #[test]
    fn a_skipped_link_is_kept_for_its_join() {
        let mut ledger = LifeLedger::default();
        assert!(!ledger.link_skipped("link-1"));
        ledger.skip_link("link-1");
        assert!(ledger.link_skipped("link-1"));
        assert!(!ledger.link_skipped("link-2"));
    }
}
