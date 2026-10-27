//! Signed mailbox discovery; transport hints never install trust.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    mailbox_next::{
        ids::StoreId,
        replies::DescribeReply,
        service::{Descriptor, StoreIntroduction},
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::mailbox_next::verify_service_description;

mod exchange;
#[cfg(test)]
mod privacy_tests;
use crate::IrohEndpointAddr;
pub use exchange::{ProbeError, ProbeOutcome, ProbeRequest, probe_mailbox, probe_session};

/// A service authority chosen by installed configuration, never by a carried self-signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorePin {
    store_id: StoreId,
    service_key: Ed25519PublicKey,
}
impl StorePin {
    /// Wraps an already configured identity and service verification key.
    pub const fn configured(store_id: StoreId, service_key: Ed25519PublicKey) -> Self {
        Self {
            store_id,
            service_key,
        }
    }
    /// Stable service identity, independent of transport endpoint rotation.
    pub const fn store_id(self) -> StoreId {
        self.store_id
    }
    /// Configured signature authority retained across refresh and failover.
    pub const fn service_key(self) -> Ed25519PublicKey {
        self.service_key
    }
}

/// A fresh service-signed route whose relay bytes remain untrusted hints.
#[derive(Clone)]
pub struct VerifiedStoreRoute {
    pin: StorePin,
    descriptor: Descriptor,
    introduction: StoreIntroduction,
}
impl VerifiedStoreRoute {
    /// Stable configured authority used to verify this route.
    pub const fn pin(&self) -> StorePin {
        self.pin
    }
    /// Exact understood signed descriptor, including retained ignorable fields.
    pub const fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }
    /// Matching compact signed introduction for tickets and authority locators.
    pub const fn introduction(&self) -> &StoreIntroduction {
        &self.introduction
    }
    /// Signed transport identity, authenticated separately when connecting.
    pub const fn endpoint(&self) -> [u8; 32] {
        self.descriptor.endpoint
    }
    /// Builds candidate addresses without changing any relay policy.
    /// Every use must still dial through HubDialer/connect_alpn on the shared endpoint factory.
    pub fn destination(&self) -> Result<IrohEndpointAddr, DescriptionError> {
        let endpoint = iroh::EndpointId::from_bytes(&self.descriptor.endpoint)
            .map_err(|_| DescriptionError::InvalidEndpoint)?;
        let mut destination = IrohEndpointAddr::new(endpoint);
        for bytes in self.descriptor.relays.as_slice() {
            let text = std::str::from_utf8(bytes.as_slice())
                .map_err(|_| DescriptionError::InvalidRelay)?;
            let relay: iroh::RelayUrl = text.parse().map_err(|_| DescriptionError::InvalidRelay)?;
            destination = destination.with_relay_url(relay);
        }
        Ok(destination)
    }
}

/// A scoped refusal to interpret or use one store's discovery response.
#[derive(Debug, thiserror::Error)]
pub enum DescriptionError {
    /// A body is malformed, noncanonical or has unsupported critical fields.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// The configured service authority did not authenticate the complete pair.
    #[error(transparent)]
    Signature(#[from] hub_crypto::CryptoError),
    /// Corrected time is beyond this signed route's lifetime; only refresh may use it.
    #[error("mailbox descriptor has expired")]
    Expired,
    /// Corrected time precedes the signed descriptor's validity interval.
    #[error("mailbox descriptor is not yet valid")]
    NotYetValid,
    /// The connected endpoint differs from the service-signed transport identity.
    #[error("mailbox probe reached a different transport endpoint")]
    EndpointMismatch,
    /// A no-signup probe received an unsolicited admission certificate.
    #[error("mailbox probe received an unsolicited allocation certificate")]
    UnexpectedCertificate,
    /// The advertised transport bytes are not an Iroh endpoint identity.
    #[error("mailbox descriptor contains an invalid endpoint identity")]
    InvalidEndpoint,
    /// A signed relay hint is not a complete UTF-8 relay URL.
    #[error("mailbox descriptor contains an invalid relay hint")]
    InvalidRelay,
}

/// Verifies configured identity, paired signatures and freshness using caller-corrected time.
/// A cached expired endpoint may supply this refresh; its signature can name a new
/// endpoint, but this does not prove the new endpoint is reachable. The unsigned
/// server-time hint never replaces corrected_now_ms or changes the configured pin.
pub fn verify_description(
    pin: StorePin,
    reply: &DescribeReply,
    corrected_now_ms: u64,
) -> Result<VerifiedStoreRoute, DescriptionError> {
    decode_canonical_body::<DescribeReply>(&encode_canonical_body(reply)?)?;
    let descriptor = reply.descriptor.decode()?;
    let introduction = reply.introduction.decode()?;
    verify_service_description(pin.store_id, pin.service_key, &descriptor, &introduction)?;
    if corrected_now_ms < descriptor.issued_at {
        return Err(DescriptionError::NotYetValid);
    }
    if corrected_now_ms > descriptor.expires_at {
        return Err(DescriptionError::Expired);
    }
    let route = VerifiedStoreRoute {
        pin,
        descriptor,
        introduction,
    };
    route.destination()?;
    Ok(route)
}

/// Verifies a no-signup probe reached the currently advertised authenticated endpoint.
pub fn verify_probe_description(
    pin: StorePin,
    connected_endpoint: [u8; 32],
    reply: &DescribeReply,
    corrected_now_ms: u64,
) -> Result<VerifiedStoreRoute, DescriptionError> {
    let route = verify_description(pin, reply, corrected_now_ms)?;
    if reply.certificate.is_some() {
        return Err(DescriptionError::UnexpectedCertificate);
    }
    if route.endpoint() != connected_endpoint {
        return Err(DescriptionError::EndpointMismatch);
    }
    Ok(route)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pair_tests;
