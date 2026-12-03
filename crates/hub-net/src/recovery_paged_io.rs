//! Fixed-start byte/work deadlines for the additive recovery v2 exchange.
use crate::{
    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AuthorityExchangeDeadline,
    AuthorityExchangeFrameBudget, AuthorityExchangePolicy, AuthorityTransferPermit, FrameIoError,
    HubConnection, ProtocolResourceError, read_frame_with_authority_exchange_admission,
    write_frame_until,
};
use hub_core::{
    codec::{WireBody, encode_canonical_body},
    frame::FRAME_HEADER_LEN,
    message::MessageType,
};
use iroh::endpoint::{RecvStream, SendStream};
use tokio::time::Instant;

/// One paged recovery exchange is sized by what the authority exchange admits, not by
/// [`hub_core::recovery::MAX_RECOVERY_CHAIN_BYTES`] (the governance reachability ceiling): a
/// deadline sized for that ceiling at the minimum rate lies past the hard maximum and would
/// refuse every exchange at start. Each side refuses a fragment whose declared size this
/// direction can no longer hold before sending or reading any page of it
/// (`AccountRecoveryError::HistoryTooLarge` in hub-app), so a larger history fails at once, never
/// after the full deadline; the governance checkpoint keeps what is sent at the account's live
/// state.
const EXCHANGE_BYTES: u64 = AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT;
pub const ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES: usize = (EXCHANGE_BYTES / 2) as usize;

/// Holds shared retained-byte admission until the caller has validated/adopted
/// the exchange. One fixed start covers claims and separately requested ancestry.
#[derive(Debug)]
pub struct AccountRecoveryPagedIo {
    deadline: AuthorityExchangeDeadline,
    inbound: AuthorityExchangeFrameBudget,
    outbound: AuthorityExchangeFrameBudget,
    admission: AuthorityTransferPermit,
}
impl AccountRecoveryPagedIo {
    pub fn new(connection: &HubConnection) -> Result<Self, FrameIoError> {
        // 128 MiB /128 KiB/s +60s service +1s frame =1085s; the existing
        // 20-minute authority ceiling admits the entire bounded v2 exchange.
        let policy = AuthorityExchangePolicy::default();
        policy.admitted_exchange_duration(EXCHANGE_BYTES, EXCHANGE_BYTES)?;
        Ok(Self {
            deadline: AuthorityExchangeDeadline::start(policy)?,
            inbound: AuthorityExchangeFrameBudget::new(ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES),
            outbound: AuthorityExchangeFrameBudget::new(ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES),
            admission: connection.begin_authority_transfer(),
        })
    }
    pub fn hard_deadline(&self) -> Instant {
        self.deadline.hard_deadline()
    }
    fn total(&self) -> Result<u64, FrameIoError> {
        self.inbound
            .used_bytes()
            .checked_add(self.outbound.used_bytes())
            .map(|bytes| bytes as u64)
            .ok_or_else(|| ProtocolResourceError::AuthorityExchangeArithmeticOverflow.into())
    }
    pub async fn read<T: WireBody>(&mut self, recv: &mut RecvStream) -> Result<T, FrameIoError> {
        if T::MESSAGE_TYPE != MessageType::AccountRecovery {
            return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
        }
        let header_deadline = self
            .deadline
            .cumulative_deadline(self.total()?, EXCHANGE_BYTES)?;
        let phase_deadline = self
            .deadline
            .cumulative_deadline(EXCHANGE_BYTES, EXCHANGE_BYTES)?;
        read_frame_with_authority_exchange_admission(
            recv,
            &[MessageType::AccountRecovery],
            header_deadline,
            phase_deadline,
            self.deadline,
            &mut self.inbound,
            &mut self.admission,
        )
        .await?
        .decode::<T>()
    }
    pub async fn write<T: WireBody>(
        &mut self,
        send: &mut SendStream,
        body: &T,
    ) -> Result<(), FrameIoError> {
        if T::MESSAGE_TYPE != MessageType::AccountRecovery {
            return Err(ProtocolResourceError::AuthorityExchangeByteLimit.into());
        }
        let bytes = encode_canonical_body(body).map_err(FrameIoError::Canonical)?;
        let wire = bytes
            .len()
            .checked_add(FRAME_HEADER_LEN)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        self.outbound.reserve_frame_bytes(wire)?;
        let phase = self
            .deadline
            .cumulative_deadline(self.total()?, EXCHANGE_BYTES)?;
        let until =
            self.deadline
                .frame_deadline(Instant::now(), wire as u64, EXCHANGE_BYTES, phase)?;
        write_frame_until(send, T::MESSAGE_TYPE, &bytes, until).await
    }
}
