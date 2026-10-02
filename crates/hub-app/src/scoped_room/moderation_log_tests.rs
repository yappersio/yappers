//! Uses the index suite's real accounts, signed admissions and content fixtures.
use super::*;
use crate::{ScopedModerationLogRow, ScopedRoleLook};
use hub_core::room_permissions::{RoomHistoryEntitlement, RoomPermissions};

fn audit(account: &TestAccount, room: RoomId) -> Vec<ScopedModerationLogRow> {
    let mut cursor = None;
    let mut rows = Vec::new();
    for _ in 0..100 {
        let page = account
            .app
            .scoped_rooms()
            .moderation_log(room, cursor)
            .unwrap();
        assert!(page.rows.len() <= 100);
        rows.extend(page.rows);
        cursor = page.next_cursor;
        if cursor.is_none() {
            return rows;
        }
    }
    panic!("bounded audit cursor did not finish");
}

fn role(
    owner: &TestAccount,
    member: &TestAccount,
    room: RoomId,
    bit: RoomPermissions,
    now: u64,
) -> RoomOperationId {
    let roles = owner.app.scoped_rooms();
    let role = roles
        .define_role(
            owner.device(),
            room,
            "Review",
            bit,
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

#[test]
fn moderation_log_reads_real_settings_and_exact_tombstones_without_writing() {
    let owner = TestAccount::create("audit-owner");
    let member = TestAccount::create("audit-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let target = send(&member, room, channel, "private retained body", 1100);
    import_lanes_of(&member, &owner, room, channel, member.account_id());
    let deleted = owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room,
            channel,
            target.create_operation_id,
            1200,
        )
        .unwrap();
    let renamed = owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room, "Renamed", 1300)
        .unwrap();
    let before = index::index_rows(owner.app.store()).unwrap();
    let rows = audit(&owner, room);
    let deletion = rows.iter().find(|row| row.operation_id == deleted).unwrap();
    assert_eq!(deletion.action, "message_deleted");
    assert_eq!(deletion.status, "effective");
    assert_eq!(
        deletion.target_operation_id,
        Some(target.create_operation_id)
    );
    assert_eq!(deletion.target_account_id, Some(member.account_id()));
    assert!(
        rows.iter()
            .any(|row| row.operation_id == renamed && row.action == "space_updated")
    );
    assert_eq!(before, index::index_rows(owner.app.store()).unwrap());
}

#[test]
fn moderation_log_requires_current_membership_and_accepts_each_moderation_bit() {
    let owner = TestAccount::create("audit-bits-owner");
    let member = TestAccount::create("audit-bits-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    assert!(
        member
            .app
            .scoped_rooms()
            .moderation_log(room, None)
            .is_err()
    );
    for (index, bit) in [
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        RoomPermissions::KICK,
        RoomPermissions::BAN,
        RoomPermissions::UNBAN,
        RoomPermissions::MODERATE_MESSAGES,
    ]
    .into_iter()
    .enumerate()
    {
        let now = 2000 + index as u64 * 100;
        let assigned = role(&owner, &member, room, bit, now);
        assert!(!audit(&member, room).is_empty());
        owner
            .app
            .scoped_rooms()
            .unassign_role(owner.device(), room, assigned, member.account_id(), now + 2)
            .unwrap();
        import_scope(&owner, &member, room, authoring::space_scope(room));
        assert!(
            member
                .app
                .scoped_rooms()
                .moderation_log(room, None)
                .is_err()
        );
    }
    role(&owner, &member, room, RoomPermissions::KICK, 3000);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, member.account_id(), 3100)
        .unwrap();
    import_scope(&owner, &member, room, authoring::space_scope(room));
    assert!(
        member
            .app
            .scoped_rooms()
            .moderation_log(room, None)
            .is_err()
    );
}

#[test]
fn moderation_log_uses_original_creation_time_not_later_tombstone_time_for_history() {
    let owner = TestAccount::create("audit-history-owner");
    let member = TestAccount::create("audit-history-member");
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "History", 1000)
        .unwrap()
        .room_id;
    register_all(&[&owner, &member], room);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "general", 1010)
        .unwrap();
    let old = send(&owner, room, channel, "before membership", 1100);
    owner
        .app
        .scoped_rooms()
        .set_history_policy(
            owner.device(),
            room,
            RoomHistoryEntitlement::FROM_GRANT,
            1200,
        )
        .unwrap();
    join(&owner, &member, room, 1300);
    role(&owner, &member, room, RoomPermissions::KICK, 1400);
    let new = send(&owner, room, channel, "after membership", 1500);
    let old_delete = owner
        .app
        .scoped_rooms()
        .delete_message(owner.device(), room, channel, old.create_operation_id, 1600)
        .unwrap();
    let new_delete = owner
        .app
        .scoped_rooms()
        .delete_message(owner.device(), room, channel, new.create_operation_id, 1610)
        .unwrap();
    import_governance(&owner, &member, room, channel);
    import_lanes_of(&owner, &member, room, channel, owner.account_id());
    let rows = audit(&member, room);
    assert!(!rows.iter().any(|row| row.operation_id == old_delete
        || row.target_operation_id == Some(old.create_operation_id)));
    assert!(rows.iter().any(|row| row.operation_id == new_delete));
}

#[test]
fn moderation_log_old_index_is_partial_and_never_rebuilt_by_a_read() {
    let owner = TestAccount::create("audit-stale-owner");
    let member = TestAccount::create("audit-stale-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let message = send(&owner, room, channel, "body", 1100);
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room,
            channel,
            message.create_operation_id,
            1200,
        )
        .unwrap();
    index::force_stale_for_test(owner.app.store(), room).unwrap();
    let before = index::index_rows(owner.app.store()).unwrap();
    let page = owner.app.scoped_rooms().moderation_log(room, None).unwrap();
    assert!(page.partial);
    assert!(page.next_cursor.is_none());
    assert!(!page.rows.iter().any(|row| row.action == "message_deleted"));
    assert_eq!(before, index::index_rows(owner.app.store()).unwrap());
}

#[test]
fn moderation_log_distinguishes_a_retained_concurrent_assignment_without_effect() {
    let owner = TestAccount::create("audit-concurrent-owner");
    let manager = TestAccount::create("audit-concurrent-manager");
    let member = TestAccount::create("audit-concurrent-member");
    let (room, _) = room_with_member(&owner, &manager, &[&member]);
    join(&owner, &member, room, 1500);
    role(
        &owner,
        &manager,
        room,
        RoomPermissions::MANAGE_ROLES.union(RoomPermissions::KICK),
        1600,
    );
    let helpers = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room,
            "Helpers",
            RoomPermissions::KICK,
            ScopedRoleLook::default(),
            1700,
        )
        .unwrap();
    import_scope(&owner, &manager, room, authoring::space_scope(room));
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room, helpers, member.account_id(), 2000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room, helpers, member.account_id(), 2010)
        .unwrap();
    let concurrent = manager
        .app
        .scoped_rooms()
        .assign_role(manager.device(), room, helpers, member.account_id(), 2005)
        .unwrap();
    import_scope(&manager, &owner, room, authoring::space_scope(room));
    let rows = audit(&owner, room);
    let entry = rows
        .iter()
        .find(|row| row.operation_id == concurrent)
        .unwrap();
    assert_eq!(entry.status, "without_effect");
    assert_eq!(entry.reason, Some("rules_without_effect"));
}

#[test]
fn moderation_log_preserves_observed_moderator_delete_and_rejudges_unobserved_delete() {
    let owner = TestAccount::create("audit-delete-owner");
    let member = TestAccount::create("audit-delete-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let moderator = role(
        &owner,
        &member,
        room,
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        1500,
    );
    let first = send(&owner, room, channel, "observed target", 1600);
    let second = send(&owner, room, channel, "unobserved target", 1610);
    import_governance(&owner, &member, room, channel);
    import_lanes_of(&owner, &member, room, channel, owner.account_id());
    let kept = member
        .app
        .scoped_rooms()
        .delete_message(
            member.device(),
            room,
            channel,
            first.create_operation_id,
            1700,
        )
        .unwrap();
    import_lanes_of(&member, &owner, room, channel, member.account_id());
    owner
        .app
        .scoped_rooms()
        .unassign_role(owner.device(), room, moderator, member.account_id(), 1800)
        .unwrap();
    let lost = member
        .app
        .scoped_rooms()
        .delete_message(
            member.device(),
            room,
            channel,
            second.create_operation_id,
            1900,
        )
        .unwrap();
    import_lanes_of(&member, &owner, room, channel, member.account_id());
    let rows = audit(&owner, room);
    assert_eq!(
        rows.iter()
            .find(|row| row.operation_id == kept)
            .unwrap()
            .status,
        "effective"
    );
    assert_eq!(
        rows.iter()
            .find(|row| row.operation_id == lost)
            .unwrap()
            .status,
        "without_effect"
    );
}

#[test]
fn moderation_log_hides_retained_channel_actions_after_current_access_is_revoked() {
    use hub_core::room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode};
    let owner = TestAccount::create("audit-private-owner");
    let member = TestAccount::create("audit-private-member");
    let (room, _) = room_with_member(&owner, &member, &[]);
    role(&owner, &member, room, RoomPermissions::KICK, 1500);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room, "Secret", &[], 1600)
        .unwrap();
    let grant = owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room,
            channel,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: membership(&owner, room, member.account_id()),
            },
            RoomChannelAccessMode::READ_WRITE,
            1700,
        )
        .unwrap();
    let target = send(&owner, room, channel, "secret", 1800);
    let deleted = owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room,
            channel,
            target.create_operation_id,
            1900,
        )
        .unwrap();
    import_governance(&owner, &member, room, channel);
    import_lanes_of(&owner, &member, room, channel, owner.account_id());
    assert!(
        audit(&member, room)
            .iter()
            .any(|row| row.operation_id == deleted)
    );
    owner
        .app
        .scoped_rooms()
        .revoke_channel_access(owner.device(), room, channel, grant, 2000)
        .unwrap();
    import_governance(&owner, &member, room, channel);
    assert!(
        !audit(&member, room)
            .iter()
            .any(|row| row.channel_id == Some(channel))
    );
}

#[test]
fn moderation_log_continuation_crosses_more_than_two_full_nonlog_scan_budgets() {
    let owner = TestAccount::create("audit-page-owner");
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Pages", 1000)
        .unwrap()
        .room_id;
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "general", 1010)
        .unwrap();
    let mut expected = BTreeSet::new();
    for index in 0u64..1100 {
        // Excluded governance records consume the scan budget, not the row limit.
        let mut target = [0x71; 32];
        target[..8].copy_from_slice(&index.to_be_bytes());
        owner
            .app
            .scoped_rooms()
            .invite(
                owner.device(),
                room,
                AccountId::from_bytes(target),
                2000 + index * 4,
            )
            .unwrap();
        let sent = send(&owner, room, channel, "scan-only message", 2001 + index * 4);
        if index % 275 == 0 || index == 1099 {
            let deleted = owner
                .app
                .scoped_rooms()
                .delete_message(
                    owner.device(),
                    room,
                    channel,
                    sent.create_operation_id,
                    2002 + index * 4,
                )
                .unwrap();
            expected.insert(deleted);
            expected.insert(
                owner
                    .app
                    .scoped_rooms()
                    .rename_space(owner.device(), room, "Renamed", 2003 + index * 4)
                    .unwrap(),
            );
        }
    }
    let rows = audit(&owner, room);
    let ids: BTreeSet<_> = rows.iter().map(|row| row.operation_id).collect();
    assert_eq!(
        ids.len(),
        rows.len(),
        "exclusive cursor never duplicates a row"
    );
    assert!(
        expected.is_subset(&ids),
        "every later action remains reachable across scan continuations"
    );
    let first = owner
        .app
        .store()
        .room_scoped_known_scopes_page(room, None, 1)
        .unwrap();
    let first_id = hub_core::room_scope::derive_room_scope_id(&first[0]).unwrap();
    let second = owner
        .app
        .store()
        .room_scoped_known_scopes_page(room, Some(first_id), 1)
        .unwrap();
    assert_ne!(first, second);
    assert!(
        owner
            .app
            .store()
            .room_scoped_known_scopes_page(RoomId::from_bytes([0xfe; 32]), None, 1)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn moderation_log_held_channel_record_settles_when_loss_evidence_arrives_and_rejects_are_absent() {
    let owner = TestAccount::create("audit-held-owner");
    let manager = TestAccount::create("audit-held-manager");
    let reader = TestAccount::create("audit-held-reader");
    let (room, channel) = room_with_member(&owner, &manager, &[&reader]);
    join(&owner, &reader, room, 1400);
    role(&owner, &reader, room, RoomPermissions::KICK, 1500);
    let manager_role = role(
        &owner,
        &manager,
        room,
        RoomPermissions::MANAGE_CHANNELS,
        1600,
    );
    import_governance(&owner, &manager, room, channel);
    let renamed = manager
        .app
        .scoped_rooms()
        .update_channel(
            manager.device(),
            room,
            channel,
            Some("Renamed"),
            None,
            None,
            1700,
        )
        .unwrap();
    import_scope(
        &manager,
        &owner,
        room,
        authoring::channel_scope(room, channel),
    );
    import_governance(&owner, &reader, room, channel);
    assert_eq!(
        audit(&reader, room)
            .iter()
            .find(|row| row.operation_id == renamed)
            .unwrap()
            .status,
        "effective"
    );
    owner
        .app
        .scoped_rooms()
        .unassign_role(
            owner.device(),
            room,
            manager_role,
            manager.account_id(),
            1800,
        )
        .unwrap();
    import_scope(&owner, &reader, room, authoring::space_scope(room));
    let held = audit(&reader, room);
    assert_eq!(
        held.iter()
            .find(|row| row.operation_id == renamed)
            .unwrap()
            .status,
        "held"
    );
    import_scope(
        &owner,
        &reader,
        room,
        authoring::channel_scope(room, channel),
    );
    assert_eq!(
        audit(&reader, room)
            .iter()
            .find(|row| row.operation_id == renamed)
            .unwrap()
            .status,
        "effective"
    );

    let mut forged = authoring::find_scope_operation(
        owner.app.store(),
        authoring::channel_scope(room, channel),
        renamed,
    )
    .unwrap()
    .unwrap();
    let fake = RoomOperationId::from_bytes([0xee; 32]);
    forged.unsigned.operation_id = fake;
    let report = reader
        .app
        .scoped_rooms()
        .import_operations(room, vec![forged], Vec::new())
        .unwrap();
    assert!(report.rejected.iter().any(|row| row.operation_id == fake));
    assert!(
        !audit(&reader, room)
            .iter()
            .any(|row| row.operation_id == fake)
    );
}

#[test]
fn moderation_log_never_exposes_an_unresolved_target_then_shows_the_exact_original() {
    let owner = TestAccount::create("audit-target-owner");
    let manager = TestAccount::create("audit-target-manager");
    let reader = TestAccount::create("audit-target-reader");
    let (room, channel) = room_with_member(&owner, &manager, &[&reader]);
    join(&owner, &reader, room, 1400);
    role(&owner, &reader, room, RoomPermissions::KICK, 1500);
    role(
        &owner,
        &manager,
        room,
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        1600,
    );
    let target = send(&owner, room, channel, "never leak this target", 1700);
    import_governance(&owner, &manager, room, channel);
    import_lanes_of(&owner, &manager, room, channel, owner.account_id());
    let deleted = manager
        .app
        .scoped_rooms()
        .delete_message(
            manager.device(),
            room,
            channel,
            target.create_operation_id,
            1800,
        )
        .unwrap();
    import_governance(&owner, &reader, room, channel);
    import_lanes_of(&manager, &reader, room, channel, manager.account_id());
    let page = reader
        .app
        .scoped_rooms()
        .moderation_log(room, None)
        .unwrap();
    assert!(page.partial);
    assert!(
        !audit(&reader, room)
            .iter()
            .any(|row| row.operation_id == deleted
                || row.target_operation_id == Some(target.create_operation_id))
    );
    import_lanes_of(&owner, &reader, room, channel, owner.account_id());
    let rows = audit(&reader, room);
    let entry = rows.iter().find(|row| row.operation_id == deleted).unwrap();
    assert_eq!(entry.status, "effective");
    assert_eq!(entry.target_operation_id, Some(target.create_operation_id));
}

#[test]
fn moderation_log_bounds_fork_reconstruction_and_reports_unverified_large_forks_as_partial() {
    for count in [3, 300] {
        let owner = TestAccount::create("audit-fork-owner");
        let member = TestAccount::create("audit-fork-member");
        let (room, channel) = room_with_member(&owner, &member, &[]);
        let target = send(&member, room, channel, "target", 1100);
        for index in 0..count {
            send(&member, room, channel, "fork history", 1110 + index);
        }
        let deleted = member
            .app
            .scoped_rooms()
            .delete_message(
                member.device(),
                room,
                channel,
                target.create_operation_id,
                1500,
            )
            .unwrap();
        import_lanes_of(&member, &owner, room, channel, member.account_id());
        let fork = forged_opened_at(
            &member,
            room,
            channel,
            membership(&member, room, member.account_id()),
            1,
            None,
            0xa1,
        );
        import(&member, &owner, room, vec![fork]);
        let scope = authoring::writer_scope(
            room,
            channel,
            member.account_id(),
            membership(&member, room, member.account_id()),
        );
        let operation = authoring::find_scope_operation(owner.app.store(), scope, deleted)
            .unwrap()
            .unwrap();
        let before = index::index_rows(owner.app.store()).unwrap();
        let mut reader = index::ModerationLogReader::new(&owner.app, room);
        let mut short_budget = 20;
        assert!(matches!(
            reader.tombstone(&operation, &mut short_budget).unwrap(),
            index::ModerationTombstoneRead::RetryNextPage
        ));
        assert_eq!(
            short_budget, 20,
            "retry did not consume or skip the candidate"
        );
        let mut budget = 512;
        let result = reader.tombstone(&operation, &mut budget).unwrap();
        if count == 3 {
            let index::ModerationTombstoneRead::Read(Some(entry)) = result else {
                panic!("small fork must be evaluated");
            };
            assert_eq!(entry.status, "without_effect");
            let consumed = budget;
            assert!(matches!(
                reader.tombstone(&operation, &mut budget).unwrap(),
                index::ModerationTombstoneRead::Read(Some(_))
            ));
            assert_eq!(
                budget, consumed,
                "fork reconstruction is cached within this query"
            );
            assert!(
                audit(&owner, room)
                    .iter()
                    .any(|row| row.operation_id == deleted)
            );
        } else {
            assert!(matches!(result, index::ModerationTombstoneRead::Read(None)));
            assert_eq!(
                512 - budget,
                257,
                "one bounded lookahead proves the chain exceeds the cap"
            );
            let page = owner.app.scoped_rooms().moderation_log(room, None).unwrap();
            assert!(page.partial);
            assert!(
                !audit(&owner, room)
                    .iter()
                    .any(|row| row.operation_id == deleted)
            );
        }
        assert_eq!(before, index::index_rows(owner.app.store()).unwrap());
    }
}
