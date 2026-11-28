//! Regression (C3-06): a provisional tombstone must not erase signed reaction source state.
use std::sync::Arc;

use hub_app::{HubApp, InitialVaultProtector, ScopedMessageContent, UnlockedLocalDevice};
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

#[test]
fn a_late_kick_retracts_a_tombstone_without_losing_existing_reactions() {
    let owner = Account::new();
    let author = Account::new();
    let observer = Account::new();
    let room = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Review", 1_000)
        .unwrap()
        .room_id;
    for local in [&owner, &author, &observer] {
        for peer in [&owner, &author, &observer] {
            if local.id != peer.id {
                local.app.scoped_rooms().register_account_authority(
                    peer.app
                        .scoped_rooms()
                        .local_account_authority(room)
                        .unwrap(),
                );
            }
        }
    }
    join(&owner, &author, room, 2_000);
    join(&owner, &observer, room, 3_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "general", 4_000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room, channel, 5_000)
        .unwrap();
    for member in [&author, &observer] {
        governance(&owner, member, room);
        sync_kind(
            &owner,
            member,
            room,
            RoomScopeKind::WRITER_LANE,
            Some(owner.id),
        );
    }

    author
        .app
        .scoped_rooms()
        .ensure_writer_lane(author.device(), room, channel, 6_000)
        .unwrap();
    let sent = author
        .app
        .scoped_rooms()
        .send_text(
            author.device(),
            room,
            channel,
            "kept before the cutoff",
            7_000,
        )
        .unwrap();
    for reader in [&owner, &observer] {
        sync_kind(
            &author,
            reader,
            room,
            RoomScopeKind::WRITER_LANE,
            Some(author.id),
        );
    }
    owner
        .app
        .scoped_rooms()
        .set_reaction(
            owner.device(),
            room,
            channel,
            sent.message_id,
            "\u{1F44D}",
            true,
            8_000,
        )
        .unwrap();
    let signed_reactions = owner
        .app
        .scoped_rooms()
        .reaction_states_for(room, channel, observer.id, &[sent.operation_id], (None, 65))
        .unwrap();
    assert_eq!(signed_reactions.len(), 1);
    observer
        .app
        .scoped_rooms()
        .receive_reaction_states(room, signed_reactions.clone())
        .unwrap();
    assert_eq!(
        view(&observer, room, channel, sent.operation_id)
            .reactions
            .len(),
        1
    );

    // The owner knows the original, but not the later self-delete: its kick keeps the former
    // and cuts the latter. The denial boundary allows ALLOWED_CLOCK_SKEW_MS, so the delete
    // must lie beyond that window to be cut. The disconnected author has not learned the
    // kick yet.
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room, author.id, 9_000)
        .unwrap();
    let delete_at = 9_000 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1;
    author
        .app
        .scoped_rooms()
        .delete_message(author.device(), room, channel, sent.operation_id, delete_at)
        .unwrap();
    let after_delete = operations(&author, room, RoomScopeKind::WRITER_LANE, Some(author.id));
    import(&author, &observer, room, after_delete.clone());
    assert!(matches!(
        view(&observer, room, channel, sent.operation_id).content,
        ScopedMessageContent::Deleted
    ));
    import(&author, &owner, room, after_delete);
    governance(&owner, &observer, room);

    let correct_order = view(&owner, room, channel, sent.operation_id);
    let tombstone_first = view(&observer, room, channel, sent.operation_id);
    assert!(
        matches!(
            correct_order.content,
            ScopedMessageContent::Available { .. }
        ),
        "the kick must keep the original"
    );
    assert!(
        matches!(
            tombstone_first.content,
            ScopedMessageContent::Available { .. }
        ),
        "the delayed cutoff must retract the tombstone"
    );
    assert_eq!(
        correct_order.reactions.len(),
        1,
        "the owner's reaction still has effect"
    );
    assert_eq!(
        tombstone_first.reactions.len(),
        correct_order.reactions.len(),
        "identical source records must not lose reactions when the provisional tombstone arrived first"
    );
    // Both arrival orders end with the same signed reaction records, not only equal chip counts.
    let retained = |account: &Account| {
        account
            .app
            .scoped_rooms()
            .reaction_states_for(room, channel, observer.id, &[sent.operation_id], (None, 65))
            .unwrap()
    };
    assert_eq!(retained(&observer), retained(&owner));
    assert_eq!(retained(&owner), signed_reactions);
}
