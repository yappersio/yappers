//! LOW-5 (TH-32): a protocol's stream total is its connections times their streams, so as many
//! answers of one protocol may run at once, and an endpoint needs no standing to start one:
//! sybil endpoints may hold every stream. Before TH-32 the total of one stream for most of these
//! protocols also bounded the work behind it. Now each answer takes one of its protocol's few
//! permits for its own work -- the local governance validated again, signature checks, store
//! reads and writes, decryption -- and holds it for that work alone, never across a network wait,
//! so those endpoints hold at most that much CPU and store work of each protocol; the rest wait
//! for a permit within their handler's deadline. The permits are per app: two apps of one process
//! (a test's devices) never wait for each other.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How many answers of one protocol do their own work at once.
pub(crate) const RESPONDER_WORK_PERMITS: usize = 2;

/// The inbound protocols whose answers any endpoint can start, and whose work runs before the
/// requester's standing is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResponderProtocol {
    FriendRequest,
    FriendPacket,
    DeviceCatalog,
    PeerGovernance,
    ProfilePhoto,
    AccountBackup,
    DmHistory,
    DmHistoryShare,
    StickerPack,
}

impl ResponderProtocol {
    const ALL: [Self; 9] = [
        Self::FriendRequest,
        Self::FriendPacket,
        Self::DeviceCatalog,
        Self::PeerGovernance,
        Self::ProfilePhoto,
        Self::AccountBackup,
        Self::DmHistory,
        Self::DmHistoryShare,
        Self::StickerPack,
    ];

    /// The protocol's permits: a friend packet keeps the five streams its protocol had in all
    /// before TH-32, as DMs from several friends arrive at once; the others keep
    /// [`RESPONDER_WORK_PERMITS`].
    const fn permits(self) -> usize {
        match self {
            Self::FriendPacket => hub_core::limits::ACCOUNT_DEVICE_NETWORK_CONCURRENCY,
            _ => RESPONDER_WORK_PERMITS,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// Each protocol's work permits ([`ResponderProtocol`]).
pub(crate) struct ResponderWork {
    permits: [Arc<Semaphore>; ResponderProtocol::ALL.len()],
}

impl Default for ResponderWork {
    fn default() -> Self {
        Self {
            permits: ResponderProtocol::ALL
                .map(|protocol| Arc::new(Semaphore::new(protocol.permits()))),
        }
    }
}

impl ResponderWork {
    /// Waits for one of `protocol`'s permits; `None` only once they are closed, which they
    /// never are.
    pub(crate) async fn admit(&self, protocol: ResponderProtocol) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.permits[protocol.index()])
            .acquire_owned()
            .await
            .ok()
    }

    /// Test-only: holds every permit of `protocol` until the returned permits drop.
    #[cfg(test)]
    pub(crate) fn hold_all_for_test(&self, protocol: ResponderProtocol) -> OwnedSemaphorePermit {
        let permits = &self.permits[protocol.index()];
        Arc::clone(permits)
            .try_acquire_many_owned(u32::try_from(protocol.permits()).unwrap())
            .expect("no work of the protocol runs")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// At most a protocol's permits of its answers work at once, a waiting one starts as one
    /// ends, and another protocol's answers never wait for them.
    #[tokio::test]
    async fn a_protocols_work_runs_within_its_own_permits() {
        let work = ResponderWork::default();
        for protocol in ResponderProtocol::ALL {
            let mut admitted = Vec::new();
            for _ in 0..protocol.permits() {
                admitted.push(work.admit(protocol).await.unwrap());
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(50), work.admit(protocol))
                    .await
                    .is_err(),
                "{protocol:?} admits no more work than its permits"
            );
            for other in ResponderProtocol::ALL
                .into_iter()
                .filter(|other| *other != protocol)
            {
                drop(work.admit(other).await.unwrap());
            }
            let waiting = work.admit(protocol);
            tokio::pin!(waiting);
            assert!(
                tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                    .await
                    .is_err()
            );
            admitted.pop();
            assert!(
                tokio::time::timeout(Duration::from_secs(5), waiting)
                    .await
                    .unwrap()
                    .is_some(),
                "{protocol:?} admits the next answer once one ends"
            );
        }
        assert_eq!(
            ResponderProtocol::PeerGovernance.permits(),
            RESPONDER_WORK_PERMITS
        );
    }
}
