//! Hunt lane `apps` (2026-11-21): the mini app (webxdc) update store findings
//! HUNT-apps-1 to 5 and 9, each a test that failed before its fix.

use hub_core::{
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId},
    webxdc::{
        WEBXDC_MAX_UPDATE_BYTES, WEBXDC_UPDATE_BYTES_PER_INSTANCE, WebxdcInstanceId, WebxdcSalt,
        dm_instance_id,
    },
};
use hub_store::{Store, WebxdcBundleRef, WebxdcInstance, WebxdcPlace, WebxdcUpdateOutcome};
use redb::{ReadableTable, TableDefinition};

const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);
const PEER: AccountId = AccountId::from_bytes([8; 32]);
const PEER_DEVICE: DeviceId = DeviceId::from_bytes([9; 32]);
const SALT: WebxdcSalt = [0x16; 32];
const OTHER_SALT: WebxdcSalt = [0x17; 32];
/// The instance's signed creation, which a friend's pace counts from.
const CREATED_AT_MS: u64 = 1_000_000;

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

/// The DM instance `PEER` started with `ACCOUNT` under `salt`.
fn instance(salt: &WebxdcSalt) -> WebxdcInstanceId {
    dm_instance_id(PEER, ACCOUNT, salt)
}

fn record(salt: WebxdcSalt, delivery: u8) -> WebxdcInstance {
    WebxdcInstance {
        account: ACCOUNT,
        instance: instance(&salt),
        created_by: PEER,
        place: WebxdcPlace::Dm {
            peer: PEER,
            message_delivery_id: DeliveryId::from_bytes([delivery; 16]),
        },
        salt,
        manifest_name: "Shared list".to_owned(),
        icon_hash: None,
        bundle_hash: [0x12; 32],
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
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: CREATED_AT_MS,
        mode: Default::default(),
    }
}

fn open_with(salts: &[WebxdcSalt]) -> (Store, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    for (index, salt) in salts.iter().enumerate() {
        assert!(
            store
                .webxdc_state()
                .insert_instance(key(), &record(*salt, 0x30 + index as u8))
                .unwrap()
        );
    }
    (store, temp)
}

/// One friend update as the friend-packet receipt admits it: the author is
/// the packet's verified sender, `signed_at_ms` the packet's signed time and
/// `arrived_at_ms` the receiving device's clock when the packet (live or from
/// the mailbox) reached it.
fn friend_update(
    store: &Store,
    instance: WebxdcInstanceId,
    sequence: u64,
    signed_at_ms: u64,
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
            Some(signed_at_ms),
        )
        .unwrap()
}

fn instance_key(instance: &WebxdcInstanceId) -> Vec<u8> {
    let mut key = ACCOUNT.as_bytes().to_vec();
    key.extend_from_slice(instance);
    key
}

fn flip_last_byte(path: &std::path::Path, table: TableDefinition<&[u8], &[u8]>, key: &[u8]) {
    let database = hub_store::open_database_file(path, false).unwrap();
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
/// hours), but this device was offline and the mailbox hands all 200 over
/// within one second. The pace is judged on the signed times, so none is lost.
#[test]
fn dm_updates_paced_by_the_author_survive_a_mailbox_catch_up() {
    let (store, _temp) = open_with(&[SALT]);
    let arrived_at_ms = CREATED_AT_MS + 40 * 24 * 60 * 60 * 1000;
    let mut dropped = Vec::new();
    for sequence in 1..=200 {
        let signed = CREATED_AT_MS + sequence * 10 * 60 * 1000;
        let outcome = friend_update(&store, instance(&SALT), sequence, signed, arrived_at_ms);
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

/// HUNT-apps-2: a long-lived DM app. The friend writes one update a minute;
/// no count bound drops its 1,001st update while its own device keeps it.
#[test]
fn a_slow_friend_never_loses_updates_to_the_instance_share() {
    let (store, _temp) = open_with(&[SALT]);
    let mut first_drop = None;
    for sequence in 1..=1_001_u64 {
        let signed = CREATED_AT_MS + sequence * 60_000;
        let outcome = friend_update(&store, instance(&SALT), sequence, signed, signed + 5);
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
/// byte). It is quarantined on its own: the other rows still deliver, and a
/// re-delivered packet for the lost sequence is judged instead of failing its
/// receipt for ever.
#[test]
fn one_corrupt_update_row_does_not_wedge_the_whole_app() {
    let (store, temp) = open_with(&[SALT]);
    let id = instance(&SALT);
    for sequence in 1..=3 {
        assert!(matches!(
            friend_update(
                &store,
                id,
                sequence,
                CREATED_AT_MS + sequence,
                CREATED_AT_MS + 10
            ),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
    }
    let path = store.database_path();
    drop(store);
    let mut row = instance_key(&id);
    row.extend_from_slice(&2_u64.to_be_bytes());
    flip_last_byte(&path, UPDATES, &row);
    let store = Store::open(Some(temp.path())).unwrap();
    let read = store.webxdc_state().updates(key(), ACCOUNT, &id, 0, 100);
    assert!(
        read.as_ref().is_ok_and(|updates| updates.len() == 2),
        "the app's update log is unreadable after one bad row: {read:?}"
    );
    assert_eq!(
        store
            .webxdc_state()
            .instance(ACCOUNT, &id)
            .unwrap()
            .unwrap()
            .dropped_updates,
        1,
        "the quarantined row is counted"
    );
    let again = store.webxdc_state().append_update(
        key(),
        ACCOUNT,
        &id,
        PEER,
        PEER_DEVICE,
        2,
        br#"{"move":2}"#.to_vec(),
        String::new(),
        Vec::new(),
        CREATED_AT_MS + 20,
        Some(CREATED_AT_MS + 2),
    );
    assert!(
        matches!(again, Ok(WebxdcUpdateOutcome::Duplicate)),
        "the re-delivery errors: {again:?}"
    );
}

/// HUNT-apps-4: one instance row that no longer decodes is left out of the
/// list, never hides the account's other apps, and reading it alone starts it
/// fresh (it reads as absent and its place can build it again).
#[test]
fn one_corrupt_instance_row_does_not_hide_the_other_apps() {
    let (store, temp) = open_with(&[SALT, OTHER_SALT]);
    let path = store.database_path();
    drop(store);
    // The row's version byte no longer matches.
    {
        let database = hub_store::open_database_file(&path, false).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(INSTANCES).unwrap();
            let key = instance_key(&instance(&SALT));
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
            .is_ok_and(|list| list.len() == 1 && list[0].instance == instance(&OTHER_SALT)),
        "the intact app is not listed: {listed:?}"
    );
    assert!(
        store
            .webxdc_state()
            .instance(ACCOUNT, &instance(&SALT))
            .unwrap()
            .is_none(),
        "the unreadable app starts fresh"
    );
    assert!(
        store
            .webxdc_state()
            .insert_instance(key(), &record(SALT, 0x30))
            .unwrap(),
        "its place builds it again"
    );
}

/// HUNT-apps-5: a friend update that arrived before its app's DM waits sealed
/// in the pending buffer. If that one sealed row no longer opens, it is
/// dropped on its own and the DM that carries the app still lands.
#[test]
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
    let id = instance(&SALT);
    assert_eq!(
        friend_update(&store, id, 1, now_ms, now_ms),
        WebxdcUpdateOutcome::Pending
    );
    let path = store.database_path();
    drop(store);
    let mut row = ACCOUNT.as_bytes().to_vec();
    row.extend_from_slice(PEER.as_bytes());
    row.extend_from_slice(&id);
    row.extend_from_slice(PEER_DEVICE.as_bytes());
    row.extend_from_slice(&1_u64.to_be_bytes());
    // The last byte is inside the sealed part: the clear header still decodes.
    flip_last_byte(&path, PENDING, &row);
    let store = Store::open(Some(temp.path())).unwrap();
    let landed = store
        .webxdc_state()
        .insert_instance(key(), &record(SALT, 0x30));
    assert!(
        matches!(landed, Ok(true)),
        "the app's DM cannot land: {landed:?}"
    );
}

/// HUNT-apps-9 (review M4 of `opus-branch-webxdc-s3s4.md`): a friend-chosen
/// manifest name and update summary never keep a bidi override or another
/// invisible or direction character: the host's card, runner header and
/// "Remove {name}?" title show them as plain text.
#[test]
fn an_app_name_and_summary_never_keep_a_bidi_override() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut named = record(SALT, 0x30);
    named.manifest_name = "Chess\u{202E}cod.exe".to_owned();
    assert!(store.webxdc_state().insert_instance(key(), &named).unwrap());
    let held = store
        .webxdc_state()
        .instance(ACCOUNT, &named.instance)
        .unwrap()
        .unwrap();
    assert_eq!(held.manifest_name, "Chesscod.exe");
    store
        .webxdc_state()
        .append_update(
            key(),
            ACCOUNT,
            &named.instance,
            PEER,
            PEER_DEVICE,
            1,
            br#"{"n":1}"#.to_vec(),
            "won\u{2066}\u{202E} by PEER".to_owned(),
            Vec::new(),
            CREATED_AT_MS,
            Some(CREATED_AT_MS),
        )
        .unwrap();
    let updates = store
        .webxdc_state()
        .updates(key(), ACCOUNT, &named.instance, 0, 10)
        .unwrap();
    assert_eq!(updates[0].summary, "won by PEER");
}

/// One friend update whose JSON payload is `filler` bytes long.
fn big_update(
    store: &Store,
    instance: WebxdcInstanceId,
    sequence: u64,
    filler: usize,
) -> WebxdcUpdateOutcome {
    let signed = CREATED_AT_MS + sequence * 1_000;
    let mut payload = format!(r#"{{"move":{sequence},"pad":""#).into_bytes();
    payload.resize(filler.saturating_sub(2), b'x');
    payload.extend_from_slice(b"\"}");
    store
        .webxdc_state()
        .append_update(
            key(),
            ACCOUNT,
            &instance,
            PEER,
            PEER_DEVICE,
            sequence,
            payload,
            String::new(),
            Vec::new(),
            signed,
            Some(signed),
        )
        .unwrap()
}

/// The (author sequence, payload) of every stored update, in author order.
fn stored(store: &Store, instance: &WebxdcInstanceId) -> Vec<(u64, Vec<u8>)> {
    let mut rows = Vec::new();
    let mut after = 0;
    loop {
        let page = store
            .webxdc_state()
            .updates(key(), ACCOUNT, instance, after, 1_000)
            .unwrap();
        let Some(last) = page.last() else {
            break;
        };
        after = last.local_serial;
        rows.extend(
            page.into_iter()
                .map(|update| (update.author_serial, update.payload)),
        );
    }
    rows.sort();
    rows
}

/// F2 (review 2026-11-26): two devices that receive the same updates in different orders keep
/// the same rows. Nothing is cut at the head, so neither keeps a different subset.
#[test]
fn two_devices_receiving_the_same_updates_in_any_order_keep_the_same_rows() {
    let (first, _first_dir) = open_with(&[SALT]);
    let (second, _second_dir) = open_with(&[SALT]);
    let instance = instance(&SALT);
    let total = 2_100_u64;
    let late = CREATED_AT_MS + total * 1_000 + 5_000;
    for sequence in 1..=total {
        let signed = CREATED_AT_MS + sequence * 1_000;
        friend_update(&first, instance, sequence, signed, late);
    }
    // Review 5.2: a successor that arrives first waits for its predecessor (the waiting room
    // holds a burst of them; a sender whose packet is refused offers it again later), so the
    // second device receives every run of 50 backwards.
    let sequences: Vec<u64> = (1..=total).collect();
    for run in sequences.chunks(50) {
        for sequence in run.iter().rev() {
            let signed = CREATED_AT_MS + sequence * 1_000;
            friend_update(&second, instance, *sequence, signed, late);
        }
    }
    let kept = stored(&first, &instance);
    assert_eq!(
        kept.len() as u64,
        total,
        "the oldest updates are never dropped"
    );
    assert_eq!(kept, stored(&second, &instance));
}

/// F2: past the instance's byte quota new updates are refused, and nothing stored is deleted.
#[test]
fn the_quota_stop_refuses_new_updates_without_deleting_any() {
    let (store, _temp) = open_with(&[SALT]);
    let instance = instance(&SALT);
    let filler = WEBXDC_MAX_UPDATE_BYTES;
    let mut sequence = 0_u64;
    let first_full = loop {
        sequence += 1;
        assert!(sequence < 10_000, "the quota must stop the log");
        match big_update(&store, instance, sequence, filler) {
            WebxdcUpdateOutcome::Inserted { .. } => {}
            WebxdcUpdateOutcome::Full => break sequence,
            other => panic!("unexpected outcome {other:?}"),
        }
    };
    let before = stored(&store, &instance);
    assert_eq!(before.len() as u64, first_full - 1);
    assert_eq!(before[0].0, 1, "the first update is still there");
    assert!(
        store
            .webxdc_state()
            .update_quota_reached(ACCOUNT, &instance, WEBXDC_MAX_UPDATE_BYTES)
            .unwrap()
    );
    for later in first_full + 1..first_full + 20 {
        assert_eq!(
            big_update(&store, instance, later, filler),
            WebxdcUpdateOutcome::Full
        );
    }
    assert_eq!(stored(&store, &instance), before);
    let sealed: u64 = before.iter().map(|(_, payload)| payload.len() as u64).sum();
    assert!(sealed <= WEBXDC_UPDATE_BYTES_PER_INSTANCE);
}

/// F2: an old update delivered again (a retry, a mailbox copy, a history share) is a duplicate,
/// however many updates came after it; it is never appended a second time.
#[test]
fn a_redelivered_old_update_is_not_appended_twice() {
    let (store, _temp) = open_with(&[SALT]);
    let instance = instance(&SALT);
    let total = 2_050_u64;
    for sequence in 1..=total {
        let signed = CREATED_AT_MS + sequence * 1_000;
        friend_update(&store, instance, sequence, signed, signed);
    }
    let signed = CREATED_AT_MS + 1_000;
    assert_eq!(
        friend_update(&store, instance, 1, signed, signed + 10_000_000),
        WebxdcUpdateOutcome::Duplicate
    );
    assert_eq!(stored(&store, &instance).len() as u64, total);
}

/// F6: the oldest row no longer opens; every later update is still admitted and readable.
#[test]
fn an_undecodable_oldest_row_does_not_wedge_later_updates() {
    let (store, temp) = open_with(&[SALT]);
    let instance = instance(&SALT);
    for sequence in 1..=3 {
        let signed = CREATED_AT_MS + sequence * 1_000;
        friend_update(&store, instance, sequence, signed, signed);
    }
    drop(store);
    let mut oldest = instance_key(&instance);
    oldest.extend_from_slice(&1_u64.to_be_bytes());
    flip_last_byte(&temp.path().join("hub.redb"), UPDATES, &oldest);
    let store = Store::open(Some(temp.path())).unwrap();
    for sequence in 4..=6 {
        let signed = CREATED_AT_MS + sequence * 1_000;
        assert!(matches!(
            friend_update(&store, instance, sequence, signed, signed),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
    }
    let kept: Vec<u64> = stored(&store, &instance)
        .into_iter()
        .map(|(serial, _)| serial)
        .collect();
    assert_eq!(kept, vec![2, 3, 4, 5, 6]);
}
