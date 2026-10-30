use super::session::{offer_changes, receive_stored, session_context};
use super::*;
use crate::{InitialVaultProtector, UnlockedLocalDevice};
use hub_core::bounded::BoundedString;
use hub_crypto::VaultPassword;
use std::sync::Arc;
struct Account {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    device: UnlockedLocalDevice,
    id: AccountId,
}
impl Account {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = VaultPassword::new("report-test");
        let created = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let id = created.account().identity().account_id();
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        Self {
            _dir: dir,
            app,
            device,
            id,
        }
    }
    fn device(&self) -> &DeviceKeyBundle {
        self.device.signing_device()
    }
}
fn eventually(mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "reporting work stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
fn exchange(from: &Account, to: &Account, room: RoomId) {
    let operations =
        authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room)).unwrap();
    let result = to
        .app
        .scoped_rooms()
        .import_operations(room, operations, vec![])
        .unwrap();
    assert!(result.rejected.is_empty(), "{result:?}");
}
fn joined(owner: &Account, member: &Account) -> RoomId {
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Reports", 1000)
        .unwrap()
        .room_id;
    join(owner, member, room, 1010);
    room
}
fn join(owner: &Account, member: &Account, room: RoomId, at: u64) {
    for (a, b) in [(owner, member), (member, owner)] {
        a.app.scoped_rooms().register_account_authority(
            b.app.scoped_rooms().local_account_authority(room).unwrap(),
        );
    }
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.id, at)
        .unwrap();
    exchange(owner, member, room);
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, at + 10)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, at + 20)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], vec![])
        .unwrap();
    exchange(owner, member, room);
}
fn statement(author: &Account, room: RoomId, target: AccountId) -> ReportStatement {
    ReportStatement {
        version: WireVersion::new(),
        room_id: room,
        reporter: author.id,
        device_id: author.device().device_id(),
        device_generation: author.device().generation(),
        author_manifest_id: author
            .app
            .scoped_rooms()
            .resolve_authority(room, author.id)
            .unwrap()
            .current_manifest()
            .manifest_id,
        nonce: [1; 16],
        created_at_ms: 1100,
        target_kind: 2,
        target_account: Some(target),
        channel_id: None,
        message_id: None,
        reason: 2,
        note: BoundedString::new("private evidence".into()).unwrap(),
        evidence: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}

type Frames = tokio::sync::mpsc::UnboundedReceiver<crate::scoped_room::writer::QueuedFrame>;
fn moderators() -> (Account, Account, RoomId) {
    let owner = Account::new();
    let member = Account::new();
    let room = joined(&owner, &member);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, member.id, 1050)
        .unwrap();
    exchange(&owner, &member, room);
    (owner, member, room)
}
fn signed_report(author: &Account, room: RoomId, nonce: u64, at: u64) -> SignedReport {
    let mut s = statement(author, room, AccountId::from_bytes([99; 32]));
    s.nonce[..8].copy_from_slice(&nonce.to_be_bytes());
    s.created_at_ms = at;
    author.device().sign_space_report(s).unwrap()
}
fn signed_status(
    author: &Account,
    room: RoomId,
    id: ReportId,
    decision: ReportDecision,
    at: u64,
) -> ReportStatusBytes {
    ReportStatusBytes::from_value(
        &author
            .device()
            .sign_space_report_status(ReportStatusStatement {
                version: WireVersion::new(),
                room_id: room,
                report_id: id,
                moderator: author.id,
                device_id: author.device().device_id(),
                device_generation: author.device().generation(),
                author_manifest_id: author
                    .app
                    .scoped_rooms()
                    .resolve_authority(room, author.id)
                    .unwrap()
                    .current_manifest()
                    .manifest_id,
                decision,
                created_at_ms: at,
                ext: Default::default(),
            })
            .unwrap(),
    )
    .unwrap()
}
fn submit(author: &Account, room: RoomId, nonce: u64, at: u64) -> ReportId {
    let s = signed_report(author, room, nonce, at)
        .statement
        .decode()
        .unwrap();
    author
        .app
        .scoped_rooms()
        .submit_report(author.device(), s, at)
        .unwrap()
}
fn access(queue: &WriterQueue, local: &Account, peer: &Account, room: RoomId) {
    session_context(&local.app.scoped_rooms(), room, peer.id, queue).unwrap();
}
fn deliver(
    to: &Account,
    from: &Account,
    room: RoomId,
    queue: &WriterQueue,
    frame: RoomScopedFrame,
    at: u64,
) {
    let bytes = hub_core::codec::encode_canonical_body(&frame).unwrap();
    let frame: RoomScopedFrame = hub_core::codec::decode_canonical_body(&bytes).unwrap();
    assert!(queue.reports().accepts(&frame.kind));
    assert!(
        queue.reports().charge(bytes.len()),
        "legal report traffic exceeded its allowance"
    );
    receive_stored(&to.app, room, from.id, queue, frame.kind, at).unwrap();
}
fn forward(
    frames: &mut Frames,
    to: &Account,
    from: &Account,
    room: RoomId,
    queue: &WriterQueue,
    at: u64,
) -> usize {
    let mut count = 0;
    while let Ok(frame) = frames.try_recv() {
        deliver(to, from, room, queue, frame.frame, at);
        count += 1;
    }
    count
}

mod admission;
mod bounds;
mod convergence;
mod decisions;
mod exchange;
mod receipts;
mod retry;
mod visibility;
