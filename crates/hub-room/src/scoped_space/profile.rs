//! Lane profiles (ADR 0055 plan slice S46b): how every position of one
//! writer lane chain stands, as segments between statement cutoffs, and
//! which of the chain's stored operations a fork leaves without effect.
//!
//! A position's standing depends on its sequence only through `author_seq <=
//! cutoff` in the statements of the losses that reach its lane, and through
//! the anchor in force there (see the `judge` module), so it is constant from
//! one statement cutoff or anchor change to the next.
//! [`lane_profile`] judges the chain once at its first position and once
//! above each such cutoff, in both readings: what the `Reach` reading admits
//! is what a content row stores, and a position the `Kept` reading leaves
//! waiting there is held until its statement arrives. Equal adjacent
//! segments merge.
//!
//! A statement keeps a lane operation at or below its cutoff only on its
//! tip's predecessor path. On a chain with one operation at every position
//! that is every stored operation there once the tip is stored, and
//! [`LaneOverlay::TipMissing`] holds the positions up to the cutoff until
//! it is. A second stored operation at one position forks the chain there:
//! from that position on, an operation no stored tip's path keeps has no
//! effect ([`LaneForks`]).

use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::RoomOperationId;

use super::{
    ScopedAuthorization, ScopedRejectReason,
    judge::{
        ChainAnchors, ContentNeed, GovernanceView, LaneChainId, StatementReading, lane_device_cut,
        lane_standing_at, need_verdicts,
    },
};

/// Why a position whose `Reach` standing admits it is not shown yet (ADR
/// 0055 plan slice S46b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LaneOverlay {
    /// A loss that may take what the position needs has no statement in its
    /// channel yet.
    StatementMissing,
    /// A loss of the position's device has no statement in its channel yet.
    DeviceStatementMissing,
    /// A statement names a tip this device does not store, so which
    /// positions at or below its cutoff lie on the tip's path is not known.
    TipMissing,
}

/// How a position stands with every missing statement read as keeping (ADR
/// 0055 plan slice S46b): governance never rejects stored content, so what
/// the fold would reject has no effect, and the only wait left is one for a
/// source of access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneVerdict {
    Admit,
    NoEffect(ScopedRejectReason),
    /// No source of access to the channel yet: an operation there stays
    /// pending and is never stored.
    NoSource,
}

impl LaneVerdict {
    /// A `Reach` judgment as a verdict.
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
/// `Reach` verdict and what holds a position that verdict admits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneSegment {
    pub from_seq: u64,
    pub reach: [LaneVerdict; ContentNeed::COUNT],
    pub held: [Option<LaneOverlay>; ContentNeed::COUNT],
}

impl LaneSegment {
    /// Whether an operation here that needs `need` is shown: admitted in
    /// the `Reach` reading and not held.
    #[must_use]
    pub fn shown(&self, need: ContentNeed) -> bool {
        self.reach[need.index()] == LaneVerdict::Admit && self.held[need.index()].is_none()
    }
}

/// One tip a statement names for the chain (ADR 0055 plan slice S46b): the
/// loss the statement is of, its lane cutoff, the operation it names there,
/// and whether this device stores that operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatementTip {
    pub loss_id: RoomOperationId,
    pub cutoff: u64,
    pub tip: RoomOperationId,
    pub stored: bool,
}

/// How every position of one lane chain stands (see [`lane_profile`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneProfile {
    /// Ascending by `from_seq`, the first from position 1, no two adjacent
    /// alike.
    pub segments: Vec<LaneSegment>,
    /// Every tip the statements of the losses reaching the lane name for
    /// the chain.
    pub tips: Vec<StatementTip>,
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

/// The profile of `chain` against `view` (ADR 0055 plan slice S46b), whose
/// statements' tips `stored` tells this device stores or not, under its
/// `anchors` (P-SPACE-AUTHZ): judged at position 1, above every lane cutoff a
/// statement of a loss reaching the lane states for the chain, a statement
/// leaving the chain out cutting it from position 1, and from every position
/// where what its anchors hold changes. In each segment a need's verdict is the `Reach`
/// reading's ([`lane_standing_at`]); a position it admits is held where the
/// `Kept` reading waits -- on a loss of the device when only the device cut
/// waits, on another loss otherwise -- and else where a statement's tip at
/// or above it is not stored.
pub fn lane_profile<G: GovernanceView>(
    view: &G,
    chain: LaneChainId,
    anchors: &ChainAnchors,
    stored: impl Fn(RoomOperationId) -> bool,
) -> LaneProfile {
    let (membership, device_id, device_generation) = chain.cutoff_chain();
    let mut breakpoints = BTreeSet::from([1]);
    breakpoints.extend(anchors.breakpoints());
    let mut tips = Vec::new();
    for loss_id in lane_losses(view, &chain) {
        let Some(statement) = view.statement(loss_id, chain.channel_id, chain.account_id) else {
            continue;
        };
        for (cutoff, tip) in statement.tips(membership, device_id, device_generation) {
            breakpoints.insert(cutoff.saturating_add(1));
            tips.push(StatementTip {
                loss_id,
                cutoff,
                tip,
                stored: stored(tip),
            });
        }
    }
    let mut segments: Vec<LaneSegment> = Vec::new();
    for from_seq in breakpoints {
        let segment = segment_at(view, chain, anchors, from_seq, &tips);
        let continues = segments
            .last()
            .is_some_and(|last| last.reach == segment.reach && last.held == segment.held);
        if !continues {
            segments.push(segment);
        }
    }
    LaneProfile { segments, tips }
}

/// Every loss that can reach `chain`'s positions: the denials of its
/// incarnation, the losses of that incarnation's role and Admin grants and
/// of its sources of access to the channel, and the losses of its device --
/// what its [`ChainAnchors`] are read for.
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
    let device = (chain.device_id, chain.device_generation);
    for (loss_id, device_id, generation) in view.account_device_losses(chain.account_id) {
        if (device_id, generation) == device {
            losses.insert(loss_id);
        }
    }
    losses
}

/// The segment of `chain` from `from_seq` (see [`lane_profile`]).
fn segment_at<G: GovernanceView>(
    view: &G,
    chain: LaneChainId,
    anchors: &ChainAnchors,
    from_seq: u64,
    tips: &[StatementTip],
) -> LaneSegment {
    let position = chain.at(from_seq);
    let reach_standing = lane_standing_at(view, anchors, &position, StatementReading::Reach);
    let reach = ContentNeed::ALL.map(|need| LaneVerdict::of(reach_standing.verdict(need)));
    let kept = need_verdicts(view, anchors, &position, StatementReading::Kept);
    let kept_cut = lane_device_cut(view, anchors, &position, StatementReading::Kept);
    let tip_missing = tips.iter().any(|tip| !tip.stored && from_seq <= tip.cutoff);
    let mut held = [None; ContentNeed::COUNT];
    for need in ContentNeed::ALL {
        let index = need.index();
        if reach[index] != LaneVerdict::Admit {
            continue;
        }
        held[index] = match (&kept[index], &kept_cut) {
            (ScopedAuthorization::Pending { .. }, _) => Some(LaneOverlay::StatementMissing),
            (ScopedAuthorization::Admit, Some(ScopedAuthorization::Pending { .. })) => {
                Some(LaneOverlay::DeviceStatementMissing)
            }
            _ if tip_missing => Some(LaneOverlay::TipMissing),
            _ => None,
        };
    }
    LaneSegment {
        from_seq,
        reach,
        held,
    }
}

/// The stored operations of one writer lane chain (ADR 0055 plan slice
/// S46b): each one's position and predecessor, which is all a fork verdict
/// reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaneChainOperations {
    positions: BTreeMap<RoomOperationId, (u64, Option<RoomOperationId>)>,
    by_seq: BTreeMap<u64, BTreeSet<RoomOperationId>>,
}

impl LaneChainOperations {
    /// Stores one operation of the chain at `author_seq`, after
    /// `previous_operation_id`.
    pub fn insert(
        &mut self,
        operation_id: RoomOperationId,
        author_seq: u64,
        previous_operation_id: Option<RoomOperationId>,
    ) {
        self.positions
            .insert(operation_id, (author_seq, previous_operation_id));
        self.by_seq
            .entry(author_seq)
            .or_default()
            .insert(operation_id);
    }

    /// Whether the chain stores `operation_id`.
    #[must_use]
    pub fn contains(&self, operation_id: RoomOperationId) -> bool {
        self.positions.contains_key(&operation_id)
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

    /// The fork verdicts `tips`, the chain's statement tips, give its stored
    /// operations: from the fork floor on, only those on a stored tip's
    /// predecessor path keep their effect.
    #[must_use]
    pub fn forks(&self, tips: &[StatementTip]) -> LaneForks {
        let Some(floor) = self.fork_floor() else {
            return LaneForks {
                floor: None,
                kept: BTreeSet::new(),
            };
        };
        let mut kept = BTreeSet::new();
        for tip in tips {
            let mut next = Some(tip.tip);
            while let Some(operation_id) = next {
                let Some((author_seq, previous)) = self.positions.get(&operation_id) else {
                    break;
                };
                // A path already walked from here on is kept already.
                if *author_seq < floor || !kept.insert(operation_id) {
                    break;
                }
                next = *previous;
            }
        }
        LaneForks {
            floor: Some(floor),
            kept,
        }
    }
}

/// Which stored operations of a forked lane chain keep their effect (ADR
/// 0055 plan slice S46b): below the fork floor every one; from it on, those
/// on a stored statement tip's predecessor path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneForks {
    floor: Option<u64>,
    kept: BTreeSet<RoomOperationId>,
}

impl LaneForks {
    /// Local retained-evidence quota quarantine. It grants no kept path from
    /// an incomplete bounded sample and leaves the signed evidence intact.
    #[must_use]
    pub fn quarantined(floor: u64) -> Self {
        Self {
            floor: Some(floor),
            kept: BTreeSet::new(),
        }
    }
    /// The chain's fork floor, `None` for a chain that never forked.
    #[must_use]
    pub fn floor(&self) -> Option<u64> {
        self.floor
    }

    /// `Equivocation` for the stored operation `operation_id` at
    /// `author_seq` when the fork leaves it without effect, `None` when it
    /// keeps whatever effect its profile gives it.
    #[must_use]
    pub fn verdict(
        &self,
        operation_id: RoomOperationId,
        author_seq: u64,
    ) -> Option<ScopedRejectReason> {
        let floor = self.floor?;
        (author_seq >= floor && !self.kept.contains(&operation_id))
            .then_some(ScopedRejectReason::Equivocation)
    }
}
