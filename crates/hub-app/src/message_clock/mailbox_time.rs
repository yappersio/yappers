//! Content-free time samples use configured service pins and current Describe framing.
//! Clock bootstrap checks the signed lifetime against the server hint, before
//! the existing independent relay-Date agreement decides whether any offset is used.
#![deny(warnings)]
use hub_core::mailbox_next::{replies::DescribeReply, requests::Describe};
use hub_net::{
    AttemptRelayTrust, IrohEndpoint, IrohEndpointAddr, IrohEndpointId,
    mailbox_catalog::ConfiguredMailbox,
    mailbox_probe::StorePin,
    protocols::mailbox::{ClientError, MailboxClient, MailboxSession},
};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

/// One already authenticated configured transport; it carries no account allocation.
pub(super) struct ClockSource {
    session: MailboxSession,
    pin: StorePin,
    _relay_trust: AttemptRelayTrust,
}
/// A failed sample never provides an offset or changes any account authority.
#[derive(Debug, thiserror::Error)]
pub(super) enum ClockSourceError {
    /// Shared Hub transport or canonical response failed.
    #[error(transparent)]
    Transport(#[from] ClientError),
    /// Fixed connection/sample allowance elapsed.
    #[error("mailbox clock probe deadline elapsed")]
    Timeout,
    /// Explicit service authority did not authenticate the signed pair.
    #[error(transparent)]
    Signature(#[from] hub_crypto::CryptoError),
    /// Actual endpoint, no-signup response or healthy time/lifetime binding differs.
    #[error("mailbox clock probe binding differs")]
    Binding,
}
impl ClockSource {
    /// Connects only configured candidates under one fixed allowance and scoped relay trust.
    pub(super) async fn connect(
        endpoint: &IrohEndpoint,
        configured: &ConfiguredMailbox,
        excluded: &[IrohEndpointId],
        allowance: Duration,
    ) -> Result<Self, ClockSourceError> {
        let deadline = Instant::now() + allowance;
        let client = MailboxClient::new();
        let mut last = None;
        for candidate in configured
            .endpoints()
            .iter()
            .filter(|candidate| !excluded.contains(candidate))
        {
            let mut destination = IrohEndpointAddr::new(*candidate);
            for relay in configured.trusted_relays() {
                destination = destination.with_relay_url(relay.clone());
            }
            let trust = hub_net::trust_relays_for_attempt(
                endpoint.id(),
                *candidate,
                configured.trusted_relays().iter().cloned(),
            );
            match timeout_at(deadline, client.connect(endpoint, destination)).await {
                Ok(Ok(session)) => {
                    return Ok(Self {
                        session,
                        pin: configured.pin(),
                        _relay_trust: trust,
                    });
                }
                Ok(Err(error)) => last = Some(ClockSourceError::Transport(error)),
                Err(_) => return Err(ClockSourceError::Timeout),
            }
        }
        Err(last.unwrap_or(ClockSourceError::Binding))
    }
    /// Requests a no-signup Describe and authenticates its pair before exposing the hint.
    pub(super) async fn sample(&self, id: [u8; 16]) -> Result<Option<u64>, ClockSourceError> {
        let reply = self
            .session
            .describe(
                id,
                &Describe {
                    signup: None,
                    ext: Default::default(),
                },
            )
            .await?;
        verify_time(self.pin, *self.session.binding().remote_endpoint(), &reply)
    }
}
fn verify_time(
    pin: StorePin,
    actual: [u8; 32],
    reply: &DescribeReply,
) -> Result<Option<u64>, ClockSourceError> {
    if reply.certificate.is_some() {
        return Err(ClockSourceError::Binding);
    }
    let descriptor = reply.descriptor.decode().map_err(ClientError::from)?;
    let introduction = reply.introduction.decode().map_err(ClientError::from)?;
    hub_crypto::mailbox_next::verify_service_description(
        pin.store_id(),
        pin.service_key(),
        &descriptor,
        &introduction,
    )?;
    if descriptor.endpoint != actual {
        return Err(ClockSourceError::Binding);
    }
    if reply
        .server_time_ms
        .is_some_and(|time| time < descriptor.issued_at || time >= descriptor.expires_at)
    {
        return Err(ClockSourceError::Binding);
    }
    Ok(reply.server_time_ms)
}

#[cfg(test)]
mod tests {
    //! An old endpoint or unsolicited certificate cannot supply a clock hint.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::CanonicalBytes,
        mailbox_next::{ids::StoreId, service::Descriptor},
        wire::Ed25519Signature,
    };
    use hub_crypto::mailbox_next::MailboxSigningKey;
    #[test]
    fn signed_clock_hint_needs_the_configured_key_actual_endpoint_and_lifetime() {
        let service = MailboxSigningKey::from_seed([71; 32].into());
        let endpoint = MailboxSigningKey::from_seed([72; 32].into())
            .public_key()
            .into_bytes();
        let store = StoreId::from_bytes([73; 16]);
        let now = 1_800_000_000_000;
        let pair = service
            .sign_service_description(
                Descriptor {
                    store_id: store,
                    endpoint,
                    service_key: service.public_key().into_bytes(),
                    region: BoundedBytes::new(Vec::new()).unwrap(),
                    relays: BoundedVec::new(Vec::new()).unwrap(),
                    issued_at: now,
                    expires_at: now + hub_crypto::mailbox_next::DESCRIPTOR_LIFETIME_MS,
                    optional_flags: 0,
                    plan: CanonicalBytes::from_value(
                        &hub_core::mailbox_next::provisioning::Plan::DEFAULT_CERTIFICATE,
                    )
                    .unwrap(),
                    signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                },
                BoundedBytes::new(Vec::new()).unwrap(),
            )
            .unwrap();
        let reply = DescribeReply {
            descriptor: CanonicalBytes::<Descriptor, 2422>::from_value(&pair.0).unwrap(),
            introduction: CanonicalBytes::from_value(&pair.1).unwrap(),
            server_time_ms: Some(now),
            certificate: None,
            ext: Default::default(),
        };
        let pin = StorePin::configured(store, service.public_key());
        assert_eq!(verify_time(pin, endpoint, &reply).unwrap(), Some(now));
        assert!(verify_time(pin, [99; 32], &reply).is_err());
        assert!(
            verify_time(
                StorePin::configured(StoreId::from_bytes([98; 16]), service.public_key()),
                endpoint,
                &reply
            )
            .is_err()
        );
        assert!(
            verify_time(
                StorePin::configured(
                    store,
                    MailboxSigningKey::from_seed([99; 32].into()).public_key()
                ),
                endpoint,
                &reply
            )
            .is_err()
        );
        let mut unsolicited = reply.clone();
        unsolicited.certificate = Some(
            CanonicalBytes::from_value(
                &hub_core::mailbox_next::provisioning::AllocationCertificate {
                    store_id: store,
                    allocation: hub_core::mailbox_next::ids::AllocationId::from_bytes([74; 32]),
                    recovery_key: [75; 32],
                    recovery_encryption_key: [76; 32],
                    plan: pair.0.plan.clone(),
                    certificate_id: [77; 16],
                    signature: Ed25519Signature::from_bytes([8; 64]),
                    ext: Default::default(),
                },
            )
            .unwrap(),
        );
        assert!(verify_time(pin, endpoint, &unsolicited).is_err());
        let mut bad = reply.clone();
        bad.server_time_ms = Some(now - 1);
        assert!(verify_time(pin, endpoint, &bad).is_err());
        bad = reply.clone();
        bad.server_time_ms = Some(pair.0.expires_at);
        assert!(verify_time(pin, endpoint, &bad).is_err());
        bad = reply.clone();
        bad.server_time_ms = None;
        assert_eq!(verify_time(pin, endpoint, &bad).unwrap(), None);
        let mut descriptor = pair.0;
        descriptor.signature = Ed25519Signature::from_bytes([9; 64]);
        bad = reply;
        bad.descriptor = CanonicalBytes::from_value(&descriptor).unwrap();
        assert!(verify_time(pin, endpoint, &bad).is_err());
    }
}
