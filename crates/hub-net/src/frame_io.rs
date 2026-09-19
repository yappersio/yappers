use std::time::Duration;

use hub_core::{
    codec::{CanonicalWireError, WireBody, decode_canonical_body, encode_canonical_body},
    frame::{FRAME_HEADER_LEN, FrameError, FrameHeader},
    message::MessageType,
};
use iroh::endpoint::{ReadExactError, RecvStream, SendStream, VarInt, WriteError};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout, timeout_at};

use crate::{AuthorityExchangeDeadline, AuthorityTransferPermit, ProtocolResourceError};

/// Per-exchange declared-frame byte admission.
///
/// The owner keeps this local to one response exchange. Reservations are not
/// released because received bytes remain part of that exchange's response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxFetchResponseFrameBudget {
    limit: usize,
    used: usize,
}

impl MailboxFetchResponseFrameBudget {
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self { limit, used: 0 }
    }

    #[must_use]
    pub const fn used_bytes(self) -> usize {
        self.used
    }

    pub fn reserve_frame_bytes(&mut self, bytes: usize) -> Result<(), ProtocolResourceError> {
        self.used = self
            .used
            .checked_add(bytes)
            .filter(|total| *total <= self.limit)
            .ok_or(ProtocolResourceError::MailboxFetchResponseByteLimit)?;
        Ok(())
    }
}

/// Per-direction framed-byte admission for one authority exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameBudgetKind {
    AuthorityExchange,
    MailboxFetchResponse,
}

impl FrameBudgetKind {
    const fn arithmetic_error(self) -> ProtocolResourceError {
        match self {
            Self::AuthorityExchange => ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
            Self::MailboxFetchResponse => ProtocolResourceError::MailboxFetchResponseByteLimit,
        }
    }

    const fn byte_limit_error(self) -> ProtocolResourceError {
        match self {
            Self::AuthorityExchange => ProtocolResourceError::AuthorityExchangeByteLimit,
            Self::MailboxFetchResponse => ProtocolResourceError::MailboxFetchResponseByteLimit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorityExchangeFrameBudget {
    kind: FrameBudgetKind,
    limit: usize,
    used: usize,
}

impl AuthorityExchangeFrameBudget {
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self {
            kind: FrameBudgetKind::AuthorityExchange,
            limit,
            used: 0,
        }
    }

    #[must_use]
    pub const fn for_mailbox_fetch_response(limit: usize) -> Self {
        Self {
            kind: FrameBudgetKind::MailboxFetchResponse,
            limit,
            used: 0,
        }
    }

    #[must_use]
    pub const fn used_bytes(self) -> usize {
        self.used
    }

    pub fn reserve_frame_bytes(&mut self, bytes: usize) -> Result<(), ProtocolResourceError> {
        let used = self
            .used
            .checked_add(bytes)
            .ok_or(self.kind.arithmetic_error())?;
        if used > self.limit {
            return Err(self.kind.byte_limit_error());
        }
        self.used = used;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct OwnedFrame {
    header: FrameHeader,
    body: Vec<u8>,
}

impl OwnedFrame {
    #[must_use]
    pub const fn header(&self) -> FrameHeader {
        self.header
    }

    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn decode<T: WireBody>(&self) -> Result<T, FrameIoError> {
        if self.header.message_type() != T::MESSAGE_TYPE {
            return Err(FrameIoError::UnexpectedMessageType {
                actual: self.header.message_type(),
            });
        }
        decode_canonical_body(&self.body).map_err(FrameIoError::Canonical)
    }
}

/// Reads exactly one frame. The deadline covers header and body together.
pub async fn read_frame(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_inner(recv, allowed, deadline, false, None)
        .await?
        .ok_or(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0)))
}

/// Reads one authority page frame after reserving its declared bytes.
///
/// Call only for inbound paged authority. The supplied permit retains every
/// successful reservation until its owner drops it after trusted use ends.
pub async fn read_frame_with_authority_admission(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
    admission: &mut AuthorityTransferPermit,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_inner(
        recv,
        allowed,
        deadline,
        false,
        Some(FrameAdmission::Authority(admission)),
    )
    .await?
    .ok_or(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0)))
}

/// Reads one frame after reserving its declared complete wire size in a local
/// response budget, before body allocation or read.
pub async fn read_frame_with_byte_budget(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
    budget: &mut MailboxFetchResponseFrameBudget,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_inner(
        recv,
        allowed,
        deadline,
        false,
        Some(FrameAdmission::MailboxFetchResponse(budget)),
    )
    .await?
    .ok_or(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0)))
}

/// Reads one frame with separate absolute header and body deadlines.
///
/// Header shape and aggregate framed-byte admission are checked before body
/// allocation. Body time is derived from its validated declared length and is
/// capped by the fixed-start phase and hard exchange deadlines.
pub async fn read_frame_with_authority_exchange_budget(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    header_deadline: Instant,
    phase_deadline: Instant,
    exchange_deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_with_authority_exchange_admission_inner(
        recv,
        allowed,
        header_deadline,
        phase_deadline,
        exchange_deadline,
        budget,
        None,
    )
    .await
}

/// Reads one authority frame with fixed-start deadlines and both local and
/// shared aggregate admission before body allocation.
pub async fn read_frame_with_authority_exchange_admission(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    header_deadline: Instant,
    phase_deadline: Instant,
    exchange_deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: &mut AuthorityTransferPermit,
) -> Result<OwnedFrame, FrameIoError> {
    read_frame_with_authority_exchange_admission_inner(
        recv,
        allowed,
        header_deadline,
        phase_deadline,
        exchange_deadline,
        budget,
        Some(admission),
    )
    .await
}

async fn read_frame_with_authority_exchange_admission_inner(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    header_deadline: Instant,
    phase_deadline: Instant,
    exchange_deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: Option<&mut AuthorityTransferPermit>,
) -> Result<OwnedFrame, FrameIoError> {
    let header_deadline = header_deadline
        .min(phase_deadline)
        .min(exchange_deadline.hard_deadline());
    if header_deadline <= Instant::now() {
        let _ = recv.stop(frame_abort_code());
        return Err(FrameIoError::ReadTimeout);
    }

    let mut header_bytes = [0_u8; FRAME_HEADER_LEN];
    let header_result = timeout_at(header_deadline, recv.read_exact(&mut header_bytes)).await;
    match header_result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            let _ = recv.stop(frame_abort_code());
            return Err(FrameIoError::ReadHeader(error));
        }
        Err(_) => {
            let _ = recv.stop(frame_abort_code());
            return Err(FrameIoError::ReadTimeout);
        }
    }

    let header = FrameHeader::decode(&header_bytes).map_err(|error| {
        let _ = recv.stop(frame_abort_code());
        FrameIoError::Frame(error)
    })?;
    if !allowed.contains(&header.message_type()) {
        let _ = recv.stop(frame_abort_code());
        return Err(FrameIoError::UnexpectedMessageType {
            actual: header.message_type(),
        });
    }
    let prepared =
        prepare_authority_frame(header, phase_deadline, exchange_deadline, budget, admission);
    let (body_len, body_deadline) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = recv.stop(frame_abort_code());
            return Err(error.into());
        }
    };
    if body_deadline <= Instant::now() {
        let _ = recv.stop(frame_abort_code());
        return Err(FrameIoError::ReadTimeout);
    }

    let mut body = vec![0_u8; body_len];
    let body_result = timeout_at(body_deadline, recv.read_exact(&mut body)).await;
    match body_result {
        Ok(Ok(())) => Ok(OwnedFrame { header, body }),
        Ok(Err(error)) => {
            let _ = recv.stop(frame_abort_code());
            Err(FrameIoError::ReadBody(error))
        }
        Err(_) => {
            let _ = recv.stop(frame_abort_code());
            Err(FrameIoError::ReadTimeout)
        }
    }
}

fn prepare_authority_frame(
    header: FrameHeader,
    phase_deadline: Instant,
    exchange_deadline: AuthorityExchangeDeadline,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: Option<&mut AuthorityTransferPermit>,
) -> Result<(usize, Instant), ProtocolResourceError> {
    let body_len =
        usize::try_from(header.body_len()).map_err(|_| budget.kind.byte_limit_error())?;
    let frame_bytes = FRAME_HEADER_LEN
        .checked_add(body_len)
        .ok_or(budget.kind.arithmetic_error())?;
    budget.reserve_frame_bytes(frame_bytes)?;
    if let Some(admission) = admission {
        admission.reserve_frame_bytes(frame_bytes)?;
    }
    let frame_bytes = u64::try_from(frame_bytes).map_err(|_| budget.kind.arithmetic_error())?;
    let byte_limit = u64::try_from(budget.limit).map_err(|_| budget.kind.arithmetic_error())?;
    let admitted_phase_deadline = exchange_deadline.cumulative_deadline(
        u64::try_from(budget.used_bytes()).map_err(|_| budget.kind.arithmetic_error())?,
        byte_limit,
    )?;
    let body_deadline = exchange_deadline.frame_deadline(
        Instant::now(),
        frame_bytes,
        byte_limit,
        phase_deadline.min(admitted_phase_deadline),
    )?;
    Ok((body_len, body_deadline))
}

/// Reads one frame, or returns `None` when the peer cleanly finishes before
/// starting another frame.
pub async fn read_frame_or_eof(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
) -> Result<Option<OwnedFrame>, FrameIoError> {
    read_frame_inner(recv, allowed, deadline, true, None).await
}

async fn read_frame_inner(
    recv: &mut RecvStream,
    allowed: &[MessageType],
    deadline: Duration,
    allow_eof: bool,
    mut admission: Option<FrameAdmission<'_>>,
) -> Result<Option<OwnedFrame>, FrameIoError> {
    let result = timeout(deadline, async {
        let mut header_bytes = [0_u8; FRAME_HEADER_LEN];
        match recv.read_exact(&mut header_bytes).await {
            Ok(()) => {}
            Err(ReadExactError::FinishedEarly(0)) if allow_eof => return Ok(None),
            Err(error) => return Err(FrameIoError::ReadHeader(error)),
        }
        let header = FrameHeader::decode(&header_bytes).map_err(FrameIoError::Frame)?;
        if !allowed.contains(&header.message_type()) {
            return Err(FrameIoError::UnexpectedMessageType {
                actual: header.message_type(),
            });
        }

        let byte_limit_error = admission.as_ref().map_or(
            ProtocolResourceError::MailboxFetchResponseByteLimit,
            FrameAdmission::byte_limit_error,
        );
        let body_len = usize::try_from(header.body_len()).map_err(|_| byte_limit_error)?;
        if let Some(admission) = admission.as_mut() {
            admission.reserve_frame_bytes(
                FRAME_HEADER_LEN
                    .checked_add(body_len)
                    .ok_or(byte_limit_error)?,
            )?;
        }

        let mut body = vec![0_u8; body_len];
        recv.read_exact(&mut body)
            .await
            .map_err(FrameIoError::ReadBody)?;
        Ok(Some(OwnedFrame { header, body }))
    })
    .await;
    match result {
        Ok(Ok(frame)) => Ok(frame),
        Ok(Err(error)) => {
            let _ = recv.stop(frame_abort_code());
            Err(error)
        }
        Err(_) => {
            let _ = recv.stop(frame_abort_code());
            Err(FrameIoError::ReadTimeout)
        }
    }
}

enum FrameAdmission<'a> {
    Authority(&'a mut AuthorityTransferPermit),
    MailboxFetchResponse(&'a mut MailboxFetchResponseFrameBudget),
}

impl FrameAdmission<'_> {
    const fn byte_limit_error(&self) -> ProtocolResourceError {
        match self {
            Self::Authority(_) => ProtocolResourceError::AuthorityTransferByteLimit,
            Self::MailboxFetchResponse(_) => ProtocolResourceError::MailboxFetchResponseByteLimit,
        }
    }

    fn reserve_frame_bytes(&mut self, bytes: usize) -> Result<(), ProtocolResourceError> {
        match self {
            Self::Authority(admission) => admission.reserve_frame_bytes(bytes),
            Self::MailboxFetchResponse(budget) => budget.reserve_frame_bytes(bytes),
        }
    }
}

/// Writes exactly one frame without finishing the stream. The caller may send
/// another frame or finish after receiving its protocol response.
pub async fn write_frame(
    send: &mut SendStream,
    message_type: MessageType,
    body: &[u8],
    deadline: Duration,
) -> Result<(), FrameIoError> {
    let header = FrameHeader::new(message_type, body.len()).map_err(FrameIoError::Frame)?;
    let result = timeout(deadline, async {
        send.write_all(&header.encode())
            .await
            .map_err(FrameIoError::Write)?;
        send.write_all(body).await.map_err(FrameIoError::Write)
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            let _ = send.reset(frame_abort_code());
            Err(error)
        }
        Err(_) => {
            let _ = send.reset(frame_abort_code());
            Err(FrameIoError::WriteTimeout)
        }
    }
}

/// Writes exactly one frame before an absolute deadline.
pub async fn write_frame_until(
    send: &mut SendStream,
    message_type: MessageType,
    body: &[u8],
    deadline: Instant,
) -> Result<(), FrameIoError> {
    let header = FrameHeader::new(message_type, body.len()).map_err(FrameIoError::Frame)?;
    if deadline <= Instant::now() {
        let _ = send.reset(frame_abort_code());
        return Err(FrameIoError::WriteTimeout);
    }
    let result = timeout_at(deadline, async {
        send.write_all(&header.encode())
            .await
            .map_err(FrameIoError::Write)?;
        send.write_all(body).await.map_err(FrameIoError::Write)
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            let _ = send.reset(frame_abort_code());
            Err(error)
        }
        Err(_) => {
            let _ = send.reset(frame_abort_code());
            Err(FrameIoError::WriteTimeout)
        }
    }
}

pub async fn read_wire_body<T: WireBody>(
    recv: &mut RecvStream,
    deadline: Duration,
) -> Result<T, FrameIoError> {
    read_frame(recv, &[T::MESSAGE_TYPE], deadline)
        .await?
        .decode()
}

pub async fn write_wire_body<T: WireBody>(
    send: &mut SendStream,
    value: &T,
    deadline: Duration,
) -> Result<(), FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    write_frame(send, T::MESSAGE_TYPE, &body, deadline).await
}

/// Reads exactly one frame from a generic transport stream.
///
/// This reuses the same wire encoding and per-type body limits as
/// [`read_frame`], for transports that are not Iroh-typed (for example the
/// scoped-protocol in-memory link). Unlike [`read_frame`], there is no
/// stream-abort side effect on failure: a generic `AsyncRead` has no `stop`
/// primitive, so callers rely on dropping the stream to signal the peer.
/// Errors are reported through [`GenericFrameIoError`] rather than
/// [`FrameIoError`], since a generic stream cannot produce Iroh-typed read
/// or write errors.
pub async fn read_frame_generic<R>(
    recv: &mut R,
    allowed: &[MessageType],
    deadline: Duration,
) -> Result<OwnedFrame, GenericFrameIoError>
where
    R: AsyncRead + Unpin + Send,
{
    let result = timeout(deadline, async {
        let mut header_bytes = [0_u8; FRAME_HEADER_LEN];
        recv.read_exact(&mut header_bytes)
            .await
            .map_err(GenericFrameIoError::Io)?;
        let header = FrameHeader::decode(&header_bytes).map_err(GenericFrameIoError::Frame)?;
        if !allowed.contains(&header.message_type()) {
            return Err(GenericFrameIoError::UnexpectedMessageType {
                actual: header.message_type(),
            });
        }
        let body_len = usize::try_from(header.body_len()).map_err(|_| {
            GenericFrameIoError::Frame(FrameError::BodyLengthOverflow {
                actual: header.body_len() as usize,
            })
        })?;
        let mut body = vec![0_u8; body_len];
        recv.read_exact(&mut body)
            .await
            .map_err(GenericFrameIoError::Io)?;
        Ok(OwnedFrame { header, body })
    })
    .await;
    match result {
        Ok(frame) => frame,
        Err(_) => Err(GenericFrameIoError::ReadTimeout),
    }
}

/// Writes exactly one frame to a generic transport stream.
///
/// This reuses the same wire encoding and per-type body limits as
/// [`write_frame`], for transports that are not Iroh-typed. See
/// [`read_frame_generic`] for why there is no stream-abort side effect and
/// why errors are reported through [`GenericFrameIoError`].
pub async fn write_frame_generic<W>(
    send: &mut W,
    message_type: MessageType,
    body: &[u8],
    deadline: Duration,
) -> Result<(), GenericFrameIoError>
where
    W: AsyncWrite + Unpin + Send,
{
    let header = FrameHeader::new(message_type, body.len()).map_err(GenericFrameIoError::Frame)?;
    let result = timeout(deadline, async {
        send.write_all(&header.encode())
            .await
            .map_err(GenericFrameIoError::Io)?;
        send.write_all(body).await.map_err(GenericFrameIoError::Io)
    })
    .await;
    match result {
        Ok(written) => written,
        Err(_) => Err(GenericFrameIoError::WriteTimeout),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FrameIoError {
    #[error("frame read deadline elapsed")]
    ReadTimeout,
    #[error("frame write deadline elapsed")]
    WriteTimeout,
    #[error("failed to read frame header: {0}")]
    ReadHeader(ReadExactError),
    #[error("failed to read frame body: {0}")]
    ReadBody(ReadExactError),
    #[error("failed to write frame: {0}")]
    Write(WriteError),
    #[error("unexpected message type on this protocol: {actual:?}")]
    UnexpectedMessageType { actual: MessageType },
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error(transparent)]
    Frame(FrameError),
    #[error(transparent)]
    Canonical(CanonicalWireError),
}

/// Failure modes for [`read_frame_generic`] and [`write_frame_generic`].
///
/// Kept separate from [`FrameIoError`] because those two functions run over
/// a generic `AsyncRead`/`AsyncWrite` stream rather than an Iroh
/// [`RecvStream`]/[`SendStream`], so they can only ever produce a generic
/// [`std::io::Error`], never the Iroh-typed [`ReadExactError`] or
/// [`WriteError`]. Adding a variant to `FrameIoError` instead would break
/// every exhaustive match already written against it.
#[derive(Debug, thiserror::Error)]
pub enum GenericFrameIoError {
    #[error("frame read deadline elapsed")]
    ReadTimeout,
    #[error("frame write deadline elapsed")]
    WriteTimeout,
    #[error("unexpected message type on this protocol: {actual:?}")]
    UnexpectedMessageType { actual: MessageType },
    #[error(transparent)]
    Frame(FrameError),
    #[error("generic stream io failed: {0}")]
    Io(std::io::Error),
}

fn frame_abort_code() -> VarInt {
    VarInt::from_u32(0x100)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hub_core::{frame::FRAME_HEADER_LEN, message::MessageType};

    use super::{AuthorityExchangeFrameBudget, FrameHeader, prepare_authority_frame};
    use crate::{
        AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AuthorityExchangeDeadline,
        AuthorityExchangePolicy, AuthorityTransferResources, ProtocolResourceError,
    };

    #[test]
    fn authority_exchange_rejects_cumulative_declared_headers_before_body_allocation_and_releases_permit()
     {
        let limit = AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT as usize;
        let header = FrameHeader::new(MessageType::RoomSync, 1).unwrap();
        let declared = FRAME_HEADER_LEN + 1;
        let prior = limit - declared + 1;
        let resources = AuthorityTransferResources::new(limit);
        let mut permit = resources.begin_transfer();
        let mut budget = AuthorityExchangeFrameBudget::new(limit);
        budget.reserve_frame_bytes(prior).unwrap();
        permit.reserve_frame_bytes(prior).unwrap();

        assert_eq!(
            prepare_authority_frame(
                header,
                tokio::time::Instant::now() + Duration::from_secs(1),
                AuthorityExchangeDeadline::start(AuthorityExchangePolicy::default()).unwrap(),
                &mut budget,
                Some(&mut permit),
            ),
            Err(ProtocolResourceError::AuthorityExchangeByteLimit)
        );
        assert_eq!(resources.available_bytes(), limit - prior);

        drop(permit);
        assert_eq!(resources.available_bytes(), limit);
        resources
            .begin_transfer()
            .reserve_frame_bytes(limit)
            .unwrap();
    }
}
