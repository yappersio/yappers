use super::*;
use crate::{ProfileAvatarUpdate, ProfileUpdate};
use hub_core::domain::ProfileDisplayName;

fn name(account: &TestAccount, value: &str) {
    account
        .app
        .profile_authoring()
        .set(
            account.device(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new(value.to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            500,
        )
        .unwrap();
    account
        .app
        .rebuild_account_view(account.account_id())
        .unwrap();
}
/// Runs `reader`'s decrypt worker over `room` until nothing is left to
/// derive: unread mentions count the rows it files (P2.1), and no background
/// worker runs here.
fn derive_all(reader: &TestAccount, room: RoomId) {
    let rooms = reader.app.scoped_rooms();
    for _ in 0..10 {
        if rooms
            .run_decrypt_chunk(reader.device(), room)
            .unwrap()
            .emptied
        {
            return;
        }
    }
    panic!("the decrypt worker never emptied its queue");
}

fn transfer(from: &TestAccount, to: &TestAccount, room: RoomId, channel: RoomChannelId) {
    move_writer_lane(
        &from.app,
        &to.app,
        room,
        channel,
        from.account_id(),
        channel_lane(from, room, channel, from.account_id()),
    );
}

#[test]
fn dashboard_is_local_read_only_and_shows_empty_text_voice_and_unknown_online_counts() {
    let owner = TestAccount::create("t18-local");
    let (room, text) = setup_owned_channel(&owner, 1000);
    let rooms = owner.app.scoped_rooms();
    let voice = rooms
        .create_voice_channel(owner.device(), room, "voice", &[], 1200)
        .unwrap();
    rooms.set_presence_sharing(Some(1300)).unwrap();
    let scope = authoring::space_scope(room);
    let before = authoring::fetch_scope_operations(owner.app.store(), scope).unwrap();
    let first = rooms.spaces_dashboard(owner.device()).unwrap();
    let second = rooms.spaces_dashboard(owner.device()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].member_count, 1);
    assert_eq!(first[0].online_count, None);
    assert_eq!(first[0].unread_count, 0);
    assert_eq!(first[0].mention_count, 0);
    assert!(!first[0].mentions_partial);
    assert_eq!(first[0].last_activity_ms, None);
    assert_eq!(
        first[0]
            .channels
            .iter()
            .map(|row| row.summary.channel_id)
            .collect::<Vec<_>>(),
        vec![text, voice]
    );
    assert!(
        first[0]
            .channels
            .iter()
            .all(|row| row.participants.is_empty())
    );
    assert_eq!(
        authoring::fetch_scope_operations(owner.app.store(), scope).unwrap(),
        before,
        "query authors no governance operation"
    );
}

#[test]
fn dashboard_counts_unread_names_replies_and_late_arrivals_without_counting_self() {
    let owner = TestAccount::create("t18-owner-mentions");
    let member = TestAccount::create("t18-member-mentions");
    name(&member, "Çağrı");
    // Timed sends, a late arrival among them, stamped as given: no causal floor (#37).
    for account in [&owner, &member] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let (room, channel) = setup_shared_channel(&owner, &member, 1000);
    let own = member
        .app
        .scoped_rooms()
        .send_text(member.device(), room, channel, "@cagri self", 3000)
        .unwrap();
    import_foreign_unread_fixture(&owner, &member, room, channel);
    let self_only = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(
        self_only.unread_count, 0,
        "an own create does not badge itself"
    );
    assert_eq!(
        self_only.mention_count, 0,
        "an own name mention never notifies"
    );
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap()
            .unwrap()
            .operation_id(),
        own.operation_id
    );
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room,
            channel,
            "mail@cagri.test is not a mention",
            4000,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, channel, "Hello @ÇAĞRI!", 5000)
        .unwrap();
    // Four genuinely foreign unread creates follow our own read-through floor.
    // Email, ordinary text, a name mention and a reply preserve the old count4
    // without using the now-excluded own create as a positive fixture.
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, channel, "ordinary foreign text", 5500)
        .unwrap();
    let reply = owner
        .app
        .scoped_rooms()
        .send_reply(
            owner.device(),
            room,
            channel,
            "a reply, no name",
            own.operation_id,
            6000,
        )
        .unwrap();
    import_foreign_unread_fixture(&member, &owner, room, channel);
    derive_all(&member, room);
    let rooms = member.app.scoped_rooms();
    let first = rooms.spaces_dashboard(member.device()).unwrap().remove(0);
    assert_eq!(first.member_count, 2);
    assert_eq!(first.unread_count, 4);
    assert_eq!(first.mention_count, 2);
    assert!(!first.mentions_partial);
    assert_eq!(first.last_activity_ms, Some(6000));
    rooms
        .mark_channel_read(room, channel, reply.operation_id)
        .unwrap();
    assert_eq!(
        rooms.spaces_dashboard(member.device()).unwrap()[0].mention_count,
        0
    );
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, channel, "late @cagri", 3500)
        .unwrap();
    import_foreign_unread_fixture(&member, &owner, room, channel);
    derive_all(&member, room);
    let late = rooms.spaces_dashboard(member.device()).unwrap().remove(0);
    assert_eq!(late.unread_count, 1);
    assert_eq!(late.mention_count, 1);
    assert_eq!(late.last_activity_ms, Some(6000));
    rooms
        .mark_channel_read(room, channel, reply.operation_id)
        .unwrap();
    assert_eq!(
        rooms.spaces_dashboard(member.device()).unwrap()[0].mention_count,
        0
    );
}

#[test]
fn dashboard_rechecks_edited_deleted_mentions_and_latest_visible_activity() {
    let owner = TestAccount::create("t18-owner-edits");
    let member = TestAccount::create("t18-member-edits");
    name(&member, "Deniz");
    let (room, channel) = setup_shared_channel(&owner, &member, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, channel, "@Deniz", 3000)
        .unwrap();
    transfer(&owner, &member, room, channel);
    derive_all(&member, room);
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .spaces_dashboard(member.device())
            .unwrap()[0]
            .mention_count,
        1
    );
    owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room,
            channel,
            sent.operation_id,
            "ordinary text",
            &[],
            4000,
        )
        .unwrap();
    transfer(&owner, &member, room, channel);
    derive_all(&member, room);
    let edited = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(edited.mention_count, 0);
    assert_eq!(
        edited.last_activity_ms,
        Some(3000),
        "activity uses the create's stable timeline time"
    );
    owner
        .app
        .scoped_rooms()
        .delete_message(owner.device(), room, channel, sent.operation_id, 5000)
        .unwrap();
    transfer(&owner, &member, room, channel);
    derive_all(&member, room);
    let deleted = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(deleted.mention_count, 0);
    assert_eq!(deleted.last_activity_ms, None);
}

#[test]
fn dashboard_keeps_missing_unread_bodies_explicitly_partial_then_recovers_locally() {
    let owner = TestAccount::create("t18-owner-missing");
    let member = TestAccount::create("t18-member-missing");
    name(&member, "Deniz");
    let (room, channel) = setup_shared_channel(&owner, &member, 1000);
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, channel, "@Deniz pending", 3000)
        .unwrap();
    let lane = channel_lane(&owner, room, channel, owner.account_id());
    let ops = authoring::fetch_scope_operations(
        owner.app.store(),
        authoring::writer_scope(room, channel, owner.account_id(), lane),
    )
    .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room, ops, Vec::new())
        .unwrap();
    let pending = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(pending.unread_count, 1);
    assert_eq!(pending.mention_count, 0);
    assert!(pending.mentions_partial);
    assert!(pending.channels[0].mentions_partial);
    transfer(&owner, &member, room, channel);
    derive_all(&member, room);
    let ready = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(ready.mention_count, 1);
    assert!(!ready.mentions_partial);
}

#[test]
fn dashboard_caps_opened_creates_and_never_reads_poisoned_history_below_its_window() {
    let owner = TestAccount::create("t18-bounded");
    let foreign = TestAccount::create("c10-foreign-t18-bounded");
    // A burst past the rate limit on purpose; the pacing rules have tests of their own.
    for account in [&owner, &foreign] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let (room, channel) = setup_shared_channel(&owner, &foreign, 1000);
    assert_ne!(owner.account_id(), foreign.account_id());
    let rooms = owner.app.scoped_rooms();
    let mut operations = Vec::new();
    for at in 0..110 {
        operations.push(
            foreign
                .app
                .scoped_rooms()
                .send_text(foreign.device(), room, channel, "retained", 2000 + at)
                .unwrap()
                .operation_id,
        );
    }
    import_foreign_unread_fixture(&owner, &foreign, room, channel);
    assert_eq!(
        operations.len(),
        110,
        "retain the complete original cap fixture"
    );
    let mut emptied = false;
    for _ in 0..10 {
        if rooms
            .run_decrypt_chunk(owner.device(), room)
            .unwrap()
            .emptied
        {
            emptied = true;
            break;
        }
    }
    assert!(
        emptied,
        "all admitted foreign decrypt work completes before history is poisoned"
    );
    let mut poison = RoomScopedIndexDelta::default();
    for operation in &operations[..10] {
        poison.put(
            RoomScopedIndexTable::Content,
            &content_key(*operation),
            &[0xff],
        );
    }
    owner.app.store().commit_room_scoped_index(&poison).unwrap();
    let row = rooms
        .spaces_dashboard(owner.device())
        .expect("never open records below bounded window")
        .remove(0);
    assert_eq!(
        row.member_count, 2,
        "real foreign membership, not relabelled local data"
    );
    assert_eq!(row.unread_count, 100);
    assert_eq!(row.mention_count, 0);
    assert!(row.mentions_partial);
    assert_eq!(row.last_activity_ms, Some(2109));
}

#[test]
fn dashboard_omits_locally_held_private_channels_the_reader_cannot_access() {
    let owner = TestAccount::create("t18-private-owner");
    let member = TestAccount::create("t18-private-member");
    let (room, _) = setup_space_membership(&owner, &member, 1000);
    let secret = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room, "secret", &[], 2000)
        .unwrap();
    for scope in [
        authoring::space_scope(room),
        authoring::channel_scope(room, secret),
    ] {
        let ops = authoring::fetch_scope_operations(owner.app.store(), scope).unwrap();
        let report = member
            .app
            .scoped_rooms()
            .import_operations(room, ops, Vec::new())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    let row = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert!(row.channels.is_empty());
    assert_eq!(row.unread_count, 0);
    assert_eq!(row.mention_count, 0);
    assert_eq!(row.last_activity_ms, None);
    assert!(!row.mentions_partial);
}

#[test]
fn dashboard_respects_from_grant_history_for_unread_mentions_and_recent_activity() {
    let owner = TestAccount::create("t18-history-owner");
    let member = TestAccount::create("t18-history-member");
    name(&member, "Deniz");
    let (room, membership) = setup_space_membership(&owner, &member, 1000);
    let rooms = owner.app.scoped_rooms();
    let channel = rooms
        .create_channel_with_access(owner.device(), room, "history", &[], 1500)
        .unwrap();
    rooms
        .send_text(owner.device(), room, channel, "@Deniz before grant", 1600)
        .unwrap();
    rooms
        .grant_channel_access_with_history(
            owner.device(),
            room,
            channel,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            Some(hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT),
            // Past the clock-skew margin after the earlier mention (HUNT-sync-3/4).
            402_000,
        )
        .unwrap();
    for scope in [
        authoring::space_scope(room),
        authoring::channel_scope(room, channel),
    ] {
        member
            .app
            .scoped_rooms()
            .import_operations(
                room,
                authoring::fetch_scope_operations(owner.app.store(), scope).unwrap(),
                Vec::new(),
            )
            .unwrap();
    }
    transfer(&owner, &member, room, channel);
    derive_all(&member, room);
    let before = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(before.unread_count, 0);
    assert_eq!(before.mention_count, 0);
    assert_eq!(before.last_activity_ms, None);
    rooms
        .send_text(owner.device(), room, channel, "@Deniz after grant", 402_100)
        .unwrap();
    transfer(&owner, &member, room, channel);
    derive_all(&member, room);
    let after = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    assert_eq!(after.unread_count, 1);
    assert_eq!(after.mention_count, 1);
    assert_eq!(after.last_activity_ms, Some(402_100));
}
