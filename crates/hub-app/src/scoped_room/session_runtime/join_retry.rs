use std::{error::Error, future::Future, time::Duration};

use hub_net::{GenericFrameIoError, ScopedLinkError};
use iroh::endpoint::ConnectionError;

use super::{ScopedJoinError, ScopedJoinLinkRedemptionError, ScopedSessionError};

impl ScopedJoinLinkRedemptionError {
    /// Only connection setup and the issuer's pre-session startup race are transient.
    pub fn is_transient(&self) -> bool {
        if matches!(
            self,
            Self::DialFailed(
                ScopedLinkError::Connect(_)
                    | ScopedLinkError::Unreachable
                    | ScopedLinkError::Partitioned
                    | ScopedLinkError::ListenerClosed
            )
        ) {
            return true;
        }
        // Transparent protocol errors and GenericFrameIoError::Io do not
        // necessarily expose their wrapped value through Error::source.
        let transport: &(dyn Error + 'static) = match self {
            Self::JoinRefused(ScopedJoinError::Frame(GenericFrameIoError::Io(io)))
            | Self::HandshakeFailed(ScopedSessionError::Frame(GenericFrameIoError::Io(io))) => io,
            Self::DialFailed(link) | Self::HandshakeFailed(ScopedSessionError::Link(link)) => link,
            _ => return false,
        };
        let mut cause: Option<&(dyn Error + 'static)> = Some(transport);
        while let Some(error) = cause {
            if let Some(ConnectionError::ApplicationClosed(close)) =
                error.downcast_ref::<ConnectionError>()
            {
                return close.error_code == 4u32.into()
                    && close.reason.as_ref() == b"session not established";
            }
            // io::Error::source skips the boxed error itself.
            cause = error
                .downcast_ref::<std::io::Error>()
                .and_then(|io| io.get_ref().map(|inner| inner as &(dyn Error + 'static)))
                .or_else(|| error.source());
        }
        false
    }
}

pub(super) async fn retry<T, F: Future<Output = Result<T, ScopedJoinLinkRedemptionError>>>(
    mut attempt: impl FnMut() -> F,
) -> Result<T, ScopedJoinLinkRedemptionError> {
    let mut delays = [500, 1_000, 2_000].into_iter();
    loop {
        match attempt().await {
            Err(error) if error.is_transient() => match delays.next() {
                Some(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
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
    use iroh::endpoint::{ApplicationClose, ReadError};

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
            std::future::ready(Err(closed(b"session not established", 4)))
        })
        .await;
        assert!(result.unwrap_err().is_transient());
        assert_eq!(calls, 4);
        assert_eq!(start.elapsed(), Duration::from_millis(3_500));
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
