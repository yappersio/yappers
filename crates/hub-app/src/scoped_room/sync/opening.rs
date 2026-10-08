//! Session-local whole-opening evidence; advertising our extension is not peer support.
use hub_core::{
    ids::RoomScopeId,
    room_scoped_session::{
        ROOM_SCOPED_OPENING_MAX_TOPICS, RoomScopedHeadsDigest, RoomScopedOpeningCatalogPage,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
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
    local_catalog: BTreeMap<RoomScopeId, RoomScopedHeadsDigest>,
    local_round: Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce>,
    peer_ack: bool,
    ack_sent: bool,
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
        opening.local_round(page.round, page.entries.as_slice());
        opening.work_pending(false);
        assert!(opening.acknowledge(page.round));
        assert_eq!(opening.status(), OpeningStatus::Complete);
        assert!(!opening.page(&page));
        assert_eq!(opening.status(), OpeningStatus::Invalid);
        let partial = Opening::default();
        let mut gap = page.clone();
        gap.page = 1;
        assert!(!partial.page(&gap));
        assert_ne!(partial.status(), OpeningStatus::Complete);
    }
}
#[derive(Clone, Debug)]
pub(super) struct Opening(Arc<Mutex<State>>);
impl Default for Opening {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            round: None,
            local_catalog: BTreeMap::new(),
            local_round: None,
            peer_ack: false,
            ack_sent: false,
            work_pending: true,
            capacity_fallback: false,
            next_page: 0,
            ended: false,
            invalid: false,
            catalog: BTreeMap::new(),
            matched: BTreeMap::new(),
            pulled: BTreeSet::new(),
        })))
    }
}
impl Opening {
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
    ) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.local_round = Some(round);
        state.local_catalog = entries
            .iter()
            .map(|entry| (entry.topic, entry.digest))
            .collect();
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
            state.invalid = true;
            return false;
        }
        state.peer_ack = true;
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
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ack_sent = true;
    }
    pub(super) fn page(&self, page: &RoomScopedOpeningCatalogPage) -> bool {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.invalid {
            return false;
        }
        if page.validate_shape().is_err()
            || state.ended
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
            return false;
        }
        state.round = Some(page.round);
        state.next_page += 1;
        for entry in page.entries.as_slice() {
            state.catalog.insert(entry.topic, entry.digest);
        }
        state.ended = page.last;
        true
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
