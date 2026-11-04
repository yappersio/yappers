//! Every slot-owned operation rechecks revocation after an existing connection's Auth.

use super::{fixture::*, work_isolation::acknowledge};
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    inbox::{Get, Pending},
    records::{RecordHead, RecordKind},
};

fn own_put(f: &Fixture, id: u8) -> Put {
    let mut copy = f.copy(id, SizeClass::KIB_1);
    let mut header = copy.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes([0; 16]);
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    let mut request = Put {
        copy: CanonicalBytes::from_value(&copy).unwrap(),
        signature: zero(),
        ext: Default::default(),
    };
    request.signature = f.keys[0]
        .sign_command(
            f.session.binding().exporter(),
            &[id; 16],
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    request
}

fn own_status(f: &Fixture, id: u8, copy: u8) -> Status {
    let mut request = Status {
        grant_id: GrantId::from_bytes([0; 16]),
        ids: BoundedVec::new(vec![CopyId::from_bytes([copy; 32])]).unwrap(),
        signature: zero(),
        ext: Default::default(),
    };
    request.signature = f.keys[0]
        .sign_command(
            f.session.binding().exporter(),
            &[id; 16],
            FrameKind::STATUS.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    request
}

fn publication(f: &Fixture) -> RecordPut {
    let page = vec![137; 49];
    let head = f.keys[0]
        .sign_record_head(
            f.roster.store_id,
            f.roster.allocation,
            RecordHead {
                kind: RecordKind::RECOVERY,
                revision: 1,
                record_id: [137; 32],
                page_count: 1,
                total_bytes: u32::try_from(page.len()).unwrap(),
                digest: hub_crypto::mailbox::record_digest([page.as_slice()]).unwrap(),
                plaintext_hash: [138; 32],
                publisher_slot: f.slots[0],
                expected_current: None,
                signature: zero(),
                ext: Default::default(),
            },
        )
        .unwrap();
    RecordPut {
        head: CanonicalBytes::from_value(&head).unwrap(),
        page_index: 0,
        page: BoundedBytes::new(page).unwrap(),
        retire_previous_day: 0,
        ext: Default::default(),
    }
}

async fn refused<Q: CanonicalBody>(f: &Fixture, kind: FrameKind, id: u8, request: &Q) {
    let response = raw(&f.session, kind, id, request).await;
    assert_eq!(response.kind, FrameKind::ERROR);
    let error: ErrorReply = decode_canonical_body(response.payload.as_slice()).unwrap();
    assert_eq!(
        error.code,
        ErrorCode::AUTH_FAILED,
        "operation {}",
        kind.code()
    );
}

#[tokio::test]
async fn revoked_authenticated_slot_loses_get_ack_own_put_status_push_and_record_put() {
    let f = Fixture::with_push(43, true).await;
    let other = connect(
        &f.network,
        f.service
            .shared
            .store()
            .unwrap()
            .config()
            .endpoint_key
            .into_bytes(),
        97,
    )
    .await;
    f.authenticate(&other, 1, 130).await;
    let _: PutReply = call(&f.session, FrameKind::PUT, 131, &f.put(131)).await;
    let _: PutReply = call(&f.session, FrameKind::PUT, 132, &own_put(&f, 132)).await;
    let before: StatusReply = call(
        &f.session,
        FrameKind::STATUS,
        133,
        &own_status(&f, 133, 132),
    )
    .await;
    assert_eq!(before.states.as_slice(), &[StatusState::COMMITTED]);
    let record = publication(&f);
    let _: RecordPutReply = call(&f.session, FrameKind::RECORD_PUT, 134, &record).await;
    let push = PushSet {
        decision_version: 1,
        registration: None,
        ext: Default::default(),
    };
    let before: PushWakeReply = call(&f.session, FrameKind::PUSH_SET, 135, &push).await;
    assert_eq!(before.state, PushState::ACCEPTED);
    let get = Get {
        ids: BoundedVec::new(vec![CopyId::from_bytes([131; 32])]).unwrap(),
        byte_budget: 4096,
        ext: Default::default(),
    };
    let before: GetReply = call(&f.session, FrameKind::GET, 136, &get).await;
    assert_eq!(before.state, GetState::BODY);

    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .as_slice()
            .iter()
            .filter(|slot| slot.decode().unwrap().slot != f.slots[0])
            .cloned()
            .collect(),
    )
    .unwrap();
    let control = f.control(roster, FrameKind::SLOT_SET, 137, 1, &other);
    let _: ControlReply = call(&other, FrameKind::SLOT_SET, 137, &control).await;

    refused(&f, FrameKind::GET, 138, &get).await;
    refused(&f, FrameKind::ACK, 139, &acknowledge(131)).await;
    refused(&f, FrameKind::PUT, 140, &own_put(&f, 140)).await;
    refused(&f, FrameKind::STATUS, 141, &own_status(&f, 141, 132)).await;
    refused(&f, FrameKind::PUSH_SET, 142, &push).await;
    // An exact already-committed page retry must still check the revoked actor.
    refused(&f, FrameKind::RECORD_PUT, 143, &record).await;

    let retained: GetReply = call(&other, FrameKind::GET, 144, &get).await;
    assert_eq!(retained.state, GetState::BODY);
    let retained: RecordGetReply = call(
        &other,
        FrameKind::RECORD_GET,
        145,
        &RecordGet {
            kind: RecordKind::RECOVERY,
            record_id: None,
            page_index: 0,
            read_proof: None,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(retained.page.as_slice(), record.page.as_slice());
    let _: PendingReply = call(
        &other,
        FrameKind::PENDING,
        146,
        &Pending {
            after_seq: 0,
            limit: 64,
            ext: Default::default(),
        },
    )
    .await;
    f.close().await;
}
