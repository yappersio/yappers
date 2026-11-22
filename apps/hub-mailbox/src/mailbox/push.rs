//! R5 adapter uses the existing HTTPS gateway; sealed custody never waits for provider I/O.

use super::Service;
use crate::push::gateway::{BatchError, GatewayClient, WakeSink};
use hub_core::push::PushWakeResult;
use hub_mailbox_store::StoreError;
use std::{fmt, time::Duration};

/// Existing HTTPS gateway connection with one bounded dispatch turn at a time.
pub struct PushGateway {
    client: GatewayClient,
    endpoint: [u8; 32],
    turn: tokio::sync::Mutex<()>,
}
impl fmt::Debug for PushGateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxPushGateway").finish_non_exhaustive()
    }
}

/// Optional push failures never change a stored copy's committed result.
#[derive(Debug, thiserror::Error)]
pub enum PushAdapterError {
    /// Gateway configuration or endpoint identity does not match this service.
    #[error("push gateway configuration is invalid: {0}")]
    Configuration(String),
    /// Another bounded gateway dispatch turn is already running.
    #[error("push gateway worker is busy")]
    Busy,
    /// The service has no healthy clock sample for scheduling.
    #[error("push clock sample is unavailable")]
    Clock,
    /// Blocking storage worker stopped before returning its result.
    #[error("push storage worker stopped")]
    Worker,
    /// Durable wake claim or completion failed; the current image is retained.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// One bounded dispatch result, including a gateway-wide admission delay.
pub(crate) struct PushDispatchTurn {
    pub(crate) attempted: usize,
    pub(crate) retry_after: Option<Duration>,
}

impl PushGateway {
    /// Adapts the existing endpoint-signed POST /v1/wake protocol without starting network work.
    pub fn new(url: &str, key: iroh::SecretKey) -> Result<Self, PushAdapterError> {
        let endpoint = *key.public().as_bytes();
        let client = GatewayClient::new(url, key).map_err(PushAdapterError::Configuration)?;
        Ok(Self {
            client,
            endpoint,
            turn: tokio::sync::Mutex::new(()),
        })
    }
    /// Claims, sends and records one bounded provider batch; all provider I/O occurs after commit.
    pub async fn flush(&self, service: &Service) -> Result<usize, PushAdapterError> {
        Ok(self.flush_turn(service).await?.attempted)
    }
    pub(crate) async fn flush_turn(
        &self,
        service: &Service,
    ) -> Result<PushDispatchTurn, PushAdapterError> {
        let _turn = self.turn.try_lock().map_err(|_| PushAdapterError::Busy)?;
        if !service.shared.config.push_enabled
            || self.endpoint != service.shared.config.endpoint_key.public_key().into_bytes()
        {
            return Err(PushAdapterError::Configuration(
                "gateway signer does not match this service".into(),
            ));
        }
        self.introduce_if_due(service).await;
        flush_turn_with(&self.client, service).await
    }

    /// Introduces this store to the gateway with its signed service
    /// description when it never has, when the gateway forgot it, or shortly
    /// before the description expires. A failure only delays the next try:
    /// a gateway that pins this mailbox serves it regardless.
    async fn introduce_if_due(&self, service: &Service) {
        if !self.client.introduction_due() {
            return;
        }
        let Ok(reply) = service.public_description() else {
            return;
        };
        let (Ok(descriptor), Ok(bytes)) = (
            reply.descriptor.decode(),
            hub_core::codec::encode_canonical_body(&reply),
        ) else {
            return;
        };
        if !self.client.introduce(&bytes, descriptor.expires_at).await {
            tracing::debug!(
                target: crate::PUSH_DISPATCH_TARGET,
                "mailbox push: gateway introduction failed; retrying in a minute"
            );
        }
    }
}

#[cfg(test)]
pub(super) async fn flush_with(
    sink: &impl WakeSink,
    service: &Service,
) -> Result<usize, PushAdapterError> {
    Ok(flush_turn_with(sink, service).await?.attempted)
}

pub(super) async fn flush_turn_with(
    sink: &impl WakeSink,
    service: &Service,
) -> Result<PushDispatchTurn, PushAdapterError> {
    let store = service.shared.store()?;
    let sample = (service.shared.config.clock)().ok_or(PushAdapterError::Clock)?;
    let claims = tokio::task::spawn_blocking(move || {
        store.take_wakes(sample).map(|value| value.into_outcome())
    })
    .await
    .map_err(|_| PushAdapterError::Worker)??;
    if claims.is_empty() {
        return Ok(PushDispatchTurn {
            attempted: 0,
            retry_after: None,
        });
    }
    let wakes = claims
        .iter()
        .map(|claim| claim.wake().clone())
        .collect::<Vec<_>>();
    let (results, retry) = match sink.send(wakes).await {
        Ok(results) if results.len() == claims.len() => (results, None),
        Ok(_) | Err(BatchError::Refused) => {
            (vec![PushWakeResult::RETRY; claims.len()], Some(60_000))
        }
        // An unknown store is introduced again before the next batch.
        Err(BatchError::Retry | BatchError::Unintroduced) => {
            (vec![PushWakeResult::RETRY; claims.len()], Some(1_000))
        }
        Err(BatchError::RateLimited(wait)) => (
            vec![PushWakeResult::RETRY; claims.len()],
            Some(u32::try_from(wait.min(Duration::from_secs(60)).as_millis()).unwrap_or(60_000)),
        ),
    };
    log_dispatch(&results, retry);
    let store = service.shared.store()?;
    let sample = (service.shared.config.clock)().ok_or(PushAdapterError::Clock)?;
    let count = claims.len();
    let retry_ms = retry.unwrap_or(0);
    tokio::task::spawn_blocking(move || {
        let outcomes = claims.iter().zip(results).collect::<Vec<_>>();
        store
            .complete_wakes(sample, &outcomes, retry_ms)?
            .into_outcome();
        Ok::<_, StoreError>(())
    })
    .await
    .map_err(|_| PushAdapterError::Worker)??;
    Ok(PushDispatchTurn {
        attempted: count,
        // A whole-batch refusal applies to the gateway, not just these claims.
        // Keep later batches behind that admission delay as well.
        retry_after: retry.map(|wait| Duration::from_millis(u64::from(wait).max(1_000))),
    })
}

/// One line per dispatched batch: counts only, never a slot, token or account (m12). A whole-batch
/// refusal or gateway failure is a warning, since every wake in it waits for a retry.
fn log_dispatch(results: &[PushWakeResult], retry: Option<u32>) {
    let count = |kind: PushWakeResult| results.iter().filter(|result| **result == kind).count();
    let (sent, gone, rate_limited, retried, rejected) = (
        count(PushWakeResult::SENT),
        count(PushWakeResult::GONE),
        count(PushWakeResult::RATE_LIMITED),
        count(PushWakeResult::RETRY),
        count(PushWakeResult::REJECTED),
    );
    if let Some(retry_ms) = retry {
        tracing::warn!(
            target: crate::PUSH_DISPATCH_TARGET,
            wakes = results.len(),
            retry_ms,
            "mailbox push: gateway did not take the batch; wakes wait for a retry"
        );
    } else {
        tracing::info!(
            target: crate::PUSH_DISPATCH_TARGET,
            wakes = results.len(),
            sent,
            gone,
            rate_limited,
            retried,
            rejected,
            "mailbox push: wakes dispatched"
        );
    }
}
