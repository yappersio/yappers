//! A Space mirror fetching a file it never opened, over real Iroh: the member's cached mirror
//! runtime finds the reference it does not hold, takes the file from the owner, its holder,
//! through the account's ordinary scoped attachment fetch, and keeps it as mirror custody.

use super::*;
use crate::{
    AccountAttachmentFetcher,
    scoped_room::{CachedMirrorRuntime, MirrorFetchConfig, MirrorFiles, ScopedRoomSessionClient},
};
use hub_core::room_permissions::RoomPermissions;
use hub_store::{PhysicalBlobKey, PhysicalBlobOwnerKind};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mirror_member_gains_a_file_it_never_opened_from_its_holder() {
    // Authored before wall time: serving leases reject a future ledger timestamp.
    let base_ms = test_now_ms().saturating_sub(1_000);
    let owner = with_timeout(spawn_real_iroh_owner(0xE6)).await;
    let mirror = with_timeout(spawn_real_iroh_member("mirror-files-member")).await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Mirrored", base_ms)
        .unwrap()
        .room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "files", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let bytes: Vec<u8> = (0..9_000_u32).map(|index| (index % 251) as u8).collect();
    let sent = with_timeout(owner.app.scoped_rooms().send_with_attachments(
        &owner.device,
        &owner.blobs,
        room_id,
        channel_id,
        "for the mirror",
        vec![outgoing_attachment(
            source.path(),
            "mirrored.bin",
            "application/octet-stream",
            &bytes,
        )],
        owner.staging_dir.path(),
        base_ms + 30,
    ))
    .await
    .unwrap();
    let reference = message_attachment(
        &owner.app,
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .unwrap();
    let accept = bootstrap_mutual_membership(&owner, &mirror, room_id, base_ms);
    // A member may mirror with Space management (or the mirror permission).
    let mirrors = owner
        .app
        .scoped_rooms()
        .define_role(
            &owner.device,
            room_id,
            "Mirrors",
            RoomPermissions::MANAGE_SPACE,
            Default::default(),
            base_ms + 55,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .assign_role(
            &owner.device,
            room_id,
            mirrors,
            mirror.account_id,
            base_ms + 56,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: mirror.account_id,
                membership_operation_id: accept.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 60,
        )
        .unwrap();
    let session = establish_real_scoped_session(&owner, &mirror, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        message_attachment(
            &mirror.app,
            &mirror.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room_id]));
    let guards = Arc::new(ScopedAttachmentFetchGuards::default());
    let fetcher = AccountAttachmentFetcher::new(
        Arc::clone(&mirror.app),
        mirror.endpoint.clone(),
        Some(mirror.blobs.clone()),
        ScopedRoomSessionClient::clone(&mirror.sessions),
        Arc::clone(&guards),
        Arc::clone(&mirror.device),
        mirror.account_id,
    );
    let runtime = CachedMirrorRuntime::spawn(
        Arc::clone(&mirror.app),
        Arc::clone(&mirror.device),
        mirror.blobs.clone(),
        Some(MirrorFiles {
            source: Arc::new(fetcher),
            foreground: Arc::clone(&guards.foreground),
            config: MirrorFetchConfig {
                // This machine's free space is no part of the proof.
                volume: Arc::new(|_: &HubApp| None),
                ..MirrorFetchConfig::production()
            },
        }),
    )
    .expect("the mirror's runtime starts");
    let blob = PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
    let owners = || {
        mirror
            .app
            .store()
            .physical_blobs()
            .owners(blob, hub_store::MAX_PHYSICAL_BLOB_OWNERS)
            .unwrap()
    };
    with_timeout(wait_for(|| {
        // Wakes the runtime should a pass have run before the decrypt index was ready.
        mirror
            .app
            .scoped_room_runtime
            .notify_cached_mirror_changed(room_id);
        owners().iter().any(|owner| {
            owner.kind == PhysicalBlobOwnerKind::ScopedAttachmentMirror(reference.content_id)
        })
    }))
    .await;
    let copy = PhysicalBlobOwnerKind::ScopedAttachmentCopy(reference.content_id);
    assert!(
        !owners().iter().any(|owner| owner.kind == copy),
        "the fetched copy became mirror custody"
    );
    assert_eq!(
        message_attachment(
            &mirror.app,
            &mirror.device,
            room_id,
            channel_id,
            sent.operation_id
        )
        .unwrap()
        .state,
        ScopedAttachmentState::Available
    );
    assert_eq!(
        mirror
            .app
            .scoped_rooms()
            .mirror_status(room_id)
            .unwrap()
            .held_bytes,
        reference.ciphertext_bytes
    );
    let export = tempfile::tempdir().unwrap();
    let destination = export.path().join("mirrored.bin");
    with_timeout(mirror.app.scoped_rooms().export_scoped_attachment(
        &mirror.device,
        &mirror.blobs,
        room_id,
        channel_id,
        reference.origin_operation_id,
        &destination,
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), bytes);

    with_timeout(runtime.shutdown()).await.unwrap();
    let _ = session.stop().await;
    let _ = mirror.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    with_timeout(mirror.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
}
