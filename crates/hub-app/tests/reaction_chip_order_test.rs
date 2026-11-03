//! Reaction chips past the cap: devices holding the same signed reaction
//! states show the same twenty chips in the same order, whatever order the
//! states arrived in, after sync and after a restart.
use std::sync::Arc;

use hub_app::{HubApp, InitialVaultProtector, UnlockedLocalDevice};
use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};

struct Account {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    unlocked: UnlockedLocalDevice,
    id: AccountId,
}

impl Account {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = VaultPassword::new("review reaction reorder");
        let created = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let id = created.account().identity().account_id();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        Self {
            _dir: dir,
            app,
            unlocked,
            id,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }
}

/// Read real admitted source operations through the public Store API.
fn operations(
    from: &Account,
    room: RoomId,
    kind: RoomScopeKind,
    author: Option<AccountId>,
) -> Vec<SignedRoomScopedOperation> {
    let mut result = Vec::new();
    for scope in from.app.store().room_scoped_known_scopes(room).unwrap() {
        if scope.kind != kind
            || author.is_some_and(|author| scope.subject_account_id != Some(author))
        {
            continue;
        }
        let scope_id = derive_room_scope_id(&scope).unwrap();
        let (frontier, _) = build_room_scope_frontier(scope_id, &[]).unwrap();
        let generation = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id,
            frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
        })
        .unwrap();
        result.extend(
            from.app
                .store()
                .room_scoped_admission_operations(scope_id, generation, 10_000)
                .unwrap(),
        );
    }
    result
}

fn import(from: &Account, to: &Account, room: RoomId, operations: Vec<SignedRoomScopedOperation>) {
    let objects = operations
        .iter()
        .filter_map(|operation| {
            let publication = decode_scoped_channel_publication(operation).ok()?;
            let object = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
            from.app.store().room_scoped_object(object).unwrap()
        })
        .collect();
    let result = to
        .app
        .scoped_rooms()
        .import_operations(room, operations, objects)
        .unwrap();
    assert!(result.rejected.is_empty(), "unexpected refusal: {result:?}");
}

fn sync_kind(
    from: &Account,
    to: &Account,
    room: RoomId,
    kind: RoomScopeKind,
    author: Option<AccountId>,
) {
    import(from, to, room, operations(from, room, kind, author));
}

fn governance(from: &Account, to: &Account, room: RoomId) {
    sync_kind(from, to, room, RoomScopeKind::SPACE_GOVERNANCE, None);
    sync_kind(from, to, room, RoomScopeKind::CHANNEL_AUTHORITY, None);
}

fn join(owner: &Account, member: &Account, room: RoomId, at: u64) {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.id, at)
        .unwrap();
    sync_kind(owner, member, room, RoomScopeKind::SPACE_GOVERNANCE, None);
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
    import(member, owner, room, vec![accepted]);
}

fn view(
    account: &Account,
    room: RoomId,
    channel: RoomChannelId,
    message: RoomOperationId,
) -> hub_app::ScopedMessageView {
    // Public projection runs one real decrypt-worker chunk through mark_message_views.
    // Repeated bounded reads also finish the tiny fixture's pending index work.
    for _ in 0..16 {
        let _ = account.app.scoped_rooms().channels(room).unwrap();
        let _ = account
            .app
            .scoped_rooms()
            .scoped_message_view(account.device(), room, channel, message)
            .unwrap()
            .unwrap();
    }
    account
        .app
        .scoped_rooms()
        .scoped_message_view(account.device(), room, channel, message)
        .unwrap()
        .unwrap()
}

fn reopen(account: Account) -> Account {
    let Account {
        _dir,
        app,
        unlocked,
        id,
    } = account;
    drop(unlocked);
    drop(app);
    let app = Arc::new(HubApp::open(Some(_dir.path())).unwrap());
    assert_eq!(
        app.activate_local_account().unwrap().unwrap().account_id(),
        id
    );
    let password = VaultPassword::new("review reaction reorder");
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    Account {
        _dir,
        app,
        unlocked,
        id,
    }
}

fn reaction_chips(
    account: &Account,
    room: RoomId,
    channel: RoomChannelId,
    message: RoomOperationId,
) -> Vec<(String, u32)> {
    let mut chips: Vec<_> = view(account, room, channel, message)
        .reactions
        .into_iter()
        .map(|chip| (chip.emoji, chip.count))
        .collect();
    chips.sort();
    chips
}

fn concurrent_new_chips(seed_count: usize) {
    let owner = Account::new();
    let member = Account::new();
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Reaction ordering", 1000)
        .unwrap()
        .room_id;
    for (local, peer) in [(&owner, &member), (&member, &owner)] {
        local.app.scoped_rooms().register_account_authority(
            peer.app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    join(&owner, &member, room, 2000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "general", 3000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room, channel, 4000)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room,
            channel,
            "React from both devices",
            5000,
        )
        .unwrap();
    governance(&owner, &member, room);
    sync_kind(
        &owner,
        &member,
        room,
        RoomScopeKind::WRITER_LANE,
        Some(owner.id),
    );
    let emoji: Vec<String> = (0x1F600_u32..0x1F615)
        .map(|point| char::from_u32(point).unwrap().to_string())
        .collect();
    for (index, value) in emoji.iter().take(seed_count).enumerate() {
        owner
            .app
            .scoped_rooms()
            .set_reaction(
                owner.device(),
                room,
                channel,
                sent.message_id,
                value,
                true,
                6000 + index as u64,
            )
            .unwrap();
    }
    let initial = owner
        .app
        .scoped_rooms()
        .reaction_states_for(room, channel, member.id, &[sent.operation_id], (None, 65))
        .unwrap();
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .receive_reaction_states(room, initial)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        reaction_chips(&owner, room, channel, sent.operation_id).len(),
        seed_count
    );
    assert_eq!(
        reaction_chips(&member, room, channel, sent.operation_id),
        reaction_chips(&owner, room, channel, sent.operation_id)
    );

    // Both honest devices see fewer than twenty chips, then independently add distinct emoji.
    owner
        .app
        .scoped_rooms()
        .set_reaction(
            owner.device(),
            room,
            channel,
            sent.message_id,
            &emoji[19],
            true,
            7000,
        )
        .unwrap();
    member
        .app
        .scoped_rooms()
        .set_reaction(
            member.device(),
            room,
            channel,
            sent.message_id,
            &emoji[20],
            true,
            7001,
        )
        .unwrap();
    let left = owner
        .app
        .scoped_rooms()
        .reaction_states_for(room, channel, member.id, &[sent.operation_id], (None, 65))
        .unwrap();
    let right = member
        .app
        .scoped_rooms()
        .reaction_states_for(room, channel, owner.id, &[sent.operation_id], (None, 65))
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .receive_reaction_states(room, right)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .receive_reaction_states(room, left)
        .unwrap();
    let left_chips = reaction_chips(&owner, room, channel, sent.operation_id);
    let right_chips = reaction_chips(&member, room, channel, sent.operation_id);
    let common = owner
        .app
        .scoped_rooms()
        .reaction_states_for(room, channel, member.id, &[sent.operation_id], (None, 65))
        .unwrap();
    assert_eq!(common.len(), 2);
    assert_eq!(
        common,
        member
            .app
            .scoped_rooms()
            .reaction_states_for(room, channel, owner.id, &[sent.operation_id], (None, 65))
            .unwrap(),
        "source records must converge before comparing derived chips"
    );
    for account in [&owner, &member] {
        assert!(
            account
                .app
                .scoped_rooms()
                .receive_reaction_states(room, common.clone())
                .unwrap()
                .is_empty(),
            "duplicate sync is idempotent"
        );
    }
    assert_eq!(left_chips.len(), (seed_count + 2).min(20));
    assert_eq!(right_chips.len(), (seed_count + 2).min(20));

    let owner = reopen(owner);
    let member = reopen(member);
    // Restore the same fixture authority used by manual import, without changing reactions.
    for (local, peer) in [(&owner, &member), (&member, &owner)] {
        local.app.scoped_rooms().register_account_authority(
            peer.app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    let left_reopened = reaction_chips(&owner, room, channel, sent.operation_id);
    let right_reopened = reaction_chips(&member, room, channel, sent.operation_id);
    assert_eq!(
        (left_chips, left_reopened),
        (right_chips, right_reopened),
        "identical signed states must converge at the twenty-chip cap, including after replay and restart"
    );
}

#[test]
fn below_the_chip_cap_converges_positive_control() {
    concurrent_new_chips(18);
}

#[test]
fn concurrent_twentieth_chips_converge_after_sync_and_restart() {
    concurrent_new_chips(19);
}
