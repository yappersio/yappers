use std::{
    collections::{HashMap, HashSet},
    future::Future,
    net::IpAddr,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use hub_core::{
    ALPN_ACCOUNT_BACKUP, ALPN_DEVICE_CATALOG, ALPN_DEVICE_SYNC, ALPN_DM_HISTORY,
    ALPN_DM_HISTORY_SHARE, ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_LIVE_AUDIO, ALPN_MAILBOX,
    ALPN_MANIFEST_REFRESH, ALPN_PAIRING, ALPN_PEER_GOVERNANCE, ALPN_PROFILE_PHOTO,
    ALPN_ROOM_SCOPED_PREVIEW, ALPN_ROOM_SCOPED_SESSION, ALPN_VOICE_LINK,
};
use iroh::{
    Endpoint,
    endpoint::{Accepting, Connection, IncomingAddr},
    protocol::{DynProtocolHandler, IncomingFilterOutcome, ProtocolHandler, Router, RouterBuilder},
};
use tokio::time::timeout;

use crate::{
    AuthorityTransferResources, BlobProtocol, HubConnection, HubConnectionEvent,
    HubConnectionEvents, ProtocolResourceError, ProtocolRuntime,
    voice_link::IrohVoiceLinkAcceptHandler,
};

mod lan_answers;

use lan_answers::LanAnswers;

const HANDSHAKE_ADMISSION_WINDOW: Duration = Duration::from_secs(1);
// The device default: a device's router answers its own peers.
const VALIDATED_HANDSHAKES_PER_WINDOW: usize = 16;
// Direct peers behind one NAT (and hermetic multi-process clients on loopback)
// share an IP load-shedding key. Reserve global capacity for other sources,
// while allowing one legitimate source to fan out across Hub's independent
// account, content and scoped room protocols without deterministic starvation.
const VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES: usize = 4;
const VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW: usize =
    VALIDATED_HANDSHAKES_PER_WINDOW - VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES;
// Direct attempts whose source address QUIC has not validated yet (a forged
// source costs an attacker nothing) have a budget of their own, so they can
// never use up the validated one. Past it, from one host past its share, or
// while validated handshakes crowd the window, they get a stateless Retry: a
// real client answers it with a validated attempt, a forged source never does.
const UNVALIDATED_HANDSHAKES_PER_WINDOW: usize = 16;
const UNVALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW: usize = 4;
// A relayed stranger is keyed by its endpoint id, which costs nothing to
// mint: one id gets a small share, so a few throwaway ids cannot fill the
// strangers' budget on their own.
const RELAYED_STRANGER_HANDSHAKES_PER_SOURCE_PER_WINDOW: usize = 4;
// Known peers (R-NET-1: the account's other devices, its contacts and its
// Space members, as the router's owner names them) have a budget of their
// own, which strangers never touch. One known endpoint or address keeps a
// share of it.
const KNOWN_HANDSHAKES_PER_WINDOW: usize = 48;
const KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW: usize = 24;
// 0.0.3 review A3: peers known only as Space members have a budget of their own beside the
// account's (its devices and contacts), so a Space-member sybil never spends what friends and
// own devices need. Past it, a member falls back to the validated strangers' budget.
const SPACE_MEMBER_HANDSHAKES_PER_WINDOW: usize = 16;
const SPACE_MEMBER_HANDSHAKES_PER_SOURCE_PER_WINDOW: usize = 8;
// How long the direct address a known peer last connected from counts as
// known, and how many such addresses a router keeps.
const KNOWN_PEER_ADDRESS_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_KNOWN_PEER_ADDRESSES: usize = 256;
// The application close code of an inbound connection a router ends itself:
// past its protocol's connection limits, or after its handler failed. Zero,
// the code dialers read as "try again later" (a nonzero code is a protocol's
// own refusal); the close reason says which.
const INBOUND_ENDED_CLOSE_CODE: u32 = 0;
/// The close reason of a connection refused at a protocol's inbound limits,
/// before any request was read: a client may dial again shortly.
pub(crate) const INBOUND_LIMIT_REASON: &[u8] = b"inbound connection limit";
// How long the TLS accept of a raw protocol (the scoped room session and its
// join preview, blobs, voice links) may take once its ALPN is known, as a
// bounded protocol's handshake may: a dialer that never completes it, or
// keeps it alive without completing it, holds the accept no longer.
const RAW_PROTOCOL_ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);

/// How many new QUIC handshakes a router admits per one-second window, in
/// total and per source (a direct IP address, or the relayed sender's
/// endpoint id). Known peers ([`KnownPeerEndpoints`]), validated strangers
/// (an address QUIC validated, or a relayed sender) and unvalidated direct
/// attempts have separate budgets. A validated attempt past its budget is
/// refused at once; an unvalidated one gets a stateless Retry past its
/// budget, or while validated strangers fill half of theirs. An attempt from
/// the loopback address is never shed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandshakeAdmissionPolicy {
    known_per_window: usize,
    known_per_source: usize,
    member_per_window: usize,
    member_per_source: usize,
    validated_per_window: usize,
    validated_per_source: usize,
    relayed_per_source: usize,
    unvalidated_per_window: usize,
    unvalidated_per_source: usize,
}

impl HandshakeAdmissionPolicy {
    /// A device's router, which [`HubRouterBuilder::new`] uses.
    pub const DEVICE: Self = Self {
        known_per_window: KNOWN_HANDSHAKES_PER_WINDOW,
        known_per_source: KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW,
        member_per_window: SPACE_MEMBER_HANDSHAKES_PER_WINDOW,
        member_per_source: SPACE_MEMBER_HANDSHAKES_PER_SOURCE_PER_WINDOW,
        validated_per_window: VALIDATED_HANDSHAKES_PER_WINDOW,
        validated_per_source: VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW,
        relayed_per_source: RELAYED_STRANGER_HANDSHAKES_PER_SOURCE_PER_WINDOW,
        unvalidated_per_window: UNVALIDATED_HANDSHAKES_PER_WINDOW,
        unvalidated_per_source: UNVALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW,
    };

    /// A hosted mailbox service, which every account naming it reconnects
    /// to: a large total, while one source keeps a device-sized share. It
    /// names no known peers.
    pub const MAILBOX_SERVICE: Self = Self {
        known_per_window: 2_048,
        known_per_source: 32,
        member_per_window: 2_048,
        member_per_source: 32,
        validated_per_window: 2_048,
        validated_per_source: 32,
        relayed_per_source: 32,
        unvalidated_per_window: 1_024,
        unvalidated_per_source: 8,
    };

    const fn validated_pressure_threshold(self) -> usize {
        self.validated_per_window / 2
    }
}

/// Who a [`KnownPeerEndpoints`] set was named by: each owner replaces only
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KnownPeerGroup {
    /// The account's other devices and its contacts' devices.
    Account,
    /// The devices of the account's Space members.
    Spaces,
}

/// The endpoints a router's owner knows (R-NET-1), which its handshake
/// admission gives a budget strangers cannot use up: a relayed attempt by
/// its sender's endpoint id, a direct one by the address a known endpoint
/// last connected from over a direct path. A load-shedding hint only: it
/// establishes no authority, which every protocol still checks.
#[derive(Clone, Debug, Default)]
pub struct KnownPeerEndpoints {
    state: Arc<RwLock<KnownPeerState>>,
}

#[derive(Debug, Default)]
struct KnownPeerState {
    groups: HashMap<KnownPeerGroup, HashSet<iroh::EndpointId>>,
    /// The direct addresses known endpoints connected from, by when.
    addresses: HashMap<IpAddr, (iroh::EndpointId, Instant)>,
}

impl KnownPeerState {
    fn contains(&self, endpoint: &iroh::EndpointId) -> bool {
        self.groups.values().any(|group| group.contains(endpoint))
    }
}

impl KnownPeerEndpoints {
    /// Applies one owner's endpoint delta without replacing its unchanged peers.
    pub fn update(
        &self,
        group: KnownPeerGroup,
        removed: impl IntoIterator<Item = iroh::EndpointId>,
        added: impl IntoIterator<Item = iroh::EndpointId>,
    ) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let endpoints = state.groups.entry(group).or_default();
        let mut removed_any = false;
        for endpoint in removed {
            endpoints.remove(&endpoint);
            removed_any = true;
        }
        endpoints.extend(added);
        if !removed_any {
            return;
        }
        let KnownPeerState { groups, addresses } = &mut *state;
        addresses.retain(|_, (endpoint, _)| groups.values().any(|group| group.contains(endpoint)));
    }

    /// Replaces the endpoints `group` names, forgetting the addresses of
    /// endpoints no group names any more.
    pub fn replace(
        &self,
        group: KnownPeerGroup,
        endpoints: impl IntoIterator<Item = iroh::EndpointId>,
    ) {
        let endpoints = endpoints.into_iter().collect::<HashSet<_>>();
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|error| error.into_inner());
        state.groups.insert(group, endpoints);
        let KnownPeerState { groups, addresses } = &mut *state;
        addresses.retain(|_, (endpoint, _)| groups.values().any(|group| group.contains(endpoint)));
    }

    #[must_use]
    pub fn contains(&self, endpoint: &iroh::EndpointId) -> bool {
        self.state
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .contains(endpoint)
    }

    /// How `endpoint` is known: through the account (its devices, its
    /// contacts), only as a Space member, or not at all.
    #[must_use]
    pub fn standing(&self, endpoint: &iroh::EndpointId) -> crate::PeerStanding {
        let state = self.state.read().unwrap_or_else(|error| error.into_inner());
        let named = |group| {
            state
                .groups
                .get(&group)
                .is_some_and(|endpoints| endpoints.contains(endpoint))
        };
        if named(KnownPeerGroup::Account) {
            crate::PeerStanding::Account
        } else if named(KnownPeerGroup::Spaces) {
            crate::PeerStanding::SpaceMember
        } else {
            crate::PeerStanding::Stranger
        }
    }

    /// Whether a known peer connected from `ip` lately (tests).
    #[cfg(test)]
    fn knows_address(&self, ip: IpAddr, now: Instant) -> bool {
        self.address_standing(ip, now) != crate::PeerStanding::Stranger
    }

    /// How the peer that lately connected from `ip` is known ([`Self::standing`]); a stranger
    /// when no known peer did within [`KNOWN_PEER_ADDRESS_TTL`].
    fn address_standing(&self, ip: IpAddr, now: Instant) -> crate::PeerStanding {
        let endpoint = self
            .state
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .addresses
            .get(&ip)
            .filter(|(_, seen)| now.saturating_duration_since(*seen) < KNOWN_PEER_ADDRESS_TTL)
            .map(|(endpoint, _)| *endpoint);
        endpoint.map_or(crate::PeerStanding::Stranger, |endpoint| {
            self.standing(&endpoint)
        })
    }

    /// Notes that `endpoint` connected from `ip` over a direct path at `now`,
    /// if it is known. A full table first drops expired addresses, and a
    /// table still full keeps what it holds.
    fn note_direct_connection(&self, endpoint: iroh::EndpointId, ip: IpAddr, now: Instant) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|error| error.into_inner());
        if !state.contains(&endpoint) {
            return;
        }
        if !state.addresses.contains_key(&ip) && state.addresses.len() >= MAX_KNOWN_PEER_ADDRESSES {
            state.addresses.retain(|_, (_, seen)| {
                now.saturating_duration_since(*seen) < KNOWN_PEER_ADDRESS_TTL
            });
            if state.addresses.len() >= MAX_KNOWN_PEER_ADDRESSES {
                return;
            }
        }
        state.addresses.insert(ip, (endpoint, now));
    }
}

/// Versioned protocols owned by the Hub application.
///
/// The retired legacy room protocols (room live, sync, join, bootstrap,
/// sibling bootstrap, terminal governance and its acceptance, and Space blob
/// preflight) and the unpaged account recovery `/1` have no variant; their
/// ALPNs stay reserved and are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HubProtocol {
    FriendRequest,
    FriendPacket,
    DeviceSync,
    DmHistory,
    /// #182: an approved DM-history share from a friend's device.
    DmHistoryShare,
    Pairing,
    Mailbox,
    DeviceCatalog,
    PeerGovernance,
    ManifestRefresh,
    LiveAudio,
    AccountRecoveryPaged,
    FriendRecovery,
    RestoreRendezvous,
    ProfilePhoto,
    AccountBackup,
    /// Stickers: public sticker pack items by hash, from any holder.
    StickerPack,
    /// Bots: the card preview and the signed add request.
    BotAdd,
    /// Link previews: a hosted mailbox's preview service. A device router never serves it.
    LinkPreview,
}

impl HubProtocol {
    /// Every Hub protocol.
    pub const ALL: [Self; 19] = [
        Self::FriendRequest,
        Self::FriendPacket,
        Self::DeviceSync,
        Self::DmHistory,
        Self::DmHistoryShare,
        Self::Pairing,
        Self::Mailbox,
        Self::DeviceCatalog,
        Self::PeerGovernance,
        Self::ManifestRefresh,
        Self::LiveAudio,
        Self::AccountRecoveryPaged,
        Self::FriendRecovery,
        Self::RestoreRendezvous,
        Self::ProfilePhoto,
        Self::AccountBackup,
        Self::StickerPack,
        Self::BotAdd,
        Self::LinkPreview,
    ];

    #[must_use]
    pub const fn alpn(self) -> &'static [u8] {
        match self {
            Self::FriendRequest => ALPN_FRIEND_REQUEST,
            Self::FriendPacket => ALPN_FRIEND_PACKET,
            Self::DeviceSync => ALPN_DEVICE_SYNC,
            Self::DmHistory => ALPN_DM_HISTORY,
            Self::DmHistoryShare => ALPN_DM_HISTORY_SHARE,
            Self::Pairing => ALPN_PAIRING,
            Self::Mailbox => ALPN_MAILBOX,
            Self::DeviceCatalog => ALPN_DEVICE_CATALOG,
            Self::PeerGovernance => ALPN_PEER_GOVERNANCE,
            Self::ManifestRefresh => ALPN_MANIFEST_REFRESH,
            Self::LiveAudio => ALPN_LIVE_AUDIO,
            Self::AccountRecoveryPaged => hub_core::ALPN_ACCOUNT_RECOVERY_PAGED,
            Self::FriendRecovery => hub_core::ALPN_FRIEND_RECOVERY,
            Self::RestoreRendezvous => hub_core::ALPN_RESTORE_RENDEZVOUS,
            Self::ProfilePhoto => ALPN_PROFILE_PHOTO,
            Self::AccountBackup => ALPN_ACCOUNT_BACKUP,
            Self::StickerPack => hub_core::ALPN_STICKER_PACK,
            Self::BotAdd => hub_core::ALPN_BOT_ADD,
            Self::LinkPreview => hub_core::ALPN_LINK_PREVIEW,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FriendRequest => "friend-request",
            Self::FriendPacket => "friend-packet",
            Self::DeviceSync => "device-sync",
            Self::DmHistory => "dm-history",
            Self::DmHistoryShare => "dm-history-share",
            Self::Pairing => "pairing",
            Self::Mailbox => "mailbox",
            Self::DeviceCatalog => "device-catalog",
            Self::PeerGovernance => "peer-governance",
            Self::ManifestRefresh => "manifest-refresh",
            Self::LiveAudio => "live-audio",
            Self::AccountRecoveryPaged => "account-recovery-paged",
            Self::FriendRecovery => "friend-recovery",
            Self::RestoreRendezvous => "restore-rendezvous",
            Self::ProfilePhoto => "profile-photo",
            Self::AccountBackup => "account-backup",
            Self::StickerPack => "sticker-pack",
            Self::BotAdd => "bot-add",
            Self::LinkPreview => "link-preview",
        }
    }
}

/// Restricts Iroh Router registration to known, versioned Hub protocols.
#[derive(Debug)]
pub struct HubRouterBuilder {
    inner: RouterBuilder,
    admission: Arc<Mutex<HandshakeAdmission>>,
    lan_answers: LanAnswers,
    local_endpoint_id: iroh::EndpointId,
    protocols: HashSet<HubProtocol>,
    blobs_registered: bool,
    raw_protocols: HashSet<&'static [u8]>,
    voice_link_registered: bool,
    decline_unserved: bool,
    connection_events: Option<HubConnectionEvents>,
    authority_transfer_resources: AuthorityTransferResources,
}

impl HubRouterBuilder {
    #[must_use]
    pub fn new(endpoint: Endpoint) -> Self {
        let admission = Arc::new(Mutex::new(HandshakeAdmission::new(
            Instant::now(),
            HandshakeAdmissionPolicy::DEVICE,
        )));
        let filter_admission = Arc::clone(&admission);
        let lan_answers = LanAnswers::default();
        let filter_lan_answers = lan_answers.clone();
        let local_endpoint_id = endpoint.id();
        Self {
            // A stateless Retry only for an unvalidated direct attempt under pressure: its token
            // is bound to the address an Initial came from, and iroh 1.3's multipath moves a
            // peer between the relay and a direct path while it connects -- a second
            // connection right after the first found a direct path failed with "invalid Retry
            // Token" when every attempt got one (device pairing on one LAN, 2026-09-30). A
            // relay path is never retried: the relay vouches for its sender.
            inner: Router::builder(endpoint).incoming_filter(Arc::new(move |incoming| {
                if filter_lan_answers.leaves_to_relay(Instant::now(), &incoming.remote_addr()) {
                    return IncomingFilterOutcome::Ignore;
                }
                let source = HandshakeSource::from_incoming(incoming);
                let validated = incoming.remote_addr_validated()
                    || !matches!(source, Some(HandshakeSource::Ip(_)));
                filter_outcome(
                    filter_admission
                        .lock()
                        .map(|mut admission| admission.decide_at(Instant::now(), source, validated))
                        .unwrap_or(HandshakeDecision::Refuse),
                )
            })),
            admission,
            lan_answers,
            local_endpoint_id,
            protocols: HashSet::new(),
            blobs_registered: false,
            raw_protocols: HashSet::new(),
            voice_link_registered: false,
            decline_unserved: false,
            connection_events: None,
            authority_transfer_resources: AuthorityTransferResources::default(),
        }
    }

    #[must_use]
    pub fn with_connection_events(mut self, connection_events: HubConnectionEvents) -> Self {
        self.connection_events = Some(connection_events);
        self
    }

    /// Replaces the device default handshake admission, for a router that
    /// serves many accounts (the hosted mailbox service).
    #[must_use]
    pub fn with_handshake_admission(self, policy: HandshakeAdmissionPolicy) -> Self {
        self.admission
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .policy = policy;
        self
    }

    /// Gives the endpoints in `known` their own handshake budget
    /// ([`KnownPeerEndpoints`]); the owner keeps the handle and replaces
    /// them as they change. A router without one treats every peer as a
    /// stranger.
    #[must_use]
    pub fn with_known_peers(self, known: KnownPeerEndpoints) -> Self {
        self.admission
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .known = known;
        self
    }

    /// Replaces router-wide retained-byte admission for inbound authority pages.
    #[must_use]
    pub fn with_authority_transfer_resources(
        mut self,
        authority_transfer_resources: AuthorityTransferResources,
    ) -> Self {
        self.authority_transfer_resources = authority_transfer_resources;
        self
    }

    fn accept(
        mut self,
        protocol: HubProtocol,
        handler: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> Result<Self, HubRouterBuildError> {
        if !self.protocols.insert(protocol) {
            return Err(HubRouterBuildError::DuplicateProtocol(protocol));
        }
        self.inner = self.inner.accept(protocol.alpn(), handler);
        Ok(self)
    }

    pub fn accept_handler(
        self,
        protocol: HubProtocol,
        handler: impl HubProtocolHandler,
    ) -> Result<Self, HubRouterBuildError> {
        let limits = crate::ProtocolLimits::for_protocol(protocol);
        self.accept_handler_with_limits(protocol, handler, limits)
    }

    /// Registers `handler` under inbound `limits` other than the protocol's
    /// defaults, which outbound dialers of the protocol keep.
    pub fn accept_handler_with_limits(
        self,
        protocol: HubProtocol,
        handler: impl HubProtocolHandler,
        limits: crate::ProtocolLimits,
    ) -> Result<Self, HubRouterBuildError> {
        let handler = BoundedProtocolHandler::new(protocol, handler, limits, &self);
        self.accept(protocol, handler)
    }

    fn notes_peer_speaks(
        &self,
        alpn: &'static [u8],
        inner: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> NotesPeerSpeaks {
        NotesPeerSpeaks {
            local_endpoint_id: self.local_endpoint_id,
            lan_answers: self.lan_answers.clone(),
            alpn,
            inner: inner.into(),
        }
    }

    pub fn accept_blob_protocol(
        mut self,
        handler: BlobProtocol,
    ) -> Result<Self, HubRouterBuildError> {
        if self.blobs_registered {
            return Err(HubRouterBuildError::DuplicateBlobProtocol);
        }
        // A2: the provider reads each peer's standing from the router's current known peers.
        let admission = Arc::clone(&self.admission);
        let handler = handler.with_peer_standing(Arc::new(move |peer: &iroh::EndpointId| {
            admission
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .known
                .standing(peer)
        }));
        let handler = self.notes_peer_speaks(iroh_blobs::ALPN, handler);
        self.inner = self.inner.accept(iroh_blobs::ALPN, handler);
        self.blobs_registered = true;
        Ok(self)
    }

    /// Registers a raw ALPN handler directly on the shared production
    /// router, bypassing the [`HubProtocol`] registry and
    /// [`BoundedProtocolHandler`]'s `HubConnection` wrapping entirely.
    /// For a protocol that already carries its own connection- and
    /// session-level admission (the scoped room session transport and,
    /// test round 1 T8, the join preview beside it, `hub-app`'s
    /// `scoped_room` module, each via
    /// [`crate::scoped_link::IrohScopedAcceptHandler::channel`]) and needs
    /// the bare Iroh connection rather than a resource-bounded
    /// `HubConnection`. One registration per ALPN, tracked independently of
    /// the [`HubProtocol`] set.
    pub fn accept_raw(
        mut self,
        alpn: &'static [u8],
        handler: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> Result<Self, HubRouterBuildError> {
        if !self.raw_protocols.insert(alpn) {
            return Err(HubRouterBuildError::DuplicateRawProtocol);
        }
        let handler = self.notes_peer_speaks(alpn, handler);
        self.inner = self.inner.accept(alpn, handler);
        Ok(self)
    }

    /// Registers the voice link ALPN (plan milestone M12) on the shared
    /// production router. Like [`Self::accept_raw`], it hands the handler the
    /// bare Iroh connection: a voice link lives as long as its participants
    /// stay in the channel, holds its own per-device link cap
    /// ([`crate::voice_link::VoiceLinkCapacity`]) and needs the connection's
    /// datagrams and path. BE-01: the handler admits each connection before
    /// anything is done for it, a peer the router's known peers do not name
    /// into the strangers' share. One registration per builder.
    pub fn accept_voice_link(
        mut self,
        handler: IrohVoiceLinkAcceptHandler,
    ) -> Result<Self, HubRouterBuildError> {
        if self.voice_link_registered {
            return Err(HubRouterBuildError::DuplicateVoiceLinkProtocol);
        }
        let handler = AdmittedVoiceLinks {
            inner: handler,
            admission: Arc::clone(&self.admission),
        };
        let handler = self.notes_peer_speaks(ALPN_VOICE_LINK, handler);
        self.inner = self.inner.accept(ALPN_VOICE_LINK, handler);
        self.voice_link_registered = true;
        Ok(self)
    }

    /// For a router that serves only part of the Hub protocols on a device's
    /// own long-lived endpoint key for a while -- a device being paired, an
    /// account being restored. Every other protocol this build knows is
    /// accepted and closed at once as not served now (code 0, "try again
    /// later"), instead of being refused in the TLS handshake: a refusal
    /// tells a dialer the peer's build lacks the protocol (forward-compat
    /// D7), and this device's build lacks none of them.
    #[must_use]
    pub const fn decline_unserved_protocols(mut self) -> Self {
        self.decline_unserved = true;
        self
    }

    pub fn spawn(mut self) -> Result<Router, HubRouterBuildError> {
        if self.protocols.is_empty()
            && !self.blobs_registered
            && self.raw_protocols.is_empty()
            && !self.voice_link_registered
        {
            return Err(HubRouterBuildError::EmptyRegistry);
        }
        if !self.decline_unserved {
            return Ok(self.inner.spawn());
        }
        let mut unserved: Vec<&'static [u8]> = HubProtocol::ALL
            .into_iter()
            .filter(|protocol| !self.protocols.contains(protocol))
            .map(HubProtocol::alpn)
            .collect();
        unserved.extend(
            [ALPN_ROOM_SCOPED_SESSION, ALPN_ROOM_SCOPED_PREVIEW]
                .into_iter()
                .filter(|alpn| !self.raw_protocols.contains(alpn)),
        );
        if !self.voice_link_registered {
            unserved.push(ALPN_VOICE_LINK);
        }
        if !self.blobs_registered {
            unserved.push(iroh_blobs::ALPN);
        }
        for alpn in unserved {
            self.inner = self.inner.accept(alpn, DeclineUnserved);
        }
        Ok(self.inner.spawn())
    }
}

/// Closes a connection on a protocol its router does not serve now, once the
/// handshake completed (see [`HubRouterBuilder::decline_unserved_protocols`]).
#[derive(Debug)]
struct DeclineUnserved;

impl ProtocolHandler for DeclineUnserved {
    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        connection.close(
            iroh::endpoint::VarInt::from_u32(INBOUND_ENDED_CLOSE_CODE),
            b"protocol not served now",
        );
        Ok(())
    }
}

/// The voice link ALPN's handler (BE-01): each connection is admitted by its
/// standing among the router's known peers (R-NET-1), read at that moment:
/// the account's own peers, Space members (NW-6: their own share) or
/// strangers.
#[derive(Debug)]
struct AdmittedVoiceLinks {
    inner: IrohVoiceLinkAcceptHandler,
    admission: Arc<Mutex<HandshakeAdmission>>,
}

impl ProtocolHandler for AdmittedVoiceLinks {
    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        let known = self
            .admission
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .known
            .clone();
        let standing = known.standing(&connection.remote_id());
        self.inner.accept_admitted(connection, standing).await;
        Ok(())
    }
}

/// A raw handler that first notes the peer speaks its ALPN (D7: an inbound
/// connection on it forgets this endpoint's refusals of that peer and ALPN),
/// and whose TLS accept ends within [`RAW_PROTOCOL_ACCEPT_TIMEOUT`].
#[derive(Debug)]
struct NotesPeerSpeaks {
    local_endpoint_id: iroh::EndpointId,
    lan_answers: LanAnswers,
    alpn: &'static [u8],
    inner: Box<dyn DynProtocolHandler>,
}

impl ProtocolHandler for NotesPeerSpeaks {
    async fn on_accepting(
        &self,
        accepting: Accepting,
    ) -> Result<Connection, iroh::protocol::AcceptError> {
        timeout(
            RAW_PROTOCOL_ACCEPT_TIMEOUT,
            self.lan_answers
                .learn_from(accepting.remote_addr(), self.inner.on_accepting(accepting)),
        )
        .await
        .map_err(|_| iroh::protocol::AcceptError::from_err(ProtocolResourceError::AcceptTimeout))?
    }

    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        crate::peer_protocol::note_peer_speaks_protocol(
            self.local_endpoint_id,
            connection.remote_id(),
            self.alpn,
        );
        self.inner.accept(connection).await
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

#[derive(Debug)]
struct BoundedProtocolHandler<H> {
    inner: H,
    local_endpoint_id: iroh::EndpointId,
    runtime: ProtocolRuntime,
    protocol: HubProtocol,
    connection_events: Option<HubConnectionEvents>,
    authority_transfer_resources: AuthorityTransferResources,
    /// The router's handshake admission, which learns the direct addresses
    /// known peers connect from.
    admission: Arc<Mutex<HandshakeAdmission>>,
    lan_answers: LanAnswers,
    /// The live connections that may have to give way, oldest first within their kind.
    yielding: Yielding,
}

/// Which connections compete for the same places: the standing, and the address of a direct one.
type YieldKind = (bool, Option<IpAddr>);

/// The live connections of a protocol whose oldest gives way
/// ([`crate::ProtocolLimits::oldest_gives_way`]).
#[derive(Clone, Debug, Default)]
struct Yielding(Arc<Mutex<YieldingState>>);

#[derive(Debug, Default)]
struct YieldingState {
    next: u64,
    kinds: HashMap<YieldKind, std::collections::BTreeMap<u64, (Instant, Connection)>>,
}

/// Forgets a connection when its handler ends.
struct YieldingGuard {
    yielding: Yielding,
    kind: YieldKind,
    place: u64,
}

impl Drop for YieldingGuard {
    fn drop(&mut self) {
        let mut state = self
            .yielding
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(kind) = state.kinds.get_mut(&self.kind) {
            kind.remove(&self.place);
            if kind.is_empty() {
                state.kinds.remove(&self.kind);
            }
        }
    }
}

impl Yielding {
    /// How long a connection keeps its place whoever asks: a sign-in is done by then.
    const SETTLED: Duration = Duration::from_secs(10);
    /// How long a newcomer waits for the place of the one that gives way.
    const WAIT: Duration = Duration::from_secs(1);

    fn enter(&self, kind: YieldKind, connection: Connection) -> YieldingGuard {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let place = state.next;
        state.next += 1;
        state
            .kinds
            .entry(kind)
            .or_default()
            .insert(place, (Instant::now(), connection));
        YieldingGuard {
            yielding: self.clone(),
            kind,
            place,
        }
    }

    /// Closes the oldest settled connection of `kind`; false when there is none.
    fn close_oldest(&self, kind: YieldKind) -> bool {
        let oldest = {
            let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
            let Some(connections) = state.kinds.get_mut(&kind) else {
                return false;
            };
            // Taken out here, so the next newcomer closes another one.
            match connections.first_key_value() {
                Some((_, (since, _))) if since.elapsed() >= Self::SETTLED => connections
                    .pop_first()
                    .map(|(_, (_, connection))| connection),
                _ => None,
            }
        };
        let Some(oldest) = oldest else {
            return false;
        };
        oldest.close(
            iroh::endpoint::VarInt::from_u32(INBOUND_ENDED_CLOSE_CODE),
            b"idle connection gave way",
        );
        true
    }
}

#[derive(Debug, thiserror::Error)]
#[error(
    "Hub {protocol:?} TLS acceptance at {local_endpoint_id} failed before application dispatch: {source}"
)]
struct ProtocolAcceptFailure {
    protocol: HubProtocol,
    local_endpoint_id: iroh::EndpointId,
    #[source]
    source: iroh::protocol::AcceptError,
}

impl<H> BoundedProtocolHandler<H> {
    fn new(
        protocol: HubProtocol,
        inner: H,
        limits: crate::ProtocolLimits,
        router: &HubRouterBuilder,
    ) -> Self {
        let local_endpoint_id = router.local_endpoint_id;
        let runtime = ProtocolRuntime::new(limits);
        #[cfg(feature = "swarm-hooks")]
        if protocol == HubProtocol::FriendPacket {
            crate::swarm_inbound::register(local_endpoint_id, runtime.clone());
        }
        Self {
            inner,
            local_endpoint_id,
            runtime,
            protocol,
            connection_events: router.connection_events.clone(),
            authority_transfer_resources: router.authority_transfer_resources.clone(),
            admission: Arc::clone(&router.admission),
            lan_answers: router.lan_answers.clone(),
            yielding: Yielding::default(),
        }
    }

    /// Admits a connection, in the place of the oldest of its kind when its share is full and
    /// the protocol says so.
    async fn admit(
        &self,
        endpoint_id: iroh::EndpointId,
        direct_ip: Option<IpAddr>,
        standing: crate::PeerStanding,
    ) -> Result<crate::resources::InboundConnectionPermit, ProtocolResourceError> {
        let acquire = || {
            self.runtime
                .try_acquire_inbound_connection_as(endpoint_id, direct_ip, standing)
        };
        let full = |result: &Result<_, ProtocolResourceError>| {
            matches!(
                result,
                Err(ProtocolResourceError::StrangerConnectionLimit
                    | ProtocolResourceError::SpaceMemberConnectionLimit)
            )
        };
        let mut result = acquire();
        if !full(&result)
            || !self.runtime.limits().oldest_gives_way
            || !self.yielding.close_oldest(yield_kind(standing, direct_ip))
        {
            return result;
        }
        let deadline = Instant::now() + Yielding::WAIT;
        while full(&result) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
            result = acquire();
        }
        result
    }
}

fn yield_kind(standing: crate::PeerStanding, direct_ip: Option<IpAddr>) -> YieldKind {
    (standing == crate::PeerStanding::SpaceMember, direct_ip)
}

impl<H: HubProtocolHandler> ProtocolHandler for BoundedProtocolHandler<H> {
    async fn on_accepting(
        &self,
        accepting: Accepting,
    ) -> Result<Connection, iroh::protocol::AcceptError> {
        let handshake = self
            .lan_answers
            .learn_from(accepting.remote_addr(), accepting);
        let result = timeout(self.runtime.limits().post_alpn_accept_timeout, handshake)
            .await
            .map_err(|_| {
                iroh::protocol::AcceptError::from_err(ProtocolResourceError::AcceptTimeout)
            })
            .and_then(|result| result.map_err(iroh::protocol::AcceptError::from_err));
        result.map_err(|source| {
            iroh::protocol::AcceptError::from_err(ProtocolAcceptFailure {
                protocol: self.protocol,
                local_endpoint_id: self.local_endpoint_id,
                source,
            })
        })
    }

    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        // D7: dialing in on this protocol proves the peer speaks it now.
        crate::peer_protocol::note_peer_speaks_protocol(
            self.local_endpoint_id,
            connection.remote_id(),
            self.protocol.alpn(),
        );
        let direct_ip = crate::resources::selected_transport(&connection).direct_ip;
        let known_peers = self
            .admission
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .known
            .clone();
        if let Some(ip) = direct_ip {
            known_peers.note_direct_connection(connection.remote_id(), ip, Instant::now());
        }
        let standing = known_peers.standing(&connection.remote_id());
        let permit = match self
            .admit(connection.remote_id(), direct_ip, standing)
            .await
        {
            Ok(permit) => permit,
            Err(error) => {
                // R-NET-1: refused with a reason the dialer sees at once.
                tracing::debug!(
                    protocol = self.protocol.label(),
                    remote = %connection.remote_id().fmt_short(),
                    ?error,
                    "hub router: inbound connection refused"
                );
                connection.close(
                    iroh::endpoint::VarInt::from_u32(INBOUND_ENDED_CLOSE_CODE),
                    INBOUND_LIMIT_REASON,
                );
                return Err(iroh::protocol::AcceptError::from_err(error));
            }
        };
        let _yielding = (self.runtime.limits().oldest_gives_way
            && standing != crate::PeerStanding::Account)
            .then(|| {
                self.yielding
                    .enter(yield_kind(standing, direct_ip), connection.clone())
            });
        // Kept to close the connection with a reason when the handler fails.
        let ended = connection.clone();
        crate::resources::apply_connection_limits(&connection, self.runtime.limits());
        if let Some(events) = &self.connection_events {
            events.emit(HubConnectionEvent::ConnectionEstablished {
                remote_id: connection.remote_id(),
                protocol: self.protocol,
            });
        }
        let connection = HubConnection::new(
            connection,
            self.local_endpoint_id,
            self.runtime.clone(),
            permit,
            self.authority_transfer_resources.clone(),
        );
        let handled = if let Some(handler_timeout) = self.runtime.limits().handler_timeout {
            timeout(handler_timeout, self.inner.accept(connection))
                .await
                .map_err(|_| {
                    iroh::protocol::AcceptError::from_err(ProtocolResourceError::ConnectionTimeout)
                })
                .and_then(|handled| handled)
        } else {
            self.inner.accept(connection).await
        };
        if let Err(error) = &handled {
            // A failed handler used to end the connection by dropping it,
            // leaving the dialer an empty close; it now says it failed, and
            // why at debug level. A peer that sent what this build does not
            // know gets its own code: retrying cannot help until one side
            // updates.
            tracing::debug!(
                protocol = self.protocol.label(),
                remote = %ended.remote_id().fmt_short(),
                ?error,
                "hub router: inbound handler failed"
            );
            let (code, reason): (u32, &[u8]) = if peer_is_newer(error) {
                (crate::PEER_UNSUPPORTED_CODE, b"unsupported by this build")
            } else {
                (INBOUND_ENDED_CLOSE_CODE, b"inbound handler failed")
            };
            ended.close(iroh::endpoint::VarInt::from_u32(code), reason);
        }
        handled
    }

    async fn shutdown(&self) {
        #[cfg(feature = "swarm-hooks")]
        if self.protocol == HubProtocol::FriendPacket {
            crate::swarm_inbound::remove(self.local_endpoint_id);
        }
        self.inner.shutdown().await;
    }
}

/// Whether a handler failed because its peer sent a message, kind or critical
/// field this build does not know.
fn peer_is_newer(error: &iroh::protocol::AcceptError) -> bool {
    let iroh::protocol::AcceptError::User { source, .. } = error else {
        return false;
    };
    source
        .downcast_ref::<crate::FrameIoError>()
        .is_some_and(crate::FrameIoError::is_unknown_to_this_build)
        || source
            .downcast_ref::<hub_core::codec::CanonicalWireError>()
            .is_some_and(|error| matches!(error, hub_core::codec::CanonicalWireError::Unknown(_)))
}

/// Handler contract exposing only resource-bounded Hub connections.
pub trait HubProtocolHandler: Send + Sync + std::fmt::Debug + 'static {
    fn accept(
        &self,
        connection: HubConnection,
    ) -> impl Future<Output = Result<(), iroh::protocol::AcceptError>> + Send;

    fn shutdown(&self) -> impl Future<Output = ()> + Send {
        async move {}
    }
}

impl<T: HubProtocolHandler> HubProtocolHandler for Arc<T> {
    async fn accept(&self, connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        self.as_ref().accept(connection).await
    }

    async fn shutdown(&self) {
        self.as_ref().shutdown().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubRouterBuildError {
    EmptyRegistry,
    DuplicateProtocol(HubProtocol),
    DuplicateBlobProtocol,
    DuplicateRawProtocol,
    DuplicateVoiceLinkProtocol,
}

impl std::fmt::Display for HubRouterBuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyRegistry => formatter.write_str("at least one Hub protocol is required"),
            Self::DuplicateProtocol(protocol) => {
                write!(formatter, "duplicate Hub protocol: {}", protocol.label())
            }
            Self::DuplicateBlobProtocol => formatter.write_str("duplicate Iroh Blobs protocol"),
            Self::DuplicateRawProtocol => formatter.write_str("duplicate raw ALPN protocol"),
            Self::DuplicateVoiceLinkProtocol => {
                formatter.write_str("duplicate voice link protocol")
            }
        }
    }
}

impl std::error::Error for HubRouterBuildError {}

#[derive(Debug)]
struct HandshakeAdmission {
    policy: HandshakeAdmissionPolicy,
    known: KnownPeerEndpoints,
    window_start: Instant,
    known_count: usize,
    member_count: usize,
    validated: usize,
    unvalidated: usize,
    known_sources: HashMap<HandshakeSource, usize>,
    member_sources: HashMap<HandshakeSource, usize>,
    validated_sources: HashMap<HandshakeSource, usize>,
    unvalidated_sources: HashMap<HandshakeSource, usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandshakeDecision {
    Accept,
    /// Ask an unvalidated direct sender to prove its address first.
    Retry,
    /// Refuse at once: the dialer gets CONNECTION_REFUSED.
    Refuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum HandshakeSource {
    // Load-shedding keys only. Neither route hint establishes account authority.
    Ip(std::net::IpAddr),
    Relay(iroh::EndpointId),
}

impl HandshakeSource {
    fn from_incoming(incoming: &iroh::endpoint::Incoming) -> Option<Self> {
        match incoming.remote_addr() {
            IncomingAddr::Ip(address) => Some(Self::Ip(address.ip())),
            IncomingAddr::Relay { endpoint_id, .. } => Some(Self::Relay(endpoint_id)),
            _ => None,
        }
    }
}

impl HandshakeAdmission {
    fn new(now: Instant, policy: HandshakeAdmissionPolicy) -> Self {
        Self {
            policy,
            known: KnownPeerEndpoints::default(),
            window_start: now,
            known_count: 0,
            member_count: 0,
            validated: 0,
            unvalidated: 0,
            known_sources: HashMap::new(),
            member_sources: HashMap::new(),
            validated_sources: HashMap::new(),
            unvalidated_sources: HashMap::new(),
        }
    }

    /// Whether `source` is known at all (tests).
    #[cfg(test)]
    fn is_known(&self, source: HandshakeSource, now: Instant) -> bool {
        self.standing(source, now) != crate::PeerStanding::Stranger
    }

    /// How `source` is known: a relayed sender by its endpoint id, a direct address by the
    /// known peer that connected from it lately.
    fn standing(&self, source: HandshakeSource, now: Instant) -> crate::PeerStanding {
        match source {
            HandshakeSource::Relay(endpoint) => self.known.standing(&endpoint),
            HandshakeSource::Ip(ip) => self.known.address_standing(ip, now),
        }
    }

    /// `validated`: QUIC validated the source address, or a relay vouches for
    /// the sender. Only such attempts use the known or the validated budget;
    /// an unvalidated address may be forged, so it never counts as known.
    fn decide_at(
        &mut self,
        now: Instant,
        source: Option<HandshakeSource>,
        validated: bool,
    ) -> HandshakeDecision {
        if now.saturating_duration_since(self.window_start) >= HANDSHAKE_ADMISSION_WINDOW {
            self.window_start = now;
            self.known_count = 0;
            self.member_count = 0;
            self.validated = 0;
            self.unvalidated = 0;
            self.known_sources.clear();
            self.member_sources.clear();
            self.validated_sources.clear();
            self.unvalidated_sources.clear();
        }
        // An attempt from this machine's own loopback cannot come from
        // elsewhere (the OS drops a forged loopback source), and every local
        // process shares that one address -- the account's other devices and
        // apps on one machine among them. No load is shed against it.
        if matches!(source, Some(HandshakeSource::Ip(ip)) if ip.is_loopback()) {
            return HandshakeDecision::Accept;
        }
        let refuse_past = |admitted: bool| {
            if admitted {
                HandshakeDecision::Accept
            } else {
                HandshakeDecision::Refuse
            }
        };
        let standing = source.map_or(crate::PeerStanding::Stranger, |source| {
            self.standing(source, now)
        });
        if validated && standing == crate::PeerStanding::Account {
            return refuse_past(admit(
                &mut self.known_count,
                &mut self.known_sources,
                source,
                self.policy.known_per_window,
                self.policy.known_per_source,
            ));
        }
        // A3: a Space-only member spends its own budget, then the validated strangers'.
        if validated
            && standing == crate::PeerStanding::SpaceMember
            && admit(
                &mut self.member_count,
                &mut self.member_sources,
                source,
                self.policy.member_per_window,
                self.policy.member_per_source,
            )
        {
            return HandshakeDecision::Accept;
        }
        if validated {
            let per_source = match source {
                Some(HandshakeSource::Relay(_)) => self.policy.relayed_per_source,
                Some(HandshakeSource::Ip(_)) | None => self.policy.validated_per_source,
            };
            return refuse_past(admit(
                &mut self.validated,
                &mut self.validated_sources,
                source,
                self.policy.validated_per_window,
                per_source,
            ));
        }
        if self.validated >= self.policy.validated_pressure_threshold()
            || !admit(
                &mut self.unvalidated,
                &mut self.unvalidated_sources,
                source,
                self.policy.unvalidated_per_window,
                self.policy.unvalidated_per_source,
            )
        {
            return HandshakeDecision::Retry;
        }
        HandshakeDecision::Accept
    }
}

/// R-NET-1: an attempt past its budget is refused, never left to time out,
/// so an honest dialer backs off at once.
const fn filter_outcome(decision: HandshakeDecision) -> IncomingFilterOutcome {
    match decision {
        HandshakeDecision::Accept => IncomingFilterOutcome::Accept,
        HandshakeDecision::Retry => IncomingFilterOutcome::Retry,
        HandshakeDecision::Refuse => IncomingFilterOutcome::Reject,
    }
}

/// Counts one attempt into a window budget and its source's share of it.
fn admit(
    total: &mut usize,
    sources: &mut HashMap<HandshakeSource, usize>,
    source: Option<HandshakeSource>,
    total_limit: usize,
    source_limit: usize,
) -> bool {
    if *total >= total_limit {
        return false;
    }
    if let Some(source) = source {
        let count = sources.entry(source).or_default();
        if *count >= source_limit {
            return false;
        }
        *count += 1;
    }
    *total += 1;
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_endpoint_point_deltas_preserve_other_groups_and_forget_only_removed_addresses() {
        let known = super::KnownPeerEndpoints::default();
        let first = iroh::SecretKey::from_bytes(&[80; 32]).public();
        let other = iroh::SecretKey::from_bytes(&[81; 32]).public();
        known.replace(super::KnownPeerGroup::Account, [first, other]);
        known.replace(super::KnownPeerGroup::Spaces, [first]);
        known.update(super::KnownPeerGroup::Account, [first], std::iter::empty());
        assert!(known.contains(&first));
        assert!(known.contains(&other));
        known.update(super::KnownPeerGroup::Spaces, [first], std::iter::empty());
        assert!(!known.contains(&first));
        assert!(known.contains(&other));
        known.update(super::KnownPeerGroup::Account, std::iter::empty(), [first]);
        assert!(known.contains(&first));
        assert!(known.contains(&other));
    }
    use super::*;

    #[test]
    fn validated_handshake_admission_is_bounded_and_refills() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        for _ in 0..VALIDATED_HANDSHAKES_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, None, true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, None, true),
            HandshakeDecision::Refuse
        );
        assert_eq!(
            admission.decide_at(start + HANDSHAKE_ADMISSION_WINDOW, None, true),
            HandshakeDecision::Accept
        );
    }

    #[test]
    fn handshake_admission_keeps_one_source_from_consuming_global_capacity() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let source_a = HandshakeSource::Ip("192.0.2.1".parse().unwrap());
        let source_b = HandshakeSource::Relay(iroh::SecretKey::from_bytes(&[9; 32]).public());

        for _ in 0..VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(source_a), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(source_a), true),
            HandshakeDecision::Refuse
        );
        assert_eq!(
            admission.decide_at(start, Some(source_b), true),
            HandshakeDecision::Accept
        );
        assert!(admission.validated_sources.len() <= VALIDATED_HANDSHAKES_PER_WINDOW);
    }

    #[test]
    fn handshake_admission_supports_nat_fanout_and_reserves_global_capacity() {
        const PRODUCT_NAT_FANOUT_BURST: usize = 6;
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let nat = HandshakeSource::Ip("192.0.2.2".parse().unwrap());
        let other = HandshakeSource::Relay(iroh::SecretKey::from_bytes(&[7; 32]).public());

        for _ in 0..PRODUCT_NAT_FANOUT_BURST {
            assert_eq!(
                admission.decide_at(start, Some(nat), true),
                HandshakeDecision::Accept
            );
        }
        for _ in PRODUCT_NAT_FANOUT_BURST..VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(nat), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(nat), true),
            HandshakeDecision::Refuse
        );
        for _ in 0..VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES {
            assert_eq!(
                admission.decide_at(start, Some(other), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, None, true),
            HandshakeDecision::Refuse
        );
    }

    // R02: only address-validated (or relay-vouched) attempts count against the
    // validated handshake budget; unvalidated direct attempts have a separate
    // budget, and past it, or while the validated budget is under pressure,
    // they get a stateless Retry, never an accept or a silent drop.

    fn ip(index: u32) -> HandshakeSource {
        HandshakeSource::Ip(std::net::IpAddr::V4(std::net::Ipv4Addr::from(
            0x0a00_0000 + index,
        )))
    }

    fn relay(marker: u8) -> HandshakeSource {
        HandshakeSource::Relay(iroh::SecretKey::from_bytes(&[marker; 32]).public())
    }

    #[test]
    fn forged_unvalidated_attempts_never_consume_the_validated_budget() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let mut accepted = 0;
        for index in 0..1_000 {
            match admission.decide_at(start, Some(ip(index)), false) {
                HandshakeDecision::Accept => accepted += 1,
                HandshakeDecision::Retry => {}
                HandshakeDecision::Refuse => {
                    panic!("an unvalidated attempt is answered with Retry")
                }
            }
        }
        assert_eq!(accepted, UNVALIDATED_HANDSHAKES_PER_WINDOW);
        // The whole validated budget is still there for real peers.
        let host = ip(5_000);
        for _ in 0..VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(host), true),
                HandshakeDecision::Accept
            );
        }
        for marker in 0..VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES {
            assert_eq!(
                admission.decide_at(start, Some(relay(marker as u8 + 1)), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(relay(99)), true),
            HandshakeDecision::Refuse
        );
    }

    #[test]
    fn a_legitimate_burst_from_several_hosts_is_admitted() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let hosts =
            UNVALIDATED_HANDSHAKES_PER_WINDOW / UNVALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW;
        for host in 0..hosts {
            for _ in 0..UNVALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
                assert_eq!(
                    admission.decide_at(start, Some(ip(host as u32)), false),
                    HandshakeDecision::Accept
                );
            }
        }
        for peer in 0..VALIDATED_HANDSHAKES_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(relay(peer as u8 + 1)), true),
                HandshakeDecision::Accept
            );
        }
        // Validated attempts of a host that answered a Retry still fit next window.
        let later = start + HANDSHAKE_ADMISSION_WINDOW;
        assert_eq!(
            admission.decide_at(later, Some(ip(0)), true),
            HandshakeDecision::Accept
        );
    }

    #[test]
    fn one_host_is_capped_in_both_budgets() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let host = ip(1);
        for _ in 0..UNVALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(host), false),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(host), false),
            HandshakeDecision::Retry
        );
        assert_eq!(
            admission.decide_at(start, Some(ip(2)), false),
            HandshakeDecision::Accept
        );
        for _ in 0..VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(host), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(host), true),
            HandshakeDecision::Refuse
        );
        assert_eq!(
            admission.decide_at(start, Some(relay(3)), true),
            HandshakeDecision::Accept
        );
    }

    #[test]
    fn unvalidated_attempts_meet_retry_while_the_validated_budget_is_under_pressure() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let threshold = HandshakeAdmissionPolicy::DEVICE.validated_pressure_threshold();
        for peer in 0..threshold {
            assert_eq!(
                admission.decide_at(start, Some(relay(peer as u8 + 1)), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(ip(1)), false),
            HandshakeDecision::Retry
        );
        assert_eq!(
            admission.decide_at(start, Some(ip(1)), true),
            HandshakeDecision::Accept
        );
        let later = start + HANDSHAKE_ADMISSION_WINDOW;
        assert_eq!(
            admission.decide_at(later, Some(ip(2)), false),
            HandshakeDecision::Accept
        );
    }

    #[test]
    fn the_mailbox_service_policy_admits_a_burst_from_many_sources() {
        let start = Instant::now();
        let mut admission =
            HandshakeAdmission::new(start, HandshakeAdmissionPolicy::MAILBOX_SERVICE);
        // 1,000 devices reconnecting within one second, each from its own
        // address: far past the device default of 16.
        for index in 0..1_000 {
            assert_eq!(
                admission.decide_at(start, Some(ip(index)), true),
                HandshakeDecision::Accept
            );
        }
        // One source still keeps a bounded share.
        let host = ip(9_999);
        for _ in 0..HandshakeAdmissionPolicy::MAILBOX_SERVICE.validated_per_source {
            assert_eq!(
                admission.decide_at(start, Some(host), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(host), true),
            HandshakeDecision::Refuse
        );
    }

    #[test]
    fn the_device_policy_keeps_its_budget() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        for index in 0..VALIDATED_HANDSHAKES_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(ip(index as u32)), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(ip(100)), true),
            HandshakeDecision::Refuse
        );
    }

    // R-NET-1: known peers keep a budget of their own, every source is capped
    // by its endpoint id or address, and an attempt past its budget is
    // refused rather than left to time out.

    fn endpoint(marker: u8) -> iroh::EndpointId {
        iroh::SecretKey::from_bytes(&[marker; 32]).public()
    }

    fn admission_knowing(markers: &[u8]) -> (HandshakeAdmission, Instant) {
        let start = Instant::now();
        let admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        admission.known.replace(
            KnownPeerGroup::Account,
            markers.iter().map(|marker| endpoint(*marker)),
        );
        (admission, start)
    }

    /// 0.0.3 review A3: a Space-member sybil with relayed ids spent the 48/s budget the
    /// account's own devices and friends share; members have their own, then the strangers'.
    #[test]
    fn space_members_never_spend_the_accounts_handshake_budget() {
        let (mut admission, start) = admission_knowing(&[200]);
        admission
            .known
            .replace(KnownPeerGroup::Spaces, (1..=20).map(endpoint));
        let mut admitted = 0;
        for marker in 1..=20 {
            for _ in 0..KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW {
                if admission.decide_at(start, Some(relay(marker)), true)
                    == HandshakeDecision::Accept
                {
                    admitted += 1;
                }
            }
        }
        assert_eq!(
            admitted,
            SPACE_MEMBER_HANDSHAKES_PER_WINDOW + VALIDATED_HANDSHAKES_PER_WINDOW,
            "members get their budget and then the strangers'"
        );
        for _ in 0..KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(relay(200)), true),
                HandshakeDecision::Accept,
                "a friend keeps the whole known budget"
            );
        }
    }

    #[test]
    fn known_peers_are_admitted_while_strangers_flood() {
        let (mut admission, start) = admission_knowing(&[200, 201]);
        // Two throwaway relayed ids and a stranger host use up the strangers'
        // budget.
        for marker in [1, 2, 3, 4] {
            for _ in 0..RELAYED_STRANGER_HANDSHAKES_PER_SOURCE_PER_WINDOW {
                admission.decide_at(start, Some(relay(marker)), true);
            }
        }
        assert_eq!(
            admission.decide_at(start, Some(relay(5)), true),
            HandshakeDecision::Refuse
        );
        assert_eq!(
            admission.decide_at(start, Some(ip(9)), true),
            HandshakeDecision::Refuse
        );
        // The known peers are still admitted.
        for marker in [200, 201] {
            for _ in 0..KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW {
                assert_eq!(
                    admission.decide_at(start, Some(relay(marker)), true),
                    HandshakeDecision::Accept
                );
            }
        }
        assert_eq!(admission.validated, VALIDATED_HANDSHAKES_PER_WINDOW);
        assert_eq!(
            admission.known_count,
            2 * KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW
        );
    }

    #[test]
    fn each_source_is_capped_by_its_endpoint_id() {
        let (mut admission, start) = admission_knowing(&[200]);
        for _ in 0..RELAYED_STRANGER_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(relay(1)), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(relay(1)), true),
            HandshakeDecision::Refuse
        );
        assert_eq!(
            admission.decide_at(start, Some(relay(2)), true),
            HandshakeDecision::Accept
        );
        for _ in 0..KNOWN_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(relay(200)), true),
                HandshakeDecision::Accept
            );
        }
        assert_eq!(
            admission.decide_at(start, Some(relay(200)), true),
            HandshakeDecision::Refuse
        );
        // The next window admits both again.
        let later = start + HANDSHAKE_ADMISSION_WINDOW;
        assert_eq!(
            admission.decide_at(later, Some(relay(1)), true),
            HandshakeDecision::Accept
        );
        assert_eq!(
            admission.decide_at(later, Some(relay(200)), true),
            HandshakeDecision::Accept
        );
    }

    #[test]
    fn an_over_budget_attempt_is_refused_never_ignored() {
        let (mut admission, start) = admission_knowing(&[200]);
        let mut decisions = Vec::new();
        for index in 0..200 {
            decisions.push(admission.decide_at(start, Some(ip(index)), true));
            decisions.push(admission.decide_at(start, Some(relay(200)), true));
            decisions.push(admission.decide_at(start, Some(ip(index)), false));
        }
        assert!(decisions.contains(&HandshakeDecision::Refuse));
        assert!(decisions.contains(&HandshakeDecision::Retry));
        assert_eq!(
            filter_outcome(HandshakeDecision::Refuse),
            IncomingFilterOutcome::Reject
        );
        assert!(
            decisions
                .into_iter()
                .all(|decision| filter_outcome(decision) != IncomingFilterOutcome::Ignore)
        );
    }

    #[test]
    fn a_known_peers_direct_address_counts_as_known_only_once_validated() {
        let (mut admission, start) = admission_knowing(&[200]);
        let lan = std::net::IpAddr::from([192, 168, 1, 20]);
        // A stranger's connection from the address teaches nothing.
        admission
            .known
            .note_direct_connection(endpoint(7), lan, start);
        assert!(!admission.is_known(HandshakeSource::Ip(lan), start));
        admission
            .known
            .note_direct_connection(endpoint(200), lan, start);
        assert!(admission.is_known(HandshakeSource::Ip(lan), start));
        // Strangers fill their budget; the known address still gets in.
        for index in 0..VALIDATED_HANDSHAKES_PER_WINDOW as u32 {
            admission.decide_at(start, Some(ip(index)), true);
        }
        assert_eq!(
            admission.decide_at(start, Some(HandshakeSource::Ip(lan)), true),
            HandshakeDecision::Accept
        );
        // An unvalidated attempt from it may be forged: never known.
        let known_before = admission.known_count;
        admission.decide_at(start, Some(HandshakeSource::Ip(lan)), false);
        assert_eq!(admission.known_count, known_before);
        // The address expires, and goes with its endpoint.
        assert!(!admission.is_known(HandshakeSource::Ip(lan), start + KNOWN_PEER_ADDRESS_TTL));
        admission
            .known
            .replace(KnownPeerGroup::Account, std::iter::empty());
        assert!(!admission.is_known(HandshakeSource::Ip(lan), start));
    }

    #[test]
    fn known_peer_groups_are_replaced_independently() {
        let known = KnownPeerEndpoints::default();
        known.replace(KnownPeerGroup::Account, [endpoint(1)]);
        known.replace(KnownPeerGroup::Spaces, [endpoint(2)]);
        assert!(known.contains(&endpoint(1)) && known.contains(&endpoint(2)));
        known.replace(KnownPeerGroup::Spaces, std::iter::empty());
        assert!(known.contains(&endpoint(1)));
        assert!(!known.contains(&endpoint(2)));
    }

    #[test]
    fn the_known_address_table_is_bounded() {
        let known = KnownPeerEndpoints::default();
        known.replace(KnownPeerGroup::Account, [endpoint(1)]);
        let start = Instant::now();
        for index in 0..(MAX_KNOWN_PEER_ADDRESSES as u32 + 10) {
            known.note_direct_connection(
                endpoint(1),
                std::net::IpAddr::V4(std::net::Ipv4Addr::from(0x0a00_0000 + index)),
                start,
            );
        }
        let held = known.state.read().unwrap().addresses.len();
        assert_eq!(held, MAX_KNOWN_PEER_ADDRESSES);
        // Once the old ones expire, a new address replaces them.
        let later = start + KNOWN_PEER_ADDRESS_TTL;
        let fresh = std::net::IpAddr::from([172, 16, 0, 1]);
        known.note_direct_connection(endpoint(1), fresh, later);
        assert!(known.knows_address(fresh, later));
        assert_eq!(known.state.read().unwrap().addresses.len(), 1);
    }

    /// Every process on this machine shares the loopback address, the
    /// account's other devices and apps among them: no burst from it is shed.
    #[test]
    fn loopback_attempts_are_never_shed() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start, HandshakeAdmissionPolicy::DEVICE);
        let loopback = HandshakeSource::Ip("127.0.0.1".parse().unwrap());
        for _ in 0..4 * VALIDATED_HANDSHAKES_PER_WINDOW {
            assert_eq!(
                admission.decide_at(start, Some(loopback), true),
                HandshakeDecision::Accept
            );
            assert_eq!(
                admission.decide_at(start, Some(loopback), false),
                HandshakeDecision::Accept
            );
        }
        // Nor do they use the budgets of other sources.
        for index in 0..VALIDATED_HANDSHAKES_PER_WINDOW as u32 {
            assert_eq!(
                admission.decide_at(start, Some(ip(index)), true),
                HandshakeDecision::Accept
            );
        }
    }
}
