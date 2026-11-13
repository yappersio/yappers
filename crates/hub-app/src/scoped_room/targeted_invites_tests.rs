//! Uses the index suite's real accounts and signed admissions: the T69
//! "Invites you sent" read of `super::super::targeted_invites`.
use super::*;
use crate::{ScopedRoleLook, ScopedRoomError, ScopedTargetedInviteRow as Row};
use hub_core::room_permissions::RoomPermissions;
use std::collections::BTreeMap;

/// Later than every test's authoring, well inside a default invite lifetime.
const NOW: u64 = 10_000;

type Snapshot = BTreeMap<(RoomScopedIndexTable, Vec<u8>), Vec<u8>>;

/// Every index row and every governance record row `holder` stores.
fn snapshot(holder: &TestAccount) -> Snapshot {
    let store = holder.app.store();
    let mut rows = index::index_rows(store).unwrap();
    for table in [
        RoomScopedIndexTable::IndexMeta,
        RoomScopedIndexTable::GovRecords,
        RoomScopedIndexTable::GovPositions,
        RoomScopedIndexTable::GovSubjects,
        RoomScopedIndexTable::GovDependents,
        RoomScopedIndexTable::GovFrontiers,
        RoomScopedIndexTable::GovChains,
        RoomScopedIndexTable::GovCheckpoints,
    ] {
        for (key, value) in store
            .room_scoped_index_range(table, &[], &[u8::MAX; 256], usize::MAX)
            .unwrap()
        {
            rows.insert((table, key), value);
        }
    }
    rows
}

/// Every row of `account`'s targeted invites in `room` at `now`, walking
/// each continuation, and how many pages that took.
fn sent(account: &TestAccount, room: RoomId, now: u64) -> (Vec<Row>, usize) {
    let mut cursor = None;
    let mut rows = Vec::new();
    for pages in 1..=50 {
        let page = account
            .app
            .scoped_rooms()
            .targeted_invites(room, cursor, now)
            .unwrap();
        assert!(page.rows.len() <= 100);
        assert_eq!(page.partial, page.next_cursor.is_some());
        rows.extend(page.rows);
        cursor = page.next_cursor;
        if cursor.is_none() {
            return (rows, pages);
        }
    }
    panic!("bounded invite cursor did not finish");
}

fn find(rows: &[Row], id: RoomOperationId) -> Option<&Row> {
    rows.iter().find(|row| row.invite_operation_id == id)
}

fn stranger(seed: u8) -> AccountId {
    AccountId::from_bytes([seed; 32])
}

/// Gives `member` a new role named `name` holding `INVITE`; returns it.
fn invite_role(
    owner: &TestAccount,
    member: &TestAccount,
    room: RoomId,
    name: &str,
    now: u64,
) -> RoomOperationId {
    let roles = owner.app.scoped_rooms();
    let role = roles
        .define_role(
            owner.device(),
            room,
            name,
            RoomPermissions::INVITE,
            ScopedRoleLook::default(),
            now,
        )
        .unwrap();
    roles
        .assign_role(owner.device(), room, role, member.account_id(), now + 1)
        .unwrap();
    import_scope(owner, member, room, authoring::space_scope(room));
    role
}

fn issue(account: &TestAccount, room: RoomId, target: AccountId, now: u64) -> RoomOperationId {
    account
        .app
        .scoped_rooms()
        .invite(account.device(), room, target, now)
        .unwrap()
        .invite_operation
        .unsigned
        .operation_id
}

fn refused(account: &TestAccount, room: RoomId) -> ScopedRoomError {
    account
        .app
        .scoped_rooms()
        .targeted_invites(room, None, NOW)
        .unwrap_err()
}

fn revoked(account: &TestAccount, room: RoomId) -> bool {
    matches!(
        refused(account, room),
        ScopedRoomError::Rejected(ScopedRejectReason::PermissionRevoked)
    )
}

#[test]
fn targeted_invites_list_only_the_readers_own_invites_and_write_nothing() {
    let owner = TestAccount::create("t69-own-owner");
    let member = TestAccount::create("t69-own-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    invite_role(&owner, &member, room, "Inviters", 1_500);
    let by_member = issue(&member, room, stranger(0x51), 1_600);
    let by_owner = issue(&owner, room, stranger(0x52), 1_700);
    import_scope(&member, &owner, room, authoring::space_scope(room));
    import_scope(&owner, &member, room, authoring::space_scope(room));

    let before = snapshot(&owner);
    let (owner_rows, _) = sent(&owner, room, NOW);
    assert_eq!(before, snapshot(&owner), "the read writes nothing");
    let own = find(&owner_rows, by_owner).unwrap();
    assert_eq!(own.target_account_id, stranger(0x52));
    assert_eq!(own.issued_at_ms, 1_700);
    assert_eq!(own.lifecycle, "available");
    assert_eq!(own.accepted_operation_id, None);
    assert!(find(&owner_rows, by_member).is_none(), "not the owner's");
    let admitted = owner_rows
        .iter()
        .find(|row| row.target_account_id == member.account_id())
        .unwrap();
    assert_eq!(admitted.lifecycle, "used");
    assert!(admitted.accepted_operation_id.is_some());

    let (member_rows, _) = sent(&member, room, NOW);
    assert!(find(&member_rows, by_member).is_some());
    assert!(find(&member_rows, by_owner).is_none());
    assert_eq!(member_rows.len(), 1);
}

#[test]
fn targeted_invites_mark_used_only_the_invite_that_was_accepted() {
    let owner = TestAccount::create("t69-used-owner");
    let guest = TestAccount::create("t69-used-guest");
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Used", 1_000)
        .unwrap()
        .room_id;
    register_all(&[&owner, &guest], room);
    let rooms = owner.app.scoped_rooms();
    let first = rooms
        .invite(owner.device(), room, guest.account_id(), 1_100)
        .unwrap();
    let second = rooms
        .invite(owner.device(), room, guest.account_id(), 1_200)
        .unwrap();
    let first_id = first.invite_operation.unsigned.operation_id;
    let second_id = second.invite_operation.unsigned.operation_id;
    import_scope(&owner, &guest, room, authoring::space_scope(room));
    let guest_rooms = guest.app.scoped_rooms();
    let request = guest_rooms
        .request_join(guest.device(), &second, 1_300)
        .unwrap();
    let acceptance = guest_rooms
        .accept_join(guest.device(), &second, request, 1_310)
        .unwrap();
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = rooms
        .import_operations(room, vec![acceptance], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");

    let (rows, _) = sent(&owner, room, NOW);
    let used = find(&rows, second_id).unwrap();
    assert_eq!(used.lifecycle, "used");
    assert_eq!(used.accepted_operation_id, Some(acceptance_id));
    let other = find(&rows, first_id).unwrap();
    assert_ne!(other.lifecycle, "used", "joined through another invite");
    assert_eq!(other.accepted_operation_id, None);
}

#[test]
fn targeted_invites_report_revoked_expired_and_denied_invites() {
    let owner = TestAccount::create("t69-states-owner");
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "States", 1_000)
        .unwrap()
        .room_id;
    let cancelled = issue(&owner, room, stranger(0x61), 1_100);
    let expiring = issue(&owner, room, stranger(0x62), 1_200);
    let denied = issue(&owner, room, stranger(0x63), 1_300);
    owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room, cancelled, 1_400)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ban_member(owner.device(), room, stranger(0x63), None, 1_500)
        .unwrap();

    let (rows, _) = sent(&owner, room, NOW);
    assert_eq!(find(&rows, cancelled).unwrap().lifecycle, "revoked");
    assert_eq!(find(&rows, expiring).unwrap().lifecycle, "available");
    assert_eq!(
        find(&rows, denied).unwrap().lifecycle,
        "unusable",
        "a later ban closes the invite without cancelling it"
    );

    let expiry = find(&rows, expiring).unwrap().expires_at_ms;
    assert!(expiry > NOW);
    let (later, _) = sent(&owner, room, expiry);
    assert_eq!(find(&later, expiring).unwrap().lifecycle, "expired");
    assert_eq!(
        find(&later, cancelled).unwrap().lifecycle,
        "revoked",
        "a revoked invite stays revoked after its expiry"
    );
}

#[test]
fn targeted_invites_show_an_invite_a_concurrent_permission_loss_left_without_effect_as_held() {
    let owner = TestAccount::create("t69-held-owner");
    let member = TestAccount::create("t69-held-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    let first = invite_role(&owner, &member, room, "Inviters", 1_500);
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .unassign_role(owner.device(), room, first, member.account_id(), 3_000)
        .unwrap();
    let second = owner_rooms
        .define_role(
            owner.device(),
            room,
            "Inviters again",
            RoomPermissions::INVITE,
            ScopedRoleLook::default(),
            3_010,
        )
        .unwrap();
    owner_rooms
        .assign_role(owner.device(), room, second, member.account_id(), 3_020)
        .unwrap();
    // Not having seen the unassignment, the member invites under its old role.
    let invite = issue(&member, room, stranger(0x71), 3_100);
    let (rows, _) = sent(&member, room, NOW);
    assert_eq!(find(&rows, invite).unwrap().lifecycle, "available");

    import_scope(&owner, &member, room, authoring::space_scope(room));
    let (rows, _) = sent(&member, room, NOW);
    let held = find(&rows, invite).unwrap();
    assert_eq!(held.lifecycle, "held", "retained, but without effect");
    assert_eq!(held.accepted_operation_id, None);
}

#[test]
fn targeted_invites_require_membership_invite_permission_and_a_live_space() {
    let owner = TestAccount::create("t69-gate-owner");
    let member = TestAccount::create("t69-gate-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    assert!(revoked(&member, room), "a member without INVITE");
    let role = invite_role(&owner, &member, room, "Inviters", 1_500);
    assert!(sent(&member, room, NOW).0.is_empty());
    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room, role, member.account_id(), 1_600)
        .unwrap();
    import_scope(&owner, &member, room, authoring::space_scope(room));
    assert!(revoked(&member, room), "INVITE taken away");

    invite_role(&owner, &member, room, "Inviters again", 1_700);
    let kept = issue(&member, room, stranger(0x81), 1_800);
    assert!(find(&sent(&member, room, NOW).0, kept).is_some());
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, member.account_id(), 1_900)
        .unwrap();
    import_scope(&owner, &member, room, authoring::space_scope(room));
    assert!(revoked(&member, room), "no longer a member");

    let open = issue(&owner, room, stranger(0x82), 2_000);
    assert!(find(&sent(&owner, room, NOW).0, open).is_some());
    owner
        .app
        .scoped_rooms()
        .archive_space(owner.device(), room, 2_100)
        .unwrap();
    let archived = refused(&owner, room);
    assert!(matches!(archived, ScopedRoomError::SpaceArchived { .. }));
}

#[test]
fn targeted_invites_continue_after_the_last_examined_record_across_scan_budgets() {
    let owner = TestAccount::create("t69-pages-owner");
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Pages", 1_000)
        .unwrap()
        .room_id;
    for index in 0u64..600 {
        let name = format!("Pages {index}");
        owner
            .app
            .scoped_rooms()
            .rename_space(owner.device(), room, &name, 1_100 + index)
            .unwrap();
    }
    let first = owner
        .app
        .scoped_rooms()
        .targeted_invites(room, None, NOW)
        .unwrap();
    assert!(first.rows.is_empty());
    assert!(first.partial, "more is left to scan");
    assert!(first.next_cursor.is_some());
    let (rows, pages) = sent(&owner, room, NOW);
    assert!(rows.is_empty());
    assert_eq!(pages, 2, "600 renames take two budgets of 512");

    let mut expected = BTreeSet::new();
    for index in 0u64..150 {
        let mut target = [0x91; 32];
        target[..8].copy_from_slice(&index.to_be_bytes());
        let id = issue(&owner, room, AccountId::from_bytes(target), 2_000 + index);
        expected.insert(id);
    }
    let before = snapshot(&owner);
    let (rows, pages) = sent(&owner, room, NOW);
    assert_eq!(before, snapshot(&owner), "the read writes nothing");
    let ids: BTreeSet<_> = rows.iter().map(|row| row.invite_operation_id).collect();
    assert_eq!(ids.len(), rows.len(), "the cursor never repeats a row");
    assert_eq!(ids, expected, "every invite is reached");
    assert!(pages >= 2);
}

/// Security hunt 2026-11-12, #10: the sweep's look cancels exactly the
/// expired open invites its own device issued, with a signed cancellation
/// each, once they are past expiry by the allowed clock skew; leaves the
/// unexpired, a sibling's and other accounts' ones alone; returns when the
/// earliest invite ahead is due, and authors nothing more when run again
/// (adversarial review 2026-11-12, G6: one cancellation per invite, by its
/// issuing device, and a margin for clock skew).
#[test]
fn expired_own_invites_are_cancelled_and_nothing_else() {
    use hub_core::limits::ALLOWED_CLOCK_SKEW_MS as SKEW;
    let owner = TestAccount::create("h10-expiry-owner");
    let member = TestAccount::create("h10-expiry-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    invite_role(&owner, &member, room, "Inviters", 1_500);
    let by_member = issue(&member, room, stranger(0x71), 1_600);
    import_scope(&member, &owner, room, authoring::space_scope(room));
    let expiring = issue(&owner, room, stranger(0x72), 1_700);
    let (rows, _) = sent(&owner, room, NOW);
    let expiry = find(&rows, expiring).unwrap().expires_at_ms;
    let lasting = issue(&owner, room, stranger(0x73), expiry - 1_000);
    let lasting_expiry = find(&sent(&owner, room, expiry - 900).0, lasting)
        .unwrap()
        .expires_at_ms;

    let rooms = owner.app.scoped_rooms();
    let state = governance::state(&owner.app, room).unwrap();
    assert!(state.invite(by_member).unwrap().expires_at_ms <= expiry);
    drop(state);
    // At its expiry an invite is not due yet: the invitee's clock may lag.
    let before = snapshot(&owner);
    let ahead = rooms
        .cancel_expired_own_invites(owner.device(), room, expiry)
        .unwrap();
    assert_eq!(ahead, Some(expiry + SKEW));
    assert_eq!(before, snapshot(&owner), "nothing is due at the expiry");
    // A sibling device of the account cancels none of this device's invites.
    let sibling = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let ahead = rooms
        .cancel_expired_own_invites(&sibling, room, expiry + SKEW)
        .unwrap();
    assert_eq!(ahead, None);
    assert_eq!(before, snapshot(&owner), "a sibling cancels nothing");

    let ahead = rooms
        .cancel_expired_own_invites(owner.device(), room, expiry + SKEW)
        .unwrap();
    assert_eq!(ahead, Some(lasting_expiry + SKEW));
    let state = governance::state(&owner.app, room).unwrap();
    assert!(state.invite(expiring).unwrap().cancelled);
    assert!(!state.invite(lasting).unwrap().cancelled);
    assert!(
        !state.invite(by_member).unwrap().cancelled,
        "another account's invite is not this device's to cancel"
    );
    let (rows, _) = sent(&owner, room, expiry + SKEW);
    assert_eq!(find(&rows, expiring).unwrap().lifecycle, "revoked");

    let before = snapshot(&owner);
    let again = rooms
        .cancel_expired_own_invites(owner.device(), room, expiry + SKEW + 10)
        .unwrap();
    assert_eq!(again, Some(lasting_expiry + SKEW));
    assert_eq!(before, snapshot(&owner), "a second look authors nothing");
}
