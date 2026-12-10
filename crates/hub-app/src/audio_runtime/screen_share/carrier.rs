//! The links a share rides (`docs/design/screen-share.md`, "Why the
//! existing links"): a Space voice link ([`VoiceLinkCarrier`]) or a DM
//! call's live-audio connection ([`DirectCarrier`]), as one seam.
//!
//! A carrier sends stream controls on the link's control stream and opens
//! and accepts its frame streams, a share's sound written ahead of its
//! video; whoever reads the link's control stream hands the peer's stream
//! controls to the link's [`StreamInbox`].
//! The link's own admission, leave, revoke and block handling stays with
//! whoever holds it: a carrier never outlives its link's place in the call.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use hub_core::{
    audio_media::{MediaControlMessage, SignedMediaKeyGrant},
    ids::AudioSessionId,
    video_media::{StreamControl, StreamPeer},
    wire::{Ed25519PublicKey, X25519PublicKey},
};
use hub_net::{
    HubStreamError, ScopedRecvStream,
    live_audio::LiveAudioSession,
    voice_link::{
        CAMERA_STREAM_PRIORITY, SOUND_STREAM_PRIORITY, VIDEO_STREAM_PRIORITY, VideoSendStream,
        VoiceLink, VoiceLinkError, VoiceLinkStats,
    },
};
use tokio::{sync::mpsc, time::timeout};

use crate::HubAudioAuthority;

/// How long sending one control may wait for the link's control writer.
const CONTROL_SEND_TIMEOUT: Duration = Duration::from_secs(2);

/// A boxed, `Send` future of a [`StreamCarrier`] method.
pub(crate) type CarrierFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The device at the other end of a link, with the keys its account's
/// current manifest names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CarrierPeer {
    pub(crate) peer: StreamPeer,
    pub(crate) device_generation: u32,
    pub(crate) signing_public_key: Ed25519PublicKey,
    pub(crate) encryption_public_key: X25519PublicKey,
}

/// What one frame stream carries, which sets how soon its bytes go out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameLane {
    Camera,
    Video,
    /// A share's sound: written ahead of any video.
    Sound,
}

impl FrameLane {
    pub(super) const fn priority(self) -> i32 {
        match self {
            Self::Camera => CAMERA_STREAM_PRIORITY,
            Self::Video => VIDEO_STREAM_PRIORITY,
            Self::Sound => SOUND_STREAM_PRIORITY,
        }
    }
}

/// One control from a link's control reader: a stream control, or the
/// link-level video key a sender grants before its frames. One `LinkMux`
/// owns the key chain and a lane per publication.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LinkControl {
    Stream(StreamControl),
    VideoKey(SignedMediaKeyGrant),
}

/// One link a share rides (see the module doc).
pub(crate) trait StreamCarrier: Send + Sync {
    fn peer(&self) -> CarrierPeer;

    /// The session id of this link's video key grants and video frames.
    fn video_session_id(&self) -> AudioSessionId;

    /// Sends one stream control on the link's control stream.
    fn send_control(&self, control: StreamControl) -> CarrierFuture<'_, Result<(), CarrierError>>;

    /// Sends this side's link-level video key for its direction.
    fn send_video_key(
        &self,
        grant: SignedMediaKeyGrant,
    ) -> CarrierFuture<'_, Result<(), CarrierError>>;

    /// Opens the stream one frame of `lane` goes out on.
    fn open_frame_stream(
        &self,
        lane: FrameLane,
    ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>>;

    /// The next stream the peer sent one frame on, of either lane.
    fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>>;

    /// The link's path and statistics, read now.
    fn stats(&self) -> VoiceLinkStats;
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CarrierError {
    #[error(transparent)]
    VoiceLink(#[from] VoiceLinkError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error("the call's control stream is gone")]
    ControlClosed,
    #[error("the call's control stream did not take the control in time")]
    ControlTimeout,
}

/// Where a link's control reader hands the stream controls its peer sends:
/// to its share hub, tagged with the link's number. A hub that cannot keep
/// up loses controls rather than holding the reader back.
#[derive(Clone, Debug)]
pub(crate) struct StreamInbox {
    serial: u64,
    controls: mpsc::Sender<(u64, LinkControl)>,
}

impl StreamInbox {
    pub(super) const fn new(serial: u64, controls: mpsc::Sender<(u64, LinkControl)>) -> Self {
        Self { serial, controls }
    }

    /// Hands `control` to the hub.
    pub(crate) fn deliver(&self, control: StreamControl) {
        self.send(LinkControl::Stream(control));
    }

    /// Hands the peer's link-level video key to the hub.
    pub(crate) fn deliver_video_key(&self, grant: SignedMediaKeyGrant) {
        self.send(LinkControl::VideoKey(grant));
    }

    fn send(&self, control: LinkControl) {
        if self.controls.try_send((self.serial, control)).is_err() {
            tracing::debug!("screen share: a stream control was dropped");
        }
    }
}

/// A Space voice link as a carrier.
pub(crate) struct VoiceLinkCarrier {
    link: Arc<VoiceLink>,
    peer: CarrierPeer,
}

impl VoiceLinkCarrier {
    /// `link`, whose peer device's encryption key its account's current
    /// manifest names as `peer_encryption_public_key`.
    pub(crate) fn new(link: Arc<VoiceLink>, peer_encryption_public_key: X25519PublicKey) -> Self {
        let hello = link.peer_hello();
        let peer = CarrierPeer {
            peer: StreamPeer {
                account_id: hello.account_id,
                device_id: hello.device_id,
            },
            device_generation: hello.device_generation,
            signing_public_key: hello.device_signing_public_key,
            encryption_public_key: peer_encryption_public_key,
        };
        Self { link, peer }
    }
}

impl StreamCarrier for VoiceLinkCarrier {
    fn peer(&self) -> CarrierPeer {
        self.peer
    }

    fn video_session_id(&self) -> AudioSessionId {
        self.link.video_session_id()
    }

    fn send_control(&self, control: StreamControl) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async move { Ok(self.link.send_stream_control(control).await?) })
    }

    fn send_video_key(
        &self,
        grant: SignedMediaKeyGrant,
    ) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async move { Ok(self.link.send_video_key(grant).await?) })
    }

    fn open_frame_stream(
        &self,
        lane: FrameLane,
    ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>> {
        Box::pin(async move {
            Ok(match lane {
                FrameLane::Camera => self.link.open_camera_stream().await?,
                FrameLane::Video => self.link.open_video_stream().await?,
                FrameLane::Sound => self.link.open_sound_stream().await?,
            })
        })
    }

    fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>> {
        Box::pin(async move { Ok(self.link.accept_video_stream().await?) })
    }

    fn stats(&self) -> VoiceLinkStats {
        self.link.stats()
    }
}

/// A DM call's live-audio connection as a carrier: its controls go through
/// the call's control writer, its frames on the connection's own streams.
pub(crate) struct DirectCarrier {
    session: Arc<LiveAudioSession<HubAudioAuthority>>,
    control: mpsc::Sender<MediaControlMessage>,
    peer: CarrierPeer,
    video_session_id: AudioSessionId,
}

impl DirectCarrier {
    pub(crate) const fn new(
        session: Arc<LiveAudioSession<HubAudioAuthority>>,
        control: mpsc::Sender<MediaControlMessage>,
        peer: CarrierPeer,
        video_session_id: AudioSessionId,
    ) -> Self {
        Self {
            session,
            control,
            peer,
            video_session_id,
        }
    }
}

impl StreamCarrier for DirectCarrier {
    fn peer(&self) -> CarrierPeer {
        self.peer
    }

    fn video_session_id(&self) -> AudioSessionId {
        self.video_session_id
    }

    fn send_control(&self, control: StreamControl) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async move {
            timeout(
                CONTROL_SEND_TIMEOUT,
                self.control.send(MediaControlMessage::Stream(control)),
            )
            .await
            .map_err(|_| CarrierError::ControlTimeout)?
            .map_err(|_| CarrierError::ControlClosed)
        })
    }

    fn send_video_key(
        &self,
        grant: SignedMediaKeyGrant,
    ) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async move {
            timeout(
                CONTROL_SEND_TIMEOUT,
                self.control.send(MediaControlMessage::VideoKey(grant)),
            )
            .await
            .map_err(|_| CarrierError::ControlTimeout)?
            .map_err(|_| CarrierError::ControlClosed)
        })
    }

    fn open_frame_stream(
        &self,
        lane: FrameLane,
    ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>> {
        Box::pin(async move {
            let mut send = self.session.connection().open_uni().await?;
            let _ = send.send_mut().set_priority(lane.priority());
            Ok(Box::new(send) as VideoSendStream)
        })
    }

    fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>> {
        Box::pin(async move {
            let recv = self.session.connection().accept_uni().await?;
            let recv: ScopedRecvStream = Box::pin(recv);
            Ok(recv)
        })
    }

    fn stats(&self) -> VoiceLinkStats {
        let connection = self.session.connection();
        VoiceLinkStats {
            path: connection.selected_transport().path,
            rtt: connection.selected_rtt(),
            congestion_window_bytes: None,
            lost_packets: 0,
            sent_bytes: 0,
        }
    }
}
