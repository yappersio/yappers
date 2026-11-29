//! Who holds a key line's epoch without its bundle (P-KEY-BUNDLE, amendment
//! 2026-10-06, the holder gap): only the sealer and the custodians of a
//! bundle can read who it seals to, so every other device judges it by
//! governance order instead.
//!
//! - **Holders.** An epoch counts as sealed to every account that read its
//!   line at the announcement: an account reading the line now whose access
//!   -- its membership incarnation, and for a private line the grant that
//!   reaches it, the role assignment that grant needs, or its Admin
//!   appointment -- lies in the announcement's causal past. For a
//!   channel-scope announcement that past is its own scope's and, through
//!   its anchor, the Space's (P-SPACE-AUTHZ).
//! - **Owed.** A reseal is owed to every account reading the line now whose
//!   access came after the announcement, or concurrently with it.
//! - **Exposed.** The epoch is exposed once a loss outside the
//!   announcement's causal past takes an incarnation inside it: a holder
//!   lost its standing after the key reached it.
//!
//! The query walks the announcement's causal past once, O(records), and then
//! reads each reader and each loss once: it runs where a rotation is
//! decided, never per event.

use std::collections::BTreeSet;

use hub_core::{
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomOperationId},
    room_scoped_control::{DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee},
};

use super::GovernanceState;
use crate::governance::{GovernanceEvaluator, checkpoint::covered, graph::NodeId};

/// How one epoch of a key line stands for its readers now (see the module
/// documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleEpochStanding {
    /// The line the epoch keys: a private channel's, or the Space's.
    pub line: RoomChannelId,
    /// The epoch's effective announcement.
    pub announcement: RoomOperationId,
    /// Every account reading the line now that read it at the announcement.
    pub holders: BTreeSet<AccountId>,
    /// Every account reading the line now whose access came after the
    /// announcement: a reseal of the epoch is owed to it.
    pub owed: BTreeSet<AccountId>,
    /// Whether a loss after the announcement, other than a device
    /// revocation, took a holder's standing.
    pub exposed: bool,
}

impl GovernanceEvaluator {
    /// How the effective epoch `epoch_id` stands for its line's readers by
    /// `state`, this evaluator's current governance (see the module
    /// documentation): `None` for an epoch without an effective announcement
    /// here.
    #[must_use]
    pub fn bundle_epoch_standing(
        &self,
        state: &GovernanceState,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<BundleEpochStanding> {
        let epoch = state.epoch(&epoch_id)?;
        let line = epoch.epoch_id_body.channel_id;
        let announcement = epoch.operation_id;
        let node = self.graph.get(announcement)?;
        let past = self.past_of(node);
        let before = |operation_id: RoomOperationId| {
            self.graph
                .get(operation_id)
                .is_some_and(|other| past.contains(&other))
        };
        let space_line = line == state.space_line();
        let readers: BTreeSet<AccountId> = if space_line {
            state.members().map(|(account, _)| account).collect()
        } else {
            state.channel_readers(line)
        };
        let mut holders = BTreeSet::new();
        let mut owed = BTreeSet::new();
        for account in readers {
            let held = state
                .line_access(account, line, space_line)
                .iter()
                .any(|source| source.iter().all(|record| before(*record)));
            if held {
                holders.insert(account);
            } else {
                owed.insert(account);
            }
        }
        // Only a loss of a member's own standing counts; whether a removed
        // device held this bundle is the exact chunk proof's question (hub-app
        // `key_bundle::current_device_exposure`).
        // P-KEY-BUNDLE D2: an account out of an OPEN Space only by its own
        // leaves does not expose the Space root, as for inline seals.
        let exposed = state.takes.iter().any(|(loss, takes)| {
            takes.channel.is_none_or(|channel| channel == line)
                && !before(*loss)
                && takes.accounts.iter().any(|(account, taken)| {
                    taken.keys().any(|incarnation| before(*incarnation))
                        && !(space_line && state.left_open_space_by_choice(*account))
                })
        }) || state.access_loss_exposes(line, before)
            || state.role_loss_exposes(before);
        Some(BundleEpochStanding {
            line,
            announcement,
            holders,
            owed,
            exposed,
        })
    }

    /// One affected reader only; the ORIGINAL announcement's frontier
    /// is derived once and reused. Role operations need no member scan.
    #[must_use]
    pub fn bundle_reader_owed(
        &self,
        state: &GovernanceState,
        epoch_id: ChannelKeyEpochId,
        account: AccountId,
    ) -> Option<bool> {
        let epoch = state.epoch(&epoch_id)?;
        let node = self.graph.get(epoch.operation_id)?;
        if crate::governance::checkpoint::unresolved_stub(&self.graph, node).is_some() {
            return None;
        }
        let frontier = self.graph.checkpoint_frontier(node);
        let line = epoch.epoch_id_body.channel_id;
        let space_line = line == state.space_line();
        let ways = state.line_access(account, line, space_line);
        if ways.is_empty() {
            return Some(false);
        }
        let before = |id| {
            self.graph.get(id).is_some_and(|other| {
                self.graph.contains(frontier, other)
                    || self.graph.nodes[node]
                        .anchor_heads()
                        .any(|head| self.graph.head_holds(head, id))
            })
        };
        Some(!ways.iter().any(|way| way.iter().all(|id| before(*id))))
    }

    /// One explicit ORIGINAL incarnation in this announcement's exact past.
    /// Fork sequence numbers or current membership are never a substitute.
    #[must_use]
    pub fn bundle_membership_before(
        &self,
        state: &GovernanceState,
        epoch_id: ChannelKeyEpochId,
        account: AccountId,
        membership: RoomOperationId,
    ) -> Option<bool> {
        let epoch = state.epoch(&epoch_id)?;
        let node = self.graph.get(epoch.operation_id)?;
        let member = self.graph.get(membership)?;
        let record = &self.graph.nodes[member];
        let matches = match &record.action {
            Action::SpaceCreated(action) => action.genesis.creator_account_id == account,
            Action::TargetInviteAccepted(action) => action.target_account_id == account,
            _ => false,
        };
        if !matches || !record.verdict.is_effective() {
            return Some(false);
        }
        // Positive evidence follows only explicit ORIGINAL parent/named
        // links and the signed cross-scope anchor heads. No clock prefix,
        // stub sequence comparison, or prepared whole-checkpoint frontier.
        let mut seen = BTreeSet::new();
        let mut stack = vec![node];
        let mut missing = false;
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            let record = &self.graph.nodes[current];
            if !record.is_present() {
                missing = true;
                continue;
            }
            if current == member {
                return Some(true);
            }
            let anchors: BTreeSet<_> = record.anchor_heads().collect();
            let mut ids = record.parents();
            ids.extend(record.named());
            for id in ids {
                match self.graph.get(id) {
                    Some(other)
                        if self.graph.nodes[other].body().scope == record.body().scope
                            || anchors.contains(&id) =>
                    {
                        stack.push(other)
                    }
                    Some(_) => {}
                    None => missing = true,
                }
            }
        }
        if missing { None } else { Some(false) }
    }

    /// The key line `channel` was on in the governance an anchor naming
    /// `heads` was written under (P-KEY-BUNDLE section 1, judged at the
    /// content's anchor): the Space's line while an effective access grant
    /// to everyone stood in the channel's records the heads hold -- one no
    /// effective revocation among them names -- else the channel's own. What
    /// keeps content written while a channel was everyone's readable once
    /// it is not, and holds content anchored after the switch to the
    /// channel's own line. O(records the heads hold); asked only for content
    /// under a Space-line epoch.
    #[must_use]
    pub fn channel_line_at(
        &self,
        channel: RoomChannelId,
        space_line: RoomChannelId,
        heads: &[RoomOperationId],
    ) -> RoomChannelId {
        let roots: Vec<NodeId> = heads
            .iter()
            .filter_map(|head| self.graph.get(*head))
            .filter(|node| self.graph.nodes[*node].channel() == Some(channel))
            .collect();
        let past = covered(&self.graph, &roots, true);
        let effective = |node: &NodeId| self.graph.nodes[*node].verdict.is_effective();
        let revoked: BTreeSet<RoomOperationId> = past
            .iter()
            .filter(|node| effective(node))
            .filter_map(|node| match &self.graph.nodes[*node].action {
                Action::ChannelAccessRevoked(revocation) => Some(revocation.grant_operation_id),
                _ => None,
            })
            .collect();
        let open = past.iter().filter(|node| effective(node)).any(|node| {
            let record = &self.graph.nodes[*node];
            matches!(
                &record.action,
                Action::ChannelAccessGranted(grant)
                    if grant.grantee == RoomChannelAccessGrantee::Everyone
            ) && !revoked.contains(&record.id())
        });
        if open { space_line } else { channel }
    }

    /// Every record in `node`'s causal past: its own scope's, and for a
    /// channel record the Space's through its anchor's heads.
    fn past_of(&self, node: NodeId) -> BTreeSet<NodeId> {
        let mut past = covered(&self.graph, &[node], false);
        let heads: Vec<NodeId> = self.graph.nodes[node]
            .anchor_heads()
            .filter_map(|head| self.graph.get(head))
            .collect();
        past.extend(covered(&self.graph, &heads, true));
        past
    }
}

impl GovernanceState {
    /// The ways `account` reads `line` now, each as the records that give it
    /// together: its current membership incarnation, and for a private line
    /// the grant reaching it, with the role assignment a role grant needs, or
    /// its Admin appointment. The owner, and any member on the Space's line,
    /// reads by its membership alone.
    fn line_access(
        &self,
        account: AccountId,
        line: RoomChannelId,
        space_line: bool,
    ) -> Vec<Vec<RoomOperationId>> {
        let Some(member) = self.members.get(&account) else {
            return Vec::new();
        };
        let membership = member.membership;
        if space_line || self.owner == Some(account) {
            return vec![vec![membership]];
        }
        let mut ways: Vec<Vec<RoomOperationId>> = member
            .appointments
            .iter()
            .map(|appointment| vec![membership, *appointment])
            .collect();
        for (grant_id, grant) in self.reaching(line, account, member) {
            match grant.grantee {
                RoomChannelAccessGrantee::Role { role_id } => {
                    for assignment in member.roles.get(&role_id).into_iter().flatten() {
                        ways.push(vec![membership, grant_id, *assignment]);
                    }
                }
                RoomChannelAccessGrantee::Member { .. } | RoomChannelAccessGrantee::Everyone => {
                    ways.push(vec![membership, grant_id]);
                }
            }
        }
        ways
    }
}
