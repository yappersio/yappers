//! Pure aggregation of what a G4 node observed: round-trip percentiles,
//! the per-second peer link timeline with its outages, the text tally and
//! the exactly-once count. Every time here is milliseconds since the
//! measurement started on this machine; nothing compares one machine's
//! clock with the other's.

use std::collections::BTreeMap;

use serde::Serialize;

/// Most transitions a timeline keeps; later ones are only counted.
pub const MAX_TIMELINE_TRANSITIONS: usize = 2_000;

/// Nearest-rank percentile of an ascending slice: the smallest value with
/// at least `percent` percent of the values at or below it.
#[must_use]
pub fn percentile(sorted: &[u64], percent: u32) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let percent = u64::from(percent.clamp(1, 100));
    let count = sorted.len() as u64;
    let rank = (percent * count).div_ceil(100).max(1);
    let index = usize::try_from(rank - 1).unwrap_or(usize::MAX);
    sorted.get(index).copied()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RttSummary {
    pub count: usize,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub max_ms: Option<u64>,
}

impl RttSummary {
    #[must_use]
    pub fn from_samples(mut samples: Vec<u64>) -> Self {
        samples.sort_unstable();
        Self {
            count: samples.len(),
            p50_ms: percentile(&samples, 50),
            p95_ms: percentile(&samples, 95),
            max_ms: samples.last().copied(),
        }
    }
}

/// How this node stands with its peer at one sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerState {
    /// No live session with the peer.
    Disconnected,
    Direct,
    Relay,
    /// A live session whose path is not selected yet.
    Unknown,
}

impl PeerState {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Direct => "direct",
            Self::Relay => "relay",
            Self::Unknown => "unknown",
        }
    }

    const fn is_connected(self) -> bool {
        !matches!(self, Self::Disconnected)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Transition {
    pub at_ms: u64,
    pub state: &'static str,
}

/// One stretch without a live session after the first connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Outage {
    pub start_ms: u64,
    /// When the session came back; `None` when it never did.
    pub end_ms: Option<u64>,
}

impl Outage {
    #[must_use]
    pub fn reconnect_ms(&self) -> Option<u64> {
        self.end_ms.map(|end| end.saturating_sub(self.start_ms))
    }

    /// Whether `at_ms` falls inside the outage, an open one running on.
    #[must_use]
    pub fn covers(&self, at_ms: u64) -> bool {
        at_ms >= self.start_ms && self.end_ms.is_none_or(|end| at_ms <= end)
    }
}

/// Seconds spent in each state, as samples counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct StateSeconds {
    pub direct: u64,
    pub relay: u64,
    pub unknown: u64,
    pub disconnected: u64,
}

/// The per-second peer link samples, kept as transitions.
#[derive(Clone, Debug, Default)]
pub struct PathTimeline {
    last: Option<PeerState>,
    connected_once: bool,
    last_path: Option<PeerState>,
    transitions: Vec<Transition>,
    dropped_transitions: u64,
    path_changes: u64,
    seconds: StateSeconds,
    outages: Vec<Outage>,
    first_connected_ms: Option<u64>,
}

impl PathTimeline {
    pub fn observe(&mut self, at_ms: u64, state: PeerState) {
        match state {
            PeerState::Direct => self.seconds.direct += 1,
            PeerState::Relay => self.seconds.relay += 1,
            PeerState::Unknown => self.seconds.unknown += 1,
            PeerState::Disconnected => self.seconds.disconnected += 1,
        }
        if self.last != Some(state) {
            if self.transitions.len() < MAX_TIMELINE_TRANSITIONS {
                self.transitions.push(Transition {
                    at_ms,
                    state: state.name(),
                });
            } else {
                self.dropped_transitions += 1;
            }
        }
        if matches!(state, PeerState::Direct | PeerState::Relay) {
            if self.last_path.is_some_and(|last| last != state) {
                self.path_changes += 1;
            }
            self.last_path = Some(state);
        }
        if state.is_connected() {
            if !self.connected_once {
                self.connected_once = true;
                self.first_connected_ms = Some(at_ms);
            }
            if let Some(outage) = self.outages.last_mut() {
                outage.end_ms = outage.end_ms.or(Some(at_ms));
            }
        } else if self.connected_once && self.last.is_some_and(PeerState::is_connected) {
            self.outages.push(Outage {
                start_ms: at_ms,
                end_ms: None,
            });
        }
        self.last = Some(state);
    }

    #[must_use]
    pub fn seconds(&self) -> StateSeconds {
        self.seconds
    }

    #[must_use]
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    #[must_use]
    pub const fn dropped_transitions(&self) -> u64 {
        self.dropped_transitions
    }

    /// Changes between a direct and a relayed path.
    #[must_use]
    pub const fn path_changes(&self) -> u64 {
        self.path_changes
    }

    #[must_use]
    pub fn outages(&self) -> &[Outage] {
        &self.outages
    }

    #[must_use]
    pub const fn first_connected_ms(&self) -> Option<u64> {
        self.first_connected_ms
    }

    #[must_use]
    pub fn last_state(&self) -> Option<PeerState> {
        self.last
    }
}

/// What the host's pings and the joiner's pongs came to.
#[derive(Clone, Debug, Default)]
pub struct TextTally {
    /// Each ping's send time.
    sent_at_ms: BTreeMap<u32, u64>,
    /// Each ping's first pong's arrival time.
    answered_at_ms: BTreeMap<u32, u64>,
}

/// Pings sent within this margin before an outage started count as sent
/// during it: the link was already failing when they left.
pub const OUTAGE_LEAD_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TextSummary {
    pub pings_sent: u32,
    pub pongs_received: u32,
    pub lost: u32,
    /// Round trips of the pings sent outside every outage.
    pub rtt: RttSummary,
    pub sent_during_outages: u32,
    pub delivered_after_outages: u32,
}

impl TextTally {
    pub fn record_ping(&mut self, number: u32, at_ms: u64) {
        self.sent_at_ms.insert(number, at_ms);
    }

    /// Records a pong's arrival; `true` for the first pong of its ping.
    pub fn record_pong(&mut self, number: u32, at_ms: u64) -> bool {
        if !self.sent_at_ms.contains_key(&number) || self.answered_at_ms.contains_key(&number) {
            return false;
        }
        self.answered_at_ms.insert(number, at_ms);
        true
    }

    #[must_use]
    pub fn last_ping(&self) -> u32 {
        self.sent_at_ms.keys().next_back().copied().unwrap_or(0)
    }

    #[must_use]
    pub fn pongs_received(&self) -> usize {
        self.answered_at_ms.len()
    }

    #[must_use]
    pub fn summary(&self, outages: &[Outage]) -> TextSummary {
        let during_outage = |sent: u64| {
            outages
                .iter()
                .any(|outage| outage.covers(sent.saturating_add(OUTAGE_LEAD_MS)))
        };
        let mut rtts = Vec::new();
        let mut sent_during = 0_u32;
        let mut delivered_after = 0_u32;
        for (number, sent) in &self.sent_at_ms {
            let answered = self.answered_at_ms.get(number);
            if during_outage(*sent) {
                sent_during += 1;
                delivered_after += u32::from(answered.is_some());
            } else if let Some(answered) = answered {
                rtts.push(answered.saturating_sub(*sent));
            }
        }
        let pings_sent = u32::try_from(self.sent_at_ms.len()).unwrap_or(u32::MAX);
        let pongs_received = u32::try_from(self.answered_at_ms.len()).unwrap_or(u32::MAX);
        TextSummary {
            pings_sent,
            pongs_received,
            lost: pings_sent.saturating_sub(pongs_received),
            rtt: RttSummary::from_samples(rtts),
            sent_during_outages: sent_during,
            delivered_after_outages: delivered_after,
        }
    }
}

/// Whether every number from 1 to `expected` shows exactly once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ExactlyOnce {
    pub expected: u32,
    pub missing: u32,
    pub duplicated: u32,
    /// Numbers outside 1 to `expected`.
    pub unexpected: u32,
}

impl ExactlyOnce {
    #[must_use]
    pub fn check(counts: &BTreeMap<u32, u32>, expected: u32) -> Self {
        let mut result = Self {
            expected,
            ..Self::default()
        };
        for number in 1..=expected {
            match counts.get(&number).copied().unwrap_or(0) {
                0 => result.missing += 1,
                1 => {}
                _ => result.duplicated += 1,
            }
        }
        let unexpected = counts
            .keys()
            .filter(|number| **number == 0 || **number > expected)
            .count();
        result.unexpected = u32::try_from(unexpected).unwrap_or(u32::MAX);
        result
    }

    /// For answers to a subset of 1 to `max_number`: each number at most
    /// once, none outside the range, and `expected` distinct numbers.
    #[must_use]
    pub fn check_subset(counts: &BTreeMap<u32, u32>, max_number: u32, expected: u32) -> Self {
        let in_range = |number: &u32| (1..=max_number).contains(number);
        let present = counts.keys().filter(|number| in_range(number)).count();
        let present = u32::try_from(present).unwrap_or(u32::MAX);
        let duplicated = counts.values().filter(|count| **count > 1).count();
        let unexpected = counts.keys().filter(|number| !in_range(number)).count();
        Self {
            expected,
            missing: expected.saturating_sub(present),
            duplicated: u32::try_from(duplicated).unwrap_or(u32::MAX),
            unexpected: u32::try_from(unexpected).unwrap_or(u32::MAX),
        }
    }

    #[must_use]
    pub const fn holds(&self) -> bool {
        self.missing == 0 && self.duplicated == 0 && self.unexpected == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g4_percentile_uses_nearest_rank() {
        assert_eq!(percentile(&[], 50), None);
        assert_eq!(percentile(&[7], 50), Some(7));
        assert_eq!(percentile(&[7], 95), Some(7));
        let values: Vec<u64> = (1..=20).collect();
        assert_eq!(percentile(&values, 50), Some(10));
        assert_eq!(percentile(&values, 95), Some(19));
        assert_eq!(percentile(&values, 100), Some(20));
        assert_eq!(percentile(&[10, 20, 30, 40], 50), Some(20));
        assert_eq!(percentile(&[10, 20, 30, 40], 95), Some(40));
    }

    #[test]
    fn g4_rtt_summary_sorts_its_samples() {
        let summary = RttSummary::from_samples(vec![90, 10, 50, 30, 70]);
        assert_eq!(summary.count, 5);
        assert_eq!(summary.p50_ms, Some(50));
        assert_eq!(summary.p95_ms, Some(90));
        assert_eq!(summary.max_ms, Some(90));
        assert_eq!(RttSummary::from_samples(Vec::new()), RttSummary::default());
    }

    #[test]
    fn g4_timeline_counts_states_changes_and_outages() {
        let mut timeline = PathTimeline::default();
        let samples = [
            PeerState::Disconnected,
            PeerState::Unknown,
            PeerState::Relay,
            PeerState::Direct,
            PeerState::Direct,
            PeerState::Disconnected,
            PeerState::Disconnected,
            PeerState::Relay,
            PeerState::Direct,
            PeerState::Disconnected,
        ];
        for (second, state) in samples.into_iter().enumerate() {
            timeline.observe(second as u64 * 1_000, state);
        }
        assert_eq!(
            timeline.seconds(),
            StateSeconds {
                direct: 3,
                relay: 2,
                unknown: 1,
                disconnected: 4,
            }
        );
        assert_eq!(timeline.first_connected_ms(), Some(1_000));
        // Relay to direct twice and direct to relay once, across the outage.
        assert_eq!(timeline.path_changes(), 3);
        assert_eq!(timeline.transitions().len(), 8);
        assert_eq!(
            timeline.outages(),
            &[
                Outage {
                    start_ms: 5_000,
                    end_ms: Some(7_000),
                },
                Outage {
                    start_ms: 9_000,
                    end_ms: None,
                },
            ]
        );
        assert_eq!(timeline.outages()[0].reconnect_ms(), Some(2_000));
        assert_eq!(timeline.outages()[1].reconnect_ms(), None);
        assert_eq!(timeline.last_state(), Some(PeerState::Disconnected));
    }

    #[test]
    fn g4_timeline_before_the_first_connection_is_no_outage() {
        let mut timeline = PathTimeline::default();
        for second in 0..5 {
            timeline.observe(second * 1_000, PeerState::Disconnected);
        }
        assert!(timeline.outages().is_empty());
        assert_eq!(timeline.first_connected_ms(), None);
    }

    #[test]
    fn g4_timeline_keeps_a_bounded_transition_list() {
        let mut timeline = PathTimeline::default();
        for second in 0..(MAX_TIMELINE_TRANSITIONS as u64 + 10) {
            let state = if second % 2 == 0 {
                PeerState::Direct
            } else {
                PeerState::Relay
            };
            timeline.observe(second * 1_000, state);
        }
        assert_eq!(timeline.transitions().len(), MAX_TIMELINE_TRANSITIONS);
        assert_eq!(timeline.dropped_transitions(), 10);
    }

    #[test]
    fn g4_text_tally_splits_outage_pings_from_round_trips() {
        let mut tally = TextTally::default();
        for number in 1..=6 {
            tally.record_ping(number, u64::from(number) * 2_000);
        }
        assert!(tally.record_pong(1, 2_100));
        assert!(
            !tally.record_pong(1, 2_200),
            "a second pong is no new answer"
        );
        assert!(
            !tally.record_pong(9, 2_300),
            "a pong for no ping counts nothing"
        );
        assert!(tally.record_pong(2, 4_300));
        // Pings 3 and 4 left during the outage; 3 arrives after it.
        assert!(tally.record_pong(3, 12_000));
        assert!(tally.record_pong(6, 12_050));
        let outages = [Outage {
            start_ms: 7_000,
            end_ms: Some(10_000),
        }];
        let summary = tally.summary(&outages);
        assert_eq!(summary.pings_sent, 6);
        assert_eq!(summary.pongs_received, 4);
        assert_eq!(summary.lost, 2);
        assert_eq!(summary.sent_during_outages, 2);
        assert_eq!(summary.delivered_after_outages, 1);
        assert_eq!(summary.rtt.count, 3);
        assert_eq!(summary.rtt.max_ms, Some(300));
        assert_eq!(tally.last_ping(), 6);
    }

    #[test]
    fn g4_exactly_once_names_missing_duplicated_and_unexpected() {
        let counts = BTreeMap::from([(1, 1), (2, 2), (4, 1), (9, 1)]);
        let result = ExactlyOnce::check(&counts, 4);
        assert_eq!(
            result,
            ExactlyOnce {
                expected: 4,
                missing: 1,
                duplicated: 1,
                unexpected: 1,
            }
        );
        assert!(!result.holds());
        let clean = BTreeMap::from([(1, 1), (2, 1)]);
        assert!(ExactlyOnce::check(&clean, 2).holds());
        assert!(ExactlyOnce::check(&BTreeMap::new(), 0).holds());
    }

    #[test]
    fn g4_exactly_once_subset_allows_gaps_but_not_repeats() {
        let answered = BTreeMap::from([(1, 1), (3, 1), (5, 1)]);
        assert!(ExactlyOnce::check_subset(&answered, 5, 3).holds());
        let result = ExactlyOnce::check_subset(&BTreeMap::from([(1, 2), (3, 1), (7, 1)]), 5, 3);
        assert_eq!(
            result,
            ExactlyOnce {
                expected: 3,
                missing: 1,
                duplicated: 1,
                unexpected: 1,
            }
        );
    }
}
