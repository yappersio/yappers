//! Note 33, S7r2: a Space app room's live session, "a call without a
//! microphone" (webxdc `joinRealtimeChannel`).
//!
//! ## Joining
//!
//! [`ScopedRoomUseCases::join_app_realtime`] joins the app room's voice
//! session as any voice channel is joined -- signed voice-state presence, the
//! same standing rule (read the channel and hold `JOIN_VOICE`; `VOICE || APP`
//! channels only) and the same large-call capacity -- and attaches silent
//! media: muted and deafened, nothing fed and nothing played. The existing
//! link manager then links it: a full mesh up to ten devices, forwarders
//! beyond (P-VOICE-FORWARDERS). A device already in a voice call is answered
//! [`ScopedAppRealtimeError::Busy`] and its call is never taken over; a call
//! past its capacity is answered [`ScopedAppRealtimeError::Full`], and the
//! app room's persistent state goes on working without it.
//!
//! ## Frames
//!
//! A frame is signed by the sender's device ([`AppRealtimeFrame`]) and goes,
//! alone on a voice-link stream of its own type, on every link the session
//! holds: in a mesh to every participant, as a listener to every forwarder.
//! Sending needs `SPEAK` (voice standing Speak).
//!
//! A receiver takes a frame only when it names this session's room, channel
//! and instance, its join is a live participation of the channel whose
//! device's current key verifies the signature, that sender's standing is
//! Speak, its sequence is newer than the last one taken from the join, and
//! the sender's byte bucket holds it. A frame whose join is not the link's
//! own peer's -- one relayed -- is taken only from this device's home
//! forwarder. So a forwarder that alters a frame breaks its signature, and
//! one that makes a frame up has no key to sign it: either is dropped.
//!
//! A forwarder relays only the frames its link peers sent themselves, to its
//! attached listeners but the sender, unchanged. Its bucket is the same as
//! every receiver's; a sender over it three times in a minute is dropped
//! from the forwarder's session: nothing more of it is taken or relayed.
//!
//! ## Nothing stored
//!
//! Only memory: the session, its buckets and its links' reader tasks.
//! Leaving ([`ScopedRoomUseCases::leave_app_realtime`]) leaves the voice
//! session and drops all of it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use hub_core::{
    app_realtime::{AppRealtimeFrame, AppRealtimeFrameUnsigned},
    bounded::BoundedBytes,
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    room_scoped_control::RoomChannelType,
    voice_state::VoiceJoinId,
    webxdc::WebxdcInstanceId,
    webxdc_realtime::{RealtimeBucket, RealtimeVerdict, WEBXDC_REALTIME_MAX_BYTES},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, verify_app_realtime_frame_signature};
use hub_net::voice_link::{VoiceLink, encode_app_frame_stream};
use hub_room::ScopedVoiceStanding;
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

use crate::{HubApp, LiveAudioMediaHandle, live_audio_media_channel};

use super::{ScopedRoomError, ScopedRoomUseCases, governance};

/// The most received frames one session holds before the app takes them; a
/// frame past it is dropped.
pub const APP_REALTIME_INBOX_FRAMES: usize = 64;

/// The most frames one link has in flight before this device drops the next
/// one for it: realtime is never queued behind a slow peer.
const LINK_IN_FLIGHT: usize = 4;

type PeerKey = (AccountId, DeviceId);

/// Why a live session could not be joined or a frame was not sent.
#[derive(Debug, thiserror::Error)]
pub enum ScopedAppRealtimeError {
    #[error("this device is in a voice call; the live session is busy")]
    Busy,
    #[error("the live session is full")]
    Full,
    #[error("the account may not join this app room's live session")]
    NoStanding,
    #[error("only an app room has a live session")]
    NotAppRoom,
    #[error("the app instance is not this app room's")]
    InstanceMissing,
    #[error("this device has not joined the live session")]
    NotJoined,
    #[error("the account may not send in this live session")]
    NoSpeak,
    #[error("the realtime frame is larger than 128,000 bytes")]
    TooLarge,
    #[error("the realtime frame is over the sender's budget and was dropped")]
    OverBudget,
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error("the frame could not be signed")]
    Signing,
}

/// The frames a joined live session receives: payload bytes only.
#[derive(Debug)]
pub struct ScopedAppRealtimeChannel {
    pub frames: mpsc::Receiver<Vec<u8>>,
}

/// One link of the voice session, as the session uses it.
struct SessionLink {
    link: Arc<VoiceLink>,
    /// The join of the link's peer device.
    join_id: VoiceJoinId,
    in_flight: Arc<AtomicUsize>,
    reader: JoinHandle<()>,
}

impl Drop for SessionLink {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// What a receiver keeps of one sender join.
struct Sender {
    bucket: RealtimeBucket,
    last_sequence: u64,
    expelled: bool,
}

struct Session {
    room_id: RoomId,
    channel_id: RoomChannelId,
    instance: WebxdcInstanceId,
    join_id: VoiceJoinId,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    /// The silent media; kept so the voice session's media stays attached.
    _media: LiveAudioMediaHandle,
    inbox: mpsc::Sender<Vec<u8>>,
    own: RealtimeBucket,
    next_sequence: u64,
    links: BTreeMap<PeerKey, SessionLink>,
    forwards: bool,
    listeners: BTreeSet<PeerKey>,
    home: Option<PeerKey>,
    senders: BTreeMap<VoiceJoinId, Sender>,
}

/// The device's one live session, if any.
pub(crate) struct ScopedAppRealtime {
    session: Mutex<Option<Session>>,
    started: Instant,
}

impl Default for ScopedAppRealtime {
    fn default() -> Self {
        Self {
            session: Mutex::new(None),
            started: Instant::now(),
        }
    }
}

impl ScopedAppRealtime {
    fn lock(&self) -> MutexGuard<'_, Option<Session>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(
            Instant::now()
                .saturating_duration_since(self.started)
                .as_millis(),
        )
        .unwrap_or(u64::MAX)
    }

    /// Whether a live session runs, so the link manager hands it its links.
    pub(super) fn active(&self) -> bool {
        self.lock().is_some()
    }

    /// The Space and channel the live session runs in, if one runs.
    pub(super) fn place(&self) -> Option<(RoomId, RoomChannelId, AccountId)> {
        self.lock()
            .as_ref()
            .map(|session| (session.room_id, session.channel_id, session.account_id))
    }

    /// Whether the live session runs in `channel_id` of `room_id`: this
    /// device's participation there is the session's, not a voice call.
    pub(super) fn holds(&self, room_id: RoomId, channel_id: RoomChannelId) -> bool {
        self.lock()
            .as_ref()
            .is_some_and(|session| session.room_id == room_id && session.channel_id == channel_id)
    }
}

/// What the link manager hands the session after each of its steps: the
/// participation it serves, its open links with each peer's join, whether
/// this device forwards, who it feeds and where it takes its audio from.
pub(super) struct LinkSnapshot {
    pub(super) room_id: RoomId,
    pub(super) channel_id: RoomChannelId,
    pub(super) join_id: VoiceJoinId,
    pub(super) links: Vec<(PeerKey, VoiceJoinId, Arc<VoiceLink>)>,
    pub(super) forwards: bool,
    pub(super) listeners: BTreeSet<PeerKey>,
    pub(super) home: Option<PeerKey>,
}

/// Follows the link manager: a reader for every new link of the session's
/// participation, none for a link gone, and the call's roles.
pub(super) fn sync_links(app: &Arc<HubApp>, snapshot: LinkSnapshot) {
    let mut guard = app.scoped_app_realtime.lock();
    let Some(session) = guard.as_mut() else {
        return;
    };
    if session.room_id != snapshot.room_id
        || session.channel_id != snapshot.channel_id
        || session.join_id != snapshot.join_id
    {
        return;
    }
    let current: BTreeSet<PeerKey> = snapshot.links.iter().map(|(key, _, _)| *key).collect();
    session.links.retain(|key, _| current.contains(key));
    for (key, join_id, link) in snapshot.links {
        let same = session
            .links
            .get(&key)
            .is_some_and(|held| Arc::ptr_eq(&held.link, &link) && held.join_id == join_id);
        if same {
            continue;
        }
        let reader = tokio::spawn(read_link(
            Arc::downgrade(app),
            key,
            join_id,
            Arc::clone(&link),
        ));
        session.links.insert(
            key,
            SessionLink {
                link,
                join_id,
                in_flight: Arc::new(AtomicUsize::new(0)),
                reader,
            },
        );
    }
    session.forwards = snapshot.forwards;
    session.listeners = snapshot.listeners;
    session.home = snapshot.home;
}

/// Reads one link's app frames for as long as the link stands.
async fn read_link(
    app: std::sync::Weak<HubApp>,
    peer: PeerKey,
    peer_join: VoiceJoinId,
    link: Arc<VoiceLink>,
) {
    while let Ok(frame) = link.recv_app_frame().await {
        let Some(app) = app.upgrade() else {
            return;
        };
        receive(&app, peer, peer_join, frame);
    }
}

/// Takes one frame `peer` sent (see the module doc's "Frames").
fn receive(app: &Arc<HubApp>, peer: PeerKey, peer_join: VoiceJoinId, frame: AppRealtimeFrame) {
    let Some((room_id, channel_id, instance, home)) =
        app.scoped_app_realtime.lock().as_ref().map(|session| {
            (
                session.room_id,
                session.channel_id,
                session.instance,
                session.home,
            )
        })
    else {
        return;
    };
    let body = &frame.unsigned;
    if body.room_id != room_id || body.channel_id != channel_id || body.instance != instance {
        return;
    }
    let direct = body.join_id == peer_join;
    if !direct && home != Some(peer) {
        return;
    }
    if !sender_verifies(app, &frame) {
        tracing::debug!("app realtime: a frame that does not verify was dropped");
        return;
    }
    let now = app.scoped_app_realtime.now_ms();
    let relay = {
        let mut guard = app.scoped_app_realtime.lock();
        let Some(session) = guard.as_mut() else {
            return;
        };
        let forwarding = session.forwards && direct;
        let sender = session
            .senders
            .entry(body.join_id)
            .or_insert_with(|| Sender {
                bucket: RealtimeBucket::new(now),
                last_sequence: 0,
                expelled: false,
            });
        if sender.expelled || body.sequence <= sender.last_sequence {
            return;
        }
        match sender.bucket.admit(body.payload.as_slice().len(), now) {
            RealtimeVerdict::Pass => {}
            RealtimeVerdict::Drop => return,
            RealtimeVerdict::Expel => {
                if forwarding {
                    sender.expelled = true;
                }
                return;
            }
        }
        sender.last_sequence = body.sequence;
        let _ = session.inbox.try_send(body.payload.as_slice().to_vec());
        if forwarding {
            relay_targets(session, Some(peer))
        } else {
            Vec::new()
        }
    };
    if !relay.is_empty()
        && let Ok(bytes) = encode_app_frame_stream(&frame)
    {
        send_on(relay, Arc::new(bytes));
    }
}

/// Whether `frame`'s join is a live participation of its channel whose
/// device's current key signed it and whose standing is Speak.
fn sender_verifies(app: &Arc<HubApp>, frame: &AppRealtimeFrame) -> bool {
    let body = &frame.unsigned;
    let presence = app.scoped_room_runtime.voice_presence();
    let Some(participation) = presence
        .live_participations(body.room_id, body.channel_id)
        .into_iter()
        .find(|participation| participation.join_id == body.join_id)
    else {
        return false;
    };
    if participation.account_id != body.sender_account_id
        || participation.device_id != body.sender_device_id
        || participation.device_generation != body.sender_device_generation
    {
        return false;
    }
    let speaks = governance::state(app, body.room_id).is_ok_and(|state| {
        state.voice_standing(body.sender_account_id, body.channel_id)
            == Some(ScopedVoiceStanding::Speak)
    });
    if !speaks {
        return false;
    }
    let Ok(authority) = app
        .scoped_rooms()
        .resolve_authority(body.room_id, body.sender_account_id)
    else {
        return false;
    };
    authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == body.sender_device_id
                && entry.device_generation == body.sender_device_generation
        })
        .is_some_and(|entry| {
            verify_app_realtime_frame_signature(entry.signing_public_key, frame).is_ok()
        })
}

/// The links a frame goes on: every link of a sender; a forwarder's
/// listeners but `except` when relaying.
fn relay_targets(
    session: &Session,
    except: Option<PeerKey>,
) -> Vec<(Arc<VoiceLink>, Arc<AtomicUsize>)> {
    session
        .links
        .iter()
        .filter(|(key, _)| Some(**key) != except)
        .filter(|(key, _)| except.is_none() || session.listeners.contains(key))
        .map(|(_, held)| (Arc::clone(&held.link), Arc::clone(&held.in_flight)))
        .collect()
}

/// Writes `bytes` as one app stream on each link, in tasks of their own; a
/// link with [`LINK_IN_FLIGHT`] frames in flight already loses this one.
fn send_on(targets: Vec<(Arc<VoiceLink>, Arc<AtomicUsize>)>, bytes: Arc<Vec<u8>>) {
    for (link, in_flight) in targets {
        if in_flight.fetch_add(1, Ordering::AcqRel) >= LINK_IN_FLIGHT {
            in_flight.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let bytes = Arc::clone(&bytes);
        tokio::spawn(async move {
            if let Err(error) = link.send_app_stream_bytes(&bytes).await {
                tracing::debug!(%error, "app realtime: a frame was not sent on one link");
            }
            in_flight.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

/// Ends the live session in `room_id` once this device's account lost its
/// voice standing in the session's channel there -- a kick, ban, leave,
/// revoke or role change -- the way the Space's voice participation ends
/// (note 33, S7r4).
pub(super) fn end_on_lost_standing(
    app: &Arc<HubApp>,
    room_id: RoomId,
    state: &hub_room::GovernanceState,
) {
    let Some((room, channel, account)) = app.scoped_app_realtime.place() else {
        return;
    };
    if room == room_id
        && state.voice_standing(account, channel).is_none()
        && let Err(error) = app.scoped_rooms().leave_app_realtime()
    {
        tracing::debug!(?error, "app realtime: leaving after a lost standing failed");
    }
}

impl ScopedRoomUseCases {
    /// The Space a live session runs in, if one runs: hiding that Space on
    /// this device ends it as it ends the voice call there.
    #[must_use]
    pub fn app_realtime_room(&self) -> Option<RoomId> {
        self.app
            .scoped_app_realtime
            .place()
            .map(|(room_id, _, _)| room_id)
    }

    /// Joins the live session of the app room `channel_id` of `room_id` for
    /// its app `instance` (see the module doc's "Joining"). Joining again
    /// while joined to the same session hands a new channel and ends the
    /// earlier one.
    pub fn join_app_realtime(
        &self,
        device: &Arc<DeviceKeyBundle>,
        room_id: RoomId,
        channel_id: RoomChannelId,
        instance: WebxdcInstanceId,
    ) -> Result<ScopedAppRealtimeChannel, ScopedAppRealtimeError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if state.channel_type(channel_id) != Some(RoomChannelType::APP) {
            return Err(ScopedAppRealtimeError::NotAppRoom);
        }
        if state.voice_standing(account_id, channel_id).is_none() {
            return Err(ScopedAppRealtimeError::NoStanding);
        }
        let ours = self
            .app
            .webxdc()
            .instance(account_id, &instance)
            .ok()
            .flatten()
            .is_some_and(|record| {
                matches!(record.place, hub_store::WebxdcPlace::AppRoom { room_id: room, channel_id: channel, .. }
                    if room == room_id && channel == channel_id)
            });
        if !ours {
            return Err(ScopedAppRealtimeError::InstanceMissing);
        }
        let (inbox, frames) = mpsc::channel(APP_REALTIME_INBOX_FRAMES);
        {
            let mut guard = self.app.scoped_app_realtime.lock();
            if let Some(session) = guard.as_mut()
                && session.room_id == room_id
                && session.channel_id == channel_id
                && session.instance == instance
            {
                session.inbox = inbox;
                return Ok(ScopedAppRealtimeChannel { frames });
            }
        }
        if self.local_voice_channel().is_some() || self.app.scoped_app_realtime.active() {
            return Err(ScopedAppRealtimeError::Busy);
        }
        match self.join_voice(device, room_id, channel_id) {
            Ok(()) => {}
            Err(ScopedRoomError::VoiceCallFull { .. }) => return Err(ScopedAppRealtimeError::Full),
            Err(ScopedRoomError::NoVoiceStanding { .. }) => {
                return Err(ScopedAppRealtimeError::NoStanding);
            }
            Err(error) => return Err(error.into()),
        }
        let (media_handle, media) = live_audio_media_channel();
        let attached = self
            .set_voice_flags(true, true)
            .map_err(ScopedAppRealtimeError::from)
            .and_then(|()| {
                self.attach_voice_media(media)
                    .map_err(|_| ScopedAppRealtimeError::Busy)
            });
        if let Err(error) = attached {
            let _ = self.leave_voice();
            return Err(error);
        }
        let Some(join_id) = self
            .app
            .scoped_room_runtime
            .voice_presence()
            .local_participation()
            .filter(|local| local.room_id == room_id && local.channel_id == channel_id)
            .map(|local| local.join_id)
        else {
            let _ = self.leave_voice();
            return Err(ScopedAppRealtimeError::Busy);
        };
        let now = self.app.scoped_app_realtime.now_ms();
        *self.app.scoped_app_realtime.lock() = Some(Session {
            room_id,
            channel_id,
            instance,
            join_id,
            account_id,
            device: Arc::clone(device),
            _media: media_handle,
            inbox,
            own: RealtimeBucket::new(now),
            next_sequence: 1,
            links: BTreeMap::new(),
            forwards: false,
            listeners: BTreeSet::new(),
            home: None,
            senders: BTreeMap::new(),
        });
        Ok(ScopedAppRealtimeChannel { frames })
    }

    /// Leaves the live session, if this device joined one: its voice
    /// participation ends and nothing of the session stays.
    pub fn leave_app_realtime(&self) -> Result<(), ScopedRoomError> {
        let Some(session) = self.app.scoped_app_realtime.lock().take() else {
            return Ok(());
        };
        drop(session);
        self.leave_voice()
    }

    /// Whether this device takes part in a live session now.
    #[must_use]
    pub fn app_realtime_joined(&self) -> bool {
        self.app.scoped_app_realtime.active()
    }

    /// Sends one frame of the joined session to everyone in it. Needs voice
    /// standing Speak; judged by this device's own bucket first.
    pub fn send_app_realtime(&self, payload: Vec<u8>) -> Result<(), ScopedAppRealtimeError> {
        if payload.len() > WEBXDC_REALTIME_MAX_BYTES {
            return Err(ScopedAppRealtimeError::TooLarge);
        }
        let (room_id, channel_id, account_id) = self
            .app
            .scoped_app_realtime
            .lock()
            .as_ref()
            .map(|session| (session.room_id, session.channel_id, session.account_id))
            .ok_or(ScopedAppRealtimeError::NotJoined)?;
        let speaks = governance::state(&self.app, room_id)?.voice_standing(account_id, channel_id)
            == Some(ScopedVoiceStanding::Speak);
        if !speaks {
            return Err(ScopedAppRealtimeError::NoSpeak);
        }
        let now = self.app.scoped_app_realtime.now_ms();
        let (frame, targets) = {
            let mut guard = self.app.scoped_app_realtime.lock();
            let session = guard.as_mut().ok_or(ScopedAppRealtimeError::NotJoined)?;
            if session.own.admit(payload.len(), now) != RealtimeVerdict::Pass {
                return Err(ScopedAppRealtimeError::OverBudget);
            }
            let sequence = session.next_sequence;
            session.next_sequence += 1;
            let unsigned = AppRealtimeFrameUnsigned {
                version: WireVersion::new(),
                room_id,
                channel_id,
                join_id: session.join_id,
                sender_account_id: account_id,
                sender_device_id: session.device.device_id(),
                sender_device_generation: session.device.generation(),
                instance: session.instance,
                sequence,
                payload: BoundedBytes::new(payload)
                    .map_err(|_| ScopedAppRealtimeError::TooLarge)?,
                ext: OpaqueExtensions::default(),
            };
            let frame = session
                .device
                .sign_app_realtime_frame(unsigned)
                .map_err(|_| ScopedAppRealtimeError::Signing)?;
            (frame, relay_targets(session, None))
        };
        let bytes = encode_app_frame_stream(&frame).map_err(|_| ScopedAppRealtimeError::Signing)?;
        send_on(targets, Arc::new(bytes));
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    /// Test-only: sends raw stream bytes on this device's link to `peer`, as a
    /// modified forwarder or sender would.
    pub(crate) async fn send_raw_to(app: &Arc<HubApp>, peer: PeerKey, bytes: Vec<u8>) -> bool {
        let link = app
            .scoped_app_realtime
            .lock()
            .as_ref()
            .and_then(|session| session.links.get(&peer).map(|held| Arc::clone(&held.link)));
        match link {
            Some(link) => link.send_app_stream_bytes(&bytes).await.is_ok(),
            None => false,
        }
    }

    /// Test-only: whether this session dropped `join` from it.
    pub(crate) fn expelled(app: &Arc<HubApp>, join: VoiceJoinId) -> bool {
        app.scoped_app_realtime
            .lock()
            .as_ref()
            .is_some_and(|session| {
                session
                    .senders
                    .get(&join)
                    .is_some_and(|sender| sender.expelled)
            })
    }

    /// Test-only: whether this session's device forwards.
    pub(crate) fn forwards(app: &Arc<HubApp>) -> bool {
        app.scoped_app_realtime
            .lock()
            .as_ref()
            .is_some_and(|session| session.forwards)
    }

    /// Test-only: the forwarder this session takes relayed frames from.
    pub(crate) fn home(app: &Arc<HubApp>) -> Option<PeerKey> {
        app.scoped_app_realtime
            .lock()
            .as_ref()
            .and_then(|session| session.home)
    }

    /// Test-only: the peers this session holds links to.
    pub(crate) fn linked(app: &Arc<HubApp>) -> BTreeSet<PeerKey> {
        app.scoped_app_realtime
            .lock()
            .as_ref()
            .map(|session| session.links.keys().copied().collect())
            .unwrap_or_default()
    }

    /// Test-only: the session's own join.
    pub(crate) fn join_id(app: &Arc<HubApp>) -> Option<VoiceJoinId> {
        app.scoped_app_realtime
            .lock()
            .as_ref()
            .map(|session| session.join_id)
    }

    /// Test-only: how many links the session reads.
    pub(crate) fn link_count(app: &Arc<HubApp>) -> usize {
        app.scoped_app_realtime
            .lock()
            .as_ref()
            .map_or(0, |session| session.links.len())
    }
}
