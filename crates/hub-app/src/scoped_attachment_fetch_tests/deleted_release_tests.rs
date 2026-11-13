//! P6-S4 over real Iroh: a deleted message's file leaves every device that
//! kept it (coordinator decisions 1 and 2). The owner sends two files, each
//! in its own message. The member downloads the first (a copy), then turns
//! on mirroring and its cached runtime takes the second (a mirror's copy), as
//! `super::mirror_tests` does. Once the owner deletes both messages and the
//! deletes reach the member, both devices release their custody -- the
//! author's own uploads, the downloaded copy and the mirror's copy -- and a
//! collection after the grace removes every ciphertext from both disks. The
//! single-device cases are `crate::scoped_room`'s release tests.

use super::*;
use crate::{
    AccountAttachmentFetcher,
    scoped_room::{
        CachedMirrorRuntime, MirrorFetchConfig, MirrorFiles, ScopedRoomSessionClient,
        attachment_release::release_deleted_attachments,
    },
};
use hub_core::{ids::CiphertextBlobHash, room_permissions::RoomPermissions};
use hub_store::{PhysicalBlobKey, PhysicalBlobOwnerKind};

/// Releases `app`'s deleted files until `key` has no owner left; the
/// account's own content runtime may have released it first.
async fn released(app: &HubApp, key: PhysicalBlobKey) {
    with_timeout(async {
        loop {
            release_deleted_attachments(app, test_now_ms())
                .await
                .expect("the release pass runs");
            if app
                .store()
                .physical_blobs()
                .owners(key, hub_store::MAX_PHYSICAL_BLOB_OWNERS)
                .unwrap()
                .is_empty()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// Collects after the grace and proves every ciphertext of `hashes` left
/// `blobs`.
async fn collected(app: &HubApp, blobs: &FilesystemBlobStore, hashes: &[CiphertextBlobHash]) {
    let after_grace = test_now_ms() + hub_store::PHYSICAL_BLOB_GC_GRACE_MS + 1_000;
    // A fetched copy keeps its one-hour resume lease, which a real collection
    // after the 24 h grace never meets: it is over here as it would be then.
    for hash in hashes {
        blobs.expire_download_for_test(*hash).await.unwrap();
    }
    let pass = crate::collect_content_gc_pass(app, blobs, after_grace, 16).await;
    assert!(pass.stopped.is_none(), "{pass:?}");
    for hash in hashes {
        assert!(matches!(
            blobs.ciphertext_status(*hash).await.unwrap(),
            hub_net::CiphertextBlobStatus::Missing
        ));
        assert!(
            app.store()
                .physical_blobs()
                .get(PhysicalBlobKey::from_bytes(*hash.as_bytes()))
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_messages_file_leaves_the_author_and_a_mirror() {
    // Authored before wall time: serving leases reject a future ledger timestamp.
    let base_ms = test_now_ms().saturating_sub(1_000);
    let owner = with_timeout(spawn_real_iroh_owner(0xE7)).await;
    let mirror = with_timeout(spawn_real_iroh_member("p6s4-mirror-member")).await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Released", base_ms)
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
    let mut sent = Vec::new();
    for (marker, name) in [(241_u32, "downloaded.bin"), (239, "mirrored.bin")] {
        let bytes: Vec<u8> = (0..9_000_u32).map(|index| (index % marker) as u8).collect();
        let message = with_timeout(owner.app.scoped_rooms().send_with_attachments(
            &owner.device,
            &owner.blobs,
            room_id,
            channel_id,
            "deleted later",
            vec![outgoing_attachment(
                source.path(),
                name,
                "application/octet-stream",
                &bytes,
            )],
            owner.staging_dir.path(),
            base_ms + 30 + u64::from(marker),
        ))
        .await
        .unwrap()
        .operation_id;
        let reference =
            message_attachment(&owner.app, &owner.device, room_id, channel_id, message).unwrap();
        sent.push((message, reference));
    }
    let (downloaded, mirrored) = (&sent[0], &sent[1]);
    let accept = bootstrap_mutual_membership(&owner, &mirror, room_id, base_ms);
    let mirrors = owner
        .app
        .scoped_rooms()
        .define_role(
            &owner.device,
            room_id,
            "Mirrors",
            RoomPermissions::MANAGE_SPACE,
            Default::default(),
            base_ms + 355,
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
            base_ms + 356,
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
            base_ms + 360,
        )
        .unwrap();
    let session = establish_real_scoped_session(&owner, &mirror, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        sent.iter().all(|(message, _)| {
            message_attachment(&mirror.app, &mirror.device, room_id, channel_id, *message)
                .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
        })
    }))
    .await;
    let guards = Arc::new(ScopedAttachmentFetchGuards::default());
    with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&mirror.app),
        &mirror.endpoint,
        &mirror.blobs,
        &mirror.sessions,
        &guards,
        &mirror.device,
        room_id,
        channel_id,
        downloaded.0,
        downloaded.1.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&downloaded.1)),
    ))
    .await
    .expect("the member downloads the first file");

    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room_id]));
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
                volume: Arc::new(|_: &HubApp| None),
                ..MirrorFetchConfig::production()
            },
        }),
    )
    .expect("the mirror's runtime starts");
    let key = |reference: &ScopedMessageAttachmentReference| {
        PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes())
    };
    let member_owners = |reference: &ScopedMessageAttachmentReference| {
        mirror
            .app
            .store()
            .physical_blobs()
            .owners(key(reference), hub_store::MAX_PHYSICAL_BLOB_OWNERS)
            .unwrap()
            .into_iter()
            .map(|owner| owner.kind)
            .collect::<Vec<_>>()
    };
    with_timeout(wait_for(|| {
        mirror
            .app
            .scoped_room_runtime
            .notify_cached_mirror_changed(room_id);
        member_owners(&mirrored.1)
            == vec![PhysicalBlobOwnerKind::ScopedAttachmentMirror(
                mirrored.1.content_id,
            )]
    }))
    .await;
    assert!(
        member_owners(&downloaded.1).contains(&PhysicalBlobOwnerKind::ScopedAttachmentCopy(
            downloaded.1.content_id
        )),
        "the download stays a copy, which the mirror may hold too"
    );

    for (message, _) in &sent {
        owner
            .app
            .scoped_rooms()
            .delete_message(&owner.device, room_id, channel_id, *message, test_now_ms())
            .unwrap();
    }
    with_timeout(wait_for(|| {
        sent.iter().all(|(message, _)| {
            message_is_deleted(&mirror.app, &mirror.device, room_id, channel_id, *message)
        })
    }))
    .await;

    for (_, reference) in &sent {
        released(&owner.app, key(reference)).await;
        released(&mirror.app, key(reference)).await;
    }
    // M11: the enabled mirror keeps no interest in, and counts no bytes of, a file nothing
    // references any more.
    let store = mirror.app.store();
    assert!(
        store
            .mirror_interest_observation(room_id, mirrored.1.content_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(store.mirror_room_held_bytes(room_id).unwrap(), 0);
    with_timeout(runtime.shutdown()).await.unwrap();
    let _ = session.stop().await;
    let _ = mirror.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    with_timeout(mirror.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
    // Collected once nothing serves or fetches any more.
    let hashes: Vec<CiphertextBlobHash> = sent
        .iter()
        .map(|(_, reference)| reference.ciphertext_blob_hash)
        .collect();
    collected(&owner.app, &owner.blobs, &hashes).await;
    collected(&mirror.app, &mirror.blobs, &hashes).await;
}
