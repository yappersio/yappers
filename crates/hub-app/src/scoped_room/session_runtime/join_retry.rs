use super::{
    ScopedInviteRedemptionError, ScopedJoinError, ScopedJoinLinkRedemptionError, ScopedSessionError,
};
use crate::scoped_room::sync::ScopedSyncError;
use hub_core::room_scoped_session::RoomScopedCloseCode;
use hub_net::ScopedLinkError;
use std::{future::Future, time::Duration};

// One foreground command, including queue admission, all redials, work
// challenges and reply delivery. The transfer contract adds only the
// largest single handshake's declared authority exchange.
const REDEMPTION_BUDGET: Duration = Duration::from_secs(60);

pub(super) async fn bounded<T, E>(
    transfer: &super::AuthorityAllowance,
    command: impl Future<Output = Result<T, E>>,
    timed_out: E,
) -> Result<T, E> {
    transfer
        .bound(REDEMPTION_BUDGET, command)
        .await
        .unwrap_or(Err(timed_out))
}

// Both invitation types cross the same dial, handshake and join boundaries.
enum Phase<'a> {
    DialFailed(&'a ScopedLinkError),
    HandshakeFailed(&'a ScopedSessionError),
    JoinRefused(&'a ScopedJoinError),
    Other,
}

impl ScopedJoinLinkRedemptionError {
    fn phase(&self) -> Phase<'_> {
        match self {
            Self::DialFailed(e) => Phase::DialFailed(e),
            Self::HandshakeFailed(e) => Phase::HandshakeFailed(e),
            Self::JoinRefused(e) => Phase::JoinRefused(e),
            _ => Phase::Other,
        }
    }

    pub fn is_transient(&self) -> bool {
        self.phase().is_transient()
    }

    /// An explicit authorization or protocol refusal, including a close
    /// delivered by the transport before the peer's frame was read.
    pub fn is_refusal(&self) -> bool {
        self.phase().is_refusal()
    }
}

impl ScopedInviteRedemptionError {
    fn phase(&self) -> Phase<'_> {
        match self {
            Self::DialFailed(e) => Phase::DialFailed(e),
            Self::HandshakeFailed(e) => Phase::HandshakeFailed(e),
            Self::JoinRefused(e) => Phase::JoinRefused(e),
            _ => Phase::Other,
        }
    }

    pub fn is_transient(&self) -> bool {
        self.phase().is_transient()
    }

    /// An explicit authorization or protocol refusal, including a close
    /// delivered by the transport before the peer's frame was read.
    pub fn is_refusal(&self) -> bool {
        self.phase().is_refusal()
    }
}

/// Only failures to reach the issuer justify another address or an offline
/// queue entry. A peer that explicitly closed the connection answered.
pub(super) fn unreachable(error: &ScopedLinkError) -> bool {
    matches!(
        error,
        ScopedLinkError::Connect(_)
            | ScopedLinkError::Unreachable
            | ScopedLinkError::Partitioned
            | ScopedLinkError::ListenerClosed
    )
}

impl Phase<'_> {
    fn is_transient(&self) -> bool {
        matches!(self, Self::DialFailed(error) if unreachable(error))
            || self.busy_delay().is_some()
            || self.connection_code() == Some(u64::from(RoomScopedCloseCode::BUSY.code()))
    }

    fn is_refusal(&self) -> bool {
        let code = match *self {
            Self::HandshakeFailed(
                ScopedSessionError::Unauthorized
                | ScopedSessionError::Protocol(_)
                | ScopedSessionError::VersionMismatch,
            )
            | Self::JoinRefused(ScopedJoinError::Unauthorized | ScopedJoinError::Protocol(_)) => {
                return true;
            }
            Self::HandshakeFailed(ScopedSessionError::ClosedByPeer { code, .. })
            | Self::JoinRefused(ScopedJoinError::ClosedByPeer { code, .. })
            | Self::JoinRefused(ScopedJoinError::Sync(ScopedSyncError::ClosedByPeer {
                code,
                ..
            })) => Some(u64::from(*code)),
            _ => self.connection_code(),
        };
        code.is_some_and(|code| code != 0 && code != u64::from(RoomScopedCloseCode::BUSY.code()))
    }

    /// The inbound-accept cap can close the connection before a framed retry hint exists.
    fn connection_code(&self) -> Option<u64> {
        use hub_net::GenericFrameIoError;
        match *self {
            Self::DialFailed(link)
            | Self::HandshakeFailed(ScopedSessionError::Link(link))
            | Self::JoinRefused(ScopedJoinError::Sync(ScopedSyncError::Link(link))) => match link {
                ScopedLinkError::Connection(error) => connection_code(error),
                ScopedLinkError::Closed { code } => Some(u64::from(*code)),
                _ => None,
            },
            Self::HandshakeFailed(ScopedSessionError::Frame(GenericFrameIoError::Io(error)))
            | Self::JoinRefused(ScopedJoinError::Frame(GenericFrameIoError::Io(error)))
            | Self::JoinRefused(ScopedJoinError::Sync(ScopedSyncError::Frame(
                GenericFrameIoError::Io(error),
            ))) => {
                let inner = error.get_ref()?;
                if let Some(iroh::endpoint::ReadError::ConnectionLost(error)) = inner.downcast_ref()
                {
                    return connection_code(error);
                }
                if let Some(iroh::endpoint::WriteError::ConnectionLost(error)) =
                    inner.downcast_ref()
                {
                    return connection_code(error);
                }
                inner.downcast_ref().and_then(connection_code)
            }
            Self::JoinRefused(ScopedJoinError::Sync(ScopedSyncError::LinkClosed(close))) => {
                Some(u64::from(close.code))
            }
            _ => None,
        }
    }

    fn busy_delay(&self) -> Option<Duration> {
        let (ms, handshake) = match *self {
            Self::HandshakeFailed(ScopedSessionError::AuthorityBusy { retry_after_ms }) => {
                (*retry_after_ms, true)
            }
            Self::HandshakeFailed(ScopedSessionError::ClosedByPeer {
                code,
                retry_after_ms: Some(ms),
            }) if *code == RoomScopedCloseCode::BUSY.code() => (*ms, true),
            Self::JoinRefused(ScopedJoinError::ClosedByPeer {
                code,
                retry_after_ms: Some(ms),
            })
            | Self::JoinRefused(ScopedJoinError::Sync(ScopedSyncError::ClosedByPeer {
                code,
                retry_after_ms: Some(ms),
            })) if *code == RoomScopedCloseCode::BUSY.code() => (*ms, false),
            _ => return None,
        };
        let allowed = if handshake {
            ms <= crate::scoped_room::authority_budget::AUTHORITY_BUSY_RETRY_AFTER_MS
        } else {
            ms < crate::scoped_room::join::JOIN_WORK_BUSY_RETRY_AFTER_MS
        };
        allowed.then(|| Duration::from_millis(u64::from(ms)))
    }
}

fn connection_code(error: &iroh::endpoint::ConnectionError) -> Option<u64> {
    match error {
        iroh::endpoint::ConnectionError::ApplicationClosed(close) => {
            Some(close.error_code.into_inner())
        }
        _ => None,
    }
}

pub(super) async fn retry<T, F: Future<Output = Result<T, ScopedJoinLinkRedemptionError>>>(
    attempt: impl FnMut() -> F,
) -> Result<T, ScopedJoinLinkRedemptionError> {
    retry_phase(attempt, ScopedJoinLinkRedemptionError::phase).await
}

pub(super) async fn retry_invite<T, F: Future<Output = Result<T, ScopedInviteRedemptionError>>>(
    attempt: impl FnMut() -> F,
) -> Result<T, ScopedInviteRedemptionError> {
    retry_phase(attempt, ScopedInviteRedemptionError::phase).await
}

async fn retry_phase<T, E, F: Future<Output = Result<T, E>>>(
    mut attempt: impl FnMut() -> F,
    phase: fn(&E) -> Phase<'_>,
) -> Result<T, E> {
    let mut delays = [500, 1_000, 2_000].into_iter();
    loop {
        match attempt().await {
            Err(error) if phase(&error).is_transient() => match delays.next() {
                Some(ms) => {
                    tokio::time::sleep(
                        Duration::from_millis(ms)
                            .max(phase(&error).busy_delay().unwrap_or_default()),
                    )
                    .await
                }
                None => return Err(error),
            },
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scoped_room::join::ScopedJoinError;
    use hub_net::GenericFrameIoError;
    use iroh::endpoint::{ApplicationClose, ConnectionError, ReadError};

    #[tokio::test(start_paused = true)]
    async fn busy_redials_and_a_stalled_attempt_share_the_callers_deadline() {
        let total = super::super::AuthorityAllowance::default();
        let start = tokio::time::Instant::now();
        let mut calls = 0;
        let result: Result<(), _> = bounded(
            &total,
            retry_invite(|| {
                calls += 1;
                let stalled = calls == 2;
                async move {
                    if stalled {
                        tokio::time::sleep(Duration::from_secs(90)).await;
                    }
                    Err(ScopedInviteRedemptionError::JoinRefused(
                        ScopedJoinError::ClosedByPeer {
                            code: RoomScopedCloseCode::BUSY.code(),
                            retry_after_ms: Some(1_000),
                        },
                    ))
                }
            }),
            ScopedInviteRedemptionError::TimedOut,
        )
        .await;
        assert!(matches!(result, Err(ScopedInviteRedemptionError::TimedOut)));
        assert_eq!(calls, 2);
        assert_eq!(start.elapsed(), REDEMPTION_BUDGET);
    }

    #[tokio::test(start_paused = true)]
    async fn repeating_the_same_authority_does_not_extend_the_total_each_time() {
        let total = super::super::AuthorityAllowance::default();
        let start = tokio::time::Instant::now();
        let result: Result<(), _> = bounded(
            &total,
            async {
                for _ in 0..4 {
                    let attempt = total.join_attempt();
                    attempt.grant(128 * 1024);
                    attempt.grant(128 * 1024);
                    attempt.grant_join_exchange();
                }
                std::future::pending().await
            },
            ScopedJoinLinkRedemptionError::TimedOut,
        )
        .await;
        assert!(matches!(
            result,
            Err(ScopedJoinLinkRedemptionError::TimedOut)
        ));
        assert_eq!(start.elapsed(), REDEMPTION_BUDGET + Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn authenticated_join_can_finish_after_a_slow_dial() {
        let limit = super::super::SCOPED_SESSION_ESTABLISH_DEADLINE;
        let allowance = super::super::AuthorityAllowance::default();
        let result = allowance
            .bound(limit, async {
                tokio::time::sleep(limit - Duration::from_secs(1)).await;
                allowance.grant_join_exchange();
                tokio::time::sleep(Duration::from_secs(2)).await;
            })
            .await;
        assert!(result.is_some());
        assert_eq!(
            allowance.granted(),
            crate::scoped_room::join::SCOPED_JOIN_FRAME_READ_TIMEOUT
        );
    }

    #[tokio::test(start_paused = true)]
    async fn ticket_redemption_retries_busy_after_a_lost_ack_but_never_denial() {
        let busy = || {
            ScopedInviteRedemptionError::JoinRefused(ScopedJoinError::ClosedByPeer {
                code: RoomScopedCloseCode::BUSY.code(),
                retry_after_ms: Some(1_000),
            })
        };
        assert!(busy().is_transient());
        let mut attempts = [Err(busy()), Ok(())].into_iter();
        let start = tokio::time::Instant::now();
        retry_invite(|| std::future::ready(attempts.next().unwrap()))
            .await
            .unwrap();
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        let denied = ScopedInviteRedemptionError::JoinRefused(ScopedJoinError::Unauthorized);
        assert!(!denied.is_transient());
        assert!(!ScopedInviteRedemptionError::IssuerMismatch.is_transient());
    }

    #[tokio::test(start_paused = true)]
    async fn permanent_ticket_refusals_preserve_the_original_error_without_backoff() {
        for code in [
            RoomScopedCloseCode::UNAUTHORIZED,
            RoomScopedCloseCode::PROTOCOL,
            RoomScopedCloseCode::VERSION,
            RoomScopedCloseCode::LIMIT,
        ] {
            let start = tokio::time::Instant::now();
            let mut calls = 0;
            let result: Result<(), _> = retry_invite(|| {
                calls += 1;
                std::future::ready(Err(ScopedInviteRedemptionError::JoinRefused(
                    ScopedJoinError::ClosedByPeer {
                        code: code.code(),
                        retry_after_ms: None,
                    },
                )))
            })
            .await;
            assert!(
                matches!(result, Err(ScopedInviteRedemptionError::JoinRefused(
                ScopedJoinError::ClosedByPeer { code: got, retry_after_ms: None }
            )) if got == code.code())
            );
            assert_eq!(calls, 1);
            assert_eq!(start.elapsed(), Duration::ZERO);
        }
    }

    #[test]
    fn only_unreachable_dials_can_queue_or_try_the_bare_endpoint() {
        for code in [
            RoomScopedCloseCode::UNAUTHORIZED,
            RoomScopedCloseCode::PROTOCOL,
            RoomScopedCloseCode::BUSY,
        ] {
            let dial = ScopedLinkError::Closed {
                code: u32::from(code.code()),
            };
            assert!(!unreachable(&dial));
            assert!(!super::super::join_link_unreachable(&dial.into()));
        }
        assert!(super::super::join_link_unreachable(
            &ScopedLinkError::Unreachable.into()
        ));
    }

    fn closed(reason: &[u8], code: u32) -> ScopedJoinLinkRedemptionError {
        ScopedJoinError::Frame(GenericFrameIoError::Io(std::io::Error::other(
            ReadError::ConnectionLost(ConnectionError::ApplicationClosed(ApplicationClose {
                error_code: code.into(),
                reason: reason.to_vec().into(),
            })),
        )))
        .into()
    }

    #[tokio::test(start_paused = true)]
    async fn startup_close_retries_with_capped_backoff_and_returns_last_error() {
        let start = tokio::time::Instant::now();
        let mut calls = 0;
        let result: Result<(), _> = retry(|| {
            calls += 1;
            std::future::ready(Err(ScopedSessionError::ClosedByPeer {
                code: RoomScopedCloseCode::BUSY.code(),
                retry_after_ms: Some(500),
            }
            .into()))
        })
        .await;
        assert!(result.unwrap_err().is_transient());
        assert_eq!(calls, 4);
        assert_eq!(start.elapsed(), Duration::from_millis(3_500));
    }

    #[tokio::test(start_paused = true)]
    async fn verification_rate_busy_is_definitive_only_during_join() {
        for ms in [5_000, 5_001] {
            for phase in 1..3 {
                let code = RoomScopedCloseCode::BUSY.code();
                let mut error = Some(match phase {
                    0 => ScopedSessionError::ClosedByPeer {
                        code,
                        retry_after_ms: Some(ms),
                    }
                    .into(),
                    1 => ScopedJoinError::ClosedByPeer {
                        code,
                        retry_after_ms: Some(ms),
                    }
                    .into(),
                    _ => ScopedJoinError::Sync(ScopedSyncError::ClosedByPeer {
                        code,
                        retry_after_ms: Some(ms),
                    })
                    .into(),
                });
                let start = tokio::time::Instant::now();
                let result: Result<(), _> = retry(|| {
                    std::future::ready(Err(error.take().expect("rate BUSY must not redial")))
                })
                .await;
                assert!(!result.unwrap_err().is_transient());
                assert_eq!(start.elapsed(), Duration::ZERO);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn handshake_authority_busy_5000_retries_with_the_advertised_wait_and_a_cap() {
        for wire in [false, true] {
            let start = tokio::time::Instant::now();
            let mut calls = 0;
            let result: Result<(), _> = retry(|| {
                calls += 1;
                let error = if wire {
                    ScopedSessionError::ClosedByPeer {
                        code: RoomScopedCloseCode::BUSY.code(),
                        retry_after_ms: Some(5_000),
                    }
                } else {
                    ScopedSessionError::AuthorityBusy {
                        retry_after_ms: 5_000,
                    }
                };
                std::future::ready(Err(error.into()))
            })
            .await;
            assert!(result.unwrap_err().is_transient());
            assert_eq!(calls, 4);
            assert_eq!(start.elapsed(), Duration::from_secs(15));
        }
        assert!(
            !ScopedJoinLinkRedemptionError::HandshakeFailed(ScopedSessionError::AuthorityBusy {
                retry_after_ms: 5_001
            })
            .is_transient()
        );
    }

    fn capped_connection(code: u32, phase: usize) -> ScopedJoinLinkRedemptionError {
        let connection = ConnectionError::ApplicationClosed(ApplicationClose {
            error_code: code.into(),
            reason: b"inbound accepts busy".to_vec().into(),
        });
        match phase {
            0 => ScopedSessionError::Link(ScopedLinkError::Connection(connection)).into(),
            1 => ScopedLinkError::Connection(connection).into(),
            2 => ScopedJoinError::Sync(ScopedSyncError::Link(ScopedLinkError::Connection(
                connection,
            )))
            .into(),
            3 => ScopedSessionError::Frame(GenericFrameIoError::Io(std::io::Error::other(
                ReadError::ConnectionLost(connection),
            )))
            .into(),
            4 => ScopedJoinError::Frame(GenericFrameIoError::Io(std::io::Error::other(
                ReadError::ConnectionLost(connection),
            )))
            .into(),
            5 => ScopedSessionError::Link(ScopedLinkError::Closed { code }).into(),
            6 => ScopedJoinError::Sync(ScopedSyncError::LinkClosed(hub_net::ScopedLinkClosed {
                code,
                reason: b"inbound accepts busy".to_vec(),
            }))
            .into(),
            _ => ScopedJoinError::Frame(GenericFrameIoError::Io(std::io::Error::other(
                iroh::endpoint::WriteError::ConnectionLost(connection),
            )))
            .into(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn inbound_accept_busy_connection_retries_with_normal_backoff_and_a_cap() {
        let busy = u32::from(RoomScopedCloseCode::BUSY.code());
        for phase in 0..8 {
            let start = tokio::time::Instant::now();
            let mut calls = 0;
            let result: Result<(), _> = retry(|| {
                calls += 1;
                std::future::ready(Err(capped_connection(busy, phase)))
            })
            .await;
            assert!(result.unwrap_err().is_transient());
            assert_eq!(calls, 4);
            assert_eq!(start.elapsed(), Duration::from_millis(3_500));
        }
        for code in [
            RoomScopedCloseCode::PROTOCOL,
            RoomScopedCloseCode::UNAUTHORIZED,
            RoomScopedCloseCode::DONE,
        ] {
            for phase in 0..8 {
                let mut error = Some(capped_connection(u32::from(code.code()), phase));
                let start = tokio::time::Instant::now();
                let result: Result<(), _> = retry(|| {
                    std::future::ready(Err(error
                        .take()
                        .expect("definitive connection close must not retry")))
                })
                .await;
                assert!(!result.unwrap_err().is_transient());
                assert_eq!(start.elapsed(), Duration::ZERO);
            }
        }
    }

    #[test]
    fn generic_unestablished_close_is_not_transient_in_any_phase() {
        for handshake in [true, false] {
            let ScopedJoinLinkRedemptionError::JoinRefused(ScopedJoinError::Frame(frame)) =
                closed(b"session not established", 4)
            else {
                unreachable!()
            };
            let error = if handshake {
                ScopedJoinLinkRedemptionError::HandshakeFailed(ScopedSessionError::Frame(frame))
            } else {
                ScopedJoinError::Sync(ScopedSyncError::Frame(frame)).into()
            };
            assert!(!error.is_transient());
        }
        let close = hub_net::ScopedLinkClosed {
            code: 4,
            reason: b"session not established".to_vec(),
        };
        assert!(
            !ScopedJoinLinkRedemptionError::from(ScopedJoinError::Sync(
                ScopedSyncError::LinkClosed(close)
            ))
            .is_transient()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn connect_failure_recovers_but_definitive_refusals_do_not_retry() {
        let mut calls = 0;
        retry(|| {
            calls += 1;
            std::future::ready(if calls == 1 {
                Err(ScopedLinkError::Unreachable.into())
            } else {
                Ok(())
            })
        })
        .await
        .unwrap();
        assert_eq!(calls, 2);
        for error in [
            closed(b"wrong code", 4),
            closed(b"session not established", 3),
            ScopedJoinError::LinkRefused(
                hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::POLICY_CLOSED,
            )
            .into(),
            ScopedJoinError::Unauthorized.into(),
        ] {
            assert!(!error.is_transient());
            let start = tokio::time::Instant::now();
            let mut error = Some(error);
            let result: Result<(), _> =
                retry(|| std::future::ready(Err(error.take().expect("one attempt")))).await;
            assert!(result.is_err());
            assert_eq!(start.elapsed(), Duration::ZERO);
        }
    }
}
