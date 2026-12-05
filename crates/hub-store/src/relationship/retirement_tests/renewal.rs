//! A stranger's renewals restart its pending pair at the latest request: the recipient's rows,
//! events and saved bytes stay flat however often it renews, and the pace drops the excess.
use super::*;
use crate::relationship::request_nodes::{MIN_RENEWAL_INTERVAL_MS, descriptor, rows};
use hub_core::mailbox::request::RequestPlain;
use hub_viewbase::RelationshipDocument;

/// A signed creation time whose canonical encoding keeps one length across every renewal here.
const START: u64 = 1_900_000_000_000;

fn renewal(f: &Fixture, index: u16, created_at: u64) -> RequestPlain {
    let mut request = current_node::request(f, 1);
    request.request_id = [0; 16];
    request.request_id[..2].copy_from_slice(&index.to_be_bytes());
    request.request_id[15] = 1;
    request.created_at = created_at;
    f.device.sign_mailbox_request(request).unwrap()
}

fn open(f: &Fixture) -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    f.persist_account_view_evidence(&store, true);
    store
        .peer_governance()
        .merge_verified_closure(f.peer, f.account(), f.sender_governance.as_slice())
        .unwrap();
    (temp, store)
}

/// The stored document and its records, and the pair's request rows.
fn stored(
    store: &Store,
    f: &Fixture,
) -> (
    crate::RelationshipDocumentSnapshot,
    Vec<RelationshipDocumentRecord>,
    usize,
) {
    let descriptor = descriptor(f.peer, f.account()).unwrap();
    let snapshot = store
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .unwrap();
    let records = RelationshipDocument::load(descriptor.id_body, &snapshot.bytes)
        .unwrap()
        .records()
        .unwrap();
    let read = store.database().begin_read().unwrap();
    let rows = rows::records(
        f.peer,
        f.account(),
        &read
            .open_table(crate::schema::RELATIONSHIP_REQUEST_NODES)
            .unwrap(),
    )
    .unwrap()
    .len();
    (snapshot, records, rows)
}

fn record(request: &RequestPlain) -> RelationshipDocumentRecord {
    RelationshipDocumentRecord::mailbox_request(request).unwrap()
}

#[test]
fn a_thousand_renewals_leave_the_recipients_storage_flat() {
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let first = renewal(&f, 0, START);
    current_node::publish(&store, &f, &first, false);
    let usage = store.relationships().usage(f.peer).unwrap();
    let (snapshot, _, _) = stored(&store, &f);
    let mut latest = first.clone();
    for index in 1..=1_000_u16 {
        latest = renewal(
            &f,
            index,
            START + u64::from(index) * MIN_RENEWAL_INTERVAL_MS,
        );
        current_node::publish(&store, &f, &latest, false);
    }
    assert_eq!(
        store.relationships().usage(f.peer).unwrap(),
        usage,
        "events, bytes, records, saved bytes and reservations stay exactly flat"
    );
    let (after, records, rows) = stored(&store, &f);
    assert_eq!(
        records,
        vec![record(&latest)],
        "only the latest request is held"
    );
    assert_eq!(rows, 1);
    assert_eq!(after.heads.len(), 1);
    assert_eq!(after.bytes.len(), snapshot.bytes.len());
    let first_node =
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(&first).unwrap();
    assert!(
        store
            .relationships()
            .requested_node(f.peer, f.account(), first_node)
            .unwrap()
            .is_none(),
        "the replaced request's row is gone"
    );
}

#[test]
fn the_pace_holds_early_renewals_and_the_restart_drops_stale_ones() {
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let first = renewal(&f, 0, START);
    current_node::publish(&store, &f, &first, false);
    let usage = store.relationships().usage(f.peer).unwrap();
    let (snapshot, _, _) = stored(&store, &f);
    let waits = |request: &RequestPlain, now: u64| {
        store
            .relationships()
            .renewal_waits(f.peer, request, now)
            .unwrap()
    };
    // A newer renewal waits until the interval since the pending request has passed.
    let early = renewal(&f, 1, START + 60_000);
    assert!(waits(&early, START + 60_000));
    assert!(waits(&early, START + MIN_RENEWAL_INTERVAL_MS - 1));
    assert!(!waits(&early, START + MIN_RENEWAL_INTERVAL_MS));
    // An older one never waits: the restart keeps the pending request and adds no row.
    for (index, created_at) in [(2, START - 60 * 60 * 1000), (3, START - 1)] {
        let stale = renewal(&f, index, created_at);
        assert!(!waits(&stale, START + 1));
        let write = crate::durable_write(&store.database()).unwrap();
        crate::relationship::request_nodes::publish_in_write(&write, f.peer, &stale).unwrap();
        write.commit().unwrap();
        let (now, records, rows) = stored(&store, &f);
        assert_eq!(now, snapshot, "stale request {index} is dropped");
        assert_eq!(records, vec![record(&first)]);
        assert_eq!(rows, 1);
        assert_eq!(store.relationships().usage(f.peer).unwrap(), usage);
    }
    // Once it may, the waiting renewal replaces the pending request at flat storage.
    current_node::publish(&store, &f, &early, false);
    let (_, records, rows) = stored(&store, &f);
    assert_eq!(records, vec![record(&early)]);
    assert_eq!(rows, 1);
    assert_eq!(store.relationships().usage(f.peer).unwrap(), usage);
    // The replaced request arriving again is stale: it never comes back.
    assert!(!waits(&first, START + 1));
    let write = crate::durable_write(&store.database()).unwrap();
    crate::relationship::request_nodes::publish_in_write(&write, f.peer, &first).unwrap();
    write.commit().unwrap();
    assert_eq!(stored(&store, &f).1, vec![record(&early)]);
}

/// Forgetting a stranger's pair again and again keeps the store's invariants: the document
/// rows and the materialized count move together, and nothing is left behind each time.
#[test]
fn forgetting_many_stranger_pairs_keeps_the_audit_invariant() {
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let baseline = store.relationships().usage(f.peer).unwrap();
    for index in 0..5_u16 {
        let request = renewal(
            &f,
            index,
            START + u64::from(index) * MIN_RENEWAL_INTERVAL_MS,
        );
        current_node::publish(&store, &f, &request, false);
        assert!(
            store
                .relationships()
                .forget_stranger_pair(f.peer, f.account())
                .unwrap()
        );
        crate::relationship::audit(&store.database()).unwrap();
        let usage = store.relationships().usage(f.peer).unwrap();
        assert_eq!(
            usage.peer_reservation_count,
            baseline.peer_reservation_count
        );
        assert_eq!(
            usage.materialized_document_count,
            baseline.materialized_document_count
        );
    }
}

/// A stranger may author lane events of its own while its request waits (a removal or a
/// withdrawal it sends); none takes the request out of the window, so expiry and eviction
/// still reach it. Only this account's own event answers it.
#[test]
fn a_strangers_own_lane_event_keeps_its_request_in_the_window() {
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let request = renewal(&f, 0, START);
    current_node::publish(&store, &f, &request, false);
    let waiting = |store: &Store| {
        store
            .relationships()
            .oldest_pending_inbound(f.peer, None, 16)
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.peer_account == f.account())
    };
    assert!(waiting(&store));
    let stranger_event = f.event(1, None, 7);
    store
        .relationships()
        .append_verified_lane(f.peer, &f.reduce(std::slice::from_ref(&stranger_event)))
        .unwrap();
    assert!(
        waiting(&store),
        "the stranger's own event keeps its arrival"
    );
    let accepted = f.decision_event(&stranger_event, 8);
    store
        .relationships()
        .append_verified_lane(f.peer, &f.reduce_decision(&accepted))
        .unwrap();
    assert!(!waiting(&store), "this account's own event answers it");
}

/// A stranger that sends its request and then a lane event of its own (a withdrawal or
/// removal) still leaves nothing behind once it is forgotten: no retired row, no document,
/// no lane event, no usage.
#[test]
fn a_strangers_own_lane_event_never_escapes_being_forgotten() {
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let baseline = store.relationships().usage(f.peer).unwrap();
    let request = renewal(&f, 0, START);
    current_node::publish(&store, &f, &request, false);
    let withdrawal = f.event(1, None, 7);
    store
        .relationships()
        .append_verified_lane(f.peer, &f.reduce(std::slice::from_ref(&withdrawal)))
        .unwrap();
    assert!(
        store
            .relationships()
            .is_stranger_pair(f.peer, f.account())
            .unwrap()
    );
    assert!(
        store
            .relationships()
            .forget_stranger_pair(f.peer, f.account())
            .unwrap()
    );
    let usage = store.relationships().usage(f.peer).unwrap();
    assert_eq!(
        usage.peer_reservation_count,
        baseline.peer_reservation_count
    );
    assert_eq!(
        usage.event_count, baseline.event_count,
        "no lane event stays"
    );
    assert_eq!(usage.event_bytes, baseline.event_bytes);
    assert!(
        store
            .documents()
            .get_relationship(&descriptor(f.peer, f.account()).unwrap())
            .unwrap()
            .is_none(),
        "no document stays"
    );
    crate::relationship::audit(&store.database()).unwrap();
}

/// Round-1 leftover 4C3: a lane reduction whose epoch has no index rows left (its events
/// already gone) is still the stranger's, and goes with the pair: nothing of the peer's lane
/// state outlives the forget.
#[test]
fn forgetting_a_stranger_drops_its_orphaned_epoch_reductions() {
    use redb::{ReadableDatabase, ReadableTable};
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let reductions = |store: &Store| {
        let read = store.database().begin_read().unwrap();
        let table = read
            .open_table(crate::schema::RELATIONSHIP_LANE_REDUCTION)
            .unwrap();
        table
            .iter()
            .unwrap()
            .map(|row| row.unwrap().0.value().to_vec())
            .collect::<Vec<_>>()
    };
    let before = reductions(&store);
    let request = renewal(&f, 0, START);
    current_node::publish(&store, &f, &request, false);
    let withdrawal = f.event(1, None, 7);
    store
        .relationships()
        .append_verified_lane(f.peer, &f.reduce(std::slice::from_ref(&withdrawal)))
        .unwrap();
    let added: Vec<Vec<u8>> = reductions(&store)
        .into_iter()
        .filter(|key| !before.contains(key))
        .collect();
    assert_eq!(added.len(), 1, "the stranger's event reduced one epoch");
    // An earlier epoch of the same lane whose events are already gone: only its reduction stays.
    {
        let write = crate::durable_write(&store.database()).unwrap();
        {
            let mut table = write
                .open_table(crate::schema::RELATIONSHIP_LANE_REDUCTION)
                .unwrap();
            let value = table
                .get(added[0].as_slice())
                .unwrap()
                .unwrap()
                .value()
                .to_vec();
            let mut orphan = added[0].clone();
            let epoch_at = orphan.len() - 4;
            let epoch = u32::from_be_bytes(orphan[epoch_at..].try_into().unwrap());
            orphan[epoch_at..].copy_from_slice(&(epoch + 1).to_be_bytes());
            table.insert(orphan.as_slice(), value.as_slice()).unwrap();
        }
        write.commit().unwrap();
    }
    assert!(
        store
            .relationships()
            .forget_stranger_pair(f.peer, f.account())
            .unwrap()
    );
    assert_eq!(
        reductions(&store),
        before,
        "no reduction of the stranger's lane stays, orphaned or not"
    );
}

/// REL-3: a pair that holds only a stranger's own lane event and no request of it (a decision
/// that slipped in with nothing asked) holds nothing of this account's either, so it is a
/// stranger's pair and is forgotten whole like any other.
#[test]
fn a_strangers_lane_event_with_no_request_is_forgotten_whole() {
    let f = Fixture::new();
    let (_temp, store) = open(&f);
    let baseline = store.relationships().usage(f.peer).unwrap();
    f.publish_staged_relationship(&store, 7);
    // The account view's commit closes the published marker's gate in the app; here the test
    // closes it, so the pair holds no publication in flight.
    store
        .relationships()
        .publication_gate_for_test(f.peer, f.account(), false)
        .unwrap();
    assert_eq!(
        store
            .relationships()
            .usage(f.peer)
            .unwrap()
            .peer_reservation_count,
        baseline.peer_reservation_count + 1
    );
    assert!(
        store
            .relationships()
            .is_stranger_pair(f.peer, f.account())
            .unwrap()
    );
    assert!(
        store
            .relationships()
            .forget_stranger_pair(f.peer, f.account())
            .unwrap(),
        "a pair with no request and nothing of this account's is forgotten"
    );
    let usage = store.relationships().usage(f.peer).unwrap();
    assert_eq!(
        usage.peer_reservation_count,
        baseline.peer_reservation_count
    );
    assert_eq!(usage.event_count, baseline.event_count);
    assert!(
        store
            .documents()
            .get_relationship(&descriptor(f.peer, f.account()).unwrap())
            .unwrap()
            .is_none()
    );
}
