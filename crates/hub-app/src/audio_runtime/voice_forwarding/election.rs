//! Who forwards in a large call, with no coordinator (P-VOICE-FORWARDERS
//! sections 3.1, 3.3, 3.4 and 3.10).
//!
//! ## Mode
//!
//! A call is a mesh up to [`VOICE_MESH_MAX`] participants. With more, and
//! two forwarders claiming, it runs on forwarders; it goes back to a mesh
//! once it has held at most [`VOICE_MESH_RETURN`] for
//! [`VOICE_MESH_RETURN_HOLD_MS`], or once nobody forwards any more. A
//! participant whose build takes no forwarded audio keeps the call a mesh.
//!
//! ## Claims
//!
//! A forwarder is whoever claims forwarding in its own voice state, so the
//! claims themselves are the shared state. Eligible participants rank by
//! (claimant first, capacity step descending, earlier join, lower account
//! and device). The call needs the fewest forwarders, at least two and at
//! most [`FORWARD_MAX`], whose slots minus the largest of them hold every
//! listener: one forwarder of headroom for failover. While the claimants
//! fall short, the non-claimant at rank `r` among those needed claims
//! [`CLAIM_STAGGER_MS`] times `r` after the need began. While they exceed the
//! need by more than one for [`RETIRE_AFTER_MS`], the lowest-ranked claimant
//! retires. Two devices that briefly see different states both act; the
//! next states settle it.

use std::cmp::Reverse;

use super::{
    CallMember, FORWARD_MAX, VOICE_CALL_MAX_PARTICIPANTS, VOICE_MESH_MAX, VOICE_MESH_RETURN,
    VOICE_MESH_RETURN_HOLD_MS,
};
use crate::audio_runtime::voice_engine::VoiceSpeaker;

/// How far apart the eligible participants' claims fall, by rank.
pub(crate) const CLAIM_STAGGER_MS: u64 = 2_000;
/// How long the claimants exceed the need before the lowest retires.
pub(crate) const RETIRE_AFTER_MS: u64 = 30_000;

/// How a call carries its media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallMode {
    /// Every pair of participants is linked.
    Mesh,
    /// Speakers send to forwarders and listeners take their audio from one.
    Forwarders,
}

/// The call's mode as this device follows it (see the module doc).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ModeTracker {
    mode: CallMode,
    /// Since when the call has held at most [`VOICE_MESH_RETURN`].
    small_since_ms: Option<u64>,
}

impl ModeTracker {
    pub(crate) const fn new() -> Self {
        Self {
            mode: CallMode::Mesh,
            small_since_ms: None,
        }
    }

    pub(crate) const fn mode(&self) -> CallMode {
        self.mode
    }

    /// The mode for the call's `members` at `now_ms`.
    pub(crate) fn update(&mut self, members: &[CallMember], now_ms: u64) -> CallMode {
        let claimants = members.iter().filter(|member| member.forwarding).count();
        let all_take_forwarded = members.iter().all(CallMember::takes_forwarded_audio);
        self.mode = match self.mode {
            _ if !all_take_forwarded => CallMode::Mesh,
            CallMode::Mesh if members.len() > VOICE_MESH_MAX && claimants >= 2 => {
                CallMode::Forwarders
            }
            CallMode::Mesh => CallMode::Mesh,
            CallMode::Forwarders if claimants == 0 => CallMode::Mesh,
            CallMode::Forwarders if members.len() <= VOICE_MESH_RETURN => {
                let since = *self.small_since_ms.get_or_insert(now_ms);
                if now_ms.saturating_sub(since) >= VOICE_MESH_RETURN_HOLD_MS {
                    CallMode::Mesh
                } else {
                    CallMode::Forwarders
                }
            }
            CallMode::Forwarders => CallMode::Forwarders,
        };
        if self.mode == CallMode::Mesh || members.len() > VOICE_MESH_RETURN {
            self.small_since_ms = None;
        }
        self.mode
    }
}

/// The eligible members in claim order (see the module doc).
pub(crate) fn ranked(members: &[CallMember]) -> Vec<CallMember> {
    let mut ranked: Vec<CallMember> = members
        .iter()
        .copied()
        .filter(CallMember::is_eligible)
        .collect();
    ranked.sort_by_key(|member| {
        (
            Reverse(member.forwarding),
            Reverse(member.capacity),
            member.joined_at_ms,
            member.speaker,
        )
    });
    ranked
}

/// The fewest of `ranked`, at least two and at most [`FORWARD_MAX`], whose
/// slots minus the largest of them hold every other of `participants`; `None`
/// when no such set exists.
pub(crate) fn forwarders_needed(ranked: &[CallMember], participants: usize) -> Option<usize> {
    (2..=FORWARD_MAX.min(ranked.len())).find(|count| {
        let top = &ranked[..*count];
        let slots: usize = top.iter().map(|member| usize::from(member.capacity)).sum();
        let largest = top
            .iter()
            .map(|member| usize::from(member.capacity))
            .max()
            .unwrap_or(0);
        slots - largest >= participants.saturating_sub(*count)
    })
}

/// What this device does about forwarding now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClaimStep {
    /// Nothing changes.
    Hold,
    /// Claim forwarding in the next voice state.
    Claim,
    /// Look again at this time: the claim falls due then if the need stands.
    ClaimAt(u64),
    /// Clear the claim; forward on for a moment while the listeners move.
    Retire,
}

/// This device's part in the election (see the module doc).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ForwarderElection {
    /// Since when the claimants fall short of the need.
    need_since_ms: Option<u64>,
    /// Since when the claimants exceed the need by more than one.
    surplus_since_ms: Option<u64>,
}

impl ForwarderElection {
    /// The step for `me` among the call's `members` in `mode` at `now_ms`.
    pub(crate) fn step(
        &mut self,
        me: VoiceSpeaker,
        members: &[CallMember],
        mode: CallMode,
        now_ms: u64,
    ) -> ClaimStep {
        let Some(own) = members.iter().find(|member| member.speaker == me) else {
            *self = Self::default();
            return ClaimStep::Hold;
        };
        let wanted = members.iter().all(CallMember::takes_forwarded_audio)
            && (members.len() > VOICE_MESH_MAX || mode == CallMode::Forwarders);
        if own.forwarding {
            self.need_since_ms = None;
            self.step_claimant(own, members, wanted, now_ms)
        } else {
            self.surplus_since_ms = None;
            self.step_candidate(own, members, wanted, now_ms)
        }
    }

    fn step_claimant(
        &mut self,
        own: &CallMember,
        members: &[CallMember],
        wanted: bool,
        now_ms: u64,
    ) -> ClaimStep {
        if !wanted || !own.is_eligible() {
            self.surplus_since_ms = None;
            return ClaimStep::Retire;
        }
        let ranked = ranked(members);
        let claimants: Vec<&CallMember> =
            ranked.iter().filter(|member| member.forwarding).collect();
        let surplus = forwarders_needed(&ranked, members.len())
            .is_some_and(|needed| claimants.len() > needed + 1);
        let lowest = claimants
            .last()
            .is_some_and(|last| last.speaker == own.speaker);
        if !surplus || !lowest {
            self.surplus_since_ms = None;
            return ClaimStep::Hold;
        }
        let since = *self.surplus_since_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) >= RETIRE_AFTER_MS {
            self.surplus_since_ms = None;
            ClaimStep::Retire
        } else {
            ClaimStep::Hold
        }
    }

    fn step_candidate(
        &mut self,
        own: &CallMember,
        members: &[CallMember],
        wanted: bool,
        now_ms: u64,
    ) -> ClaimStep {
        if !wanted || !own.is_eligible() {
            self.need_since_ms = None;
            return ClaimStep::Hold;
        }
        let ranked = ranked(members);
        let claimants = ranked.iter().filter(|member| member.forwarding).count();
        // Short of capacity, every eligible device up to the cap helps.
        let target = forwarders_needed(&ranked, members.len()).unwrap_or(FORWARD_MAX);
        let rank = ranked
            .iter()
            .filter(|member| !member.forwarding)
            .position(|member| member.speaker == own.speaker);
        let Some(rank) = rank.filter(|rank| claimants + rank < target) else {
            self.need_since_ms = None;
            return ClaimStep::Hold;
        };
        let since = *self.need_since_ms.get_or_insert(now_ms);
        let due = since.saturating_add(CLAIM_STAGGER_MS.saturating_mul(rank as u64));
        if now_ms >= due {
            self.need_since_ms = None;
            ClaimStep::Claim
        } else {
            ClaimStep::ClaimAt(due)
        }
    }
}

/// Why a device may not join a call, or that it may.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JoinVerdict {
    Join,
    /// The call holds [`VOICE_CALL_MAX_PARTICIPANTS`] already.
    CallFull,
    /// Its members' connections cannot carry one more listener.
    CapacityFull,
    /// A member's build takes no forwarded audio, so the call stays a mesh,
    /// and a mesh takes at most [`VOICE_MESH_MAX`].
    NeedsUpdate,
}

/// Whether `joiner` may join the call of `members` (P-VOICE-FORWARDERS
/// section 3.10). The joiner's own capacity counts when it is eligible.
pub(crate) fn join_verdict(members: &[CallMember], joiner: &CallMember) -> JoinVerdict {
    if members.len() >= VOICE_CALL_MAX_PARTICIPANTS {
        return JoinVerdict::CallFull;
    }
    let after = members.len() + 1;
    if after <= VOICE_MESH_MAX {
        return JoinVerdict::Join;
    }
    let everyone: Vec<CallMember> = members
        .iter()
        .copied()
        .chain(std::iter::once(*joiner))
        .collect();
    if !everyone.iter().all(CallMember::takes_forwarded_audio) {
        return JoinVerdict::NeedsUpdate;
    }
    let ranked = ranked(&everyone);
    let carried = (1..=FORWARD_MAX.min(ranked.len())).any(|count| {
        let slots: usize = ranked[..count]
            .iter()
            .map(|member| usize::from(member.capacity))
            .sum();
        slots >= after - count
    });
    if carried {
        JoinVerdict::Join
    } else {
        JoinVerdict::CapacityFull
    }
}

/// Whether `me` is past the call's cap: two joiners that both saw room can
/// make it one too many, and the later join leaves (P-VOICE-FORWARDERS
/// section 3.10).
pub(crate) fn over_the_cap(me: VoiceSpeaker, members: &[CallMember]) -> bool {
    let mut order: Vec<(u64, VoiceSpeaker)> = members
        .iter()
        .map(|member| (member.joined_at_ms, member.speaker))
        .collect();
    order.sort_unstable();
    order
        .iter()
        .position(|(_, speaker)| *speaker == me)
        .is_some_and(|place| place >= VOICE_CALL_MAX_PARTICIPANTS)
}

/// One forwarder a listener may take its audio from, as its link shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HomeCandidate {
    pub(crate) forwarder: VoiceSpeaker,
    /// The link's round-trip time, unknown until measured.
    pub(crate) rtt_ms: Option<u32>,
    /// The link runs through a relay.
    pub(crate) relayed: bool,
}

/// The order a listener tries forwarders in (P-VOICE-FORWARDERS section
/// 3.4): a direct path first, then the lowest round-trip time, an unmeasured
/// one last; the first that accepts is home, the next standby.
pub(crate) fn home_order(candidates: &[HomeCandidate]) -> Vec<VoiceSpeaker> {
    let mut order = candidates.to_vec();
    order.sort_by_key(|candidate| {
        (
            candidate.relayed,
            candidate.rtt_ms.unwrap_or(u32::MAX),
            candidate.forwarder,
        )
    });
    order
        .into_iter()
        .map(|candidate| candidate.forwarder)
        .collect()
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, DeviceId},
        voice_state::VoiceFeatures,
    };

    use super::*;

    fn speaker(index: u8) -> VoiceSpeaker {
        VoiceSpeaker {
            account_id: AccountId::from_bytes([index; 32]),
            device_id: DeviceId::from_bytes([index; 32]),
        }
    }

    fn member(index: u8, capacity: u8) -> CallMember {
        CallMember {
            speaker: speaker(index),
            features: VoiceFeatures::FORWARDED_RECEIVE,
            capacity,
            forwarding: false,
            joined_at_ms: 1_000 + u64::from(index),
        }
    }

    fn claiming(member: CallMember) -> CallMember {
        CallMember {
            forwarding: true,
            ..member
        }
    }

    /// `count` members, the first `strong` with capacity 12, the rest none.
    fn call(count: u8, strong: u8) -> Vec<CallMember> {
        (1..=count)
            .map(|index| member(index, if index <= strong { 12 } else { 0 }))
            .collect()
    }

    #[test]
    fn the_same_states_in_any_order_give_the_same_forwarder_set() {
        let mut members: Vec<CallMember> = (1..=75_u8)
            .map(|index| member(index, [0, 4, 6, 8, 10, 12][usize::from(index % 6)]))
            .collect();
        let first = ranked(&members);
        let needed = forwarders_needed(&first, members.len()).unwrap();
        members.reverse();
        let second = ranked(&members);
        assert_eq!(first, second);
        assert_eq!(forwarders_needed(&second, members.len()), Some(needed));
        members.rotate_left(31);
        assert_eq!(ranked(&members), first);
        // A claimant ranks first whatever its capacity.
        let mut claimed = members.clone();
        let weak = claimed
            .iter_mut()
            .find(|member| member.capacity == 4)
            .unwrap();
        weak.forwarding = true;
        let weak = weak.speaker;
        assert_eq!(ranked(&claimed)[0].speaker, weak);
    }

    #[test]
    fn need_keeps_one_forwarder_of_headroom() {
        // 25 with slots of 12: two hold 12 after the largest, short of 23;
        // three hold 24, enough for 22.
        let members = call(25, 25);
        assert_eq!(forwarders_needed(&ranked(&members), 25), Some(3));
        assert_eq!(forwarders_needed(&ranked(&call(50, 50)), 50), Some(5));
        assert_eq!(forwarders_needed(&ranked(&call(75, 75)), 75), Some(7));
        // Never fewer than two.
        assert_eq!(forwarders_needed(&ranked(&call(11, 11)), 11), Some(2));
        // Without enough capacity there is no set.
        assert_eq!(forwarders_needed(&ranked(&call(75, 3)), 75), None);
        assert_eq!(forwarders_needed(&[], 11), None);
    }

    #[test]
    fn claims_are_staggered_by_rank() {
        let members = call(25, 25);
        let mut elections = [ForwarderElection::default(); 3];
        // Ranks 0, 1 and 2 are needed: the first claims at once, the others
        // two and four seconds on.
        let steps: Vec<ClaimStep> = elections
            .iter_mut()
            .zip(1_u8..)
            .map(|(election, index)| {
                election.step(speaker(index), &members, CallMode::Mesh, 10_000)
            })
            .collect();
        assert_eq!(
            steps,
            [
                ClaimStep::Claim,
                ClaimStep::ClaimAt(12_000),
                ClaimStep::ClaimAt(14_000)
            ]
        );
        assert_eq!(
            elections[1].step(speaker(2), &members, CallMode::Mesh, 12_000),
            ClaimStep::Claim
        );
        // A fourth is not needed, and once three claim, nobody else does.
        let mut fourth = ForwarderElection::default();
        assert_eq!(
            fourth.step(speaker(4), &members, CallMode::Mesh, 10_000),
            ClaimStep::Hold
        );
        let mut claimed = members.clone();
        for member in &mut claimed[..3] {
            member.forwarding = true;
        }
        assert_eq!(
            elections[2].step(speaker(3), &claimed, CallMode::Forwarders, 14_000),
            ClaimStep::Hold
        );
        // A small call needs nobody.
        let small = call(10, 10);
        assert_eq!(
            ForwarderElection::default().step(speaker(1), &small, CallMode::Mesh, 0),
            ClaimStep::Hold
        );
    }

    #[test]
    fn surplus_retires_the_lowest_ranked_after_thirty_seconds() {
        // 25 need three; five claim.
        let mut members = call(25, 25);
        for member in &mut members[..5] {
            member.forwarding = true;
        }
        let mut lowest = ForwarderElection::default();
        let mut other = ForwarderElection::default();
        for now_ms in [0, 10_000, 29_999] {
            assert_eq!(
                lowest.step(speaker(5), &members, CallMode::Forwarders, now_ms),
                ClaimStep::Hold
            );
            assert_eq!(
                other.step(speaker(4), &members, CallMode::Forwarders, now_ms),
                ClaimStep::Hold
            );
        }
        assert_eq!(
            lowest.step(speaker(5), &members, CallMode::Forwarders, 30_000),
            ClaimStep::Retire
        );
        // Four claimants for a need of three is the headroom kept.
        members[4].forwarding = false;
        assert_eq!(
            other.step(speaker(4), &members, CallMode::Forwarders, 90_000),
            ClaimStep::Hold
        );
        // A claimant whose capacity fell, or in a call that shrank to a
        // mesh, retires at once.
        let mut weak = members.clone();
        weak[3].capacity = 2;
        assert_eq!(
            other.step(speaker(4), &weak, CallMode::Forwarders, 90_000),
            ClaimStep::Retire
        );
        let small: Vec<CallMember> = members[..8].to_vec();
        assert_eq!(
            other.step(speaker(4), &small, CallMode::Mesh, 90_000),
            ClaimStep::Retire
        );
    }

    #[test]
    fn phones_privacy_mode_and_relaying_off_never_claim() {
        // They report capacity 0: never eligible, never ranked.
        let mut members = call(30, 0);
        members.extend((31..=33).map(|index| member(index, 12)));
        let mut election = ForwarderElection::default();
        assert_eq!(
            election.step(speaker(1), &members, CallMode::Mesh, 0),
            ClaimStep::Hold
        );
        assert!(ranked(&members).iter().all(|member| member.capacity == 12));
        // Short of capacity, every eligible device claims.
        assert_eq!(
            ForwarderElection::default().step(speaker(31), &members, CallMode::Mesh, 0),
            ClaimStep::Claim
        );
        assert_eq!(
            ForwarderElection::default().step(speaker(33), &members, CallMode::Mesh, 0),
            ClaimStep::ClaimAt(4_000)
        );
    }

    #[test]
    fn mode_goes_up_at_eleven_and_down_at_eight_after_sixty_seconds() {
        let mut tracker = ModeTracker::new();
        assert_eq!(tracker.update(&call(10, 10), 0), CallMode::Mesh);
        let mut eleven = call(11, 11);
        assert_eq!(
            tracker.update(&eleven, 0),
            CallMode::Mesh,
            "nobody claims yet"
        );
        eleven[0].forwarding = true;
        eleven[1].forwarding = true;
        assert_eq!(tracker.update(&eleven, 1_000), CallMode::Forwarders);

        // Nine is still forwarders; eight holds for a minute first.
        let nine: Vec<CallMember> = eleven[..9].to_vec();
        assert_eq!(tracker.update(&nine, 2_000), CallMode::Forwarders);
        let eight: Vec<CallMember> = eleven[..8].to_vec();
        assert_eq!(tracker.update(&eight, 3_000), CallMode::Forwarders);
        assert_eq!(tracker.update(&eight, 62_999), CallMode::Forwarders);
        // Growing again resets the wait.
        assert_eq!(tracker.update(&nine, 63_000), CallMode::Forwarders);
        assert_eq!(tracker.update(&eight, 64_000), CallMode::Forwarders);
        assert_eq!(tracker.update(&eight, 124_000), CallMode::Mesh);
        assert_eq!(tracker.mode(), CallMode::Mesh);

        // With nobody forwarding any more, the call is a mesh at once.
        let mut tracker = ModeTracker::new();
        tracker.update(&eleven, 0);
        let unclaimed = call(20, 20);
        assert_eq!(tracker.update(&unclaimed, 1), CallMode::Mesh);
    }

    #[test]
    fn a_member_without_forwarded_receive_keeps_the_call_mesh() {
        let mut members: Vec<CallMember> = call(20, 20).into_iter().map(claiming).collect();
        let mut tracker = ModeTracker::new();
        assert_eq!(tracker.update(&members, 0), CallMode::Forwarders);
        members[7].features = VoiceFeatures::NONE;
        assert_eq!(tracker.update(&members, 1), CallMode::Mesh);
        // Its forwarders retire; nobody claims.
        assert_eq!(
            ForwarderElection::default().step(speaker(1), &members, CallMode::Mesh, 2),
            ClaimStep::Retire
        );
        // And past the mesh cap, a joiner hears why.
        let joiner = member(21, 12);
        assert_eq!(join_verdict(&members, &joiner), JoinVerdict::NeedsUpdate);
        assert_eq!(join_verdict(&members[..8], &joiner), JoinVerdict::Join);
    }

    #[test]
    fn a_join_is_refused_at_the_cap_or_beyond_the_calls_capacity() {
        let joiner = member(200, 0);
        assert_eq!(join_verdict(&call(74, 10), &joiner), JoinVerdict::Join);
        assert_eq!(join_verdict(&call(75, 10), &joiner), JoinVerdict::CallFull);
        // Two forwarders of 12 carry 26 at most; a strong joiner adds its own.
        assert_eq!(join_verdict(&call(25, 2), &joiner), JoinVerdict::Join);
        assert_eq!(
            join_verdict(&call(26, 2), &joiner),
            JoinVerdict::CapacityFull
        );
        assert_eq!(
            join_verdict(&call(26, 2), &member(200, 12)),
            JoinVerdict::Join
        );
    }

    #[test]
    fn the_later_join_past_the_cap_leaves() {
        let members = call(76, 0);
        assert!(!over_the_cap(speaker(75), &members));
        assert!(over_the_cap(speaker(76), &members));
        // An earlier join time wins whatever the order.
        let mut early = members.clone();
        early[75].joined_at_ms = 0;
        assert!(!over_the_cap(speaker(76), &early));
        assert!(over_the_cap(speaker(75), &early));
    }

    #[test]
    fn a_listener_tries_direct_paths_first_then_the_lowest_round_trip() {
        let candidates = [
            HomeCandidate {
                forwarder: speaker(1),
                rtt_ms: Some(20),
                relayed: true,
            },
            HomeCandidate {
                forwarder: speaker(2),
                rtt_ms: None,
                relayed: false,
            },
            HomeCandidate {
                forwarder: speaker(3),
                rtt_ms: Some(60),
                relayed: false,
            },
            HomeCandidate {
                forwarder: speaker(4),
                rtt_ms: Some(30),
                relayed: false,
            },
        ];
        assert_eq!(
            home_order(&candidates),
            [speaker(4), speaker(3), speaker(2), speaker(1)]
        );
    }
}
