use super::*;
use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    ContentPinOwnerId, ContentPinReason, ContentPinReference, RoomScopedDeliveryChain,
    RoomScopedReadMarkerPosition,
};

fn chain(device: &Device, room: RoomId, channel: RoomChannelId) -> RoomScopedDeliveryChain {
    let membership = space_state(device, room)
        .channel_lane_basis(channel, device.account_id())
        .unwrap();
    RoomScopedDeliveryChain {
        room_id: room,
        scope_id: derive_room_scope_id(&authoring::writer_scope(
            room,
            channel,
            device.account_id(),
            membership,
        ))
        .unwrap(),
        author_device_id: device.device_id(),
        author_device_generation: device.device.generation(),
    }
}

fn marker(
    device: &Device,
    room: RoomId,
    channel: RoomChannelId,
) -> Option<RoomScopedReadMarkerPosition> {
    device
        .app
        .store()
        .room_scoped_read_marker(device.account_id(), room, channel)
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn committed_departure_without_prior_joined_record_still_reclaims_local_hints() {
    let owner = Device::create("lm18-unlisted-owner").await;
    let member = Device::create("lm18-unlisted-member").await;
    let base = test_now_ms();
    let (room, channel, _) = room_with_members(&owner, &[&member], base);
    send(
        &member,
        room,
        channel,
        "retained unlisted history",
        base + 100,
    );
    let incarnation = space_state(&member, room)
        .membership(member.account_id())
        .unwrap();
    let own_chain = chain(&member, room, channel);
    member
        .app
        .store()
        .raise_room_scoped_delivery_watermarks(&[(own_chain, 3)])
        .unwrap();
    assert!(
        member
            .app
            .scoped_rooms()
            .space_directory()
            .unwrap()
            .entries()
            .is_empty()
    );
    assert!(marker(&member, room, channel).is_some());
    let saved = history(&member, room, channel);
    member
        .app
        .scoped_rooms()
        .leave_space(&member.device, room, base + 200)
        .unwrap();
    let directory = member.app.scoped_rooms().space_directory().unwrap();
    assert!(directory.has_left(room, incarnation));
    assert!(directory.is_departed(room));
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap(),
        None
    );
    assert!(
        member
            .app
            .store()
            .room_scoped_delivery_watermarks(&[own_chain])
            .unwrap()
            .is_empty()
    );
    assert_eq!(history(&member, room, channel), saved);
}

fn history(device: &Device, room: RoomId, channel: RoomChannelId) -> Vec<(Vec<u8>, Vec<u8>)> {
    authoring::channel_writer_scopes(&device.app, room, channel)
        .unwrap()
        .into_iter()
        .flat_map(|scope| authoring::fetch_scope_operations(device.app.store(), scope).unwrap())
        .filter(|operation| operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE)
        .map(|operation| {
            let publication = decode_scoped_channel_publication(&operation).unwrap();
            let id = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
            let object = device.app.store().room_scoped_object(id).unwrap().unwrap();
            (
                hub_core::codec::encode_canonical_body(&operation).unwrap(),
                object.ciphertext,
            )
        })
        .collect()
}

async fn reopen(device: Device) -> Device {
    let Device {
        _dir,
        app,
        password,
        ..
    } = device;
    drop(app);
    let app = Arc::new(HubApp::open(Some(_dir.path())).unwrap());
    let identity = app.store().local_identity().unwrap().unwrap();
    let node = app
        .unlock_local_device_password(&VaultPassword::new(&password), 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    Device {
        _dir,
        app,
        identity,
        device: node.shared_signing_device(),
        password,
    }
}

#[tokio::test(start_paused = true)]
async fn departed_space_hints_are_reclaimed_at_leave_and_full_caps_recover_without_history_loss() {
    let owner = Device::create("lm18-owner").await;
    let member = Device::create("lm18-member").await;
    let base = test_now_ms();
    let (departed, channel, _) = room_with_members(&owner, &[&member], base);
    let (active, active_channel, _) = room_with_members(&member, &[], base + 100);
    send(
        &owner,
        departed,
        channel,
        "foreign author's history",
        base + 190,
    );
    import_room(&owner, &member, departed, channel);
    send(
        &member,
        departed,
        channel,
        "retained departed message",
        base + 200,
    );
    send(
        &member,
        active,
        active_channel,
        "retained active message",
        base + 300,
    );
    record_directory(&member);
    let held_marker = marker(&member, active, active_channel).unwrap();
    let departed_chain = chain(&member, departed, channel);
    let active_chain = chain(&member, active, active_channel);
    let foreign_chain = chain(&owner, departed, channel);
    let store = member.app.store();
    store
        .raise_room_scoped_delivery_watermarks(&[
            (departed_chain, 7),
            (active_chain, 9),
            (foreign_chain, 5),
        ])
        .unwrap();
    let foreign_position =
        RoomScopedReadMarkerPosition::new(base, RoomOperationId::from_bytes([73; 32]));
    store
        .advance_room_scoped_read_marker(owner.account_id(), departed, channel, foreign_position)
        .unwrap();
    // A saved file and its real pin metadata are independent of local read/delivery hints.
    let file = member._dir.path().join("retained-file.bin");
    std::fs::write(&file, b"retained file bytes").unwrap();
    let content = ContentId::from_bytes([67; 32]);
    let pin = store
        .content_pins()
        .add_reference(
            content,
            CiphertextBlobHash::from_bytes([68; 32]),
            19,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([69; 16]),
                reason: ContentPinReason::User,
                created_at_ms: base,
                expires_at_ms: None,
                retain_until_ms: u64::MAX,
            },
            base,
        )
        .unwrap();
    let saved_history = history(&member, departed, channel);
    store
        .fill_room_read_marker_capacity_for_test(member.account_id(), departed)
        .unwrap();
    store
        .fill_room_delivery_capacity_for_test(departed, departed_chain.scope_id, member.device_id())
        .unwrap();
    let new_channel = RoomChannelId::from_bytes([70; 32]);
    let position = RoomScopedReadMarkerPosition::new(base, RoomOperationId::from_bytes([71; 32]));
    assert!(matches!(
        store.advance_room_scoped_read_marker(member.account_id(), active, new_channel, position),
        Err(hub_store::RoomScopedReadMarkerError::QuotaExceeded)
    ));
    let fresh_chain = RoomScopedDeliveryChain {
        author_device_generation: 2,
        ..active_chain
    };
    assert!(matches!(
        store.raise_room_scoped_delivery_watermarks(&[(fresh_chain, 1)]),
        Err(hub_store::RoomScopedDeliveryError::QuotaExceeded)
    ));
    // Foreign account cleanup cannot delete this account's global delivery hints.
    assert!(
        !store
            .reclaim_departed_room_hints(
                owner.account_id(),
                store
                    .account_views()
                    .evidence_revision(owner.account_id())
                    .unwrap(),
                &BTreeSet::from([departed])
            )
            .unwrap()
    );
    let before_leave = store
        .account_views()
        .evidence_revision(member.account_id())
        .unwrap();
    member
        .app
        .scoped_rooms()
        .leave_space(&member.device, departed, base + 400)
        .unwrap();
    assert!(
        !store
            .reclaim_departed_room_hints(
                member.account_id(),
                before_leave,
                &BTreeSet::from([active])
            )
            .unwrap(),
        "stale evidence cannot reclaim newly active state"
    );
    assert_eq!(marker(&member, departed, channel), None);
    assert_eq!(
        store
            .room_scoped_read_marker(owner.account_id(), departed, channel)
            .unwrap(),
        Some(foreign_position)
    );
    assert_eq!(marker(&member, active, active_channel), Some(held_marker));
    assert_eq!(
        store
            .room_scoped_delivery_watermarks(&[departed_chain, active_chain, foreign_chain])
            .unwrap(),
        std::collections::BTreeMap::from([(active_chain, 9), (foreign_chain, 5)])
    );
    store
        .advance_room_scoped_read_marker(member.account_id(), active, new_channel, position)
        .unwrap();
    store
        .raise_room_scoped_delivery_watermarks(&[(fresh_chain, 1)])
        .unwrap();
    assert_eq!(history(&member, departed, channel), saved_history);
    assert_eq!(
        store.content_pins().get(content).unwrap(),
        Some(pin.clone())
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"retained file bytes");
    let member = reopen(member).await;
    member.app.scoped_rooms().space_directory().unwrap();
    assert_eq!(marker(&member, active, active_channel), Some(held_marker));
    assert_eq!(history(&member, departed, channel), saved_history);
    assert_eq!(
        member.app.store().content_pins().get(content).unwrap(),
        Some(pin)
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"retained file bytes");
}

#[tokio::test(start_paused = true)]
async fn sibling_left_and_restart_reclaim_only_proven_departures_and_keep_rejoined_rooms() {
    let seed = fresh_seed();
    let a = Device::import("lm18-sibling-a", &seed).await;
    let b = Device::import("lm18-sibling-b", &seed).await;
    pair(&a, &b);
    let owner = Device::create("lm18-sibling-owner").await;
    let base = test_now_ms();
    let (room, channel, _) = room_with_members(&owner, &[&a], base);
    let (active, active_channel, _) = room_with_members(&a, &[], base + 100);
    send(&a, room, channel, "retained on sibling", base + 200);
    send(&a, active, active_channel, "active on sibling", base + 300);
    record_directory(&a);
    sync_account_core(&a, &b);
    register(&b, &owner, room);
    import_room(&a, &b, room, channel);
    import_room(&a, &b, active, active_channel);
    b.app.scoped_rooms().space_directory().unwrap();
    assert!(
        b.app
            .scoped_rooms()
            .channel_read_marker(active, active_channel)
            .unwrap()
            .is_some()
    );
    assert!(
        b.app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap()
            .is_some()
    );
    let active_marker = marker(&b, active, active_channel).unwrap();
    let departed_marker = marker(&b, room, channel).unwrap();
    let departed_chain = chain(&a, room, channel);
    b.app
        .store()
        .raise_room_scoped_delivery_watermarks(&[(departed_chain, 4)])
        .unwrap();
    let saved = history(&b, room, channel);
    // A temporarily unreadable account document invalidates the view; a failed
    // directory read must preserve local hints, never interpret absence as LEFT.
    let core = AccountDocumentDescriptor::account_core(b.account_id()).unwrap();
    let documents = b.app.store().documents();
    let original = documents
        .get(b.account_id(), core.document_id)
        .unwrap()
        .unwrap();
    let damaged = documents
        .compare_and_replace(
            &original.descriptor,
            Some(original.revision),
            &original.heads,
            b"temporarily-unreadable-core",
        )
        .unwrap();
    assert!(b.app.scoped_rooms().space_directory().is_err());
    assert_eq!(marker(&b, room, channel), Some(departed_marker));
    assert_eq!(marker(&b, active, active_channel), Some(active_marker));
    documents
        .compare_and_replace(
            &original.descriptor,
            Some(damaged.revision),
            &original.heads,
            &original.bytes,
        )
        .unwrap();
    b.app.rebuild_account_view(b.account_id()).unwrap();
    a.app
        .scoped_rooms()
        .leave_space(&a.device, room, base + 400)
        .unwrap();
    // Import only account LEFT evidence. The sibling still holds its older Space state.
    sync_account_core(&a, &b);
    assert_eq!(marker(&b, room, channel), Some(departed_marker));
    let b = reopen(b).await;
    b.app.scoped_rooms().space_directory().unwrap();
    assert_eq!(marker(&b, room, channel), None);
    assert!(
        b.app
            .store()
            .room_scoped_delivery_watermarks(&[departed_chain])
            .unwrap()
            .is_empty()
    );
    assert_eq!(marker(&b, active, active_channel), Some(active_marker));
    assert_eq!(history(&b, room, channel), saved);
    assert_eq!(
        b.app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap(),
        None,
        "a cold API read must not bootstrap a departed position"
    );
    assert!(!b.app.scoped_rooms().mark_channel_caught_up(room, channel));
    let old_create: SignedRoomScopedOperation =
        hub_core::codec::decode_canonical_body(&saved[0].0).unwrap();
    assert!(
        b.app
            .scoped_rooms()
            .mark_channel_read(room, channel, old_create.unsigned.operation_id)
            .is_err(),
        "a public manual read must not recreate a departed marker"
    );
    assert_eq!(marker(&b, room, channel), None);
    assert!(
        b.app
            .scoped_rooms()
            .channel_read_marker(active, active_channel)
            .unwrap()
            .is_some()
    );
    // A real new acceptance of the same room creates a live directory incarnation.
    import_scope(&a, &owner, room, authoring::space_scope(room));
    let (acceptance, _) = admit(&owner, &a, room, base + 500);
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room,
            channel,
            RoomChannelAccessGrantee::Member {
                account_id: a.account_id(),
                membership_operation_id: acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            base + 540,
        )
        .unwrap();
    send(
        &owner,
        room,
        channel,
        "manager refreshes keys for rejoin",
        base + 550,
    );
    import_room(&owner, &a, room, channel);
    record_directory(&a);
    let directory = a.app.scoped_rooms().space_directory().unwrap();
    assert!(!directory.departed_rooms().contains(&room));
    send(
        &a,
        room,
        channel,
        "new read position after rejoin",
        base + 600,
    );
    let position = marker(&a, room, channel).unwrap();
    a.app
        .scoped_rooms()
        .mark_channel_read(room, channel, position.operation_id)
        .unwrap();
    a.app.scoped_rooms().space_directory().unwrap();
    assert_eq!(marker(&a, room, channel), Some(position));
}

#[tokio::test(start_paused = true)]
async fn ancillary_hint_cleanup_cas_miss_or_error_preserves_directory_visibility_and_retries() {
    let owner = Device::create("lm18-ancillary-owner").await;
    let member = Device::create("lm18-ancillary-member").await;
    let base = test_now_ms();
    let (departed, channel, _) = room_with_members(&owner, &[&member], base);
    let (active, active_channel, _) = room_with_members(&member, &[], base + 100);
    send(&member, departed, channel, "departed data", base + 200);
    send(&member, active, active_channel, "active data", base + 300);
    record_directory(&member);
    let old_position = marker(&member, departed, channel).unwrap();
    let active_position = marker(&member, active, active_channel).unwrap();
    let old_chain = chain(&member, departed, channel);
    member
        .app
        .scoped_rooms()
        .leave_space(&member.device, departed, base + 400)
        .unwrap();
    // Model lingering hints after the successful LEFT commit. The directory read
    // remains authoritative even when its independent reclamation cannot complete.
    let store = member.app.store();
    store
        .advance_room_scoped_read_marker(member.account_id(), departed, channel, old_position)
        .unwrap();
    store
        .raise_room_scoped_delivery_watermarks(&[(old_chain, 5)])
        .unwrap();
    *member
        .app
        .scoped_room_runtime
        .space_directory_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    for store_error in [false, true] {
        let directory = super::super::space_directory::read_directory_with_reclaimer(
            &member.app,
            |account, _, rooms| {
                assert_eq!(account, member.account_id());
                assert!(rooms.contains(&departed));
                assert!(!rooms.contains(&active));
                if store_error {
                    Err(hub_store::StoreError::Corrupt(
                        "modeled ancillary cleanup failure",
                    ))
                } else {
                    Ok(false)
                }
            },
        )
        .expect("ancillary failure must not hide a valid directory");
        assert!(
            directory
                .entries()
                .iter()
                .any(|entry| entry.room_id == active)
        );
        assert_eq!(marker(&member, departed, channel), Some(old_position));
        assert_eq!(
            marker(&member, active, active_channel),
            Some(active_position)
        );
        assert_eq!(
            store
                .room_scoped_delivery_watermarks(&[old_chain])
                .unwrap()
                .get(&old_chain),
            Some(&5)
        );
        assert!(
            member
                .app
                .scoped_room_runtime
                .space_directory_cache()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            "deferred cleanup must not become a completed cache hit"
        );
    }
    let directory = member.app.scoped_rooms().space_directory().unwrap();
    assert!(
        directory
            .entries()
            .iter()
            .any(|entry| entry.room_id == active)
    );
    assert_eq!(marker(&member, departed, channel), None);
    assert_eq!(
        marker(&member, active, active_channel),
        Some(active_position)
    );
    assert!(
        store
            .room_scoped_delivery_watermarks(&[old_chain])
            .unwrap()
            .is_empty()
    );
}
