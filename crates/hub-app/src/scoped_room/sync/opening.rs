//! Session-local whole-opening evidence; advertising our extension is not peer support.
use hub_core::{
    ids::RoomScopeId,
    room_scoped_session::{
        ROOM_SCOPED_OPENING_MAX_TOPICS, ROOM_SCOPED_OPENING_PAGE_ENTRIES, RoomScopedHeadsDigest,
        RoomScopedOpeningCatalogPage,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::{
    sync::Notify,
    time::{Duration, Instant},
};

// Recent replay recognition has bounded memory, not a session lifetime cap.
// An evicted peer nonce is unrecognized; its scopes must earn fresh match/pull
// evidence, with drained work and our current local nonce's ACK, all over again.
const RECENT_OPENING_ROUNDS: usize = 64;
const OPENING_REFRESH_COALESCE: Duration = Duration::from_secs(2);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpeningStatus {
    Unknown,
    CapacityFallback,
    Partial,
    Advertised,
    Complete,
    Invalid,
}
#[derive(Debug)]
struct State {
    local_rounds: VecDeque<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce>,
    peer_rounds: VecDeque<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce>,
    refresh_since: Option<Instant>,
    #[cfg(test)]
    refresh_emission_paused: bool,
    local_catalog: BTreeMap<RoomScopeId, RoomScopedHeadsDigest>,
    local_round: Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce>,
    peer_ack: bool,
    ack_sent: bool,
    /// The peer acknowledged a whole catalog this session sent, the current
    /// one or a superseded one: it holds every head that catalog advertised.
    peer_holds_local: bool,
    /// This side acknowledged a whole catalog of the peer's: it holds every
    /// head that catalog advertised.
    holds_peer: bool,
    work_pending: bool,
    capacity_fallback: bool,
    round: Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce>,
    next_page: u16,
    ended: bool,
    invalid: bool,
    catalog: BTreeMap<RoomScopeId, RoomScopedHeadsDigest>,
    matched: BTreeMap<RoomScopeId, RoomScopedHeadsDigest>,
    pulled: BTreeSet<RoomScopeId>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedVec,
        room_scoped_session::{RoomScopedAuthorityRequestNonce, RoomScopedOpeningEntry},
    };

    fn catalog_page(
        index: u16,
        markers: impl IntoIterator<Item = u64>,
        last: bool,
    ) -> RoomScopedOpeningCatalogPage {
        RoomScopedOpeningCatalogPage {
            round: RoomScopedAuthorityRequestNonce::from_bytes([1; 32]),
            page: index,
            last,
            entries: BoundedVec::new(
                markers
                    .into_iter()
                    .map(|marker| {
                        let mut bytes = [0; 32];
                        bytes[24..].copy_from_slice(&marker.to_be_bytes());
                        RoomScopedOpeningEntry {
                            topic: RoomScopeId::from_bytes(bytes),
                            digest: RoomScopedHeadsDigest::from_bytes([4; 32]),
                        }
                    })
                    .collect(),
            )
            .unwrap(),
        }
    }

    #[test]
    fn catalog_repeats_require_exact_page_entries_and_final_flag() {
        let first = catalog_page(0, 1..=8, false);
        let last = catalog_page(1, 9..=10, true);
        let mut altered = Vec::new();
        let mut changed_final = first.clone();
        changed_final.last = true;
        altered.push(changed_final);
        let mut unfinished_final = last.clone();
        unfinished_final.last = false;
        altered.push(unfinished_final);
        altered.push(catalog_page(1, 9..=9, true)); // subset
        altered.push(catalog_page(1, 1..=2, true)); // another page's entries
        altered.push(catalog_page(1, [], true)); // empty subset
        let mut reordered = last.clone();
        reordered.entries =
            BoundedVec::new(last.entries.as_slice().iter().copied().rev().collect()).unwrap();
        altered.push(reordered);
        let mut duplicated = last.clone();
        duplicated.entries = BoundedVec::new(vec![last.entries.as_slice()[0]; 2]).unwrap();
        altered.push(duplicated);
        let mut gap = last.clone();
        gap.page = 3;
        altered.push(gap);
        for page in altered {
            let opening = Opening::default();
            assert!(opening.page(&first));
            assert!(opening.page(&last));
            assert!(!opening.page(&page), "altered page was accepted: {page:?}");
            assert_eq!(opening.status(), OpeningStatus::Invalid);
        }
    }

    #[test]
    fn exact_catalog_repeats_preserve_progress_and_do_not_cover_new_rounds() {
        let opening = Opening::default();
        let first = catalog_page(0, 1..=8, false);
        let last = catalog_page(1, 9..=10, true);
        assert_eq!(opening.take_page(&first), Ok(true));
        let partial = opening.debug_for_test();
        assert_eq!(opening.take_page(&first), Ok(false));
        assert_eq!(opening.debug_for_test(), partial);
        assert!(opening.page(&last));
        let entries = first
            .entries
            .as_slice()
            .iter()
            .chain(last.entries.as_slice())
            .copied()
            .collect::<Vec<_>>();
        let local_round = RoomScopedAuthorityRequestNonce::from_bytes([2; 32]);
        assert!(opening.local_round(local_round, &entries));
        for entry in &entries {
            opening.matched(entry.topic, entry.digest);
        }
        opening.work_pending(false);
        assert!(opening.acknowledge(local_round));
        assert_eq!(opening.status(), OpeningStatus::Complete);
        opening.acknowledgement_sent();
        let complete = opening.debug_for_test();
        for page in [&last, &first] {
            assert_eq!(opening.take_page(page), Ok(false));
            assert_eq!(opening.debug_for_test(), complete);
            assert_eq!(opening.status(), OpeningStatus::Complete);
            assert_eq!(opening.acknowledgement(), None);
        }
        let mut fresh_first = first.clone();
        fresh_first.round = RoomScopedAuthorityRequestNonce::from_bytes([3; 32]);
        assert!(opening.page(&fresh_first));
        assert_eq!(opening.uncovered_entries().len(), first.entries.len());
        assert_ne!(opening.status(), OpeningStatus::Complete);
        assert!(
            !opening.page(&last),
            "an old round's delayed last page is a replay"
        );
        assert_eq!(opening.status(), OpeningStatus::Invalid);
    }

    #[test]
    fn an_exact_empty_final_catalog_page_is_repeatable() {
        for first in [None, Some(catalog_page(0, 1..=8, false))] {
            let opening = Opening::default();
            if let Some(first) = &first {
                assert!(opening.page(first));
            }
            let empty = catalog_page(u16::from(first.is_some()), [], true);
            assert!(opening.page(&empty));
            let advertised = opening.debug_for_test();
            assert!(opening.page(&empty));
            assert_eq!(opening.debug_for_test(), advertised);
        }
    }

    /// SW-23: a catalog page the peer's writer sent twice -- each page of the
    /// current round, before and after its last -- is taken once and changes
    /// nothing; a page of that round with other entries, or one past the
    /// next, still ends the opening.
    #[test]
    fn a_catalog_page_sent_twice_is_taken_once() {
        let opening = Opening::default();
        let digest = RoomScopedHeadsDigest::from_bytes([4; 32]);
        let topic = |marker: u64| {
            let mut bytes = [0; 32];
            bytes[24..].copy_from_slice(&marker.to_be_bytes());
            RoomScopeId::from_bytes(bytes)
        };
        let page_of = |index: u16, markers: std::ops::RangeInclusive<u64>, last: bool| {
            RoomScopedOpeningCatalogPage {
                round: RoomScopedAuthorityRequestNonce::from_bytes([1; 32]),
                page: index,
                last,
                entries: BoundedVec::new(
                    markers
                        .map(|marker| RoomScopedOpeningEntry {
                            topic: topic(marker),
                            digest,
                        })
                        .collect(),
                )
                .unwrap(),
            }
        };
        let first = page_of(0, 1..=8, false);
        let second = page_of(1, 9..=10, true);
        assert!(opening.page(&first));
        assert!(opening.page(&first), "the first page again changes nothing");
        assert!(opening.page(&second));
        assert!(opening.page(&second), "the last page again changes nothing");
        assert!(
            opening.page(&first),
            "an earlier page again changes nothing"
        );
        assert_eq!(opening.status(), OpeningStatus::Advertised);

        let mut altered = second.clone();
        altered.entries = BoundedVec::new(vec![RoomScopedOpeningEntry {
            topic: topic(9),
            digest: RoomScopedHeadsDigest::from_bytes([5; 32]),
        }])
        .unwrap();
        assert!(
            !opening.page(&altered),
            "a page with other entries is no repeat"
        );
        assert_eq!(opening.status(), OpeningStatus::Invalid);
    }
    /// Under steady traffic each side keeps sending newer catalogs, so a
    /// round's own completion may never line up with the next one's: the
    /// exchange is kept once the peer acknowledged any whole catalog this
    /// side sent -- a superseded one included -- and this side acknowledged
    /// a whole catalog of the peer's.
    #[test]
    fn an_exchange_is_kept_across_newer_rounds() {
        let opening = Opening::default();
        let digest = RoomScopedHeadsDigest::from_bytes([4; 32]);
        let topic = RoomScopeId::from_bytes([2; 32]);
        let entries = vec![RoomScopedOpeningEntry { topic, digest }];
        let first_local = RoomScopedAuthorityRequestNonce::from_bytes([7; 32]);
        assert!(opening.local_round(first_local, &entries));
        let page = RoomScopedOpeningCatalogPage {
            round: RoomScopedAuthorityRequestNonce::from_bytes([1; 32]),
            page: 0,
            last: true,
            entries: BoundedVec::new(entries.clone()).unwrap(),
        };
        assert!(opening.page(&page));
        opening.matched(topic, digest);
        opening.work_pending(false);
        assert_eq!(opening.acknowledgement(), Some(page.round));
        opening.acknowledgement_sent();
        assert!(!opening.exchanged(), "the peer acknowledged nothing yet");
        // A newer local round goes out before the first one's ACK arrives.
        let second_local = RoomScopedAuthorityRequestNonce::from_bytes([8; 32]);
        assert!(opening.local_round(second_local, &entries));
        assert!(opening.acknowledge(first_local));
        assert_ne!(opening.status(), OpeningStatus::Complete);
        assert!(
            opening.exchanged(),
            "the peer holds every head the superseded round advertised"
        );
        // A newer peer catalog starts a round of its own; the exchange stays.
        let mut newer = page.clone();
        newer.round = RoomScopedAuthorityRequestNonce::from_bytes([3; 32]);
        assert!(opening.page(&newer));
        opening.request_refresh();
        assert_ne!(opening.status(), OpeningStatus::Complete);
        assert!(opening.exchanged());
        // An invalid opening proves nothing, kept exchange or not.
        opening.invalidate();
        assert!(!opening.exchanged());

        // Each direction is needed: the peer's ACK alone is not this side's
        // holding of the peer's catalog.
        let one_way = Opening::default();
        assert!(one_way.local_round(first_local, &entries));
        assert!(one_way.acknowledge(first_local));
        assert!(one_way.page(&page));
        assert!(!one_way.exchanged());
    }

    #[test]
    fn whole_catalog_end_and_each_match_or_pull_are_required() {
        let opening = Opening::default();
        let a = RoomScopeId::from_bytes([2; 32]);
        let b = RoomScopeId::from_bytes([3; 32]);
        let digest = RoomScopedHeadsDigest::from_bytes([4; 32]);
        let page = RoomScopedOpeningCatalogPage {
            round: RoomScopedAuthorityRequestNonce::from_bytes([1; 32]),
            page: 0,
            last: true,
            entries: BoundedVec::new(vec![
                RoomScopedOpeningEntry { topic: a, digest },
                RoomScopedOpeningEntry { topic: b, digest },
            ])
            .unwrap(),
        };
        assert_eq!(opening.status(), OpeningStatus::Unknown);
        opening.matched(a, digest); // headers may precede lower writer-class catalog pages
        assert_eq!(opening.status(), OpeningStatus::Unknown);
        assert!(opening.page(&page));
        assert_eq!(opening.status(), OpeningStatus::Advertised);
        opening.pulled(b);
        assert_eq!(opening.status(), OpeningStatus::Advertised);
        assert!(opening.local_round(page.round, page.entries.as_slice()));
        opening.work_pending(false);
        assert!(opening.acknowledge(page.round));
        assert_eq!(opening.status(), OpeningStatus::Complete);
        opening.request_refresh();
        assert_ne!(opening.status(), OpeningStatus::Complete);
        let fresh_local = RoomScopedAuthorityRequestNonce::from_bytes([5; 32]);
        assert!(opening.local_round(fresh_local, page.entries.as_slice()));
        assert!(opening.acknowledge(page.round));
        assert_ne!(
            opening.status(),
            OpeningStatus::Complete,
            "a stale ACK is never current-round proof"
        );
        let mut fresh_peer = page.clone();
        fresh_peer.round = RoomScopedAuthorityRequestNonce::from_bytes([6; 32]);
        assert!(opening.page(&fresh_peer));
        assert_ne!(
            opening.status(),
            OpeningStatus::Complete,
            "new peer catalog requires fresh evidence"
        );
        assert!(
            !opening.pulled_in_round(b, page.round),
            "a completed pull of the superseded catalog cannot cover the new peer round"
        );
        assert!(
            opening
                .uncovered_entries()
                .iter()
                .any(|(topic, _)| *topic == b)
        );
        opening.matched(a, digest);
        assert!(opening.pulled_in_round(b, fresh_peer.round));
        opening.work_pending(false);
        assert!(opening.acknowledge(fresh_local));
        assert_eq!(opening.status(), OpeningStatus::Complete);
        assert!(!opening.page(&page));
        assert_eq!(opening.status(), OpeningStatus::Invalid);
        // One more topic than the pending pull queue: prefix coverage must
        // never authorize the whole-catalog ACK when a slot becomes free.
        let many = Opening::default();
        let many_entries = (1..=65_u16)
            .map(|index| {
                let mut bytes = [0; 32];
                bytes[..2].copy_from_slice(&index.to_be_bytes());
                RoomScopedOpeningEntry {
                    topic: RoomScopeId::from_bytes(bytes),
                    digest,
                }
            })
            .collect::<Vec<_>>();
        for (index, entries) in many_entries
            .chunks(hub_core::room_scoped_session::ROOM_SCOPED_OPENING_PAGE_ENTRIES)
            .enumerate()
        {
            let mut many_page = page.clone();
            many_page.page = u16::try_from(index).unwrap();
            many_page.last = index == 8;
            many_page.entries = BoundedVec::new(entries.to_vec()).unwrap();
            assert!(many.page(&many_page));
        }
        assert!(many.local_round(page.round, &many_entries));
        many.work_pending(false);
        assert!(many.acknowledge(page.round));
        for entry in &many_entries[..64] {
            assert!(many.pulled_in_round(entry.topic, page.round));
        }
        assert_eq!(many.status(), OpeningStatus::Advertised);
        assert_eq!(many.acknowledgement(), None);
        assert_eq!(many.uncovered_entries().len(), 1);
        assert!(many.pulled_in_round(many_entries[64].topic, page.round));
        assert_eq!(many.acknowledgement(), Some(page.round));
        assert_eq!(many.status(), OpeningStatus::Complete);
        let partial = Opening::default();
        let mut gap = page.clone();
        gap.page = 1;
        assert!(!partial.page(&gap));
        assert_ne!(partial.status(), OpeningStatus::Complete);
        let unfinished = Opening::default();
        let mut first = page.clone();
        first.last = false;
        first.entries = BoundedVec::new(
            (1..=hub_core::room_scoped_session::ROOM_SCOPED_OPENING_PAGE_ENTRIES)
                .map(|index| {
                    let mut bytes = [0; 32];
                    bytes[24..].copy_from_slice(&(index as u64).to_be_bytes());
                    RoomScopedOpeningEntry {
                        topic: RoomScopeId::from_bytes(bytes),
                        digest,
                    }
                })
                .collect(),
        )
        .unwrap();
        assert!(unfinished.page(&first));
        assert!(
            !unfinished.page(&fresh_peer),
            "a new nonce cannot replace an unfinished catalog"
        );
        assert_eq!(unfinished.status(), OpeningStatus::Invalid);

        // Valid progress outlives the bounded replay window on one transport.
        let rolling = Opening::default();
        for index in 0..70u8 {
            let local = RoomScopedAuthorityRequestNonce::from_bytes([128 + index; 32]);
            let mut remote = page.clone();
            remote.round = RoomScopedAuthorityRequestNonce::from_bytes([10 + index; 32]);
            assert!(rolling.local_round(local, remote.entries.as_slice()));
            assert!(rolling.page(&remote));
            rolling.matched(a, digest);
            rolling.pulled(b);
            rolling.work_pending(false);
            assert!(rolling.acknowledge(local));
            assert_eq!(rolling.status(), OpeningStatus::Complete);
        }
        let mut evicted_peer = page.clone();
        evicted_peer.round = RoomScopedAuthorityRequestNonce::from_bytes([10; 32]);
        assert!(rolling.page(&evicted_peer));
        assert_ne!(
            rolling.status(),
            OpeningStatus::Complete,
            "evicted catalog metadata is not reused scope evidence"
        );
        let current_local = RoomScopedAuthorityRequestNonce::from_bytes([250; 32]);
        assert!(rolling.local_round(current_local, page.entries.as_slice()));
        rolling.matched(a, digest);
        rolling.pulled(b);
        rolling.work_pending(false);
        assert!(rolling.acknowledge(RoomScopedAuthorityRequestNonce::from_bytes([197; 32])));
        assert_ne!(
            rolling.status(),
            OpeningStatus::Complete,
            "a recent stale ACK cannot complete the new local nonce"
        );
        assert!(rolling.acknowledge(current_local));
        assert_eq!(rolling.status(), OpeningStatus::Complete);
        assert!(!rolling.acknowledge(RoomScopedAuthorityRequestNonce::from_bytes([128; 32])));
        assert_ne!(
            rolling.status(),
            OpeningStatus::Complete,
            "an evicted stale ACK cannot prove the current local nonce either"
        );
    }
}
#[derive(Clone, Debug)]
pub(super) struct Opening(Arc<Mutex<State>>, Arc<Notify>);
impl Default for Opening {
    fn default() -> Self {
        Self(
            Arc::new(Mutex::new(State {
                local_rounds: VecDeque::new(),
                peer_rounds: VecDeque::new(),
                refresh_since: None,
                #[cfg(test)]
                refresh_emission_paused: false,
                round: None,
                local_catalog: BTreeMap::new(),
                local_round: None,
                peer_ack: false,
                ack_sent: false,
                peer_holds_local: false,
                holds_peer: false,
                work_pending: true,
                capacity_fallback: false,
                next_page: 0,
                ended: false,
                invalid: false,
                catalog: BTreeMap::new(),
                matched: BTreeMap::new(),
                pulled: BTreeSet::new(),
            })),
            Arc::new(Notify::new()),
        )
    }
}
impl Opening {
    #[cfg(test)]
    pub(super) fn debug_for_test(&self) -> String {
        let status = self.status();
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let uncovered = state
            .catalog
            .iter()
            .filter(|(topic, digest)| {
                state.matched.get(*topic) != Some(*digest) && !state.pulled.contains(*topic)
            })
            .take(8)
            .map(|(topic, _)| *topic)
            .collect::<Vec<_>>();
        format!(
            "status={status:?} local_round={} peer_round={} peer_ack={} ack_sent={} work_pending={} refresh_queued={} emission_paused={} local_topics={} peer_topics={} matched={} pulled={} uncovered_first8={uncovered:?}",
            state.local_round.is_some(),
            state.round.is_some(),
            state.peer_ack,
            state.ack_sent,
            state.work_pending,
            state.refresh_since.is_some(),
            state.refresh_emission_paused,
            state.local_catalog.len(),
            state.catalog.len(),
            state.matched.len(),
            state.pulled.len(),
        )
    }
    /// Isolates gossip/anti-entropy tests after a real complete opening.
    /// Only the refresh timer is paused; stale snapshots and ACKs remain invalid.
    #[cfg(test)]
    pub(super) fn pause_refresh_emission_for_test(
        &self,
    ) -> Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.refresh_emission_paused = true;
        self.1.notify_one();
        state.local_round
    }
    pub(super) fn capacity_fallback(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .capacity_fallback = true;
    }
    pub(super) fn local_round(
        &self,
        round: hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce,
        entries: &[hub_core::room_scoped_session::RoomScopedOpeningEntry],
    ) -> bool {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.invalid || state.local_rounds.contains(&round) {
            state.invalid = true;
            return false;
        }
        state.local_rounds.push_back(round);
        if state.local_rounds.len() > RECENT_OPENING_ROUNDS {
            state.local_rounds.pop_front();
        }
        state.peer_ack = false;
        state.refresh_since = None;
        state.local_round = Some(round);
        state.local_catalog = entries
            .iter()
            .map(|entry| (entry.topic, entry.digest))
            .collect();
        true
    }
    pub(super) fn request_refresh(&self) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.invalid && state.local_round.is_some() && state.refresh_since.is_none() {
            state.refresh_since = Some(Instant::now());
            self.1.notify_one();
        }
    }
    pub(super) async fn refresh_due(&self) {
        loop {
            let notified = self.1.notified();
            let since = {
                let state = self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                #[cfg(test)]
                {
                    if state.refresh_emission_paused {
                        None
                    } else {
                        state.refresh_since
                    }
                }
                #[cfg(not(test))]
                {
                    state.refresh_since
                }
            };
            if let Some(since) = since {
                tokio::time::sleep_until(since + OPENING_REFRESH_COALESCE).await;
                #[cfg(test)]
                if self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .refresh_emission_paused
                {
                    continue;
                }
                return;
            }
            notified.await;
        }
    }
    pub(super) fn clear_refresh(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refresh_since = None;
    }
    pub(super) fn local_snapshot(&self) -> BTreeMap<RoomScopeId, RoomScopedHeadsDigest> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .local_catalog
            .clone()
    }
    pub(super) fn invalidate(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalid = true;
    }
    pub(super) fn acknowledge(
        &self,
        round: hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce,
    ) -> bool {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.local_round != Some(round) {
            if state.local_rounds.contains(&round) {
                // A superseded authenticated round's ACK cannot prove the current one,
                // but the peer holds every head that round advertised.
                state.peer_holds_local = true;
                return true;
            }
            state.invalid = true;
            return false;
        }
        state.peer_ack = true;
        state.peer_holds_local = true;
        true
    }
    pub(super) fn acknowledgement(
        &self,
    ) -> Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce> {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (!state.invalid
            && state.refresh_since.is_none()
            && !state.work_pending
            && !state.ack_sent
            && state.ended
            && state.catalog.iter().all(|(topic, digest)| {
                state.matched.get(topic) == Some(digest) || state.pulled.contains(topic)
            }))
        .then_some(state.round)
        .flatten()
    }
    pub(super) fn work_pending(&self, pending: bool) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .work_pending = pending;
    }
    pub(super) fn acknowledgement_sent(&self) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.ack_sent = true;
        state.holds_peer = true;
    }
    /// Whether this session exchanged what an opening sets out to: the peer
    /// acknowledged a whole catalog this side sent, so it holds every head
    /// that catalog advertised, and this side acknowledged a whole catalog
    /// of the peer's, so it holds every head that one advertised. Kept for
    /// the session once true: later rounds advertise later traffic, which
    /// is the live path's, so a visit is never held open waiting for a
    /// round that matches heads that keep moving.
    pub(super) fn exchanged(&self) -> bool {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !state.invalid && !state.capacity_fallback && state.peer_holds_local && state.holds_peer
    }
    #[cfg(test)]
    fn page(&self, page: &RoomScopedOpeningCatalogPage) -> bool {
        self.take_page(page).is_ok()
    }

    /// True for a new page, false for an exact repeat; invalid pages end
    /// the opening. Callers must not schedule fresh work for a repeat.
    pub(super) fn take_page(&self, page: &RoomScopedOpeningCatalogPage) -> Result<bool, ()> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.invalid {
            return Err(());
        }
        if page.validate_shape().is_err() {
            state.invalid = true;
            return Err(());
        }
        // SW-23: only an exact page of the current round is a repeat. Every
        // non-final page has exactly PAGE_ENTRIES sorted entries, so the
        // catalog retains its page boundaries without extra replay storage.
        // Match the final flag too: catalog membership alone would accept
        // subsets, empty pages, and entries borrowed from another page.
        let repeated = state.round == Some(page.round)
            && page.page < state.next_page
            && page.last == (state.ended && page.page + 1 == state.next_page)
            && state
                .catalog
                .iter()
                .skip(usize::from(page.page) * ROOM_SCOPED_OPENING_PAGE_ENTRIES)
                .take(ROOM_SCOPED_OPENING_PAGE_ENTRIES)
                .map(|(topic, digest)| (*topic, *digest))
                .eq(page
                    .entries
                    .as_slice()
                    .iter()
                    .map(|entry| (entry.topic, entry.digest)));
        if repeated {
            return Ok(false);
        }
        if page.page == 0 && state.round.is_some_and(|round| round != page.round) {
            if !state.ended || state.peer_rounds.contains(&page.round) {
                state.invalid = true;
                return Err(());
            }
            state.round = None;
            state.next_page = 0;
            state.ended = false;
            state.ack_sent = false;
            state.work_pending = true;
            state.catalog.clear();
            state.matched.clear();
            state.pulled.clear();
        }
        if state.ended
            || page.page != state.next_page
            || state.round.is_some_and(|round| round != page.round)
            || state.catalog.len() + page.entries.len() > ROOM_SCOPED_OPENING_MAX_TOPICS
            || page.entries.as_slice().first().is_some_and(|first| {
                state
                    .catalog
                    .last_key_value()
                    .is_some_and(|(last, _)| *last >= first.topic)
            })
        {
            state.invalid = true;
            return Err(());
        }
        state.round = Some(page.round);
        if page.page == 0 {
            state.peer_rounds.push_back(page.round);
            if state.peer_rounds.len() > RECENT_OPENING_ROUNDS {
                state.peer_rounds.pop_front();
            }
        }
        state.next_page += 1;
        for entry in page.entries.as_slice() {
            state.catalog.insert(entry.topic, entry.digest);
        }
        state.ended = page.last;
        Ok(true)
    }
    pub(super) fn matched(&self, topic: RoomScopeId, digest: RoomScopedHeadsDigest) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.matched.len() < ROOM_SCOPED_OPENING_MAX_TOPICS
            || state.matched.contains_key(&topic)
        {
            state.matched.insert(topic, digest);
        }
    }
    #[cfg(test)]
    pub(super) fn pulled(&self, topic: RoomScopeId) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.catalog.contains_key(&topic) {
            state.pulled.insert(topic);
        }
    }
    pub(super) fn advertises(&self, topic: RoomScopeId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .catalog
            .contains_key(&topic)
    }
    pub(super) fn round_for_topic(
        &self,
        topic: RoomScopeId,
    ) -> Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce> {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .catalog
            .contains_key(&topic)
            .then_some(state.round)
            .flatten()
    }
    pub(super) fn pulled_in_round(
        &self,
        topic: RoomScopeId,
        round: hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce,
    ) -> bool {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.invalid || state.round != Some(round) || !state.catalog.contains_key(&topic) {
            return false;
        }
        state.pulled.insert(topic);
        true
    }
    /// Bounded by the admitted whole-catalog topic limit; no historical rows.
    pub(super) fn uncovered_entries(&self) -> Vec<(RoomScopeId, RoomScopedHeadsDigest)> {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.invalid {
            return Vec::new();
        }
        state
            .catalog
            .iter()
            .filter(|(topic, digest)| {
                state.matched.get(*topic) != Some(*digest) && !state.pulled.contains(*topic)
            })
            .map(|(topic, digest)| (*topic, *digest))
            .collect()
    }
    pub(super) fn status(&self) -> OpeningStatus {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.invalid {
            OpeningStatus::Invalid
        } else if state.capacity_fallback {
            OpeningStatus::CapacityFallback
        } else if !state.work_pending
            && state.refresh_since.is_none()
            && state.peer_ack
            && state.ended
            && state.catalog.iter().all(|(topic, digest)| {
                state.matched.get(topic) == Some(digest) || state.pulled.contains(topic)
            })
        {
            OpeningStatus::Complete
        } else if state.ended {
            OpeningStatus::Advertised
        } else if state.round.is_some() {
            OpeningStatus::Partial
        } else {
            OpeningStatus::Unknown
        }
    }
}
