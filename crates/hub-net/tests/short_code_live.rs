//! Live checks of the short-code registry on the operator's pkarr relay
//! (plan slice FF1): a record published under a fresh key reads back byte
//! for byte, and a whole code's records published back to back all land
//! beside the endpoint's own address record, within the relay's limit on
//! writes from one address. Ignored by default; they need the network and
//! the operator's relay.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hub_net::{
    EndpointConfig, EndpointMode, IrohEndpoint,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
use iroh::SecretKey;

async fn bind(key: u8) -> IrohEndpoint {
    EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), EndpointMode::Public)
        .bind()
        .await
        .unwrap()
}

/// A fresh record key each run, so an earlier run's record never answers;
/// `index` tells a code's records apart.
fn fresh_seed(index: u8) -> [u8; 32] {
    let mut seed = [index; 32];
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
/// it took since `started` and which relays missed it.
async fn publish(
    registry: &PkarrShortCodeRegistry,
    seed: &[u8; 32],
    payload: &[u8],
    started: Instant,
) {
    let report = registry
        .publish(seed, payload)
        .await
        .expect("publish a full chunk to the operator's pkarr relay");
    eprintln!(
        "pkarr relay: published {} bytes at {} ms, missed by {:?}",
        payload.len(),
        started.elapsed().as_millis(),
        report.failed_relays
    );
    assert!(report.failed_relays.is_empty());
}

/// Resolves `seed` through `registry` and checks it carries `payload`,
/// giving the relay a moment to serve a record just published.
async fn read_back(registry: &PkarrShortCodeRegistry, seed: &[u8; 32], payload: &[u8]) {
    let started = Instant::now();
    let mut resolved = None;
    for _ in 0..5 {
        if let Some(found) = registry
            .resolve(seed)
            .await
            .expect("resolve from the operator's pkarr relay")
        {
            resolved = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!(
        "pkarr relay: resolved in {} ms",
        started.elapsed().as_millis()
    );
    assert_eq!(resolved.as_deref(), Some(payload));
}

#[tokio::test]
#[ignore = "requires the operator's public pkarr relay"]
async fn a_short_code_record_round_trips_through_the_default_relays() {
    let endpoint = bind(97).await;
    let registry = PkarrShortCodeRegistry::new(&endpoint).unwrap();
    let (seed, payload) = (fresh_seed(0), full_chunk());

    publish(&registry, &seed, &payload, Instant::now()).await;
    read_back(&registry, &seed, &payload).await;
    endpoint.close().await;
}

/// Four full records back to back, as a code's records go, from a public
/// endpoint that publishes its own address record to the same relay from
/// the same address meanwhile: every publish succeeds, paced to the relay's
/// limit, and every record reads back.
#[tokio::test]
#[ignore = "requires the operator's public pkarr relay"]
async fn a_whole_code_lands_beside_the_address_record() {
    let endpoint = bind(98).await;
    let registry = PkarrShortCodeRegistry::new(&endpoint).unwrap();
    let seeds: Vec<[u8; 32]> = (0..4).map(fresh_seed).collect();
    let payload = full_chunk();

    let started = Instant::now();
    for seed in &seeds {
        publish(&registry, seed, &payload, started).await;
    }
    for seed in &seeds {
        read_back(&registry, seed, &payload).await;
    }
    endpoint.close().await;
}
