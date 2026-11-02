//! R5 adapter uses the existing HTTPS gateway; sealed custody never waits for provider I/O.

use super::Service;
use crate::push::gateway::{BatchError, GatewayClient, WakeSink};
use hub_core::push::PushWakeResult;
use hub_mailbox_store::StoreError;
use std::{fmt, sync::Arc, time::Duration};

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
        let _turn = self.turn.try_lock().map_err(|_| PushAdapterError::Busy)?;
        if !service.shared.config.push_enabled
            || self.endpoint != service.shared.store.config().endpoint_key.into_bytes()
        {
            return Err(PushAdapterError::Configuration(
                "gateway signer does not match this service".into(),
            ));
        }
        flush_with(&self.client, service).await
    }
}

pub(super) async fn flush_with(
    sink: &impl WakeSink,
    service: &Service,
) -> Result<usize, PushAdapterError> {
    let store = Arc::clone(&service.shared.store);
    let sample = (service.shared.config.clock)().ok_or(PushAdapterError::Clock)?;
    let claims = tokio::task::spawn_blocking(move || {
        store.take_wakes(sample).map(|value| value.into_outcome())
    })
    .await
    .map_err(|_| PushAdapterError::Worker)??;
    if claims.is_empty() {
        return Ok(0);
    }
    let wakes = claims
        .iter()
        .map(|claim| claim.wake().clone())
        .collect::<Vec<_>>();
    let (results, retry) = match sink.send(wakes).await {
        Ok(results) if results.len() == claims.len() => (results, 0),
        Ok(_) | Err(BatchError::Refused) => (vec![PushWakeResult::RETRY; claims.len()], 60_000),
        Err(BatchError::Retry) => (vec![PushWakeResult::RETRY; claims.len()], 1_000),
        Err(BatchError::RateLimited(wait)) => (
            vec![PushWakeResult::RETRY; claims.len()],
            u32::try_from(wait.min(Duration::from_secs(60)).as_millis()).unwrap_or(60_000),
        ),
    };
    let store = Arc::clone(&service.shared.store);
    let sample = (service.shared.config.clock)().ok_or(PushAdapterError::Clock)?;
    let count = claims.len();
    tokio::task::spawn_blocking(move || {
        let outcomes = claims.iter().zip(results).collect::<Vec<_>>();
        store
            .complete_wakes(sample, &outcomes, retry)?
            .into_outcome();
        Ok::<_, StoreError>(())
    })
    .await
    .map_err(|_| PushAdapterError::Worker)??;
    Ok(count)
}
