//! Effect-free Describe probes through the current client and nonpublishing endpoint factory.
use super::{DescriptionError, StorePin, VerifiedStoreRoute, verify_probe_description};
use crate::{
    EndpointConfig, EndpointMode, HubConnectError, IrohEndpointAddr, ScopedLinkError,
    protocols::mailbox::{ClientError, MailboxClient, MailboxSession},
    relays::{ProbeEndpoint, RelayChoice},
};
use hub_core::mailbox::{ids::StoreId, requests::Describe};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

/// One destination-specific probe using an already configured service authority.
pub struct ProbeRequest {
    /// Candidate endpoint and untrusted hints; the common dial path filters all hints.
    pub destination: IrohEndpointAddr,
    /// Existing service authority, never derived from this response.
    pub pin: StorePin,
    /// Explicit catalog relays trusted only for this destination and probe lifetime.
    pub trusted_relays: hub_core::bounded::BoundedVec<iroh::RelayUrl, 4>,
    /// Nonzero request identity scoped to the probe connection.
    pub request_id: [u8; 16],
    /// Corrected Unix milliseconds before starting this probe.
    pub corrected_now_ms: u64,
    /// Complete bind/connect/Describe allowance, measured once from probe start.
    pub timeout: Duration,
}

/// A successfully probed current route plus its whole-operation latency.
pub struct ProbeOutcome {
    route: VerifiedStoreRoute,
    elapsed: Duration,
}
impl ProbeOutcome {
    /// Fresh route verified against the configured service and authenticated endpoint.
    pub const fn route(&self) -> &VerifiedStoreRoute {
        &self.route
    }
    /// Bind, connect, Describe and validation time, not a claimed bare network RTT.
    pub const fn elapsed(&self) -> Duration {
        self.elapsed
    }
    /// Takes the validated route for a caller-owned cache.
    pub fn into_route(self) -> VerifiedStoreRoute {
        self.route
    }
}

/// A failure scoped to this probed destination; it never disables other stores.
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    /// The complete probe allowance elapsed.
    #[error("mailbox probe deadline elapsed")]
    Timeout,
    /// The ephemeral endpoint could not bind through the shared factory.
    #[error("mailbox probe endpoint could not bind")]
    Bind(#[from] iroh::endpoint::BindError),
    /// This destination explicitly refused the current mailbox ALPN.
    #[error("mailbox store {store:?} does not support the current protocol")]
    UnsupportedProtocol {
        /// Stable configured destination; other stores remain independently usable.
        store: StoreId,
        /// Endpoint-scoped protocol refusal, including its bounded retry delay.
        #[source]
        refusal: crate::PeerLacksProtocol,
    },
    /// The current mailbox client could not complete its bounded exchange.
    #[error(transparent)]
    Exchange(ClientError),
    /// A returned descriptor was not authorized, fresh or endpoint-consistent.
    #[error(transparent)]
    Description(#[from] DescriptionError),
}

fn exchange_error(pin: StorePin, error: ClientError) -> ProbeError {
    match error {
        ClientError::Connect(HubConnectError::PeerLacksProtocol(refusal))
        | ClientError::Transport(ScopedLinkError::PeerLacksProtocol(refusal)) => {
            ProbeError::UnsupportedProtocol {
                store: pin.store_id(),
                refusal,
            }
        }
        other => ProbeError::Exchange(other),
    }
}
fn advanced(now: u64, elapsed: Duration) -> u64 {
    now.saturating_add(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

/// Probes using the same no-signup Describe exchange on a production or memory session.
/// The authenticated transport endpoint, not a returned claim, supplies remote identity.
pub async fn probe_session(
    session: &MailboxSession,
    pin: StorePin,
    request_id: [u8; 16],
    corrected_now_ms: u64,
) -> Result<VerifiedStoreRoute, ProbeError> {
    let started = Instant::now();
    let reply = session
        .describe(
            request_id,
            &Describe {
                signup: None,
                ext: Default::default(),
            },
        )
        .await
        .map_err(|error| exchange_error(pin, error))?;
    Ok(verify_probe_description(
        pin,
        *session.binding().remote_endpoint(),
        &reply,
        advanced(corrected_now_ms, started.elapsed()),
    )?)
}

/// Binds an unpublished endpoint and probes only the current mailbox protocol.
/// The shared factory preserves relay-only policy even without a relay map; neither
/// descriptor hints nor a failed probe expand trust or cause a fallback ALPN attempt.
pub async fn probe_mailbox(
    request: ProbeRequest,
    mode: EndpointMode,
    relays: &RelayChoice,
) -> Result<ProbeOutcome, ProbeError> {
    if request.request_id == [0; 16] {
        return Err(ProbeError::Exchange(ClientError::RequestIdentity));
    }
    if request.timeout.is_zero() {
        return Err(ProbeError::Timeout);
    }
    let started = Instant::now();
    let deadline = started
        .checked_add(request.timeout)
        .ok_or(ProbeError::Timeout)?;
    timeout_at(deadline, async {
        let endpoint = ProbeEndpoint::new(
            EndpointConfig::new(iroh::SecretKey::generate(), mode)
                .relays(relays.clone())
                .bind_unpublished()
                .await?,
        );
        let _trust = crate::trust_relays_for_attempt(
            endpoint.get().id(),
            request.destination.id,
            request.trusted_relays.as_slice().iter().cloned(),
        );
        let session = MailboxClient::new()
            .connect(endpoint.get(), request.destination)
            .await
            .map_err(|error| exchange_error(request.pin, error))?;
        let route = probe_session(
            &session,
            request.pin,
            request.request_id,
            advanced(request.corrected_now_ms, started.elapsed()),
        )
        .await?;
        Ok(ProbeOutcome {
            route,
            elapsed: started.elapsed(),
        })
    })
    .await
    .map_err(|_| ProbeError::Timeout)?
}

#[cfg(test)]
mod tests;
