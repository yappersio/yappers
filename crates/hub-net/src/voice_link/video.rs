//! T13 (`docs/design/screen-share.md`): a screen share's video frames, one
//! per QUIC unidirectional stream. A frame's stream carries its `HVF1` header
//! and its ciphertext and is finished after them; a sender that gives a frame
//! up resets its stream instead, and the receiver's read of it fails. A
//! share's sound rides frame streams too, one per 20 ms frame. The control
//! stream is written at the highest priority, so heartbeats and key grants
//! never wait behind a keyframe; the sound's streams come next, then a
//! camera's small frames, ahead of any screen video; the voice datagrams go
//! ahead of all of them, which QUIC writes first in every packet.
//!
//! These helpers read and write one frame over any stream half: a voice
//! link's ([`super::VoiceLink::open_video_stream`]) or a DM call's live-audio
//! connection's.

use std::time::Duration;

use hub_core::{
    limits::VIDEO_FRAME_HEADER_BYTES,
    video_media::{EncryptedVideoFrame, VideoFrameError, VideoFrameHeader},
};
use iroh::endpoint::{SendStream, VarInt};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

use crate::HubSendStream;

/// The priority of a voice link's or live-audio connection's control stream.
pub const CONTROL_STREAM_PRIORITY: i32 = 10;
/// The priority of every frame stream of a share's sound, below the control
/// stream's and above any video's.
pub const SOUND_STREAM_PRIORITY: i32 = 5;
/// The priority of a camera's frame streams, below the sound's and above a
/// screen's: a small face frame must not wait behind a 300 KB keyframe.
pub const CAMERA_STREAM_PRIORITY: i32 = 3;
/// The priority of every screen video frame stream, below the camera's.
pub const VIDEO_STREAM_PRIORITY: i32 = 0;
/// What a keyframe's stream is raised by over its lane's other frames
/// ([`VideoSend::set_priority`]). Equal streams share the connection in
/// turns, so the small delta frames sent after a large keyframe finished
/// before it: before the first keyframe they were skipped, after it they
/// opened a gap, and both grow with the round trip the keyframe needs.
/// Raised, the keyframe goes first and the frames that need it follow.
pub const KEYFRAME_PRIORITY_RAISE: i32 = 1;

const _: () = assert!(CONTROL_STREAM_PRIORITY > SOUND_STREAM_PRIORITY);
const _: () = assert!(SOUND_STREAM_PRIORITY > CAMERA_STREAM_PRIORITY + KEYFRAME_PRIORITY_RAISE);
const _: () = assert!(CAMERA_STREAM_PRIORITY > VIDEO_STREAM_PRIORITY + KEYFRAME_PRIORITY_RAISE);

/// How long reading one frame's stream may take before it is given up.
pub const VIDEO_FRAME_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// The application code a given-up frame's stream is reset with.
const VIDEO_STREAM_RESET_CODE: u32 = 1;
/// The most a frame's buffer grows by before its bytes arrive: a frame's
/// declared length is never allocated up front.
const READ_CHUNK_BYTES: usize = 64 * 1024;

/// The sending half of one video frame's stream.
pub trait VideoSend: AsyncWrite + Send + Unpin {
    /// Gives the frame up: the peer's read of the stream fails. Nothing
    /// once the stream is finished or reset already.
    fn reset(&mut self);

    /// Writes this stream's bytes ahead of lower-priority streams, as a
    /// keyframe's ([`KEYFRAME_PRIORITY_RAISE`]). Nothing on a stream that
    /// has no priorities.
    fn set_priority(&mut self, _priority: i32) {}
}

/// One video frame's stream, as a voice link or live-audio connection opens
/// it.
pub type VideoSendStream = Box<dyn VideoSend>;

impl VideoSend for SendStream {
    fn reset(&mut self) {
        let _ = SendStream::reset(self, VarInt::from_u32(VIDEO_STREAM_RESET_CODE));
    }

    fn set_priority(&mut self, priority: i32) {
        let _ = SendStream::set_priority(self, priority);
    }
}

impl VideoSend for HubSendStream {
    fn reset(&mut self) {
        let _ = self
            .send_mut()
            .reset(VarInt::from_u32(VIDEO_STREAM_RESET_CODE));
    }

    fn set_priority(&mut self, priority: i32) {
        let _ = self.send_mut().set_priority(priority);
    }
}

/// Why one frame's stream could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum VideoFrameIoError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Frame(#[from] VideoFrameError),
    #[error("reading a video frame took too long")]
    Timeout,
    #[error("the video frame's stream ended before its frame did")]
    Truncated,
    #[error("the video frame's stream carried bytes past its frame")]
    Trailing,
}

/// Writes `frame` to `stream` and finishes it.
pub async fn write_video_frame<W: AsyncWrite + Unpin + ?Sized>(
    stream: &mut W,
    frame: &EncryptedVideoFrame,
) -> Result<(), VideoFrameIoError> {
    let declared = usize::try_from(frame.header.ciphertext_len).unwrap_or(usize::MAX);
    if declared != frame.ciphertext.len() {
        return Err(VideoFrameError::CiphertextSize(frame.ciphertext.len()).into());
    }
    let header = frame.header.encode()?;
    stream.write_all(&header).await?;
    stream.write_all(&frame.ciphertext).await?;
    stream.shutdown().await?;
    Ok(())
}

/// Reads the one frame `stream` carries, within
/// [`VIDEO_FRAME_READ_TIMEOUT`]: its header, then exactly the ciphertext it
/// declares, at most `VIDEO_FRAME_MAX_BYTES`, then the stream's end. The
/// buffer grows only as bytes arrive.
pub async fn read_video_frame<R: AsyncRead + Unpin + ?Sized>(
    stream: &mut R,
) -> Result<EncryptedVideoFrame, VideoFrameIoError> {
    timeout(VIDEO_FRAME_READ_TIMEOUT, async {
        let header = read_video_frame_header(stream).await?;
        read_video_frame_body(stream, header).await
    })
    .await
    .map_err(|_| VideoFrameIoError::Timeout)?
}

/// Reads and checks the header that starts a frame's stream, so a reader can
/// make room for the ciphertext it declares before reading it
/// ([`read_video_frame_body`]). No timeout of its own: the caller bounds the
/// whole read.
pub async fn read_video_frame_header<R: AsyncRead + Unpin + ?Sized>(
    stream: &mut R,
) -> Result<VideoFrameHeader, VideoFrameIoError> {
    let mut header = [0_u8; VIDEO_FRAME_HEADER_BYTES];
    stream.read_exact(&mut header).await.map_err(truncated)?;
    Ok(VideoFrameHeader::decode(&header)?)
}

/// Reads the rest of a frame's stream after its `header`: exactly the
/// ciphertext it declares, then the stream's end. The buffer grows only as
/// bytes arrive. No timeout of its own: the caller bounds the whole read.
pub async fn read_video_frame_body<R: AsyncRead + Unpin + ?Sized>(
    stream: &mut R,
    header: VideoFrameHeader,
) -> Result<EncryptedVideoFrame, VideoFrameIoError> {
    let declared = usize::try_from(header.ciphertext_len).unwrap_or(usize::MAX);
    let mut ciphertext = Vec::with_capacity(declared.min(READ_CHUNK_BYTES));
    (&mut *stream)
        .take(u64::from(header.ciphertext_len))
        .read_to_end(&mut ciphertext)
        .await?;
    if ciphertext.len() != declared {
        return Err(VideoFrameIoError::Truncated);
    }
    let mut after = [0_u8; 1];
    if stream.read(&mut after).await? != 0 {
        return Err(VideoFrameIoError::Trailing);
    }
    Ok(EncryptedVideoFrame { header, ciphertext })
}

fn truncated(error: std::io::Error) -> VideoFrameIoError {
    if error.kind() == std::io::ErrorKind::UnexpectedEof {
        VideoFrameIoError::Truncated
    } else {
        VideoFrameIoError::Io(error)
    }
}
