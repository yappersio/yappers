//! Shared generic authority reads reserve the declared whole frame before allocating.
//! Fixed-start policy and phase deadlines apply equally to memory and Hub streams.
#![deny(warnings)]
#![deny(
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

/// Typed generic-stream authority framing failure without changing existing I/O errors.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AuthorityFrameIoError {
    /// Fixed-start frame deadline elapsed.
    #[error("authority frame deadline elapsed")]
    Timeout,
    /// Transport did not supply the declared bytes.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Invalid or over-limit shared Hub frame header.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// This protocol did not request this message family.
    #[error("unexpected authority message type")]
    UnexpectedType,
    /// Declared aggregate bytes or deadline policy cannot be admitted.
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
}

/// Reads under the existing authority policy with aggregate admission before allocation.
pub(crate) async fn read_authority_frame_generic<R: AsyncRead + Unpin + Send>(
    recv: &mut R,
    allowed: &[MessageType],
    phase: Instant,
    deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: Option<&mut AuthorityTransferPermit>,
) -> Result<OwnedFrame, AuthorityFrameIoError> {
    let header_deadline = deadline
        .frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            budget.limit as u64,
            phase,
        )?
        .min(deadline.hard_deadline());
    if header_deadline <= Instant::now() {
        return Err(AuthorityFrameIoError::Timeout);
    }
    let mut bytes = [0; FRAME_HEADER_LEN];
    timeout_at(header_deadline, recv.read_exact(&mut bytes))
        .await
        .map_err(|_| AuthorityFrameIoError::Timeout)??;
    let header = FrameHeader::decode(&bytes)?;
    if !allowed.contains(&header.message_type()) {
        return Err(AuthorityFrameIoError::UnexpectedType);
    }
    let (length, body_deadline) =
        prepare_authority_frame(header, phase, deadline, budget, admission)?;
    if body_deadline <= Instant::now() {
        return Err(AuthorityFrameIoError::Timeout);
    }
    let mut body = vec![0; length];
    timeout_at(body_deadline, recv.read_exact(&mut body))
        .await
        .map_err(|_| AuthorityFrameIoError::Timeout)??;
    Ok(OwnedFrame { header, body })
}

#[cfg(test)]
mod tests {
    //! Admission precedes body reads, and buffered data cannot bypass a fixed deadline.
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[tokio::test]
    async fn declared_frame_reserves_before_body_read() {
        let header = FrameHeader::new(MessageType::FriendRecoveryFrame, 100)
            .unwrap()
            .encode();
        let mut input = header.as_slice();
        let deadline = AuthorityExchangeDeadline::start(
            crate::resources::artifact_authority_exchange_policy(),
        )
        .unwrap();
        let mut budget = AuthorityExchangeFrameBudget::new(100);
        let result = read_authority_frame_generic(
            &mut input,
            &[MessageType::FriendRecoveryFrame],
            deadline.hard_deadline(),
            deadline,
            &mut budget,
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(AuthorityFrameIoError::Resource(
                ProtocolResourceError::AuthorityExchangeByteLimit
            ))
        ));
    }
    #[tokio::test(start_paused = true)]
    async fn buffered_data_cannot_complete_after_the_fixed_hard_deadline() {
        let header = FrameHeader::new(MessageType::FriendRecoveryFrame, 0)
            .unwrap()
            .encode();
        let mut input = header.as_slice();
        let deadline = AuthorityExchangeDeadline::start(
            crate::resources::artifact_authority_exchange_policy(),
        )
        .unwrap();
        tokio::time::advance(Duration::from_secs(36 * 60 + 1)).await;
        let mut budget = AuthorityExchangeFrameBudget::new(100);
        let result = read_authority_frame_generic(
            &mut input,
            &[MessageType::FriendRecoveryFrame],
            deadline.hard_deadline(),
            deadline,
            &mut budget,
            None,
        )
        .await;
        assert!(matches!(result, Err(AuthorityFrameIoError::Timeout)));
    }
}
