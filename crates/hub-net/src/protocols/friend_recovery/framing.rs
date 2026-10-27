//! Current canonical frames reuse the shared Hub header and authority deadline policy.
//! Byte admission happens before body allocation; EOF is required after the final response.
use super::*;
use crate::{AuthorityExchangeDeadline, AuthorityExchangeFrameBudget, AuthorityTransferPermit};
use hub_core::codec::encode_wire_frame;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};

/// One framed read/write failure; callers reset only the affected stream.
#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    /// Shared header, authority admission or transport read failure.
    #[error(transparent)]
    Frame(#[from] crate::frame_io::AuthorityFrameIoError),
    /// Malformed or unsupported canonical envelope/child.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Transport could not finish this stream.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Fixed-start authority policy expired.
    #[error("friend history frame deadline elapsed")]
    Timeout,
    /// Declared whole-wire bytes exceed the read's allowance.
    #[error("friend history frame budget exceeded")]
    Limit,
    /// A byte followed the terminal response.
    #[error("unexpected friend history stream continuation")]
    Trailing,
    /// Unexpected request/reply direction, routing or service result.
    #[error("friend history request or response binding failed")]
    Response,
}

/// Starts the existing artifact-authority deadline policy for one friend read.
pub(super) fn deadline() -> Result<AuthorityExchangeDeadline, Error> {
    AuthorityExchangeDeadline::start(crate::resources::artifact_authority_exchange_policy())
        .map_err(|_| Error::Limit)
}
/// Fixed-start maximum phase deadline for the complete 64 MiB response.
pub(super) fn phase(deadline: AuthorityExchangeDeadline) -> Result<Instant, Error> {
    deadline
        .cumulative_deadline(
            MAX_FRIEND_RECOVERY_BYTES as u64,
            MAX_FRIEND_RECOVERY_BYTES as u64,
        )
        .map_err(|_| Error::Limit)
}
/// Reserves a declared shared frame before allocating and preserves future routing.
pub(super) async fn read<R: AsyncRead + Unpin + Send>(
    recv: &mut R,
    deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: Option<&mut AuthorityTransferPermit>,
) -> Result<hub_core::friend_recovery::DecodedFriendRecoveryFrame, Error> {
    let raw = crate::frame_io::read_authority_frame_generic(
        recv,
        &[hub_core::message::MessageType::FriendRecoveryFrame],
        phase(deadline)?,
        deadline,
        budget,
        admission,
    )
    .await?;
    FriendRecoveryFrame::decode_with_payload_status(raw.body()).map_err(Into::into)
}
/// Writes one exact frame under the original deadline and byte allowance.
pub(super) async fn write<W: AsyncWrite + Unpin + Send>(
    send: &mut W,
    frame: &FriendRecoveryFrame,
    deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<(), Error> {
    let bytes = encode_wire_frame(frame)?;
    budget
        .reserve_frame_bytes(bytes.len())
        .map_err(|_| Error::Limit)?;
    let until = deadline
        .cumulative_deadline(budget.used_bytes() as u64, MAX_FRIEND_RECOVERY_BYTES as u64)
        .map_err(|_| Error::Limit)?
        .min(deadline.hard_deadline());
    if until <= Instant::now() {
        return Err(Error::Timeout);
    }
    timeout_at(until, send.write_all(&bytes))
        .await
        .map_err(|_| Error::Timeout)??;
    Ok(())
}
/// Requires EOF; trailing bytes never become a second request or accepted page.
pub(super) async fn require_end<R: AsyncRead + Unpin + Send>(
    recv: &mut R,
    until: Instant,
) -> Result<(), Error> {
    let mut byte = [0];
    if until <= Instant::now() {
        return Err(Error::Timeout);
    }
    match timeout_at(until, recv.read(&mut byte))
        .await
        .map_err(|_| Error::Timeout)??
    {
        0 => Ok(()),
        _ => Err(Error::Trailing),
    }
}
