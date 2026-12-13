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
//! lower (account id, device id). A link a share needs on demand is the
//! exception: the side the other feeds dials it -- a camera's viewer, which
//! its publisher knows only once the watch reaches it, and a relaying viewer
//! to its parent -- and the feeding side waits for that dial; where each
//! feeds the other, the lower dials. A first dial waits a random 0 to
//! 1,500 ms, and at most [`MAX_DIALS_IN_FLIGHT`] dials run at once. A failed
//! dial, or a link that fails, is dialed again after a jittered backoff
//! doubling from 1 to 30 seconds; a `BUSY` refusal waits the retry hint it
//! carries. A link carries audio over whatever path it has, direct or
//! relayed, so it is never closed, or retried, for lacking a direct one. A
//! device of this device's own account is never dialed.
//!
//! ## Connection lost
//!
//! V1/F4: a call that cannot be heard does not stay open. While other
//! participants are expected -- live in the voice book with standing -- and
//! no link to any of them is up, or, once that happened, this device's own
//! endpoint has no network path (a connected home relay or a direct
//! address), the call shows [`ScopedVoiceCallNotice::LinksDown`]. A link
//! coming up within [`LINKLESS_DEADLINE`] resumes it as before; past it the
//! device leaves the call through [`ScopedRoomUseCases::leave_voice`], which
//! stops the media and with it the microphone, and the call shows
//! [`ScopedVoiceCallNotice::ConnectionLost`]. When the expected peers' voice
//! states expire ([`VOICE_STATE_EXPIRY_MS`]) nobody is expected, so the call
//! is solo and never ends this way; nor does a device alone in its channel.
//! A call this device was refused is not linkless and keeps its refusal
//! notice.
//!
//! ## Inbound
//!
//! The account's protocol server registers the voice link ALPN on the shared
//! router and hands its receiver here ([`attach_voice_link_transport`]); one
//! task drains it for as long as the router lives and answers each link in
//! a task of its own. One [`VoiceLinkCapacity`] per device counts dials and
//! accepts together, and (BE-01) the router admits every inbound link into
//! it before anything is done for it ([`voice_link_capacity`]): each waits
//! for its handshake among a bounded number of pending links, by a deadline,
//! and the answers still running when the router's channel closes are
//! aborted, which closes their connections.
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
//!
//! In a large call a participant does not link to everyone, so a share's
//! links stand on demand (P-VOICE-FORWARDERS section 3.12): every
//! participant links to every sharer, a sharer to everyone, and a relaying
//! viewer to the parent and children the hub asks for. A participant takes
//! such a link from any other of the call, too. These links carry no voice
//! ([`LinkRole::ShareOnly`]) and close [`SHARE_LINGER`] after the share or
//! watch that wanted them ends. Forwarding reserves its share of the upload
//! first; a share's children get what is left.
//!
//! ## Large calls
//!
//! P-VOICE-FORWARDERS: past ten participants a call runs on forwarders
//! (`audio_runtime::voice_forwarding`). At each step the manager reads the
//! channel's voice states as the call's members and follows its mode, claims
//! or retires forwarding, and reports its capacity in its own voice state.
//! A forwarder links to everyone; any other participant, once its home
//! forwarder has fed it for two seconds, links only to the forwarders. It
//! attaches to the forwarder its link reaches best, moves when that one
//! leaves, stalls, retires or finds it struggling, and leaves the call when
//! every forwarder refuses it as a new joiner. Each change reaches the voice
//! session as its [`ForwardingPlan`], and how the call stands reaches the
//! application as a [`ScopedVoiceCallStatus`].

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    manifest::ActiveDeviceEntry,
    soundboard::{SoundboardRunId, SoundboardScope},
    voice_link::{
        ForwardControl, ForwardDetachReason, ForwardRefusal, VoiceLinkCloseReason, VoiceLinkHello,
        VoiceLinkRole, VoiceLinkTranscript,
    },
    voice_state::VoiceJoinId,
    wire::Ed25519PublicKey,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    AuthenticatedTransportPeer, HubTransportPath, ScopedLinkError, endpoint_addr_from_device_route,
    voice_link::{
        InboundVoiceLink, VoiceLink, VoiceLinkAuthority, VoiceLinkCapacity, VoiceLinkDialer,
        VoiceLinkError, VoiceLinkParticipant, accept_voice_link, dial_voice_link,
    },
};
use hub_room::ScopedVoiceStanding;
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior, interval_at, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    HubApp, LiveAudioMediaIo, LiveAudioTransportError, StateInvalidation, StreamPeer, VoiceLinkId,
    VoiceSessionLinks, VoiceSessionReport,
    audio_runtime::{
        CallMode, ClaimStep, Directed, ForwardEvent, ForwardInbound, ForwarderElection,
        ForwardingPlan, ForwardingSettings, HomeCandidate, LinkRole, LiveAudioMediaControls,
        LocalSpeech, ModeTracker, RemoteControl, ScreenShareState, ShareScope, ShareScopeKey,
        SpaceLinkEnded, SpaceLinkSetup, VoiceLinkCarrier, VoiceSpeaker, home_order, over_the_cap,
        relayed_slots, reported_capacity, spawn_voice_session, start_voice_session, voice_reserve,
        voice_upload_bps,
    },
};

use super::{
    ScopedRoomUseCases, blocks, governance, member_moderation,
    projection::{ScopedVoiceLinkRetry, ScopedVoiceLinkState, ScopedVoiceLinkStatus},
    registry::ScopedLiveAdmission,
    voice_presence::{self, LocalVoiceParticipation, VoiceParticipation, presence_now_ms},
    voice_soundboard::space_soundboard,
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
/// How long a forward attachment waits for its answer before the next
/// forwarder is tried.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a listener keeps its mesh links after its home first feeds it,
/// and its home after a call returns to a mesh, so the switch is not heard.
const SWITCH_OVERLAP: Duration = Duration::from_secs(2);
/// How long a retiring forwarder goes on feeding its listeners.
const RETIRE_LINGER: Duration = Duration::from_secs(10);
/// The least time between two capacity changes this device reports.
const CAPACITY_REPUBLISH: Duration = Duration::from_secs(10);
/// How long the struggling notice shows after a move.
const STRUGGLING_SHOWN: Duration = Duration::from_secs(10);
/// How long a large call's link a screen share opened outlives the share or
/// watch that wanted it; the backstop recheck closes it.
const SHARE_LINGER: Duration = Duration::from_secs(30);
/// V1: how long a call may have no link up while others are expected
/// before this device leaves it (see the module doc's "Connection lost").
const LINKLESS_DEADLINE: Duration = Duration::from_secs(90);

/// A participant device: its account and device ids, the order pairing
/// compares.
type PeerKey = (AccountId, DeviceId);

/// The other participants of this device's channel with voice standing.
type ChannelPeers = BTreeMap<PeerKey, ChannelPeer>;

/// One other participant of this device's channel with voice standing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChannelPeer {
    participation: VoiceParticipation,
    /// Its standing is Speak: it is heard, and a forwarder forwards it.
    speaks: bool,
    /// It speaks and the local account has not blocked it: this device
    /// plays its frames.
    heard: bool,
    streams: bool,
}

/// Why a large voice call could not take this device (P-VOICE-FORWARDERS
/// section 3.10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedVoiceCallFull {
    /// The call holds 75 already.
    Participants,
    /// Its members' connections cannot carry one more.
    Capacity,
    /// A member's build takes no forwarded audio, and a call stays a mesh of
    /// at most ten while it is there.
    NeedsUpdate,
}

/// What this device's user should know of the call it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedVoiceCallNotice {
    /// This device left the call: it was full.
    Full(ScopedVoiceCallFull),
    /// Its connection struggles: it hears fewer people at once.
    Struggling,
    /// The forwarder its audio came from went away; another is being found.
    Reconnecting,
    /// V1: no link to any other participant is up; the call resumes if one
    /// comes back within [`LINKLESS_DEADLINE`].
    LinksDown,
    /// V1: this device left the call: no link came back within
    /// [`LINKLESS_DEADLINE`].
    ConnectionLost,
}

/// How this device's voice call stands (P-VOICE-FORWARDERS).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedVoiceCallStatus {
    /// The call runs on forwarders.
    pub forwarded: bool,
    /// How many people this device relays the call to.
    pub relaying_for: usize,
    pub notice: Option<ScopedVoiceCallNotice>,
}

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
    /// How the call stands, for [`ScopedRoomUseCases::voice_call_status`].
    call: watch::Sender<ScopedVoiceCallStatus>,
}

impl Default for ScopedVoiceLinks {
    fn default() -> Self {
        Self {
            capacity: VoiceLinkCapacity::default(),
            state: Mutex::default(),
            links: watch::Sender::new(Vec::new()),
            speakers: watch::Sender::new(Vec::new()),
            call: watch::Sender::new(ScopedVoiceCallStatus::default()),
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
    /// Where the person's word about a large call reaches the manager.
    forward_events: mpsc::UnboundedSender<ForwardEvent>,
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

    /// Test-only: shows `notice` as the call's status.
    #[cfg(test)]
    pub(super) fn show_call_notice_for_test(&self, notice: Option<ScopedVoiceCallNotice>) {
        publish_changed(
            &self.call,
            ScopedVoiceCallStatus {
                notice,
                ..ScopedVoiceCallStatus::default()
            },
        );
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
        // Why the call was left stays shown.
        self.call.send_if_modified(|call| {
            let left = ScopedVoiceCallStatus {
                notice: call.notice.filter(|notice| {
                    matches!(
                        notice,
                        ScopedVoiceCallNotice::Full(_) | ScopedVoiceCallNotice::ConnectionLost
                    )
                }),
                ..ScopedVoiceCallStatus::default()
            };
            let changed = *call != left;
            *call = left;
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
        let soundboard = space_soundboard(&self.app, &local);
        let (session, links) =
            start_voice_session(&self.app, local.device.device_id(), media, soundboard)?;
        let session = spawn_voice_session(session);
        let (inbound, inbound_rx) = mpsc::unbounded_channel();
        let (forward_events, forward_events_rx) = mpsc::unbounded_channel();
        state.attached = state.attached.saturating_add(1);
        let id = state.attached;
        state.media = Some(AttachedMedia {
            id,
            inbound,
            controls: controls.clone(),
            stop: stop.clone(),
            status: BTreeMap::new(),
            forward_events: forward_events.clone(),
        });
        drop(state);
        publish_changed(
            &self.app.scoped_voice_links.call,
            ScopedVoiceCallStatus::default(),
        );
        let (dials, dials_rx) = mpsc::unbounded_channel();
        let (ended, ended_rx) = mpsc::unbounded_channel();
        let (forward_inbox, forward_inbox_rx) = crate::audio_runtime::forward_control_inbox();
        let capacity = local_capacity(&self.app, 2);
        let manager = LinkManager {
            app: Arc::downgrade(&self.app),
            media: id,
            links,
            controls,
            stop,
            local,
            peers: BTreeMap::new(),
            channel: BTreeMap::new(),
            dials_in_flight: 0,
            next_attempt: 0,
            dials,
            ended,
            forward_inbox,
            call: LargeCall::new(capacity, forward_events),
            share_links: BTreeMap::new(),
            linkless_since: None,
        };
        tokio::spawn(manager.run(
            session,
            inbound_rx,
            dials_rx,
            ended_rx,
            Forwarding {
                inbox: forward_inbox_rx,
                events: forward_events_rx,
            },
        ));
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

    /// How this device's voice call stands (P-VOICE-FORWARDERS): whether it
    /// runs on forwarders, how many people this device relays it to, and
    /// what its user should know. After a call is left for being full, the
    /// notice stays until media is attached again.
    #[must_use]
    pub fn voice_call_status(&self) -> ScopedVoiceCallStatus {
        *self.app.scoped_voice_links.call.borrow()
    }

    /// Follows [`Self::voice_call_status`]: the value moves only when it
    /// changes.
    #[must_use]
    pub fn subscribe_voice_call_status(&self) -> watch::Receiver<ScopedVoiceCallStatus> {
        self.app.scoped_voice_links.call.subscribe()
    }

    /// "Try another route" (P-VOICE-FORWARDERS section 6): in a call on
    /// forwarders, this device takes its audio from another forwarder than
    /// its home now, should that one withhold voices. `false` without media
    /// attached.
    pub fn try_another_voice_route(&self) -> bool {
        self.app
            .scoped_voice_links
            .state()
            .media
            .as_ref()
            .is_some_and(|media| {
                media
                    .forward_events
                    .send(ForwardEvent::AnotherRoute)
                    .is_ok()
            })
    }

    /// Test-only: closes this device's open voice link to `peer`, as a
    /// connection that failed does, so the manager links again.
    #[cfg(test)]
    pub(super) fn close_voice_link_for_test(&self, account_id: AccountId, device_id: DeviceId) {
        let link = self
            .app
            .scoped_voice_links
            .state()
            .media
            .as_ref()
            .and_then(|media| match media.status.get(&(account_id, device_id)) {
                Some(LinkStatus::Connected { link, .. }) => Some(Arc::clone(link)),
                _ => None,
            });
        if let Some(link) = link {
            close_later(link, VoiceLinkCloseReason::DONE);
        }
    }
}

/// The capacity step this device reports while the call it is in has
/// `forwarders` forwarders (P-VOICE-FORWARDERS section 3.2): none on a phone,
/// in privacy mode or with relaying turned off. It counts on the upload the
/// hub measured, else on the voice estimate ([`voice_upload_bps`]), never on
/// the screen-share advisory one.
pub(super) fn local_capacity(app: &Arc<HubApp>, forwarders: usize) -> u8 {
    let screen_share = app.screen_share();
    let relay = screen_share.relay_settings();
    let settings = ForwardingSettings {
        desktop: cfg!(not(any(target_os = "android", target_os = "ios"))),
        help_relay: relay.help_relay,
        privacy_mode: relay.privacy_mode,
    };
    let upload = voice_upload_bps(screen_share.measured_upload_bps());
    reported_capacity(settings, upload, forwarders)
}

/// The device's voice link capacity, which its router admits inbound links
/// into (`hub_net::voice_link::IrohVoiceLinkAcceptHandler::channel`) and its
/// dials and accepts share.
pub(crate) fn voice_link_capacity(app: &HubApp) -> VoiceLinkCapacity {
    app.scoped_voice_links.capacity.clone()
}

/// Takes the account's voice link transport: `dialer` dials from its
/// endpoint, and every link its router admits arrives on `inbound`, which
/// one task drains for as long as the router lives. A later transport
/// replaces this one; the dialer is forgotten by
/// [`detach_voice_link_transport`] with the number returned here, or once
/// its router is gone.
pub(crate) fn attach_voice_link_transport(
    app: &Arc<HubApp>,
    dialer: Arc<dyn VoiceLinkDialer>,
    inbound: mpsc::Receiver<InboundVoiceLink>,
) -> u64 {
    let transport = {
        let mut state = app.scoped_voice_links.state();
        state.transports = state.transports.saturating_add(1);
        state.transport = Some((state.transports, dialer));
        state.transports
    };
    tokio::spawn(drain_inbound(Arc::downgrade(app), transport, inbound));
    transport
}

/// Forgets the dialer attached as `transport`, and with it the clone of its
/// endpoint it holds, so the network that stops the endpoint lets go of it
/// at once; nothing once another transport replaced it.
pub(crate) fn detach_voice_link_transport(app: &HubApp, transport: u64) {
    let detached = {
        let mut state = app.scoped_voice_links.state();
        if state
            .transport
            .as_ref()
            .is_some_and(|(attached, _)| *attached == transport)
        {
            state.transport.take()
        } else {
            None
        }
    };
    drop(detached);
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

/// Answers every inbound link of one transport, each in a task of its own
/// that ends by the link's deadline, until its router closes the channel;
/// the answers still running then are aborted, closing their links.
async fn drain_inbound(
    app: Weak<HubApp>,
    transport: u64,
    mut inbound: mpsc::Receiver<InboundVoiceLink>,
) {
    let mut answering = JoinSet::new();
    loop {
        tokio::select! {
            link = inbound.recv() => {
                let Some(link) = link else { break };
                if app.strong_count() == 0 {
                    return;
                }
                let authority = ScopedVoiceLinkAuthority { app: app.clone() };
                answering.spawn(async move {
                    match accept_voice_link(link, &authority).await {
                        Ok(link) => authority.deliver(link),
                        Err(error) => {
                            tracing::debug!(
                                ?error,
                                "scoped voice links: an inbound link did not open"
                            );
                        }
                    }
                });
            }
            Some(_) = answering.join_next(), if !answering.is_empty() => {}
        }
    }
    drop(answering);
    if let Some(app) = app.upgrade() {
        detach_voice_link_transport(&app, transport);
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
/// lists; `None` when the Space state could not be read.
fn channel_peers(
    app: &Arc<HubApp>,
    local: &LocalVoiceParticipation,
) -> Option<(bool, bool, ChannelPeers)> {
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
    // Moderation pack: a member in timeout is heard by nobody.
    let local_speaks = member_moderation::speaks_now(&state, local.account_id, channel_id);
    let local_streams = member_moderation::streams_now(&state, local.account_id, channel_id);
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
            let speaks = standing == ScopedVoiceStanding::Speak
                && member_moderation::speaks_now(&state, participation.account_id, channel_id);
            let heard = speaks && !blocked.contains(&participation.account_id);
            Some((
                key,
                ChannelPeer {
                    participation,
                    speaks,
                    heard,
                    streams: member_moderation::streams_now(
                        &state,
                        participation.account_id,
                        channel_id,
                    ),
                },
            ))
        })
        .collect();
    Some((local_speaks, local_streams, peers))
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
    /// This device dials it: this device's key is lower of the pair, or a
    /// watch or relay of this device needs the link now.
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
    forward_replies: crate::audio_runtime::ForwardReplyWriter,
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

    /// Follows a changed pairing: a peer only awaited that this device now
    /// needs a link to is dialed at once. A dial already waiting or under
    /// way is left as it is, so a want that comes and goes never cancels it.
    fn follow_pairing(&mut self, dials: bool) {
        if self.dials == dials {
            return;
        }
        self.dials = dials;
        if dials && matches!(self.state, PeerState::AwaitingPeer) {
            self.state = PeerState::Waiting {
                at: Instant::now(),
                reason: None,
            };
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

/// The viewers this device feeds itself: the root children of its own
/// publications, whose count the tree's fan-out bounds. A viewer under a
/// relaying one is fed by that viewer, not by this device.
pub(super) fn direct_viewers(state: &ScreenShareState) -> BTreeSet<PeerKey> {
    state
        .live
        .values()
        .flat_map(|live| live.viewers.iter())
        .filter(|viewer| viewer.parent.is_none())
        .map(|viewer| (viewer.peer.account_id, viewer.peer.device_id))
        .collect()
}

/// Whether this device dials `key`'s device (see the module doc's
/// "Pairing"): the lower of a pair dials, except that the side fed by a
/// share dials its feeder and the feeder waits, so exactly one dials; where
/// each feeds the other, the lower dials.
pub(super) fn dials_for(local: PeerKey, key: PeerKey, upstream: bool, downstream: bool) -> bool {
    if downstream {
        upstream && local < key
    } else {
        local < key || upstream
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
    /// The peer device refused the voice link protocol (D7). A confirmed
    /// refusal blocks dials for `retry_after`, which the peer waits out; an
    /// unconfirmed one backs off as any failure.
    PeerLacksProtocol {
        retry_after: Option<Duration>,
    },
    Failed,
}

impl DialFailure {
    fn of(error: &VoiceLinkError) -> Self {
        match error {
            VoiceLinkError::Link(ScopedLinkError::PeerLacksProtocol(refusal)) => {
                tracing::debug!(%refusal, "scoped voice links: a peer device refused the protocol");
                Self::PeerLacksProtocol {
                    retry_after: refusal.retry_after(),
                }
            }
            VoiceLinkError::ClosedByPeer {
                reason,
                retry_after_ms: Some(retry_after_ms),
            } if *reason == VoiceLinkCloseReason::BUSY => Self::Busy {
                // NW-60: the hint is the peer's own number; zero would redial at round-trip
                // rate, so it is held to the ordinary backoff's range.
                retry_after: Duration::from_millis(u64::from(*retry_after_ms))
                    .clamp(RETRY_BACKOFF_FIRST, RETRY_BACKOFF_MAX),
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
    /// A peer's forward attachment control (P-VOICE-FORWARDERS).
    Forward(ForwardInbound),
    /// The voice session's word about the large call.
    ForwardEvent(ForwardEvent),
    /// A large call's timer fell due.
    ForwardDue,
    /// V1: no link came back within [`LINKLESS_DEADLINE`].
    Linkless,
}

/// What the voice session and the links tell the manager about a large
/// call.
struct Forwarding {
    inbox: crate::audio_runtime::ForwardControlReceiver,
    events: mpsc::UnboundedReceiver<ForwardEvent>,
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
    /// Every other participant of the channel with voice standing, linked to
    /// or not: a large call's directory.
    channel: ChannelPeers,
    dials_in_flight: usize,
    next_attempt: u64,
    dials: mpsc::UnboundedSender<DialOutcome>,
    ended: mpsc::UnboundedSender<SpaceLinkEnded>,
    forward_inbox: crate::audio_runtime::ForwardControlInbox,
    call: LargeCall,
    /// In a large call, the participants a screen share links this device
    /// to beyond the forwarders, and until when (see the module doc).
    share_links: BTreeMap<PeerKey, Instant>,
    /// V1: since when no link is up while others are expected.
    linkless_since: Option<Instant>,
}

impl LinkManager {
    async fn run(
        mut self,
        mut session: JoinHandle<Result<VoiceSessionReport, LiveAudioTransportError>>,
        mut inbound: mpsc::UnboundedReceiver<VoiceLink>,
        mut dials: mpsc::UnboundedReceiver<DialOutcome>,
        mut ended: mpsc::UnboundedReceiver<SpaceLinkEnded>,
        mut forwarding: Forwarding,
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
        let mut share_wants = app.screen_share_runtime.subscribe_link_wants();
        app.screen_share_runtime.enter(self.share_scope());
        drop(app);
        let mut recheck = interval_at(Instant::now() + RECHECK_INTERVAL, RECHECK_INTERVAL);
        recheck.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let activity = Arc::clone(self.controls.activity());

        let mut flow = self.refresh().await;
        if flow == Flow::Continue {
            flow = self.forward_step().await;
        }
        while flow == Flow::Continue {
            self.publish();
            let speaking_changes = self.publish_speakers();
            let linkless_deadline = self.note_linkless();
            if self.local.room_id != live_room {
                // Joined a channel of another Space: follow its admissions.
                live_room = self.local.room_id;
                live = self
                    .app
                    .upgrade()
                    .map(|app| app.scoped_room_runtime.subscribe_live(live_room));
            }
            let next_dial = self.next_dial_at();
            let forward_due = self.call.next_due();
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
                changed = share_wants.changed() => {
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
                inbound = forwarding.inbox.recv() => inbound.map_or(Step::Stop, Step::Forward),
                event = forwarding.events.recv() => event.map_or(Step::Stop, Step::ForwardEvent),
                () = until(forward_due) => Step::ForwardDue,
                () = until(linkless_deadline) => Step::Linkless,
            };
            let call_step = !matches!(step, Step::Stop | Step::Speaking | Step::DialDue);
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
                Step::Forward(inbound) => {
                    self.forward_inbound(inbound).await;
                    Flow::Continue
                }
                Step::ForwardEvent(event) => {
                    self.forward_event(event).await;
                    Flow::Continue
                }
                // A switch overlap may have ended; the step below reads every
                // other large call timer.
                Step::ForwardDue => self.refresh().await,
                Step::Linkless => self.leave_linkless(),
            };
            if flow == Flow::Continue && call_step {
                flow = self.forward_step().await;
            }
        }
        // The session closes every link it holds as it stops; a dial still
        // in flight closes its link as its outcome is dropped.
        self.stop.cancel();
        if let Some(app) = self.app.upgrade() {
            app.screen_share_runtime.leave(self.share_key());
            app.screen_share_runtime.set_voice_reserve(0, 0);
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
        let join_id = self.local.join_id;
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
                    voice_presence::set_streaming(&app, join_id, live);
                }
            }),
            control: Arc::new(RemoteControl::unsupported()),
        }
    }

    /// The link numbered `serial` at the screen share hub leaves it.
    fn detach_share(&self, serial: Option<u64>) {
        if let (Some(serial), Some(app)) = (serial, self.app.upgrade()) {
            app.screen_share_runtime
                .detach_link(self.share_key(), serial);
        }
    }

    /// Keep an eligible watch through replacement of the underlying link.
    fn interrupt_share(&self, serial: Option<u64>) {
        if let (Some(serial), Some(app)) = (serial, self.app.upgrade()) {
            app.screen_share_runtime
                .interrupt_link(self.share_key(), serial);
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
        let Some((local_speaks, local_streams, channel)) = channel_peers(&app, &local) else {
            return Flow::Continue;
        };
        let blocked = blocks::blocked_accounts(&app);
        let forwarders: BTreeSet<PeerKey> = presence
            .call_members(local.room_id, local.channel_id)
            .into_iter()
            .filter(|member| member.forwarding)
            .map(|member| (member.speaker.account_id, member.speaker.device_id))
            .collect();
        let streamers: BTreeSet<PeerKey> = presence
            .streamers(local.room_id, local.channel_id)
            .into_iter()
            .collect();
        let link_wants = app.screen_share_runtime.link_wants();
        // The viewers this device feeds itself: the tree's root children,
        // whose count its fan-out bounds. A viewer under a relaying one is
        // fed by that viewer, not by this device.
        let viewers = direct_viewers(&app.screen_share().state());
        drop(app);

        let relink = local.room_id != self.local.room_id
            || local.channel_id != self.local.channel_id
            || local.join_id != self.local.join_id;
        if relink {
            // Another channel, or a new join: every link closes and the
            // device links again there, a mesh participant to begin with.
            let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
            for key in keys {
                self.drop_peer(key).await;
            }
            self.call.reset();
            self.share_links.clear();
            // The media stays attached, so the soundboard moves with the
            // device: its plays now belong to this channel and this join.
            let scope = SoundboardScope::space(local.room_id, local.channel_id);
            let run_id = SoundboardRunId::from_bytes(*local.join_id.as_bytes());
            if self
                .links
                .set_soundboard_scope(scope, run_id)
                .await
                .is_err()
            {
                return Flow::Stop;
            }
        }
        // In a large call a participant that forwards nobody links only to
        // the forwarders once its home feeds it, and to whom a screen share
        // needs now or needed within the linger.
        let now = Instant::now();
        let sharing = streamers.contains(&(local.account_id, local.device.device_id()));
        for key in channel.keys() {
            let peer = StreamPeer {
                account_id: key.0,
                device_id: key.1,
            };
            if sharing
                || streamers.contains(key)
                || link_wants.peers.contains(&peer)
                || viewers.contains(key)
            {
                self.share_links.insert(*key, now + SHARE_LINGER);
            }
        }
        self.share_links
            .retain(|key, until| now < *until && channel.contains_key(key));
        let mut desired = channel.clone();
        if !self.call.links_everyone(now) {
            desired.retain(|key, _| forwarders.contains(key) || self.share_links.contains_key(key));
        }
        self.channel = channel;
        self.local = local;
        self.controls.set_server_muted(!local_speaks);
        if let Some(app) = self.app.upgrade() {
            let screen_share = &app.screen_share_runtime;
            if relink {
                screen_share.enter(self.share_scope());
            }
            screen_share.set_may_share(self.share_key(), local_streams);
            screen_share.set_stream_permissions(
                self.share_key(),
                self.channel
                    .iter()
                    .filter(|(_, peer)| peer.streams)
                    .map(|(key, _)| StreamPeer {
                        account_id: key.0,
                        device_id: key.1,
                    })
                    .collect(),
            );
            screen_share.set_blocked(
                self.share_key(),
                self.channel
                    .keys()
                    .map(|peer| peer.0)
                    .filter(|peer| blocked.contains(peer))
                    .collect(),
            );
        }
        let gone: Vec<PeerKey> = self
            .peers
            .iter()
            .filter(|(key, peer)| {
                desired
                    .get(*key)
                    .is_none_or(|channel_peer| channel_peer.participation != peer.participation)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in gone {
            self.drop_peer(key).await;
        }
        let local_key = self.local_key();
        for (key, channel_peer) in desired {
            // A share's link is dialed by the side it feeds, whichever of
            // the pair is lower: the publisher knows a camera's viewer only
            // once the watch reaches it, and a relaying viewer dials its
            // parent.
            let peer = StreamPeer {
                account_id: key.0,
                device_id: key.1,
            };
            let upstream = link_wants.upstream.contains(&peer);
            let downstream = link_wants.downstream.contains(&peer) || viewers.contains(&key);
            let dials = dials_for(local_key, key, upstream, downstream);
            let peer = self
                .peers
                .entry(key)
                .or_insert_with(|| Peer::new(channel_peer.participation, dials));
            peer.follow_pairing(dials);
            if let PeerState::Linked(linked) = &peer.state {
                linked.heard.store(channel_peer.heard, Ordering::Release);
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
            drop(linked.forward_replies);
            self.detach_share(linked.share_serial);
            let _ = self.links.remove(linked.engine_link).await;
        }
        self.call.forget_peer(key);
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
                    // NW-60: a peer that keeps answering BUSY falls onto the ordinary doubling
                    // backoff; its hint only ever lengthens the wait.
                    let base = peer.backoff;
                    peer.backoff = (base * 2).min(RETRY_BACKOFF_MAX);
                    peer.state = PeerState::Waiting {
                        at: Instant::now() + retry_after.max(jittered(base)),
                        reason: Some(ScopedVoiceLinkRetry::Busy),
                    };
                }
                Flow::Continue
            }
            Err(DialFailure::PeerLacksProtocol {
                retry_after: Some(retry_after),
            }) => {
                if let Some(peer) = self.peers.get_mut(&key) {
                    peer.state = PeerState::Waiting {
                        at: Instant::now() + retry_after,
                        reason: Some(ScopedVoiceLinkRetry::Failed),
                    };
                }
                Flow::Continue
            }
            Err(DialFailure::PeerLacksProtocol { retry_after: None } | DialFailure::Failed) => {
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

    /// In a large call a participant this device does not link to may dial
    /// it for a screen share: to watch its stream, or as a relaying viewer's
    /// parent or child. Its link is taken, share-only, for [`SHARE_LINGER`],
    /// longer once the share needs it.
    fn adopt_share_link(&mut self, local: &VoiceLinkHello, hello: &VoiceLinkHello) -> bool {
        let now = Instant::now();
        let key = (hello.account_id, hello.device_id);
        let this_call = local.room_id == self.local.room_id
            && local.channel_id == self.local.channel_id
            && local.join_id == self.local.join_id;
        if !this_call || self.call.links_everyone(now) || self.peers.contains_key(&key) {
            return false;
        }
        let Some(participation) = self
            .channel
            .get(&key)
            .map(|peer| peer.participation)
            .filter(|participation| participation.join_id == hello.join_id)
        else {
            return false;
        };
        self.share_links.insert(key, now + SHARE_LINGER);
        let dials = self.local_key() < key;
        self.peers.insert(key, Peer::new(participation, dials));
        true
    }

    /// Joins an open link, dialed or accepted, to the session: only a link
    /// from this device's current participation to a peer it links to now,
    /// and only one per peer device (see the module doc's "Authority").
    async fn install(&mut self, link: VoiceLink) -> Flow {
        let local = link.local_hello().clone();
        let hello = link.peer_hello().clone();
        if !self.wants(&local, &hello) {
            // The book may hold the peer's state since the last refresh.
            let flow = self.refresh().await;
            if flow == Flow::Stop
                || !(self.wants(&local, &hello) || self.adopt_share_link(&local, &hello))
            {
                close_later(Arc::new(link), VoiceLinkCloseReason::DONE);
                return flow;
            }
        }
        let key = (hello.account_id, hello.device_id);
        let initiator = {
            let initiator = link.transcript().initiator.clone();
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
            self.interrupt_share(share_serial);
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
        let speaks = governance::state(&app, hello.room_id).is_ok_and(|state| {
            member_moderation::speaks_now(&state, hello.account_id, hello.channel_id)
        });
        let blocked = blocks::is_blocked(&app, hello.account_id);
        let heard = speaks && !blocked;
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
            forward_inbox: self.forward_inbox.clone(),
        };
        match self.links.add_space_link(setup).await {
            Ok(engine_link) => {
                if let Some(peer) = self.peers.get_mut(&key) {
                    let forward_replies = crate::audio_runtime::ForwardReplyWriter::spawn({
                        let link = Arc::clone(&link);
                        move |control| {
                            let link = Arc::clone(&link);
                            async move {
                                if link.send_forward_control(control).await.is_ok() {
                                    true
                                } else {
                                    link.close(VoiceLinkCloseReason::DONE).await;
                                    false
                                }
                            }
                        }
                    });
                    peer.state = PeerState::Linked(Linked {
                        link,
                        engine_link,
                        initiator,
                        heard,
                        share_serial,
                        forward_replies,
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
            let failure = linked.link.end_cause();
            if failure.is_some_and(|cause| cause.interrupted()) {
                self.interrupt_share(linked.share_serial);
            } else {
                self.detach_share(linked.share_serial);
            }
            tracing::info!(link = ?link_end.link, ?failure, "media: Space link ended, awaiting relink");
        }
        self.call.forget_peer(key);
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
        if app.scoped_app_realtime.active() {
            super::app_realtime::sync_links(&app, self.app_realtime_snapshot());
        }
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

    /// Note 33, S7r2: what an app room's live session needs of this step:
    /// the open links with each peer's join, and the call's roles.
    fn app_realtime_snapshot(&self) -> super::app_realtime::LinkSnapshot {
        super::app_realtime::LinkSnapshot {
            room_id: self.local.room_id,
            channel_id: self.local.channel_id,
            join_id: self.local.join_id,
            links: self
                .peers
                .iter()
                .filter_map(|(key, peer)| match &peer.state {
                    PeerState::Linked(linked) => {
                        Some((*key, peer.participation.join_id, Arc::clone(&linked.link)))
                    }
                    _ => None,
                })
                .collect(),
            forwards: self.call.forwards(),
            listeners: self.call.listeners.keys().copied().collect(),
            home: self.call.home.as_ref().map(|home| home.peer),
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
        let mut speakers = Vec::new();
        let mut first_stop: Option<Instant> = None;
        if let Some(stops) = speaking.local.filter(|_| !self.controls.is_muted()) {
            speakers.push(self.local_key());
            first_stop = Some(stops);
        }
        for (speaker, stops) in speaking.remote {
            if self_muted.contains(&speaker.account_id) {
                continue;
            }
            speakers.push((speaker.account_id, speaker.device_id));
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

/// This device's part in a large call (see the module doc's "Large calls").
struct LargeCall {
    /// The origin of the milliseconds the call's rules count in.
    started: Instant,
    mode: ModeTracker,
    election: ForwarderElection,
    /// This device claims to forward, as its voice state says.
    claimed: bool,
    /// The capacity step its voice state reports, and when it last changed.
    capacity: u8,
    capacity_changed_at: Option<Instant>,
    /// When a staggered claim falls due.
    claim_at: Option<Instant>,
    /// The forwarder this device takes its audio from, or asks to.
    home: Option<Home>,
    /// Forwarders that refused this device as full, and ones to pass over
    /// for now (a stall, a timeout, a move for struggling).
    full: BTreeSet<PeerKey>,
    avoid: BTreeSet<PeerKey>,
    /// A home fed this device once in this call: it never leaves for want
    /// of room.
    ever_attached: bool,
    /// Who takes its audio from this device, by attachment generation.
    listeners: BTreeMap<PeerKey, u64>,
    /// While this device retires, until when it goes on feeding them.
    retiring_until: Option<Instant>,
    /// In a mesh again, when the old home is let go at the latest.
    mesh_detach_at: Option<Instant>,
    reconnecting: bool,
    struggling_until: Option<Instant>,
    /// Where the voice session's word about the call goes.
    events: mpsc::UnboundedSender<ForwardEvent>,
    /// The plan the voice session holds, `None` for a mesh.
    plan: Option<PlanKey>,
    /// Each participant device's signing key, as its manifest names it.
    signing_keys: BTreeMap<(PeerKey, u32), Ed25519PublicKey>,
}

/// One forward attachment of this device's.
struct Home {
    peer: PeerKey,
    generation: u64,
    sent_at: Instant,
    /// When the forwarder accepted.
    attached_at: Option<Instant>,
}

/// What the voice session's plan holds, to send it only when it changes.
type PlanKey = (
    bool,
    BTreeMap<VoiceLinkId, LinkRole>,
    BTreeMap<VoiceJoinId, Directed>,
);

impl LargeCall {
    fn new(capacity: u8, events: mpsc::UnboundedSender<ForwardEvent>) -> Self {
        Self {
            started: Instant::now(),
            mode: ModeTracker::new(),
            election: ForwarderElection::default(),
            claimed: false,
            capacity,
            capacity_changed_at: None,
            claim_at: None,
            home: None,
            full: BTreeSet::new(),
            avoid: BTreeSet::new(),
            ever_attached: false,
            listeners: BTreeMap::new(),
            retiring_until: None,
            mesh_detach_at: None,
            reconnecting: false,
            struggling_until: None,
            events,
            plan: None,
            signing_keys: BTreeMap::new(),
        }
    }

    /// A new participation starts as a mesh participant: nothing of the
    /// last one's call carries over but the capacity it reports.
    fn reset(&mut self) {
        *self = Self {
            plan: self.plan.take(),
            ..Self::new(self.capacity, self.events.clone())
        };
    }

    fn clock_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Whether this device forwards now, a retiring one included.
    const fn forwards(&self) -> bool {
        self.claimed || self.retiring_until.is_some()
    }

    /// Whether this device links to every participant: in a mesh, while it
    /// forwards, and until its home has fed it for [`SWITCH_OVERLAP`].
    fn links_everyone(&self, now: Instant) -> bool {
        self.mode.mode() == CallMode::Mesh
            || self.forwards()
            || self
                .home
                .as_ref()
                .and_then(|home| home.attached_at)
                .is_none_or(|attached_at| now < attached_at + SWITCH_OVERLAP)
    }

    /// The link to `peer` went away: it is no listener and no home any more.
    fn forget_peer(&mut self, peer: PeerKey) {
        self.listeners.remove(&peer);
        if self.home.as_ref().is_some_and(|home| home.peer == peer) {
            self.home = None;
            self.reconnecting = self.ever_attached;
        }
    }

    /// When the soonest large call timer falls due.
    fn next_due(&self) -> Option<Instant> {
        let pending_attach = self
            .home
            .as_ref()
            .map(|home| match home.attached_at {
                None => home.sent_at + ATTACH_TIMEOUT,
                Some(attached_at) => attached_at + SWITCH_OVERLAP,
            })
            .filter(|due| *due > Instant::now());
        [
            self.claim_at,
            pending_attach,
            self.retiring_until,
            self.mesh_detach_at,
            self.struggling_until,
            self.capacity_changed_at
                .map(|at| at + CAPACITY_REPUBLISH)
                .filter(|due| *due > Instant::now()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Once this step's home decisions are made: without a home, no detach of one is pending,
    /// and a device that seeks none -- it forwards, or the call is a mesh -- is not reconnecting
    /// to one. A listener whose forwarder went away and that the election made a forwarder
    /// before it found another home would otherwise say "Reconnecting" for the rest of the call.
    fn settle_homeless(&mut self, seeks_home: bool) {
        if self.home.is_none() {
            self.mesh_detach_at = None;
            if !seeks_home {
                self.reconnecting = false;
            }
        }
    }

    fn notice(&self, now: Instant) -> Option<ScopedVoiceCallNotice> {
        if self.reconnecting {
            Some(ScopedVoiceCallNotice::Reconnecting)
        } else if self.struggling_until.is_some_and(|until| now < until) {
            Some(ScopedVoiceCallNotice::Struggling)
        } else {
            None
        }
    }
}

/// A random nonzero attachment generation.
fn attachment_generation() -> u64 {
    random_below(u64::MAX).max(1)
}

/// `key` as a speaker.
const fn speaker_of(key: PeerKey) -> VoiceSpeaker {
    VoiceSpeaker {
        account_id: key.0,
        device_id: key.1,
    }
}

impl LinkManager {
    fn local_speaker(&self) -> VoiceSpeaker {
        speaker_of(self.local_key())
    }

    /// The open link to `peer`, if any.
    fn link_of(&self, peer: PeerKey) -> Option<Arc<VoiceLink>> {
        match &self.peers.get(&peer)?.state {
            PeerState::Linked(linked) => Some(Arc::clone(&linked.link)),
            _ => None,
        }
    }

    /// Sends `control` to `peer` when a link to it stands; whether it went.
    async fn send_forward(&self, peer: PeerKey, control: ForwardControl) -> bool {
        match self.peers.get(&peer).map(|peer| &peer.state) {
            Some(PeerState::Linked(linked)) => linked.forward_replies.deliver(control),
            _ => false,
        }
    }

    /// One step of the large call (see the module doc's "Large calls"):
    /// its mode, this device's claim and capacity, its home, and the plan
    /// the voice session holds.
    async fn forward_step(&mut self) -> Flow {
        let now = Instant::now();
        let linked_everyone = self.call.links_everyone(now);
        let Some(app) = self.app.upgrade() else {
            return Flow::Stop;
        };
        let presence = app.scoped_room_runtime.voice_presence();
        let members = presence.call_members(self.local.room_id, self.local.channel_id);
        let deafened: BTreeSet<AccountId> = presence
            .participants(self.local.room_id, self.local.channel_id)
            .into_iter()
            .filter(|participant| participant.deafened)
            .map(|participant| participant.account_id)
            .collect();
        let clock_ms = self.call.clock_ms();
        let own = self.local_speaker();
        let mode = self.call.mode.update(&members, clock_ms);
        if over_the_cap(own, &members) {
            drop(app);
            return self.leave_full(ScopedVoiceCallFull::Participants);
        }
        if self.call.retiring_until.is_some_and(|until| now >= until) {
            self.call.retiring_until = None;
            self.call.listeners.clear();
        }
        if self.call.struggling_until.is_some_and(|until| now >= until) {
            self.call.struggling_until = None;
        }
        let mut publish = false;
        let mut retired = false;
        match self.call.election.step(own, &members, mode, clock_ms) {
            ClaimStep::Claim => {
                self.call.claimed = true;
                self.call.claim_at = None;
                publish = true;
            }
            ClaimStep::ClaimAt(at_ms) => {
                self.call.claim_at = Some(self.call.started + Duration::from_millis(at_ms));
            }
            ClaimStep::Retire => {
                self.call.claimed = false;
                self.call.claim_at = None;
                publish = true;
                retired = true;
                self.call.retiring_until =
                    (!self.call.listeners.is_empty()).then_some(now + RETIRE_LINGER);
            }
            ClaimStep::Hold => self.call.claim_at = None,
        }
        let forwarder_count = members.iter().filter(|member| member.forwarding).count();
        let capacity = local_capacity(&app, forwarder_count.max(2));
        let may_change = self
            .call
            .capacity_changed_at
            .is_none_or(|at| now >= at + CAPACITY_REPUBLISH);
        if capacity != self.call.capacity && may_change {
            self.call.capacity = capacity;
            self.call.capacity_changed_at = Some(now);
            publish = true;
        }
        if publish && let Some(now_ms) = presence_now_ms() {
            let set = presence.set_forwarding(&app, self.call.capacity, self.call.claimed, now_ms);
            if let Err(error) = set {
                tracing::debug!(
                    ?error,
                    "scoped voice links: forwarding did not reach presence"
                );
            }
        }
        drop(app);
        if retired {
            let listeners: Vec<(PeerKey, u64)> = self
                .call
                .listeners
                .iter()
                .map(|(peer, generation)| (*peer, *generation))
                .collect();
            for (peer, generation) in listeners {
                self.send_forward(
                    peer,
                    ForwardControl::Detach {
                        generation,
                        reason: ForwardDetachReason::RETIRING,
                    },
                )
                .await;
            }
        }

        let forwarders: BTreeSet<PeerKey> = members
            .iter()
            .filter(|member| member.forwarding && member.speaker != own)
            .map(|member| (member.speaker.account_id, member.speaker.device_id))
            .collect();
        let seeks_home = mode == CallMode::Forwarders && !self.call.forwards();
        if seeks_home {
            self.call.mesh_detach_at = None;
            if let Some(flow) = self.ensure_home(&forwarders, now).await {
                return flow;
            }
        } else if self.call.home.is_some() {
            // A mesh again, or this device forwards: the home goes once the
            // mesh links stand, or after the overlap.
            let detach_at = *self.call.mesh_detach_at.get_or_insert(now + SWITCH_OVERLAP);
            let all_linked = self
                .peers
                .values()
                .all(|peer| matches!(peer.state, PeerState::Linked(_)));
            if self.call.forwards() || all_linked || now >= detach_at {
                self.detach_home(ForwardDetachReason::LEAVING).await;
            }
        }
        self.call.settle_homeless(seeks_home);
        self.send_plan(mode, &forwarders, &deafened).await;
        self.publish_call(mode, now);
        self.reserve_upload(mode, forwarders.len());
        if self.call.links_everyone(now) != linked_everyone {
            return self.refresh().await;
        }
        Flow::Continue
    }

    /// Keeps a home in forwarder mode: gives up one that stopped forwarding
    /// or did not answer, and asks the forwarder the link reaches best.
    /// `Some` when this device leaves, refused by every forwarder as a new
    /// joiner.
    async fn ensure_home(&mut self, forwarders: &BTreeSet<PeerKey>, now: Instant) -> Option<Flow> {
        if let Some(home) = &self.call.home {
            let peer = home.peer;
            let timed_out = home.attached_at.is_none() && now >= home.sent_at + ATTACH_TIMEOUT;
            if timed_out {
                self.call.avoid.insert(peer);
            }
            if timed_out || !forwarders.contains(&peer) {
                self.call.home = None;
                self.call.reconnecting = self.call.ever_attached;
            }
        }
        if self.call.home.is_some() {
            return None;
        }
        self.call.full.retain(|peer| forwarders.contains(peer));
        let linked: Vec<(PeerKey, Arc<VoiceLink>)> = forwarders
            .iter()
            .filter_map(|peer| Some((*peer, self.link_of(*peer)?)))
            .collect();
        let candidates: Vec<HomeCandidate> = linked
            .iter()
            .filter(|(peer, _)| !self.call.full.contains(peer) && !self.call.avoid.contains(peer))
            .map(|(peer, link)| {
                let stats = link.stats();
                HomeCandidate {
                    forwarder: speaker_of(*peer),
                    rtt_ms: stats
                        .rtt
                        .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX)),
                    relayed: stats.path == HubTransportPath::Relay,
                }
            })
            .collect();
        let Some(first) = home_order(&candidates).first().copied() else {
            if !self.call.avoid.is_empty() {
                // Every other way is spent: try the passed-over ones again.
                self.call.avoid.clear();
                return None;
            }
            let all_full = !forwarders.is_empty() && forwarders.is_subset(&self.call.full);
            if all_full && !self.call.ever_attached {
                return Some(self.leave_full(ScopedVoiceCallFull::Capacity));
            }
            if all_full {
                self.call.full.clear();
            }
            return None;
        };
        let peer = (first.account_id, first.device_id);
        let generation = attachment_generation();
        let attach = ForwardControl::Attach {
            generation,
            ext: OpaqueExtensions::default(),
        };
        if self.send_forward(peer, attach).await {
            self.call.home = Some(Home {
                peer,
                generation,
                sent_at: now,
                attached_at: None,
            });
        } else {
            self.call.avoid.insert(peer);
        }
        None
    }

    /// Ends this device's attachment to its home, telling it `reason`.
    async fn detach_home(&mut self, reason: ForwardDetachReason) {
        if let Some(home) = self.call.home.take() {
            let detach = ForwardControl::Detach {
                generation: home.generation,
                reason,
            };
            self.send_forward(home.peer, detach).await;
        }
        self.call.reconnecting = false;
    }

    /// V1/F4: whether no link is up while others are expected (see the
    /// module doc's "Connection lost"), noting since when, and showing it in
    /// the call's status when that changed; the deadline past which the call
    /// is left, if so. A refusal notice is kept: a refused call is not
    /// linkless.
    fn note_linkless(&mut self) -> Option<Instant> {
        let app = self.app.upgrade()?;
        let refused = app
            .scoped_voice_links
            .call
            .borrow()
            .notice
            .is_some_and(|notice| matches!(notice, ScopedVoiceCallNotice::Full(_)));
        if refused {
            return None;
        }
        let linked = self
            .peers
            .values()
            .any(|peer| matches!(peer.state, PeerState::Linked(_)));
        let expected = !self.channel.is_empty();
        let network_up = app
            .scoped_voice_links
            .dialer()
            .is_none_or(|dialer| dialer.network_up());
        // Once linkless, this device's own endpoint losing its path keeps the
        // call linkless even when the peers' voice states have expired.
        let cut_off = self.linkless_since.is_some() && !network_up;
        let linkless = !linked && (expected || cut_off);
        let was = self.linkless_since.is_some();
        if linkless != was {
            self.linkless_since = linkless.then(Instant::now);
            let attached = app
                .scoped_voice_links
                .state()
                .media
                .as_ref()
                .is_some_and(|media| media.id == self.media);
            if attached {
                app.scoped_voice_links.call.send_if_modified(|call| {
                    let notice = if linkless {
                        Some(ScopedVoiceCallNotice::LinksDown)
                    } else {
                        call.notice
                            .filter(|notice| *notice != ScopedVoiceCallNotice::LinksDown)
                    };
                    let changed = call.notice != notice;
                    call.notice = notice;
                    changed
                });
            }
        }
        self.linkless_since.map(|since| since + LINKLESS_DEADLINE)
    }

    /// V1: no link came back within [`LINKLESS_DEADLINE`]: this device
    /// leaves the call, which stops its media, and shows why.
    fn leave_linkless(&self) -> Flow {
        let Some(app) = self.app.upgrade() else {
            return Flow::Stop;
        };
        if app
            .scoped_voice_links
            .call
            .borrow()
            .notice
            .is_some_and(|notice| matches!(notice, ScopedVoiceCallNotice::Full(_)))
        {
            return Flow::Stop;
        }
        tracing::info!(
            room = ?self.local.room_id,
            channel = ?self.local.channel_id,
            "scoped voice links: no link for {LINKLESS_DEADLINE:?}; leaving the call"
        );
        publish_changed(
            &app.scoped_voice_links.call,
            ScopedVoiceCallStatus {
                notice: Some(ScopedVoiceCallNotice::ConnectionLost),
                ..ScopedVoiceCallStatus::default()
            },
        );
        if let Err(error) = app.scoped_rooms().leave_voice() {
            tracing::debug!(?error, "scoped voice links: leaving a linkless call failed");
        }
        Flow::Stop
    }

    /// Leaves the call, which could not take this device, and says why.
    fn leave_full(&self, reason: ScopedVoiceCallFull) -> Flow {
        let Some(app) = self.app.upgrade() else {
            return Flow::Stop;
        };
        publish_changed(
            &app.scoped_voice_links.call,
            ScopedVoiceCallStatus {
                notice: Some(ScopedVoiceCallNotice::Full(reason)),
                ..ScopedVoiceCallStatus::default()
            },
        );
        if let Err(error) = app.scoped_rooms().leave_voice() {
            tracing::debug!(?error, "scoped voice links: leaving a full call failed");
        }
        Flow::Stop
    }

    /// Hands the voice session the call's plan when it changed: what each
    /// open link is for, and whose voice may arrive in a bundle.
    async fn send_plan(
        &mut self,
        mode: CallMode,
        forwarders: &BTreeSet<PeerKey>,
        deafened: &BTreeSet<AccountId>,
    ) {
        let forwarding = self.call.forwards();
        if mode == CallMode::Mesh && !forwarding && self.call.home.is_none() {
            if self.call.plan.take().is_some() {
                let _ = self.links.set_forwarding(None).await;
            }
            return;
        }
        let home = self
            .call
            .home
            .as_ref()
            .filter(|home| home.attached_at.is_some())
            .map(|home| home.peer);
        let links_everyone = self.call.links_everyone(Instant::now());
        let mut roles = BTreeMap::new();
        for (key, peer) in &self.peers {
            let PeerState::Linked(linked) = &peer.state else {
                continue;
            };
            let role = if forwarders.contains(key) {
                LinkRole::Forwarder {
                    home: !forwarding && home == Some(*key),
                }
            } else if !forwarding && links_everyone {
                continue;
            } else if !forwarding {
                LinkRole::ShareOnly
            } else if self.call.listeners.contains_key(key) {
                LinkRole::Listener {
                    speaker: speaker_of(*key),
                    deafened: deafened.contains(&key.0),
                }
            } else {
                LinkRole::Passive
            };
            roles.insert(linked.engine_link, role);
        }
        let directory = self.directory();
        let key = (forwarding, roles, directory);
        if self.call.plan.as_ref() == Some(&key) {
            return;
        }
        let (forwarding, roles, directory) = key.clone();
        let plan = ForwardingPlan {
            local: LocalSpeech {
                device: Arc::clone(&self.local.device),
                speaker: self.local_speaker(),
                room_id: self.local.room_id,
                channel_id: self.local.channel_id,
                join_id: self.local.join_id,
            },
            forwarding,
            roles,
            directory,
            events: self.call.events.clone(),
        };
        if self.links.set_forwarding(Some(plan)).await.is_ok() {
            self.call.plan = Some(key);
        }
    }

    /// Every other participant by its live join, with its device's key.
    fn directory(&mut self) -> BTreeMap<VoiceJoinId, Directed> {
        let Some(app) = self.app.upgrade() else {
            return BTreeMap::new();
        };
        let held: BTreeSet<(PeerKey, u32)> = self
            .channel
            .iter()
            .map(|(key, peer)| (*key, peer.participation.device_generation))
            .collect();
        self.call
            .signing_keys
            .retain(|device, _| held.contains(device));
        let mut directory = BTreeMap::new();
        for (key, peer) in &self.channel {
            let participation = peer.participation;
            let device = (*key, participation.device_generation);
            let signing_key = match self.call.signing_keys.get(&device) {
                Some(signing_key) => *signing_key,
                None => {
                    let Some(entry) = peer_device(
                        &app,
                        self.local.room_id,
                        participation.account_id,
                        participation.device_id,
                        participation.device_generation,
                    ) else {
                        continue;
                    };
                    self.call
                        .signing_keys
                        .insert(device, entry.signing_public_key);
                    entry.signing_public_key
                }
            };
            directory.insert(
                participation.join_id,
                Directed {
                    speaker: speaker_of(*key),
                    signing_key,
                    speaks: peer.speaks,
                    heard: peer.heard,
                },
            );
        }
        directory
    }

    /// Shows how the call stands to [`ScopedRoomUseCases::voice_call_status`].
    fn publish_call(&self, mode: CallMode, now: Instant) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let current = *app.scoped_voice_links.call.borrow();
        let notice = if matches!(current.notice, Some(ScopedVoiceCallNotice::Full(_))) {
            // F5: a refused call keeps its refusal notice.
            current.notice
        } else if self.linkless_since.is_some() {
            Some(ScopedVoiceCallNotice::LinksDown)
        } else {
            self.call.notice(now)
        };
        let status = ScopedVoiceCallStatus {
            forwarded: mode == CallMode::Forwarders,
            relaying_for: if self.call.forwards() {
                self.call.listeners.len()
            } else {
                0
            },
            notice,
        };
        let state = app.scoped_voice_links.state();
        if state
            .media
            .as_ref()
            .is_some_and(|media| media.id == self.media)
        {
            publish_changed(&app.scoped_voice_links.call, status);
        }
    }

    /// Tells the screen share what forwarding takes of the upload now, to
    /// the `forwarders` other than this device; nothing in a mesh.
    fn reserve_upload(&self, mode: CallMode, forwarders: usize) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (upload_bps, relay_bps) = if self.call.forwards() {
            let relayed = self
                .call
                .listeners
                .keys()
                .filter_map(|peer| self.link_of(*peer))
                .filter(|listener| listener.path() == HubTransportPath::Relay)
                .count();
            voice_reserve(self.call.listeners.len(), relayed, forwarders)
        } else if mode == CallMode::Forwarders {
            voice_reserve(0, 0, forwarders)
        } else {
            (0, 0)
        };
        app.screen_share_runtime
            .set_voice_reserve(upload_bps, relay_bps);
    }

    /// Whether this device has room for one more listener over `link`.
    fn has_room(&self, link: &VoiceLink) -> bool {
        if self.call.listeners.len() >= usize::from(self.call.capacity) {
            return false;
        }
        if link.path() != HubTransportPath::Relay {
            return true;
        }
        let relayed = self
            .call
            .listeners
            .keys()
            .filter_map(|peer| self.link_of(*peer))
            .filter(|listener| listener.path() == HubTransportPath::Relay)
            .count();
        relayed < usize::from(relayed_slots())
    }

    /// A peer's forward attachment control.
    async fn forward_inbound(&mut self, inbound: ForwardInbound) {
        let Some(peer) = self.peer_linked_by(inbound.link) else {
            return;
        };
        let now = Instant::now();
        match inbound.control {
            ForwardControl::Attach { generation, .. } => {
                let serving = self.call.claimed && self.call.retiring_until.is_none();
                let room = self.call.listeners.contains_key(&peer)
                    || self.link_of(peer).is_some_and(|link| self.has_room(&link));
                let answer = if !serving {
                    ForwardControl::Refused {
                        generation,
                        reason: ForwardRefusal::NOT_FORWARDING,
                    }
                } else if room {
                    self.call.listeners.insert(peer, generation);
                    ForwardControl::Attached {
                        generation,
                        ext: OpaqueExtensions::default(),
                    }
                } else {
                    ForwardControl::Refused {
                        generation,
                        reason: ForwardRefusal::FULL,
                    }
                };
                self.send_forward(peer, answer).await;
            }
            ForwardControl::Attached { generation, .. } => {
                if let Some(home) = self.call.home.as_mut()
                    && home.peer == peer
                    && home.generation == generation
                {
                    home.attached_at = Some(now);
                    self.call.ever_attached = true;
                    self.call.reconnecting = false;
                    self.call.full.clear();
                    self.call.avoid.clear();
                }
            }
            ForwardControl::Refused { generation, reason } => {
                let ours = self
                    .call
                    .home
                    .as_ref()
                    .is_some_and(|home| home.peer == peer && home.generation == generation);
                if ours {
                    self.call.home = None;
                    if reason == ForwardRefusal::FULL {
                        self.call.full.insert(peer);
                    } else {
                        self.call.avoid.insert(peer);
                    }
                }
            }
            ForwardControl::Detach { generation, reason } => {
                if self.call.listeners.get(&peer) == Some(&generation) {
                    self.call.listeners.remove(&peer);
                }
                if self
                    .call
                    .home
                    .as_ref()
                    .is_some_and(|home| home.peer == peer)
                {
                    self.call.home = None;
                    self.call.reconnecting = self.call.ever_attached;
                    if reason == ForwardDetachReason::REBALANCE {
                        self.call.struggling_until = Some(now + STRUGGLING_SHOWN);
                        self.call.avoid.insert(peer);
                    }
                }
            }
        }
    }

    /// The voice session's word about the call.
    async fn forward_event(&mut self, event: ForwardEvent) {
        match event {
            ForwardEvent::HomeStalled { link } => {
                let Some(peer) = self.peer_linked_by(link) else {
                    return;
                };
                if self
                    .call
                    .home
                    .as_ref()
                    .is_some_and(|home| home.peer == peer)
                {
                    self.call.home = None;
                    self.call.reconnecting = true;
                    self.call.avoid.insert(peer);
                }
            }
            ForwardEvent::ListenerStruggling { link } => {
                let Some(peer) = self.peer_linked_by(link) else {
                    return;
                };
                if let Some(generation) = self.call.listeners.remove(&peer) {
                    let detach = ForwardControl::Detach {
                        generation,
                        reason: ForwardDetachReason::REBALANCE,
                    };
                    self.send_forward(peer, detach).await;
                }
            }
            ForwardEvent::AnotherRoute => {
                let Some(peer) = self.call.home.as_ref().map(|home| home.peer) else {
                    return;
                };
                self.detach_home(ForwardDetachReason::REBALANCE).await;
                self.call.avoid.insert(peer);
                self.call.reconnecting = true;
            }
        }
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

#[cfg(test)]
mod large_call_tests {
    use hub_core::ids::{AccountId, DeviceId};
    use tokio::sync::mpsc;

    use super::{Home, LargeCall, ScopedVoiceCallNotice};

    /// A listener whose forwarder went away while it was fed, as `forget_peer` leaves it.
    fn listener_whose_forwarder_left() -> LargeCall {
        let (events, _) = mpsc::unbounded_channel();
        let mut call = LargeCall::new(4, events);
        let forwarder = (
            AccountId::from_bytes([1; 32]),
            DeviceId::from_bytes([2; 32]),
        );
        let now = tokio::time::Instant::now();
        call.home = Some(Home {
            peer: forwarder,
            generation: 7,
            sent_at: now,
            attached_at: Some(now),
        });
        call.ever_attached = true;
        call.forget_peer(forwarder);
        call
    }

    #[tokio::test]
    async fn a_listener_elected_a_forwarder_before_it_found_a_home_is_not_reconnecting() {
        let mut call = listener_whose_forwarder_left();
        let now = tokio::time::Instant::now();
        assert_eq!(call.notice(now), Some(ScopedVoiceCallNotice::Reconnecting));
        // The election makes it a forwarder: it takes no audio from a home any more.
        call.claimed = true;
        call.settle_homeless(false);
        assert_eq!(call.notice(now), None);
    }

    #[tokio::test]
    async fn a_listener_still_seeking_a_home_stays_reconnecting() {
        let mut call = listener_whose_forwarder_left();
        call.settle_homeless(true);
        assert_eq!(
            call.notice(tokio::time::Instant::now()),
            Some(ScopedVoiceCallNotice::Reconnecting)
        );
    }
}

#[cfg(test)]
mod busy_hint_tests {
    use super::{DialFailure, RETRY_BACKOFF_FIRST, RETRY_BACKOFF_MAX};
    use hub_core::voice_link::VoiceLinkCloseReason;
    use hub_net::voice_link::VoiceLinkError;

    /// NW-60: a peer's `BUSY` hint is the peer's own number; zero would make the dialing side
    /// redial at round-trip rate and a huge one would park the pair for weeks. It is held to
    /// the ordinary backoff's range.
    #[test]
    fn a_peers_busy_hint_never_asks_for_an_immediate_redial() {
        let hint = |retry_after_ms| match DialFailure::of(&VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::BUSY,
            retry_after_ms: Some(retry_after_ms),
        }) {
            DialFailure::Busy { retry_after } => retry_after,
            _ => panic!("a BUSY close is a busy failure"),
        };
        assert_eq!(hint(0), RETRY_BACKOFF_FIRST);
        assert_eq!(hint(u32::MAX), RETRY_BACKOFF_MAX);
        assert_eq!(hint(5_000), std::time::Duration::from_secs(5));
    }
}
