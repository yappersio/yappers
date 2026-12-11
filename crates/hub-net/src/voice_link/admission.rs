//! BE-01: admission of an inbound voice link before its handshake.
//!
//! A peer that dials the voice link ALPN proves nothing until its handshake
//! does, so its connection is admitted first, with nothing allocated for it
//! yet: [`VoiceLinkCapacity::admit_inbound`] refuses it at once while the
//! device holds [`MAX_VOICE_LINKS`] links (`BUSY`) or while the pending links
//! fill their budget (code 0, "try again later"), and otherwise gives it one
//! of [`MAX_PENDING_VOICE_LINKS`] pending places as an [`InboundVoiceLink`].
//! Only then does the router queue it and the application answer it.
//!
//! ## Budget
//!
//! A device holds at most [`MAX_PENDING_VOICE_LINKS`] pending links, two of
//! them per endpoint. Peers its router does not know (R-NET-1: not its
//! account's devices, contacts or Space members) share
//! [`MAX_STRANGER_PENDING_VOICE_LINKS`] of them: two per source address, and
//! half for relayed links, which carry no address of their own. Endpoints
//! known only as members of the account's Spaces (NW-6: joining a public
//! Space is free) share [`MAX_MEMBER_PENDING_VOICE_LINKS`], one per endpoint,
//! so they never hold every place either. The rest is the reserve of the
//! account's own devices and contacts, so neither a flood of throwaway
//! identities nor of Space members keeps them out. 32 pending handshakes, each a round trip or
//! two, absorb a joining wave of a 75-person call on a forwarder, which
//! anyone the router refuses dials again after its backoff.
//!
//! ## Deadline
//!
//! A pending link must finish an authorized handshake within
//! [`MEMBER_VOICE_LINK_DEADLINE`] of its admission, a stranger's within
//! [`STRANGER_VOICE_LINK_DEADLINE`]: waiting for its first stream and every
//! read and write of the handshake count against it. A link that misses it,
//! fails its handshake or is dropped unanswered closes its connection and
//! gives its place back. Only an authorized peer then takes a place among
//! the device's [`MAX_VOICE_LINKS`] links, and only an open link lets its
//! peer open video streams ([`super::VoiceLinkTransport::opened`]).

use std::{
    collections::BTreeMap,
    fmt,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hub_core::{ids::IrohEndpointId as CoreEndpointId, voice_link::VoiceLinkCloseReason};
use tokio::time::Instant;

use super::{
    MAX_VOICE_LINKS, VOICE_LINK_HANDSHAKE_TIMEOUT, VoiceLinkCapacity, transport::VoiceLinkTransport,
};
use crate::{AuthenticatedTransportPeer, PeerStanding};

/// Most inbound voice links one device holds between their admission and an
/// authorized handshake.
pub const MAX_PENDING_VOICE_LINKS: usize = 32;
/// Most of them from endpoints the device's router does not know.
pub const MAX_STRANGER_PENDING_VOICE_LINKS: usize = 8;
/// Most strangers' pending links that carry no source address: relayed
/// ones, which share their relay's address.
pub const MAX_RELAYED_STRANGER_PENDING_VOICE_LINKS: usize = 4;
/// Most strangers' pending links from one source address: fresh endpoint
/// keys cost nothing, so one host must not hold the strangers' share.
pub const MAX_STRANGER_PENDING_VOICE_LINKS_PER_ADDRESS: usize = 2;
/// Most pending links of one endpoint: its link and a retry of it.
pub const MAX_PENDING_VOICE_LINKS_PER_ENDPOINT: usize = 2;
/// NW-6: most pending links of endpoints known only as Space members, together.
pub const MAX_MEMBER_PENDING_VOICE_LINKS: usize = MAX_PENDING_VOICE_LINKS / 2;
/// NW-6: most pending links of one endpoint known only as a Space member.
pub const MAX_MEMBER_PENDING_VOICE_LINKS_PER_ENDPOINT: usize = 1;
/// How long a known peer's link may take from its admission to an
/// authorized handshake.
pub const MEMBER_VOICE_LINK_DEADLINE: Duration = VOICE_LINK_HANDSHAKE_TIMEOUT;
/// How long a stranger's link may take from its admission to an authorized
/// handshake.
pub const STRANGER_VOICE_LINK_DEADLINE: Duration = Duration::from_secs(5);

/// The application close code of a link refused because the pending links
/// fill their budget: zero, the code a dialer reads as "try again later", as
/// the router's own connection limits use it.
const PENDING_FULL_CLOSE_CODE: u32 = 0;
const PENDING_FULL_LABEL: &[u8] = b"voice link admissions busy";
const LINKS_FULL_LABEL: &[u8] = b"voice links full";
const UNANSWERED_LABEL: &[u8] = b"voice link not answered";

/// How many pending links a device holds, by what each counts against.
#[derive(Debug, Default)]
pub(super) struct PendingCounts {
    total: usize,
    members: usize,
    strangers: usize,
    relayed_strangers: usize,
    endpoints: BTreeMap<CoreEndpointId, usize>,
    addresses: BTreeMap<IpAddr, usize>,
}

/// What one pending link counts against beside the total and its endpoint's
/// share.
#[derive(Clone, Copy, Debug)]
enum PendingClass {
    /// One of the account's devices or a contact's.
    Known,
    /// Known only as a member of one of the account's Spaces (NW-6).
    Member,
    /// A stranger's direct link, by the address it came from.
    Stranger(IpAddr),
    /// A stranger's link with no source address: a relayed one.
    RelayedStranger,
}

impl PendingClass {
    const fn of(standing: PeerStanding, source: Option<IpAddr>) -> Self {
        match (standing, source) {
            (PeerStanding::Account, _) => Self::Known,
            (PeerStanding::SpaceMember, _) => Self::Member,
            (PeerStanding::Stranger, Some(address)) => Self::Stranger(address),
            (PeerStanding::Stranger, None) => Self::RelayedStranger,
        }
    }
}

impl PendingCounts {
    /// Takes one place for `endpoint` as `class`, unless a budget it counts
    /// against is full.
    fn take(&mut self, endpoint: CoreEndpointId, class: PendingClass) -> bool {
        let held = self.endpoints.get(&endpoint).copied().unwrap_or(0);
        if self.total >= MAX_PENDING_VOICE_LINKS || held >= MAX_PENDING_VOICE_LINKS_PER_ENDPOINT {
            return false;
        }
        if matches!(class, PendingClass::Member)
            && (self.members >= MAX_MEMBER_PENDING_VOICE_LINKS
                || held >= MAX_MEMBER_PENDING_VOICE_LINKS_PER_ENDPOINT)
        {
            return false;
        }
        let stranger_full = match class {
            PendingClass::Known | PendingClass::Member => false,
            PendingClass::Stranger(address) => {
                self.addresses.get(&address).copied().unwrap_or(0)
                    >= MAX_STRANGER_PENDING_VOICE_LINKS_PER_ADDRESS
            }
            PendingClass::RelayedStranger => {
                self.relayed_strangers >= MAX_RELAYED_STRANGER_PENDING_VOICE_LINKS
            }
        };
        if stranger_full
            || (matches!(
                class,
                PendingClass::Stranger(_) | PendingClass::RelayedStranger
            ) && self.strangers >= MAX_STRANGER_PENDING_VOICE_LINKS)
        {
            return false;
        }
        match class {
            PendingClass::Known => {}
            PendingClass::Member => self.members += 1,
            PendingClass::Stranger(address) => {
                self.strangers += 1;
                *self.addresses.entry(address).or_default() += 1;
            }
            PendingClass::RelayedStranger => {
                self.strangers += 1;
                self.relayed_strangers += 1;
            }
        }
        self.total += 1;
        self.endpoints.insert(endpoint, held + 1);
        true
    }

    fn give_back(&mut self, endpoint: CoreEndpointId, class: PendingClass) {
        self.total -= 1;
        release(&mut self.endpoints, endpoint);
        match class {
            PendingClass::Known => {}
            PendingClass::Member => self.members -= 1,
            PendingClass::Stranger(address) => {
                self.strangers -= 1;
                release(&mut self.addresses, address);
            }
            PendingClass::RelayedStranger => {
                self.strangers -= 1;
                self.relayed_strangers -= 1;
            }
        }
    }

    pub(super) const fn total(&self) -> usize {
        self.total
    }
}

/// Gives back one held place of `key`, forgetting it at zero.
fn release<K: Ord>(held: &mut BTreeMap<K, usize>, key: K) {
    if let Some(count) = held.get_mut(&key) {
        *count -= 1;
        if *count == 0 {
            held.remove(&key);
        }
    }
}

pub(super) fn lock(counts: &Mutex<PendingCounts>) -> MutexGuard<'_, PendingCounts> {
    counts.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One pending link's place, given back when it is dropped.
struct PendingPermit {
    counts: Arc<Mutex<PendingCounts>>,
    endpoint: CoreEndpointId,
    class: PendingClass,
}

impl PendingPermit {
    fn take(
        counts: &Arc<Mutex<PendingCounts>>,
        endpoint: CoreEndpointId,
        class: PendingClass,
    ) -> Option<Self> {
        lock(counts).take(endpoint, class).then(|| Self {
            counts: Arc::clone(counts),
            endpoint,
            class,
        })
    }
}

impl Drop for PendingPermit {
    fn drop(&mut self) {
        lock(&self.counts).give_back(self.endpoint, self.class);
    }
}

impl VoiceLinkCapacity {
    /// Inbound links admitted and not yet open: waiting in the router's
    /// queue or in their handshake.
    #[must_use]
    pub fn pending(&self) -> usize {
        lock(&self.pending).total()
    }

    /// Admits an inbound connection before anything else is done for it (see
    /// the module doc), by how the device's router knows its endpoint.
    /// A refused connection is closed here, `BUSY` while the device holds its
    /// most links, and `None` comes back.
    #[must_use]
    pub fn admit_inbound(
        &self,
        transport: Arc<dyn VoiceLinkTransport>,
        standing: PeerStanding,
    ) -> Option<InboundVoiceLink> {
        if self.held() >= MAX_VOICE_LINKS {
            transport.close(
                u32::from(VoiceLinkCloseReason::BUSY.code()),
                LINKS_FULL_LABEL,
            );
            return None;
        }
        let class = PendingClass::of(standing, transport.source_ip());
        let Some(permit) =
            PendingPermit::take(&self.pending, transport.remote().endpoint_id(), class)
        else {
            transport.close(PENDING_FULL_CLOSE_CODE, PENDING_FULL_LABEL);
            return None;
        };
        let deadline = if matches!(class, PendingClass::Known | PendingClass::Member) {
            MEMBER_VOICE_LINK_DEADLINE
        } else {
            STRANGER_VOICE_LINK_DEADLINE
        };
        Some(InboundVoiceLink {
            transport,
            capacity: self.clone(),
            deadline: Instant::now() + deadline,
            permit: Some(permit),
        })
    }
}

/// One inbound voice link its device admitted ([`VoiceLinkCapacity::admit_inbound`]),
/// for [`super::accept_voice_link`] to answer by its deadline. Dropped before
/// its handshake succeeded, it closes its connection and gives its pending
/// place back.
pub struct InboundVoiceLink {
    transport: Arc<dyn VoiceLinkTransport>,
    capacity: VoiceLinkCapacity,
    deadline: Instant,
    /// Held until the handshake succeeds.
    permit: Option<PendingPermit>,
}

impl fmt::Debug for InboundVoiceLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InboundVoiceLink")
            .field("remote", &self.transport.remote())
            .field("deadline", &self.deadline)
            .field("established", &self.permit.is_none())
            .finish_non_exhaustive()
    }
}

impl InboundVoiceLink {
    /// The peer, as its connection authenticated it.
    #[must_use]
    pub fn remote(&self) -> AuthenticatedTransportPeer {
        self.transport.remote()
    }

    /// When an authorized handshake must have finished.
    #[must_use]
    pub const fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(super) fn transport(&self) -> Arc<dyn VoiceLinkTransport> {
        Arc::clone(&self.transport)
    }

    pub(super) const fn capacity(&self) -> &VoiceLinkCapacity {
        &self.capacity
    }

    /// The handshake succeeded: the pending place goes back, and dropping
    /// this no longer closes the connection, which the open link holds.
    pub(super) fn established(&mut self) {
        self.permit = None;
    }
}

impl Drop for InboundVoiceLink {
    fn drop(&mut self) {
        if self.permit.is_some() {
            self.transport.close(
                u32::from(VoiceLinkCloseReason::DONE.code()),
                UNANSWERED_LABEL,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(marker: u8) -> CoreEndpointId {
        CoreEndpointId::from_bytes([marker; 32])
    }

    fn address(marker: u8) -> IpAddr {
        IpAddr::from([203, 0, 113, marker])
    }

    fn take(
        counts: &Arc<Mutex<PendingCounts>>,
        marker: u8,
        known: bool,
        source: Option<IpAddr>,
    ) -> Option<PendingPermit> {
        let standing = if known {
            PeerStanding::Account
        } else {
            PeerStanding::Stranger
        };
        PendingPermit::take(counts, endpoint(marker), PendingClass::of(standing, source))
    }

    fn take_member(counts: &Arc<Mutex<PendingCounts>>, marker: u8) -> Option<PendingPermit> {
        PendingPermit::take(
            counts,
            endpoint(marker),
            PendingClass::of(PeerStanding::SpaceMember, None),
        )
    }

    /// NW-6: endpoints known only as Space members -- joining a public Space is free -- keep
    /// to their own share, one place each, so the account's devices, contacts and strangers
    /// still find places.
    #[test]
    fn space_member_endpoints_never_hold_every_pending_place() {
        let counts = Arc::default();
        let mut held = Vec::new();
        for marker in 1..=MAX_PENDING_VOICE_LINKS as u8 {
            held.extend(take_member(&counts, marker));
            held.extend(take_member(&counts, marker));
        }
        assert_eq!(held.len(), MAX_MEMBER_PENDING_VOICE_LINKS);
        assert!(
            take(&counts, 100, true, None).is_some(),
            "a contact gets in"
        );
        assert!(
            take(&counts, 101, false, Some(address(9))).is_some(),
            "a stranger keeps its share"
        );
        drop(held.pop());
        assert!(take_member(&counts, 200).is_some());
    }

    fn is_empty(counts: &Arc<Mutex<PendingCounts>>) -> bool {
        let counts = lock(counts);
        counts.total == 0
            && counts.members == 0
            && counts.strangers == 0
            && counts.relayed_strangers == 0
            && counts.endpoints.is_empty()
            && counts.addresses.is_empty()
    }

    #[test]
    fn one_endpoint_holds_at_most_two_pending_links_whatever_others_hold() {
        let counts = Arc::default();
        let first = take(&counts, 1, true, None).unwrap();
        let second = take(&counts, 1, false, Some(address(1))).unwrap();
        assert!(take(&counts, 1, true, None).is_none());
        let other = take(&counts, 2, false, None).unwrap();
        drop(first);
        let again = take(&counts, 1, true, None).unwrap();
        drop((second, other, again));
        assert!(is_empty(&counts));
    }

    /// Strangers keep to their share, members keep the rest, and nobody
    /// passes the total.
    #[test]
    fn strangers_keep_to_their_share_and_members_keep_the_rest() {
        let counts = Arc::default();
        let mut held = Vec::new();
        for marker in 1..=MAX_STRANGER_PENDING_VOICE_LINKS as u8 {
            held.push(take(&counts, marker, false, Some(address(marker))).unwrap());
        }
        assert!(take(&counts, 100, false, Some(address(100))).is_none());
        let members = MAX_PENDING_VOICE_LINKS - MAX_STRANGER_PENDING_VOICE_LINKS;
        for marker in 0..members as u8 {
            held.push(take(&counts, 120 + marker, true, Some(address(1))).unwrap());
        }
        assert!(take(&counts, 200, true, None).is_none());
        drop(held.pop());
        assert!(take(&counts, 200, true, None).is_some());
        drop(held);
        assert!(is_empty(&counts));
    }

    /// One host holds at most two stranger places with fresh keys; other
    /// hosts, relayed strangers and members still get in.
    #[test]
    fn one_address_holds_at_most_two_stranger_places() {
        let counts = Arc::default();
        let host = Some(address(7));
        let first = take(&counts, 1, false, host).unwrap();
        let second = take(&counts, 2, false, host).unwrap();
        assert!(take(&counts, 3, false, host).is_none());
        let elsewhere = take(&counts, 4, false, Some(address(9))).unwrap();
        let relayed = take(&counts, 5, false, None).unwrap();
        let member = take(&counts, 6, true, host).unwrap();
        drop(first);
        let again = take(&counts, 3, false, host).unwrap();
        drop((second, elsewhere, relayed, member, again));
        assert!(is_empty(&counts));
    }

    /// Relayed strangers share their relay's address, so together they keep
    /// at most half the strangers' share.
    #[test]
    fn relayed_strangers_keep_to_half_the_strangers_share() {
        let counts = Arc::default();
        let mut held = Vec::new();
        for marker in 1..=MAX_RELAYED_STRANGER_PENDING_VOICE_LINKS as u8 {
            held.push(take(&counts, marker, false, None).unwrap());
        }
        assert!(take(&counts, 40, false, None).is_none());
        let direct = MAX_STRANGER_PENDING_VOICE_LINKS - MAX_RELAYED_STRANGER_PENDING_VOICE_LINKS;
        for marker in 0..direct as u8 {
            held.push(take(&counts, 50 + marker, false, Some(address(50 + marker))).unwrap());
        }
        assert!(take(&counts, 41, false, Some(address(41))).is_none());
        held.push(take(&counts, 42, true, None).unwrap());
        drop(held.remove(0));
        assert!(take(&counts, 40, false, None).is_some());
        drop(held);
        assert!(is_empty(&counts));
    }
}
