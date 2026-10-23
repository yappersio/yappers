use super::{ScopedJoinError, ScopedJoinLinkRedemptionError, ScopedSessionError};
use crate::scoped_room::sync::ScopedSyncError;
use hub_core::room_scoped_session::RoomScopedCloseCode;
use hub_net::ScopedLinkError;
use std::{future::Future, time::Duration};

impl ScopedJoinLinkRedemptionError {
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::DialFailed(
                ScopedLinkError::Connect(_)
                    | ScopedLinkError::Unreachable
                    | ScopedLinkError::Partitioned
                    | ScopedLinkError::ListenerClosed
            )
        ) || self.busy_delay().is_some()
    }

    fn busy_delay(&self) -> Option<Duration> {
        let (ms, handshake) = match self {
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

pub(super) async fn retry<T, F: Future<Output = Result<T, ScopedJoinLinkRedemptionError>>>(
    mut attempt: impl FnMut() -> F,
) -> Result<T, ScopedJoinLinkRedemptionError> {
    let mut delays = [500, 1_000, 2_000].into_iter();
    loop {
        match attempt().await {
            Err(error) if error.is_transient() => match delays.next() {
                Some(ms) => {
                    tokio::time::sleep(
                        Duration::from_millis(ms).max(error.busy_delay().unwrap_or_default()),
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
