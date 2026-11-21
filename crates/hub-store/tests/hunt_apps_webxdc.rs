//! Hunt lane `apps` (2026-11-21): failing proofs against the mini app
//! (webxdc) update store. Every test here is `#[ignore]`d with its finding id;
//! run one with `--ignored` to see it fail on today's code.

use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId},
    webxdc::{WEBXDC_INSTANCE_UPDATE_LIMIT, WebxdcInstanceId},
};
use hub_store::{Store, WebxdcBundleRef, WebxdcInstance, WebxdcPlace, WebxdcUpdateOutcome};
use redb::{ReadableTable, TableDefinition};

const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);
const PEER: AccountId = AccountId::from_bytes([8; 32]);
const PEER_DEVICE: DeviceId = DeviceId::from_bytes([9; 32]);
const INSTANCE: WebxdcInstanceId = [0x11; 16];
const OTHER_INSTANCE: WebxdcInstanceId = [0x22; 16];

const UPDATES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("webxdc_updates");
const INSTANCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("webxdc_instances");
const PENDING: TableDefinition<&[u8], &[u8]> = TableDefinition::new("webxdc_pending_updates");

fn key() -> &'static hub_crypto::WebxdcStorageKey {
    static KEY: std::sync::OnceLock<hub_crypto::WebxdcStorageKey> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        hub_crypto::WebxdcStorageKey::for_device(&device)
    })
}

fn record(instance: WebxdcInstanceId, delivery: u8) -> WebxdcInstance {
    WebxdcInstance {
        account: ACCOUNT,
        instance,
        created_by: PEER,
        place: WebxdcPlace::Dm {
            peer: PEER,
            message_delivery_id: DeliveryId::from_bytes([delivery; 16]),
        },
        salt: [0x16; 32],
        manifest_name: "Shared list".to_owned(),
        icon_hash: None,
        bundle: WebxdcBundleRef {
            content_id: ContentId::from_bytes([0x13; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x14; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "app.xdc".to_owned(),
            media_type: "application/x-webxdc".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        stored_updates: 0,
        stored_bytes: 0,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
    }
}

fn open_with(instances: &[WebxdcInstanceId]) -> (Store, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    for (index, instance) in instances.iter().enumerate() {
        assert!(
            store
                .webxdc_state()
                .insert_instance(key(), &record(*instance, 0x30 + index as u8))
                .unwrap()
        );
    }
    (store, temp)
}

/// One friend update as the friend-packet receipt admits it: the author is
/// the packet's verified sender and `arrived_at_ms` the receiving device's
/// clock when the packet (live or from the mailbox) reached it.
fn friend_update(
    store: &Store,
    instance: WebxdcInstanceId,
    sequence: u64,
    arrived_at_ms: u64,
) -> WebxdcUpdateOutcome {
    store
        .webxdc_state()
        .append_update(
            key(),
            ACCOUNT,
            &instance,
            PEER,
            PEER_DEVICE,
            sequence,
            format!(r#"{{"move":{sequence}}}"#).into_bytes(),
            String::new(),
            Vec::new(),
            arrived_at_ms,
            WEBXDC_INSTANCE_UPDATE_LIMIT,
        )
        .unwrap()
}

fn instance_key(instance: &WebxdcInstanceId) -> Vec<u8> {
    let mut key = ACCOUNT.as_bytes().to_vec();
    key.extend_from_slice(instance);
    key
}

fn flip_last_byte(path: &std::path::Path, table: TableDefinition<&[u8], &[u8]>, key: &[u8]) {
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(table).unwrap();
        let mut value = table.get(key).unwrap().unwrap().value().to_vec();
        *value.last_mut().unwrap() ^= 0xff;
        table.insert(key, value.as_slice()).unwrap();
    }
    write.commit().unwrap();
}

/// HUNT-apps-1: the friend paced its moves (one every 10 minutes for 33
/// hours, far under any flood), but this device was offline and the mailbox
/// hands all 200 over within one second. The per-author bucket runs on the
/// local arrival clock, so everything past the 60-update burst is dropped
/// for good (the packet is receipted), while the friend's own store keeps
/// all 200: the two sides of the DM app diverge permanently.
#[test]
#[ignore = "HUNT-apps-1: DM app updates are rate-limited on arrival time, so a mailbox catch-up drops paced updates for good"]
fn dm_updates_paced_by_the_author_survive_a_mailbox_catch_up() {
    let (store, _temp) = open_with(&[INSTANCE]);
    let arrived_at_ms = 5_000_000;
    let mut dropped = Vec::new();
    for sequence in 1..=200 {
        let outcome = friend_update(&store, INSTANCE, sequence, arrived_at_ms + sequence);
        if !matches!(outcome, WebxdcUpdateOutcome::Inserted { .. }) {
            dropped.push((sequence, outcome));
        }
    }
    assert!(
        dropped.is_empty(),
        "{} of 200 paced friend updates were dropped on catch-up, first: {:?}",
        dropped.len(),
        dropped.first()
    );
}

/// HUNT-apps-2: a long-lived DM app (a shared list, a long game). The friend
/// writes one update a minute, always inside its bucket. Past its "remote
/// share" of 1,000 updates every further update of the friend is dropped
/// here for ever, while the friend's own device (never bounded, rule 8)
/// keeps showing them: the app's state forks with no error on either side.
#[test]
#[ignore = "HUNT-apps-2: the per-friend share drops a slow honest writer's 1,001st update while its own device keeps it"]
fn a_slow_friend_never_loses_updates_to_the_instance_share() {
    let (store, _temp) = open_with(&[INSTANCE]);
    let mut first_drop = None;
    for sequence in 1..=1_001_u64 {
        let outcome = friend_update(&store, INSTANCE, sequence, sequence * 60_000);
        if first_drop.is_none() && !matches!(outcome, WebxdcUpdateOutcome::Inserted { .. }) {
            first_drop = Some((sequence, outcome));
        }
    }
    assert_eq!(
        first_drop, None,
        "a paced friend update was dropped by the instance share"
    );
}

/// HUNT-apps-3: one sealed update row at rest no longer opens (a flipped
/// byte). Every later read of the instance fails, so the app never opens
/// again and no "start fresh" path exists; the rows that are intact are
/// lost with it.
#[test]
#[ignore = "HUNT-apps-3: one unreadable update row makes the whole app unopenable for ever"]
fn one_corrupt_update_row_does_not_wedge_the_whole_app() {
    let (store, temp) = open_with(&[INSTANCE]);
    for sequence in 1..=3 {
        assert!(matches!(
            friend_update(&store, INSTANCE, sequence, 1_000 + sequence),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
    }
    let path = store.database_path();
    drop(store);
    let mut row = instance_key(&INSTANCE);
    row.extend_from_slice(&2_u64.to_be_bytes());
    flip_last_byte(&path, UPDATES, &row);
    let store = Store::open(Some(temp.path())).unwrap();
    let read = store
        .webxdc_state()
        .updates(key(), ACCOUNT, &INSTANCE, 0, 100);
    assert!(
        read.is_ok(),
        "the app's update log is unreadable after one bad row: {read:?}"
    );
    // A re-delivered friend packet for the corrupt sequence fails its receipt
    // instead of being judged, so it is offered again and again.
    let again = store.webxdc_state().append_update(
        key(),
        ACCOUNT,
        &INSTANCE,
        PEER,
        PEER_DEVICE,
        2,
        br#"{"move":2}"#.to_vec(),
        String::new(),
        Vec::new(),
        9_000,
        WEBXDC_INSTANCE_UPDATE_LIMIT,
    );
    assert!(again.is_ok(), "the re-delivery errors: {again:?}");
}

/// HUNT-apps-4: one instance row that no longer decodes hides every other
/// app of the account: `instances` fails as a whole, and with it the app
/// list and every app room open (`drop_app_room_epochs` lists instances).
#[test]
#[ignore = "HUNT-apps-4: one corrupt instance row makes every app of the account unlistable"]
fn one_corrupt_instance_row_does_not_hide_the_other_apps() {
    let (store, temp) = open_with(&[INSTANCE, OTHER_INSTANCE]);
    let path = store.database_path();
    drop(store);
    // The row's version byte no longer matches.
    {
        let database = redb::Database::open(&path).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(INSTANCES).unwrap();
            let key = instance_key(&INSTANCE);
            let mut value = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
            value[0] ^= 0xff;
            table.insert(key.as_slice(), value.as_slice()).unwrap();
        }
        write.commit().unwrap();
    }
    let store = Store::open(Some(temp.path())).unwrap();
    let listed = store.webxdc_state().instances(ACCOUNT);
    assert!(
        listed
            .as_ref()
            .is_ok_and(|list| list.iter().any(|held| held.instance == OTHER_INSTANCE)),
        "the intact app is not listed: {listed:?}"
    );
}

/// HUNT-apps-5: a friend update that arrived before its app's DM waits
/// sealed in the pending buffer. If that one sealed row no longer opens, the
/// DM that carries the app can never be admitted: the instance insert runs
/// inside the DM's own write and replays the buffer with `?`, so the whole
/// message receipt fails and the DM is retried for ever.
#[test]
#[ignore = "HUNT-apps-5: one unreadable waiting update row blocks the app's DM from ever being stored"]
fn a_corrupt_waiting_update_does_not_block_its_apps_message() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    assert_eq!(
        friend_update(&store, INSTANCE, 1, now_ms),
        WebxdcUpdateOutcome::Pending
    );
    let path = store.database_path();
    drop(store);
    let mut row = ACCOUNT.as_bytes().to_vec();
    row.extend_from_slice(PEER.as_bytes());
    row.extend_from_slice(&INSTANCE);
    row.extend_from_slice(PEER_DEVICE.as_bytes());
    row.extend_from_slice(&1_u64.to_be_bytes());
    // The last byte is inside the sealed part: the clear header still decodes.
    flip_last_byte(&path, PENDING, &row);
    let store = Store::open(Some(temp.path())).unwrap();
    let landed = store
        .webxdc_state()
        .insert_instance(key(), &record(INSTANCE, 0x30));
    assert!(
        matches!(landed, Ok(true)),
        "the app's DM cannot land: {landed:?}"
    );
}

/// HUNT-apps-9 (review M4 of `opus-branch-webxdc-s3s4.md`, still open): the
/// sender-chosen manifest name keeps bidi overrides. `validate_shape` refuses
/// only `char::is_control`, and U+202E is a format character, so a friend's
/// app can be named to reverse the text around it in the card, the runner
/// header and the "Remove {name}?" confirmation title.
#[test]
#[ignore = "HUNT-apps-9: a mini app's manifest name may carry bidi overrides (review M4 still open)"]
fn a_manifest_name_with_a_bidi_override_is_refused() {
    let meta = hub_core::webxdc::WebxdcAppMeta {
        instance: [0x31; 16],
        salt: [0x32; 32],
        content_id: ContentId::from_bytes([0x33; 32]),
        manifest_name: hub_core::bounded::BoundedString::new("Chess\u{202E}cod.exe".to_owned())
            .unwrap(),
        icon_hash: None,
    };
    assert!(
        meta.validate_shape().is_err(),
        "a bidi override passes the manifest name check"
    );
}
