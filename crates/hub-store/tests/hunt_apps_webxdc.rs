//! Hunt lane `apps` (2026-11-21): the mini app (webxdc) update store findings
//! HUNT-apps-1 to 5 and 9, each a test that failed before its fix.

use hub_core::{
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    webxdc::{
        DirectMessageAppUpdate, WEBXDC_MAX_UPDATE_BYTES, WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE,
        WebxdcInstanceId, WebxdcSalt, channel_instance_id, dm_instance_id,
    },
};
use hub_store::{
    Store, WebxdcBundleRef, WebxdcInstance, WebxdcLaneUpdate, WebxdcPlace, WebxdcUpdateOutcome,
};
use redb::{ReadableTable, TableDefinition};

const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);
const PEER: AccountId = AccountId::from_bytes([8; 32]);
const PEER_DEVICE: DeviceId = DeviceId::from_bytes([9; 32]);
/// A device of `ACCOUNT` that writes past its share.
const FLOODER_DEVICE: DeviceId = DeviceId::from_bytes([0x0a; 32]);
/// Another device of `ACCOUNT`.
const OWN_DEVICE: DeviceId = DeviceId::from_bytes([0x0b; 32]);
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

/// A JSON payload exactly `filler` bytes long (at least the 22 bytes its frame takes).
fn padded(sequence: u64, filler: usize) -> Vec<u8> {
    let mut payload = format!(r#"{{"move":{sequence},"pad":""#).into_bytes();
    payload.resize(filler.saturating_sub(2), b'x');
    payload.extend_from_slice(b"\"}");
    payload
}

/// One friend update whose JSON payload is `filler` bytes long.
fn big_update(
    store: &Store,
    instance: WebxdcInstanceId,
    sequence: u64,
    filler: usize,
) -> WebxdcUpdateOutcome {
    let signed = CREATED_AT_MS + sequence * 1_000;
    let payload = padded(sequence, filler);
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

/// One update of this account's own device `device`, as a sibling's copy or this device's own
/// write lands: never paced, its JSON payload `filler` bytes long.
fn own_update(
    store: &Store,
    instance: WebxdcInstanceId,
    device: DeviceId,
    sequence: u64,
    filler: usize,
) -> WebxdcUpdateOutcome {
    store
        .webxdc_state()
        .append_update(
            key(),
            ACCOUNT,
            &instance,
            ACCOUNT,
            device,
            sequence,
            padded(sequence, filler),
            String::new(),
            Vec::new(),
            CREATED_AT_MS + sequence,
            None,
        )
        .unwrap()
}

/// What an update with an empty summary and causal set counts against its author's share.
fn charge(payload_bytes: usize) -> u64 {
    payload_bytes as u64 + 64
}

/// YI-2: one author device past its share is refused, nothing it stored is deleted, and the
/// host says this device is full; every other author, the friend and this account's other
/// devices, is still admitted. The old instance-wide quota refused them all.
#[test]
fn a_device_past_its_share_never_fills_the_app_for_anyone_else() {
    let (store, _temp) = open_with(&[SALT]);
    let instance = instance(&SALT);
    let filler = WEBXDC_MAX_UPDATE_BYTES;
    let state = store.webxdc_state();
    assert!(
        state
            .own_share(ACCOUNT, &instance, FLOODER_DEVICE)
            .unwrap()
            .admits(filler, false)
    );
    let mut sequence = 0_u64;
    let first_full = loop {
        sequence += 1;
        assert!(sequence < 10_000, "the share must stop the device");
        match own_update(&store, instance, FLOODER_DEVICE, sequence, filler) {
            WebxdcUpdateOutcome::Inserted { .. } => {}
            WebxdcUpdateOutcome::Full => break sequence,
            other => panic!("unexpected outcome {other:?}"),
        }
    };
    assert_eq!(
        first_full - 1,
        WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE / charge(filler),
        "the share is counted on the signed body"
    );
    let before = stored(&store, &instance);
    assert_eq!(before.len() as u64, first_full - 1);
    assert_eq!(before[0].0, 1, "the first update is still there");
    assert!(
        !state
            .own_share(ACCOUNT, &instance, FLOODER_DEVICE)
            .unwrap()
            .admits(filler, false),
        "this device is full"
    );
    assert!(
        state
            .own_share(ACCOUNT, &instance, OWN_DEVICE)
            .unwrap()
            .admits(filler, false),
        "another device of this account is not"
    );
    for later in first_full + 1..first_full + 20 {
        assert_eq!(
            own_update(&store, instance, FLOODER_DEVICE, later, 100),
            WebxdcUpdateOutcome::Full,
            "past its edge even a small update of the full device stays out"
        );
    }
    assert_eq!(stored(&store, &instance), before);
    for sequence in 1..=3 {
        assert!(
            matches!(
                big_update(&store, instance, sequence, filler),
                WebxdcUpdateOutcome::Inserted { .. }
            ),
            "the friend is still admitted"
        );
        assert!(
            matches!(
                own_update(&store, instance, OWN_DEVICE, sequence, filler),
                WebxdcUpdateOutcome::Inserted { .. }
            ),
            "this account's other device is still admitted"
        );
    }
}

/// The (author account, author device, author sequence) of every stored update, sorted.
fn held(store: &Store, instance: &WebxdcInstanceId) -> Vec<(AccountId, DeviceId, u64)> {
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
        for update in page {
            rows.push((
                update.author_account,
                update.author_device,
                update.author_serial,
            ));
        }
    }
    rows.sort();
    rows
}

/// A group channel's app instance this account holds; its updates are lane objects, which
/// may arrive in any order.
fn channel_record() -> WebxdcInstance {
    let room_id = RoomId::from_bytes([0x21; 32]);
    let channel_id = RoomChannelId::from_bytes([0x22; 32]);
    let mut channel = record(SALT, 0x30);
    channel.instance = channel_instance_id(room_id, channel_id, PEER, &SALT);
    channel.place = WebxdcPlace::Channel {
        room_id,
        channel_id,
        create_operation_id: RoomOperationId::from_bytes([0x23; 32]),
        bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
    };
    channel
}

fn lane_update(
    instance: WebxdcInstanceId,
    author_account: AccountId,
    author_device: DeviceId,
    sequence: u64,
    filler: usize,
) -> WebxdcLaneUpdate {
    let payload = padded(sequence, filler);
    let body =
        DirectMessageAppUpdate::encode(instance, sequence, &payload, "", Vec::new(), 0).unwrap();
    WebxdcLaneUpdate {
        author_account,
        author_device,
        update: hub_core::codec::decode_canonical_body(&body).unwrap(),
        signed_at_ms: CREATED_AT_MS + sequence,
    }
}

/// YI-2: two devices receive the same lane updates of a flooding author device (more than its
/// share, mostly the largest, every seventh small) and a few of an honest member, in two
/// different orders: ascending, and shuffled across both authors. Both keep the same rows: the
/// flooder's longest fitting prefix in sequence order, and every honest update. The old
/// instance-wide quota kept whatever arrived first and refused the honest member once full.
#[test]
fn two_devices_keep_the_same_share_whatever_order_the_updates_arrive_in() {
    const FLOODER: AccountId = AccountId::from_bytes([0x41; 32]);
    const HONEST: AccountId = AccountId::from_bytes([0x42; 32]);
    const HONEST_DEVICE: DeviceId = DeviceId::from_bytes([0x43; 32]);
    let record = channel_record();
    let instance = record.instance;
    let size = |sequence: u64| {
        if sequence.is_multiple_of(7) {
            100
        } else {
            WEBXDC_MAX_UPDATE_BYTES
        }
    };
    let flooded = 2_500_u64;
    let mut updates: Vec<WebxdcLaneUpdate> = (1..=flooded)
        .map(|sequence| lane_update(instance, FLOODER, FLOODER_DEVICE, sequence, size(sequence)))
        .collect();
    updates
        .extend((1..=5).map(|sequence| lane_update(instance, HONEST, HONEST_DEVICE, sequence, 50)));
    let shuffled: Vec<WebxdcLaneUpdate> = (0..updates.len())
        .map(|index| updates[index * 7_919 % updates.len()].clone())
        .collect();
    let mut kept = Vec::new();
    for order in [updates, shuffled] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        assert!(
            store
                .webxdc_state()
                .insert_instance(key(), &record)
                .unwrap()
        );
        for batch in order.chunks(500) {
            store
                .webxdc_state()
                .apply_lane_updates(key(), ACCOUNT, &instance, batch)
                .unwrap();
        }
        kept.push(held(&store, &instance));
    }
    assert_eq!(kept[0], kept[1], "both devices keep the same rows");
    let flooder: Vec<u64> = kept[0]
        .iter()
        .filter(|row| row.0 == FLOODER)
        .map(|row| row.2)
        .collect();
    let prefix = flooder.len() as u64;
    assert!(prefix < flooded, "the flooder is stopped at its share");
    assert_eq!(
        flooder,
        (1..=prefix).collect::<Vec<_>>(),
        "a prefix in sequence order"
    );
    let charged: u64 = (1..=prefix).map(|sequence| charge(size(sequence))).sum();
    assert!(charged <= WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE);
    assert!(
        charged + charge(size(prefix + 1)) > WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE,
        "the longest prefix that fits"
    );
    assert_eq!(
        kept[0].iter().filter(|row| row.0 == HONEST).count(),
        5,
        "the honest member is admitted"
    );
}

/// The operation id of a purge the tests here apply.
const PURGE: RoomOperationId = RoomOperationId::from_bytes([0x51; 32]);

/// YI-2 moderation: purging one author removes its rows signed within the purge window (all
/// its devices) and leaves the rest; the window is kept as the purge's marker, so an update of
/// that author signed within it is refused, one signed after it admitted; lifting the marker
/// judges the author's updates again.
#[test]
fn purging_an_author_removes_its_window_and_refuses_it_until_lifted() {
    let (store, _temp) = open_with(&[SALT]);
    let instance = instance(&SALT);
    let arrived = CREATED_AT_MS + 10_000;
    for sequence in 1..=3 {
        let signed = CREATED_AT_MS + sequence * 1_000;
        friend_update(&store, instance, sequence, signed, arrived);
    }
    for sequence in 1..=2 {
        own_update(&store, instance, OWN_DEVICE, sequence, 100);
    }
    let state = store.webxdc_state();
    let (since, cutoff) = (CREATED_AT_MS, CREATED_AT_MS + 2_000);
    let purge = [(PEER, PURGE, since, cutoff)];
    assert!(
        state
            .follow_author_purges(key(), ACCOUNT, &instance, &[], &purge, [1; 32])
            .unwrap()
    );
    // The app queued the log again.
    state
        .author_purges_requeued(ACCOUNT, &instance, [1; 32])
        .unwrap();
    assert_eq!(
        held(&store, &instance),
        vec![
            (ACCOUNT, OWN_DEVICE, 1),
            (ACCOUNT, OWN_DEVICE, 2),
            (PEER, PEER_DEVICE, 3)
        ]
    );
    assert_eq!(
        state.author_purges(ACCOUNT, &instance).unwrap(),
        vec![(PEER, PURGE, since, cutoff)]
    );
    assert!(
        !state
            .follow_author_purges(key(), ACCOUNT, &instance, &[], &purge, [2; 32])
            .unwrap()
    );
    // Backdated into the window: refused, whatever the share says.
    assert_eq!(
        friend_update(&store, instance, 4, CREATED_AT_MS + 1_500, arrived),
        WebxdcUpdateOutcome::Purged
    );
    assert!(matches!(
        friend_update(&store, instance, 5, CREATED_AT_MS + 5_000, arrived),
        WebxdcUpdateOutcome::Inserted { .. }
    ));
    assert!(
        state
            .follow_author_purges(key(), ACCOUNT, &instance, &[(PEER, PURGE)], &[], [3; 32])
            .unwrap()
    );
    assert!(state.author_purges(ACCOUNT, &instance).unwrap().is_empty());
    assert_eq!(held(&store, &instance).len(), 4);
}

/// Review (YI-2): markers and the fingerprint they follow change in one write. An instance this
/// device does not hold records nothing (a rebuilt instance is never taken as following purges
/// it holds no marker of); a purge that removes nothing asks for no requeue; one that removes
/// an update, or a lifted marker, does.
#[test]
fn purge_markers_and_their_fingerprint_change_in_one_write() {
    let (store, _temp) = open_with(&[SALT]);
    let missing = instance(&OTHER_SALT);
    let instance = instance(&SALT);
    let state = store.webxdc_state();
    assert!(
        !state
            .follow_author_purges(
                key(),
                ACCOUNT,
                &missing,
                &[],
                &[(PEER, PURGE, 0, 1)],
                [7; 32]
            )
            .unwrap()
    );
    assert!(
        !state
            .author_purges_follow(ACCOUNT, &missing, &[7; 32])
            .unwrap()
    );
    let arrived = CREATED_AT_MS + 10_000;
    friend_update(&store, instance, 1, CREATED_AT_MS + 1_000, arrived);
    // A window before the update touches nothing.
    assert!(
        !state
            .follow_author_purges(
                key(),
                ACCOUNT,
                &instance,
                &[],
                &[(PEER, PURGE, 0, 10)],
                [8; 32]
            )
            .unwrap()
    );
    assert!(
        state
            .author_purges_follow(ACCOUNT, &instance, &[8; 32])
            .unwrap()
    );
    const SECOND: RoomOperationId = RoomOperationId::from_bytes([0x52; 32]);
    assert!(
        state
            .follow_author_purges(
                key(),
                ACCOUNT,
                &instance,
                &[],
                &[(PEER, SECOND, CREATED_AT_MS, CREATED_AT_MS + 2_000)],
                [9; 32],
            )
            .unwrap(),
        "a purge that removed an update requeues"
    );
    assert!(
        state
            .follow_author_purges(key(), ACCOUNT, &instance, &[(PEER, SECOND)], &[], [10; 32])
            .unwrap(),
        "a lifted marker requeues"
    );
    // Review: the requeue stays owed until it is done, so a crash or error between the
    // markers' write and the requeue requeues on the next pass, whose markers changed nothing.
    assert!(
        !state
            .author_purges_follow(ACCOUNT, &instance, &[10; 32])
            .unwrap()
    );
    assert!(
        state
            .follow_author_purges(key(), ACCOUNT, &instance, &[], &[], [10; 32])
            .unwrap(),
        "an owed requeue is asked for again"
    );
    state
        .author_purges_requeued(ACCOUNT, &instance, [10; 32])
        .unwrap();
    assert!(
        state
            .author_purges_follow(ACCOUNT, &instance, &[10; 32])
            .unwrap()
    );
}

/// Hostile review of YI-2: two devices hold the same purge of a flooding author, one before
/// its updates and one after it filled the author's share. The second forgets the share's edge
/// with the purge, so once the author's updates are delivered again (the app queues the log
/// after a new purge) both keep the same rows: what the purge spared, then the longest prefix
/// that fits the share the purge freed. With the edge kept, the second refused every update
/// past the old edge forever.
#[test]
fn a_purge_before_or_after_the_updates_keeps_the_same_rows() {
    const FLOODER: AccountId = AccountId::from_bytes([0x44; 32]);
    let record = channel_record();
    let instance = record.instance;
    let updates: Vec<WebxdcLaneUpdate> = (1..=2_200)
        .map(|sequence| {
            lane_update(
                instance,
                FLOODER,
                FLOODER_DEVICE,
                sequence,
                WEBXDC_MAX_UPDATE_BYTES,
            )
        })
        .collect();
    // The flooder's first hundred updates.
    let (since, cutoff) = (CREATED_AT_MS + 1, CREATED_AT_MS + 100);
    let deliver = |store: &Store| {
        for batch in updates.chunks(500) {
            store
                .webxdc_state()
                .apply_lane_updates(key(), ACCOUNT, &instance, batch)
                .unwrap();
        }
    };
    let mut kept = Vec::new();
    for purge_first in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        assert!(state.insert_instance(key(), &record).unwrap());
        if purge_first {
            state
                .follow_author_purges(
                    key(),
                    ACCOUNT,
                    &instance,
                    &[],
                    &[(FLOODER, PURGE, since, cutoff)],
                    [1; 32],
                )
                .unwrap();
            deliver(&store);
        } else {
            deliver(&store);
            assert!(
                state
                    .follow_author_purges(
                        key(),
                        ACCOUNT,
                        &instance,
                        &[],
                        &[(FLOODER, PURGE, since, cutoff)],
                        [1; 32],
                    )
                    .unwrap()
            );
            deliver(&store);
        }
        kept.push(held(&store, &instance));
    }
    assert_eq!(kept[0], kept[1], "both devices keep the same rows");
    let sequences: Vec<u64> = kept[0].iter().map(|row| row.2).collect();
    let last = *sequences.last().unwrap();
    assert_eq!(sequences, (101..=last).collect::<Vec<_>>());
    assert!(last < 2_200, "the share still stops the flooder");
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
