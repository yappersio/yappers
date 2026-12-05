//! The life oracle's expectations, split from the bot calls so the rules can
//! be unit-tested on fixtures: a blocked pair, a removed member, a join
//! through a link found in a message, and membership convergence. The
//! runtime side gathers observations with the bots' own query commands and
//! hands them to these pure checks.

use std::collections::{BTreeMap, BTreeSet};

use crate::orch::{life::ledger::RemovalRecord, verify::Finding};

use super::ledger::{BlockRecord, MemberState, hard};

/// Whether a member may hold a message signed at `sent_at`, by the Space or
/// group history policy and the member's own join/leave/removal times.
#[must_use]
pub fn history_allows(history: &str, member: &MemberState, sent_at: u64, group: bool) -> bool {
    // `from_grant` is the product's `last_7_days` window: a message sent
    // shortly before the join is part of the granted history, not a leak.
    const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
    let full = group || matches!(history, "all_retained" | "full");
    let joined_at = member.joined_at.unwrap_or(0);
    let in_window = sent_at.saturating_add(WEEK_MS) >= joined_at;
    if member.current() {
        return full || in_window;
    }
    // A former member held what its history granted while it was in: with a
    // full history that is everything sent before it went, older messages
    // included (an `all_retained` join backfills them).
    let left = member.left_at.into_iter().chain(member.removed_at).max();
    let before_leave = left.is_none_or(|left| sent_at <= left);
    before_leave && (full || in_window)
}

/// Whether a contacts list holds a pending or accepted request from `peer`.
#[must_use]
pub fn contact_lists_request(contacts: &[serde_json::Value], peer: &str) -> bool {
    contacts.iter().any(|contact| {
        contact["accountId"] == peer
            && matches!(contact["state"].as_str(), Some("pending" | "accepted"))
    })
}

#[derive(Clone, Debug, Default)]
pub struct BlockObservation {
    /// Devices that show the blocked one's probe DM.
    pub probe_seen: Vec<String>,
    /// Whether a friend request through the blocker's code was refused
    /// while the block stood (`None`: not attempted).
    pub friend_request_refused: Option<bool>,
    /// The blocker's devices that should show the post-unblock DM.
    pub after_unblock_expected: Vec<String>,
    pub after_unblock_seen: Vec<String>,
}

#[must_use]
pub fn check_block(block: &BlockRecord, observation: &BlockObservation) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !observation.probe_seen.is_empty() {
        findings.push(hard(
            "life_block_leak",
            observation.probe_seen.first().map(String::as_str),
            Some(&block.blocked),
            Some(&block.probe_nonce),
            format!(
                "{} blocked {} at {}; the blocked account's DM probe was not delivered to the blocker, but {} device(s) show it: {}",
                block.blocker,
                block.blocked,
                block.blocked_at.unwrap_or_default(),
                observation.probe_seen.len(),
                observation.probe_seen.join(", ")
            ),
        ));
    }
    if observation.friend_request_refused == Some(false) {
        findings.push(hard(
            "life_block_friend_request",
            None,
            Some(&block.blocked),
            None,
            format!(
                "{} blocked {} at {}; a friend request through the blocker's own code was accepted while the block stood",
                block.blocker,
                block.blocked,
                block.blocked_at.unwrap_or_default()
            ),
        ));
    }
    if !observation.after_unblock_expected.is_empty() {
        let missing: Vec<&String> = observation
            .after_unblock_expected
            .iter()
            .filter(|device| !observation.after_unblock_seen.contains(device))
            .collect();
        if !missing.is_empty() {
            findings.push(hard(
                "life_unblock_messaging",
                missing.first().map(|device| device.as_str()),
                Some(&block.blocker),
                block.after_unblock_nonce.as_deref(),
                format!(
                    "{} unblocked {} at {}; after the unblock the blocked account's DM is missing on {} of {} blocker device(s) (missing {})",
                    block.blocker,
                    block.blocked,
                    block.unblocked_at.unwrap_or_default(),
                    missing.len(),
                    observation.after_unblock_expected.len(),
                    missing
                        .iter()
                        .map(|device| device.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
    }
    findings
}

#[derive(Clone, Debug, Default)]
pub struct RemovalObservation {
    /// Devices that show a message posted after the removal.
    pub sentinel_seen: Vec<String>,
    /// Whether the old link brought the banned account back (`None`: not
    /// attempted).
    pub old_link_joined: Option<bool>,
    /// Whether the new link brought the unbanned account back.
    pub new_joined: Option<bool>,
    pub new_expected: bool,
}

#[must_use]
pub fn check_removal(record: &RemovalRecord, observation: &RemovalObservation) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !observation.sentinel_seen.is_empty() {
        findings.push(hard(
            "life_removed_read",
            observation.sentinel_seen.first().map(String::as_str),
            Some(&record.account),
            record.sentinel_nonce.as_deref(),
            format!(
                "{} was {} from {} at {}; a message posted after the removal is readable on {} of its devices: {}",
                record.account,
                record.kind,
                record.space,
                record.at.unwrap_or_default(),
                observation.sentinel_seen.len(),
                observation.sentinel_seen.join(", ")
            ),
        ));
    }
    if record.kind == "ban" && observation.old_link_joined == Some(true) {
        findings.push(hard(
            "life_ban_old_link",
            None,
            Some(&record.account),
            record.old_link_nonce.as_deref(),
            format!(
                "{} was banned from {} at {}; its old join link still let it back in at {}",
                record.account,
                record.space,
                record.at.unwrap_or_default(),
                record.old_link_attempted_at.unwrap_or_default()
            ),
        ));
    }
    if (observation.new_expected || record.new_expected) && observation.new_joined != Some(true) {
        findings.push(hard(
            "life_unban_rejoin",
            None,
            Some(&record.account),
            record.new_link_nonce.as_deref(),
            format!(
                "{} was unbanned from {} at {}; a new link did not bring it back (joined {:?})",
                record.account,
                record.space,
                record.unbanned_at.unwrap_or_default(),
                observation.new_joined
            ),
        ));
    }
    findings
}

#[derive(Clone, Debug, Default)]
pub struct LinkJoinObservation {
    pub link_found: bool,
    /// The share action never produced a link (its DM failed).
    pub no_link: bool,
    pub joined: bool,
    /// The plan's expectation, not the observed outcome.
    pub expect_joined: bool,
    pub actual_space: Option<String>,
    /// A message sent before the join, and whether the joiner's device shows
    /// it.
    pub pre_join_nonce: Option<String>,
    pub pre_join_visible: Option<bool>,
    pub expected_history: String,
}

#[must_use]
pub fn check_link_join(
    account: &str,
    space: &str,
    expected_space_id: Option<&str>,
    observation: &LinkJoinObservation,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if observation.no_link {
        findings.push(hard(
            "life_link_not_delivered",
            None,
            Some(account),
            None,
            format!(
                "{account} was told to join {space} from a link, but the link message was never sent (the share action failed)"
            ),
        ));
        return findings;
    }
    if !observation.link_found {
        findings.push(hard(
            "life_link_not_in_message",
            None,
            Some(account),
            None,
            format!(
                "{account} was told to join {space} from a link in a message, but no such link was readable in the message"
            ),
        ));
        return findings;
    }
    if observation.expect_joined != observation.joined {
        findings.push(hard(
            "life_link_join",
            None,
            Some(account),
            None,
            format!(
                "{account} joining {space} from a message link: expected joined {}, saw {}",
                observation.expect_joined, observation.joined
            ),
        ));
    }
    if let (Some(expected), Some(actual)) = (expected_space_id, observation.actual_space.as_deref())
        && expected != actual
    {
        findings.push(hard(
            "life_link_wrong_space",
            None,
            Some(account),
            None,
            format!("{account} joined {actual} through {space}'s link; expected {expected}"),
        ));
    }
    // A join the owner rejected (or that otherwise did not happen) grants no
    // history, so what the would-be member saw before it is not judged.
    if observation.joined
        && let Some(visible) = observation.pre_join_visible
    {
        // Both history policies grant a message sent minutes before the
        // join: `from_grant` is the product's last-seven-days window, and
        // `all_retained` grants everything.
        let expected = true;
        if visible != expected {
            findings.push(hard(
                "life_join_history",
                None,
                Some(account),
                observation.pre_join_nonce.as_deref(),
                format!(
                    "{account} joined {space} with history `{}`; a message sent before the join was expected {} but was {}",
                    observation.expected_history,
                    if expected { "visible" } else { "absent" },
                    if visible { "visible" } else { "absent" }
                ),
            ));
        }
    }
    findings
}

#[derive(Clone, Debug, Default)]
pub struct MembershipExpectation {
    pub space: String,
    pub members: BTreeSet<String>,
    pub roles: BTreeMap<String, String>,
    pub channels: BTreeSet<String>,
    /// The app account ids the swarm created; any other id a device lists is
    /// an outside member and is ignored.
    pub known: BTreeSet<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MembershipObservation {
    pub device: String,
    pub account: String,
    pub listed: bool,
    pub members: BTreeSet<String>,
    pub roles: BTreeMap<String, String>,
    pub channels: BTreeSet<String>,
    /// Members the swarm did not create (ignored by the check).
    pub outside_members: BTreeSet<String>,
}

#[must_use]
pub fn check_membership(
    expectation: &MembershipExpectation,
    observation: &MembershipObservation,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !observation.listed {
        findings.push(hard(
            "life_membership_missing",
            Some(&observation.device),
            Some(&observation.account),
            Some(&expectation.space),
            format!(
                "{} at {}: expected the Space listed as joined; the device does not list it",
                expectation.space, observation.device
            ),
        ));
        return findings;
    }
    // Accounts the swarm did not create (a person who joined from the real
    // app) are outside members: they are listed, never a mismatch.
    let members: BTreeSet<String> = observation
        .members
        .iter()
        .filter(|account| expectation.known.contains(*account))
        .cloned()
        .collect();
    if members != expectation.members {
        findings.push(hard(
            "life_membership",
            Some(&observation.device),
            Some(&observation.account),
            Some(&expectation.space),
            format!(
                "{} at {}: expected members {:?}; saw {:?} (missing {:?}, extra {:?})",
                expectation.space,
                observation.device,
                expectation.members,
                members,
                expectation.members.difference(&members).collect::<Vec<_>>(),
                members.difference(&expectation.members).collect::<Vec<_>>()
            ),
        ));
    }
    let roles: BTreeMap<String, String> = observation
        .roles
        .iter()
        .filter(|(account, _)| expectation.known.contains(*account))
        .map(|(account, role)| (account.clone(), role.clone()))
        .collect();
    if roles != expectation.roles {
        findings.push(hard(
            "life_roles",
            Some(&observation.device),
            Some(&observation.account),
            Some(&expectation.space),
            format!(
                "{} at {}: expected roles {:?}; saw {:?}",
                expectation.space, observation.device, expectation.roles, roles
            ),
        ));
    }
    if observation.channels != expectation.channels {
        findings.push(hard(
            "life_channels",
            Some(&observation.device),
            Some(&observation.account),
            Some(&expectation.space),
            format!(
                "{} at {}: expected channels {:?}; saw {:?}",
                expectation.space, observation.device, expectation.channels, observation.channels
            ),
        ));
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_record() -> BlockRecord {
        BlockRecord {
            id: "l0001".to_owned(),
            blocker: "a00".to_owned(),
            blocked: "a01".to_owned(),
            blocked_at: Some(1_000),
            probe_nonce: "probe".to_owned(),
            unblocked_at: Some(5_000),
            after_unblock_nonce: Some("after".to_owned()),
            ..BlockRecord::default()
        }
    }

    #[test]
    fn a_block_probe_must_not_show_on_the_blocker() {
        let findings = check_block(
            &block_record(),
            &BlockObservation {
                probe_seen: vec!["a00-d1".to_owned()],
                friend_request_refused: Some(true),
                after_unblock_expected: vec!["a00-d1".to_owned()],
                after_unblock_seen: vec!["a00-d1".to_owned()],
            },
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, "life_block_leak");
        assert!(findings[0].hard);
        assert!(findings[0].detail.contains("a00-d1"));
    }

    #[test]
    fn a_friend_request_through_the_blockers_code_is_refused() {
        let findings = check_block(
            &block_record(),
            &BlockObservation {
                friend_request_refused: Some(false),
                after_unblock_expected: vec!["a00-d1".to_owned()],
                after_unblock_seen: vec!["a00-d1".to_owned()],
                ..BlockObservation::default()
            },
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, "life_block_friend_request");
    }

    #[test]
    fn after_unblock_the_dm_reaches_every_blocker_device() {
        let findings = check_block(
            &block_record(),
            &BlockObservation {
                friend_request_refused: Some(true),
                after_unblock_expected: vec!["a00-d1".to_owned(), "a00-d2".to_owned()],
                after_unblock_seen: vec!["a00-d1".to_owned()],
                ..BlockObservation::default()
            },
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, "life_unblock_messaging");
        assert!(findings[0].detail.contains("a00-d2"));
    }

    fn removal(kind: &str) -> RemovalRecord {
        RemovalRecord {
            id: "r1".to_owned(),
            space: "s1".to_owned(),
            account: "a01".to_owned(),
            kind: kind.to_owned(),
            at: Some(1_000),
            sentinel_nonce: Some("sentinel".to_owned()),
            old_link_nonce: Some("old".to_owned()),
            new_link_nonce: Some("new".to_owned()),
            unbanned_at: Some(5_000),
            ..RemovalRecord::default()
        }
    }

    #[test]
    fn a_removed_member_reads_nothing_posted_after_the_removal() {
        let findings = check_removal(
            &removal("kick"),
            &RemovalObservation {
                sentinel_seen: vec!["a01-d1".to_owned()],
                new_joined: Some(true),
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, "life_removed_read");
    }

    #[test]
    fn a_kick_that_did_not_land_is_a_finding() {
        // The kick is recorded, but the target still reads a message posted
        // after it: the removal did not take effect on its device.
        let findings = check_removal(
            &removal("kick"),
            &RemovalObservation {
                sentinel_seen: vec!["a01-d1".to_owned()],
                new_joined: Some(true),
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert!(
            findings
                .iter()
                .any(|finding| { finding.category == "life_removed_read" && finding.hard })
        );
    }

    #[test]
    fn a_banned_members_old_link_is_void_and_a_new_link_works() {
        let old = check_removal(
            &removal("ban"),
            &RemovalObservation {
                old_link_joined: Some(true),
                new_joined: Some(true),
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].category, "life_ban_old_link");
        let new = check_removal(
            &removal("ban"),
            &RemovalObservation {
                old_link_joined: Some(false),
                new_joined: Some(false),
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].category, "life_unban_rejoin");
    }

    #[test]
    fn an_undeliverable_new_link_after_unban_is_a_finding() {
        let mut record = removal("ban");
        record.new_expected = true;
        let findings = check_removal(
            &record,
            &RemovalObservation {
                old_link_joined: Some(false),
                new_joined: None,
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.category == "life_unban_rejoin")
        );
    }

    #[test]
    fn a_targeted_invite_old_link_rejoin_is_a_ban_finding() {
        let findings = check_removal(
            &removal("ban"),
            &RemovalObservation {
                old_link_joined: Some(true),
                new_joined: Some(true),
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.category == "life_ban_old_link")
        );
    }

    #[test]
    fn a_planned_approval_that_is_rejected_is_a_link_finding() {
        let findings = check_link_join(
            "a01",
            "s1",
            Some("space-1"),
            &LinkJoinObservation {
                link_found: true,
                joined: false,
                expect_joined: true,
                expected_history: "all_retained".to_owned(),
                ..LinkJoinObservation::default()
            },
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.category == "life_link_join")
        );
    }

    #[test]
    fn a_member_list_that_has_not_converged_is_a_finding() {
        let expectation = MembershipExpectation {
            space: "s1".to_owned(),
            members: BTreeSet::from(["a00".to_owned(), "a01".to_owned()]),
            roles: BTreeMap::new(),
            channels: BTreeSet::new(),
            known: BTreeSet::from(["a00".to_owned(), "a01".to_owned()]),
        };
        let observation = MembershipObservation {
            device: "a00-d1".to_owned(),
            account: "a00".to_owned(),
            listed: true,
            members: BTreeSet::from(["a00".to_owned()]),
            ..MembershipObservation::default()
        };
        assert!(
            check_membership(&expectation, &observation)
                .iter()
                .any(|finding| finding.category == "life_membership")
        );
    }

    #[test]
    fn an_unban_is_checked_only_against_the_new_link() {
        let findings = check_removal(
            &removal("ban"),
            &RemovalObservation {
                old_link_joined: Some(false),
                new_joined: Some(true),
                new_expected: true,
                ..RemovalObservation::default()
            },
        );
        assert!(findings.is_empty());
    }

    #[test]
    fn a_link_join_must_be_found_in_the_message_and_land_in_the_right_history() {
        let good = check_link_join(
            "a01",
            "s1",
            Some("space-1"),
            &LinkJoinObservation {
                link_found: true,
                no_link: false,
                joined: true,
                expect_joined: true,
                actual_space: Some("space-1".to_owned()),
                pre_join_nonce: Some("before".to_owned()),
                pre_join_visible: Some(true),
                expected_history: "from_grant".to_owned(),
            },
        );
        assert!(good.is_empty());
        let bad_history = check_link_join(
            "a01",
            "s1",
            Some("space-1"),
            &LinkJoinObservation {
                link_found: true,
                no_link: false,
                joined: true,
                expect_joined: true,
                actual_space: Some("space-1".to_owned()),
                pre_join_nonce: Some("before".to_owned()),
                pre_join_visible: Some(false),
                expected_history: "from_grant".to_owned(),
            },
        );
        assert_eq!(bad_history.len(), 1);
        assert_eq!(bad_history[0].category, "life_join_history");
        let wrong = check_link_join(
            "a01",
            "s1",
            Some("space-1"),
            &LinkJoinObservation {
                link_found: true,
                joined: true,
                expect_joined: true,
                actual_space: Some("space-2".to_owned()),
                expected_history: "all_retained".to_owned(),
                ..LinkJoinObservation::default()
            },
        );
        assert_eq!(wrong.len(), 1);
        assert_eq!(wrong[0].category, "life_link_wrong_space");
        let missing = check_link_join(
            "a01",
            "s1",
            Some("space-1"),
            &LinkJoinObservation {
                link_found: false,
                expected_history: "all_retained".to_owned(),
                ..LinkJoinObservation::default()
            },
        );
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].category, "life_link_not_in_message");
    }

    #[test]
    fn a_blocked_contact_is_not_a_pending_request() {
        let contacts = vec![
            serde_json::json!({"accountId":"peer-a","state":"blocked"}),
            serde_json::json!({"accountId":"peer-b","state":"pending"}),
            serde_json::json!({"accountId":"peer-c","state":"accepted"}),
        ];
        assert!(!contact_lists_request(&contacts, "peer-a"));
        assert!(contact_lists_request(&contacts, "peer-b"));
        assert!(contact_lists_request(&contacts, "peer-c"));
        assert!(!contact_lists_request(&contacts, "peer-d"));
    }

    #[test]
    fn a_rejected_join_is_not_judged_on_the_history_it_never_got() {
        // smoke 2026-12-04 (seed 7): a06's approval link to s1 was rejected; the
        // message before it was rightly absent on a06.
        let rejected = check_link_join(
            "a06",
            "s1",
            Some("space-1"),
            &LinkJoinObservation {
                link_found: true,
                joined: false,
                expect_joined: false,
                pre_join_nonce: Some("594d7115911b".to_owned()),
                pre_join_visible: Some(false),
                expected_history: "all_retained".to_owned(),
                ..LinkJoinObservation::default()
            },
        );
        assert!(rejected.is_empty(), "{rejected:?}");
    }

    #[test]
    fn a_former_member_with_full_history_may_hold_messages_older_than_its_join() {
        // smoke 2026-12-04 (seed 7): a07 joined the all-retained s1 after a01's
        // message, was backfilled with it, then left; holding it is no leak.
        let former = MemberState {
            joined_at: Some(1_000),
            left_at: Some(5_000),
            ..MemberState::default()
        };
        assert!(history_allows("all_retained", &former, 500, false));
        assert!(!history_allows("all_retained", &former, 6_000, false));
    }

    #[test]
    fn a_left_group_member_cannot_read_post_leave_messages() {
        let member = MemberState {
            joined_at: Some(100),
            left_at: Some(200),
            ..MemberState::default()
        };
        assert!(history_allows("full", &member, 150, true));
        assert!(!history_allows("full", &member, 250, true));
        let joined = MemberState {
            joined_at: Some(7 * 24 * 60 * 60 * 1_000 + 300),
            ..MemberState::default()
        };
        assert!(history_allows("full", &joined, 150, true));
        assert!(!history_allows("from_grant", &joined, 150, false));
        assert!(history_allows("from_grant", &joined, 350, false));
    }

    #[test]
    fn a_human_member_is_an_outside_member_not_a_violation() {
        let expectation = MembershipExpectation {
            space: "s1".to_owned(),
            members: BTreeSet::from(["a00".to_owned(), "a01".to_owned()]),
            roles: BTreeMap::new(),
            channels: BTreeSet::from(["c1".to_owned()]),
            known: BTreeSet::from(["a00".to_owned(), "a01".to_owned()]),
        };
        let observation = MembershipObservation {
            device: "a00-d1".to_owned(),
            account: "a00".to_owned(),
            listed: true,
            members: BTreeSet::from([
                "a00".to_owned(),
                "a01".to_owned(),
                "human-account".to_owned(),
            ]),
            roles: BTreeMap::from([("human-account".to_owned(), "role-1".to_owned())]),
            channels: expectation.channels.clone(),
            outside_members: BTreeSet::from(["human-account".to_owned()]),
        };
        assert!(
            check_membership(&expectation, &observation).is_empty(),
            "the human's id must not count as an extra member or role"
        );
    }

    #[test]
    fn membership_must_match_members_roles_and_channels() {
        let expectation = MembershipExpectation {
            space: "s1".to_owned(),
            members: BTreeSet::from(["a00".to_owned(), "a01".to_owned()]),
            roles: BTreeMap::from([("a01".to_owned(), "role-1".to_owned())]),
            channels: BTreeSet::from(["c1".to_owned()]),
            known: BTreeSet::from(["a00".to_owned(), "a01".to_owned()]),
        };
        let good = MembershipObservation {
            device: "a00-d1".to_owned(),
            account: "a00".to_owned(),
            listed: true,
            members: expectation.members.clone(),
            roles: expectation.roles.clone(),
            channels: expectation.channels.clone(),
            ..MembershipObservation::default()
        };
        assert!(check_membership(&expectation, &good).is_empty());
        let bad = MembershipObservation {
            members: BTreeSet::from(["a00".to_owned()]),
            ..good
        };
        let findings = check_membership(&expectation, &bad);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, "life_membership");
    }
}
