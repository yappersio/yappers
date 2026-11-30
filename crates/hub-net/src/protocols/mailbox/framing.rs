//! Existing 16-byte Hub framing with mailbox receive admission and fixed progress limits.

use super::ClientError;
use hub_core::{
    codec::encode_canonical_body,
    frame::{FRAME_HEADER_LEN, FrameHeader},
    mailbox::{frame_decode::DecodedMailboxFrame, ops::MailboxFrame},
    message::MessageType,
};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{Instant, sleep_until, timeout_at},
};

/// Fixed deadline for one complete request or response frame.
pub const FRAME_DEADLINE: Duration = Duration::from_secs(5);
/// Initial allowance before enforcing large-frame progress.
pub const PROGRESS_GRACE: Duration = Duration::from_secs(1);
/// Minimum large-frame progress after the initial second.
pub const MINIMUM_BYTES_PER_SECOND: usize = 64 * 1024;
/// Aggregate encoded buffers admitted across this handler or client.
pub const RECEIVE_BYTES: usize = 32 * 1024 * 1024;
/// One Get's copy-byte allowance plus complete frame overhead for at most 64 replies.
pub const RESPONSE_WIRE_BYTES: usize =
    1024 * 1024 + super::policy::MAX_GET_RESULTS * REPLY_OVERHEAD_BYTES;
/// Conservative complete-frame allowance above copy bytes for each Get result.
pub const REPLY_OVERHEAD_BYTES: usize = 256;

// abuse-and-capacity.md progress checks remain frequent within the fixed deadline.
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(100);
// Bodies are copied through a small scratch block so a declared length, or a
// header-only frame, reserves no body bytes and allocates no body-sized buffer.
const READ_CHUNK_BYTES: usize = 4 * 1024;

mod receive_budget;
pub use receive_budget::{
    CONNECTION_RECEIVE_BYTES, ReceiveBudget, ReceivePermit, SOURCE_RECEIVE_BYTES, StandingCheck,
};

/// Decoded envelope and semantic status together with its live byte reservation.
pub struct ReceivedFrame {
    decoded: DecodedMailboxFrame,
    permit: ReceivePermit,
    received_bytes: usize,
}
impl ReceivedFrame {
    /// Envelope-preserving payload classification, including safe Unknown.
    pub const fn decoded(&self) -> &DecodedMailboxFrame {
        &self.decoded
    }
    /// Complete accepted wire bytes, including the fixed Hub header.
    pub const fn received_bytes(&self) -> usize {
        self.received_bytes
    }
    /// Transfers both values; retain the permit until the frame's processing is done.
    pub fn into_parts(self) -> (DecodedMailboxFrame, ReceivePermit) {
        (self.decoded, self.permit)
    }
}

/// An ordered response batch whose receive reservation lasts as long as its frames.
/// Raw-envelope callers retain this value while inspecting or parking its bytes.
/// Typed client methods decode under the guard and release it after decoding.
pub struct ReceivedFrames {
    frames: Vec<DecodedMailboxFrame>,
    _permits: Vec<ReceivePermit>,
    received_bytes: usize,
}
impl ReceivedFrames {
    pub(super) fn new(
        frames: Vec<DecodedMailboxFrame>,
        permits: Vec<ReceivePermit>,
        received_bytes: usize,
    ) -> Self {
        Self {
            frames,
            _permits: permits,
            received_bytes,
        }
    }
    /// Complete accepted response wire bytes for caller turn accounting.
    pub const fn received_bytes(&self) -> usize {
        self.received_bytes
    }
    /// Exact envelopes and independent per-payload classifications, in stream order.
    pub fn frames(&self) -> &[DecodedMailboxFrame] {
        &self.frames
    }
}

/// Reads one house frame with hierarchical chunk reservations. A header reserves
/// at most 64 KiB of body memory; later chunks are allocated only as data arrives.
pub async fn read_frame<R: AsyncRead + Unpin + Send + ?Sized>(
    reader: &mut R,
    budget: &ReceiveBudget,
) -> Result<ReceivedFrame, ClientError> {
    read_frame_limited(reader, budget, RECEIVE_BYTES).await
}

pub(super) async fn read_frame_limited<R: AsyncRead + Unpin + Send + ?Sized>(
    reader: &mut R,
    budget: &ReceiveBudget,
    maximum: usize,
) -> Result<ReceivedFrame, ClientError> {
    read_frame_limited_or_end(reader, budget, maximum)
        .await?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into())
}

// An empty next header is EOF; a partial header is a malformed stream. This
// distinction prevents a truncated second frame from disguising a Get refusal.
pub(super) async fn read_frame_limited_or_end<R: AsyncRead + Unpin + Send + ?Sized>(
    reader: &mut R,
    budget: &ReceiveBudget,
    maximum: usize,
) -> Result<Option<ReceivedFrame>, ClientError> {
    if maximum < FRAME_HEADER_LEN {
        return Err(ClientError::Capacity);
    }
    let started = Instant::now();
    let deadline = started + FRAME_DEADLINE;
    let mut header_bytes = [0; FRAME_HEADER_LEN];
    let first = header_bytes.first_mut().ok_or(ClientError::Capacity)?;
    if timeout_at(deadline, reader.read(std::slice::from_mut(first)))
        .await
        .map_err(|_| ClientError::Timeout)??
        == 0
    {
        return Ok(None);
    }
    let rest = header_bytes.get_mut(1..).ok_or(ClientError::Capacity)?;
    timeout_at(deadline, reader.read_exact(rest))
        .await
        .map_err(|_| ClientError::Timeout)??;
    let header = FrameHeader::decode(&header_bytes)?;
    if header.message_type() != MessageType::MailboxFrame {
        return Err(ClientError::UnexpectedReply);
    }
    let length = usize::try_from(header.body_len()).map_err(|_| ClientError::Capacity)?;
    let received_bytes = length
        .checked_add(FRAME_HEADER_LEN)
        .ok_or(ClientError::Capacity)?;
    if received_bytes > maximum {
        return Err(ClientError::UnexpectedReply);
    }
    // The header alone is admitted. Body reservations and allocations grow only
    // with bytes that actually arrived, so a stalled declared length costs 16 B.
    let mut permit = budget.reserve_frame(FRAME_HEADER_LEN, received_bytes)?;
    let mut bytes = Vec::new();
    let mut scratch = [0_u8; READ_CHUNK_BYTES];
    let mut read = 0;
    let mut tick = started + PROGRESS_GRACE;
    while read < length {
        let wanted = (length - read).min(READ_CHUNK_BYTES);
        let remaining = scratch.get_mut(..wanted).ok_or(ClientError::Capacity)?;
        tokio::select! {
            result = reader.read(remaining) => {
                let count = result?;
                if count == 0 { return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into()); }
                permit.grow(budget, count)?;
                bytes.try_reserve(count).map_err(|_| ClientError::Capacity)?;
                bytes.extend_from_slice(
                    scratch.get(..count).ok_or(ClientError::Capacity)?,
                );
                read = read.checked_add(count).ok_or(ClientError::Capacity)?;
            }
            _ = sleep_until(deadline) => return Err(ClientError::Timeout),
            _ = sleep_until(tick), if length >= MINIMUM_BYTES_PER_SECOND => {
                require_progress(started, read)?;
                tick = Instant::now() + PROGRESS_POLL_INTERVAL;
            }
        }
    }
    if Instant::now() > deadline {
        return Err(ClientError::Timeout);
    }
    // The final read can win select against an already-ready progress tick.
    // Completion does not waive the minimum rate accumulated before that read.
    if length >= MINIMUM_BYTES_PER_SECOND {
        require_progress(started, read)?;
    }
    let decoded = MailboxFrame::decode_with_payload_status(&bytes)?;
    Ok(Some(ReceivedFrame {
        decoded,
        permit,
        received_bytes,
    }))
}

fn require_progress(started: Instant, read: usize) -> Result<(), ClientError> {
    let elapsed = Instant::now().saturating_duration_since(started + PROGRESS_GRACE);
    let required = elapsed
        .as_millis()
        .saturating_mul(MINIMUM_BYTES_PER_SECOND as u128)
        / 1000;
    if (read as u128) < required {
        return Err(ClientError::Progress);
    }
    Ok(())
}

/// Writes one canonical mailbox envelope through the unchanged generic Hub header.
pub async fn write_frame<W: AsyncWrite + Unpin + Send + ?Sized>(
    writer: &mut W,
    frame: &MailboxFrame,
) -> Result<(), ClientError> {
    let body = encode_canonical_body(frame)?;
    let header = FrameHeader::new(MessageType::MailboxFrame, body.len())?;
    timeout_at(Instant::now() + FRAME_DEADLINE, async {
        writer.write_all(&header.encode()).await?;
        writer.write_all(&body).await
    })
    .await
    .map_err(|_| ClientError::Timeout)??;
    Ok(())
}

// Writes bytes already encoded before beginning the peer-failure boundary.
pub(super) async fn write_encoded_frame<W: AsyncWrite + Unpin + Send + ?Sized>(
    writer: &mut W,
    bytes: &[u8],
) -> Result<(), ClientError> {
    timeout_at(Instant::now() + FRAME_DEADLINE, writer.write_all(bytes))
        .await
        .map_err(|_| ClientError::Timeout)??;
    Ok(())
}

/// Requires EOF without another byte before allowing effects or accepting a reply sequence.
pub async fn require_end<R: AsyncRead + Unpin + Send + ?Sized>(
    reader: &mut R,
) -> Result<(), ClientError> {
    let mut byte = [0; 1];
    let count = timeout_at(Instant::now() + FRAME_DEADLINE, reader.read(&mut byte))
        .await
        .map_err(|_| ClientError::Timeout)??;
    if count != 0 {
        return Err(ClientError::UnexpectedReply);
    }
    Ok(())
}

#[cfg(test)]
mod attack_tests;
#[cfg(test)]
mod tests;
