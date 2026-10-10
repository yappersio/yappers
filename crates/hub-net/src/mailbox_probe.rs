//! Checks that a mailbox route answers (test round 1, T39): what the desktop
//! runs before a custom mailbox becomes the one the account's HubCard names.
//!
//! [`probe_mailbox`] binds a throwaway endpoint with a fresh key that
//! publishes nothing, on the transport and relays the account network uses,
//! and asks the mailbox the one question every Hub mailbox answers without
//! effect: a resolve of a random friend secret, which finds nothing. A
//! well-formed answer, whatever it says, shows the route reaches a Hub
//! mailbox; the answer itself is not read. The endpoint is closed on every
//! path, a timeout and a dropped call included.

use std::{net::Ipv4Addr, time::Duration};

use hub_core::{
    ids::MailboxRequestId, mailbox::MailboxResolveRequest, wire::FriendSubmissionSecret,
};
use iroh::{
    Endpoint, SecretKey,
    endpoint::{BindError, PortmapperConfig, presets},
};
use tokio::time::Instant;

use crate::{
    EndpointMode, IrohEndpointAddr, MailboxClient, MailboxClientError,
    relays::{ProbeEndpoint, RelayChoice, RelayTls},
};

/// Checks that `destination` answers as a Hub mailbox within `timeout`, over
/// `mode`'s transport and on `relays`: the transport and relays the account
/// network runs on (the local-only transport uses no relays whatever the
/// choice). Answers the time the whole probe took, the throwaway endpoint's
/// bind included, so never a bare round trip.
pub async fn probe_mailbox(
    destination: IrohEndpointAddr,
    mode: EndpointMode,
    relays: &RelayChoice,
    timeout: Duration,
) -> Result<Duration, MailboxProbeError> {
    let started = Instant::now();
    let deadline = started + timeout;
    let endpoint = match tokio::time::timeout_at(deadline, bind_probe_endpoint(mode, relays)).await
    {
        Ok(bound) => ProbeEndpoint::new(bound.map_err(MailboxProbeError::Bind)?),
        Err(_) => return Err(MailboxProbeError::Unreachable),
    };
    // Both values are random, and neither leaves the probe: the key is only
    // the source of 32 fresh bytes.
    let entropy = SecretKey::generate().to_bytes();
    let mut friend_secret = [0_u8; 16];
    let mut request_id = [0_u8; 16];
    friend_secret.copy_from_slice(&entropy[..16]);
    request_id.copy_from_slice(&entropy[16..]);
    let request =
        MailboxResolveRequest::any_current(FriendSubmissionSecret::from_bytes(friend_secret));
    let answer = tokio::time::timeout_at(
        deadline,
        MailboxClient::new().resolve(
            endpoint.get(),
            destination,
            MailboxRequestId::from_bytes(request_id),
            &request,
        ),
    )
    .await;
    match answer {
        Ok(Ok(_)) => Ok(started.elapsed()),
        Ok(Err(error)) => Err(classify(error)),
        Err(_) => Err(MailboxProbeError::Unreachable),
    }
}

/// The throwaway endpoint of a probe: no address lookup, so it publishes
/// nothing; the relays of the account network, and its IP transports, so the
/// probe reaches the mailbox the way the account network would.
async fn bind_probe_endpoint(
    mode: EndpointMode,
    relays: &RelayChoice,
) -> Result<Endpoint, BindError> {
    let builder = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::generate())
        .portmapper_config(PortmapperConfig::Disabled);
    let builder = match mode {
        EndpointMode::Public => builder,
        EndpointMode::RelayOnly => builder.clear_ip_transports(),
        EndpointMode::LocalOnly => builder
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))
            .expect("the static loopback bind address is valid"),
    };
    let builder = match (mode, relays.relay_mode()) {
        (EndpointMode::Public | EndpointMode::RelayOnly, Some(relay_mode)) => {
            builder.relay_mode(relay_mode)
        }
        _ => builder,
    };
    RelayTls::PLATFORM.apply(builder).bind().await
}

/// A failed resolve as the probe reports it: no connection, or none in time,
/// is a route that does not answer; a connection that answers otherwise than
/// a mailbox does is no mailbox, as is an endpoint that refuses the mailbox
/// protocol in the handshake (D7: no mailbox, or one too old to serve it).
fn classify(error: MailboxClientError) -> MailboxProbeError {
    match error {
        MailboxClientError::Connect(crate::HubConnectError::PeerLacksProtocol(_)) => {
            MailboxProbeError::NotAMailbox(error)
        }
        MailboxClientError::Connect(_) | MailboxClientError::Timeout => {
            MailboxProbeError::Unreachable
        }
        other => MailboxProbeError::NotAMailbox(other),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MailboxProbeError {
    /// Nothing connected, or nothing answered, in time.
    #[error("the mailbox did not answer in time")]
    Unreachable,
    /// The endpoint answered, but not as a Hub mailbox does.
    #[error("the endpoint answered, but not as a Hub mailbox does: {0}")]
    NotAMailbox(#[source] MailboxClientError),
    #[error("the probe endpoint could not bind: {0}")]
    Bind(#[source] BindError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HubConnectError;

    #[test]
    fn only_a_missing_answer_is_unreachable() {
        assert!(matches!(
            classify(MailboxClientError::Timeout),
            MailboxProbeError::Unreachable
        ));
        assert!(matches!(
            classify(MailboxClientError::Connect(HubConnectError::Timeout)),
            MailboxProbeError::Unreachable
        ));
        assert!(matches!(
            classify(MailboxClientError::InvalidResponse),
            MailboxProbeError::NotAMailbox(MailboxClientError::InvalidResponse)
        ));
        // D7: an endpoint that refuses the mailbox protocol answered.
        let refusal = crate::PeerLacksProtocol::new(
            iroh::SecretKey::from_bytes(&[0xd7; 32]).public(),
            crate::HubProtocol::Mailbox.alpn(),
            None,
        );
        assert!(matches!(
            classify(MailboxClientError::Connect(
                HubConnectError::PeerLacksProtocol(refusal)
            )),
            MailboxProbeError::NotAMailbox(MailboxClientError::Connect(
                HubConnectError::PeerLacksProtocol(_)
            ))
        ));
    }
}
