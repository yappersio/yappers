//! One bounded exchange; only completed protocol failures invalidate a pooled link.

use super::{ClientError, MailboxSession, response_limit};
use crate::protocols::mailbox::framing;
use hub_core::mailbox_next::{
    frame_decode::DecodedMailboxFrame,
    ops::{FrameKind, MailboxFrame},
};
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, timeout_at},
};

impl MailboxSession {
    /// Exchanges an intact envelope, preserving Unsupported responses for future operations.
    /// A response count above one is reserved for Get. One ERROR followed by exact
    /// EOF is a whole-request refusal and returns one guarded raw envelope even
    /// when `count` is larger, preserving unknown payload evidence for the caller.
    pub async fn exchange(
        &self,
        frame: MailboxFrame,
        count: usize,
    ) -> Result<framing::ReceivedFrames, ClientError> {
        self.exchange_bounded(frame, count, framing::RESPONSE_WIRE_BYTES)
            .await
    }

    /// Exchanges an envelope within a caller's remaining complete-wire-byte
    /// allowance. The lower of this and the operation bound is checked before
    /// allocating each declared frame, including unknown/error responses. The same
    /// single-ERROR plus exact-EOF count exception as `exchange` applies.
    pub async fn exchange_bounded(
        &self,
        frame: MailboxFrame,
        count: usize,
        wire_bytes: usize,
    ) -> Result<framing::ReceivedFrames, ClientError> {
        if count == 0
            || count > super::super::policy::MAX_GET_RESULTS
            || frame.kind.code() & 0x80 != 0
            || (count > 1 && frame.kind != FrameKind::GET)
        {
            return Err(ClientError::UnexpectedReply);
        }
        let maximum = response_limit(&frame)?.min(wire_bytes);
        if maximum < hub_core::frame::FRAME_HEADER_LEN {
            return Err(ClientError::Capacity);
        }
        let _active = self.0.active.enter(frame.request_id)?;
        // A caller's invalid envelope is a local error, before the connection's
        // completed-peer-failure classification can run.
        let encoded = hub_core::codec::encode_wire_frame(&frame)?;
        let deadline = Instant::now() + super::super::policy::EXCHANGE_TIMEOUT;
        let result = timeout_at(deadline, async {
            let (mut send, mut recv) = self.0.link.open_bi_controlled().await?;
            framing::write_encoded_frame(&mut send, &encoded).await?;
            send.shutdown().await?;
            let mut replies: Vec<DecodedMailboxFrame> = Vec::with_capacity(count);
            let mut permits = Vec::with_capacity(count);
            let mut received_bytes = 0_usize;
            for _ in 0..count {
                let remaining = maximum
                    .checked_sub(received_bytes)
                    .ok_or(ClientError::Capacity)?;
                let received =
                    match framing::read_frame_limited_or_end(&mut recv, &self.0.budget, remaining)
                        .await
                    {
                        Ok(Some(value)) => value,
                        Ok(None)
                            if replies.len() == 1
                                && replies
                                    .first()
                                    .is_some_and(|reply| reply.frame.kind == FrameKind::ERROR) =>
                        {
                            return Ok(framing::ReceivedFrames::new(
                                replies,
                                permits,
                                received_bytes,
                            ));
                        }
                        Ok(None) => return Err(ClientError::UnexpectedReply),
                        Err(ClientError::Capacity) => {
                            let _ = recv
                                .as_mut()
                                .get_mut()
                                .stop(super::super::BACKPRESSURE_CODE);
                            let _ = send
                                .as_mut()
                                .get_mut()
                                .reset(super::super::BACKPRESSURE_CODE);
                            return Err(retry_later());
                        }
                        Err(error) => return Err(error),
                    };
                let wire_bytes = received.received_bytes();
                let (decoded, _permit) = received.into_parts();
                if decoded.frame.request_id != frame.request_id {
                    return Err(ClientError::UnexpectedReply);
                }
                if decoded.frame.kind != FrameKind::ERROR
                    && decoded.frame.kind.code() != frame.kind.code() | 0x80
                {
                    return Err(ClientError::UnexpectedReply);
                }
                received_bytes = received_bytes
                    .checked_add(wire_bytes)
                    .ok_or(ClientError::Capacity)?;
                if received_bytes > maximum {
                    return Err(ClientError::Capacity);
                }
                replies.push(decoded);
                permits.push(_permit);
            }
            framing::require_end(&mut recv).await?;
            Ok(framing::ReceivedFrames::new(
                replies,
                permits,
                received_bytes,
            ))
        })
        .await
        .unwrap_or(Err(ClientError::Timeout))
        .map_err(backpressure);
        // Cancellation has no completed failure and leaves the lease reusable.
        if result.as_ref().err().is_some_and(invalidates_connection) {
            self.0.invalidate();
        }
        result
    }
}

fn backpressure(error: ClientError) -> ClientError {
    let code = match &error {
        ClientError::Io(error) => crate::scoped_stream_reset_code(error),
        ClientError::Transport(crate::ScopedLinkError::Io(error)) => {
            crate::scoped_stream_reset_code(error)
        }
        _ => None,
    };
    if matches!(
        error,
        ClientError::Transport(crate::ScopedLinkError::StreamRefused)
    ) || code == Some(super::super::BACKPRESSURE_CODE)
        || code == Some(crate::resources::STREAM_LIMIT_CODE)
    {
        retry_later()
    } else {
        error
    }
}

fn retry_later() -> ClientError {
    ClientError::Refused {
        code: hub_core::mailbox_next::error::ErrorCode::RETRY_LATER,
        retry_after_ms: super::super::policy::RETRY_AFTER_MS,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
    }
}

pub(super) fn invalidates_connection(error: &ClientError) -> bool {
    match error {
        ClientError::Canonical(hub_core::codec::CanonicalWireError::Unknown(_)) => false,
        ClientError::Timeout
        | ClientError::Progress
        | ClientError::Frame(_)
        | ClientError::Canonical(_)
        | ClientError::UnexpectedReply => true,
        ClientError::Io(error) => matches!(
            error.kind(),
            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsupported_payloads_and_local_capacity_do_not_poison_the_pool() {
        let future = ClientError::Canonical(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(3),
        ));
        assert!(!invalidates_connection(&future));
        assert!(!invalidates_connection(&ClientError::Capacity));
        assert!(!invalidates_connection(&retry_later()));
        assert!(invalidates_connection(&ClientError::UnexpectedReply));
        assert!(invalidates_connection(&ClientError::Timeout));
    }
}
