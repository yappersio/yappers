//! Plan milestone M12, slices V5b and V5c (ADR 0055 owner decisions 43, 45
//! and 48): this device's voice links. With media attached
//! ([`ScopedRoomUseCases::attach_voice_media`]) while it takes part in a
//! voice channel, the device runs one voice session and links it to the
//! device of every other participant of the channel over a voice link of
//! its own (`hub_net::voice_link`).
//!
//! ## Media
//!
//! Attaching starts the voice session; [`ScopedRoomUseCases::leave_voice`]
//! stops it, and so does this device's participation ending any other way
//! (a kick, or another device of the account joining). Joining another
//! channel keeps the session running, closes every link `DONE` and links
//! again in the new channel. The presence flags and the session's mute and
//! deafen are one state: attaching starts the session with the flags the
//! device asks for, and [`ScopedRoomUseCases::set_voice_flags`] changes both
//! at once. A device whose voice standing is Listen is server-muted -- it
//! sends nothing, whatever its own mute says -- and a peer's frames reach the
//! jitter buffer only while the peer's standing is Speak and the local
//! account has not blocked it (see "Blocks"); standing is read from the
//! Space state, never taken from a peer.
//!
//! ## Pairing
//!
//! Exactly one side dials each pair of participant devices: the one with the
//! lower (account id, device id). A first dial waits a random 0 to 1,500 ms,
//! and at most [`MAX_DIALS_IN_FLIGHT`] dials run at once. A failed dial, or a
//! link that fails, is dialed again after a jittered backoff doubling from 1
//! to 30 seconds; a `BUSY` refusal waits the retry hint it carries. A link
//! carries audio over whatever path it has, direct or relayed, so it is
//! never closed, or retried, for lacking a direct one. A device of this
//! device's own account is never dialed.
//!
//! ## Inbound
//!
//! The account's protocol server registers the voice link ALPN on the shared
//! router and hands its receiver here ([`attach_voice_link_transport`]); one
//! task drains it for as long as the router lives and answers each link in
//! a task of its own. One [`VoiceLinkCapacity`] per device counts dials and
//! accepts together.
//!
//! ## Authority
//!
//! [`ScopedVoiceLinkAuthority`] answers the handshake: an inbound link joins
//! this device's current participation, refused `UNAUTHORIZED` without one,
//! without media attached, or from a device of the same account; a peer is
//! admitted only when its hello's device, generation and signing key are an
//! active device of its account's current manifest, the connection comes
//! from that device's endpoint, its join id is its account's live
//! participation in this channel in the presence book, and it holds voice
//! standing there. One link per peer device stands: of two, the one whose
//! initiator is the lower (account id, device id) stays and the other closes
//! `DONE`.
//!
//! ## Blocks
//!
//! Plan slice S40 (ADR 0055 decision 52): a block never refuses or closes a
//! link. A member the local account blocked (`super::blocks`) stays in the
//! channel and linked, but its frames are dropped before they are opened,
//! as a listener's are -- a local mute, told to nobody -- and the participant
//! list flags it. A block or an unblock that lands, the local account's
//! `AccountProjection` invalidation, takes effect on the manager's next
//! step.
//!
//! ## Lifecycle
//!
//! A peer that leaves, expires, changes its join, loses its standing or has
//! its device revoked by its account (a manifest that no longer lists it) has
//! its link closed `DONE` and removed from the session at once: the book's
//! change notifications, the Space's admissions of standing changes and the
//! accounts' authority changes drive it, with a 5-second recheck as a
//! backstop only.
//!
//! ## Speaking
//!
//! Plan slice V8: who speaks in the channel, this device included
//! ([`ScopedRoomUseCases::voice_speakers`]). This device speaks while it
//! encoded a voiced frame less than 300 ms ago and is not muted; a peer while
//! its link delivered a voiced frame less than 300 ms ago and its presence is
//! not self-muted. A frame is voiced when discontinuous transmission sent it
//! and it continues the frame before it, so the lone packets that refresh
//! comfort noise in silence never count (`audio_runtime::voice_activity`). A
//! muted device sends nothing, so it never counts. The link
//! manager recomputes the set when a sender starts speaking, when this device
//! mutes, at every other step it takes, and when the first speaker would stop
//! counting -- never on a timer of its own -- and publishes it only when it
//! changed. How each link stands is published the same way
//! ([`ScopedRoomUseCases::subscribe_voice_links`]).
//!
//! ## Screen sharing
//!
//! T13 (`docs/design/screen-share.md`): the manager's participation is the
//! call the app's screen share hub serves (`audio_runtime::screen_share`).
//! Every link it installs goes to the hub too, with whether the local
//! account blocked the peer, and leaves it as the link leaves the session;
//! joining another channel serves the new participation and ends the share
//! and watch of the old one, and so does the manager's end. Each step tells
//! the hub whether this device may go live -- Speak standing -- and whom the
//! local account blocks. The share shows in this device's presence as
//! `STREAMING` (`voice_presence::set_streaming`).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    manifest::ActiveDeviceEntry,
    voice_link::{VoiceLinkCloseReason, VoiceLinkHello, VoiceLinkRole, VoiceLinkTranscript},
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    AuthenticatedTransportPeer, endpoint_addr_from_device_route,
    voice_link::{
        VoiceLink, VoiceLinkAuthority, VoiceLinkCapacity, VoiceLinkDialer, VoiceLinkError,
        VoiceLinkParticipant, VoiceLinkTransport, accept_voice_link, dial_voice_link,
    },
};
use hub_room::ScopedVoiceStanding;
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    HubApp, LiveAudioMediaIo, LiveAudioTransportError, StateInvalidation, StreamPeer, VoiceLinkId,
    VoiceSessionLinks, VoiceSessionReport,
    audio_runtime::{
        LiveAudioMediaControls, ShareScope, ShareScopeKey, SpaceLinkEnded, SpaceLinkSetup,
        VoiceLinkCarrier,
    },
    start_voice_session,
};

use super::{
    ScopedRoomUseCases, blocks, governance,
    projection::{ScopedVoiceLinkRetry, ScopedVoiceLinkState, ScopedVoiceLinkStatus},
    registry::ScopedLiveAdmission,
    voice_presence::{self, LocalVoiceParticipation, VoiceParticipation, presence_now_ms},
};

/// Most dials one device has in flight at once.
const MAX_DIALS_IN_FLIGHT: usize = 8;
/// A first dial to a newly seen peer device waits a random time up to this,
/// so the devices of a channel do not all dial at one instant.
const FIRST_DIAL_JITTER_MS: u64 = 1_500;
const RETRY_BACKOFF_FIRST: Duration = Duration::from_secs(1);
const RETRY_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// The backstop recheck of the channel's participants and their standing.
const RECHECK_INTERVAL: Duration = Duration::from_secs(5);
/// Bound on one whole dial: connecting and the handshake.
const DIAL_DEADLINE: Duration = Duration::from_secs(30);

/// A participant device: its account and device ids, the order pairing
/// compares.
type PeerKey = (AccountId, DeviceId);

/// The other participants of this device's channel with voice standing,
/// each with whether this device plays its frames: its standing is Speak and
/// the local account has not blocked it.
type ChannelPeers = BTreeMap<PeerKey, (VoiceParticipation, bool)>;

/// Why [`ScopedRoomUseCases::attach_voice_media`] refused.
#[derive(Debug, thiserror::Error)]
pub enum ScopedVoiceMediaError {
    #[error("this device is in no voice channel")]
    NotInVoiceChannel,
    #[error("voice media is attached on this device already")]
    AlreadyAttached,
    /// The voice session did not start, as when a DIRECT call holds this
    /// device's one voice session.
    #[error(transparent)]
    Session(#[from] LiveAudioTransportError),
}

/// This device's voice links (see the module doc): the transport they dial
/// over, the link cap its dials and accepts share, and its attached media
/// with how each link stands and who speaks. Held by [`HubApp`].
pub(crate) struct ScopedVoiceLinks {
    capacity: VoiceLinkCapacity,
    state: Mutex<LinksState>,
    /// How each link stands, for [`ScopedRoomUseCases::subscribe_voice_links`].
    links: watch::Sender<Vec<ScopedVoiceLinkStatus>>,
    /// Who speaks, for [`ScopedRoomUseCases::voice_speakers`].
    speakers: watch::Sender<Vec<PeerKey>>,
}

impl Default for ScopedVoiceLinks {
    fn default() -> Self {
        Self {
            capacity: VoiceLinkCapacity::default(),
            state: Mutex::default(),
            links: watch::Sender::new(Vec::new()),
            speakers: watch::Sender::new(Vec::new()),
        }
    }
}

#[derive(Default)]
struct LinksState {
    /// The dialer of the transport attached last, under its number.
    transport: Option<(u64, Arc<dyn VoiceLinkDialer>)>,
    transports: u64,
    media: Option<AttachedMedia>,
    attached: u64,
}

/// The media attached now, and its link manager's view for queries.
struct AttachedMedia {
    id: u64,
    /// Inbound links for the manager; dropping it stops the manager.
    inbound: mpsc::UnboundedSender<VoiceLink>,
    controls: LiveAudioMediaControls,
    stop: CancellationToken,
    status: BTreeMap<PeerKey, LinkStatus>,
}

enum LinkStatus {
    Dialing,
    AwaitingPeer,
    Connected {
        link: Arc<VoiceLink>,
        initiator: bool,
    },
    Retrying(ScopedVoiceLinkRetry),
}

impl ScopedVoiceLinks {
    fn state(&self) -> MutexGuard<'_, LinksState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dialer(&self) -> Option<Arc<dyn VoiceLinkDialer>> {
        self.state()
            .transport
            .as_ref()
            .map(|(_, dialer)| Arc::clone(dialer))
    }

    fn media_attached(&self) -> bool {
        self.state().media.is_some()
    }

    /// Where the attached media's manager takes inbound links.
    fn inbound(&self) -> Option<mpsc::UnboundedSender<VoiceLink>> {
        self.state()
            .media
            .as_ref()
            .map(|media| media.inbound.clone())
    }

    fn statuses(&self) -> Vec<ScopedVoiceLinkStatus> {
        let state = self.state();
        state
            .media
            .as_ref()
            .map(|media| link_statuses(&media.status))
            .unwrap_or_default()
    }

    /// Tells the followers of the links and the speakers that no media is
    /// attached any more.
    fn publish_detached(&self) {
        self.links.send_if_modified(|links| {
            let changed = !links.is_empty();
            links.clear();
            changed
        });
        self.speakers.send_if_modified(|speakers| {
            let changed = !speakers.is_empty();
            speakers.clear();
            changed
        });
    }

    /// Test-only: whether the attached media is server-muted, `None`
    /// without media.
    #[cfg(test)]
    pub(super) fn server_muted(&self) -> Option<bool> {
        self.state()
            .media
            .as_ref()
            .map(|media| media.controls.is_server_muted())
    }
}

/// How each link of `status` stands, in (account id, device id) order, each
/// open link on the path it takes now.
fn link_statuses(status: &BTreeMap<PeerKey, LinkStatus>) -> Vec<ScopedVoiceLinkStatus> {
    status
        .iter()
        .map(|((account_id, device_id), status)| ScopedVoiceLinkStatus {
            account_id: *account_id,
            device_id: *device_id,
            state: match status {
                LinkStatus::Dialing => ScopedVoiceLinkState::Dialing,
                LinkStatus::AwaitingPeer => ScopedVoiceLinkState::AwaitingPeer,
                LinkStatus::Connected { link, initiator } => ScopedVoiceLinkState::Connected {
                    path: link.path(),
                    initiator: *initiator,
                },
                LinkStatus::Retrying(reason) => ScopedVoiceLinkState::Retrying { reason: *reason },
            },
        })
        .collect()
}

/// Makes `followed` hold `value`, telling its followers only when that
/// changes it.
fn publish_changed<T: PartialEq>(followed: &watch::Sender<T>, value: T) {
    followed.send_if_modified(|current| {
        if *current == value {
            return false;
        }
        *current = value;
        true
    });
}

impl ScopedRoomUseCases {
    /// Attaches `media` to this device's participation in a voice channel
    /// (plan slice V5b; see `voice_links`' module doc): starts its voice
    /// session with the mute and deafen flags the device asks for, and links
    /// it to every other participant's device, following the channel from
    /// then on. Must run inside a Tokio runtime. Refused while the device is
    /// in no voice channel, while media is attached already, or when the
    /// session does not start.
    pub fn attach_voice_media(&self, media: LiveAudioMediaIo) -> Result<(), ScopedVoiceMediaError> {
        let presence = self.app.scoped_room_runtime.voice_presence();
        let local = presence
            .local_participation()
            .ok_or(ScopedVoiceMediaError::NotInVoiceChannel)?;
        let mut state = self.app.scoped_voice_links.state();
        if state.media.is_some() {
            return Err(ScopedVoiceMediaError::AlreadyAttached);
        }
        let controls = media.controls();
        controls.set_muted(local.muted);
        controls.set_deafened(local.deafened);
        // Nothing is sent until the Space state says this device speaks.
        controls.set_server_muted(true);
        let stop = media.stop_token().clone();
        let (session, links) = start_voice_session(&self.app, local.device.device_id(), media)?;
        let session = tokio::spawn(session.run());
        let (inbound, inbound_rx) = mpsc::unbounded_channel();
        state.attached = state.attached.saturating_add(1);
        let id = state.attached;
        state.media = Some(AttachedMedia {
            id,
            inbound,
            controls: controls.clone(),
            stop: stop.clone(),
            status: BTreeMap::new(),
        });
        drop(state);
        let (dials, dials_rx) = mpsc::unbounded_channel();
        let (ended, ended_rx) = mpsc::unbounded_channel();
        let manager = LinkManager {
            app: Arc::downgrade(&self.app),
            media: id,
            links,
            controls,
            stop,
            local,
            peers: BTreeMap::new(),
            dials_in_flight: 0,
            next_attempt: 0,
            dials,
            ended,
        };
        tokio::spawn(manager.run(session, inbound_rx, dials_rx, ended_rx));
        Ok(())
    }

    /// How each of this device's voice links stands (plan slice V5b): one
    /// entry per device of another participant of its voice channel, in
    /// (account id, device id) order. Empty without media attached.
    #[must_use]
    pub fn voice_links(&self) -> Vec<ScopedVoiceLinkStatus> {
        self.app.scoped_voice_links.statuses()
    }

    /// Follows how this device's voice links stand (plan slice V8): the
    /// value is [`Self::voice_links`] as of its last change, and moves only
    /// when that changes; empty without media attached. An open link's path
    /// is the one it took when its state last changed.
    #[must_use]
    pub fn subscribe_voice_links(&self) -> watch::Receiver<Vec<ScopedVoiceLinkStatus>> {
        self.app.scoped_voice_links.links.subscribe()
    }

    /// Who speaks in this device's voice channel now (plan slice V8; see
    /// `voice_links`' module doc): each speaking participant device by
    /// (account id, device id), in that order, this device included. Empty
    /// without media attached.
    #[must_use]
    pub fn voice_speakers(&self) -> Vec<(AccountId, DeviceId)> {
        self.app.scoped_voice_links.speakers.borrow().clone()
    }

    /// Follows [`Self::voice_speakers`]: the value moves only when the set
    /// changes.
    #[must_use]
    pub fn subscribe_voice_speakers(&self) -> watch::Receiver<Vec<(AccountId, DeviceId)>> {
        self.app.scoped_voice_links.speakers.subscribe()
    }
}

/// Takes the account's voice link transport: `dialer` dials from its
/// endpoint, and every link its router accepts arrives on `inbound`, which
/// one task drains for as long as the router lives. A later transport
/// replaces this one; the dialer is forgotten once its router is gone.
pub(crate) fn attach_voice_link_transport(
    app: &Arc<HubApp>,
    dialer: Arc<dyn VoiceLinkDialer>,
    inbound: mpsc::UnboundedReceiver<Arc<dyn VoiceLinkTransport>>,
) {
    let transport = {
        let mut state = app.scoped_voice_links.state();
        state.transports = state.transports.saturating_add(1);
        state.transport = Some((state.transports, dialer));
        state.transports
    };
    tokio::spawn(drain_inbound(Arc::downgrade(app), transport, inbound));
}

/// Stops the attached media's voice session with every link, and tells the
/// followers of the links and the speakers; nothing without media attached.
pub(super) fn detach_media(app: &HubApp) {
    let mut state = app.scoped_voice_links.state();
    if let Some(media) = state.media.take() {
        media.stop.cancel();
        app.scoped_voice_links.publish_detached();
    }
}

/// The attached media mutes and deafens as the presence flags say.
pub(super) fn set_media_flags(app: &HubApp, muted: bool, deafened: bool) {
    if let Some(media) = app.scoped_voice_links.state().media.as_ref() {
        media.controls.set_muted(muted);
        media.controls.set_deafened(deafened);
    }
}

/// Answers every inbound link of one transport, each in a task of its own,
/// until its router closes the channel.
async fn drain_inbound(
    app: Weak<HubApp>,
    transport: u64,
    mut inbound: mpsc::UnboundedReceiver<Arc<dyn VoiceLinkTransport>>,
) {
    while let Some(connection) = inbound.recv().await {
        let Some(strong) = app.upgrade() else {
            return;
        };
        let capacity = strong.scoped_voice_links.capacity.clone();
        drop(strong);
        let authority = ScopedVoiceLinkAuthority { app: app.clone() };
        tokio::spawn(async move {
            match accept_voice_link(connection, &capacity, &authority).await {
                Ok(link) => authority.deliver(link),
                Err(error) => {
                    tracing::debug!(?error, "scoped voice links: an inbound link did not open");
                }
            }
        });
    }
    if let Some(app) = app.upgrade() {
        let mut state = app.scoped_voice_links.state();
        if state
            .transport
            .as_ref()
            .is_some_and(|(attached, _)| *attached == transport)
        {
            state.transport = None;
        }
    }
}

/// Closes `link` with `reason` in the background.
fn close_later(link: Arc<VoiceLink>, reason: VoiceLinkCloseReason) {
    tokio::spawn(async move {
        link.close(reason).await;
    });
}

/// What the handshake asks the application (see the module doc's
/// "Authority").
struct ScopedVoiceLinkAuthority {
    app: Weak<HubApp>,
}

impl ScopedVoiceLinkAuthority {
    /// Hands an accepted link to the attached media's manager, or closes it
    /// when the media went away meanwhile.
    fn deliver(&self, link: VoiceLink) {
        let inbound = self
            .app
            .upgrade()
            .and_then(|app| app.scoped_voice_links.inbound());
        let unwanted = match inbound {
            Some(inbound) => inbound.send(link).err().map(|returned| returned.0),
            None => Some(link),
        };
        if let Some(link) = unwanted {
            close_later(Arc::new(link), VoiceLinkCloseReason::DONE);
        }
    }
}

impl VoiceLinkAuthority for ScopedVoiceLinkAuthority {
    /// The presence clock, which a paused test runtime moves.
    fn now_ms(&self) -> u64 {
        presence_now_ms().unwrap_or(0)
    }

    async fn local_participant(
        &self,
        initiator: &VoiceLinkHello,
    ) -> Result<VoiceLinkParticipant, VoiceLinkCloseReason> {
        let Some(app) = self.app.upgrade() else {
            return Err(VoiceLinkCloseReason::UNAUTHORIZED);
        };
        let presence = app.scoped_room_runtime.voice_presence();
        let Some(local) = presence.local_participation() else {
            return Err(VoiceLinkCloseReason::UNAUTHORIZED);
        };
        if local.account_id == initiator.account_id || !app.scoped_voice_links.media_attached() {
            return Err(VoiceLinkCloseReason::UNAUTHORIZED);
        }
        match participant(&app, &local) {
            Some(participant) => Ok(participant),
            None => Err(VoiceLinkCloseReason::UNAUTHORIZED),
        }
    }

    async fn admit_peer(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &VoiceLinkTranscript,
        local_role: VoiceLinkRole,
    ) -> Result<(), VoiceLinkCloseReason> {
        let Some(app) = self.app.upgrade() else {
            return Err(VoiceLinkCloseReason::UNAUTHORIZED);
        };
        if admits(&app, peer, transcript, local_role) {
            Ok(())
        } else {
            Err(VoiceLinkCloseReason::UNAUTHORIZED)
        }
    }
}

/// `own` as the participation a link joins, with its account's current
/// manifest.
fn participant(app: &Arc<HubApp>, own: &LocalVoiceParticipation) -> Option<VoiceLinkParticipant> {
    let authority = app
        .scoped_rooms()
        .resolve_authority(own.room_id, own.account_id)
        .ok()?;
    Some(VoiceLinkParticipant {
        room_id: own.room_id,
        channel_id: own.channel_id,
        account_id: own.account_id,
        manifest_id: authority.current_manifest().manifest_id,
        join_id: own.join_id,
        device: Arc::clone(&own.device),
    })
}

/// Whether this device, playing `local_role` in `transcript` over a
/// connection from `peer`, admits the peer (see the module doc's
/// "Authority").
fn admits(
    app: &Arc<HubApp>,
    peer: AuthenticatedTransportPeer,
    transcript: &VoiceLinkTranscript,
    local_role: VoiceLinkRole,
) -> bool {
    let local = transcript.hello(local_role);
    let hello = transcript.hello(local_role.peer());
    let presence = app.scoped_room_runtime.voice_presence();
    let current = presence.local_participation().is_some_and(|current| {
        current.room_id == local.room_id
            && current.channel_id == local.channel_id
            && current.account_id == local.account_id
            && current.join_id == local.join_id
    });
    let same_account = hello.account_id == local.account_id;
    if !current || same_account || !app.scoped_voice_links.media_attached() {
        return false;
    }
    let device = peer_device(
        app,
        hello.room_id,
        hello.account_id,
        hello.device_id,
        hello.device_generation,
    );
    let device_matches = device.is_some_and(|entry| {
        entry.signing_public_key == hello.device_signing_public_key
            && entry.iroh_endpoint_id == peer.endpoint_id()
    });
    let joined = presence
        .live_participation(hello.room_id, hello.account_id)
        .is_some_and(|participation| {
            participation.channel_id == hello.channel_id
                && participation.join_id == hello.join_id
                && participation.device_id == hello.device_id
        });
    let standing = voice_standing(app, hello.room_id, hello.channel_id, hello.account_id);
    device_matches && joined && standing.is_some()
}

/// `account_id`'s active device `device_id` at `device_generation` in its
/// current manifest, as this device resolves it for `room_id`.
fn peer_device(
    app: &Arc<HubApp>,
    room_id: RoomId,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> Option<ActiveDeviceEntry> {
    let authority = app
        .scoped_rooms()
        .resolve_authority(room_id, account_id)
        .ok()?;
    authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
        .cloned()
}

/// `account_id`'s voice standing in `channel_id` of `room_id`, by this
/// device's state.
fn voice_standing(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> Option<ScopedVoiceStanding> {
    governance::state(app, room_id)
        .ok()?
        .voice_standing(account_id, channel_id)
}

/// Whether `participation`'s device was revoked: its account's current
/// manifest, as this device holds it, no longer lists it -- the rule the
/// session runtime ends a revoked device's session by
/// (`ScopedRoomUseCases::device_active`). A device whose account's authority
/// is not held, or cannot be read now, is not taken for revoked: the
/// handshake refuses it unless it stands, and the next check reads it again.
fn device_revoked(
    rooms: &ScopedRoomUseCases,
    room_id: RoomId,
    participation: &VoiceParticipation,
) -> bool {
    match rooms.device_active(
        room_id,
        participation.account_id,
        participation.device_id,
        participation.device_generation,
    ) {
        Ok(active) => active == Some(false),
        Err(error) => {
            tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped voice links: reading a participant's devices failed; its link stays \
                 until the next check"
            );
            false
        }
    }
}

/// Whether `local`'s account speaks in its channel, and the channel's other
/// live participants with voice standing whose device their account still
/// lists, each with whether this device plays it; `None` when the Space state
/// could not be read.
fn channel_peers(
    app: &Arc<HubApp>,
    local: &LocalVoiceParticipation,
) -> Option<(bool, ChannelPeers)> {
    let (room_id, channel_id) = (local.room_id, local.channel_id);
    let state = match governance::state(app, room_id) {
        Ok(state) => state,
        Err(error) => {
            tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped voice links: reading the voice channel's state failed; the links stay \
                 until the next check"
            );
            return None;
        }
    };
    let local_speaks =
        state.voice_standing(local.account_id, channel_id) == Some(ScopedVoiceStanding::Speak);
    let blocked = blocks::blocked_accounts(app);
    let rooms = app.scoped_rooms();
    let peers: ChannelPeers = app
        .scoped_room_runtime
        .voice_presence()
        .live_participations(room_id, channel_id)
        .into_iter()
        .filter(|participation| participation.account_id != local.account_id)
        .filter(|participation| !device_revoked(&rooms, room_id, participation))
        .filter_map(|participation| {
            let standing = state.voice_standing(participation.account_id, channel_id)?;
            let key = (participation.account_id, participation.device_id);
            let heard = standing == ScopedVoiceStanding::Speak
                && !blocked.contains(&participation.account_id);
            Some((key, (participation, heard)))
        })
        .collect();
    Some((local_speaks, peers))
}

/// A random whole number below `bound`; zero when entropy is unavailable.
fn random_below(bound: u64) -> u64 {
    let mut bytes = [0_u8; 8];
    if bound == 0 || OsEntropy.fill(&mut bytes).is_err() {
        return 0;
    }
    u64::from_le_bytes(bytes) % bound
}

/// `base` with jitter: somewhere from half of it to all of it.
fn jittered(base: Duration) -> Duration {
    let half = base / 2;
    let half_ms = u64::try_from(half.as_millis()).unwrap_or(u64::MAX);
    half + Duration::from_millis(random_below(half_ms.saturating_add(1)))
}

/// Whether the manager goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
}

/// One participant device this device links to.
struct Peer {
    participation: VoiceParticipation,
    /// This device dials it: this device's key is the lower of the pair.
    dials: bool,
    state: PeerState,
    /// The next failure's backoff, before jitter.
    backoff: Duration,
}

enum PeerState {
    /// Dialed at `at`: a first dial after its jitter (`reason` `None`), or
    /// again after `reason`.
    Waiting {
        at: Instant,
        reason: Option<ScopedVoiceLinkRetry>,
    },
    /// A dial is in flight under `attempt`.
    Dialing {
        attempt: u64,
    },
    /// The peer device dials this one.
    AwaitingPeer,
    Linked(Linked),
}

struct Linked {
    link: Arc<VoiceLink>,
    engine_link: VoiceLinkId,
    initiator: PeerKey,
    /// This device plays the peer's frames: its current voice standing is
    /// Speak and the local account has not blocked it.
    heard: Arc<AtomicBool>,
    /// The link's number at the screen share hub, when it took the link.
    share_serial: Option<u64>,
}

impl Peer {
    fn new(participation: VoiceParticipation, dials: bool) -> Self {
        let state = if dials {
            let jitter = Duration::from_millis(random_below(FIRST_DIAL_JITTER_MS + 1));
            PeerState::Waiting {
                at: Instant::now() + jitter,
                reason: None,
            }
        } else {
            PeerState::AwaitingPeer
        };
        Self {
            participation,
            dials,
            state,
            backoff: RETRY_BACKOFF_FIRST,
        }
    }

    fn status(&self, local: PeerKey) -> LinkStatus {
        match &self.state {
            PeerState::Waiting { reason: None, .. } | PeerState::Dialing { .. } => {
                LinkStatus::Dialing
            }
            PeerState::Waiting {
                reason: Some(reason),
                ..
            } => LinkStatus::Retrying(*reason),
            PeerState::AwaitingPeer => LinkStatus::AwaitingPeer,
            PeerState::Linked(linked) => LinkStatus::Connected {
                link: Arc::clone(&linked.link),
                initiator: linked.initiator == local,
            },
        }
    }
}

/// How one dial ended.
struct DialOutcome {
    key: PeerKey,
    attempt: u64,
    result: Result<VoiceLink, DialFailure>,
}

enum DialFailure {
    /// The peer device held its most links and asked for this wait.
    Busy {
        retry_after: Duration,
    },
    Failed,
}

impl DialFailure {
    fn of(error: &VoiceLinkError) -> Self {
        match error {
            VoiceLinkError::ClosedByPeer {
                reason,
                retry_after_ms: Some(retry_after_ms),
            } if *reason == VoiceLinkCloseReason::BUSY => Self::Busy {
                retry_after: Duration::from_millis(u64::from(*retry_after_ms)),
            },
            _ => {
                tracing::debug!(?error, "scoped voice links: a dial failed");
                Self::Failed
            }
        }
    }
}

/// One step of the manager, decided inside its `select!` and handled outside
/// it.
enum Step {
    Stop,
    Inbound(VoiceLink),
    Dialed(DialOutcome),
    Ended(SpaceLinkEnded),
    Changed,
    Admission(Result<ScopedLiveAdmission, broadcast::error::RecvError>),
    /// The local account's blocks may have changed (plan slice S40).
    Blocks(Result<(), broadcast::error::RecvError>),
    /// An account's authority changed, a device of a participant's perhaps
    /// revoked.
    Authority(Result<AccountId, broadcast::error::RecvError>),
    Recheck,
    DialDue,
    /// A sender started speaking, this device muted, or a speaker stops
    /// counting.
    Speaking,
}

/// The attached media's link manager (see the module doc): one task, from
/// attaching until the media stops or this device's participation ends.
struct LinkManager {
    app: Weak<HubApp>,
    /// The attached media it manages.
    media: u64,
    links: VoiceSessionLinks,
    controls: LiveAudioMediaControls,
    stop: CancellationToken,
    /// The participation it links from.
    local: LocalVoiceParticipation,
    peers: BTreeMap<PeerKey, Peer>,
    dials_in_flight: usize,
    next_attempt: u64,
    dials: mpsc::UnboundedSender<DialOutcome>,
    ended: mpsc::UnboundedSender<SpaceLinkEnded>,
}

impl LinkManager {
    async fn run(
        mut self,
        mut session: JoinHandle<Result<VoiceSessionReport, LiveAudioTransportError>>,
        mut inbound: mpsc::UnboundedReceiver<VoiceLink>,
        mut dials: mpsc::UnboundedReceiver<DialOutcome>,
        mut ended: mpsc::UnboundedReceiver<SpaceLinkEnded>,
    ) {
        let Some(app) = self.app.upgrade() else {
            self.stop.cancel();
            return;
        };
        let mut changes = app.scoped_room_runtime.voice_presence().subscribe_changes();
        let mut live_room = self.local.room_id;
        let mut live = Some(app.scoped_room_runtime.subscribe_live(live_room));
        let mut invalidations = Some(app.subscribe_state_invalidations());
        let mut authority_changes = Some(app.scoped_room_runtime.authority_changes().subscribe());
        app.screen_share_runtime.enter(self.share_scope());
        drop(app);
        let mut recheck = interval_at(Instant::now() + RECHECK_INTERVAL, RECHECK_INTERVAL);
        recheck.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let activity = Arc::clone(self.controls.activity());

        let mut flow = self.refresh().await;
        while flow == Flow::Continue {
            self.publish();
            let speaking_changes = self.publish_speakers();
            if self.local.room_id != live_room {
                // Joined a channel of another Space: follow its admissions.
                live_room = self.local.room_id;
                live = self
                    .app
                    .upgrade()
                    .map(|app| app.scoped_room_runtime.subscribe_live(live_room));
            }
            let next_dial = self.next_dial_at();
            let local_account_id = self.local.account_id;
            let step = tokio::select! {
                biased;
                session_end = &mut session => {
                    if let Ok(Err(error)) = session_end {
                        tracing::debug!(?error, "scoped voice links: the voice session failed");
                    }
                    Step::Stop
                }
                link = inbound.recv() => link.map_or(Step::Stop, Step::Inbound),
                outcome = dials.recv() => outcome.map_or(Step::Stop, Step::Dialed),
                link_end = ended.recv() => link_end.map_or(Step::Stop, Step::Ended),
                changed = changes.changed() => {
                    if changed.is_ok() { Step::Changed } else { Step::Stop }
                }
                admission = next_admission(&mut live) => Step::Admission(admission),
                change = next_blocks_change(&mut invalidations, local_account_id) => {
                    Step::Blocks(change)
                }
                change = next_authority_change(&mut authority_changes) => {
                    Step::Authority(change)
                }
                _ = recheck.tick() => Step::Recheck,
                () = until(next_dial) => Step::DialDue,
                () = activity.changed() => Step::Speaking,
                () = until(speaking_changes) => Step::Speaking,
            };
            flow = match step {
                Step::Stop => Flow::Stop,
                Step::Inbound(link) => self.install(link).await,
                Step::Dialed(outcome) => self.dialed(outcome).await,
                Step::Ended(link_end) => {
                    self.link_ended(link_end);
                    Flow::Continue
                }
                Step::Changed | Step::Recheck => self.refresh().await,
                Step::Admission(Ok(admission)) => {
                    let may_change_standing = admission
                        .operations
                        .iter()
                        .any(|admitted| voice_presence::changes_standing(&admitted.operation));
                    if may_change_standing {
                        self.refresh().await
                    } else {
                        Flow::Continue
                    }
                }
                // What the manager missed may have changed anyone's standing.
                Step::Admission(Err(broadcast::error::RecvError::Lagged(_))) => {
                    self.refresh().await
                }
                Step::Admission(Err(broadcast::error::RecvError::Closed)) => {
                    live = None;
                    Flow::Continue
                }
                // A lagging receiver may have missed a block.
                Step::Blocks(Ok(()) | Err(broadcast::error::RecvError::Lagged(_))) => {
                    self.refresh().await
                }
                Step::Blocks(Err(broadcast::error::RecvError::Closed)) => {
                    invalidations = None;
                    Flow::Continue
                }
                // A lagging receiver may have missed a revoke.
                Step::Authority(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {
                    self.refresh().await
                }
                Step::Authority(Err(broadcast::error::RecvError::Closed)) => {
                    authority_changes = None;
                    Flow::Continue
                }
                Step::DialDue => {
                    self.start_due_dials();
                    Flow::Continue
                }
                // Who speaks is read again at the top of the loop.
                Step::Speaking => Flow::Continue,
            };
        }
        // The session closes every link it holds as it stops; a dial still
        // in flight closes its link as its outcome is dropped.
        self.stop.cancel();
        if let Some(app) = self.app.upgrade() {
            app.screen_share_runtime.leave(self.share_key());
            let mut state = app.scoped_voice_links.state();
            if state.media.as_ref().map(|media| media.id) == Some(self.media) {
                state.media = None;
            }
            if state.media.is_none() {
                app.scoped_voice_links.publish_detached();
            }
        }
    }

    fn local_key(&self) -> PeerKey {
        (self.local.account_id, self.local.device.device_id())
    }

    /// The call the screen share hub serves: this participation.
    const fn share_key(&self) -> ShareScopeKey {
        ShareScopeKey::Space {
            room_id: self.local.room_id,
            channel_id: self.local.channel_id,
            join_id: self.local.join_id,
        }
    }

    /// This participation as the screen share hub's call; going live shows
    /// in its presence.
    fn share_scope(&self) -> ShareScope {
        let app = self.app.clone();
        ShareScope {
            key: self.share_key(),
            local: StreamPeer {
                account_id: self.local.account_id,
                device_id: self.local.device.device_id(),
            },
            device: Arc::clone(&self.local.device),
            room_id: self.local.room_id,
            channel_id: self.local.channel_id,
            relay_tree: true,
            may_share: false,
            on_live: Arc::new(move |live| {
                if let Some(app) = app.upgrade() {
                    voice_presence::set_streaming(&app, live);
                }
            }),
        }
    }

    /// The link numbered `serial` at the screen share hub leaves it.
    fn detach_share(&self, serial: Option<u64>) {
        if let (Some(serial), Some(app)) = (serial, self.app.upgrade()) {
            app.screen_share_runtime
                .detach_link(self.share_key(), serial);
        }
    }

    /// Follows the book and the Space state: stops once this device takes
    /// part nowhere, links again from scratch once it joined another channel
    /// or took part anew, and keeps exactly the participants of its channel
    /// with voice standing as peers, their standing and its own server mute
    /// current.
    async fn refresh(&mut self) -> Flow {
        let Some(app) = self.app.upgrade() else {
            return Flow::Stop;
        };
        let presence = app.scoped_room_runtime.voice_presence();
        let Some(local) = presence.local_participation() else {
            return Flow::Stop;
        };
        let Some((local_speaks, desired)) = channel_peers(&app, &local) else {
            return Flow::Continue;
        };
        let blocked = blocks::blocked_accounts(&app);
        drop(app);

        let relink = local.room_id != self.local.room_id
            || local.channel_id != self.local.channel_id
            || local.join_id != self.local.join_id;
        if relink {
            // Another channel, or a new join: every link closes and the
            // device links again there.
            let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
            for key in keys {
                self.drop_peer(key).await;
            }
        }
        self.local = local;
        self.controls.set_server_muted(!local_speaks);
        if let Some(app) = self.app.upgrade() {
            let screen_share = &app.screen_share_runtime;
            if relink {
                screen_share.enter(self.share_scope());
            }
            screen_share.set_may_share(self.share_key(), local_speaks);
            screen_share.set_blocked(self.share_key(), (*blocked).clone());
        }
        let gone: Vec<PeerKey> = self
            .peers
            .iter()
            .filter(|(key, peer)| {
                desired
                    .get(*key)
                    .is_none_or(|(participation, _)| *participation != peer.participation)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in gone {
            self.drop_peer(key).await;
        }
        let local_key = self.local_key();
        for (key, (participation, heard)) in desired {
            let peer = self
                .peers
                .entry(key)
                .or_insert_with(|| Peer::new(participation, local_key < key));
            if let PeerState::Linked(linked) = &peer.state {
                linked.heard.store(heard, Ordering::Release);
            }
        }
        Flow::Continue
    }

    /// Forgets a peer: its link, if open, closes `DONE` and leaves the
    /// session; a dial in flight closes its link as it lands.
    async fn drop_peer(&mut self, key: PeerKey) {
        let Some(peer) = self.peers.remove(&key) else {
            return;
        };
        if let PeerState::Linked(linked) = peer.state {
            self.detach_share(linked.share_serial);
            let _ = self.links.remove(linked.engine_link).await;
        }
    }

    /// When the next dial falls due, while a dial may start.
    fn next_dial_at(&self) -> Option<Instant> {
        if self.dials_in_flight >= MAX_DIALS_IN_FLIGHT {
            return None;
        }
        self.peers
            .values()
            .filter_map(|peer| match peer.state {
                PeerState::Waiting { at, .. } => Some(at),
                _ => None,
            })
            .min()
    }

    /// Starts every dial that fell due, earliest first, as long as dials may
    /// start; one that cannot start waits its backoff.
    fn start_due_dials(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let now = Instant::now();
        let mut due: Vec<(Instant, PeerKey)> = self
            .peers
            .iter()
            .filter_map(|(key, peer)| match peer.state {
                PeerState::Waiting { at, .. } if at <= now => Some((at, *key)),
                _ => None,
            })
            .collect();
        due.sort();
        for (_, key) in due {
            if self.dials_in_flight >= MAX_DIALS_IN_FLIGHT {
                return;
            }
            if self.dial(&app, key).is_none() {
                self.retry(key, ScopedVoiceLinkRetry::Failed);
            }
        }
    }

    /// Dials `key`'s device in a task of its own; `None` when the dial could
    /// not start (no transport, no known device or endpoint yet).
    fn dial(&mut self, app: &Arc<HubApp>, key: PeerKey) -> Option<()> {
        let dialer = app.scoped_voice_links.dialer()?;
        let participation = self.peers.get(&key)?.participation;
        let entry = peer_device(
            app,
            self.local.room_id,
            participation.account_id,
            participation.device_id,
            participation.device_generation,
        )?;
        let Ok(remote) = endpoint_addr_from_device_route(entry.iroh_endpoint_id, None) else {
            return None;
        };
        let local = participant(app, &self.local)?;
        let attempt = self.next_attempt;
        self.next_attempt = self.next_attempt.wrapping_add(1);
        let capacity = app.scoped_voice_links.capacity.clone();
        let authority = ScopedVoiceLinkAuthority {
            app: self.app.clone(),
        };
        let outcomes = self.dials.clone();
        tokio::spawn(async move {
            let dialed = timeout(
                DIAL_DEADLINE,
                dial_voice_link(&*dialer, remote, &capacity, &local, &authority),
            )
            .await;
            let result = match dialed {
                Ok(Ok(link)) => Ok(link),
                Ok(Err(error)) => Err(DialFailure::of(&error)),
                Err(_) => Err(DialFailure::Failed),
            };
            let _ = outcomes.send(DialOutcome {
                key,
                attempt,
                result,
            });
        });
        self.peers.get_mut(&key)?.state = PeerState::Dialing { attempt };
        self.dials_in_flight += 1;
        Some(())
    }

    /// Takes a dial's outcome: its link joins the session, a `BUSY` refusal
    /// waits its hint, any other failure its backoff. An outcome for a peer
    /// no longer dialed under that attempt closes its link.
    async fn dialed(&mut self, outcome: DialOutcome) -> Flow {
        self.dials_in_flight = self.dials_in_flight.saturating_sub(1);
        let DialOutcome {
            key,
            attempt,
            result,
        } = outcome;
        let current = self.peers.get(&key).is_some_and(|peer| {
            matches!(peer.state, PeerState::Dialing { attempt: dialing } if dialing == attempt)
        });
        if !current {
            if let Ok(link) = result {
                close_later(Arc::new(link), VoiceLinkCloseReason::DONE);
            }
            return Flow::Continue;
        }
        match result {
            Ok(link) => self.install(link).await,
            Err(DialFailure::Busy { retry_after }) => {
                if let Some(peer) = self.peers.get_mut(&key) {
                    peer.state = PeerState::Waiting {
                        at: Instant::now() + retry_after,
                        reason: Some(ScopedVoiceLinkRetry::Busy),
                    };
                }
                Flow::Continue
            }
            Err(DialFailure::Failed) => {
                self.retry(key, ScopedVoiceLinkRetry::Failed);
                Flow::Continue
            }
        }
    }

    /// Whether a link whose hellos are `local` and `hello` joins this
    /// device's current participation to a participant it links to now.
    fn wants(&self, local: &VoiceLinkHello, hello: &VoiceLinkHello) -> bool {
        local.room_id == self.local.room_id
            && local.channel_id == self.local.channel_id
            && local.join_id == self.local.join_id
            && self
                .peers
                .get(&(hello.account_id, hello.device_id))
                .is_some_and(|peer| peer.participation.join_id == hello.join_id)
    }

    /// Joins an open link, dialed or accepted, to the session: only a link
    /// from this device's current participation to a peer it links to now,
    /// and only one per peer device (see the module doc's "Authority").
    async fn install(&mut self, link: VoiceLink) -> Flow {
        let local = *link.local_hello();
        let hello = *link.peer_hello();
        if !self.wants(&local, &hello) {
            // The book may hold the peer's state since the last refresh.
            let flow = self.refresh().await;
            if flow == Flow::Stop || !self.wants(&local, &hello) {
                close_later(Arc::new(link), VoiceLinkCloseReason::DONE);
                return flow;
            }
        }
        let key = (hello.account_id, hello.device_id);
        let initiator = {
            let initiator = link.transcript().initiator;
            (initiator.account_id, initiator.device_id)
        };
        let replaced = match self.peers.get(&key).map(|peer| &peer.state) {
            // The link whose initiator is the lower stays; of two from one
            // initiator, the newer.
            Some(PeerState::Linked(existing)) if initiator > existing.initiator => {
                close_later(Arc::new(link), VoiceLinkCloseReason::DONE);
                return Flow::Continue;
            }
            Some(PeerState::Linked(existing)) => {
                Some((existing.engine_link, existing.share_serial))
            }
            _ => None,
        };
        if let Some((engine_link, share_serial)) = replaced {
            if let Some(peer) = self.peers.get_mut(&key) {
                peer.state = PeerState::AwaitingPeer;
            }
            self.detach_share(share_serial);
            let _ = self.links.remove(engine_link).await;
        }
        let Some(app) = self.app.upgrade() else {
            close_later(Arc::new(link), VoiceLinkCloseReason::DONE);
            return Flow::Stop;
        };
        let Some(entry) = peer_device(
            &app,
            hello.room_id,
            hello.account_id,
            hello.device_id,
            hello.device_generation,
        ) else {
            close_later(Arc::new(link), VoiceLinkCloseReason::UNAUTHORIZED);
            self.retry(key, ScopedVoiceLinkRetry::Failed);
            return Flow::Continue;
        };
        let standing = voice_standing(&app, hello.room_id, hello.channel_id, hello.account_id);
        let blocked = blocks::is_blocked(&app, hello.account_id);
        let heard = standing == Some(ScopedVoiceStanding::Speak) && !blocked;
        let link = Arc::new(link);
        let carrier = Arc::new(VoiceLinkCarrier::new(
            Arc::clone(&link),
            entry.encryption_public_key,
        ));
        let shared = app
            .screen_share_runtime
            .attach_link(self.share_key(), carrier, blocked);
        drop(app);
        let (share_serial, stream_inbox) = match shared {
            Some((serial, inbox)) => (Some(serial), Some(inbox)),
            None => (None, None),
        };
        let heard = Arc::new(AtomicBool::new(heard));
        let setup = SpaceLinkSetup {
            link: Arc::clone(&link),
            local_device: Arc::clone(&self.local.device),
            peer_encryption_public_key: entry.encryption_public_key,
            peer_heard: Arc::clone(&heard),
            ended: self.ended.clone(),
            stream_inbox,
        };
        match self.links.add_space_link(setup).await {
            Ok(engine_link) => {
                if let Some(peer) = self.peers.get_mut(&key) {
                    peer.state = PeerState::Linked(Linked {
                        link,
                        engine_link,
                        initiator,
                        heard,
                        share_serial,
                    });
                    peer.backoff = RETRY_BACKOFF_FIRST;
                }
            }
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "scoped voice links: a link did not join the session"
                );
                self.detach_share(share_serial);
                close_later(link, VoiceLinkCloseReason::DONE);
                self.retry(key, ScopedVoiceLinkRetry::Failed);
            }
        }
        Flow::Continue
    }

    /// The peer whose open link is `engine_link` in the session.
    fn peer_linked_by(&self, engine_link: VoiceLinkId) -> Option<PeerKey> {
        self.peers.iter().find_map(|(key, peer)| match &peer.state {
            PeerState::Linked(linked) if linked.engine_link == engine_link => Some(*key),
            _ => None,
        })
    }

    /// A link left the session by itself: dialed again after the usual
    /// backoff, or awaited from the peer.
    fn link_ended(&mut self, link_end: SpaceLinkEnded) {
        let Some(key) = self.peer_linked_by(link_end.link) else {
            // A link this manager removed itself.
            return;
        };
        if let Some(PeerState::Linked(linked)) = self.peers.get(&key).map(|peer| &peer.state) {
            self.detach_share(linked.share_serial);
        }
        self.retry(key, ScopedVoiceLinkRetry::Failed);
    }

    /// `key`'s dial failed or its link ended after `reason`: the dialing
    /// side dials again after the backoff, the other awaits the peer's dial.
    fn retry(&mut self, key: PeerKey, reason: ScopedVoiceLinkRetry) {
        let Some(peer) = self.peers.get_mut(&key) else {
            return;
        };
        if !peer.dials {
            peer.state = PeerState::AwaitingPeer;
            return;
        }
        let base = peer.backoff;
        peer.backoff = (base * 2).min(RETRY_BACKOFF_MAX);
        peer.state = PeerState::Waiting {
            at: Instant::now() + jittered(base),
            reason: Some(reason),
        };
    }

    /// Shows how each link stands to [`ScopedRoomUseCases::voice_links`] and
    /// its followers.
    fn publish(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let local = self.local_key();
        let status: BTreeMap<PeerKey, LinkStatus> = self
            .peers
            .iter()
            .map(|(key, peer)| (*key, peer.status(local)))
            .collect();
        let mut state = app.scoped_voice_links.state();
        if let Some(media) = state.media.as_mut().filter(|media| media.id == self.media) {
            let statuses = link_statuses(&status);
            media.status = status;
            publish_changed(&app.scoped_voice_links.links, statuses);
        }
    }

    /// Shows who speaks now to [`ScopedRoomUseCases::voice_speakers`] (see
    /// the module doc's "Speaking"); returns when the first speaker stops
    /// counting unless it speaks again.
    fn publish_speakers(&self) -> Option<Instant> {
        let app = self.app.upgrade()?;
        let speaking = self.controls.activity().speaking(Instant::now());
        let self_muted: BTreeSet<AccountId> = app
            .scoped_room_runtime
            .voice_presence()
            .participants(self.local.room_id, self.local.channel_id)
            .into_iter()
            .filter(|participant| participant.muted)
            .map(|participant| participant.account_id)
            .collect();
        let linked: BTreeMap<VoiceLinkId, PeerKey> = self
            .peers
            .iter()
            .filter_map(|(key, peer)| match &peer.state {
                PeerState::Linked(linked) => Some((linked.engine_link, *key)),
                _ => None,
            })
            .collect();
        let mut speakers = Vec::new();
        let mut first_stop: Option<Instant> = None;
        if let Some(stops) = speaking.local.filter(|_| !self.controls.is_muted()) {
            speakers.push(self.local_key());
            first_stop = Some(stops);
        }
        for (link, stops) in speaking.links {
            let Some(key) = linked.get(&link) else {
                continue;
            };
            if self_muted.contains(&key.0) {
                continue;
            }
            speakers.push(*key);
            first_stop = Some(first_stop.map_or(stops, |first| first.min(stops)));
        }
        speakers.sort_unstable();
        let state = app.scoped_voice_links.state();
        if state
            .media
            .as_ref()
            .is_some_and(|media| media.id == self.media)
        {
            publish_changed(&app.scoped_voice_links.speakers, speakers);
        }
        first_stop
    }
}

/// The next admission of the Space the manager follows, or never without
/// one.
async fn next_admission(
    live: &mut Option<broadcast::Receiver<ScopedLiveAdmission>>,
) -> Result<ScopedLiveAdmission, broadcast::error::RecvError> {
    match live {
        Some(live) => live.recv().await,
        None => std::future::pending().await,
    }
}

/// Resolves once an invalidation of `invalidations` may have changed the
/// blocks of `local_account_id` (`blocks::changes_blocks`), passing over
/// every other; never without a receiver.
async fn next_blocks_change(
    invalidations: &mut Option<broadcast::Receiver<StateInvalidation>>,
    local_account_id: AccountId,
) -> Result<(), broadcast::error::RecvError> {
    let Some(invalidations) = invalidations else {
        return std::future::pending().await;
    };
    loop {
        let invalidation = invalidations.recv().await?;
        if blocks::changes_blocks(&invalidation, local_account_id) {
            return Ok(());
        }
    }
}

/// The next account whose authority changed
/// ([`super::registry::ScopedAuthorityChanges`]), or never without a receiver.
async fn next_authority_change(
    changes: &mut Option<broadcast::Receiver<AccountId>>,
) -> Result<AccountId, broadcast::error::RecvError> {
    match changes {
        Some(changes) => changes.recv().await,
        None => std::future::pending().await,
    }
}

/// Resolves at `deadline`, or never without one.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
