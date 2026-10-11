//! T50: a Space avatar held only by another authorized device of this account.
//! The provider and requester use real LocalOnly Iroh endpoints, real scoped
//! permit exchange and the production Blob GET interceptor. Governance pairing
//! and the Space genesis are bootstrapped locally; the avatar itself arrives
//! through the live sibling sync session, never a manual avatar import.

use hub_crypto::{AccountMnemonic, OsEntropy};
use hub_net::{ScopedAttachmentPermitAuthority, SpaceBlobFetchPreparation};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use super::*;
use crate::pairing_authorization::load_current_governance;

pub(super) fn merge_sibling_governance(
    into: &Arc<HubApp>,
    from: &Arc<HubApp>,
    account_id: AccountId,
) {
    let mut operations = load_current_governance(into.store(), account_id)
        .expect("load this device's account governance")
        .operations()
        .to_vec();
    for operation in load_current_governance(from.store(), account_id)
        .expect("load the sibling's account governance")
        .operations()
    {
        if !operations
            .iter()
            .any(|held| held.unsigned.governance_op_id == operation.unsigned.governance_op_id)
        {
            operations.push(operation.clone());
        }
    }
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = validate_complete_governance(account_id, &operations)
        .expect("validate the merged sibling governance");
    let manifest = complete
        .authority_snapshot()
        .expect("merged account authority")
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, &operations)
        .expect("validate the paired manifest");
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .expect("paired manifest is present");
    into.store()
        .merge_governance_with_manifest(&operations, &validated)
        .expect("persist the paired governance");
    into.rebuild_current_account_authority(account_id)
        .expect("refresh the current device authority");
    into.rebuild_account_view(account_id)
        .expect("refresh the account's device view");
}

async fn wait_for_real_sibling(
    sessions: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    device_id: hub_core::ids::DeviceId,
) {
    let deadline = tokio::time::Instant::now() + OPERATION_TIMEOUT;
    loop {
        if sessions.sibling_peers(room_id).await.contains(&device_id) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the actual sibling device never became a live session"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct SiblingAvatarFixture {
    owner: RealIrohOwner,
    requester: RealIrohMember,
    provider_handle: ScopedSyncHandle,
    room_id: RoomId,
    avatar_operation_id: RoomOperationId,
    source_bytes: Vec<u8>,
    base_ms: u64,
}

impl SiblingAvatarFixture {
    async fn shutdown(self) {
        let _ = self.provider_handle.stop().await;
        let _ = self.requester.sessions.shutdown().await;
        self.owner.content_runtime.shutdown().await;
        self.owner.server.shutdown().await.unwrap();
        with_timeout(self.requester.endpoint.close()).await;
        with_timeout(self.owner.mailbox_endpoint.close()).await;
    }
}

async fn sibling_avatar_fixture(mailbox_marker: u8, avatar_marker: u8) -> SiblingAvatarFixture {
    let seed = AccountMnemonic::generate(&mut OsEntropy)
        .expect("generate a fresh account seed")
        .expose_words()
        .to_string();
    let owner = with_timeout(spawn_real_iroh_owner_with_seed(mailbox_marker, Some(&seed))).await;
    let requester = with_timeout(spawn_real_iroh_member_with_seed(
        "t50-sibling-requester",
        accept_only_fanout(),
        Some(&seed),
    ))
    .await;
    assert_eq!(owner.account_id, requester.account_id);
    assert_ne!(owner.device.device_id(), requester.device.device_id());
    assert_ne!(
        owner.server.identity().iroh_endpoint_id(),
        requester
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .iroh_endpoint_id()
    );
    merge_sibling_governance(&owner.app, &requester.app, owner.account_id);
    merge_sibling_governance(&requester.app, &owner.app, owner.account_id);

    // All authored offsets (+3s at most) precede the real serving clock.
    // Physical custody correctly rejects a lease older than its last mutation.
    let base_ms = test_now_ms().saturating_sub(5_000);
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Sibling-only avatar", base_ms)
        .expect("create a Space belonging to the shared account")
        .room_id;
    // Only the genesis is copied to establish the room. There is no avatar
    // operation yet and neither a member invite nor any channel access grant.
    let genesis = space_scope_operations_for_tests(owner.app.store(), room_id).unwrap();
    requester
        .app
        .scoped_rooms()
        .import_operations(room_id, genesis, Vec::new())
        .expect("bootstrap the Space genesis on the sibling");

    let source_bytes = avatar_png(avatar_marker);
    let avatar_operation_id = with_timeout(owner.app.scoped_rooms().set_space_avatar(
        &owner.device,
        &owner.blobs,
        room_id,
        source_bytes.clone(),
        owner.staging_dir.path(),
        base_ms + 30,
    ))
    .await
    .expect("the sole ciphertext holder sets a real PNG avatar");
    assert!(
        requester
            .app
            .scoped_rooms()
            .current_space_avatar_reference(room_id)
            .unwrap()
            .is_none(),
        "the requester has not manually imported the avatar operation"
    );

    let link = with_timeout(
        IrohScopedDialer::new(owner.server.endpoint().clone())
            .dial(requester.endpoint.addr(), ALPN_ROOM_SCOPED_SESSION),
    )
    .await
    .expect("the holder dials the authorized sibling's actual endpoint");
    let session = with_timeout(scoped_session_initiate(
        &owner.app,
        link.clone(),
        room_id,
        &owner.device,
        base_ms + 1_000,
    ))
    .await
    .expect("the sibling's real device proof passes the scoped handshake");
    assert_eq!(session.visibility, ScopedSessionVisibility::Member);
    let provider_handle = with_timeout(establish_and_join_scoped_session(
        Arc::clone(&owner.app),
        link,
        session,
        Arc::clone(&owner.device),
        None,
        base_ms + 1_000,
    ))
    .await
    .expect("start the real scoped sync session with the sibling");
    with_timeout(wait_for_real_sibling(
        &requester.sessions,
        room_id,
        owner.device.device_id(),
    ))
    .await;
    with_timeout(wait_for(|| {
        requester
            .app
            .scoped_rooms()
            .current_space_avatar_reference(room_id)
            .ok()
            .flatten()
            .is_some_and(|reference| {
                reference.avatar_operation_id == avatar_operation_id && !reference.available
            })
    }))
    .await;
    assert!(requester.sessions.connected_peers(room_id).await.is_empty());
    let providers = requester
        .sessions
        .connected_attachment_providers(room_id)
        .await;
    assert_eq!(
        providers.len(),
        1,
        "the only provider is the live sibling device"
    );
    assert_eq!(providers[0].account_id(), owner.account_id);

    SiblingAvatarFixture {
        owner,
        requester,
        provider_handle,
        room_id,
        avatar_operation_id,
        source_bytes,
        base_ms,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sibling_alone_serves_space_avatar_over_real_iroh_then_replace_and_clear() {
    let fixture = sibling_avatar_fixture(0xD1, 0x61).await;
    let guards = ScopedAttachmentFetchGuards::default();
    let before = fixture
        .requester
        .app
        .scoped_rooms()
        .current_space_avatar_reference(fixture.room_id)
        .unwrap()
        .unwrap();
    assert!(!before.available);
    assert!(matches!(
        with_timeout(
            fixture
                .requester
                .blobs
                .prepare_space_blob_fetch(before.ciphertext_blob_hash, before.ciphertext_bytes,)
        )
        .await
        .unwrap(),
        SpaceBlobFetchPreparation::Remote(_)
    ));
    let first = with_timeout(fetch_scoped_space_avatar_ciphertext(
        Arc::clone(&fixture.requester.app),
        &fixture.requester.endpoint,
        &fixture.requester.blobs,
        &fixture.requester.sessions,
        &guards,
        fixture.room_id,
    ))
    .await
    .expect("fetch the avatar from the sole same-account sibling holder");
    assert_eq!(first.provider_account_id, Some(fixture.owner.account_id));
    assert_eq!(first.avatar_operation_id, fixture.avatar_operation_id);
    assert_eq!(first.content_id, before.content_id);
    assert_eq!(first.ciphertext_blob_hash, before.ciphertext_blob_hash);
    assert_eq!(first.ciphertext_bytes, before.ciphertext_bytes);
    let image = with_timeout(
        fixture
            .requester
            .app
            .scoped_rooms()
            .space_avatar_image(&fixture.requester.blobs, fixture.room_id),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(image.encoded, fixture.source_bytes);
    assert_eq!((image.pixel_width, image.pixel_height), (2, 3));
    assert_eq!(image.media_type, "image/png");
    assert!(
        fixture
            .requester
            .app
            .scoped_rooms()
            .current_space_avatar_reference(fixture.room_id)
            .unwrap()
            .unwrap()
            .available
    );

    let replacement = avatar_png(0x62);
    let replacement_operation_id = with_timeout(fixture.owner.app.scoped_rooms().set_space_avatar(
        &fixture.owner.device,
        &fixture.owner.blobs,
        fixture.room_id,
        replacement.clone(),
        fixture.owner.staging_dir.path(),
        fixture.base_ms + 2_000,
    ))
    .await
    .unwrap();
    with_timeout(wait_for(|| {
        fixture
            .requester
            .app
            .scoped_rooms()
            .current_space_avatar_reference(fixture.room_id)
            .ok()
            .flatten()
            .is_some_and(|reference| {
                reference.avatar_operation_id == replacement_operation_id && !reference.available
            })
    }))
    .await;
    assert!(
        fixture
            .requester
            .sessions
            .connected_peers(fixture.room_id)
            .await
            .is_empty()
    );
    assert!(
        fixture
            .requester
            .sessions
            .sibling_peers(fixture.room_id)
            .await
            .contains(&fixture.owner.device.device_id())
    );
    let second = with_timeout(fetch_scoped_space_avatar_ciphertext(
        Arc::clone(&fixture.requester.app),
        &fixture.requester.endpoint,
        &fixture.requester.blobs,
        &fixture.requester.sessions,
        &guards,
        fixture.room_id,
    ))
    .await
    .expect("fetch the replacement through the same real sibling session");
    assert_eq!(second.avatar_operation_id, replacement_operation_id);
    assert_ne!(second.content_id, first.content_id);
    assert_eq!(
        with_timeout(
            fixture
                .requester
                .app
                .scoped_rooms()
                .space_avatar_image(&fixture.requester.blobs, fixture.room_id,)
        )
        .await
        .unwrap()
        .unwrap()
        .encoded,
        replacement
    );

    fixture
        .owner
        .app
        .scoped_rooms()
        .clear_space_avatar(
            &fixture.owner.device,
            fixture.room_id,
            fixture.base_ms + 3_000,
        )
        .unwrap();
    with_timeout(wait_for(|| {
        fixture
            .requester
            .app
            .scoped_rooms()
            .current_space_avatar_reference(fixture.room_id)
            .is_ok_and(|reference| reference.is_none())
    }))
    .await;
    assert!(
        with_timeout(
            fixture
                .requester
                .app
                .scoped_rooms()
                .space_avatar_image(&fixture.requester.blobs, fixture.room_id,)
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(
        fixture
            .requester
            .app
            .scoped_rooms()
            .list_spaces()
            .unwrap()
            .into_iter()
            .find(|space| space.room_id == fixture.room_id)
            .unwrap()
            .avatar
            .is_none()
    );
    fixture.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sibling_avatar_get_is_refused_when_requester_is_revoked_after_real_permit_grant() {
    let fixture = sibling_avatar_fixture(0xD2, 0x63).await;
    let reference = fixture
        .requester
        .app
        .scoped_rooms()
        .current_space_avatar_reference(fixture.room_id)
        .unwrap()
        .unwrap();
    let SpaceBlobFetchPreparation::Remote(prepared) = with_timeout(
        fixture
            .requester
            .blobs
            .prepare_space_blob_fetch(reference.ciphertext_blob_hash, reference.ciphertext_bytes),
    )
    .await
    .unwrap() else {
        panic!("the requesting sibling must have no local ciphertext");
    };
    let providers = fixture
        .requester
        .sessions
        .connected_attachment_providers(fixture.room_id)
        .await;
    assert_eq!(providers.len(), 1);
    let grant = with_timeout(
        fixture
            .requester
            .sessions
            .request_attachment_permit_from_provider(
                fixture.room_id,
                providers[0],
                reference.avatar_operation_id,
                prepared.intent().chunk_ranges.clone(),
            ),
    )
    .await
    .expect("a currently active sibling receives a real scoped permit");
    assert_eq!(
        grant.provider_endpoint_id,
        fixture.owner.server.identity().iroh_endpoint_id()
    );
    assert_eq!(grant.grant.content_id, reference.content_id);
    assert_eq!(
        grant.grant.ciphertext_blob_hash,
        reference.ciphertext_blob_hash
    );
    assert_eq!(grant.grant.ciphertext_bytes, reference.ciphertext_bytes);

    let requester_endpoint = fixture
        .requester
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .iroh_endpoint_id();
    let authority = ScopedAttachmentPermitAuthority {
        requester_account_id: fixture.requester.account_id,
        requester_endpoint_id: requester_endpoint,
        room_id: fixture.room_id,
        channel_id: None,
        origin_operation_id: reference.avatar_operation_id,
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    assert!(
        fixture
            .owner
            .app
            .scoped_rooms()
            .revalidate_scoped_attachment_permit(&authority)
            .unwrap()
    );
    let devices = fixture.owner.app.devices();
    let revoke = devices
        .prepare_revoke(
            fixture.requester.device.device_id(),
            fixture.requester.device.generation(),
        )
        .expect("prepare revocation of the actual requesting sibling");
    devices
        .commit_revoke(
            fixture.owner.app.unlock_local_root_windows().unwrap(),
            revoke,
        )
        .expect("commit the requester revocation after the real permit was granted");
    assert!(
        !fixture
            .owner
            .app
            .scoped_rooms()
            .revalidate_scoped_attachment_permit(&authority)
            .unwrap()
    );
    assert!(
        fixture
            .owner
            .app
            .scoped_rooms()
            .current_space_avatar_reference(fixture.room_id)
            .unwrap()
            .unwrap()
            .available,
        "the provider still holds the same current avatar"
    );

    // The previously granted intent is actually redeemed from that same
    // authenticated endpoint. Refusal comes from fresh provider authority,
    // not an invented endpoint, absent custody or a stale avatar operation.
    let connection = with_timeout(
        fixture
            .requester
            .endpoint
            .connect(fixture.owner.server.endpoint().addr(), iroh_blobs::ALPN),
    )
    .await
    .expect("connect the still-bound revoked requester to the real Blob ALPN");
    let result = with_timeout(
        fixture
            .requester
            .blobs
            .execute_space_blob_fetch(connection, prepared),
    )
    .await;
    assert!(
        result.is_err(),
        "the pre-revocation permit must not authorize a Blob GET after revocation"
    );
    assert!(
        !fixture
            .requester
            .app
            .scoped_rooms()
            .current_space_avatar_reference(fixture.room_id)
            .unwrap()
            .unwrap()
            .available
    );
    assert!(matches!(
        with_timeout(
            fixture.requester.blobs.prepare_space_blob_fetch(
                reference.ciphertext_blob_hash,
                reference.ciphertext_bytes,
            )
        )
        .await
        .unwrap(),
        SpaceBlobFetchPreparation::Remote(_)
    ));
    fixture.shutdown().await;
}
