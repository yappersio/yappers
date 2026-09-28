//! Live check of the short-code registry on n0's pkarr relay (plan slice
//! FF1): a record published under a fresh key reads back byte for byte.
//! Ignored by default; it needs the public relay.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hub_net::{
    EndpointConfig, EndpointMode,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
use iroh::SecretKey;

#[tokio::test]
#[ignore = "requires n0's public pkarr relay"]
async fn a_short_code_record_round_trips_through_the_public_relay() {
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[97; 32]), EndpointMode::Public)
        .bind()
        .await
        .unwrap();
    let registry = PkarrShortCodeRegistry::new(&endpoint).unwrap();
    // A fresh record key each run, so an earlier run's record never answers.
    let mut seed = [0_u8; 32];
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    seed[..16].copy_from_slice(&nanos.to_le_bytes());
    let payload: Vec<u8> = (0..hub_crypto::SHORT_CODE_CHUNK_BYTES)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect();

    let started = Instant::now();
    registry
        .publish(&seed, &payload)
        .await
        .expect("publish a full chunk to the public relay");
    let published = started.elapsed();
    let started = Instant::now();
    let mut resolved = None;
    for _ in 0..5 {
        if let Some(found) = registry
            .resolve(&seed)
            .await
            .expect("resolve from the public relay")
        {
            resolved = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let resolution = started.elapsed();
    assert_eq!(resolved.as_deref(), Some(payload.as_slice()));
    eprintln!(
        "pkarr relay: published {} bytes in {} ms, resolved in {} ms",
        payload.len(),
        published.as_millis(),
        resolution.as_millis()
    );
    endpoint.close().await;
}
