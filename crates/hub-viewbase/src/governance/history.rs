//! Shared governance history implementation.

use super::*;

/// The most earlier manifests [`historical_manifests`] derives (ADR 0055 plan
/// slice S37d).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_DERIVED_MANIFESTS: usize = 256;

/// The most earlier states [`historical_manifests`] holds at once, waiting or
/// seen: an account whose governance runs wide -- tens of concurrent heads --
/// has far more states than it derives manifests of, and each is kept.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub(super) const MAX_DERIVED_STATES: usize = 4 * MAX_DERIVED_MANIFESTS;

/// Every earlier manifest the account of `complete` held that its governance
/// history shows (ADR 0055 plan slice S37d, owner decision 64): the manifest
/// every earlier state of its governance reduces to. A state is a down-set of
/// the accepted operations -- every operation of it with all its parents --
/// whose heads are the manifest's governance heads, a single operation's
/// ancestor closure or several concurrent heads, as a pairing of two devices
/// that each imported the seed leaves. `operations` must be the closure
/// `complete` was validated from. A manifest is a pure function of the
/// governance under its heads, so an operation signed under any of these
/// verifies against its account's history without that manifest ever being
/// fetched. The states are visited from the current one down, one head
/// removed at a time, so the most recent come first; the current manifest is
/// left out.
///
/// Bounded whatever the governance's shape: at most [`MAX_DERIVED_MANIFESTS`]
/// manifests, at most [`MAX_DERIVED_STATES`] states ever generated, each a
/// bitset over the accepted operations, and at most
/// [`MAX_MANIFEST_GOVERNANCE_OPERATIONS`] operations of state reduced in
/// total, checked before a state is reduced or expanded.
#[must_use]
pub fn historical_manifests(
    complete: &CompleteGovernance,
    operations: &[GovernanceEnvelope],
) -> Vec<DeviceManifest> {
    let reduction = complete.reduction();
    let account_id = reduction.account_id;
    let current = reduction
        .manifest
        .as_ref()
        .ok()
        .map(|manifest| manifest.manifest_id);
    let accepted: BTreeSet<GovernanceOpId> = reduction
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let by_id: BTreeMap<GovernanceOpId, &GovernanceEnvelope> = operations
        .iter()
        .filter(|operation| {
            let governance_op_id = operation.unsigned.governance_op_id;
            accepted.contains(&governance_op_id)
                && complete.trusted_digest(governance_op_id).is_some()
        })
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect();
    // The accepted operations by index, each with its parents' indices.
    let nodes: Vec<&GovernanceEnvelope> = by_id.values().copied().collect();
    let index: BTreeMap<GovernanceOpId, usize> = by_id
        .keys()
        .enumerate()
        .map(|(position, governance_op_id)| (*governance_op_id, position))
        .collect();
    let parents: Vec<Vec<usize>> = nodes
        .iter()
        .map(|operation| {
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .filter_map(|parent| index.get(parent).copied())
                .collect()
        })
        .collect();

    let whole = StateBits::full(nodes.len());
    let mut seen: BTreeSet<StateBits> = BTreeSet::from([whole.clone()]);
    let mut states: VecDeque<StateBits> = VecDeque::from([whole]);
    let mut known: BTreeSet<ManifestId> = current.into_iter().collect();
    let mut manifests = Vec::new();
    let mut work = 0_usize;
    while let Some(state) = states.pop_front() {
        if manifests.len() >= MAX_DERIVED_MANIFESTS {
            break;
        }
        let members: Vec<usize> = state.members().collect();
        if work.saturating_add(members.len()) > MAX_MANIFEST_GOVERNANCE_OPERATIONS {
            break;
        }
        work += members.len();
        // Every earlier state: this one without one of its heads.
        if seen.len() < MAX_DERIVED_STATES {
            let mut has_child = StateBits::empty(nodes.len());
            for member in &members {
                for parent in parents.get(*member).into_iter().flatten() {
                    has_child.insert(*parent);
                }
            }
            for head in members
                .iter()
                .filter(|member| !has_child.contains(**member))
            {
                if seen.len() >= MAX_DERIVED_STATES {
                    break;
                }
                let mut earlier = state.clone();
                earlier.remove(*head);
                if !earlier.is_empty() && seen.insert(earlier.clone()) {
                    states.push_back(earlier);
                }
            }
        }
        let closure: Vec<&GovernanceEnvelope> = members
            .iter()
            .filter_map(|member| nodes.get(*member).copied())
            .collect();
        let Ok(prefix) = reduce_trusted_governance(account_id, &closure) else {
            continue;
        };
        if !prefix.rejected.is_empty() || !prefix.buffered.is_empty() {
            continue;
        }
        let Ok(manifest) = prefix.manifest else {
            continue;
        };
        if known.insert(manifest.manifest_id) {
            manifests.push(manifest);
        }
    }
    manifests
}

/// One state [`historical_manifests`] visits: a set of accepted operations,
/// by index, one bit each.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct StateBits(Vec<u64>);

impl StateBits {
    fn empty(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)])
    }

    fn full(len: usize) -> Self {
        let mut bits = Self::empty(len);
        for position in 0..len {
            bits.insert(position);
        }
        bits
    }

    fn insert(&mut self, position: usize) {
        if let Some(word) = self.0.get_mut(position / 64) {
            *word |= 1 << (position % 64);
        }
    }

    fn remove(&mut self, position: usize) {
        if let Some(word) = self.0.get_mut(position / 64) {
            *word &= !(1 << (position % 64));
        }
    }

    fn contains(&self, position: usize) -> bool {
        self.0
            .get(position / 64)
            .is_some_and(|word| word & (1 << (position % 64)) != 0)
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    fn members(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(word_index, word)| {
            (0..64)
                .filter(move |bit| word & (1 << bit) != 0)
                .map(move |bit| word_index * 64 + bit)
        })
    }
}
