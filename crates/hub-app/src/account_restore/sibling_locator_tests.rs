#![allow(clippy::unwrap_used)]
use super::*;
use hub_crypto::SHORT_CODE_CHUNK_BYTES;
use hub_net::short_code_registry::{
    ShortCodePublishReport, ShortCodeRegistryError, ShortCodeRegistryFuture,
};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// How long the fake DHT keeps a record, as mainline does.
const RECORD_LIFETIME_MS: u64 = 2 * 60 * 60 * 1000;
const WORDS: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

/// A fake mainline DHT: records by their signing seed, each gone [`RECORD_LIFETIME_MS`] after
/// it was last put, on a clock the test moves.
/// Each record's payload and when it was last put, by its signing seed.
type Records = HashMap<[u8; 32], (Vec<u8>, u64)>;

#[derive(Default)]
pub(crate) struct FakeDht {
    records: Mutex<Records>,
    now_ms: AtomicU64,
    puts: AtomicU64,
}

impl FakeDht {
    fn at(now_ms: u64) -> Self {
        let dht = Self::default();
        dht.now_ms.store(now_ms, Ordering::Relaxed);
        dht
    }
    fn now(&self) -> u64 {
        self.now_ms.load(Ordering::Relaxed)
    }
    fn advance(&self, by_ms: u64) {
        self.now_ms.fetch_add(by_ms, Ordering::Relaxed);
    }
    fn puts(&self) -> u64 {
        self.puts.load(Ordering::Relaxed)
    }
}

impl ShortCodeRegistry for FakeDht {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            if payload.len() > SHORT_CODE_CHUNK_BYTES {
                return Err(ShortCodeRegistryError::TooLarge);
            }
            self.puts.fetch_add(1, Ordering::Relaxed);
            self.records
                .lock()
                .unwrap()
                .insert(*seed, (payload.to_vec(), self.now()));
            Ok(ShortCodePublishReport::default())
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            let now = self.now();
            Ok(self
                .records
                .lock()
                .unwrap()
                .get(seed)
                .filter(|(_, put)| now.saturating_sub(*put) < RECORD_LIFETIME_MS)
                .map(|(payload, _)| payload.clone()))
        })
    }
}

fn keys() -> SiblingLocatorKeys {
    hub_crypto::AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_restore_rendezvous()
        .unwrap()
        .sibling_locator_keys()
}

fn endpoint(byte: u8) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*iroh::SecretKey::from_bytes(&[byte; 32]).public().as_bytes())
}

fn head(store: u8, revision: u64) -> SiblingLocatorRecoveryHead {
    SiblingLocatorRecoveryHead {
        store: StoreId::from_bytes([store; 16]),
        record_id: [revision as u8; 32],
        revision,
    }
}

/// The record one device of the account writes.
fn sibling(device: u8, heads: Vec<SiblingLocatorRecoveryHead>) -> SiblingLocator {
    SiblingLocator {
        version: WireVersion::new(),
        issued_at_ms: 0,
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: 1,
        endpoint_id: endpoint(device),
        relay_url: Some(BoundedString::new("https://relay.example./".to_owned()).unwrap()),
        recovery: BoundedVec::new(heads).unwrap(),
        ext: Default::default(),
    }
}

fn app() -> (Arc<HubApp>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (Arc::new(HubApp::open(Some(dir.path())).unwrap()), dir)
}

/// A words-only restore reads the sibling a live device named, and the sibling sync's first
/// dial goes to that device at the relay it named, never to another device.
#[tokio::test]
async fn a_restore_finds_its_sibling_through_the_locator() {
    let now = hub_core::time::unix_now_ms_saturating();
    let dht = FakeDht::at(now);
    let written = sibling(1, vec![head(1, 4)]);
    assert_eq!(
        publish(&dht, &keys(), written.clone(), now, &mut OsEntropy)
            .await
            .unwrap(),
        PublishOutcome::Published
    );
    let (restored, _dir) = app();
    let found = restore(&restored, &dht, &keys()).await.unwrap();
    assert_eq!(found.device_id, written.device_id);
    assert_eq!(found.issued_at_ms, now);
    let dial = restored
        .sibling_dial_hint(written.device_id, 1, written.endpoint_id)
        .unwrap();
    assert_eq!(dial.id.as_bytes(), written.endpoint_id.as_bytes());
    assert_eq!(
        dial.relay_urls().next().map(ToString::to_string).as_deref(),
        Some("https://relay.example./")
    );
    assert!(
        restored
            .sibling_dial_hint(DeviceId::from_bytes([9; 32]), 1, endpoint(9))
            .is_none()
    );
    // Another account's root opens nothing there.
    let other = hub_crypto::AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_restore_rendezvous()
    .unwrap()
    .sibling_locator_keys();
    assert!(fetch(&dht, &other, now).await.unwrap().is_none());
}

/// With no device of the account online for longer than a record lives, nothing stands: the
/// restore goes on with its mailbox and friends paths and names no sibling to dial.
#[tokio::test]
async fn with_no_sibling_online_the_restore_falls_back() {
    let now = hub_core::time::unix_now_ms_saturating();
    let dht = FakeDht::at(now);
    publish(&dht, &keys(), sibling(1, Vec::new()), now, &mut OsEntropy)
        .await
        .unwrap();
    dht.advance(RECORD_LIFETIME_MS + 1);
    let (restored, _dir) = app();
    assert!(restore(&restored, &dht, &keys()).await.is_none());
    assert!(
        restored
            .sibling_dial_hint(DeviceId::from_bytes([1; 32]), 1, endpoint(1))
            .is_none()
    );
}

/// C4b: no device lowers the account's recovery floor. A device that knows only an older head
/// keeps the newer one another device wrote, so the record a restore reads refuses the older
/// record a mailbox may replay.
#[tokio::test]
async fn a_device_never_lowers_the_recovery_floor() {
    let now = 1_800_000_000_000;
    let dht = FakeDht::at(now);
    publish(
        &dht,
        &keys(),
        sibling(1, vec![head(1, 5)]),
        now,
        &mut OsEntropy,
    )
    .await
    .unwrap();
    // Long after, a sibling that only knows revision 3 of that store and its own store 2.
    dht.advance(FRESH_FOR.as_millis() as u64 + 1);
    let later = dht.now();
    publish(
        &dht,
        &keys(),
        sibling(2, vec![head(1, 3), head(2, 7)]),
        later,
        &mut OsEntropy,
    )
    .await
    .unwrap();
    let read = fetch(&dht, &keys(), later).await.unwrap().unwrap();
    assert_eq!(read.device_id, DeviceId::from_bytes([2; 32]));
    assert_eq!(read.recovery.as_slice(), &[head(1, 5), head(2, 7)]);
    let floor = read.recovery_head(StoreId::from_bytes([1; 16])).unwrap();
    assert!(floor.refuses(floor.store, [3; 32], 3));
    assert!(!floor.refuses(floor.store, [5; 32], 5));
}

/// The idle cost is one record per refresh for the whole account, whatever it holds: the
/// record names no Space, friend or message, so its size never grows with them, and a
/// sibling's refresh stands down while another device's fresh record names what it knows.
#[tokio::test]
async fn a_refresh_costs_one_record_whatever_the_account_holds() {
    let now = 1_800_000_000_000;
    let dht = FakeDht::at(now);
    let heads = vec![head(1, 2)];
    publish(
        &dht,
        &keys(),
        sibling(1, heads.clone()),
        now,
        &mut OsEntropy,
    )
    .await
    .unwrap();
    assert_eq!(dht.puts(), 1);
    // A sibling refreshing minutes later finds the account covered.
    dht.advance(60_000);
    assert_eq!(
        publish(
            &dht,
            &keys(),
            sibling(2, heads.clone()),
            dht.now(),
            &mut OsEntropy
        )
        .await
        .unwrap(),
        PublishOutcome::Fresh
    );
    assert_eq!(dht.puts(), 1);
    // One more refresh cycle: one more record, the same size.
    dht.advance(REPUBLISH_EVERY.0.as_millis() as u64);
    publish(&dht, &keys(), sibling(2, heads), dht.now(), &mut OsEntropy)
        .await
        .unwrap();
    assert_eq!(dht.puts(), 2);
    let sizes = dht
        .records
        .lock()
        .unwrap()
        .values()
        .map(|(payload, _)| payload.len())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(sizes.len(), 1, "every record is the same size: {sizes:?}");
}
