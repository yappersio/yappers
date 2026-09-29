//! Live checks of the short-code registry on the public pkarr relays (plan
//! slice FF1): a record published under a fresh key reads back byte for
//! byte through the operator's relay and through n0's, each alone and
//! together, and a record only one of them holds still resolves through the
//! default pair. Ignored by default; they need the network and the
//! operator's relay.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hub_net::{
    EndpointConfig, EndpointMode, IrohEndpoint,
    relays::BUNDLED_PKARR_RELAY_URLS,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
use iroh::{SecretKey, address_lookup::N0_DNS_PKARR_RELAY_PROD};
use url::Url;

async fn bind(key: u8) -> IrohEndpoint {
    EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), EndpointMode::Public)
        .bind()
        .await
        .unwrap()
}

/// The registry on the relays `urls` name, and only them.
fn registry_on(endpoint: &IrohEndpoint, urls: &[&str]) -> PkarrShortCodeRegistry {
    let relays: Vec<Url> = urls.iter().map(|url| Url::parse(url).unwrap()).collect();
    PkarrShortCodeRegistry::with_relays(endpoint, &relays).unwrap()
}

/// A fresh record key each run, so an earlier run's record never answers.
fn fresh_seed() -> [u8; 32] {
    let mut seed = [0_u8; 32];
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    seed[..16].copy_from_slice(&nanos.to_le_bytes());
    seed
}

/// A full chunk, the largest record a code publishes.
fn full_chunk() -> Vec<u8> {
    (0..hub_crypto::SHORT_CODE_CHUNK_BYTES)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect()
}

/// Publishes `payload` under `seed` through `registry` and prints how long
/// it took and which relays missed it.
async fn publish(registry: &PkarrShortCodeRegistry, seed: &[u8; 32], payload: &[u8]) {
    let started = Instant::now();
    let report = registry
        .publish(seed, payload)
        .await
        .expect("publish a full chunk to a public relay");
    eprintln!(
        "pkarr relays: published {} bytes in {} ms, missed by {:?}",
        payload.len(),
        started.elapsed().as_millis(),
        report.failed_relays
    );
}

/// Resolves `seed` through `registry` and checks it carries `payload`,
/// giving a relay a moment to serve a record just published.
async fn read_back(registry: &PkarrShortCodeRegistry, seed: &[u8; 32], payload: &[u8]) {
    let started = Instant::now();
    let mut resolved = None;
    for _ in 0..5 {
        if let Some(found) = registry
            .resolve(seed)
            .await
            .expect("resolve from a public relay")
        {
            resolved = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!(
        "pkarr relays: resolved in {} ms",
        started.elapsed().as_millis()
    );
    assert_eq!(resolved.as_deref(), Some(payload));
}

#[tokio::test]
#[ignore = "requires the operator's and n0's public pkarr relays"]
async fn a_short_code_record_round_trips_through_the_default_relays() {
    let endpoint = bind(97).await;
    let registry = PkarrShortCodeRegistry::new(&endpoint).unwrap();
    let (seed, payload) = (fresh_seed(), full_chunk());

    publish(&registry, &seed, &payload).await;
    read_back(&registry, &seed, &payload).await;
    endpoint.close().await;
}

#[tokio::test]
#[ignore = "requires the operator's public pkarr relay"]
async fn a_record_only_the_operator_relay_holds_still_resolves_through_the_default_relays() {
    let endpoint = bind(98).await;
    let ours = registry_on(&endpoint, BUNDLED_PKARR_RELAY_URLS);
    let default = PkarrShortCodeRegistry::new(&endpoint).unwrap();
    let (seed, payload) = (fresh_seed(), full_chunk());

    publish(&ours, &seed, &payload).await;
    read_back(&ours, &seed, &payload).await;
    read_back(&default, &seed, &payload).await;
    endpoint.close().await;
}

#[tokio::test]
#[ignore = "requires n0's public pkarr relay and the operator's"]
async fn a_record_only_n0_holds_still_resolves_through_the_default_relays() {
    let endpoint = bind(99).await;
    let n0 = registry_on(&endpoint, &[N0_DNS_PKARR_RELAY_PROD]);
    let default = PkarrShortCodeRegistry::new(&endpoint).unwrap();
    let (seed, payload) = (fresh_seed(), full_chunk());

    publish(&n0, &seed, &payload).await;
    read_back(&default, &seed, &payload).await;
    endpoint.close().await;
}
