//! In-process tests for ADR 0055 plan slice S23b2 (decision 21): the
//! attachment local path -- author, project and export -- exercised purely
//! through [`super::ScopedRoomUseCases`] and a real [`FilesystemBlobStore`]
//! on a temp directory, the same way [`super::account_room_join_tests`]
//! builds one. No network session anywhere in this file, matching
//! `super::projection_tests`'s own scope; unlike that (entirely synchronous)
//! file, every test here is `#[tokio::test]`, since
//! [`super::ScopedRoomUseCases::send_with_attachments`]/
//! [`super::ScopedRoomUseCases::export_scoped_attachment`] are themselves
//! `async fn` (they call `FilesystemBlobStore`'s own async API).
//!
//! `TestAccount`/`setup_owned_channel` are a trimmed, independent copy of
//! `projection_tests`'s own same-named helpers -- that file's own doc
//! comment already explains why sibling test modules in this crate each
//! keep their own copy rather than sharing one across a module boundary
//! neither needs to cross for any other reason.
//!
//! ADR 0055 plan slice S23d's own tests call
//! [`super::ScopedRoomUseCases::stage_attachments`] and
//! [`super::ScopedRoomUseCases::commit_staged_attachments`] separately,
//! with other work between the two. Of the two changes a commit must
//! refuse, the one this file's single-account setup reaches is an epoch
//! rotation, which [`rotate_channel_epoch`] builds by hand: the app itself
//! rotates a channel only once a member lost access to it (ADR 0055 plan
//! slice S32).

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_message_payload::{
        CHANNEL_MESSAGE_ATTACHMENT_REFS, ChannelMessageAttachmentReference, ChannelMessagePayload,
        ChannelMessageText,
    },
    channel_object::{ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody},
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::encode_canonical_body,
    content::ContentFileName,
    ids::{ContentId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, RoomScopedControlAction,
    },
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::{ContentType, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy, VaultPassword};
use hub_net::{FilesystemBlobStore, MemoryNetwork};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};

use crate::{
    AUTO_ATTACHMENT_FETCH_BYTES, AttachmentFetchIntent, AttachmentFetchIntentError,
    AttachmentFetchMetadata, AttachmentFetchPurpose, HubApp, InitialVaultProtector,
    ScopedAttachmentFetchError, UnlockedLocalDevice, preflight_scoped_attachment_fetch,
};

use super::{
    ScopedOutgoingAttachment, ScopedRoomError, authoring, derived, governance, index,
    projection::{
        self, ScopedAttachmentState, ScopedMessageAttachmentReference, ScopedMessageContent,
        ScopedMessagePageRequest,
    },
};

mod commit_point_tests;
mod custody_race_tests;
mod mirror_busy_tests;
mod mirror_fetch_tests;
mod release_tests;

struct TestAccount {
    _dir: tempfile::TempDir,
    _staging_dir: tempfile::TempDir,
    app: Arc<HubApp>,
    /// Unused by this file's own tests today (every account id this file
    /// needs comes back out of `ScopedRoomUseCases::local_account_authority`
    /// instead), kept for parity with `super::projection_tests::TestAccount`'s
    /// own shape.
    _identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    blobs: FilesystemBlobStore,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let blobs = FilesystemBlobStore::load(dir.path().join("blobs"))
            .await
            .expect("load blob store");
        let staging_dir = tempfile::tempdir().expect("create staging directory");
        Self {
            _dir: dir,
            _staging_dir: staging_dir,
            app,
            _identity: identity,
            unlocked,
            blobs,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn staging_dir(&self) -> &std::path::Path {
        self._staging_dir.path()
    }
}

/// Creates a Space and one channel as `owner` alone, with its writer lane
/// already open -- the exact minimal setup `super::projection_tests`'s own
/// same-named helper builds (see that file's own doc comment for why: the
/// owner already holds its own self-sealed epoch key grant from
/// `create_channel`, so it can send to itself with no cross-account epoch
/// delivery required). Consumes `base_ms .. base_ms + 20`.
fn setup_owned_channel(owner: &TestAccount, base_ms: u64) -> (RoomId, RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 20)
        .unwrap();
    (room_id, channel_id)
}

fn write_source_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write test source file");
    path
}

fn outgoing_attachment(
    dir: &std::path::Path,
    name: &str,
    media_type: &str,
    bytes: &[u8],
) -> ScopedOutgoingAttachment {
    ScopedOutgoingAttachment {
        source_path: write_source_file(dir, name, bytes),
        file_name: ContentFileName::new(name.to_owned()).unwrap(),
        media_type: ContentType::new(media_type.to_owned()).unwrap(),
    }
}

/// The sync status's file row: staging reports the plaintext bytes it reads,
/// as deltas that add up to the file exactly.
#[tokio::test]
async fn staging_reports_the_file_bytes_it_reads() {
    let owner = TestAccount::create("sync-upload-progress").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source = tempfile::tempdir().unwrap();
    let bytes = vec![0x5a_u8; 256 * 1_024];
    let progress = Arc::new(AtomicU64::new(0));
    let reported = Arc::clone(&progress);
    let staged = owner
        .app
        .scoped_rooms()
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            vec![outgoing_attachment(
                source.path(),
                "clip.bin",
                "application/octet-stream",
                &bytes,
            )],
            1_100,
            Some(Arc::new(move |delta| {
                reported.fetch_add(delta, Ordering::Relaxed);
            })),
        )
        .await
        .unwrap();
    assert_eq!(progress.load(Ordering::Relaxed), bytes.len() as u64);
    drop(staged);
}

#[tokio::test]
async fn attachment_permit_requires_a_live_reference_in_the_requesters_history() {
    use hub_core::{
        room_permissions::RoomHistoryEntitlement,
        room_scoped_session::{
            RoomScopedAttachmentPermitRefusal, RoomScopedAttachmentPermitResult,
        },
        space_blob_get::{SpaceBlobChunkRange, SpaceBlobChunkRanges},
    };
    let owner = TestAccount::create("n01-owner").await;
    let from_grant = TestAccount::create("n01-from-grant").await;
    let retained = TestAccount::create("n01-retained").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1000);
    let source = tempfile::tempdir().unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "old file",
            vec![outgoing_attachment(
                source.path(),
                "old.bin",
                "application/octet-stream",
                b"same epoch old attachment",
            )],
            1100,
        )
        .await
        .unwrap();
    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let view = page
        .messages
        .iter()
        .find(|view| view.create_operation_id == sent.operation_id)
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = &view.content else {
        panic!("old reference must be available")
    };
    let reference = attachments[0].clone();
    let epoch = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap();
    for (member, history, base) in [
        // Past the clock-skew margin after the attachment (HUNT-sync-3/4), so it lies below the
        // FROM_GRANT joiner's history floor.
        (&from_grant, RoomHistoryEntitlement::FROM_GRANT, 400_000),
        (&retained, RoomHistoryEntitlement::ALL_RETAINED, 400_100),
    ] {
        let uses = owner.app.scoped_rooms();
        uses.set_history_policy(owner.device(), room_id, history, base)
            .unwrap();
        uses.register_account_authority(
            member
                .app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
        member
            .app
            .scoped_rooms()
            .register_account_authority(uses.local_account_authority(room_id).unwrap());
        // The second invite causally follows the first invitee's acceptance.
        // Its importer must validate that author's actual account authority too.
        if member._identity.account_id() != from_grant._identity.account_id() {
            member.app.scoped_rooms().register_account_authority(
                from_grant
                    .app
                    .scoped_rooms()
                    .local_account_authority(room_id)
                    .unwrap(),
            );
        }
        let ticket = uses
            .invite(
                owner.device(),
                room_id,
                member._identity.account_id(),
                base + 10,
            )
            .unwrap();
        let operations =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .unwrap();
        let invite_id = ticket.invite_operation.unsigned.operation_id;
        assert!(
            operations
                .iter()
                .any(|operation| operation.unsigned.operation_id == invite_id),
            "the owner must export the just-committed invite {invite_id:?}"
        );
        let imported = member
            .app
            .scoped_rooms()
            .import_operations(room_id, operations, Vec::new())
            .unwrap();
        let space_id =
            hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room_id)).unwrap();
        assert!(
            member
                .app
                .store()
                .room_scoped_durable_operation(space_id, invite_id)
                .unwrap()
                .is_some(),
            "the joiner must hold the exported invite before signing acceptance: {imported:?}"
        );
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), &ticket, base + 20)
            .unwrap();
        let acceptance = member
            .app
            .scoped_rooms()
            .accept_join(member.device(), &ticket, request, base + 30)
            .unwrap_or_else(|error| panic!("acceptance of durable invite {invite_id:?} failed after import {imported:?}: {error:?}"));
        uses.import_operations(room_id, vec![acceptance], Vec::new())
            .unwrap();
    }
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .channel_current_epoch_id(room_id, channel_id)
            .unwrap(),
        epoch,
        "joining did not rotate the original epoch"
    );
    let ranges =
        SpaceBlobChunkRanges::new(vec![SpaceBlobChunkRange::new(0, None).unwrap()]).unwrap();
    let grant = |member: &TestAccount| {
        owner
            .app
            .scoped_rooms()
            .grant_scoped_attachment_permit(
                room_id,
                member._identity.account_id(),
                member._identity.iroh_endpoint_id(),
                reference.origin_operation_id,
                ranges.clone(),
                owner.device(),
                400_500,
            )
            .unwrap()
    };
    assert_eq!(
        grant(&from_grant),
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_LIVE)
    );
    assert!(matches!(
        grant(&retained),
        RoomScopedAttachmentPermitResult::Granted(_)
    ));
    let authority = hub_net::ScopedAttachmentPermitAuthority {
        requester_account_id: from_grant._identity.account_id(),
        requester_endpoint_id: from_grant._identity.iroh_endpoint_id(),
        room_id,
        channel_id: Some(channel_id),
        origin_operation_id: reference.origin_operation_id,
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    assert!(
        !owner
            .app
            .scoped_rooms()
            .revalidate_scoped_attachment_permit(&authority)
            .unwrap(),
        "an old unsafe reservation cannot pass GET revalidation"
    );
    let (reshare, object) =
        build_message_with_attachment_reference(&owner, room_id, channel_id, &reference, 400_200);
    let visible_reference = reshare.unsigned.operation_id;
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![reshare], vec![object])
        .unwrap();
    assert!(
        matches!(
            grant(&from_grant),
            RoomScopedAttachmentPermitResult::Granted(_)
        ),
        "a new visible message may re-share an old origin"
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .revalidate_scoped_attachment_permit(&authority)
            .unwrap()
    );
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            visible_reference,
            400_600,
        )
        .unwrap();
    assert!(
        !owner
            .app
            .scoped_rooms()
            .revalidate_scoped_attachment_permit(&authority)
            .unwrap(),
        "the still-live hidden old reference cannot sustain a transfer after the visible re-share is deleted"
    );
}

/// R05: a repeated permit request and a request over the permit book's
/// quota are both answered, never a hard error -- the session loop ends on
/// any `Err` from the grant. The owner asks itself, the same-account
/// sibling path, so no second account or network session is needed.
#[tokio::test]
async fn duplicate_and_over_quota_permit_requests_are_answered_not_errors() {
    use hub_core::{
        room_scoped_session::{
            RoomScopedAttachmentPermitRefusal, RoomScopedAttachmentPermitResult,
        },
        space_blob_get::{SpaceBlobChunkRange, SpaceBlobChunkRanges},
    };
    // `hub_net`'s per-endpoint permit quota
    // (`SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT`).
    const ENDPOINT_PERMITS: u64 = 32;
    let owner = TestAccount::create("r05-permit-owner").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source = tempfile::tempdir().unwrap();
    owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![outgoing_attachment(
                source.path(),
                "permit.bin",
                "application/octet-stream",
                b"asked for more than once",
            )],
            1_100,
        )
        .await
        .unwrap();
    let origin_operation_id = sent_attachment_origin(&owner, room_id, channel_id);
    // Each start chunk is a distinct intent, so a distinct permit.
    let grant = |start_chunk: u64| {
        let range = SpaceBlobChunkRange::new(start_chunk, None).unwrap();
        let ranges = SpaceBlobChunkRanges::new(vec![range]).unwrap();
        owner.app.scoped_rooms().grant_scoped_attachment_permit(
            room_id,
            owner._identity.account_id(),
            owner._identity.iroh_endpoint_id(),
            origin_operation_id,
            ranges,
            owner.device(),
            2_000,
        )
    };

    let first = grant(0).unwrap();
    assert!(
        matches!(first, RoomScopedAttachmentPermitResult::Granted(_)),
        "{first:?}"
    );
    assert_eq!(
        grant(0).unwrap(),
        first,
        "a duplicate request is answered with the outstanding grant"
    );
    for start_chunk in 1..ENDPOINT_PERMITS {
        assert_eq!(grant(start_chunk).unwrap(), first);
    }
    assert_eq!(
        grant(ENDPOINT_PERMITS).unwrap(),
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::BUSY),
        "a full permit book answers busy instead of failing"
    );
    assert_eq!(
        grant(0).unwrap(),
        first,
        "an outstanding permit is still answered while the book is full"
    );
}

/// A full book answers `BUSY` and a file not held here `NOT_CUSTODIED`, and the serving
/// device's stats tell them apart, the full book by the quota that was full. P6-S1: a full
/// book answers before anything is resolved, so the file not held is asked for once the
/// book's permits expired.
#[tokio::test]
async fn book_full_and_not_held_are_told_apart_in_the_serve_stats() {
    use hub_core::{
        room_scoped_session::{
            RoomScopedAttachmentPermitRefusal, RoomScopedAttachmentPermitResult,
        },
        space_blob_get::{SpaceBlobChunkRange, SpaceBlobChunkRanges},
    };
    // `hub_net`'s per-endpoint permit quota
    // (`SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT`).
    const ENDPOINT_PERMITS: u64 = 32;
    let owner = TestAccount::create("perf-files-serve-stats").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source = tempfile::tempdir().unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![outgoing_attachment(
                source.path(),
                "burst.bin",
                "application/octet-stream",
                b"asked for by everyone at once",
            )],
            1_100,
        )
        .await
        .unwrap();
    let origin_operation_id = sent_attachment_origin(&owner, room_id, channel_id);
    let grant_at = |start_chunk: u64, now_ms: u64| {
        let range = SpaceBlobChunkRange::new(start_chunk, None).unwrap();
        let ranges = SpaceBlobChunkRanges::new(vec![range]).unwrap();
        owner
            .app
            .scoped_rooms()
            .grant_scoped_attachment_permit(
                room_id,
                owner._identity.account_id(),
                owner._identity.iroh_endpoint_id(),
                origin_operation_id,
                ranges,
                owner.device(),
                now_ms,
            )
            .unwrap()
    };
    let grant = |start_chunk: u64| grant_at(start_chunk, 2_000);
    let refused = RoomScopedAttachmentPermitResult::Refused;

    for start_chunk in 0..ENDPOINT_PERMITS {
        assert!(matches!(
            grant(start_chunk),
            RoomScopedAttachmentPermitResult::Granted(_)
        ));
    }
    assert_eq!(
        grant(ENDPOINT_PERMITS),
        refused(RoomScopedAttachmentPermitRefusal::BUSY),
        "the book is full"
    );
    let stats = owner.app.scoped_rooms().attachment_serve_stats();
    assert_eq!(stats.granted, ENDPOINT_PERMITS);
    assert_eq!((stats.endpoint_full, stats.book_full()), (1, 1));
    assert_eq!((stats.not_held, stats.other_refusals), (0, 0));

    let reference = message_reference(&owner, room_id, channel_id, sent.operation_id);
    remove_fetch_test_custody(&owner, &reference);
    assert_eq!(
        grant_at(
            ENDPOINT_PERMITS + 1,
            2_000 + hub_net::SCOPED_ATTACHMENT_PERMIT_TTL_MS
        ),
        refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED),
        "no copy is held here"
    );
    let stats = owner.app.scoped_rooms().attachment_serve_stats();
    assert_eq!((stats.not_held, stats.book_full()), (1, 1));
}

/// A Space file whose fetch found no holder reads `Waiting` while it waits for one, and
/// `NotDownloaded` again once the person cancels the wait; a cancel naming another channel
/// leaves it waiting.
#[tokio::test]
async fn a_file_waiting_for_a_holder_reads_waiting_until_its_wait_is_cancelled() {
    let owner = TestAccount::create("perf-files-waiting").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let source = tempfile::tempdir().unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "file",
            vec![outgoing_attachment(
                source.path(),
                "itinerary.pdf",
                "application/pdf",
                b"waiting for a holder",
            )],
            1_100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    remove_fetch_test_custody(&owner, &reference);
    let state = || message_reference(&owner, room, channel, sent.operation_id).state;
    assert_eq!(state(), ScopedAttachmentState::NotDownloaded);

    let origin = reference.origin_operation_id;
    let request = super::RetryRequest {
        file: super::RetryFile::Space(super::SpaceRetryFile {
            room_id: room,
            channel_id: channel,
            create_operation_id: sent.operation_id,
            origin_operation_id: origin,
            uploader_account_id: reference.origin_account_id,
        }),
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        intent: AttachmentFetchIntent::manual(AttachmentFetchMetadata::from(&reference)),
    };
    let book = owner.app.scoped_room_runtime.attachment_retries();
    let progress = super::WaitProgress {
        interrupted: true,
        received_bytes: 7,
    };
    assert!(
        book.wait(request, progress, tokio::time::Instant::now())
            .waits()
    );
    let waiting = ScopedAttachmentState::Waiting(super::ScopedAttachmentWait {
        received_bytes: 7,
        retrying: false,
    });
    assert_eq!(state(), waiting, "it reads how far it got");
    // A waiting file is still one a person may fetch.
    assert!(
        !preflight_scoped_attachment_fetch(
            &owner.app,
            owner.device(),
            room,
            channel,
            sent.operation_id,
            origin,
            &AttachmentFetchIntent::manual(AttachmentFetchMetadata::from(&reference)),
        )
        .unwrap()
    );

    let scoped = owner.app.scoped_rooms();
    assert!(!scoped.cancel_attachment_wait(room, RoomChannelId::from_bytes([9; 32]), origin));
    assert_eq!(state(), waiting);
    assert!(scoped.retry_attachment_wait(room, channel, origin));
    assert!(!scoped.retry_attachment_wait(room, RoomChannelId::from_bytes([9; 32]), origin));
    assert!(scoped.cancel_attachment_wait(room, channel, origin));
    assert_eq!(state(), ScopedAttachmentState::NotDownloaded);
    assert!(!scoped.cancel_attachment_wait(room, channel, origin));
    assert!(
        !scoped.retry_attachment_wait(room, channel, origin),
        "it waits no more"
    );
    let stats = scoped.attachment_retry_stats();
    assert_eq!(
        (
            stats.queued,
            stats.cancelled,
            stats.waiting,
            stats.retried_by_person
        ),
        (1, 1, 0, 1)
    );
}

/// R6-I-06: two copies whose cards a channel showed available, released by the cache limits,
/// invalidate that channel once, and its cards read them as not downloaded again, offering the
/// download; a pass that releases nothing more invalidates nothing.
#[tokio::test]
async fn released_copies_invalidate_the_channel_whose_cards_showed_them_once() {
    use hub_store::{
        ContentResourcePolicy, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    };

    let owner = TestAccount::create("r6-i-06-released-copies").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let source = tempfile::tempdir().unwrap();
    let mut sent = Vec::new();
    for (at, name) in (1_100..).step_by(10).zip(["one.pdf", "two.pdf"]) {
        let message = owner
            .app
            .scoped_rooms()
            .send_with_attachments(
                owner.device(),
                &owner.blobs,
                room,
                channel,
                "file",
                vec![outgoing_attachment(
                    source.path(),
                    name,
                    "application/pdf",
                    name.as_bytes(),
                )],
                at,
            )
            .await
            .unwrap();
        // Kept as a copy of another member's file, not as an own upload.
        let reference = message_reference(&owner, room, channel, message.operation_id);
        remove_fetch_test_custody(&owner, &reference);
        owner
            .app
            .store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes()),
                reference.ciphertext_bytes,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(reference.content_id),
                },
                super::session_runtime::current_time_ms().unwrap(),
            )
            .unwrap();
        sent.push(message.operation_id);
    }
    let states = || {
        sent.iter()
            .map(|create| message_reference(&owner, room, channel, *create).state)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        states(),
        [ScopedAttachmentState::Available; 2],
        "the cards show them"
    );

    let revision = owner
        .app
        .store()
        .content_resource_policy()
        .get()
        .unwrap()
        .revision;
    crate::replace_content_resource_policy(
        &owner.app,
        revision,
        ContentResourcePolicy {
            max_disk_bytes: 0,
            max_content_count: 0,
            ..ContentResourcePolicy::default()
        },
    )
    .unwrap();
    let mut invalidations = owner.app.subscribe_state_invalidations();
    let mut invalidated = || {
        let mut scopes = Vec::new();
        while let Ok(event) = invalidations.try_recv() {
            scopes.extend(event.scopes.as_slice().iter().cloned());
        }
        scopes
    };
    let now = super::session_runtime::current_time_ms().unwrap();
    let report = crate::enforce_content_custody(&owner.app, now)
        .await
        .unwrap();
    assert_eq!(report.released_count, 2);
    assert_eq!(
        invalidated(),
        [crate::StateInvalidationScope::SpaceChannel {
            room_id: room,
            channel_id: channel,
        }],
        "the channel that showed them, once"
    );
    assert_eq!(states(), [ScopedAttachmentState::NotDownloaded; 2]);

    let report = crate::enforce_content_custody(&owner.app, now)
        .await
        .unwrap();
    assert_eq!(report.released_count, 0);
    assert!(
        invalidated().is_empty(),
        "nothing released, nothing invalidated"
    );
}

/// A file of `room`'s `channel` that `uploader` sent, waiting for a holder in `owner`'s book.
fn waiting_file(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    uploader: hub_core::ids::AccountId,
) -> super::RetryRequest {
    let request = super::RetryRequest {
        file: super::RetryFile::Space(super::SpaceRetryFile {
            room_id: room,
            channel_id: channel,
            create_operation_id: RoomOperationId::from_bytes([0x31; 32]),
            origin_operation_id: RoomOperationId::from_bytes([0x32; 32]),
            uploader_account_id: Some(uploader),
        }),
        content_id: ContentId::from_bytes([0x33; 32]),
        ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([0x34; 32]),
        intent: AttachmentFetchIntent::manual(AttachmentFetchMetadata {
            file_name: "itinerary.pdf".into(),
            media_type: "application/pdf".into(),
            plaintext_bytes: 1_024,
        }),
    };
    let book = owner.app.scoped_room_runtime.attachment_retries();
    let now = tokio::time::Instant::now();
    assert!(
        book.wait(request.clone(), super::WaitProgress::default(), now)
            .waits()
    );
    request
}

/// #212: a Space session starting with the uploader wakes its waiting download, one with
/// anyone else in that Space or with the uploader in another Space leaves it waiting.
#[tokio::test]
async fn a_session_with_the_uploader_wakes_its_waiting_file() {
    use hub_core::ids::AccountId;

    let owner = TestAccount::create("b-files-holder-linked").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let uploader = AccountId::from_bytes([0x61; 32]);
    waiting_file(&owner, room, channel, uploader);
    let woken = || {
        owner
            .app
            .scoped_rooms()
            .attachment_retry_stats()
            .woken_early
    };
    super::attachment_retries::holder_linked(&owner.app, room, AccountId::from_bytes([0x62; 32]));
    super::attachment_retries::holder_linked(&owner.app, RoomId::from_bytes([0x63; 32]), uploader);
    assert_eq!(woken(), 0, "no holder of it linked in its Space");
    super::attachment_retries::holder_linked(&owner.app, room, uploader);
    assert_eq!(woken(), 1);
}

/// A session peer's `ObjectHave` wakes a waiting download of the same file, as the session
/// hands it to the holder book: only from a peer that reads the channel, and only for the file
/// it names.
#[tokio::test]
async fn a_session_peer_announcing_a_waiting_file_wakes_its_wait() {
    use hub_core::{ids::AccountId, room_scope::derive_room_scope_id};

    use super::{attachment_holders::SessionHolders, gossip::GossipReaders};

    let owner = TestAccount::create("perf-review-object-have").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let request = waiting_file(&owner, room, channel, AccountId::from_bytes([0x41; 32]));
    let woken = || {
        owner
            .app
            .scoped_rooms()
            .attachment_retry_stats()
            .woken_early
    };
    let topic = derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap();
    let peer = AccountId::from_bytes([0x42; 32]);

    let stranger = SessionHolders::for_test(
        &owner.app,
        room,
        peer,
        GossipReaders::reading(AccountId::from_bytes([0x43; 32]), topic),
    );
    stranger.received(topic, vec![request.content_id]);
    assert_eq!(woken(), 0, "a peer that does not read the channel");

    let session =
        SessionHolders::for_test(&owner.app, room, peer, GossipReaders::reading(peer, topic));
    session.received(topic, vec![ContentId::from_bytes([0x44; 32])]);
    assert_eq!(woken(), 0, "a notice of another file");
    session.received(topic, vec![request.content_id]);
    assert_eq!(woken(), 1);
    assert!(
        owner
            .app
            .scoped_room_runtime
            .attachment_retries()
            .is_waiting(request.key())
    );
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .announced_attachment_holders(room, request.content_id),
        std::collections::BTreeSet::from([peer])
    );
}

/// M20: a peer repeating its `ObjectHave` of a file it already announced wakes the waiting
/// download no more: the retry that ran while it repeated backs off as one that found no holder,
/// so a session cannot drive back-to-back fetches with repeated notices.
#[tokio::test]
async fn a_repeated_object_have_does_not_bypass_the_retry_backoff() {
    use hub_core::{ids::AccountId, room_scope::derive_room_scope_id};

    use super::{attachment_holders::SessionHolders, gossip::GossipReaders};

    let owner = TestAccount::create("m20-object-have-repeat").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let request = waiting_file(&owner, room, channel, AccountId::from_bytes([0x41; 32]));
    let woken = || {
        owner
            .app
            .scoped_rooms()
            .attachment_retry_stats()
            .woken_early
    };
    let topic = derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap();
    let peer = AccountId::from_bytes([0x42; 32]);
    let session =
        SessionHolders::for_test(&owner.app, room, peer, GossipReaders::reading(peer, topic));
    session.received(topic, vec![request.content_id]);
    assert_eq!(woken(), 1, "the first notice of the file wakes its wait");

    let book = owner.app.scoped_room_runtime.attachment_retries();
    let now = tokio::time::Instant::now();
    let due = book
        .retry_offline_for_test(now, || {
            for _ in 0..100 {
                session.received(topic, vec![request.content_id]);
            }
        })
        .expect("the download still waits");
    assert_eq!(woken(), 1, "a repeated notice wakes nothing");
    assert!(due > now, "the retry backs off as one that found no holder");

    // Another peer's first notice of the file is news, and wakes it again.
    let other = AccountId::from_bytes([0x45; 32]);
    let fresh = SessionHolders::for_test(
        &owner.app,
        room,
        other,
        GossipReaders::reading(other, topic),
    );
    fresh.received(topic, vec![request.content_id]);
    assert_eq!(woken(), 2);
}

/// The presence book's `came_online` wakes a waiting download when its uploader comes online,
/// and leaves it waiting for anyone else.
#[tokio::test]
async fn the_uploader_coming_online_wakes_its_waiting_file() {
    use std::collections::BTreeSet;

    use hub_core::ids::AccountId;

    let owner = TestAccount::create("perf-review-came-online").await;
    let local = owner._identity.account_id();
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let uploader = AccountId::from_bytes([0x51; 32]);
    waiting_file(&owner, room, channel, uploader);
    let woken = || {
        owner
            .app
            .scoped_rooms()
            .attachment_retry_stats()
            .woken_early
    };

    super::attachment_retries::holders_came_online(&owner.app, local, &BTreeSet::new());
    super::attachment_retries::holders_came_online(
        &owner.app,
        local,
        &BTreeSet::from([AccountId::from_bytes([0x52; 32])]),
    );
    assert_eq!(woken(), 0, "nobody who holds it came online");
    super::attachment_retries::holders_came_online(&owner.app, local, &BTreeSet::from([uploader]));
    assert_eq!(woken(), 1);
    super::attachment_retries::holders_came_online(&owner.app, local, &BTreeSet::from([uploader]));
    assert_eq!(woken(), 1, "a wait due already is not woken again");
}

#[tokio::test]
async fn message_with_text_and_two_attachments_round_trips() {
    let owner = TestAccount::create("s23b2-owner-1").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();

    // Deliberately different sizes and content, including one spanning
    // several kilobytes, so a byte-for-byte export mismatch could not slip
    // through by coincidence.
    let first_bytes: Vec<u8> = (0..90_000_u32).map(|index| (index % 250) as u8).collect();
    let second_bytes = b"a short second attachment".to_vec();
    let first = outgoing_attachment(
        source_dir.path(),
        "first.bin",
        "application/octet-stream",
        &first_bytes,
    );
    let second = outgoing_attachment(source_dir.path(), "second.txt", "text/plain", &second_bytes);

    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "look at these files",
            vec![first.clone(), second.clone()],
            1_100,
        )
        .await
        .unwrap();

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1, "{page:?}");
    let view = &page.messages[0];
    assert_eq!(view.create_operation_id, sent.operation_id);
    let ScopedMessageContent::Available {
        text, attachments, ..
    } = &view.content
    else {
        panic!("expected available content, got {:?}", view.content);
    };
    assert_eq!(text.as_deref(), Some("look at these files"));
    assert_eq!(attachments.len(), 2, "{attachments:?}");
    for reference in attachments {
        assert_eq!(reference.state, ScopedAttachmentState::Available);
    }
    assert_eq!(attachments[0].file_name, "first.bin");
    assert_eq!(attachments[0].media_type, "application/octet-stream");
    assert_eq!(attachments[1].file_name, "second.txt");
    assert_eq!(attachments[1].media_type, "text/plain");

    let export_dir = tempfile::tempdir().unwrap();
    for (reference, expected_bytes) in attachments.iter().zip([&first_bytes, &second_bytes]) {
        let prefix = owner
            .app
            .scoped_rooms()
            .inspect_scoped_attachment_prefix(
                owner.device(),
                &owner.blobs,
                room_id,
                channel_id,
                reference.origin_operation_id,
            )
            .await
            .unwrap();
        assert_eq!(
            prefix.prefix,
            expected_bytes[..expected_bytes
                .len()
                .min(crate::ATTACHMENT_SAFETY_PREFIX_BYTES)]
        );
        assert_eq!(prefix.file_bytes, expected_bytes.len() as u64);
        let destination = export_dir.path().join(&reference.file_name);
        let outcome = owner
            .app
            .scoped_rooms()
            .export_scoped_attachment(
                owner.device(),
                &owner.blobs,
                room_id,
                channel_id,
                reference.origin_operation_id,
                &destination,
            )
            .await
            .unwrap();
        assert_eq!(outcome.file_bytes, expected_bytes.len() as u64);
        let exported = std::fs::read(&destination).unwrap();
        assert_eq!(&exported, expected_bytes);
        let expected = expected_bytes.to_vec();
        let protected = owner
            .app
            .scoped_rooms()
            .export_scoped_attachment_with_protection(
                owner.device(),
                &owner.blobs,
                room_id,
                channel_id,
                reference.origin_operation_id,
                &destination,
                Box::new(move |staged, _intended| {
                    assert_eq!(std::fs::read(staged).unwrap(), expected);
                    Err(std::io::Error::other("simulated attachment policy refusal"))
                }),
            )
            .await;
        assert!(protected.is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), *expected_bytes);
    }
}

#[tokio::test]
async fn attachment_only_message_works() {
    let owner = TestAccount::create("s23b2-owner-2").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "only.bin",
        "application/octet-stream",
        b"just a file",
    );

    owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1, "{page:?}");
    let ScopedMessageContent::Available {
        text, attachments, ..
    } = &page.messages[0].content
    else {
        panic!(
            "expected available content, got {:?}",
            page.messages[0].content
        );
    };
    assert_eq!(*text, None);
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].state, ScopedAttachmentState::Available);
}

/// The origin operation id of the one attachment `owner` sent into
/// `channel_id`, read back from the channel's newest message.
fn sent_attachment_origin(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> RoomOperationId {
    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = &page.messages[0].content else {
        panic!(
            "expected available content, got {:?}",
            page.messages[0].content
        );
    };
    attachments[0].origin_operation_id
}

/// Plan slice T4: a preview returns the attachment's plaintext as bytes,
/// exactly the file that was sent, and needs no destination to write one to.
#[tokio::test]
async fn preview_returns_exactly_the_attachment_plaintext() {
    let owner = TestAccount::create("t4-preview-owner-1").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    // Several kilobytes of varied content, so a truncated or shifted read
    // could not match by coincidence.
    let file_bytes: Vec<u8> = (0..5_000_u32).map(|index| (index % 250) as u8).collect();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "preview.bin",
        "application/octet-stream",
        &file_bytes,
    );
    let scoped = owner.app.scoped_rooms();
    scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "look at this",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();
    let origin_operation_id = sent_attachment_origin(&owner, room_id, channel_id);

    let previewed = scoped
        .preview_scoped_attachment(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            origin_operation_id,
            1_048_576,
        )
        .await
        .unwrap();
    assert_eq!(previewed, file_bytes);
}

/// Plan slice T4: the cap stops the read. A file one byte over it is refused
/// with the typed error naming the cap, and a file exactly at it previews.
#[tokio::test]
async fn preview_over_the_cap_is_refused_and_at_the_cap_is_returned() {
    let owner = TestAccount::create("t4-preview-owner-2").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let file_bytes: Vec<u8> = (0..5_000_u32).map(|index| (index % 251) as u8).collect();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "capped.bin",
        "application/octet-stream",
        &file_bytes,
    );
    let scoped = owner.app.scoped_rooms();
    scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();
    let origin_operation_id = sent_attachment_origin(&owner, room_id, channel_id);
    let file_len = file_bytes.len() as u64;

    let refused = scoped
        .preview_scoped_attachment(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            origin_operation_id,
            file_len - 1,
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::AttachmentPreviewTooLarge {
                origin_operation_id: reported,
                max_bytes,
            }) if reported == origin_operation_id && max_bytes == file_len - 1
        ),
        "{refused:?}"
    );

    let at_the_cap = scoped
        .preview_scoped_attachment(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            origin_operation_id,
            file_len,
        )
        .await
        .unwrap();
    assert_eq!(at_the_cap, file_bytes);
}

/// Plan slice T4: a preview resolves its origin against local state like an
/// export does, so an id this device never admitted is not found.
#[tokio::test]
async fn preview_of_an_unknown_origin_is_not_found() {
    let owner = TestAccount::create("t4-preview-owner-3").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let unknown = RoomOperationId::from_bytes([0x5a; 32]);

    let result = owner
        .app
        .scoped_rooms()
        .preview_scoped_attachment(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            unknown,
            1_048_576,
        )
        .await;
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::AttachmentOriginNotFound {
                origin_operation_id: reported,
                ..
            }) if reported == unknown
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn more_than_max_attachments_is_refused_before_any_work() {
    let owner = TestAccount::create("s23b2-owner-3").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    // Every source path is nonexistent: if the count check did not run
    // before any file is touched, this would fail with an I/O error
    // instead of the typed limit refusal this test asserts.
    let attachments: Vec<ScopedOutgoingAttachment> = (0..=CHANNEL_MESSAGE_ATTACHMENT_REFS)
        .map(|index| ScopedOutgoingAttachment {
            source_path: std::path::PathBuf::from(format!("/nonexistent/attachment-{index}")),
            file_name: ContentFileName::new(format!("attachment-{index}.bin")).unwrap(),
            media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        })
        .collect();
    let actual = attachments.len();

    let result = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "too many",
            attachments,
            1_100,
        )
        .await;
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::TooManyAttachments {
                max: CHANNEL_MESSAGE_ATTACHMENT_REFS,
                actual: reported,
            }) if reported == actual
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn zero_and_over_maximum_files_are_refused_before_staging() {
    let owner = TestAccount::create("as7-file-bounds").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source = tempfile::tempdir().unwrap();
    // set_len creates a sparse fixture: metadata exercises the real preflight without
    // reading or encrypting a 64 GiB payload.
    let path = source.path().join("boundary.bin");
    let file = std::fs::File::create(&path).unwrap();
    #[cfg(windows)]
    {
        let sparse = std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(sparse.status.success(), "mark fixture sparse: {sparse:?}");
    }
    let maximum = super::attachment_authoring::SCOPED_ATTACHMENT_MAX_FILE_BYTES;
    for actual in [0, maximum + 1] {
        file.set_len(actual).unwrap();
        let result = owner
            .app
            .scoped_rooms()
            .stage_attachments(
                owner.device(),
                &owner.blobs,
                room_id,
                channel_id,
                vec![ScopedOutgoingAttachment {
                    source_path: path.clone(),
                    file_name: ContentFileName::new("boundary.bin".to_owned()).unwrap(),
                    media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                }],
                1_100,
                None,
            )
            .await;
        assert!(
            matches!(result, Err(ScopedRoomError::AttachmentFileSizeInvalid { max, actual: reported }) if max == maximum && reported == actual)
        );
    }
}

/// ADR 0055 plan slice S23b2: a peer's own encrypted payload can reference
/// any operation id at all (`hub_room::scoped_space::authorize_attachment`'s
/// own doc comment makes this point for admission; this is its read-side
/// counterpart). Builds one real attachment origin admitted in `other`
/// channel, then hand-builds a message in `home` channel whose own
/// reference names that origin's id -- an origin that is genuinely
/// admitted, just not in this message's own channel -- and confirms the
/// page still loads and the reference can never become usable.
///
/// It reads [`ScopedAttachmentState::Pending`], not `Invalid`, and that is
/// the correct answer rather than a gap: `messages` folds only this
/// channel's own scopes, so an origin living in another channel's writer
/// lane is simply not in that fold, exactly like one that has not synced
/// yet -- and a reference to an operation id that exists nowhere at all
/// reads the same way. What matters is that it is never `Available` or
/// `NotDownloaded`: those require the origin to be admitted *in this
/// channel*, which an origin in another channel never is, so a crafted
/// cross-channel reference cannot be opened (its bytes are also keyed to a
/// different channel's epoch, decision 21).
#[tokio::test]
async fn attachment_reference_to_origin_in_another_channel_never_resolves() {
    let owner = TestAccount::create("s23b2-owner-4").await;
    let (room_id, home_channel_id) = setup_owned_channel(&owner, 1_000);
    let other_channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "other", 1_200)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, other_channel_id, 1_210)
        .unwrap();

    let source_dir = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "elsewhere.bin",
        "application/octet-stream",
        b"lives in the other channel",
    );
    owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            other_channel_id,
            "",
            vec![attachment],
            1_300,
        )
        .await
        .unwrap();
    let other_page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            other_channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = &other_page.messages[0].content
    else {
        panic!("expected available content");
    };
    let foreign_reference = attachments[0].clone();

    let (signed, object) = build_message_with_attachment_reference(
        &owner,
        room_id,
        home_channel_id,
        &foreign_reference,
        1_400,
    );
    let operation_id = signed.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&operation_id), "{report:?}");

    let home_page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            home_channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("an invalid reference must not fail the whole page");
    assert_eq!(home_page.messages.len(), 1, "{home_page:?}");
    let ScopedMessageContent::Available { attachments, .. } = &home_page.messages[0].content else {
        panic!(
            "expected available content, got {:?}",
            home_page.messages[0].content
        );
    };
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].state, ScopedAttachmentState::Pending);
}

#[tokio::test]
async fn deleting_the_message_hides_its_attachments() {
    let owner = TestAccount::create("s23b2-owner-5").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "deleted.bin",
        "application/octet-stream",
        b"will be deleted",
    );

    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "going away",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            1_200,
        )
        .unwrap();

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1, "{page:?}");
    assert_eq!(page.messages[0].content, ScopedMessageContent::Deleted);
}

/// ADR 0055 plan slice S46f (design section 3.7): deleting a message drops
/// every row this device derived from it -- its reaction states and chips,
/// and its attachment references -- in the deletion's
/// own transaction, before any read runs the decrypt worker again, so its
/// attachment is no longer live.
#[tokio::test]
async fn a_tombstoned_message_drops_its_chips_and_references() {
    let owner = TestAccount::create("s46f-tombstone-owner").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "doomed.bin",
        "application/octet-stream",
        b"referenced, then deleted",
    );
    let scoped = owner.app.scoped_rooms();
    let sent = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "going away",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();
    scoped
        .set_reaction(
            owner.device(),
            room_id,
            channel_id,
            sent.message_id,
            "\u{1f44d}",
            true,
            1_150,
        )
        .unwrap();
    let page = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = &page.messages[0].content else {
        panic!(
            "expected available content, got {:?}",
            page.messages[0].content
        );
    };
    let origin_operation_id = attachments[0].origin_operation_id;
    let store = owner.app.store();
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    assert_eq!(
        derived::message_rows(store, topic, sent.operation_id).unwrap(),
        4,
        "a reaction's state, chip and ordered entry, and the references"
    );
    assert_eq!(
        derived::referencing_creates(store, topic, origin_operation_id).unwrap(),
        vec![sent.operation_id]
    );
    assert!(
        scoped
            .channel_has_live_attachment_reference(room_id, channel_id, origin_operation_id, None)
            .unwrap()
    );

    scoped
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            1_200,
        )
        .unwrap();
    assert!(
        super::reaction_states::chips(
            store,
            topic,
            sent.operation_id,
            owner._identity.account_id(),
            20
        )
        .unwrap()
        .is_empty(),
        "logical deletion hides chips before physical reclamation"
    );
    assert!(
        derived::referencing_creates(store, topic, origin_operation_id)
            .unwrap()
            .is_empty()
    );
    assert!(
        !scoped
            .channel_has_live_attachment_reference(room_id, channel_id, origin_operation_id, None)
            .unwrap()
    );
    for _ in 0..8 {
        scoped.run_decrypt_chunk(owner.device(), room_id).unwrap();
        if derived::message_rows(store, topic, sent.operation_id).unwrap() == 1 {
            break;
        }
    }
    assert_eq!(
        derived::message_rows(store, topic, sent.operation_id).unwrap(),
        1,
        "bounded cleanup retains only the signed state, uncounted (C3-06)"
    );
}

/// ADR 0055 plan slice S23d: the two halves `send_with_attachments` runs
/// back to back, called separately, send a message whose attachments open
/// exactly like one sent in a single call.
#[tokio::test]
async fn staged_attachments_commit_into_a_message_that_opens() {
    let owner = TestAccount::create("s23d-owner-1").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let first_bytes: Vec<u8> = (0..3_000_u32).map(|index| (index % 251) as u8).collect();
    let second_bytes = b"the second staged attachment".to_vec();
    let first = outgoing_attachment(
        source_dir.path(),
        "first.bin",
        "application/octet-stream",
        &first_bytes,
    );
    let second = outgoing_attachment(source_dir.path(), "second.txt", "text/plain", &second_bytes);

    let scoped = owner.app.scoped_rooms();
    let mut staged = scoped
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            vec![first, second],
            1_100,
            None,
        )
        .await
        .unwrap();
    let sent = scoped
        .commit_staged_attachments(
            owner.device(),
            &mut staged,
            "staged, then sent",
            &[],
            None,
            1_200,
        )
        .unwrap();
    scoped
        .finish_staged_attachments(&owner.blobs, staged)
        .await
        .unwrap();

    let page = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1, "{page:?}");
    let view = &page.messages[0];
    assert_eq!(view.create_operation_id, sent.operation_id);
    let ScopedMessageContent::Available {
        text, attachments, ..
    } = &view.content
    else {
        panic!("expected available content, got {:?}", view.content);
    };
    assert_eq!(text.as_deref(), Some("staged, then sent"));
    assert_eq!(attachments.len(), 2, "{attachments:?}");
    assert_eq!(attachments[0].file_name, "first.bin");
    assert_eq!(attachments[1].file_name, "second.txt");

    let export_dir = tempfile::tempdir().unwrap();
    for (reference, expected_bytes) in attachments.iter().zip([&first_bytes, &second_bytes]) {
        assert_eq!(reference.state, ScopedAttachmentState::Available);
        let destination = export_dir.path().join(&reference.file_name);
        let outcome = scoped
            .export_scoped_attachment(
                owner.device(),
                &owner.blobs,
                room_id,
                channel_id,
                reference.origin_operation_id,
                &destination,
            )
            .await
            .unwrap();
        assert_eq!(outcome.file_bytes, expected_bytes.len() as u64);
        assert_eq!(&std::fs::read(&destination).unwrap(), expected_bytes);
    }
}

/// Sends one video with a second attachment (`poster_media_type`) named as its poster and
/// reads the message back: the posters the view carries, and the message's own attachments.
async fn send_video_with_poster(
    name: &str,
    poster_media_type: &str,
    pairs: Vec<hub_core::video_poster::VideoPoster>,
) -> (
    Vec<hub_core::video_poster::VideoPoster>,
    Option<String>,
    Vec<String>,
) {
    let owner = TestAccount::create(name).await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let video = outgoing_attachment(source_dir.path(), "clip.mp4", "video/mp4", &[7_u8; 4_000]);
    let poster = outgoing_attachment(
        source_dir.path(),
        hub_core::video_poster::VIDEO_POSTER_FILE_NAME,
        poster_media_type,
        // Past the identity prefix a Space reference counts before the file.
        &[0xff; 3_000],
    );
    let scoped = owner.app.scoped_rooms();
    let mut staged = scoped
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            vec![video, poster],
            1_100,
            None,
        )
        .await
        .unwrap();
    staged.set_video_posters(pairs);
    scoped
        .commit_staged_attachments(owner.device(), &mut staged, "my clip", &[], None, 1_200)
        .unwrap();
    scoped
        .finish_staged_attachments(&owner.blobs, staged)
        .await
        .unwrap();
    let page = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let view = &page.messages[0];
    let ScopedMessageContent::Available {
        text, attachments, ..
    } = &view.content
    else {
        panic!("expected available content, got {:?}", view.content);
    };
    (
        view.video_posters.clone(),
        text.clone(),
        attachments
            .iter()
            .map(|attachment| attachment.file_name.clone())
            .collect(),
    )
}

/// Sender-made video posters: a pair the sender names is read back from the message.
#[tokio::test]
async fn a_sent_video_poster_is_read_back_with_its_pair() {
    let pair = hub_core::video_poster::VideoPoster {
        video: 0,
        poster: 1,
    };
    let (posters, text, files) =
        send_video_with_poster("poster-ok", "image/jpeg", vec![pair]).await;
    assert_eq!(posters, vec![pair]);
    assert_eq!(text.as_deref(), Some("my clip"));
    assert_eq!(files, ["clip.mp4", "poster.jpg"]);
}

/// A poster that is no JPEG is dropped with every pair; the message and its files still show.
#[tokio::test]
async fn an_invalid_video_poster_is_left_out_and_the_message_still_shows() {
    let pair = hub_core::video_poster::VideoPoster {
        video: 0,
        poster: 1,
    };
    let (posters, text, files) =
        send_video_with_poster("poster-bad", "image/png", vec![pair]).await;
    assert!(posters.is_empty());
    assert_eq!(text.as_deref(), Some("my clip"));
    assert_eq!(files.len(), 2);
}

/// ADR 0055 plan slice S23d: a message this device authors in the same
/// writer lane between the stage and the commit simply comes first -- the
/// commit chains its origin right after it and the message right after the
/// origin, each one author step further along the lane.
#[tokio::test]
async fn commit_after_another_message_in_the_same_lane_chains_after_it() {
    let owner = TestAccount::create("s23d-owner-2").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "later.bin",
        "application/octet-stream",
        b"committed after a text message",
    );

    let scoped = owner.app.scoped_rooms();
    let mut staged = scoped
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            vec![attachment],
            1_100,
            None,
        )
        .await
        .unwrap();
    let text = scoped
        .send_text(owner.device(), room_id, channel_id, "sent between", 1_200)
        .unwrap();
    let sent = scoped
        .commit_staged_attachments(owner.device(), &mut staged, "", &[], None, 1_300)
        .unwrap();
    scoped
        .finish_staged_attachments(&owner.blobs, staged)
        .await
        .unwrap();

    let page = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 2, "{page:?}");
    let view = page
        .messages
        .iter()
        .find(|view| view.create_operation_id == sent.operation_id)
        .expect("the committed message is listed");
    let ScopedMessageContent::Available { attachments, .. } = &view.content else {
        panic!("expected available content, got {:?}", view.content);
    };
    assert_eq!(attachments.len(), 1, "{attachments:?}");
    assert_eq!(attachments[0].state, ScopedAttachmentState::Available);
    let origin_operation_id = attachments[0].origin_operation_id;

    let writer = owner_writer_scope(&owner, room_id, channel_id);
    let lane_operation = |operation_id| {
        authoring::find_scope_operation(owner.app.store(), writer, operation_id)
            .unwrap()
            .expect("operation is admitted in the owner's writer lane")
            .unsigned
            .id_body
    };
    let text_body = lane_operation(text.operation_id);
    let origin_body = lane_operation(origin_operation_id);
    let message_body = lane_operation(sent.operation_id);
    assert_eq!(origin_body.previous_operation_id, Some(text.operation_id));
    assert_eq!(origin_body.author_seq, text_body.author_seq + 1);
    assert_eq!(
        message_body.previous_operation_id,
        Some(origin_operation_id)
    );
    assert_eq!(message_body.author_seq, origin_body.author_seq + 1);
}

/// ADR 0055 plan slice S23d: once the channel's epoch has moved on, a
/// commit of attachments staged under the old one is refused with the
/// typed stale-stage error, and nothing is authored.
#[tokio::test]
async fn commit_after_the_channel_epoch_rotated_is_refused() {
    let owner = TestAccount::create("s23d-owner-3").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let source_dir = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "stale.bin",
        "application/octet-stream",
        b"staged under the old epoch",
    );

    let scoped = owner.app.scoped_rooms();
    let mut staged = scoped
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            vec![attachment],
            1_100,
            None,
        )
        .await
        .unwrap();
    rotate_channel_epoch(&owner, room_id, channel_id, 1_200);

    let writer = owner_writer_scope(&owner, room_id, channel_id);
    let lane_before = authoring::fetch_scope_operations(owner.app.store(), writer)
        .unwrap()
        .len();
    let result =
        scoped.commit_staged_attachments(owner.device(), &mut staged, "too late", &[], None, 1_300);
    scoped
        .finish_staged_attachments(&owner.blobs, staged)
        .await
        .unwrap();
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .custody()
            .unwrap()
            .is_empty()
    );
    for hash in owner.blobs.list_ciphertext_hashes().await.unwrap() {
        assert!(
            owner
                .blobs
                .physical_pins_for_hash(hub_net::PhysicalBlobHash::from_bytes(hash.into_bytes()))
                .await
                .unwrap()
                .is_empty()
        );
    }
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::StagedAttachmentsStale {
                room_id: reported_room_id,
                channel_id: reported_channel_id,
            }) if reported_room_id == room_id && reported_channel_id == channel_id
        ),
        "{result:?}"
    );
    assert_eq!(
        authoring::fetch_scope_operations(owner.app.store(), writer)
            .unwrap()
            .len(),
        lane_before,
        "a refused commit authors nothing"
    );
}

/// Hand-builds (but does not admit) one `MESSAGE_CREATED` operation in
/// `owner`'s own writer lane for `channel_id`, whose framed payload carries
/// `text: None` and exactly one attachment reference copied from
/// `foreign_reference` -- in the spirit of
/// `super::projection_tests::build_message_with_raw_plaintext` (real grant,
/// author step computed fresh), but encrypting a genuine
/// [`ChannelMessagePayload`] instead of arbitrary bytes, so only the
/// reference's own *origin* is foreign, never the payload's framing.
fn build_message_with_attachment_reference(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    foreign_reference: &ScopedMessageAttachmentReference,
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    build_message_revision_with_attachment_reference(
        owner,
        room_id,
        channel_id,
        foreign_reference,
        None,
        now_ms,
    )
}

fn build_message_revision_with_attachment_reference(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    foreign_reference: &ScopedMessageAttachmentReference,
    original_create_operation_id: Option<RoomOperationId>,
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    let reference = ChannelMessageAttachmentReference {
        version: WireVersion::new(),
        origin_operation_id: foreign_reference.origin_operation_id,
        content_id: foreign_reference.content_id,
        ciphertext_blob_hash: foreign_reference.ciphertext_blob_hash,
        ciphertext_bytes: foreign_reference.ciphertext_bytes,
        plaintext_bytes: foreign_reference.plaintext_bytes,
        file_name: ContentFileName::new(foreign_reference.file_name.clone()).unwrap(),
        media_type: ContentType::new(foreign_reference.media_type.clone()).unwrap(),
        ext: Default::default(),
    };
    let payload = ChannelMessagePayload {
        ext: Default::default(),
        version: WireVersion::new(),
        text: None,
        attachments: BoundedVec::new(vec![reference]).unwrap(),
    };
    build_message_revision(
        owner,
        room_id,
        channel_id,
        &payload,
        original_create_operation_id,
        now_ms,
    )
}

/// Hand-builds (but does not admit) one message revision in `owner`'s own
/// writer lane carrying `payload`: a `MESSAGE_CREATED`, or with
/// `original_create_operation_id` a `MESSAGE_EDITED` of that create.
fn build_message_revision(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    payload: &ChannelMessagePayload,
    original_create_operation_id: Option<RoomOperationId>,
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    let local_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let store = owner.app.store();
    let state = governance::state(&owner.app, room_id).unwrap();
    let membership = state
        .channel_lane_basis(channel_id, account_id)
        .expect("owner holds channel access");
    let epoch_id = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");
    let epoch_key = owner
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, owner.device(), epoch_id)
        .unwrap()
        .expect("owner resolves its own freshly granted epoch key");

    let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
    let (author_seq, previous) = authoring::next_author_step(
        store,
        writer,
        account_id,
        owner.device().device_id(),
        owner.device().generation(),
    )
    .unwrap();
    let causal_parents = authoring::causal_parents_excluding(store, writer, previous).unwrap();

    let mut object_nonce = [0_u8; 32];
    OsEntropy.fill(&mut object_nonce).unwrap();
    let mut message_nonce = [0_u8; 32];
    OsEntropy.fill(&mut message_nonce).unwrap();
    let message_id_body = if let Some(create) = original_create_operation_id {
        owner
            .app
            .scoped_rooms()
            .indexed_message(room_id, channel_id, create)
            .unwrap()
            .expect("original message is admitted")
            .identity
    } else {
        RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id: account_id,
            nonce: message_nonce,
        }
    };
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        object_nonce,
        message: Some(message_id_body),
    };
    let payload_bytes = encode_canonical_body(payload).unwrap();
    let mut entropy = OsEntropy;
    let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
        &epoch_key,
        &identity,
        &payload_bytes,
        &mut entropy,
    )
    .unwrap();

    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: if original_create_operation_id.is_some() {
            ChannelPublicationKind::MESSAGE_EDITED
        } else {
            ChannelPublicationKind::MESSAGE_CREATED
        },
        commitment: encrypted.commitment.clone(),
        original_create_operation_id,
        epoch_id,
    };
    let authority = authoring::writer_authority(room_id, channel_id, membership).unwrap();
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        author_manifest_id: manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    let signed = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap();
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment,
        ciphertext: encrypted.ciphertext,
    };
    (signed, object)
}

/// `owner`'s own writer scope in `channel_id`, resolved from the membership
/// incarnation it writes under there (ADR 0055 plan slice S34b) exactly the
/// way every authoring method resolves it.
fn owner_writer_scope(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> RoomScopeIdBody {
    let account_id = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap()
        .account_id();
    let state = governance::state(&owner.app, room_id).unwrap();
    let membership = state
        .channel_lane_basis(channel_id, account_id)
        .expect("owner holds channel access");
    authoring::writer_scope(room_id, channel_id, account_id, membership)
}

/// An edit changes a message's text only: a signed edit whose own
/// reference renames the file still shows the create's name and media type,
/// and the export reads the immutable origin.
#[tokio::test]
async fn a_signed_message_edit_cannot_change_attachment_save_metadata() {
    let owner = TestAccount::create("received-export-metadata-edit").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1000);
    let sources = tempfile::tempdir().unwrap();
    let bytes = b"console.log('review');\n";
    let attachment = outgoing_attachment(sources.path(), "notes.txt", "text/plain", bytes);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "source file",
            vec![attachment],
            1100,
        )
        .await
        .unwrap();
    let original_view = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, sent.operation_id)
        .unwrap()
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = original_view.content else {
        panic!("original message content unavailable");
    };
    let original = attachments[0].clone();
    assert_eq!(original.file_name, "notes.txt");
    assert!(!crate::attachment_safety(bytes, &original.file_name, &original.media_type).dangerous);
    let mut changed = original.clone();
    changed.file_name = "notes.js".to_owned();
    changed.media_type = "application/javascript".to_owned();
    let (edit, object) = build_message_revision_with_attachment_reference(
        &owner,
        room_id,
        channel_id,
        &changed,
        Some(sent.operation_id),
        1200,
    );
    let edit_id = edit.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![edit], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&edit_id), "{report:?}");
    let view = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, sent.operation_id)
        .unwrap()
        .unwrap();
    assert!(view.edited);
    let ScopedMessageContent::Available { attachments, .. } = view.content else {
        panic!("edited message content unavailable");
    };
    assert_eq!(attachments.len(), 1);
    assert_eq!(
        attachments[0].origin_operation_id,
        original.origin_operation_id
    );
    assert_eq!(attachments[0].content_id, original.content_id);
    assert_eq!(
        attachments[0].ciphertext_blob_hash,
        original.ciphertext_blob_hash
    );
    assert_eq!(attachments[0].plaintext_bytes, original.plaintext_bytes);
    assert_eq!(attachments[0].file_name, "notes.txt");
    assert_eq!(attachments[0].media_type, original.media_type);
    assert!(
        !crate::attachment_safety(bytes, &attachments[0].file_name, &attachments[0].media_type)
            .dangerous
    );
    let destination = tempfile::tempdir().unwrap();
    let output = destination.path().join("notes.txt");
    owner
        .app
        .scoped_rooms()
        .export_scoped_attachment(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            original.origin_operation_id,
            &output,
        )
        .await
        .unwrap();
    assert_eq!(std::fs::read(output).unwrap(), bytes);
}

/// A signed edit whose own reference underreports the file's sizes shows the
/// create's sizes, and every read of the file still obeys the immutable
/// origin.
#[tokio::test]
async fn a_signed_message_edit_cannot_underreport_reference_sizes_or_the_immutable_origin() {
    let owner = TestAccount::create("received-reference-size-edit").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1000);
    let sources = tempfile::tempdir().unwrap();
    let bytes = vec![b'a'; 90_000];
    let file = outgoing_attachment(sources.path(), "notes.txt", "text/plain", &bytes);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "file",
            vec![file],
            1100,
        )
        .await
        .unwrap();
    let view = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, sent.operation_id)
        .unwrap()
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = view.content else {
        panic!("original unavailable");
    };
    let original = attachments[0].clone();
    let inconsistent = ChannelMessageAttachmentReference {
        version: WireVersion::new(),
        origin_operation_id: original.origin_operation_id,
        content_id: original.content_id,
        ciphertext_blob_hash: original.ciphertext_blob_hash,
        ciphertext_bytes: original.ciphertext_bytes,
        plaintext_bytes: 1,
        file_name: ContentFileName::new(original.file_name.clone()).unwrap(),
        media_type: ContentType::new(original.media_type.clone()).unwrap(),
        ext: Default::default(),
    };
    assert!(
        inconsistent.validate_shape().is_err(),
        "one size alone cannot violate container arithmetic"
    );
    let mut changed = original.clone();
    changed.plaintext_bytes = 1;
    changed.ciphertext_bytes =
        hub_core::content::ContentContainerHeader::new(original.content_id, [0; 16], 1)
            .unwrap()
            .ciphertext_bytes()
            .unwrap();
    let (edit, object) = build_message_revision_with_attachment_reference(
        &owner,
        room_id,
        channel_id,
        &changed,
        Some(sent.operation_id),
        1200,
    );
    let edit_id = edit.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![edit], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&edit_id), "{report:?}");
    let view = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, sent.operation_id)
        .unwrap()
        .unwrap();
    assert!(view.edited);
    let ScopedMessageContent::Available { attachments, .. } = view.content else {
        panic!("edited unavailable");
    };
    assert_eq!(attachments[0].plaintext_bytes, original.plaintext_bytes);
    assert_eq!(attachments[0].ciphertext_bytes, original.ciphertext_bytes);
    assert_eq!(
        attachments[0].origin_operation_id,
        original.origin_operation_id
    );
    assert_eq!(
        attachments[0].ciphertext_blob_hash,
        original.ciphertext_blob_hash
    );
    assert_eq!(attachments[0].state, ScopedAttachmentState::Available);
    let inspected = owner
        .app
        .scoped_rooms()
        .inspect_scoped_attachment_prefix(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            original.origin_operation_id,
        )
        .await
        .unwrap();
    assert_eq!(inspected.file_bytes, bytes.len() as u64);
    assert_eq!(
        inspected.prefix.len(),
        crate::ATTACHMENT_SAFETY_PREFIX_BYTES
    );
    assert!(inspected.file_bytes > changed.plaintext_bytes);
    let operation = authoring::find_scope_operation(
        owner.app.store(),
        owner_writer_scope(&owner, room_id, channel_id),
        original.origin_operation_id,
    )
    .unwrap()
    .unwrap();
    let origin =
        hub_core::channel_publication::decode_scoped_channel_publication(&operation).unwrap();
    assert_eq!(
        origin.commitment.binding.ciphertext_bytes,
        original.ciphertext_bytes
    );
    assert_ne!(
        origin.commitment.binding.ciphertext_bytes,
        changed.ciphertext_bytes
    );
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .scoped_attachment_origin_binding(room_id, channel_id, original.origin_operation_id)
            .unwrap(),
        origin.commitment.binding
    );
    let destination = tempfile::tempdir().unwrap();
    let output = destination.path().join("notes.txt");
    let exported = owner
        .app
        .scoped_rooms()
        .export_scoped_attachment(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            original.origin_operation_id,
            &output,
        )
        .await
        .unwrap();
    assert_eq!(exported.file_bytes, bytes.len() as u64);
    assert_eq!(std::fs::read(output).unwrap(), bytes);
    assert!(
        matches!(
            owner
                .app
                .scoped_rooms()
                .preview_scoped_attachment(
                    owner.device(),
                    &owner.blobs,
                    room_id,
                    channel_id,
                    original.origin_operation_id,
                    1
                )
                .await,
            Err(ScopedRoomError::AttachmentPreviewTooLarge { .. })
        ),
        "actual plaintext read still obeys its cap"
    );
}

/// The text and attachments the message `create_operation_id` shows to
/// `owner`, and whether it reads as edited.
fn shown_content(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> (Option<String>, Vec<ScopedMessageAttachmentReference>, bool) {
    let view = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, create_operation_id)
        .unwrap()
        .unwrap();
    let ScopedMessageContent::Available {
        text, attachments, ..
    } = view.content
    else {
        panic!("message content unavailable: {:?}", view.content);
    };
    (text, attachments, view.edited)
}

/// Swarm finding (2026-10-11): an edit of a Space message kept only its
/// text, and every device then listed the message with no files. An edit
/// changes the text only, as a DM edit does: the files stay, shown, carried
/// on in the edit's own body, and still referenced -- so still served.
#[tokio::test]
async fn editing_a_message_keeps_its_attachments() {
    let owner = TestAccount::create("edit-keeps-attachments").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let sources = tempfile::tempdir().unwrap();
    let attachment = outgoing_attachment(sources.path(), "photo.png", "image/png", b"png bytes");
    let scoped = owner.app.scoped_rooms();
    let sent = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "before",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();
    let (_, original, _) = shown_content(&owner, room_id, channel_id, sent.operation_id);
    assert_eq!(original.len(), 1);
    let origin = original[0].origin_operation_id;

    scoped
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            "after",
            &[],
            1_200,
        )
        .unwrap();
    let (text, attachments, edited) = shown_content(&owner, room_id, channel_id, sent.operation_id);
    assert!(edited);
    assert_eq!(text.as_deref(), Some("after"));
    assert_eq!(attachments, original);

    // The edit's own body carries the files on.
    let message = scoped
        .resolve_message(room_id, channel_id, sent.operation_id)
        .unwrap()
        .unwrap();
    let current = message.current.expect("the edit shows");
    assert_ne!(current.unsigned.operation_id, sent.operation_id);
    let projection::MessageBodyRead::Opened(body) = scoped
        .open_message_body(owner.device(), room_id, channel_id, &current)
        .unwrap()
    else {
        panic!("the edit's body does not open");
    };
    assert_eq!(body.payload.text.unwrap().as_str(), "after");
    assert_eq!(body.payload.attachments.as_slice().len(), 1);
    assert_eq!(
        body.payload.attachments.as_slice()[0].origin_operation_id,
        origin
    );

    // Still referenced by the message, so a peer's permit request is granted.
    assert!(
        scoped
            .channel_has_live_attachment_reference(
                room_id,
                channel_id,
                origin,
                Some(owner.device())
            )
            .unwrap()
    );
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    assert_eq!(
        derived::referencing_creates(owner.app.store(), topic, origin).unwrap(),
        vec![sent.operation_id]
    );
}

/// An edit authored before edits carried a message's files on -- its own
/// body text only -- still shows the create's files, and the message still
/// references them: the reader and the decrypt worker both take a message's
/// attachments from its create, whatever an edit carries.
#[tokio::test]
async fn a_stored_text_only_edit_still_shows_the_creates_attachments() {
    let owner = TestAccount::create("text-only-edit-keeps-attachments").await;
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let sources = tempfile::tempdir().unwrap();
    let attachment =
        outgoing_attachment(sources.path(), "report.pdf", "application/pdf", b"%PDF-1.7");
    let scoped = owner.app.scoped_rooms();
    let sent = scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            "",
            vec![attachment],
            1_100,
        )
        .await
        .unwrap();
    let (text, original, _) = shown_content(&owner, room_id, channel_id, sent.operation_id);
    assert_eq!(text, None);
    let origin = original[0].origin_operation_id;
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    assert!(
        scoped
            .channel_has_live_attachment_reference(
                room_id,
                channel_id,
                origin,
                Some(owner.device())
            )
            .unwrap()
    );

    let payload = ChannelMessagePayload {
        ext: Default::default(),
        version: WireVersion::new(),
        text: Some(ChannelMessageText::new("caption".to_owned()).unwrap()),
        attachments: BoundedVec::new(Vec::new()).unwrap(),
    };
    let (edit, object) = build_message_revision(
        &owner,
        room_id,
        channel_id,
        &payload,
        Some(sent.operation_id),
        1_200,
    );
    let edit_id = edit.unsigned.operation_id;
    let report = scoped
        .import_operations(room_id, vec![edit], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&edit_id), "{report:?}");

    let (text, attachments, edited) = shown_content(&owner, room_id, channel_id, sent.operation_id);
    assert!(edited);
    assert_eq!(text.as_deref(), Some("caption"));
    assert_eq!(attachments, original);
    assert!(
        scoped
            .channel_has_live_attachment_reference(
                room_id,
                channel_id,
                origin,
                Some(owner.device())
            )
            .unwrap()
    );
    assert_eq!(
        derived::referencing_creates(owner.app.store(), topic, origin).unwrap(),
        vec![sent.operation_id]
    );

    // An edit of it now carries the create's files on again.
    scoped
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            "caption 2",
            &[],
            1_300,
        )
        .unwrap();
    let (text, attachments, _) = shown_content(&owner, room_id, channel_id, sent.operation_id);
    assert_eq!(text.as_deref(), Some("caption 2"));
    assert_eq!(attachments, original);
}

/// Announces a new epoch for `channel_id` as `owner` -- a
/// `CHANNEL_KEY_EPOCH` with reason `ROTATED`, naming the current epoch as
/// its previous one -- and admits it through the ordinary import path.
/// Hand-built, since the app rotates a channel only once a member lost
/// access to it (ADR 0055 plan slice S32), and seals no key for the new
/// epoch: the stale-stage refusal under test never needs one.
fn rotate_channel_epoch(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) {
    let scoped = owner.app.scoped_rooms();
    let local_authority = scoped.local_account_authority(room_id).unwrap();
    let account_id = local_authority.account_id();
    let channel = authoring::channel_scope(room_id, channel_id);
    let state = governance::state(&owner.app, room_id).unwrap();
    let current = state
        .channel_key_epoch(channel_id)
        .expect("channel has an admitted epoch")
        .epoch_id_body;

    let mut nonce = [0_u8; 32];
    OsEntropy.fill(&mut nonce).unwrap();
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            epoch: current.epoch + 1,
            issuer_account_id: account_id,
            issuer_device_id: owner.device().device_id(),
            issuer_device_generation: owner.device().generation(),
            nonce,
            previous_epoch_id: Some(derive_channel_key_epoch_id(&current).unwrap()),
            key_commitment: nonce,
        },
        reason: ChannelKeyEpochReasonKind::ROTATED,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
    // Signed with the header the owner's own evaluator drafts, as every
    // governance record is (ADR 0055 plan slice S46m).
    let signed = governance::sign(
        &owner.app,
        owner.device(),
        channel,
        &local_authority,
        &control,
        &[],
        now_ms,
    )
    .unwrap();
    let operation_id = signed.unsigned.operation_id;
    let report = scoped
        .import_operations(room_id, vec![signed], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&operation_id), "{report:?}");
}

async fn fetch_test_runtime(
    owner: &TestAccount,
) -> (crate::LocalDeviceNode, super::ScopedRoomSessionRuntime) {
    let node = owner
        .unlocked
        .duplicate()
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let network = MemoryNetwork::new();
    let endpoint = owner._identity.iroh_endpoint_id();
    let runtime = super::ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner._identity,
        owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        network.dialer(endpoint),
        network.listen(endpoint, hub_core::ALPN_ROOM_SCOPED_SESSION),
        super::session_runtime::ScopedSessionFanout {
            outbound_target_per_room: 0,
            inbound_limit_per_room: 15,
        },
    );
    (node, runtime)
}

fn remove_fetch_test_custody(owner: &TestAccount, reference: &ScopedMessageAttachmentReference) {
    owner
        .app
        .store()
        .physical_blobs()
        .remove_owner(
            hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes()),
            reference.ciphertext_bytes,
            &hub_store::PhysicalBlobOwner {
                kind: hub_store::PhysicalBlobOwnerKind::ScopedAttachment(reference.content_id),
            },
            super::session_runtime::current_time_ms().unwrap(),
        )
        .unwrap();
}

/// A fetch revalidates what it fetches after it waits on the content guard. A signed edit
/// landing meanwhile, its own reference renaming and resizing the file, changes nothing the
/// fetch checks -- an edit changes a message's text only -- so the fetch goes on; a delete
/// landing meanwhile refuses it.
#[tokio::test]
async fn fetch_revalidates_the_message_after_the_real_content_guard() {
    let owner = TestAccount::create("fetch-intent-signed-wait").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let source = tempfile::tempdir().unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "file",
            vec![outgoing_attachment(
                source.path(),
                "notes.txt",
                "text/plain",
                b"reviewed file",
            )],
            1100,
        )
        .await
        .unwrap();
    let original = message_reference(&owner, room, channel, sent.operation_id);
    let (node, sessions) = fetch_test_runtime(&owner).await;
    let guards = crate::scoped_attachment_fetch::ScopedAttachmentFetchGuards::default();
    let mut now = 1200;
    for (step, purpose) in [
        AttachmentFetchPurpose::Automatic,
        AttachmentFetchPurpose::Manual,
        AttachmentFetchPurpose::Manual,
    ]
    .into_iter()
    .enumerate()
    {
        remove_fetch_test_custody(&owner, &original);
        let current = message_reference(&owner, room, channel, sent.operation_id);
        assert_eq!(current.state, ScopedAttachmentState::NotDownloaded);
        let intent = AttachmentFetchIntent {
            purpose,
            expected_metadata: AttachmentFetchMetadata::from(&current),
        };
        let held = guards.acquire(original.content_id).await;
        let mut fetch = Box::pin(
            crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext(
                Arc::clone(&owner.app),
                node.endpoint(),
                &owner.blobs,
                &sessions,
                &guards,
                owner.device(),
                room,
                channel,
                sent.operation_id,
                original.origin_operation_id,
                &intent,
            ),
        );
        tokio::select! {
            result = &mut fetch => panic!("fetch did not reach its content guard: {result:?}"),
            observed = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                while !guards.has_waiter_for_tests(original.content_id) {
                    tokio::task::yield_now().await;
                }
            }) => observed.expect("fetch waits on the actual content guard"),
        }
        if step < 2 {
            let mut changed = original.clone();
            changed.file_name = "notes.exe".to_owned();
            changed.media_type = "application/octet-stream".to_owned();
            changed.plaintext_bytes += 1;
            changed.ciphertext_bytes = hub_core::content::ContentContainerHeader::new(
                changed.content_id,
                [0; 16],
                changed.plaintext_bytes,
            )
            .unwrap()
            .ciphertext_bytes()
            .unwrap();
            import_fetch_test_revision(&owner, room, channel, sent.operation_id, &changed, now);
            now += 1;
            drop(held);
            fetch
                .await
                .expect("an edit changes nothing the fetch revalidates");
            let shown = message_reference(&owner, room, channel, sent.operation_id);
            assert_eq!(
                AttachmentFetchMetadata::from(&shown),
                AttachmentFetchMetadata::from(&original)
            );
        } else {
            owner
                .app
                .scoped_rooms()
                .delete_message(owner.device(), room, channel, sent.operation_id, now)
                .unwrap();
            drop(held);
            assert!(matches!(
                fetch.await,
                Err(ScopedAttachmentFetchError::MessageDeleted)
            ));
        }
    }
    sessions.shutdown().await.unwrap();
    node.shutdown().await;
}

fn import_fetch_test_revision(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    create: RoomOperationId,
    reference: &ScopedMessageAttachmentReference,
    now: u64,
) {
    let (edit, object) = build_message_revision_with_attachment_reference(
        owner,
        room,
        channel,
        reference,
        Some(create),
        now,
    );
    let edit_id = edit.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![edit], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&edit_id), "{report:?}");
}

fn message_reference(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    create: RoomOperationId,
) -> ScopedMessageAttachmentReference {
    let view = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room, channel, create)
        .unwrap()
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = view.content else {
        panic!("attachment message unavailable");
    };
    attachments.into_iter().next().unwrap()
}

/// A message's attachment sizes are its create's, checked against the immutable origin: an edit
/// whose own reference underreports a large file leaves the message showing its real size, so
/// an automatic fetch still refuses it; and a create that underreports it is refused against
/// the origin's binding before anything is fetched.
#[tokio::test]
async fn automatic_fetch_refuses_an_underreported_large_origin_before_local_availability() {
    let owner = TestAccount::create("fetch-intent-large-origin").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let source = tempfile::tempdir().unwrap();
    let bytes = vec![b'a'; AUTO_ATTACHMENT_FETCH_BYTES as usize + 1];
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "file",
            vec![outgoing_attachment(
                source.path(),
                "large.bin",
                "application/octet-stream",
                &bytes,
            )],
            1100,
        )
        .await
        .unwrap();
    let original = message_reference(&owner, room, channel, sent.operation_id);
    assert!(original.plaintext_bytes > AUTO_ATTACHMENT_FETCH_BYTES);
    let preflight =
        |create: RoomOperationId, purpose, reference: &ScopedMessageAttachmentReference| {
            preflight_scoped_attachment_fetch(
                &owner.app,
                owner.device(),
                room,
                channel,
                create,
                original.origin_operation_id,
                &AttachmentFetchIntent {
                    purpose,
                    expected_metadata: AttachmentFetchMetadata::from(reference),
                },
            )
        };
    assert!(preflight(sent.operation_id, AttachmentFetchPurpose::Manual, &original).unwrap());
    assert!(matches!(
        preflight(
            sent.operation_id,
            AttachmentFetchPurpose::Automatic,
            &original
        ),
        Err(ScopedAttachmentFetchError::Intent(
            AttachmentFetchIntentError::AutomaticSizeLimit
        ))
    ));
    let mut forged = original.clone();
    forged.plaintext_bytes = 1;
    forged.ciphertext_bytes =
        hub_core::content::ContentContainerHeader::new(forged.content_id, [0; 16], 1)
            .unwrap()
            .ciphertext_bytes()
            .unwrap();

    // An edit underreporting it changes nothing shown.
    let (edit, object) = build_message_revision_with_attachment_reference(
        &owner,
        room,
        channel,
        &forged,
        Some(sent.operation_id),
        1200,
    );
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![edit], vec![object])
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    let shown = message_reference(&owner, room, channel, sent.operation_id);
    assert_eq!(shown.plaintext_bytes, original.plaintext_bytes);
    assert_eq!(shown.ciphertext_bytes, original.ciphertext_bytes);
    assert!(matches!(
        preflight(sent.operation_id, AttachmentFetchPurpose::Automatic, &shown),
        Err(ScopedAttachmentFetchError::Intent(
            AttachmentFetchIntentError::AutomaticSizeLimit
        ))
    ));
    for purpose in [
        AttachmentFetchPurpose::Automatic,
        AttachmentFetchPurpose::Manual,
    ] {
        assert!(matches!(
            preflight(sent.operation_id, purpose, &forged),
            Err(ScopedAttachmentFetchError::Intent(
                AttachmentFetchIntentError::MetadataChanged
            ))
        ));
    }

    // A create underreporting it is refused against the origin's binding.
    let (create, object) =
        build_message_with_attachment_reference(&owner, room, channel, &forged, 1300);
    let forged_create = create.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![create], vec![object])
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    for purpose in [
        AttachmentFetchPurpose::Automatic,
        AttachmentFetchPurpose::Manual,
    ] {
        assert!(matches!(
            preflight(forged_create, purpose, &forged),
            Err(ScopedAttachmentFetchError::Intent(
                AttachmentFetchIntentError::ReferenceMismatch
            ))
        ));
    }
}

fn cached_mirror_fixture(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    create: RoomOperationId,
    reference: &ScopedMessageAttachmentReference,
) -> (
    hub_store::MirrorSourceTarget,
    hub_store::MirrorContentBinding,
    u64,
) {
    let rooms = owner.app.scoped_rooms();
    // Fixtures explicitly derive the current signed payload refs, as the actual
    // account scoped-session worker does. The proof path never calls this worker.
    while !rooms
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    let setting = owner
        .app
        .store()
        .begin_mirror_epoch(room, 0, true)
        .unwrap()
        .epoch;
    let owner_lock = rooms.room_owner(room).unwrap();
    let held = owner_lock.lock().unwrap();
    assert!(governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
    (
        hub_store::MirrorSourceTarget {
            room_id: room,
            channel_id: channel,
            local_account_id: rooms.local_account_id().unwrap(),
            create_operation_id: create,
            origin_operation_id: reference.origin_operation_id,
        },
        hub_store::MirrorContentBinding {
            content_id: reference.content_id,
            blob: hub_store::PhysicalBlobKey::from_bytes(
                *reference.ciphertext_blob_hash.as_bytes(),
            ),
            exact_bytes: reference.ciphertext_bytes,
        },
        setting,
    )
}

#[tokio::test]
async fn cached_mirror_proof_pins_real_authenticated_bytes_and_preserves_own() {
    for shared in [false, true] {
        cached_mirror_proof_case(shared).await;
    }
}

async fn cached_mirror_proof_case(shared: bool) {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("cached-mirror-actual-bytes").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let channel = if shared {
        owner
            .app
            .scoped_rooms()
            .create_channel(owner.device(), room, "second public", 1050)
            .unwrap()
    } else {
        channel
    };
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "visible reference",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "mirror.txt",
                "text/plain",
                b"actual complete attachment",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    let (target, binding, setting) =
        cached_mirror_fixture(&owner, room, channel, sent.operation_id, &reference);
    let cancelled = Arc::new(AtomicBool::new(false));
    index::take_keys_sealed_reads();
    let readable = owner
        .app
        .scoped_rooms()
        .prove_readable_cached_mirror(
            &super::mirror_custody_proof::CachedMirrorRepository::for_account_runtime(
                &owner.app,
                owner.blobs.clone(),
            ),
            owner.device(),
            target,
            binding,
            setting,
            None,
            &cancelled,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        index::take_keys_sealed_reads(),
        0,
        "no legacy all-grant scan"
    );
    let pinned = readable
        .pin_local(Arc::clone(&cancelled))
        .await
        .unwrap()
        .unwrap();
    assert!(pinned.promote(&owner.app, 1200, &cancelled).unwrap());
    let interests = owner
        .app
        .store()
        .mirror_interest_page(room, None, 64)
        .unwrap();
    assert_eq!(interests.interests.len(), 1);
    let owners = owner
        .app
        .store()
        .physical_blobs()
        .owners(binding.blob, 10)
        .unwrap();
    assert!(
        owners
            .iter()
            .any(|o| o.kind
                == hub_store::PhysicalBlobOwnerKind::ScopedAttachment(binding.content_id))
    );
    assert!(
        owners.iter().any(|o| o.kind
            == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(binding.content_id))
    );
}

#[tokio::test]
async fn cached_mirror_proof_cannot_promote_after_real_message_delete_or_setting_off() {
    use std::sync::atomic::AtomicBool;
    for setting_off in [false, true] {
        let owner = TestAccount::create("cached-mirror-final-race").await;
        let (room, channel) = setup_owned_channel(&owner, 1000);
        let sent = owner
            .app
            .scoped_rooms()
            .send_with_attachments(
                owner.device(),
                &owner.blobs,
                room,
                channel,
                "reference before race",
                vec![outgoing_attachment(
                    owner.staging_dir(),
                    "race.txt",
                    "text/plain",
                    b"standing bytes",
                )],
                1100,
            )
            .await
            .unwrap();
        let reference = message_reference(&owner, room, channel, sent.operation_id);
        let (target, binding, setting) =
            cached_mirror_fixture(&owner, room, channel, sent.operation_id, &reference);
        let cancelled = Arc::new(AtomicBool::new(false));
        let readable = owner
            .app
            .scoped_rooms()
            .prove_readable_cached_mirror(
                &super::mirror_custody_proof::CachedMirrorRepository::for_account_runtime(
                    &owner.app,
                    owner.blobs.clone(),
                ),
                owner.device(),
                target,
                binding,
                setting,
                None,
                &cancelled,
            )
            .unwrap()
            .unwrap();
        let pinned = readable
            .pin_local(Arc::clone(&cancelled))
            .await
            .unwrap()
            .unwrap();
        if setting_off {
            owner
                .app
                .store()
                .begin_mirror_epoch(room, setting, false)
                .unwrap();
        } else {
            owner
                .app
                .scoped_rooms()
                .delete_message(owner.device(), room, channel, sent.operation_id, 1200)
                .unwrap();
        }
        assert!(!matches!(
            pinned.promote(&owner.app, 1300, &cancelled),
            Ok(true)
        ));
        assert!(
            owner
                .app
                .store()
                .mirror_interest_page(room, None, 64)
                .unwrap()
                .interests
                .is_empty()
        );
        assert!(
            !owner
                .app
                .store()
                .physical_blobs()
                .owners(binding.blob, 10)
                .unwrap()
                .iter()
                .any(|o| o.kind
                    == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(
                        binding.content_id
                    ))
        );
    }
}

#[tokio::test]
async fn cached_mirror_missing_local_bytes_never_become_custody_from_metadata() {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("cached-mirror-missing-bytes").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "ledger exists",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "missing.txt",
                "text/plain",
                b"not present in empty store",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    let (target, binding, setting) =
        cached_mirror_fixture(&owner, room, channel, sent.operation_id, &reference);
    let cancelled = Arc::new(AtomicBool::new(false));
    let empty_dir = tempfile::tempdir().unwrap();
    let empty = FilesystemBlobStore::load(empty_dir.path()).await.unwrap();
    let repository =
        super::mirror_custody_proof::CachedMirrorRepository::for_account_runtime(&owner.app, empty);
    let readable = owner
        .app
        .scoped_rooms()
        .prove_readable_cached_mirror(
            &repository,
            owner.device(),
            target,
            binding,
            setting,
            None,
            &cancelled,
        )
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            owner
                .blobs
                .prepare_space_blob_fetch(
                    reference.ciphertext_blob_hash,
                    reference.ciphertext_bytes
                )
                .await
                .unwrap(),
            hub_net::SpaceBlobFetchPreparation::Local(_)
        ),
        "identical signed bytes really exist in the OTHER repository"
    );
    // There is no repository parameter here: those other complete bytes cannot
    // substitute for the account child repository captured by the private proof.
    assert!(readable.pin_local(cancelled).await.unwrap().is_none());
    assert!(
        owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap()
            .interests
            .is_empty()
    );
}

#[tokio::test]
async fn cached_mirror_rejects_a_discovery_binding_different_from_original_signed_origin() {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("cached-mirror-wrong-binding").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "canonical signed reference",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "signed.txt",
                "text/plain",
                b"signed exact bytes",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    let (target, mut binding, setting) =
        cached_mirror_fixture(&owner, room, channel, sent.operation_id, &reference);
    binding.exact_bytes += 1;
    assert!(
        owner
            .app
            .scoped_rooms()
            .prove_readable_cached_mirror(
                &super::mirror_custody_proof::CachedMirrorRepository::for_account_runtime(
                    &owner.app,
                    owner.blobs.clone()
                ),
                owner.device(),
                target,
                binding,
                setting,
                None,
                &AtomicBool::new(false)
            )
            .unwrap()
            .is_none()
    );
    assert!(
        owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap()
            .interests
            .is_empty()
    );
}

#[tokio::test]
async fn cached_mirror_final_identity_guard_refuses_removed_live_identity_marker() {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("cached-mirror-identity-changed").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "identity race",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "identity.txt",
                "text/plain",
                b"pinned before identity change",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    let (target, binding, setting) =
        cached_mirror_fixture(&owner, room, channel, sent.operation_id, &reference);
    let cancelled = Arc::new(AtomicBool::new(false));
    let readable = owner
        .app
        .scoped_rooms()
        .prove_readable_cached_mirror(
            &super::mirror_custody_proof::CachedMirrorRepository::for_account_runtime(
                &owner.app,
                owner.blobs.clone(),
            ),
            owner.device(),
            target,
            binding,
            setting,
            None,
            &cancelled,
        )
        .unwrap()
        .unwrap();
    let pinned = readable
        .pin_local(Arc::clone(&cancelled))
        .await
        .unwrap()
        .unwrap();
    // Leave room rows, old account frontier and physical revision unchanged.
    let path = owner.app.store().data_dir().join("identity.current");
    let saved = path.with_extension("saved");
    std::fs::rename(&path, &saved).unwrap();
    let outcome = pinned.promote(&owner.app, 1200, &cancelled);
    std::fs::rename(&saved, &path).unwrap();
    assert!(!matches!(outcome, Ok(true)));
    assert!(
        owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap()
            .interests
            .is_empty()
    );
}

async fn wait_cached_progress(
    owner: &TestAccount,
    room: RoomId,
    predicate: impl Fn(hub_store::MirrorRoomProgress) -> bool,
) {
    // Hang guard only; assertions concern real ledger/cursor state, not a latency SLA.
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let progress = owner.app.store().mirror_room_progress(room).unwrap();
            if predicate(progress) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cached child completes its actual work");
}

#[tokio::test]
async fn cached_runtime_pages_real_references_and_joins_on_off_without_removing_own() {
    let owner = TestAccount::create("cached-runtime-pages").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    for index in 0..65 {
        owner
            .app
            .scoped_rooms()
            .send_with_attachments(
                owner.device(),
                &owner.blobs,
                room,
                channel,
                "cached",
                vec![outgoing_attachment(
                    owner.staging_dir(),
                    &format!("file-{index}.txt"),
                    "text/plain",
                    &[index as u8],
                )],
                1100 + index,
            )
            .await
            .unwrap();
    }
    while !owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room]));
    let runtime = super::CachedMirrorRuntime::spawn(
        Arc::clone(&owner.app),
        owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        owner.blobs.clone(),
        None,
    )
    .unwrap();
    wait_cached_progress(&owner, room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    let progress = owner.app.store().mirror_room_progress(room).unwrap();
    assert!(
        progress.cursor.is_some(),
        "actual second candidate page durably checkpointed"
    );
    let mut after = None;
    let mut all = Vec::new();
    loop {
        let page = owner
            .app
            .store()
            .mirror_interest_page(room, after, 64)
            .unwrap();
        all.extend(page.interests);
        if !page.has_more {
            break;
        }
        after = page.after;
    }
    assert_eq!(
        all.len(),
        65,
        "every actual signed reference promoted once across page boundary"
    );
    for interest in &all {
        let owners = owner
            .app
            .store()
            .physical_blobs()
            .owners(interest.binding.blob, 10)
            .unwrap();
        assert!(owners.iter().any(|o| o.kind
            == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(
                interest.binding.content_id
            )));
        assert!(owners.iter().any(|o| o.kind
            == hub_store::PhysicalBlobOwnerKind::ScopedAttachment(interest.binding.content_id)));
    }
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    wait_cached_progress(&owner, room, |next| {
        !next.enabled && next.epoch > progress.epoch
    })
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while !owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap()
            .interests
            .is_empty()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    runtime.shutdown().await.unwrap();
    for interest in all {
        let owners = owner
            .app
            .store()
            .physical_blobs()
            .owners(interest.binding.blob, 10)
            .unwrap();
        assert!(owners.iter().any(|o| o.kind
            == hub_store::PhysicalBlobOwnerKind::ScopedAttachment(interest.binding.content_id)));
        assert!(!owners.iter().any(|o| o.kind
            == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(
                interest.binding.content_id
            )));
    }
}

#[tokio::test]
async fn cached_runtime_off_waits_for_actual_pinned_job_and_prevents_stale_promotion() {
    let owner = TestAccount::create("cached-runtime-off-pinned-job").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "race",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "pinned.txt",
                "text/plain",
                b"actual pinned bytes",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    while !owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    let pause = Arc::new(super::cached_mirror_runtime::MirrorRuntimePause::new());
    owner
        .app
        .scoped_room_runtime
        .cached_mirrors()
        .pause_next_job(Arc::clone(&pause));
    let runtime = super::CachedMirrorRuntime::spawn(
        Arc::clone(&owner.app),
        owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        owner.blobs.clone(),
        None,
    )
    .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room]));
    tokio::time::timeout(std::time::Duration::from_secs(60), pause.entered())
        .await
        .unwrap();
    let before = owner.app.store().mirror_room_progress(room).unwrap();
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    assert_eq!(
        owner.app.store().mirror_room_progress(room).unwrap().epoch,
        before.epoch,
        "replacement OFF epoch cannot run ahead of the held actual job"
    );
    pause.release();
    wait_cached_progress(&owner, room, |next| {
        !next.enabled && next.epoch > before.epoch
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert!(
        owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap()
            .interests
            .is_empty()
    );
    let blob = hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
    let owners = owner.app.store().physical_blobs().owners(blob, 10).unwrap();
    assert!(!owners.iter().any(|o| o.kind
        == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(reference.content_id)));
    assert!(owners.iter().any(
        |o| o.kind == hub_store::PhysicalBlobOwnerKind::ScopedAttachment(reference.content_id)
    ));
}

#[tokio::test]
async fn cached_runtime_unknown_preferences_preserve_prior_good_until_explicit_empty_hydration() {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("cached-runtime-hydration").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "existing good",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "prior.txt",
                "text/plain",
                b"prior protected bytes",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    let (target, binding, epoch) =
        cached_mirror_fixture(&owner, room, channel, sent.operation_id, &reference);
    let cancelled = Arc::new(AtomicBool::new(false));
    let repository =
        super::CachedMirrorRepository::for_account_runtime(&owner.app, owner.blobs.clone());
    let proof = owner
        .app
        .scoped_rooms()
        .prove_readable_cached_mirror(
            &repository,
            owner.device(),
            target,
            binding,
            epoch,
            None,
            &cancelled,
        )
        .unwrap()
        .unwrap();
    assert!(
        proof
            .pin_local(Arc::clone(&cancelled))
            .await
            .unwrap()
            .unwrap()
            .promote(&owner.app, 1200, &cancelled)
            .unwrap()
    );
    assert!(!owner.app.scoped_rooms().mirror_settings_ready());
    let runtime = super::CachedMirrorRuntime::spawn(
        Arc::clone(&owner.app),
        owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        owner.blobs.clone(),
        None,
    )
    .unwrap();
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        owner.app.store().mirror_room_progress(room).unwrap().epoch,
        epoch
    );
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .owners(binding.blob, 10)
            .unwrap()
            .iter()
            .any(|o| o.kind
                == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(binding.content_id))
    );
    // Empty is explicit only once preferences are hydrated for this exact identity.
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    wait_cached_progress(&owner, room, |next| !next.enabled && next.epoch > epoch).await;
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cached_runtime_old_settings_snapshot_cannot_replace_newer_actual_app_configuration() {
    let owner = TestAccount::create("cached-runtime-setting-serialization").await;
    let (room, _channel) = setup_owned_channel(&owner, 1000);
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room]));
    let (identity, old, rooms) = owner.app.scoped_rooms().mirror_settings_snapshot().unwrap();
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    owner
        .app
        .scoped_room_runtime
        .cached_mirrors()
        .configure(identity, old, rooms);
    assert!(
        owner
            .app
            .scoped_room_runtime
            .cached_mirrors()
            .configured_for_test()
            .is_empty()
    );
}

#[tokio::test]
async fn dropped_cached_runtime_keeps_registration_until_the_actual_pinned_job_exits() {
    let owner = TestAccount::create("cached-drop-registration").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "actual job",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "owned.txt",
                "text/plain",
                b"job pin lifetime",
            )],
            1100,
        )
        .await
        .unwrap();
    while !owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    let pause = Arc::new(super::cached_mirror_runtime::MirrorRuntimePause::new());
    owner
        .app
        .scoped_room_runtime
        .cached_mirrors()
        .pause_next_job(Arc::clone(&pause));
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room]));
    let device = owner
        .unlocked
        .duplicate()
        .unwrap()
        .into_shared_signing_device();
    let runtime = super::CachedMirrorRuntime::spawn(
        Arc::clone(&owner.app),
        Arc::clone(&device),
        owner.blobs.clone(),
        None,
    )
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(60), pause.entered())
        .await
        .unwrap();
    drop(runtime);
    assert!(
        super::CachedMirrorRuntime::spawn(
            Arc::clone(&owner.app),
            Arc::clone(&device),
            owner.blobs.clone(),
            None,
        )
        .is_none(),
        "the old actual job still owns the sole-account registration"
    );
    pause.release();
    let restarted = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            if let Some(runtime) = super::CachedMirrorRuntime::spawn(
                Arc::clone(&owner.app),
                Arc::clone(&device),
                owner.blobs.clone(),
                None,
            ) {
                break runtime;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    restarted.shutdown().await.unwrap();
}

#[tokio::test]
async fn cached_runtime_missing_derived_reference_preserves_enabled_prior_good() {
    let owner = TestAccount::create("cached-negative-incomplete-projection").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "real attachment",
            vec![outgoing_attachment(
                owner.staging_dir(),
                "retained.txt",
                "text/plain",
                b"must stay mirror protected",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    while !owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room]));
    let runtime = super::CachedMirrorRuntime::spawn(
        Arc::clone(&owner.app),
        owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        owner.blobs.clone(),
        None,
    )
    .unwrap();
    wait_cached_progress(&owner, room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    let before = owner.app.store().mirror_room_progress(room).unwrap();
    let interest = owner
        .app
        .store()
        .mirror_interest_observation(room, reference.content_id)
        .unwrap()
        .unwrap();
    let topic =
        hub_core::room_scope::derive_room_scope_id(&authoring::channel_scope(room, channel))
            .unwrap();
    let mut missing = hub_store::RoomScopedIndexDelta::for_room(room);
    missing.delete(
        hub_store::RoomScopedIndexTable::AttachmentRefs,
        &hub_store::attachment_refs_key(topic, reference.origin_operation_id, sent.operation_id),
    );
    owner
        .app
        .store()
        .commit_room_scoped_index(&missing)
        .unwrap();
    // No signed message deletion or payload change exists. The current index
    // fence may be valid while this derived projection row is incomplete.
    wait_cached_progress(&owner, room, |progress| {
        progress.epoch > before.epoch && progress.complete
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        owner
            .app
            .store()
            .mirror_interest_observation(room, reference.content_id)
            .unwrap(),
        Some(interest)
    );
    let blob = hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .owners(blob, 10)
            .unwrap()
            .iter()
            .any(|owner| owner.kind
                == hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(reference.content_id))
    );
}
fn spawn_cached_runtime(owner: &TestAccount) -> super::CachedMirrorRuntime {
    super::CachedMirrorRuntime::spawn(
        Arc::clone(&owner.app),
        owner
            .unlocked
            .duplicate()
            .unwrap()
            .into_shared_signing_device(),
        owner.blobs.clone(),
        None,
    )
    .unwrap()
}

#[tokio::test]
async fn cached_runtime_completes_under_steady_activity_without_decrypting_promoted_again() {
    const FILES: usize = 3;
    let owner = TestAccount::create("cached-runtime-steady-activity").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    for index in 0..FILES {
        owner
            .app
            .scoped_rooms()
            .send_with_attachments(
                owner.device(),
                &owner.blobs,
                room,
                channel,
                "steady",
                vec![outgoing_attachment(
                    owner.staging_dir(),
                    &format!("steady-{index}.txt"),
                    "text/plain",
                    &[index as u8; 32],
                )],
                1100 + index as u64,
            )
            .await
            .unwrap();
    }
    while !owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room)
        .unwrap()
        .emptied
    {}
    owner
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room]));
    let book = owner.app.scoped_room_runtime.cached_mirrors();
    let runtime = spawn_cached_runtime(&owner);
    wait_cached_progress(&owner, room, |progress| {
        progress.enabled && progress.complete
    })
    .await;
    assert_eq!(
        book.stream_decrypts_for_test(),
        FILES,
        "each attachment is stream-decrypted once"
    );
    let first = owner.app.store().mirror_room_progress(room).unwrap();
    // A steady activity stream: each event used to cancel the running pass.
    let stop = tokio_util::sync::CancellationToken::new();
    let publisher = {
        let app = Arc::clone(&owner.app);
        let stop = stop.clone();
        tokio::spawn(async move {
            while !stop.is_cancelled() {
                app.scoped_room_runtime
                    .runtime_events()
                    .publish(super::registry::ScopedRuntimeEvent::Activity(room));
                tokio::task::yield_now().await;
            }
        })
    };
    wait_cached_progress(&owner, room, |progress| {
        progress.enabled && progress.complete && progress.epoch > first.epoch
    })
    .await;
    stop.cancel();
    publisher.await.unwrap();
    runtime.shutdown().await.unwrap();
    assert_eq!(
        book.stream_decrypts_for_test(),
        FILES,
        "a promoted candidate this session is not decrypted again"
    );
    // A new session knows nothing; the store's exact interest still skips it.
    let second = owner.app.store().mirror_room_progress(room).unwrap();
    let runtime = spawn_cached_runtime(&owner);
    wait_cached_progress(&owner, room, |progress| {
        progress.enabled && progress.complete && progress.epoch > second.epoch
    })
    .await;
    runtime.shutdown().await.unwrap();
    assert_eq!(
        book.stream_decrypts_for_test(),
        FILES,
        "an interest already held at its exact binding is not decrypted again"
    );
    assert_eq!(
        owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap()
            .interests
            .len(),
        FILES
    );
}

#[tokio::test(flavor = "current_thread")]
async fn unsigned_stage_failure_and_abandonment_release_full_size_holds_before_retry() {
    let owner = TestAccount::create("stage-failure-retry-custody").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let files = tempfile::tempdir().unwrap();
    let first = outgoing_attachment(
        files.path(),
        "first.bin",
        "application/octet-stream",
        &vec![17; 256 * 1024],
    );
    let second = outgoing_attachment(
        files.path(),
        "second.bin",
        "application/octet-stream",
        &vec![18; 256 * 1024],
    );
    // Fail after the first attachment is imported. A source-file race would
    // depend on how the concurrent encryption tasks are scheduled, while this
    // exercises the same release of the earlier temporary hold every time.
    let hook = super::attachment_authoring::set_stage_hook(Box::new(|count| count == 1));
    let result = owner
        .app
        .scoped_rooms()
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            vec![first.clone(), second.clone()],
            1100,
            None,
        )
        .await;
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::ContentStaging(
                hub_store::ContentStagingError::Io { .. }
            ))
        ),
        "{result:?}"
    );
    drop(hook);
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .custody()
            .unwrap()
            .is_empty()
    );
    let failed_hashes = owner.blobs.list_ciphertext_hashes().await.unwrap();
    assert_eq!(
        failed_hashes.len(),
        1,
        "the first file was really imported before second-file failure"
    );
    for hash in &failed_hashes {
        let physical = hub_net::PhysicalBlobHash::from_bytes(*hash.as_bytes());
        assert!(
            owner
                .blobs
                .physical_pins_for_hash(physical)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !owner
                .app
                .store()
                .physical_blobs()
                .is_held(hub_store::PhysicalBlobKey::from_bytes(*hash.as_bytes()))
                .unwrap()
        );
    }
    let staged = owner
        .app
        .scoped_rooms()
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            vec![first.clone()],
            1200,
            None,
        )
        .await
        .unwrap();
    drop(staged);
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .custody()
            .unwrap()
            .is_empty(),
        "abandonment creates no permanent own-upload owner"
    );
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "retry",
            vec![first, second],
            1300,
        )
        .await
        .unwrap();
    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let message = page
        .messages
        .iter()
        .find(|m| m.create_operation_id == sent.operation_id)
        .unwrap();
    let ScopedMessageContent::Available { attachments, .. } = &message.content else {
        panic!("available");
    };
    assert_eq!(attachments.len(), 2);
    let custody = owner.app.store().physical_blobs().custody().unwrap();
    assert_eq!(
        custody.len(),
        2,
        "only the successful retry's committed originals remain owned"
    );
    for reference in attachments {
        let physical =
            hub_net::PhysicalBlobHash::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
        assert_eq!(
            owner.blobs.physical_pins_for_hash(physical).await.unwrap(),
            vec![hub_net::PhysicalBlobPin::ScopedAttachment(
                reference.content_id
            )]
        );
    }
    let mut collected = 0;
    for _ in 0..3 {
        if crate::collect_next_content_gc(
            &owner.app,
            &owner.blobs,
            2000 + hub_store::PHYSICAL_BLOB_GC_GRACE_MS,
        )
        .await
        .unwrap()
        .is_some()
        {
            collected += 1;
        } else {
            break;
        }
    }
    assert_eq!(
        collected, 2,
        "ordinary GC collects failed and abandoned staging originals only"
    );
    for hash in failed_hashes {
        assert!(matches!(
            owner.blobs.ciphertext_status(hash).await.unwrap(),
            hub_net::CiphertextBlobStatus::Missing
        ));
        assert!(
            owner
                .app
                .store()
                .physical_blobs()
                .get(hub_store::PhysicalBlobKey::from_bytes(*hash.as_bytes()))
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        owner.app.store().physical_blobs().custody().unwrap().len(),
        2
    );
}

#[tokio::test]
async fn later_origin_failure_preserves_first_committed_origin_only_and_retry_custody() {
    let owner = TestAccount::create("stage-partial-origin-custody").await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let files = tempfile::tempdir().unwrap();
    let first = outgoing_attachment(
        files.path(),
        "first.bin",
        "application/octet-stream",
        &vec![21; 4096],
    );
    let second = outgoing_attachment(
        files.path(),
        "second.bin",
        "application/octet-stream",
        &vec![22; 4096],
    );
    let scoped = owner.app.scoped_rooms();
    let mut staged = scoped
        .stage_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            vec![first.clone(), second.clone()],
            1100,
            None,
        )
        .await
        .unwrap();
    super::attachment_authoring::damage_second_staged_binding(&mut staged);
    let result =
        scoped.commit_staged_attachments(owner.device(), &mut staged, "partial", &[], None, 1200);
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::PhysicalBlob(
                hub_store::PhysicalBlobStoreError::HashSizeConflict
            ))
        ),
        "{result:?}"
    );
    scoped
        .finish_staged_attachments(&owner.blobs, staged)
        .await
        .unwrap();
    let writer = owner_writer_scope(&owner, room, channel);
    let origins = authoring::fetch_scope_operations(owner.app.store(), writer)
        .unwrap()
        .into_iter()
        .filter_map(|operation| {
            hub_core::channel_publication::decode_scoped_channel_publication(&operation).ok()
        })
        .filter(|publication| publication.kind == ChannelPublicationKind::ATTACHMENT)
        .collect::<Vec<_>>();
    assert_eq!(
        origins.len(),
        1,
        "first signed origin remains admitted; second and message did not land"
    );
    let binding = &origins[0].commitment.binding;
    let physical = hub_net::PhysicalBlobHash::from_bytes(*binding.ciphertext_blob_hash.as_bytes());
    assert_eq!(
        owner.blobs.physical_pins_for_hash(physical).await.unwrap(),
        vec![hub_net::PhysicalBlobPin::ScopedAttachment(
            binding.content_id
        )]
    );
    assert_eq!(
        owner.app.store().physical_blobs().custody().unwrap().len(),
        1
    );
    scoped
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "retry",
            vec![first, second],
            1300,
        )
        .await
        .unwrap();
    assert_eq!(
        owner.app.store().physical_blobs().custody().unwrap().len(),
        3,
        "one previously committed origin plus two successful retry origins, no failed-stage own orphan"
    );
}

#[tokio::test]
async fn origin_custody_duplicate_foreign_identity_and_stale_governance_cannot_create_upload_owner()
{
    let password = "stage-origin-authority-guard";
    let owner = TestAccount::create(password).await;
    let (room, channel) = setup_owned_channel(&owner, 1000);
    let files = tempfile::tempdir().unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "origin",
            vec![outgoing_attachment(
                files.path(),
                "origin.bin",
                "application/octet-stream",
                b"exact original bytes",
            )],
            1100,
        )
        .await
        .unwrap();
    let reference = message_reference(&owner, room, channel, sent.operation_id);
    let writer = owner_writer_scope(&owner, room, channel);
    let original =
        authoring::find_scope_operation(owner.app.store(), writer, reference.origin_operation_id)
            .unwrap()
            .unwrap();
    let authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room)
        .unwrap();
    let record = hub_core::room_scoped_support::RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: original.unsigned.id_body.scope,
        operation_id: original.unsigned.operation_id,
    };
    let token = hub_room::verify_scoped_support_signature(&record, &original, &authority)
        .unwrap()
        .into_owned_token();
    let batch = hub_store::RoomScopedAdmissionBatch {
        room_id: room,
        operations: BoundedVec::new(vec![token]).unwrap(),
        objects: BoundedVec::new(Vec::new()).unwrap(),
        index: hub_store::RoomScopedIndexDelta::default(),
        deletion_work: false,
        key_bundle_listings: Vec::new(),
    };
    let key = hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes());
    let prior = owner
        .app
        .store()
        .physical_blobs()
        .get(key)
        .unwrap()
        .unwrap();
    let duplicate = owner
        .app
        .store()
        .commit_room_scoped_attachment_origin(&batch, authoring::SCOPED_ROOM_WORK_LIMIT, 1200)
        .unwrap();
    assert_eq!(
        duplicate.operations,
        vec![hub_store::RoomScopedAdmissionItem::AlreadyPresent]
    );
    assert_eq!(
        owner.app.store().physical_blobs().get(key).unwrap(),
        Some(prior),
        "duplicate verified original preserves existing owner without another custody/budget mutation"
    );

    let foreign = TestAccount::create("foreign-origin-custody").await;
    assert!(matches!(
        foreign.app.store().commit_room_scoped_attachment_origin(
            &batch,
            authoring::SCOPED_ROOM_WORK_LIMIT,
            1200
        ),
        Err(hub_store::RoomScopedAdmissionError::InvalidAttachmentCustody)
    ));
    assert!(
        foreign
            .app
            .store()
            .physical_blobs()
            .custody()
            .unwrap()
            .is_empty()
    );
    assert_eq!(foreign.app.store().room_scoped_revision(room).unwrap(), 0);

    owner
        .app
        .store()
        .physical_blobs()
        .remove_owner(
            key,
            reference.ciphertext_bytes,
            &hub_store::PhysicalBlobOwner {
                kind: hub_store::PhysicalBlobOwnerKind::ScopedAttachment(reference.content_id),
            },
            1200,
        )
        .unwrap();
    let unowned = owner.app.store().physical_blobs().get(key).unwrap();
    assert!(matches!(
        owner.app.store().commit_room_scoped_attachment_origin(
            &batch,
            authoring::SCOPED_ROOM_WORK_LIMIT,
            1300
        ),
        Err(hub_store::RoomScopedAdmissionError::InvalidAttachmentCustody)
    ));
    assert_eq!(
        owner.app.store().physical_blobs().get(key).unwrap(),
        unowned,
        "a duplicate signed origin cannot resurrect a removed upload owner"
    );

    // Restore this actual committed original's owner before changing governance,
    // so the next rejection cannot be explained by the duplicate-owner guard.
    owner
        .app
        .store()
        .physical_blobs()
        .add_owner(
            key,
            reference.ciphertext_bytes,
            hub_store::PhysicalBlobOwner {
                kind: hub_store::PhysicalBlobOwnerKind::ScopedAttachment(reference.content_id),
            },
            1300,
        )
        .unwrap();
    let owned_before_governance_change = owner.app.store().physical_blobs().get(key).unwrap();

    let frontier = owner
        .app
        .store()
        .governance()
        .frontier(owner._identity.account_id())
        .unwrap();
    let root = owner
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(
                owner._identity.account_id(),
                hub_crypto::VaultRecordKind::Root,
            ),
            &VaultPassword::new(password),
            1300,
        )
        .unwrap();
    let sibling = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let addition = root
        .root()
        .authorize_device(
            &sibling,
            hub_crypto::IrohEndpointSecret::from_bytes([74; 32]).endpoint_id(),
            hub_core::governance::GovernanceRefs::new(frontier.clone()).unwrap(),
            authority
                .governance()
                .reduction()
                .accepted
                .iter()
                .map(|operation| operation.logical_height)
                .max()
                .unwrap()
                + 1,
        )
        .unwrap();
    owner
        .app
        .store()
        .governance()
        .append(&addition, &frontier)
        .unwrap();
    assert!(matches!(
        owner.app.store().commit_room_scoped_attachment_origin(
            &batch,
            authoring::SCOPED_ROOM_WORK_LIMIT,
            1400
        ),
        Err(hub_store::RoomScopedAdmissionError::InvalidAttachmentCustody)
    ));
    assert_eq!(
        owner.app.store().physical_blobs().get(key).unwrap(),
        owned_before_governance_change,
        "the real persisted frontier changed after original verification; same-writer fence refuses ownership"
    );
    assert_eq!(
        authoring::find_scope_operation(owner.app.store(), writer, reference.origin_operation_id)
            .unwrap(),
        Some(original),
        "all original signed bytes remain"
    );
}
