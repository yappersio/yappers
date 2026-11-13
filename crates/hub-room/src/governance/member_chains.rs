//! Local causal member-count building blocks. Branch summaries share an immutable set of
//! ended incarnation ids, so advancing a chain does not copy its membership history.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use hub_core::ids::{AccountId, RoomOperationId};

use super::graph::NodeId;

#[derive(Clone, Debug)]
pub(super) struct MemberSummary {
    pub(super) branch: MemberBranch,
    /// Exact membership in the causal past plus this record. Absent for legacy
    /// stubs and checkpoint paths whose existing frontier proof is required.
    pub(super) accounts: Option<super::member_count_accounts::MemberAccounts>,
    pub(super) fingerprint: [u8; 32],
    pub(super) complete: bool,
}

pub(super) struct MemberFrontierView {
    pub(super) fingerprint: [u8; 32],
    pub(super) founders: BTreeMap<AccountId, Incarnation>,
    pub(super) ended: EndedIncarnations,
    pub(super) members: u32,
}

impl MemberFrontierView {
    pub(super) fn live(&self, account: AccountId) -> Option<Incarnation> {
        self.founders
            .get(&account)
            .copied()
            .filter(|incarnation| !self.ended.contains(incarnation.operation_id))
    }
}

const FRONTIER_VIEW_CAPACITY: usize = 16;

/// The sixteen most recently queried causal frontiers. Recency scans are bounded by sixteen;
/// an old but active checkpoint must survive newer, inactive checkpoint entries.
#[derive(Default)]
pub(super) struct MemberFrontierViews {
    entries: BTreeMap<RoomOperationId, Arc<MemberFrontierView>>,
    recency: VecDeque<RoomOperationId>,
}

impl MemberFrontierViews {
    fn remove_recency(&mut self, operation: RoomOperationId) {
        if let Some(position) = self.recency.iter().position(|id| *id == operation) {
            self.recency.remove(position);
        }
    }

    pub(super) fn get(
        &mut self,
        operation: RoomOperationId,
        fingerprint: [u8; 32],
    ) -> Option<Arc<MemberFrontierView>> {
        let view = self.entries.get(&operation)?;
        if view.fingerprint != fingerprint {
            self.entries.remove(&operation);
            self.remove_recency(operation);
            return None;
        }
        let view = Arc::clone(view);
        self.remove_recency(operation);
        self.recency.push_back(operation);
        Some(view)
    }

    pub(super) fn insert(&mut self, operation: RoomOperationId, view: Arc<MemberFrontierView>) {
        self.remove_recency(operation);
        self.entries.insert(operation, view);
        self.recency.push_back(operation);
        while self.recency.len() > FRONTIER_VIEW_CAPACITY {
            let oldest = self.recency.pop_front().expect("over capacity");
            self.entries.remove(&oldest);
        }
    }
}

type Link = Option<Arc<EndedNode>>;

#[derive(Clone, Debug)]
struct EndedNode {
    id: RoomOperationId,
    height: u16,
    left: Link,
    right: Link,
}

impl EndedNode {
    fn new(id: RoomOperationId, left: Link, right: Link) -> Arc<Self> {
        Arc::new(Self {
            id,
            height: 1 + Self::height(&left).max(Self::height(&right)),
            left,
            right,
        })
    }

    fn height(link: &Link) -> u16 {
        link.as_ref().map_or(0, |node| node.height)
    }

    fn balanced(id: RoomOperationId, left: Link, right: Link) -> Arc<Self> {
        if Self::height(&left) > Self::height(&right) + 1 {
            let left = left.unwrap();
            if Self::height(&left.right) > Self::height(&left.left) {
                let middle = left.right.as_ref().unwrap();
                return Self::new(
                    middle.id,
                    Some(Self::new(left.id, left.left.clone(), middle.left.clone())),
                    Some(Self::new(id, middle.right.clone(), right)),
                );
            }
            return Self::new(
                left.id,
                left.left.clone(),
                Some(Self::new(id, left.right.clone(), right)),
            );
        }
        if Self::height(&right) > Self::height(&left) + 1 {
            let right = right.unwrap();
            if Self::height(&right.left) > Self::height(&right.right) {
                let middle = right.left.as_ref().unwrap();
                return Self::new(
                    middle.id,
                    Some(Self::new(id, left, middle.left.clone())),
                    Some(Self::new(
                        right.id,
                        middle.right.clone(),
                        right.right.clone(),
                    )),
                );
            }
            return Self::new(
                right.id,
                Some(Self::new(id, left, right.left.clone())),
                right.right.clone(),
            );
        }
        Self::new(id, left, right)
    }
}

/// An immutable ordered set. Each insertion shares untouched subtrees with its predecessor;
/// AVL rotations bound search paths even for deliberately ordered operation ids.
#[derive(Clone, Debug, Default)]
pub(super) struct EndedIncarnations(Link);

impl EndedIncarnations {
    pub(super) fn shares_root(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        }
    }

    pub(super) fn merged(&self, other: &Self) -> Self {
        if match (&self.0, &other.0) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        } {
            return self.clone();
        }
        let mut merged = self.clone();
        let mut stack: Vec<_> = other.0.as_ref().into_iter().cloned().collect();
        while let Some(node) = stack.pop() {
            merged = merged.with(node.id);
            stack.extend(node.left.as_ref().into_iter().cloned());
            stack.extend(node.right.as_ref().into_iter().cloned());
        }
        merged
    }
    pub(super) fn contains(&self, id: RoomOperationId) -> bool {
        let mut current = self.0.as_deref();
        while let Some(node) = current {
            match id.cmp(&node.id) {
                std::cmp::Ordering::Less => current = node.left.as_deref(),
                std::cmp::Ordering::Greater => current = node.right.as_deref(),
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
    }

    pub(super) fn with(&self, id: RoomOperationId) -> Self {
        if self.contains(id) {
            return self.clone();
        }
        fn insert(link: &Link, id: RoomOperationId) -> Arc<EndedNode> {
            let Some(node) = link else {
                return EndedNode::new(id, None, None);
            };
            match id.cmp(&node.id) {
                std::cmp::Ordering::Equal => Arc::clone(node),
                std::cmp::Ordering::Less => {
                    let left = insert(&node.left, id);
                    EndedNode::balanced(node.id, Some(left), node.right.clone())
                }
                std::cmp::Ordering::Greater => {
                    let right = insert(&node.right, id);
                    EndedNode::balanced(node.id, node.left.clone(), Some(right))
                }
            }
        }
        Self(Some(insert(&self.0, id)))
    }
}

/// One incarnation as the count orders them: by its founding record's depth
/// in the graph, a causal fact (a rejoin after a kick lies deeper than the
/// kick, which lies deeper than what it ended), then by id -- never by the
/// signed time its author chose (deep audit 2026-11-12, M3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Incarnation {
    pub(super) depth: u32,
    pub(super) operation_id: RoomOperationId,
}

/// A chain's newest effective acceptance/genesis, and effective incarnation endings. A query
/// reads only the summaries of that account's founder/denier chains at its causal frontier.
#[derive(Clone, Debug, Default)]
pub(super) struct MemberBranch {
    pub(super) founder: Option<Incarnation>,
    pub(super) ended: EndedIncarnations,
}

impl MemberBranch {
    pub(super) fn merged(&self, other: &Self) -> Self {
        Self {
            founder: self.founder.max(other.founder),
            ended: self.ended.merged(&other.ended),
        }
    }
    pub(super) fn advanced(
        &self,
        effective_founder: Option<Incarnation>,
        effective_ending: Option<RoomOperationId>,
    ) -> Self {
        Self {
            founder: self.founder.max(effective_founder),
            ended: effective_ending.map_or_else(|| self.ended.clone(), |id| self.ended.with(id)),
        }
    }
}

/// Selects one account's latest effective incarnation at a frontier. Each supplied summary
/// must belong to a founder/denier chain head held by that frontier; concurrent heads outside
/// it are deliberately absent. An ending of an older incarnation cannot end a rejoin.
pub(super) fn live_incarnation<'a>(
    founders: impl IntoIterator<Item = &'a MemberBranch>,
    deniers: impl IntoIterator<Item = &'a MemberBranch>,
) -> Option<Incarnation> {
    let latest = founders
        .into_iter()
        .filter_map(|branch| branch.founder)
        .max()?;
    (!deniers
        .into_iter()
        .any(|branch| branch.ended.contains(latest.operation_id)))
    .then_some(latest)
}

/// Narrows a frontier query to the chains which can change one account's membership. Recording
/// a membership-bearing record is a point update; no query visits other accounts' chains.
#[derive(Default)]
pub(super) struct MemberChains {
    founders: BTreeMap<AccountId, BTreeSet<usize>>,
    deniers: BTreeMap<AccountId, BTreeSet<usize>>,
    markers: BTreeMap<usize, BTreeMap<u64, Vec<NodeId>>>,
}

impl MemberChains {
    pub(super) fn record_marker(&mut self, chain: usize, seq: u64, node: NodeId) {
        self.markers
            .entry(chain)
            .or_default()
            .entry(seq)
            .or_default()
            .push(node);
    }

    pub(super) fn before_stub(&self, chain: usize, seq: u64) -> Option<NodeId> {
        let markers = self.markers.get(&chain)?.range(..seq).next_back()?.1;
        (markers.len() == 1).then(|| markers[0])
    }

    pub(super) fn ambiguous_before_stub(&self, chain: usize, seq: u64) -> bool {
        self.markers
            .get(&chain)
            .and_then(|markers| markers.range(..seq).next_back())
            .is_some_and(|(_, markers)| markers.len() > 1)
    }
    pub(super) fn record_founder(&mut self, account: AccountId, chain: usize) {
        self.founders.entry(account).or_default().insert(chain);
    }

    pub(super) fn record_denier(&mut self, account: AccountId, chain: usize) {
        self.deniers.entry(account).or_default().insert(chain);
    }

    pub(super) fn founders(&self, account: AccountId) -> impl Iterator<Item = usize> + '_ {
        self.founders
            .get(&account)
            .into_iter()
            .flat_map(|chains| chains.iter().copied())
    }

    pub(super) fn deniers(&self, account: AccountId) -> impl Iterator<Item = usize> + '_ {
        self.deniers
            .get(&account)
            .into_iter()
            .flat_map(|chains| chains.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: u32) -> RoomOperationId {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&value.to_be_bytes());
        RoomOperationId::from_bytes(bytes)
    }

    #[test]
    fn frontier_view_lru_keeps_two_hot_old_checkpoints_and_rejects_stale_fingerprints() {
        fn view(fingerprint: [u8; 32]) -> Arc<MemberFrontierView> {
            Arc::new(MemberFrontierView {
                fingerprint,
                founders: BTreeMap::new(),
                ended: EndedIncarnations::default(),
                members: 0,
            })
        }
        let fingerprint = [7; 32];
        let mut cache = MemberFrontierViews::default();
        for operation in 0..17 {
            cache.insert(id(operation), view(fingerprint));
            assert!(cache.entries.len() <= FRONTIER_VIEW_CAPACITY);
            assert!(cache.recency.len() <= FRONTIER_VIEW_CAPACITY);
        }
        assert!(cache.get(id(0), fingerprint).is_none());
        let first = view(fingerprint);
        let second = view(fingerprint);
        cache.insert(id(0), Arc::clone(&first));
        cache.insert(id(1), Arc::clone(&second));
        for operation in 17..64 {
            assert!(Arc::ptr_eq(&cache.get(id(0), fingerprint).unwrap(), &first));
            assert!(Arc::ptr_eq(
                &cache.get(id(1), fingerprint).unwrap(),
                &second
            ));
            cache.insert(id(operation), view(fingerprint));
            assert_eq!(cache.entries.len(), FRONTIER_VIEW_CAPACITY);
            assert_eq!(cache.recency.len(), FRONTIER_VIEW_CAPACITY);
        }
        assert!(Arc::ptr_eq(&cache.get(id(0), fingerprint).unwrap(), &first));
        assert!(Arc::ptr_eq(
            &cache.get(id(1), fingerprint).unwrap(),
            &second
        ));
        assert!(cache.get(id(0), [8; 32]).is_none());
        assert!(!cache.entries.contains_key(&id(0)));
        assert!(!cache.recency.contains(&id(0)));
        let refreshed = view([8; 32]);
        cache.insert(id(0), Arc::clone(&refreshed));
        assert!(Arc::ptr_eq(&cache.get(id(0), [8; 32]).unwrap(), &refreshed));
        assert!(Arc::ptr_eq(
            &cache.get(id(1), fingerprint).unwrap(),
            &second
        ));
        assert_eq!(cache.entries.len(), FRONTIER_VIEW_CAPACITY);
    }

    #[test]
    fn ended_incarnation_branches_keep_their_own_past() {
        let mut base = EndedIncarnations::default();
        for value in 0..2_000 {
            base = base.with(id(value));
        }
        let left = base.with(id(2_000));
        let right = base.with(id(2_001));
        for value in 0..2_000 {
            assert!(base.contains(id(value)));
            assert!(left.contains(id(value)));
            assert!(right.contains(id(value)));
        }
        assert!(!base.contains(id(2_000)));
        assert!(!base.contains(id(2_001)));
        assert!(left.contains(id(2_000)));
        assert!(!left.contains(id(2_001)));
        assert!(right.contains(id(2_001)));
        assert!(!right.contains(id(2_000)));
        let repeated = left.with(id(2_000));
        assert!(Arc::ptr_eq(
            left.0.as_ref().unwrap(),
            repeated.0.as_ref().unwrap()
        ));
        assert!(
            base.0.as_ref().unwrap().height <= 16,
            "ordered ids must not make a linear tree"
        );
    }

    #[test]
    fn a_rejoin_is_a_new_incarnation_and_ineffective_records_change_nothing() {
        let first = Incarnation {
            depth: 1_000,
            operation_id: id(1),
        };
        let second = Incarnation {
            depth: 2_000,
            operation_id: id(2),
        };
        let joined = MemberBranch::default().advanced(Some(first), None);
        let left = joined.advanced(None, Some(first.operation_id));
        let rejoined = left.advanced(Some(second), None);
        assert_eq!(rejoined.founder, Some(second));
        assert!(rejoined.ended.contains(first.operation_id));
        assert!(!rejoined.ended.contains(second.operation_id));
        let ineffective = rejoined.advanced(None, None);
        assert_eq!(ineffective.founder, rejoined.founder);
        assert!(Arc::ptr_eq(
            ineffective.ended.0.as_ref().unwrap(),
            rejoined.ended.0.as_ref().unwrap()
        ));
    }

    #[test]
    fn frontier_queries_exclude_concurrent_endings_and_old_incarnation_endings() {
        let first = Incarnation {
            depth: 1_000,
            operation_id: id(1),
        };
        let second = Incarnation {
            depth: 2_000,
            operation_id: id(2),
        };
        let founder_chain = MemberBranch::default().advanced(Some(first), None);
        let denial_chain = MemberBranch::default().advanced(None, Some(first.operation_id));
        let rejoin_chain = MemberBranch::default().advanced(Some(second), None);
        assert_eq!(live_incarnation([&founder_chain], []), Some(first));
        assert_eq!(live_incarnation([&founder_chain], [&denial_chain]), None);
        assert_eq!(
            live_incarnation([&founder_chain, &rejoin_chain], [&denial_chain]),
            Some(second)
        );
        let second_denial = denial_chain.advanced(None, Some(second.operation_id));
        assert_eq!(
            live_incarnation([&founder_chain, &rejoin_chain], [&second_denial]),
            None
        );
    }

    #[test]
    fn a_member_chain_lookup_does_not_visit_other_members() {
        let target = AccountId::from_bytes([1; 32]);
        let mut index = MemberChains::default();
        index.record_founder(target, 7);
        index.record_founder(target, 7);
        index.record_founder(target, 8);
        index.record_denier(target, 9);
        for count in [64, 512, 5_000] {
            for value in 0..count {
                let mut account = [2; 32];
                account[..4].copy_from_slice(&(value as u32).to_be_bytes());
                let account = AccountId::from_bytes(account);
                index.record_founder(account, 100 + value);
                index.record_denier(account, 200 + value);
            }
            assert_eq!(index.founders(target).collect::<Vec<_>>(), vec![7, 8]);
            assert_eq!(index.deniers(target).collect::<Vec<_>>(), vec![9]);
        }
    }

    #[test]
    fn a_stub_cannot_select_a_same_sequence_fork_by_arrival_order() {
        for nodes in [[11, 12], [12, 11]] {
            let mut index = MemberChains::default();
            for node in nodes {
                index.record_marker(7, 3, node);
            }
            assert!(index.ambiguous_before_stub(7, 4));
            assert_eq!(index.before_stub(7, 4), None);
        }
    }

    #[test]
    fn merging_member_branches_keeps_both_endings_and_the_existing_latest_order() {
        let first = Incarnation {
            depth: 2_000,
            operation_id: id(1),
        };
        let shallower_rejoin = Incarnation {
            depth: 1_000,
            operation_id: id(2),
        };
        let left = MemberBranch::default().advanced(Some(first), Some(first.operation_id));
        let right = MemberBranch::default().advanced(Some(shallower_rejoin), Some(id(3)));
        let merged = left.merged(&right);
        assert_eq!(
            merged.founder,
            Some(first),
            "the latest key is the founding record's depth, then id"
        );
        assert!(merged.ended.contains(first.operation_id));
        assert!(merged.ended.contains(id(3)));
        assert_eq!(
            live_incarnation([&merged], [&merged]),
            None,
            "a shallower rejoin must not change existing incarnation ordering"
        );
    }
}
