//! The relay tree (`docs/design/screen-share.md`, "Fan-out and the relay
//! tree"): which node feeds each viewer of a share, as its sharer keeps it.
//!
//! The sharer is the root; every viewer is a node with at most
//! [`STREAM_MAX_CHILDREN`] children, no deeper than [`STREAM_MAX_DEPTH`] hops.
//! Each node's capacity is what it last reported, at the bitrate it
//! reported it for; a lower bitrate gives every node more places in
//! proportion. A viewer is placed at the node with a free place at the
//! smallest depth, the sharer first; ties go to the lighter branch -- the
//! fewer viewers under the sharer's child the candidate hangs from, so one
//! child does not carry the whole audience while another has places --
//! then to the most free places, then to the lowest round-trip time -- the
//! sharer's to the candidate, the one it measures -- then to the lowest
//! (account id, device id). A viewer is never placed under a node it may
//! not be (a block either way, a refusal, a stall), inside its own subtree,
//! or so deep that its subtree passes the depth limit: a viewer re-placed
//! keeps its subtree. Subtrees that lost their parent are placed together
//! ([`RelayTree::place_all`]): the strongest relays first, and a subtree no
//! node can hold whole is rebuilt -- its head placed alone, then its old
//! children, under it or elsewhere. A child reached over a relay counts
//! against the parent's relay budget; the sharer takes a viewer's path to
//! itself for its path to anyone, the one path it sees.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use hub_core::{
    limits::{STREAM_MAX_CHILDREN, STREAM_MAX_DEPTH},
    video_media::StreamPeer,
};

/// How many children a node feeds: in all, and over a relay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Capacity {
    pub(super) children: u8,
    pub(super) relayed: u8,
}

/// Where a viewer was placed: under a relaying viewer, or the sharer
/// (`None`), at `depth` hops from the sharer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Placement {
    pub(super) parent: Option<StreamPeer>,
    pub(super) depth: u8,
}

struct Node {
    /// `None` under the sharer, or while detached.
    parent: Option<StreamPeer>,
    /// Hops from the sharer.
    depth: u8,
    /// Placed, and its parent too, up to the sharer.
    attached: bool,
    children: BTreeSet<StreamPeer>,
    capacity: Capacity,
    /// The bitrate its capacity was reported at.
    reported_at_bps: u32,
    /// Its path to the sharer runs through a relay.
    relayed: bool,
    /// The sharer's round-trip time to it.
    rtt: Option<Duration>,
    /// The nodes it may not be placed under.
    excluded: BTreeSet<StreamPeer>,
    /// Its stage is hidden: it takes no new children.
    paused: bool,
}

/// What [`RelayTree::place_all`] did.
#[derive(Debug, Default)]
pub(super) struct Replaced {
    /// Each viewer placed, in order, and where.
    pub(super) placed: Vec<(StreamPeer, Placement)>,
    /// The viewers no node had a place for; none has children.
    pub(super) unplaced: Vec<StreamPeer>,
    /// (old parent, child) for each child taken off a subtree that was
    /// rebuilt; the old parent no longer feeds it unless placed under it
    /// again.
    pub(super) released: Vec<(StreamPeer, StreamPeer)>,
}

/// One share's relay tree (see the module doc).
pub(super) struct RelayTree {
    root: Capacity,
    root_children: BTreeSet<StreamPeer>,
    nodes: BTreeMap<StreamPeer, Node>,
    bitrate_bps: u32,
}

impl RelayTree {
    pub(super) fn new(root: Capacity, bitrate_bps: u32) -> Self {
        Self {
            root,
            root_children: BTreeSet::new(),
            nodes: BTreeMap::new(),
            bitrate_bps: bitrate_bps.max(1),
        }
    }

    pub(super) fn set_root(&mut self, root: Capacity) {
        self.root = root;
    }

    pub(super) fn set_bitrate(&mut self, bitrate_bps: u32) {
        self.bitrate_bps = bitrate_bps.max(1);
    }

    pub(super) fn contains(&self, viewer: StreamPeer) -> bool {
        self.nodes.contains_key(&viewer)
    }

    /// Every viewer in the tree, placed or waiting for a place.
    pub(super) fn viewers(&self) -> Vec<StreamPeer> {
        self.nodes.keys().copied().collect()
    }

    /// Every placed viewer and its place.
    pub(super) fn placed(&self) -> Vec<(StreamPeer, Placement)> {
        self.nodes
            .keys()
            .filter_map(|viewer| Some((*viewer, self.placement(*viewer)?)))
            .collect()
    }

    /// The sharer's own children.
    pub(super) fn root_children(&self) -> Vec<StreamPeer> {
        self.root_children.iter().copied().collect()
    }

    /// `viewer`'s place, if it has one.
    pub(super) fn placement(&self, viewer: StreamPeer) -> Option<Placement> {
        let node = self.nodes.get(&viewer)?;
        node.attached.then_some(Placement {
            parent: node.parent,
            depth: node.depth,
        })
    }

    /// The children `parent` feeds, the sharer's for `None`.
    pub(super) fn children_of(&self, parent: Option<StreamPeer>) -> Vec<StreamPeer> {
        match parent {
            None => self.root_children(),
            Some(parent) => self
                .nodes
                .get(&parent)
                .map(|node| node.children.iter().copied().collect())
                .unwrap_or_default(),
        }
    }

    /// Adds `viewer`, waiting for a place, reached over a relay or not.
    pub(super) fn add(&mut self, viewer: StreamPeer, relayed: bool, rtt: Option<Duration>) {
        self.nodes.entry(viewer).or_insert_with(|| Node {
            parent: None,
            depth: 0,
            attached: false,
            children: BTreeSet::new(),
            capacity: Capacity::default(),
            reported_at_bps: 1,
            relayed,
            rtt,
            excluded: BTreeSet::new(),
            paused: false,
        });
    }

    /// `viewer`'s stage is hidden, or shown again.
    pub(super) fn set_paused(&mut self, viewer: StreamPeer, paused: bool) {
        if let Some(node) = self.nodes.get_mut(&viewer) {
            node.paused = paused;
        }
    }

    /// `viewer`'s path to the sharer now.
    pub(super) fn set_path(&mut self, viewer: StreamPeer, relayed: bool, rtt: Option<Duration>) {
        if let Some(node) = self.nodes.get_mut(&viewer) {
            node.relayed = relayed;
            node.rtt = rtt;
        }
    }

    /// What `viewer` reported it feeds, at `bitrate_bps`.
    pub(super) fn set_capacity(
        &mut self,
        viewer: StreamPeer,
        capacity: Capacity,
        bitrate_bps: u32,
    ) {
        if let Some(node) = self.nodes.get_mut(&viewer) {
            node.capacity = capacity;
            node.reported_at_bps = bitrate_bps.max(1);
        }
    }

    /// `viewer` may never be placed under `parent`.
    pub(super) fn exclude(&mut self, viewer: StreamPeer, parent: StreamPeer) {
        if let Some(node) = self.nodes.get_mut(&viewer) {
            node.excluded.insert(parent);
        }
    }

    /// Takes `viewer` off its place, keeping its subtree, and returns the
    /// node that fed it, `None` for the sharer; nothing when it had none.
    pub(super) fn detach(&mut self, viewer: StreamPeer) -> Option<Option<StreamPeer>> {
        let node = self.nodes.get_mut(&viewer)?;
        if !node.attached {
            return None;
        }
        node.attached = false;
        let parent = node.parent.take();
        match parent {
            None => {
                self.root_children.remove(&viewer);
            }
            Some(parent) => {
                if let Some(parent) = self.nodes.get_mut(&parent) {
                    parent.children.remove(&viewer);
                }
            }
        }
        Some(parent)
    }

    /// Removes `viewer` from the tree; returns its children, each waiting
    /// for a place of its own with its subtree.
    pub(super) fn remove(&mut self, viewer: StreamPeer) -> Vec<StreamPeer> {
        self.detach(viewer);
        let Some(node) = self.nodes.remove(&viewer) else {
            return Vec::new();
        };
        self.orphan_children(node)
    }

    /// Takes `viewer` off its place but keeps its node, so the parents it
    /// refused stay excluded when it is placed again; returns its children,
    /// each waiting for a place of its own with its subtree.
    pub(super) fn orphan(&mut self, viewer: StreamPeer) -> Vec<StreamPeer> {
        self.detach(viewer);
        let Some(node) = self.nodes.get_mut(&viewer) else {
            return Vec::new();
        };
        let children = std::mem::take(&mut node.children);
        for child in &children {
            if let Some(child) = self.nodes.get_mut(child) {
                child.parent = None;
                child.attached = false;
            }
        }
        children.into_iter().collect()
    }

    fn orphan_children(&mut self, node: Node) -> Vec<StreamPeer> {
        for child in &node.children {
            if let Some(child) = self.nodes.get_mut(child) {
                child.parent = None;
                child.attached = false;
            }
        }
        node.children.into_iter().collect()
    }

    /// Places `viewer`, which waits for a place, with its subtree (see the
    /// module doc); `None` when no node has a place for it.
    pub(super) fn place(&mut self, viewer: StreamPeer) -> Option<Placement> {
        let node = self.nodes.get(&viewer)?;
        if node.attached {
            return None;
        }
        let height = self.height(viewer);
        let relayed = node.relayed;
        let subtree = self.subtree(viewer);
        let loads = self.branch_loads();
        let root = (self.fits(None, relayed) && height < STREAM_MAX_DEPTH).then_some((
            0,
            0,
            Reverse(self.free(None)),
            Duration::ZERO,
            None,
        ));
        let best = self
            .nodes
            .iter()
            .filter(|(candidate, candidate_node)| {
                !subtree.contains(*candidate)
                    && !node.excluded.contains(*candidate)
                    && !candidate_node.paused
                    && candidate_node.depth + 1 + height <= STREAM_MAX_DEPTH
                    && self.fits(Some(**candidate), relayed)
            })
            .filter_map(|(candidate, candidate_node)| {
                let branch = self.branch_of(*candidate)?;
                Some((
                    candidate_node.depth,
                    loads.get(&branch).copied().unwrap_or(0),
                    Reverse(self.free(Some(*candidate))),
                    candidate_node.rtt.unwrap_or(Duration::MAX),
                    Some(*candidate),
                ))
            })
            .chain(root)
            .min()?;
        let parent = best.4;
        let depth = best.0 + 1;
        self.attach(viewer, parent, depth);
        Some(Placement { parent, depth })
    }

    /// Places `heads`, each waiting for a place with its subtree, all at
    /// once: the ones with the most places to give first, so the strongest
    /// relays take the places nearest the sharer and the rest can hang
    /// below them. A subtree no node holds whole is rebuilt: its head waits
    /// alone, a leaf now, and its old children each wait with their own
    /// subtree -- the head, placed, can take them again. Only leaves are left
    /// unplaced, and only when no node has a place for any of them.
    pub(super) fn place_all(&mut self, heads: Vec<StreamPeer>) -> Replaced {
        let mut replaced = Replaced::default();
        let mut waiting = heads;
        let mut placed_before = 0;
        loop {
            waiting.sort_by_key(|viewer| {
                (
                    Reverse(self.capacity(Some(*viewer)).children),
                    Reverse(self.subtree(*viewer).len()),
                    *viewer,
                )
            });
            let mut failed = Vec::new();
            for viewer in waiting {
                match self.place(viewer) {
                    Some(placement) => replaced.placed.push((viewer, placement)),
                    None => failed.push(viewer),
                }
            }
            if failed.is_empty() {
                break;
            }
            let progressed = replaced.placed.len() > placed_before;
            placed_before = replaced.placed.len();
            if progressed {
                waiting = failed;
                continue;
            }
            // Nothing fitted: rebuild the largest subtree that failed.
            let Some(head) = failed
                .iter()
                .copied()
                .filter(|viewer| {
                    self.nodes
                        .get(viewer)
                        .is_some_and(|node| !node.children.is_empty())
                })
                .max_by_key(|viewer| (self.subtree(*viewer).len(), Reverse(*viewer)))
            else {
                replaced.unplaced = failed;
                break;
            };
            let children = self.orphan(head);
            replaced
                .released
                .extend(children.iter().map(|child| (head, *child)));
            failed.extend(children);
            waiting = failed;
        }
        replaced
    }

    /// Whether any node, the sharer included, has a place for one more
    /// viewer with no children, reached over a relay or not: a waiting
    /// viewer that still finds none is not short of capacity, only of a
    /// node it may be placed under.
    pub(super) fn has_room(&self, relayed: bool) -> bool {
        self.fits(None, relayed)
            || self.nodes.iter().any(|(candidate, node)| {
                !node.paused
                    && node.depth < STREAM_MAX_DEPTH
                    && self.reachable(*candidate)
                    && self.fits(Some(*candidate), relayed)
            })
    }

    /// The viewer to lift a hop, under the sharer, while the sharer has a
    /// place for it: one a sharer's child feeds, from the branch carrying
    /// the most viewers, then the one with the largest subtree (it lifts the
    /// most viewers), then the lowest round-trip time, then the lowest
    /// (account id, device id). Its subtree moves with it, so no depth
    /// grows. `None` when the sharer has no place for any.
    pub(super) fn promotion(&self) -> Option<StreamPeer> {
        let loads = self.branch_loads();
        self.nodes
            .iter()
            .filter(|(viewer, node)| {
                node.attached
                    && node.depth == 2
                    && self.reachable(**viewer)
                    && self.fits(None, node.relayed)
            })
            .filter_map(|(viewer, node)| {
                let branch = self.branch_of(*viewer)?;
                Some((
                    Reverse(loads.get(&branch).copied().unwrap_or(0)),
                    Reverse(self.subtree(*viewer).len()),
                    node.rtt.unwrap_or(Duration::MAX),
                    *viewer,
                ))
            })
            .min()
            .map(|(_, _, _, viewer)| viewer)
    }

    /// How many viewers `viewer`'s subtree holds, itself included.
    pub(super) fn subtree_len(&self, viewer: StreamPeer) -> usize {
        self.subtree(viewer).len()
    }

    /// The sharer's child `viewer` hangs from, itself for one; `None` while
    /// it or a node above it waits for a place.
    fn branch_of(&self, viewer: StreamPeer) -> Option<StreamPeer> {
        let mut current = viewer;
        for _ in 0..=STREAM_MAX_DEPTH {
            let node = self.nodes.get(&current)?;
            if !node.attached {
                return None;
            }
            match node.parent {
                None => return Some(current),
                Some(parent) => current = parent,
            }
        }
        None
    }

    /// How many placed viewers hang from each of the sharer's children.
    fn branch_loads(&self) -> BTreeMap<StreamPeer, usize> {
        let mut loads = BTreeMap::new();
        for viewer in self.nodes.keys() {
            if let Some(branch) = self.branch_of(*viewer) {
                *loads.entry(branch).or_insert(0) += 1;
            }
        }
        loads
    }

    /// Places `viewer`, which waits for a place, under the sharer whatever
    /// its capacity: a child past the relay budget that nothing else can
    /// take keeps its feed.
    pub(super) fn place_under_sharer(&mut self, viewer: StreamPeer) {
        if self.nodes.get(&viewer).is_some_and(|node| !node.attached) {
            self.attach(viewer, None, 1);
        }
    }

    fn attach(&mut self, viewer: StreamPeer, parent: Option<StreamPeer>, depth: u8) {
        match parent {
            None => {
                self.root_children.insert(viewer);
            }
            Some(parent) => {
                if let Some(parent) = self.nodes.get_mut(&parent) {
                    parent.children.insert(viewer);
                }
            }
        }
        if let Some(node) = self.nodes.get_mut(&viewer) {
            node.parent = parent;
            node.attached = true;
        }
        self.set_depths(viewer, depth);
    }

    fn set_depths(&mut self, viewer: StreamPeer, depth: u8) {
        let children = match self.nodes.get_mut(&viewer) {
            Some(node) => {
                node.depth = depth;
                node.children.iter().copied().collect::<Vec<_>>()
            }
            None => return,
        };
        for child in children {
            self.set_depths(child, depth + 1);
        }
    }

    /// Whether `viewer` and every node above it is placed.
    fn reachable(&self, viewer: StreamPeer) -> bool {
        self.branch_of(viewer).is_some()
    }

    /// `viewer` and everything below it.
    fn subtree(&self, viewer: StreamPeer) -> BTreeSet<StreamPeer> {
        let mut subtree = BTreeSet::new();
        let mut next = vec![viewer];
        while let Some(current) = next.pop() {
            if subtree.insert(current)
                && let Some(node) = self.nodes.get(&current)
            {
                next.extend(node.children.iter().copied());
            }
        }
        subtree
    }

    /// How many hops the deepest node below `viewer` is from it.
    fn height(&self, viewer: StreamPeer) -> u8 {
        let Some(node) = self.nodes.get(&viewer) else {
            return 0;
        };
        node.children
            .iter()
            .map(|child| 1 + self.height(*child))
            .max()
            .unwrap_or(0)
    }

    /// `parent`'s capacity at the current bitrate, the sharer's for `None`.
    pub(super) fn capacity(&self, parent: Option<StreamPeer>) -> Capacity {
        self.capacity_at(parent, self.bitrate_bps, self.root)
    }

    /// `parent`'s capacity at `bitrate_bps`, `root` for the sharer.
    fn capacity_at(
        &self,
        parent: Option<StreamPeer>,
        bitrate_bps: u32,
        root: Capacity,
    ) -> Capacity {
        let Some(parent) = parent else {
            return root;
        };
        let Some(node) = self.nodes.get(&parent) else {
            return Capacity::default();
        };
        let scale = |count: u8| {
            let scaled =
                u64::from(count) * u64::from(node.reported_at_bps) / u64::from(bitrate_bps.max(1));
            u8::try_from(scaled.min(u64::from(STREAM_MAX_CHILDREN))).unwrap_or(STREAM_MAX_CHILDREN)
        };
        let children = scale(node.capacity.children);
        Capacity {
            children,
            relayed: scale(node.capacity.relayed).min(children),
        }
    }

    fn free(&self, parent: Option<StreamPeer>) -> u8 {
        let fed = u8::try_from(self.children_of(parent).len()).unwrap_or(u8::MAX);
        self.capacity(parent).children.saturating_sub(fed)
    }

    fn relayed_children(&self, parent: Option<StreamPeer>) -> u8 {
        let relayed = self
            .children_of(parent)
            .iter()
            .filter(|child| self.nodes.get(child).is_some_and(|node| node.relayed))
            .count();
        u8::try_from(relayed).unwrap_or(u8::MAX)
    }

    /// Whether `parent` has a place for a child reached over a relay or not.
    fn fits(&self, parent: Option<StreamPeer>, relayed: bool) -> bool {
        self.free(parent) > 0
            && (!relayed || self.relayed_children(parent) < self.capacity(parent).relayed)
    }

    /// Whether every node, the sharer's `root` included, still has room for
    /// the children it feeds at `bitrate_bps`.
    pub(super) fn fits_at(&self, bitrate_bps: u32, root: Capacity) -> bool {
        let fits = |parent: Option<StreamPeer>| {
            let capacity = self.capacity_at(parent, bitrate_bps, root);
            usize::from(capacity.children) >= self.children_of(parent).len()
                && capacity.relayed >= self.relayed_children(parent)
        };
        fits(None) && self.nodes.keys().all(|node| fits(Some(*node)))
    }

    /// The children `parent` feeds over a relay beyond its relay budget,
    /// the last ones first, re-checked each second.
    pub(super) fn over_relay_budget(&self, parent: Option<StreamPeer>) -> Vec<StreamPeer> {
        let budget = usize::from(self.capacity(parent).relayed);
        let relayed: Vec<StreamPeer> = self
            .children_of(parent)
            .into_iter()
            .filter(|child| self.nodes.get(child).is_some_and(|node| node.relayed))
            .collect();
        relayed.into_iter().skip(budget).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hub_core::{
        ids::{AccountId, DeviceId},
        video_media::StreamPeer,
    };

    use super::{Capacity, Placement, RelayTree};

    const BITRATE: u32 = 2_500_000;
    const EIGHT: Capacity = Capacity {
        children: 8,
        relayed: 2,
    };

    fn peer(index: u16) -> StreamPeer {
        let [low, high] = index.to_le_bytes();
        let mut bytes = [0x5a; 32];
        bytes[0] = low;
        bytes[1] = high;
        StreamPeer {
            account_id: AccountId::from_bytes(bytes),
            device_id: DeviceId::from_bytes(bytes),
        }
    }

    fn capacity(children: u8) -> Capacity {
        Capacity {
            children,
            relayed: children,
        }
    }

    /// Adds `viewer` over a direct path and places it.
    fn join(tree: &mut RelayTree, viewer: StreamPeer) -> Option<Placement> {
        tree.add(viewer, false, None);
        tree.place(viewer)
    }

    fn under(parent: Option<StreamPeer>, depth: u8) -> Option<Placement> {
        Some(Placement { parent, depth })
    }

    #[test]
    fn fifty_viewers_with_capacity_eight_land_within_depth_three() {
        let mut tree = RelayTree::new(EIGHT, BITRATE);
        for index in 0..50 {
            let viewer = peer(index);
            let placement = join(&mut tree, viewer).expect("every viewer finds a place");
            assert!(
                placement.depth <= 3,
                "viewer {index} at depth {}",
                placement.depth
            );
            tree.set_capacity(viewer, EIGHT, BITRATE);
        }
        assert_eq!(tree.root_children().len(), 8);
        assert_eq!(tree.placed().len(), 50);
        let deepest = tree
            .placed()
            .iter()
            .map(|(_, placement)| placement.depth)
            .max();
        assert_eq!(deepest, Some(2));
    }

    #[test]
    fn a_viewer_goes_to_the_shallowest_node_then_the_lighter_branch_then_most_places() {
        let mut tree = RelayTree::new(capacity(2), BITRATE);
        let (a, b) = (peer(1), peer(2));
        assert_eq!(join(&mut tree, a), under(None, 1));
        assert_eq!(join(&mut tree, b), under(None, 1));
        tree.set_capacity(a, capacity(1), BITRATE);
        tree.set_capacity(b, capacity(3), BITRATE);
        // Both at depth 1, both branches as light: more free places first.
        assert_eq!(join(&mut tree, peer(3)), under(Some(b), 2));
        // B's branch now carries more: A's lighter branch takes the next,
        // though B has more places left.
        assert_eq!(join(&mut tree, peer(4)), under(Some(a), 2));
        // A is full: B takes the rest of depth 2.
        assert_eq!(join(&mut tree, peer(5)), under(Some(b), 2));
        assert_eq!(join(&mut tree, peer(6)), under(Some(b), 2));
        // Depth 2 next, the lighter branch first: A's child, though B's
        // child has more places.
        tree.set_capacity(peer(3), capacity(2), BITRATE);
        tree.set_capacity(peer(4), capacity(1), BITRATE);
        assert_eq!(join(&mut tree, peer(7)), under(Some(peer(4)), 3));
        assert_eq!(join(&mut tree, peer(8)), under(Some(peer(3)), 3));
        assert_eq!(join(&mut tree, peer(9)), under(Some(peer(3)), 3));
        assert_eq!(join(&mut tree, peer(10)), None);
    }

    #[test]
    fn equal_branches_and_places_go_to_the_lowest_round_trip_time() {
        let mut tree = RelayTree::new(capacity(2), BITRATE);
        let (a, b) = (peer(1), peer(2));
        join(&mut tree, a);
        join(&mut tree, b);
        tree.set_capacity(a, capacity(2), BITRATE);
        tree.set_capacity(b, capacity(2), BITRATE);
        tree.set_path(a, false, Some(Duration::from_millis(30)));
        tree.set_path(b, false, Some(Duration::from_millis(10)));
        assert_eq!(join(&mut tree, peer(3)), under(Some(b), 2));
        assert_eq!(join(&mut tree, peer(4)), under(Some(a), 2));
        assert_eq!(join(&mut tree, peer(5)), under(Some(b), 2));
    }

    #[test]
    fn exclusions_and_a_viewers_own_subtree_are_never_its_parent() {
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        let (a, b, c) = (peer(1), peer(2), peer(3));
        assert_eq!(join(&mut tree, a), under(None, 1));
        tree.set_capacity(a, capacity(2), BITRATE);
        assert_eq!(join(&mut tree, b), under(Some(a), 2));
        tree.set_capacity(b, capacity(2), BITRATE);
        // C may not be under A: it goes under B.
        tree.add(c, false, None);
        tree.exclude(c, a);
        assert_eq!(tree.place(c), under(Some(b), 3));

        // B moves: never under C, its own child, and not under A.
        assert_eq!(tree.detach(b), Some(Some(a)));
        tree.exclude(b, a);
        assert_eq!(tree.place(b), None);
        // The sharer gains a place: B goes there with C below it.
        tree.set_root(capacity(2));
        assert_eq!(tree.place(b), under(None, 1));
        assert_eq!(tree.placement(c), under(Some(b), 2));
    }

    #[test]
    fn a_subtree_keeps_its_shape_when_it_moves_and_never_passes_the_depth_limit() {
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        let chain: Vec<StreamPeer> = (1..=4).map(peer).collect();
        for (depth, viewer) in (1_u8..).zip(&chain) {
            let placement = join(&mut tree, *viewer).expect("a place in the chain");
            assert_eq!(placement.depth, depth);
            tree.set_capacity(*viewer, capacity(1), BITRATE);
        }
        // A node at the depth limit feeds nobody.
        assert_eq!(join(&mut tree, peer(5)), None);

        // The chain's head leaves: its child moves up with its subtree.
        assert_eq!(tree.remove(chain[0]), vec![chain[1]]);
        assert_eq!(tree.place(chain[1]), under(None, 1));
        assert_eq!(tree.placement(chain[2]), under(Some(chain[1]), 2));
        assert_eq!(tree.placement(chain[3]), under(Some(chain[2]), 3));
        assert_eq!(tree.placement(peer(5)), None);
        assert_eq!(tree.place(peer(5)), under(Some(chain[3]), 4));

        // A subtree three deep cannot go under a node at depth 2.
        let mut deep = RelayTree::new(capacity(1), BITRATE);
        let (a, b) = (peer(10), peer(11));
        join(&mut deep, a);
        deep.set_capacity(a, capacity(1), BITRATE);
        join(&mut deep, b);
        deep.set_capacity(b, capacity(8), BITRATE);
        for viewer in &chain {
            deep.add(*viewer, false, None);
            deep.exclude(*viewer, b);
        }
        // A detached chain of four: its head waits with three below it.
        deep.set_root(capacity(2));
        assert_eq!(deep.place(chain[0]), under(None, 1));
        for pair in chain.windows(2) {
            deep.set_capacity(pair[0], capacity(1), BITRATE);
            assert!(deep.place(pair[1]).is_some());
        }
        deep.detach(chain[0]);
        deep.set_root(capacity(1));
        assert_eq!(
            deep.place(chain[0]),
            None,
            "no place holds a subtree of four"
        );
    }

    #[test]
    fn relayed_children_count_against_the_relay_budget() {
        let mut tree = RelayTree::new(EIGHT, BITRATE);
        for index in 1..=2 {
            tree.add(peer(index), true, None);
            assert_eq!(tree.place(peer(index)), under(None, 1));
        }
        // The sharer's relay budget is spent; a direct viewer still fits.
        tree.add(peer(3), true, None);
        assert_eq!(tree.place(peer(3)), None);
        assert_eq!(join(&mut tree, peer(4)), under(None, 1));
        // A viewer that can feed relayed children takes it.
        tree.set_capacity(peer(4), capacity(2), BITRATE);
        assert_eq!(tree.place(peer(3)), under(Some(peer(4)), 2));

        // A direct child whose path turns relayed is past the budget.
        tree.set_path(peer(4), true, None);
        assert_eq!(tree.over_relay_budget(None), vec![peer(4)]);
        tree.set_path(peer(4), false, None);
        assert!(tree.over_relay_budget(None).is_empty());
    }

    #[test]
    fn a_lower_bitrate_gives_every_node_more_places() {
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        let a = peer(1);
        join(&mut tree, a);
        tree.set_capacity(a, capacity(2), BITRATE);
        assert_eq!(tree.capacity(Some(a)).children, 2);
        tree.set_bitrate(BITRATE / 2);
        assert_eq!(tree.capacity(Some(a)).children, 4);
        tree.set_bitrate(BITRATE / 10);
        assert_eq!(tree.capacity(Some(a)).children, 8, "never past eight");
    }

    #[test]
    fn a_hidden_viewer_takes_no_new_children() {
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        let a = peer(1);
        join(&mut tree, a);
        tree.set_capacity(a, EIGHT, BITRATE);
        tree.set_paused(a, true);
        assert_eq!(join(&mut tree, peer(2)), None);
        tree.set_paused(a, false);
        assert_eq!(tree.place(peer(2)), under(Some(a), 2));
    }

    /// Places each of `layout`'s (viewer, parent, capacity) in order, under
    /// its parent; the sharer for `None`.
    fn build(tree: &mut RelayTree, layout: &[(StreamPeer, Option<StreamPeer>, u8)]) {
        for (viewer, parent, places) in layout {
            tree.add(*viewer, false, None);
            // Only `parent` may take it, so the tree has the given shape.
            for (other, _, _) in layout {
                if Some(*other) != *parent && other != viewer {
                    tree.exclude(*viewer, *other);
                }
            }
            let placement = tree.place(*viewer).expect("the layout fits");
            assert_eq!(placement.parent, *parent, "{viewer:?}");
            tree.set_capacity(*viewer, capacity(*places), BITRATE);
        }
        // Exclusions were only there to shape the tree.
        for (viewer, _, _) in layout {
            if let Some(node) = tree.nodes.get_mut(viewer) {
                node.excluded.clear();
            }
        }
    }

    #[test]
    fn eleven_viewers_under_the_sharers_one_child_are_all_placed_again_when_it_leaves() {
        // The busy-swarm watch party: the sharer feeds one child, which
        // carries the other eleven viewers, four hops deep at most.
        let relay = peer(1);
        let hub = peer(2);
        let lean = peer(3);
        let (h1, h2, h3) = (peer(10), peer(11), peer(12));
        let (g1, g2, g3, g4) = (peer(20), peer(21), peer(22), peer(23));
        let (l1, l2) = (peer(30), peer(31));
        // The sharer's upload carries one child only.
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        build(
            &mut tree,
            &[
                (relay, None, 2),
                (hub, Some(relay), 8),
                (lean, Some(relay), 1),
                (h1, Some(hub), 2),
                (h2, Some(hub), 1),
                (h3, Some(hub), 1),
                (g1, Some(h1), 0),
                (g2, Some(h1), 0),
                (g3, Some(h2), 0),
                (g4, Some(h3), 0),
                (l1, Some(lean), 1),
                (l2, Some(l1), 0),
            ],
        );
        assert_eq!(tree.root_children(), vec![relay]);
        assert_eq!(tree.subtree_len(relay), 12);

        let orphans = tree.remove(relay);
        let replaced = tree.place_all(orphans);
        assert!(
            replaced.unplaced.is_empty(),
            "nobody waits: {:?}",
            replaced.unplaced
        );
        assert_eq!(tree.placed().len(), 11, "all eleven are placed again");
        // The strongest relay takes the sharer's one place; the other
        // subtree hangs below it whole.
        assert_eq!(tree.root_children(), vec![hub]);
        assert_eq!(tree.placement(lean), under(Some(hub), 2));
        assert_eq!(tree.placement(l2), under(Some(l1), 4));
        assert!(replaced.released.is_empty(), "no subtree was taken apart");
    }

    #[test]
    fn a_subtree_no_node_holds_whole_is_rebuilt_around_its_head() {
        // R feeds X (three children, each with one below) and Y. X loses
        // R: no node left can hold X with its subtree two deep, but X alone
        // fits under Y, and its old children and theirs fit under X and R.
        let (r, x, y) = (peer(1), peer(2), peer(3));
        let (x1, x2, x3) = (peer(10), peer(11), peer(12));
        let (x1a, x2a, x3a) = (peer(20), peer(21), peer(22));
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        build(
            &mut tree,
            &[
                (r, None, 2),
                (x, Some(r), 5),
                (y, Some(r), 1),
                (x1, Some(x), 1),
                (x2, Some(x), 1),
                (x3, Some(x), 1),
                (x1a, Some(x1), 0),
                (x2a, Some(x2), 0),
                (x3a, Some(x3), 0),
            ],
        );
        tree.detach(x);
        tree.exclude(x, r);
        let replaced = tree.place_all(vec![x]);
        assert!(replaced.unplaced.is_empty(), "{:?}", replaced.unplaced);
        assert_eq!(tree.placed().len(), 9);
        assert_eq!(tree.placement(x), under(Some(y), 3));
        let deepest = tree
            .placed()
            .iter()
            .map(|(_, placement)| placement.depth)
            .max();
        assert_eq!(deepest, Some(4));
        // X's three children came off it, then two of them lost theirs.
        assert_eq!(replaced.released.len(), 5);
    }

    #[test]
    fn only_leaves_wait_and_only_when_no_node_has_a_place() {
        let (r, x) = (peer(1), peer(2));
        let (x1, x2) = (peer(10), peer(11));
        let mut tree = RelayTree::new(capacity(1), BITRATE);
        build(
            &mut tree,
            &[
                (r, None, 1),
                (x, Some(r), 2),
                (x1, Some(x), 0),
                (x2, Some(x), 0),
            ],
        );
        assert!(!tree.has_room(false), "every place is taken");
        let orphans = tree.remove(r);
        let replaced = tree.place_all(orphans);
        assert!(replaced.unplaced.is_empty());
        assert_eq!(tree.placement(x), under(None, 1));
        assert!(!tree.has_room(false));

        // X leaves: the sharer's one place for two leaves that feed nobody.
        let orphans = tree.remove(x);
        let replaced = tree.place_all(orphans);
        assert_eq!(replaced.placed.len(), 1);
        assert_eq!(replaced.unplaced.len(), 1);
        assert!(!tree.has_room(false), "the one left waits for real room");
        tree.set_root(capacity(2));
        assert!(tree.has_room(false));
    }
}
