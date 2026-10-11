//! Audit NET-02 follow-up (2026-10-11): one budget for the account-authority
//! closures this app is receiving at once, across every handshake
//! (`super::session`) and every relayed authority (`super::sync`).
//!
//! The scoped authority contract (`hub_core::room_scoped_authority`) bounds
//! one closure to 64 MiB, and its receiver never holds more than the closure
//! its first page declares. Without a shared bound, though, 32 concurrent
//! inbound handshakes declaring 64 MiB each could hold 2 GiB. A receiver
//! therefore reserves a closure's declared canonical bytes here when its
//! first page arrives, before keeping any of it, and gives them back when it
//! ends, however it ends: the [`AuthorityReservation`] is released on drop.
//!
//! ## Why the whole declaration at the first page
//!
//! Reserving what a closure declares, at once, rather than each page as it
//! comes, makes admission all-or-nothing: no closure ever holds part of the
//! budget while waiting for more of it, so two large closures can never
//! each hold half and wait on each other until both fail. Memory itself
//! still grows page by page, within the reservation (the contract's
//! receiver refuses a page past the declaration).
//!
//! ## The numbers
//!
//! - [`AUTHORITY_RECEPTION_BUDGET_BYTES`], 96 MiB in all: the smallest
//!   budget that holds one maximal closure (64 MiB, which must stay
//!   receivable or the contract would promise what no peer can deliver)
//!   beside the small lane below, with 16 MiB left for a second large
//!   closure meanwhile. In memory a decoded closure takes a small multiple
//!   of its canonical bytes, so this keeps a device's worst case at a few
//!   hundred MiB under attack instead of gigabytes -- tolerable on a phone.
//! - The small lane, [`AUTHORITY_SMALL_LANE_BYTES`] (16 MiB): large
//!   closures -- over [`AUTHORITY_SMALL_CLOSURE_BYTES`], 1 MiB, the most of a
//!   Space member's closure the store keeps (R-SYNC-6) -- may together hold
//!   at most the budget less this lane, so small ones always find it: a
//!   real account's closure is a few KiB, and sixteen even at the small
//!   bound fit at once. An honest small handshake is never kept waiting by
//!   large ones; only by sixteen MiB of other small ones.
//! - [`AUTHORITY_PEER_SHARE_BYTES`], 64 MiB: what one transport peer (its
//!   authenticated endpoint) may hold across all its handshakes and relays,
//!   exactly one maximal closure, so a single peer can never hold more than
//!   that of the 80 MiB large lane and the rest stays for everyone else.
//!   Endpoint keys cost nothing, so this caps one connection set, while the
//!   inbound accept pool caps fresh keys per source and the budget caps all
//!   of them together.
//!
//! A handshake that finds no room waits [`AUTHORITY_BUDGET_WAIT`] for a
//! release, then refuses `BUSY` with [`AUTHORITY_BUSY_RETRY_AFTER_MS`]; a
//! relayed authority does not wait, and simply asks again on a later round.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    ids::IrohEndpointId, limits::ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES,
    room_scoped_session::ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS,
};
use tokio::sync::Notify;

const MIB: u64 = 1_024 * 1_024;
/// Every closure being received at once, in declared canonical bytes.
pub(super) const AUTHORITY_RECEPTION_BUDGET_BYTES: u64 = 96 * MIB;
/// A closure of at most this many declared bytes is small.
pub(super) const AUTHORITY_SMALL_CLOSURE_BYTES: u64 = MIB;
/// What large closures together always leave for small ones.
pub(super) const AUTHORITY_SMALL_LANE_BYTES: u64 = 16 * MIB;
/// What one transport peer may hold at once.
pub(super) const AUTHORITY_PEER_SHARE_BYTES: u64 = ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u64;
/// How long a handshake waits for room before refusing `BUSY`.
pub(super) const AUTHORITY_BUDGET_WAIT: Duration = Duration::from_secs(2);
/// The `retry_after_ms` of that refusal: the longest the carrier allows, as
/// room frees only as other closures finish.
pub(super) const AUTHORITY_BUSY_RETRY_AFTER_MS: u32 = 5_000;

const _: () = assert!(
    AUTHORITY_RECEPTION_BUDGET_BYTES - AUTHORITY_SMALL_LANE_BYTES
        >= ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u64,
    "the large lane must hold one maximal closure"
);
const _: () = assert!(
    AUTHORITY_PEER_SHARE_BYTES >= ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u64,
    "one peer must be able to deliver one maximal closure"
);
const _: () = assert!(AUTHORITY_SMALL_LANE_BYTES >= AUTHORITY_SMALL_CLOSURE_BYTES);
const _: () = assert!(
    *ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS.start() <= AUTHORITY_BUSY_RETRY_AFTER_MS
        && AUTHORITY_BUSY_RETRY_AFTER_MS <= *ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS.end()
);

/// The app's one authority reception budget (module doc).
#[derive(Debug, Default)]
pub(crate) struct AuthorityReceptionBudget {
    shared: Arc<Shared>,
}

#[derive(Debug, Default)]
struct Shared {
    held: Mutex<Held>,
    released: Notify,
}

#[derive(Debug, Default)]
struct Held {
    /// Every reservation's bytes.
    total: u64,
    /// The large reservations' bytes.
    large: u64,
    /// By transport peer.
    peers: BTreeMap<IrohEndpointId, u64>,
    /// The most `total` has been, for measurement.
    peak: u64,
}

/// One closure's reserved bytes, given back on drop.
#[derive(Debug)]
pub(super) struct AuthorityReservation {
    shared: Arc<Shared>,
    peer: IrohEndpointId,
    bytes: u64,
    large: bool,
}

impl Drop for AuthorityReservation {
    fn drop(&mut self) {
        {
            let mut held = self
                .shared
                .held
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            held.total -= self.bytes;
            if self.large {
                held.large -= self.bytes;
            }
            if let Some(share) = held.peers.get_mut(&self.peer) {
                *share -= self.bytes;
                if *share == 0 {
                    held.peers.remove(&self.peer);
                }
            }
        }
        self.shared.released.notify_waiters();
    }
}

impl AuthorityReceptionBudget {
    /// Reserves `bytes` for one closure `peer` is sending, if they fit now
    /// (module doc "The numbers").
    pub(super) fn try_reserve(
        &self,
        peer: IrohEndpointId,
        bytes: u64,
    ) -> Option<AuthorityReservation> {
        let large = bytes > AUTHORITY_SMALL_CLOSURE_BYTES;
        let mut held = self
            .shared
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let share = held.peers.get(&peer).copied().unwrap_or(0);
        let fits = held.total + bytes <= AUTHORITY_RECEPTION_BUDGET_BYTES
            && share + bytes <= AUTHORITY_PEER_SHARE_BYTES
            && (!large
                || held.large + bytes
                    <= AUTHORITY_RECEPTION_BUDGET_BYTES - AUTHORITY_SMALL_LANE_BYTES);
        if !fits {
            return None;
        }
        held.total += bytes;
        if large {
            held.large += bytes;
        }
        *held.peers.entry(peer).or_default() += bytes;
        held.peak = held.peak.max(held.total);
        Some(AuthorityReservation {
            shared: Arc::clone(&self.shared),
            peer,
            bytes,
            large,
        })
    }

    /// [`Self::try_reserve`], waiting up to `wait` for a release to make
    /// room; `None` once it has not.
    pub(super) async fn reserve(
        &self,
        peer: IrohEndpointId,
        bytes: u64,
        wait: Duration,
    ) -> Option<AuthorityReservation> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let released = self.shared.released.notified();
            let mut released = std::pin::pin!(released);
            // Registered before the check, so a release between the two is
            // not missed.
            released.as_mut().enable();
            if let Some(reservation) = self.try_reserve(peer, bytes) {
                return Some(reservation);
            }
            if tokio::time::timeout_at(deadline, released).await.is_err() {
                return None;
            }
        }
    }

    /// The bytes reserved right now.
    #[cfg(test)]
    pub(super) fn held(&self) -> u64 {
        self.shared
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total
    }

    /// The most ever reserved at once.
    #[cfg(test)]
    pub(super) fn peak(&self) -> u64 {
        self.shared
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .peak
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(byte: u8) -> IrohEndpointId {
        IrohEndpointId::from_bytes([byte; 32])
    }

    const LARGE_LANE: u64 = AUTHORITY_RECEPTION_BUDGET_BYTES - AUTHORITY_SMALL_LANE_BYTES;

    #[test]
    fn large_closures_leave_the_small_lane_and_a_peer_its_share() {
        let budget = AuthorityReceptionBudget::default();
        // The large lane exactly, from two peers.
        let first = budget.try_reserve(peer(1), 40 * MIB).expect("40 MiB fits");
        let second = budget
            .try_reserve(peer(2), 40 * MIB)
            .expect("the lane holds 80 MiB");
        assert_eq!(budget.held(), LARGE_LANE);
        assert!(
            budget
                .try_reserve(peer(3), AUTHORITY_SMALL_CLOSURE_BYTES + 1)
                .is_none(),
            "a large closure past the lane waits"
        );
        // Small closures fill the small lane, and no more.
        let smalls = (0..16)
            .map(|index| {
                budget
                    .try_reserve(peer(10 + index), AUTHORITY_SMALL_CLOSURE_BYTES)
                    .expect("the small lane is free")
            })
            .collect::<Vec<_>>();
        assert_eq!(budget.held(), AUTHORITY_RECEPTION_BUDGET_BYTES);
        assert!(
            budget.try_reserve(peer(40), 1).is_none(),
            "the budget is full"
        );
        drop(smalls);
        drop(second);
        assert_eq!(budget.held(), 40 * MIB);
        // One peer: at most one maximal closure at once.
        let maximal = budget.try_reserve(peer(4), AUTHORITY_PEER_SHARE_BYTES);
        assert!(maximal.is_none(), "40 + 64 MiB is past the large lane");
        drop(first);
        let maximal = budget
            .try_reserve(peer(4), AUTHORITY_PEER_SHARE_BYTES)
            .expect("a maximal closure fits an empty budget");
        assert!(
            budget.try_reserve(peer(4), 1).is_none(),
            "the peer's share is spent"
        );
        let other = budget
            .try_reserve(peer(5), 1)
            .expect("another peer still fits");
        drop((maximal, other));
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.peak(), AUTHORITY_RECEPTION_BUDGET_BYTES);
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_reservation_takes_room_released_within_its_wait() {
        let budget = AuthorityReceptionBudget::default();
        // The large lane, held by two peers.
        let maximal = budget
            .try_reserve(peer(1), AUTHORITY_PEER_SHARE_BYTES)
            .expect("a maximal closure");
        let rest = budget
            .try_reserve(peer(4), LARGE_LANE - AUTHORITY_PEER_SHARE_BYTES)
            .expect("the rest of the large lane");
        let release = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            drop(maximal);
        };
        let (waited, ()) = tokio::join!(
            budget.reserve(peer(2), 10 * MIB, AUTHORITY_BUDGET_WAIT),
            release
        );
        assert!(waited.is_some(), "the release came within the wait");

        let started = tokio::time::Instant::now();
        let refused = budget
            .reserve(peer(3), AUTHORITY_PEER_SHARE_BYTES, AUTHORITY_BUDGET_WAIT)
            .await;
        assert!(refused.is_none(), "no release came");
        assert_eq!(started.elapsed(), AUTHORITY_BUDGET_WAIT);
        drop((rest, waited));
        assert_eq!(budget.held(), 0);
    }
}
