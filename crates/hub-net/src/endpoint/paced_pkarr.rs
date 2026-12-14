//! The endpoint's address record on our pkarr relay (#44), published in turn with this
//! process's other writes there.
//!
//! Our pkarr relay limits the writes from one IP address (`short_code_registry::RELAY_IP_WRITE_BURST`,
//! `RELAY_IP_WRITE_REFILL`) and this process paces its own to a share of that
//! (`short_code_registry::RELAY_WRITE_REFILL`). iroh's own publisher sends every
//! change of the record at once, and the record changes several times while an endpoint
//! starts, for each of a device's two endpoints, so the relay answered "too many requests"
//! for the first seconds of every start. This publisher keeps only the latest record (one
//! that names no relay is not worth a write), waits a moment of jitter before the first,
//! and takes its turn on the relay's shared pacer, the one short codes use. A refused
//! write waits out the relay's refill, twice as long each time up to a minute; after
//! [`MAX_FAILED_ATTEMPTS`] it waits for a changed record or the next republish instead.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use iroh::{
    Endpoint, SecretKey,
    address_lookup::{
        AddrFilter, AddressLookup, AddressLookupBuilder, AddressLookupBuilderError,
        DEFAULT_PKARR_TTL, EndpointData, EndpointInfo, PkarrRelayClient,
    },
};
use n0_future::task::AbortOnDropHandle;
use tokio::sync::watch;
use url::Url;

use super::ADDRESS_RECORD_REPUBLISH_EVERY;
use crate::short_code_registry::{
    SHORT_CODE_REGISTRY_TIMEOUT, WRITE_TURN, is_rate_limited, shared_pacer,
};

/// The longest wait before an endpoint's first record goes out.
const FIRST_PUBLISH_JITTER_MS: u64 = 1_500;
/// The longest wait after a refused write.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
/// Refused writes in a row after which the record waits for a change or its republish.
const MAX_FAILED_ATTEMPTS: u32 = 8;

/// Builds a [`PacedPkarrPublisher`] for the endpoint it is installed on.
#[derive(Debug)]
pub(super) struct PacedPkarrPublisherBuilder {
    pub(super) relay: Url,
    pub(super) coarse_address_timestamps: Option<Arc<AtomicBool>>,
}

impl AddressLookupBuilder for PacedPkarrPublisherBuilder {
    fn into_address_lookup(
        self,
        endpoint: &Endpoint,
    ) -> Result<impl AddressLookup, AddressLookupBuilderError> {
        let client = PkarrRelayClient::new(
            self.relay.clone(),
            endpoint.tls_config().clone(),
            endpoint.dns_resolver()?.clone(),
        );
        Ok(PacedPkarrPublisher::new(
            endpoint.secret_key().clone(),
            self.relay,
            client,
            self.coarse_address_timestamps,
        ))
    }
}

/// Publishes the endpoint's latest address record (see the module doc); stops when dropped.
#[derive(Debug)]
pub(super) struct PacedPkarrPublisher {
    secret_key_id: iroh::EndpointId,
    latest: watch::Sender<Option<EndpointInfo>>,
    _task: AbortOnDropHandle<()>,
}

impl PacedPkarrPublisher {
    pub(super) fn new(
        secret_key: SecretKey,
        relay: Url,
        client: PkarrRelayClient,
        coarse_address_timestamps: Option<Arc<AtomicBool>>,
    ) -> Self {
        let (latest, records) = watch::channel(None);
        let secret_key_id = secret_key.public();
        let coarse_address_timestamps =
            coarse_address_timestamps.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let task = tokio::spawn(publish_latest(
            secret_key,
            relay,
            client,
            records,
            coarse_address_timestamps,
        ));
        Self {
            secret_key_id,
            latest,
            _task: AbortOnDropHandle::new(task),
        }
    }
}

impl AddressLookup for PacedPkarrPublisher {
    fn publish(&self, data: &EndpointData) {
        // As iroh's publisher does by default: the home relay alone, never an IP address.
        let data = data.apply_filter(&AddrFilter::relay_only()).into_owned();
        if data.relay_urls().next().is_none() {
            return;
        }
        let info = EndpointInfo::from_parts(self.secret_key_id, data);
        self.latest.send_if_modified(|latest| {
            let changed = latest.as_ref() != Some(&info);
            if changed {
                *latest = Some(info);
            }
            changed
        });
    }
}

/// Microseconds in a UTC day.
const MICROS_PER_DAY: u64 = 24 * 60 * 60 * 1_000_000;

/// The packet an unchanged record goes out as when sharing is off (PRIV-5):
/// the one already signed while its timestamp is in the current UTC day, so
/// the server, which evicts by the signed timestamp, keeps it. A packet from
/// an earlier day is signed afresh, strictly newer than the one it replaces;
/// a changed record has no cached packet and gets a fresh signature.
fn unchanged_packet<'a>(
    coarse: bool,
    last: Option<&'a (EndpointInfo, iroh_dns::pkarr::SignedPacket)>,
    info: &EndpointInfo,
    now: iroh_dns::pkarr::Timestamp,
) -> Option<&'a iroh_dns::pkarr::SignedPacket> {
    let (_, packet) = coarse
        .then_some(last)
        .flatten()
        .filter(|(held, _)| held == info)?;
    let day_start = now.as_micros() / MICROS_PER_DAY * MICROS_PER_DAY;
    (packet.timestamp().as_micros() >= day_start).then_some(packet)
}

/// Publishes each latest record of `records` at the relay's turns until the publisher is
/// dropped (see the module doc).
async fn publish_latest(
    secret_key: SecretKey,
    relay: Url,
    client: PkarrRelayClient,
    mut records: watch::Receiver<Option<EndpointInfo>>,
    coarse_address_timestamps: Arc<AtomicBool>,
) {
    if records.wait_for(Option::is_some).await.is_err() {
        return;
    }
    let jitter = u64::from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos(),
    ) % FIRST_PUBLISH_JITTER_MS;
    tokio::time::sleep(Duration::from_millis(jitter)).await;
    // V1: what separates this endpoint's later waits from every other process that started
    // with it (swarm bots, a CGNAT's users): its own key, mixed with the time of each wait.
    let salt = u64::from_le_bytes(
        secret_key.public().as_bytes()[..8]
            .try_into()
            .unwrap_or([0; 8]),
    );
    let pacer = shared_pacer(relay.as_str());
    let mut failures: u32 = 0;
    // The last record and its signed packet (PRIV-5): with sharing off an
    // unchanged record goes out as this exact packet, so its timestamp stays
    // put; a changed record gets a fresh packet.
    let mut last: Option<(EndpointInfo, iroh_dns::pkarr::SignedPacket)> = None;
    loop {
        pacer.turn().await;
        // The latest record once the turn came: changes meanwhile are one write.
        let Some(info) = records.borrow_and_update().clone() else {
            return;
        };
        let packet = if let Some(packet) = unchanged_packet(
            coarse_address_timestamps.load(std::sync::atomic::Ordering::Relaxed),
            last.as_ref(),
            &info,
            iroh_dns::pkarr::Timestamp::now(),
        ) {
            Some(packet.clone())
        } else {
            match info.to_pkarr_signed_packet(&secret_key, DEFAULT_PKARR_TTL) {
                Ok(packet) => {
                    last = Some((info.clone(), packet.clone()));
                    Some(packet)
                }
                Err(error) => {
                    tracing::warn!(%error, "pkarr: the address record does not encode");
                    None
                }
            }
        };
        let attempt = match packet {
            Some(packet) => {
                tokio::time::timeout(SHORT_CODE_REGISTRY_TIMEOUT, client.publish(&packet)).await
            }
            None => Ok(Ok(())),
        };
        let retry_after = match attempt {
            Ok(Ok(())) => {
                if failures > 0 {
                    tracing::info!(%relay, failures, "pkarr: address record published");
                }
                failures = 0;
                None
            }
            Ok(Err(error)) => {
                failures = failures.saturating_add(1);
                let limited = is_rate_limited(&error);
                if limited {
                    pacer.spent();
                }
                let status = match &error {
                    iroh::address_lookup::PkarrError::HttpRequest { status, .. } => status.as_u16(),
                    _ => 0,
                };
                tracing::warn!(%relay, status, failures, %error, "pkarr: address record refused");
                Some(retry_delay(failures, limited))
            }
            Err(_) => {
                failures = failures.saturating_add(1);
                tracing::warn!(%relay, failures, "pkarr: address record publish timed out");
                Some(retry_delay(failures, false))
            }
        };
        // V1: every wait is spread by +-25 %, so writers that met a 429 together, or slept
        // their republish together, do not stay in lockstep.
        match retry_after {
            Some(delay) if failures < MAX_FAILED_ATTEMPTS => {
                tokio::time::sleep(jittered(delay, salt)).await;
            }
            _ => {
                failures = 0;
                tokio::select! {
                    changed = records.changed() => if changed.is_err() { return },
                    () = tokio::time::sleep(jittered(ADDRESS_RECORD_REPUBLISH_EVERY, salt)) => {}
                }
            }
        }
    }
}

/// `delay` spread uniformly over +-25 % by `salt` and the current time (0.0.3 review V1).
fn jittered(delay: Duration, salt: u64) -> Duration {
    let nanos = u64::from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos(),
    );
    spread(delay, salt ^ nanos.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

/// `delay` scaled into [75 %, 125 %) by `noise`.
fn spread(delay: Duration, noise: u64) -> Duration {
    let millis = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
    let quarter = millis / 4;
    let span = quarter.saturating_mul(2).max(1);
    Duration::from_millis(millis - quarter + noise % span)
}

/// The wait after `failures` refused writes in a row: from the relay's refill when it was
/// rate limited, else from one second, doubling up to [`MAX_RETRY_DELAY`].
fn retry_delay(failures: u32, rate_limited: bool) -> Duration {
    let first = if rate_limited {
        WRITE_TURN
    } else {
        Duration::from_secs(1)
    };
    first
        .saturating_mul(1 << failures.saturating_sub(1).min(6))
        .min(MAX_RETRY_DELAY)
}

#[cfg(test)]
mod tests {
    use iroh::{RelayUrl, test_utils::run_relay_server};

    use super::*;

    /// 0.0.3 review V1: retries after a 429 and the 15-minute sleep were exact, so swarm
    /// processes that started together kept colliding. Each wait is spread over +-25 %.
    #[test]
    fn waits_are_spread_around_their_nominal_length() {
        let delay = Duration::from_secs(60);
        let spread_out: std::collections::BTreeSet<_> = (0..64_u64)
            .map(|noise| spread(delay, noise * 977))
            .collect();
        assert!(
            spread_out.len() > 32,
            "different noise gives different waits"
        );
        for wait in spread_out {
            assert!(wait >= Duration::from_secs(45) && wait < Duration::from_secs(75));
        }
        assert!(spread(Duration::ZERO, 7) <= Duration::from_millis(1));
    }
    use crate::{
        EndpointConfig, EndpointMode,
        local_pkarr::LocalPkarrRelay,
        relays::{CustomRelays, RelayChoice},
    };

    /// `info` signed by `secret` at `micros`, as a relay would hold it: the
    /// packet's DNS bytes are the encoder's, its timestamp and signature are
    /// the test's.
    fn signed_at(
        info: &EndpointInfo,
        secret: &SecretKey,
        micros: u64,
    ) -> iroh_dns::pkarr::SignedPacket {
        let packet = info
            .to_pkarr_signed_packet(secret, DEFAULT_PKARR_TTL)
            .unwrap();
        let mut bytes = packet.as_bytes().to_vec();
        bytes[96..104].copy_from_slice(&micros.to_be_bytes());
        let encoded = &bytes[104..];
        let mut signable = format!("3:seqi{micros}e1:v{}:", encoded.len()).into_bytes();
        signable.extend_from_slice(encoded);
        let signature = secret.sign(&signable);
        bytes[32..96].copy_from_slice(&signature.to_bytes());
        iroh_dns::pkarr::SignedPacket::from_bytes(&bytes).expect("a signed packet")
    }

    /// PRIV-5 and PM-2: with sharing off, republishing an unchanged record
    /// reuses the exact signed packet while its timestamp is in the current
    /// UTC day -- the server keeps it -- and signs afresh once the day turned,
    /// which is strictly newer; a changed record has no cached packet.
    #[test]
    fn an_unchanged_record_reuses_its_packet_only_within_the_utc_day() {
        let secret = SecretKey::from_bytes(&[0x48; 32]);
        let relay: RelayUrl = "https://relay.example./".parse().unwrap();
        let info = EndpointInfo::from_parts(
            secret.public(),
            EndpointData::new(vec![iroh::TransportAddr::Relay(relay)]),
        );
        let now = iroh_dns::pkarr::Timestamp::from_micros(2 * MICROS_PER_DAY + 3_600_000_000);
        let today = signed_at(&info, &secret, now.as_micros() - 1);
        let earlier_day = signed_at(&info, &secret, now.as_micros() - MICROS_PER_DAY);
        let last = (info.clone(), today.clone());
        assert_eq!(
            unchanged_packet(true, Some(&last), &info, now)
                .expect("the cached packet")
                .timestamp(),
            today.timestamp()
        );
        assert!(
            unchanged_packet(true, Some(&(info.clone(), earlier_day)), &info, now).is_none(),
            "a packet signed on an earlier day is signed afresh"
        );
        assert!(unchanged_packet(false, Some(&last), &info, now).is_none());
        let mut changed = info.clone();
        changed.data = EndpointData::new(vec![iroh::TransportAddr::Relay(
            "https://other.example./".parse().unwrap(),
        )]);
        assert!(unchanged_packet(true, Some(&last), &changed, now).is_none());
    }

    fn config(key: u8, relay: &RelayUrl, pkarr: &Url) -> EndpointConfig {
        EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), EndpointMode::Public)
            .relays(RelayChoice::Custom(
                CustomRelays::parse(&[relay.as_str()]).unwrap(),
            ))
            .insecure_test_relays()
            .test_pkarr_relays(vec![pkarr.clone()])
    }

    /// A device's two endpoints starting together, on a relay that limits writes from one
    /// address as iroh-dns-server does: each record goes out at its turn and none is refused.
    #[tokio::test]
    async fn two_endpoints_starting_together_stay_within_the_relay_s_limit() {
        let (_map, relay, relay_server) = run_relay_server().await.unwrap();
        let pkarr = LocalPkarrRelay::start_limited().await.unwrap();
        let started = tokio::time::Instant::now();
        let (first, second) = tokio::join!(
            config(0x44, &relay, pkarr.url()).bind(),
            config(0x45, &relay, pkarr.url()).bind()
        );
        let (first, second) = (first.unwrap(), second.unwrap());
        for endpoint in [&first, &second] {
            pkarr
                .wait_for(&endpoint.id(), |packet| {
                    EndpointInfo::from_pkarr_signed_packet(packet)
                        .is_ok_and(|info| info.relay_urls().any(|url| *url == relay))
                })
                .await;
        }
        assert_eq!(pkarr.refusals(), 0, "the relay refused writes");
        assert!(started.elapsed() < Duration::from_secs(15));
        first.close().await;
        second.close().await;
        relay_server.shutdown().await.unwrap();
    }

    /// A write the relay refuses waits out its refill, not iroh's one second, and then the
    /// latest record goes, the change made while it waited included.
    #[tokio::test]
    async fn a_refused_record_waits_for_the_refill_then_sends_the_latest() {
        let (_map, relay, relay_server) = run_relay_server().await.unwrap();
        let pkarr = LocalPkarrRelay::start_limited().await.unwrap();
        // Another writer behind the address spends the burst.
        pkarr.spend_burst();
        // An endpoint publishing nothing, for its TLS configuration and DNS resolver.
        let endpoint = config(0x46, &relay, pkarr.url())
            .test_pkarr_relays(Vec::new())
            .bind()
            .await
            .unwrap();
        let other: RelayUrl = "https://other.relay.example./".parse().unwrap();
        let publisher = PacedPkarrPublisher::new(
            SecretKey::from_bytes(&[0x47; 32]),
            pkarr.url().clone(),
            PkarrRelayClient::new(
                pkarr.url().clone(),
                endpoint.tls_config().clone(),
                endpoint.dns_resolver().unwrap().clone(),
            ),
            None,
        );
        let started = tokio::time::Instant::now();
        publisher.publish(&EndpointData::new(vec![iroh::TransportAddr::Relay(
            relay.clone(),
        )]));
        while pkarr.refusals() == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        publisher.publish(&EndpointData::new(vec![iroh::TransportAddr::Relay(
            other.clone(),
        )]));
        let key = SecretKey::from_bytes(&[0x47; 32]).public();
        pkarr
            .wait_for(&key, |packet| {
                EndpointInfo::from_pkarr_signed_packet(packet)
                    .is_ok_and(|info| info.relay_urls().any(|url| *url == other))
            })
            .await;
        assert!(started.elapsed() >= Duration::from_secs(4));
        assert_eq!(
            pkarr.refusals(),
            1,
            "the refused record was not retried early"
        );
        endpoint.close().await;
        relay_server.shutdown().await.unwrap();
    }
}
