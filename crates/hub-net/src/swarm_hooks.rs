//! Test-only network faults for the bot swarm's fault schedule
//! (`apps/yappers-swarm`, audit assurance item AS-2), compiled only with the
//! `swarm-hooks` feature, which no shipped build enables. Every switch is
//! process-wide (one bot is one process) and off until the swarm turns it
//! on, so a build with the feature behaves as one without until then.
//!
//! - A deny set of remote endpoint ids ([`DenyHook`], installed on every
//!   endpoint [`crate::endpoint::EndpointConfig::bind`] binds): a dial to
//!   one is refused before any packet is sent, a connection with one,
//!   either direction, is closed once its handshake names the peer, and the
//!   connections already open with one when the set changes are closed.
//!   Both sides of a partition set the other side's endpoints, so neither
//!   reaches the other by any path, relays included.
//! - Duplicated sends: every friend packet this process sends successfully
//!   is sent once more on a fresh exchange
//!   (`protocols::friend_packet::FriendPacketClient::send`), and hub-app
//!   writes every gossip and ops frame twice; the receivers must show each
//!   item once.
//! - A delay before every such send.

use std::{
    collections::BTreeSet,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use iroh::{
    EndpointAddr, EndpointId,
    endpoint::{
        AfterHandshakeOutcome, BeforeConnectOutcome, Connection, EndpointHooks, VarInt,
        WeakConnectionHandle,
    },
};

/// The close code of a connection the deny set refuses: no ALPN refusal, so
/// the peer records nothing about the protocol.
const PARTITION_CLOSE: u32 = 0x5717;

static DENIED: Mutex<BTreeSet<[u8; 32]>> = Mutex::new(BTreeSet::new());
/// Every connection the hook accepted, by remote endpoint, so a partition
/// can cut the ones open before it (weak: they close when the app drops
/// them, as without the hook).
static LIVE: Mutex<Vec<([u8; 32], WeakConnectionHandle)>> = Mutex::new(Vec::new());
static DUPLICATE_SENDS: AtomicBool = AtomicBool::new(false);
static DELAY_MS: AtomicU64 = AtomicU64::new(0);
static REFUSED_DIALS: AtomicU64 = AtomicU64::new(0);
static REFUSED_CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static DUPLICATED: AtomicU64 = AtomicU64::new(0);
static DELAYED: AtomicU64 = AtomicU64::new(0);

/// What the switches did so far in this process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkFaultCounters {
    pub refused_dials: u64,
    pub refused_connections: u64,
    pub duplicated_sends: u64,
    pub delayed_sends: u64,
}

/// Replaces the deny set with `endpoints` and closes the open connections
/// with them; empty heals the partition.
pub fn set_denied(endpoints: impl IntoIterator<Item = [u8; 32]>) {
    let denied: BTreeSet<[u8; 32]> = endpoints.into_iter().collect();
    *DENIED.lock().unwrap_or_else(PoisonError::into_inner) = denied.clone();
    let live = std::mem::take(&mut *LIVE.lock().unwrap_or_else(PoisonError::into_inner));
    let mut kept = Vec::with_capacity(live.len());
    for (id, handle) in live {
        let Some(connection) = handle.upgrade() else {
            continue;
        };
        if denied.contains(&id) {
            REFUSED_CONNECTIONS.fetch_add(1, Ordering::AcqRel);
            connection.close(VarInt::from_u32(PARTITION_CLOSE), b"swarm partition");
        } else {
            kept.push((id, handle));
        }
    }
    LIVE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
}

/// Keeps a weak handle on an accepted connection; drops the closed ones
/// now and then so the list stays the size of the open connections.
fn remember(connection: &Connection) {
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if live.len() >= 256 {
        live.retain(|(_, handle)| handle.upgrade().is_some());
    }
    live.push((*connection.remote_id().as_bytes(), connection.weak_handle()));
}

/// Turns duplicated sends on or off, and sets the delay before each send.
pub fn set_send_faults(duplicate: bool, delay_ms: u64) {
    DUPLICATE_SENDS.store(duplicate, Ordering::Release);
    DELAY_MS.store(delay_ms, Ordering::Release);
}

#[must_use]
pub fn counters() -> NetworkFaultCounters {
    NetworkFaultCounters {
        refused_dials: REFUSED_DIALS.load(Ordering::Acquire),
        refused_connections: REFUSED_CONNECTIONS.load(Ordering::Acquire),
        duplicated_sends: DUPLICATED.load(Ordering::Acquire),
        delayed_sends: DELAYED.load(Ordering::Acquire),
    }
}

fn denied(id: EndpointId) -> bool {
    DENIED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(id.as_bytes())
}

/// Whether each successful send goes out a second time; counts it.
pub fn duplicate_this_send() -> bool {
    let duplicate = DUPLICATE_SENDS.load(Ordering::Acquire);
    if duplicate {
        DUPLICATED.fetch_add(1, Ordering::AcqRel);
    }
    duplicate
}

/// Waits the configured delay before a send, if any.
pub async fn delay_send() {
    let delay = DELAY_MS.load(Ordering::Acquire);
    if delay > 0 {
        DELAYED.fetch_add(1, Ordering::AcqRel);
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}

/// Refuses dials to, and connections with, a denied endpoint.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DenyHook;

impl EndpointHooks for DenyHook {
    async fn before_connect<'a>(
        &'a self,
        remote_addr: &'a EndpointAddr,
        _alpn: &'a [u8],
    ) -> BeforeConnectOutcome {
        if denied(remote_addr.id) {
            REFUSED_DIALS.fetch_add(1, Ordering::AcqRel);
            BeforeConnectOutcome::Reject
        } else {
            BeforeConnectOutcome::Accept
        }
    }

    async fn after_handshake<'a>(&'a self, connection: &'a Connection) -> AfterHandshakeOutcome {
        if denied(connection.remote_id()) {
            REFUSED_CONNECTIONS.fetch_add(1, Ordering::AcqRel);
            AfterHandshakeOutcome::Reject {
                error_code: VarInt::from_u32(PARTITION_CLOSE),
                reason: b"swarm partition".to_vec(),
            }
        } else {
            remember(connection);
            AfterHandshakeOutcome::Accept
        }
    }
}
