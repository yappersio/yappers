//! Note 33, S7r2: a mini app's realtime frames on a voice link, one per
//! unidirectional stream of their own type.
//!
//! A frame's stream starts with
//! [`hub_core::app_realtime::APP_REALTIME_STREAM_MAGIC`], then the body's
//! length as a big-endian `u32`, then the canonical
//! [`AppRealtimeFrame`], and ends. The link's unidirectional streams are
//! shared with the screen share's frame streams, so the side that accepts
//! them reads each stream's first four bytes and routes it
//! ([`UniStreams`]): an app frame's stream to [`VoiceLink::recv_app_frame`],
//! any other -- a screen share frame, or a type a newer build sends -- to
//! [`VoiceLink::accept_video_stream`] with its first bytes put back, whose
//! reader takes or refuses it as before. Neither queue grows past
//! [`MAX_QUEUED_STREAMS`]: a stream past it is dropped, never waited for.

use std::{collections::VecDeque, time::Duration};

use hub_core::{
    app_realtime::{APP_REALTIME_FRAME_BYTES, APP_REALTIME_STREAM_MAGIC, AppRealtimeFrame},
    codec::{decode_canonical_body, encode_canonical_body},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::{Mutex as TokioMutex, Notify},
    time::timeout,
};

use super::{
    VoiceLink, VoiceLinkError,
    transport::VoiceLinkTransport,
    video::{CAMERA_STREAM_PRIORITY, SOUND_STREAM_PRIORITY},
};
use crate::ScopedRecvStream;

/// The priority of an app frame's stream: below a share's sound, above a
/// camera's frames and any screen video.
pub const APP_STREAM_PRIORITY: i32 = 4;

const _: () = assert!(SOUND_STREAM_PRIORITY > APP_STREAM_PRIORITY);
const _: () = assert!(APP_STREAM_PRIORITY > CAMERA_STREAM_PRIORITY);

/// How long one stream may take to name its type, and one app frame to
/// arrive whole.
pub const APP_STREAM_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// The most accepted streams of one type waiting for their reader.
pub const MAX_QUEUED_STREAMS: usize = 16;

/// Which reader a unidirectional stream goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UniKind {
    /// A screen share's frame, or any type this build does not route.
    Frame,
    /// One app realtime frame.
    App,
}

#[derive(Default)]
struct UniQueues {
    frames: VecDeque<ScopedRecvStream>,
    apps: VecDeque<ScopedRecvStream>,
}

impl UniQueues {
    fn queue(&mut self, kind: UniKind) -> &mut VecDeque<ScopedRecvStream> {
        match kind {
            UniKind::Frame => &mut self.frames,
            UniKind::App => &mut self.apps,
        }
    }
}

/// The link's accepted unidirectional streams, routed by type. One waiter
/// at a time accepts the link's next stream and hands its type read to a task
/// of its own, so a stream slow to name its type -- a lost one, say -- holds up
/// no other: the routed stream is queued and its reader woken.
#[derive(Default)]
pub(super) struct UniStreams {
    routed: std::sync::Arc<Routed>,
    accepting: TokioMutex<()>,
}

#[derive(Default)]
struct Routed {
    queues: std::sync::Mutex<UniQueues>,
    frame_ready: Notify,
    app_ready: Notify,
}

impl Routed {
    fn queues(&self) -> std::sync::MutexGuard<'_, UniQueues> {
        self.queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    const fn ready(&self, kind: UniKind) -> &Notify {
        match kind {
            UniKind::Frame => &self.frame_ready,
            UniKind::App => &self.app_ready,
        }
    }

    /// Queues one routed stream for its reader; past the cap it is dropped.
    fn push(&self, kind: UniKind, stream: ScopedRecvStream) {
        {
            let mut queues = self.queues();
            let queue = queues.queue(kind);
            if queue.len() >= MAX_QUEUED_STREAMS {
                return;
            }
            queue.push_back(stream);
        }
        self.ready(kind).notify_one();
    }
}

impl UniStreams {
    /// The next stream of `kind`.
    pub(super) async fn accept(
        &self,
        transport: &dyn VoiceLinkTransport,
        kind: UniKind,
    ) -> Result<ScopedRecvStream, VoiceLinkError> {
        loop {
            let ready = self.routed.ready(kind).notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            if let Some(stream) = self.routed.queues().queue(kind).pop_front() {
                return Ok(stream);
            }
            let accepted = tokio::select! {
                () = &mut ready => continue,
                guard = self.accepting.lock() => {
                    let accepted = tokio::select! {
                        accepted = transport.accept_uni() => accepted,
                        () = &mut ready => continue,
                    };
                    drop(guard);
                    accepted?
                }
            };
            let routed = std::sync::Arc::clone(&self.routed);
            tokio::spawn(async move {
                let (kind, stream) = route(accepted).await;
                routed.push(kind, stream);
            });
        }
    }
}

/// Reads `stream`'s type. Only a stream whose first four bytes are the app
/// magic is an app stream; every other one -- a share frame, an unknown type,
/// or one that ends, fails or stalls before four bytes -- goes to the frame
/// reader with what it sent put back, so that reader sees the stream exactly
/// as it would have without the routing.
async fn route(mut stream: ScopedRecvStream) -> (UniKind, ScopedRecvStream) {
    let mut magic = Vec::with_capacity(APP_REALTIME_STREAM_MAGIC.len());
    let _ = timeout(APP_STREAM_READ_TIMEOUT, async {
        let mut byte = [0_u8; 1];
        while magic.len() < APP_REALTIME_STREAM_MAGIC.len() {
            match stream.read(&mut byte).await {
                Ok(1) => magic.push(byte[0]),
                _ => return,
            }
        }
    })
    .await;
    if magic == APP_REALTIME_STREAM_MAGIC {
        return (UniKind::App, stream);
    }
    let restored: ScopedRecvStream = Box::pin(std::io::Cursor::new(magic).chain(stream));
    (UniKind::Frame, restored)
}

/// Why one app frame stream was not read.
#[derive(Debug, thiserror::Error)]
pub enum AppFrameIoError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the app frame's declared length is over its bound")]
    TooLarge,
    #[error("the app frame's stream carried bytes past its frame")]
    Trailing,
    #[error("reading the app frame took too long")]
    Timeout,
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
}

/// Reads the one frame an app stream carries after its type: the length,
/// exactly that many bytes, the stream's end, then the canonical body.
pub async fn read_app_frame<R: AsyncRead + Unpin + ?Sized>(
    stream: &mut R,
) -> Result<AppRealtimeFrame, AppFrameIoError> {
    timeout(APP_STREAM_READ_TIMEOUT, async {
        let length = usize::try_from(stream.read_u32().await?).unwrap_or(usize::MAX);
        if length > APP_REALTIME_FRAME_BYTES {
            return Err(AppFrameIoError::TooLarge);
        }
        let mut body = vec![0_u8; length];
        stream.read_exact(&mut body).await?;
        let mut after = [0_u8; 1];
        if stream.read(&mut after).await? != 0 {
            return Err(AppFrameIoError::Trailing);
        }
        Ok(decode_canonical_body::<AppRealtimeFrame>(&body)?)
    })
    .await
    .map_err(|_| AppFrameIoError::Timeout)?
}

/// The bytes one app frame's stream carries: type, length and body.
pub fn encode_app_frame_stream(frame: &AppRealtimeFrame) -> Result<Vec<u8>, VoiceLinkError> {
    let body = encode_canonical_body(frame)?;
    let length = u32::try_from(body.len()).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(8 + body.len());
    bytes.extend_from_slice(&APP_REALTIME_STREAM_MAGIC);
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

impl VoiceLink {
    /// Sends one app frame on a stream of its own and finishes it.
    pub async fn send_app_frame(&self, frame: &AppRealtimeFrame) -> Result<(), VoiceLinkError> {
        self.send_app_stream_bytes(&encode_app_frame_stream(frame)?)
            .await
    }

    /// Writes `bytes` as one app frame stream. Public for the tests that
    /// show a receiver refuses what a modified forwarder writes.
    pub async fn send_app_stream_bytes(&self, bytes: &[u8]) -> Result<(), VoiceLinkError> {
        let mut stream = self.transport.open_uni(APP_STREAM_PRIORITY).await?;
        stream
            .write_all(bytes)
            .await
            .map_err(|error| VoiceLinkError::Link(crate::ScopedLinkError::Io(error)))?;
        stream
            .shutdown()
            .await
            .map_err(|error| VoiceLinkError::Link(crate::ScopedLinkError::Io(error)))?;
        Ok(())
    }

    /// The next app frame the peer sent. A stream that does not hold one
    /// well-formed frame is skipped; only the link's end is an error.
    pub async fn recv_app_frame(&self) -> Result<AppRealtimeFrame, VoiceLinkError> {
        loop {
            let mut stream = self.uni.accept(&*self.transport, UniKind::App).await?;
            match read_app_frame(&mut stream).await {
                Ok(frame) => return Ok(frame),
                Err(error) => {
                    tracing::debug!(%error, "voice link: an app frame stream was skipped")
                }
            }
        }
    }
}
