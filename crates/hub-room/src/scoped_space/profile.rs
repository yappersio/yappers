//! Lane profiles (ADR 0055 plan slice S46b): how every position of one
//! writer lane chain stands, as segments between the positions where what
//! judges it changes, and where a fork leaves the chain without effect.
//!
//! A position's standing depends on its sequence only through the anchor in
//! force there and its chain's latest signed time against the lane's losses
//! and grants (ADR 0066, see the `judge` module), so it is constant from one
//! such change to the next. [`lane_profile`] judges the chain once at its
//! first position and once at each change; equal adjacent segments merge.
//!
//! A second stored operation at one position forks the chain there: from
//! that position to the highest position holding two, nothing of the chain
//! has effect ([`LaneForks`]). No loss names a branch, so no branch is kept.
//! Above the highest fork, where one operation stands at each position, the
//! chain keeps its effect (never-brick SP-6: a device whose store was rolled
//! back re-signs a few positions once, then goes on linearly, and is healed).

use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::RoomOperationId;

use super::{
    ScopedAuthorization, ScopedRejectReason,
    judge::{ChainAnchors, ContentNeed, GovernanceView, LaneChainId, lane_standing_at},
};

/// How a position stands (ADR 0055 plan slice S46b): governance never
/// rejects stored content, so what the fold would reject has no effect, and
/// the only wait left is one for a source of access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneVerdict {
    Admit,
    NoEffect(ScopedRejectReason),
    /// No source of access to the channel yet: an operation there stays
    /// pending and is never stored.
    NoSource,
}

impl LaneVerdict {
    /// A judgment as a verdict.
    fn of(authorization: &ScopedAuthorization) -> Self {
        match authorization {
            ScopedAuthorization::Admit => Self::Admit,
            ScopedAuthorization::NoEffect(reason) | ScopedAuthorization::Reject(reason) => {
                Self::NoEffect(*reason)
            }
            ScopedAuthorization::Pending { .. } => Self::NoSource,
        }
    }
}

/// The positions of a lane chain from `from_seq` up to the next segment's,
/// which all stand alike: for each [`ContentNeed`], by its index, the
/// verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneSegment {
    pub from_seq: u64,
    pub reach: [LaneVerdict; ContentNeed::COUNT],
}

impl LaneSegment {
    /// Whether an operation here that needs `need` is shown.
    #[must_use]
    pub fn shown(&self, need: ContentNeed) -> bool {
        self.reach[need.index()] == LaneVerdict::Admit
    }
}

/// How every position of one lane chain stands (see [`lane_profile`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneProfile {
    /// Ascending by `from_seq`, the first from position 1, no two adjacent
    /// alike.
    pub segments: Vec<LaneSegment>,
}

impl LaneProfile {
    /// The segment holding position `author_seq`.
    #[must_use]
    pub fn at(&self, author_seq: u64) -> &LaneSegment {
        let after = self
            .segments
            .partition_point(|segment| segment.from_seq <= author_seq);
        &self.segments[after.saturating_sub(1)]
    }
}

/// The profile of `chain` against `view` (ADR 0055 plan slice S46b) under
/// its `anchors`: judged at position 1 and from every position where what
/// the anchors hold, or the chain's latest signed time against a loss or a
/// grant (ADR 0066), changes.
pub fn lane_profile<G: GovernanceView>(
    view: &G,
    chain: LaneChainId,
    anchors: &ChainAnchors,
) -> LaneProfile {
    let mut breakpoints = BTreeSet::from([1]);
    breakpoints.extend(anchors.breakpoints());
    let mut segments: Vec<LaneSegment> = Vec::new();
    for from_seq in breakpoints {
        let standing = lane_standing_at(view, anchors, &chain.at(from_seq));
        let segment = LaneSegment {
            from_seq,
            reach: ContentNeed::ALL.map(|need| LaneVerdict::of(standing.verdict(need))),
        };
        if segments
            .last()
            .is_none_or(|last| last.reach != segment.reach)
        {
            segments.push(segment);
        }
    }
    LaneProfile { segments }
}

/// Every loss that can reach `chain`'s positions: the denials of its
/// incarnation, the losses of that incarnation's role and Admin grants and
/// of its sources of access to the channel, and the Everyone and override
/// losses -- what its [`ChainAnchors`] are read for.
pub fn lane_losses<G: GovernanceView>(view: &G, chain: &LaneChainId) -> BTreeSet<RoomOperationId> {
    let denials = view.incarnation_denials(chain.account_id, chain.membership);
    let mut losses: BTreeSet<RoomOperationId> = denials.collect();
    losses.extend(
        view.everyone_permissions()
            .losses
            .iter()
            .map(|loss| loss.revocation_id),
    );
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let mut targets = BTreeSet::from([Target::Everyone]);
    for grant in view.incarnation_grants(chain.account_id, chain.membership) {
        losses.extend(grant.losses.iter().map(|loss| loss.revocation_id));
        if let Some(role_id) = grant.role_id {
            targets.insert(Target::Role { role_id });
        }
    }
    for target in targets {
        if let Some(layer) = view.channel_permission_override(chain.channel_id, target) {
            losses.extend(layer.losses.iter().map(|loss| loss.revocation_id));
        }
    }
    for source in view.access_sources(chain.channel_id, chain.account_id, chain.membership) {
        losses.extend(source.losses);
    }
    losses
}

/// Every write that gave back bits a loss reaching `chain` had taken (ADR
/// 0066): each is a new grant of those bits, compared by its signed time.
pub fn lane_restores<G: GovernanceView>(
    view: &G,
    chain: &LaneChainId,
) -> BTreeSet<RoomOperationId> {
    let mut restores: BTreeSet<RoomOperationId> = view
        .everyone_permissions()
        .losses
        .iter()
        .filter_map(|loss| loss.restored_by)
        .collect();
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let mut targets = BTreeSet::from([Target::Everyone]);
    for grant in view.incarnation_grants(chain.account_id, chain.membership) {
        restores.extend(grant.losses.iter().filter_map(|loss| loss.restored_by));
        if let Some(role_id) = grant.role_id {
            targets.insert(Target::Role { role_id });
        }
    }
    for target in targets {
        if let Some(layer) = view.channel_permission_override(chain.channel_id, target) {
            restores.extend(layer.losses.iter().filter_map(|loss| loss.restored_by));
        }
    }
    restores
}

/// The stored operations of one writer lane chain by position (ADR 0055
/// plan slice S46b), which is all a fork verdict reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaneChainOperations {
    by_seq: BTreeMap<u64, BTreeSet<RoomOperationId>>,
}

impl LaneChainOperations {
    /// Stores one operation of the chain at `author_seq`.
    pub fn insert(&mut self, operation_id: RoomOperationId, author_seq: u64) {
        self.by_seq
            .entry(author_seq)
            .or_default()
            .insert(operation_id);
    }

    /// Whether the chain stores `operation_id`.
    #[must_use]
    pub fn contains(&self, operation_id: RoomOperationId) -> bool {
        self.by_seq
            .values()
            .any(|operations| operations.contains(&operation_id))
    }

    /// The lowest position holding two stored operations, where the chain
    /// forked; `None` while it has not.
    #[must_use]
    pub fn fork_floor(&self) -> Option<u64> {
        self.by_seq
            .iter()
            .find(|(_, operations)| operations.len() > 1)
            .map(|(author_seq, _)| *author_seq)
    }

    /// The highest position holding two stored operations; `None` while the
    /// chain has not forked.
    #[must_use]
    pub fn fork_top(&self) -> Option<u64> {
        self.by_seq
            .iter()
            .rev()
            .find(|(_, operations)| operations.len() > 1)
            .map(|(author_seq, _)| *author_seq)
    }

    /// The fork verdicts the chain's stored operations take.
    #[must_use]
    pub fn forks(&self) -> LaneForks {
        LaneForks {
            floor: self.fork_floor(),
            top: self.fork_top().unwrap_or(u64::MAX),
        }
    }
}

/// Where a forked lane chain loses its effect (ADR 0055 plan slice S46b;
/// never-brick SP-6): below the fork floor and above the fork top every
/// operation keeps it, from the floor to the top none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneForks {
    floor: Option<u64>,
    top: u64,
}

impl LaneForks {
    /// Local retained-evidence quota quarantine: the chain from `floor` on
    /// has no effect, as a fork there leaves it.
    #[must_use]
    pub fn quarantined(floor: u64) -> Self {
        Self {
            floor: Some(floor),
            top: u64::MAX,
        }
    }

    /// The forks of a chain whose forked range runs from `floor` to `top`.
    #[must_use]
    pub fn between(floor: u64, top: u64) -> Self {
        Self {
            floor: Some(floor),
            top,
        }
    }

    /// The chain's fork floor, `None` for a chain that never forked.
    #[must_use]
    pub fn floor(&self) -> Option<u64> {
        self.floor
    }

    /// `Equivocation` for a stored operation at `author_seq` when the fork
    /// leaves it without effect, `None` when it keeps whatever effect its
    /// profile gives it.
    #[must_use]
    pub fn verdict(&self, author_seq: u64) -> Option<ScopedRejectReason> {
        let floor = self.floor?;
        (floor..=self.top)
            .contains(&author_seq)
            .then_some(ScopedRejectReason::Equivocation)
    }
}
