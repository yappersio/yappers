//! Where short codes live (plan slice FF1): pkarr records, one per chunk of
//! a sealed ticket (`hub_crypto::short_code`), each signed by an Ed25519 key
//! derived from the code.
//!
//! [`PkarrShortCodeRegistry`] publishes and resolves them through the pkarr
//! relay iroh itself uses for address lookup (n0's
//! `N0_DNS_PKARR_RELAY_PROD`), with iroh's own `PkarrRelayClient`, over the
//! running endpoint's TLS configuration and DNS resolver. Nothing else is
//! needed: no server of this project stores a code. Every request is bounded
//! by [`SHORT_CODE_REGISTRY_TIMEOUT`].
//!
//! A record is one pkarr signed packet: TXT strings under
//! [`SHORT_CODE_RECORD_NAME`] that together carry the chunk in base64url,
//! at most 255 characters each. A chunk of
//! [`hub_crypto::SHORT_CODE_CHUNK_BYTES`] comes to 975 DNS bytes, within
//! pkarr's 1,000.
//!
//! [`MemoryShortCodeRegistry`] keeps the same signed packets in memory, for
//! tests and for devices on a local-only network.
//!
//! The relay answers a lookup of a key it holds nothing for with an HTTP
//! error status, which iroh's client reports only as "Error resolving http
//! request" in its error chain; [`PkarrShortCodeRegistry`] reads that as no
//! record, and any other failure as the relay being unreachable.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use data_encoding::BASE64URL_NOPAD;
use hub_crypto::SHORT_CODE_CHUNK_BYTES;
use iroh::{
    SecretKey,
    address_lookup::{N0_DNS_PKARR_RELAY_PROD, PkarrRelayClient},
};
use iroh_dns::pkarr::SignedPacket;
use url::Url;

use crate::IrohEndpoint;

/// The DNS name, under the record's key, whose TXT strings carry a chunk.
pub const SHORT_CODE_RECORD_NAME: &str = "_hub";
/// The DNS TTL a record carries: how long a resolver may cache it.
pub const SHORT_CODE_RECORD_TTL_S: u32 = 300;
/// How long one publish or lookup may take.
pub const SHORT_CODE_REGISTRY_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest TXT string DNS allows.
const TXT_STRING_CHARS: usize = 255;
/// The longest base64url text a record carries.
const MAX_RECORD_TEXT_CHARS: usize = (SHORT_CODE_CHUNK_BYTES * 4).div_ceil(3);

/// A registry call's future.
pub type ShortCodeRegistryFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Publishes and resolves short-code records (see the module doc).
pub trait ShortCodeRegistry: Send + Sync {
    /// Publishes `payload` as the record `seed`'s key signs, replacing any
    /// older one of that key.
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<(), ShortCodeRegistryError>>;

    /// The payload of the record `seed`'s key signed; `None` when the
    /// registry holds none.
    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>>;
}

/// `payload` as the pkarr packet `seed`'s key signs.
pub fn short_code_packet(
    seed: &[u8; 32],
    payload: &[u8],
) -> Result<SignedPacket, ShortCodeRegistryError> {
    if payload.is_empty() || payload.len() > SHORT_CODE_CHUNK_BYTES {
        return Err(ShortCodeRegistryError::TooLarge);
    }
    let text = BASE64URL_NOPAD.encode(payload);
    let strings: Vec<&str> = text
        .as_bytes()
        .chunks(TXT_STRING_CHARS)
        .map(|chunk| std::str::from_utf8(chunk).expect("base64url is ASCII"))
        .collect();
    SignedPacket::from_txt_strings(
        &SecretKey::from_bytes(seed),
        SHORT_CODE_RECORD_NAME,
        strings,
        SHORT_CODE_RECORD_TTL_S,
    )
    .map_err(|_| ShortCodeRegistryError::TooLarge)
}

/// The payload `packet` carries, checked against its bounds.
pub fn short_code_payload(packet: &SignedPacket) -> Result<Vec<u8>, ShortCodeRegistryError> {
    let text: String = packet.txt_records(SHORT_CODE_RECORD_NAME).concat();
    if text.is_empty() || text.len() > MAX_RECORD_TEXT_CHARS {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    let payload = BASE64URL_NOPAD
        .decode(text.as_bytes())
        .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    if payload.len() > SHORT_CODE_CHUNK_BYTES {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    Ok(payload)
}

/// The public key a record of `seed` lives under.
fn record_key(seed: &[u8; 32]) -> iroh::PublicKey {
    SecretKey::from_bytes(seed).public()
}

/// Short codes on the pkarr relay iroh uses for address lookup (see the
/// module doc).
#[derive(Debug, Clone)]
pub struct PkarrShortCodeRegistry {
    client: PkarrRelayClient,
}

impl PkarrShortCodeRegistry {
    /// The registry on n0's pkarr relay, reached with `endpoint`'s TLS
    /// configuration and DNS resolver; refused
    /// [`ShortCodeRegistryError::Unreachable`] once the endpoint is closed.
    pub fn new(endpoint: &IrohEndpoint) -> Result<Self, ShortCodeRegistryError> {
        let relay =
            Url::parse(N0_DNS_PKARR_RELAY_PROD).map_err(|_| ShortCodeRegistryError::Unreachable)?;
        Self::with_relay(endpoint, relay)
    }

    /// The registry on the pkarr relay at `relay`.
    pub fn with_relay(endpoint: &IrohEndpoint, relay: Url) -> Result<Self, ShortCodeRegistryError> {
        let dns_resolver = endpoint
            .dns_resolver()
            .map_err(|_| ShortCodeRegistryError::Unreachable)?
            .clone();
        Ok(Self {
            client: PkarrRelayClient::new(relay, endpoint.tls_config().clone(), dns_resolver),
        })
    }
}

impl ShortCodeRegistry for PkarrShortCodeRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<(), ShortCodeRegistryError>> {
        Box::pin(async move {
            let packet = short_code_packet(seed, payload)?;
            tokio::time::timeout(SHORT_CODE_REGISTRY_TIMEOUT, self.client.publish(&packet))
                .await
                .map_err(|_| ShortCodeRegistryError::Unreachable)?
                .map_err(|_| ShortCodeRegistryError::Unreachable)
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            let lookup = self.client.resolve(record_key(seed));
            let resolved = tokio::time::timeout(SHORT_CODE_REGISTRY_TIMEOUT, lookup)
                .await
                .map_err(|_| ShortCodeRegistryError::Unreachable)?;
            match resolved {
                Ok(packet) => short_code_payload(&packet).map(Some),
                Err(error) if relay_answered_without_record(&error) => Ok(None),
                Err(_) => Err(ShortCodeRegistryError::Unreachable),
            }
        })
    }
}

/// Whether `error`, from iroh's pkarr client, is the relay's answer that it
/// holds no record (see the module doc).
fn relay_answered_without_record(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if error.to_string().contains("Error resolving http request") {
            return true;
        }
        current = error.source();
    }
    false
}

/// Short codes in memory, as signed packets (see the module doc).
#[derive(Debug, Default)]
pub struct MemoryShortCodeRegistry {
    /// Each key's newest packet, in its wire form.
    records: Mutex<HashMap<iroh::PublicKey, Vec<u8>>>,
    unreachable: AtomicBool,
}

impl MemoryShortCodeRegistry {
    /// Makes every call fail [`ShortCodeRegistryError::Unreachable`] while
    /// `unreachable`, as a relay that is down.
    pub fn set_unreachable(&self, unreachable: bool) {
        self.unreachable.store(unreachable, Ordering::Relaxed);
    }

    /// How many records it holds.
    pub fn record_count(&self) -> usize {
        self.records().len()
    }

    /// Forgets every record, as a relay that let them lapse.
    pub fn clear(&self) {
        self.records().clear();
    }

    fn records(&self) -> std::sync::MutexGuard<'_, HashMap<iroh::PublicKey, Vec<u8>>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reachable(&self) -> Result<(), ShortCodeRegistryError> {
        if self.unreachable.load(Ordering::Relaxed) {
            Err(ShortCodeRegistryError::Unreachable)
        } else {
            Ok(())
        }
    }
}

impl ShortCodeRegistry for MemoryShortCodeRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<(), ShortCodeRegistryError>> {
        Box::pin(async move {
            self.reachable()?;
            let packet = short_code_packet(seed, payload)?;
            let mut records = self.records();
            let newer = records
                .get(&packet.public_key())
                .and_then(|bytes| SignedPacket::from_bytes(bytes).ok())
                .is_none_or(|held| !held.more_recent_than(&packet));
            if newer {
                records.insert(packet.public_key(), packet.as_bytes().to_vec());
            }
            Ok(())
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.reachable()?;
            let Some(bytes) = self.records().get(&record_key(seed)).cloned() else {
                return Ok(None);
            };
            let packet =
                SignedPacket::from_bytes(&bytes).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            short_code_payload(&packet).map(Some)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeRegistryError {
    #[error("the record does not fit one pkarr packet")]
    TooLarge,
    #[error("the record found is malformed")]
    Corrupt,
    #[error("the short-code registry is unreachable")]
    Unreachable,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(byte: u8) -> [u8; 32] {
        [byte; 32]
    }

    #[test]
    fn a_full_chunk_fits_one_packet_and_reads_back() {
        let payload: Vec<u8> = (0..SHORT_CODE_CHUNK_BYTES)
            .map(|index| index as u8)
            .collect();
        let packet = short_code_packet(&seed(1), &payload).unwrap();
        assert!(packet.encoded_packet().len() <= 1_000);
        assert_eq!(packet.public_key(), record_key(&seed(1)));
        assert_eq!(short_code_payload(&packet).unwrap(), payload);

        let wire = SignedPacket::from_bytes(packet.as_bytes()).unwrap();
        assert_eq!(short_code_payload(&wire).unwrap(), payload);
        assert_eq!(
            short_code_packet(&seed(1), &[0; SHORT_CODE_CHUNK_BYTES + 1]).unwrap_err(),
            ShortCodeRegistryError::TooLarge
        );
        assert_eq!(
            short_code_packet(&seed(1), &[]).unwrap_err(),
            ShortCodeRegistryError::TooLarge
        );
    }

    /// The record key of the short code `7K2P-9QXM`'s first record, whose
    /// seed `hub_crypto::short_code`'s own vector fixes.
    #[test]
    fn the_record_key_matches_its_vector() {
        let seed: [u8; 32] = [
            0x20, 0x3d, 0x02, 0x36, 0x38, 0xec, 0x03, 0x2b, 0x5e, 0x79, 0x5b, 0x97, 0xe0, 0xac,
            0xfa, 0x3c, 0x2e, 0xd2, 0x8d, 0x09, 0x7d, 0x42, 0xc3, 0x4c, 0xd1, 0x56, 0x92, 0x10,
            0x7b, 0x49, 0xb6, 0x8c,
        ];
        let expected: [u8; 32] = [
            0xd2, 0xc9, 0xa0, 0x84, 0x78, 0x89, 0x57, 0x20, 0x3a, 0x2d, 0x2a, 0x61, 0x78, 0x86,
            0xf1, 0xf1, 0xac, 0x6a, 0x06, 0x09, 0x60, 0x7d, 0x95, 0x0e, 0xa8, 0x86, 0x33, 0x82,
            0xe9, 0x88, 0x49, 0x6c,
        ];
        assert_eq!(*record_key(&seed).as_bytes(), expected);
    }

    #[tokio::test]
    async fn the_memory_registry_keeps_the_newest_record_and_can_go_down() {
        let registry = MemoryShortCodeRegistry::default();
        assert_eq!(registry.resolve(&seed(2)).await.unwrap(), None);
        registry.publish(&seed(2), b"first").await.unwrap();
        registry.publish(&seed(2), b"second").await.unwrap();
        assert_eq!(
            registry.resolve(&seed(2)).await.unwrap(),
            Some(b"second".to_vec())
        );
        assert_eq!(registry.resolve(&seed(3)).await.unwrap(), None);
        assert_eq!(registry.record_count(), 1);

        registry.set_unreachable(true);
        assert_eq!(
            registry.resolve(&seed(2)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        assert_eq!(
            registry.publish(&seed(2), b"third").await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        registry.set_unreachable(false);
        registry.clear();
        assert_eq!(registry.resolve(&seed(2)).await.unwrap(), None);
    }

    #[test]
    fn a_relay_answer_without_a_record_is_told_from_a_failure() {
        let missing = std::io::Error::other("Error resolving http request");
        assert!(relay_answered_without_record(&missing));
        let down = std::io::Error::other("Error sending http request");
        assert!(!relay_answered_without_record(&down));
    }
}
