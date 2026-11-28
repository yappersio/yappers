//! FE-02 over the two friends of `block_tests`' fixture: a DM that completes a
//! send request this device's user kept drops the request's unsent row in its
//! own enqueue, and a retry of the same request answers with that delivery and
//! queues nothing.

use hub_store::{PendingSendOwner, PendingSendPut, SendRequestId};

use super::*;
use crate::{FriendPacketOutboundError, enqueue_friend_packet_completing_send};

async fn friends_with_account_core() -> Friends {
    let friends = friends().await;
    friends
        .alice
        .app
        .profile_authoring()
        .set(
            &friends.alice.device,
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Alice".to_owned())
                    .unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            1_900,
        )
        .unwrap();
    friends
}

fn text_deliveries_to(local: &LocalAccount, peer: AccountId) -> usize {
    let (deliveries, _) = local
        .app
        .store()
        .outbox()
        .pending_account_page(local.account_id, None, 100)
        .unwrap();
    deliveries
        .iter()
        .filter(|delivery| {
            delivery.envelope.to_account == peer
                && delivery.envelope.content_type.as_str()
                    == hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE
        })
        .count()
}

fn invalidate_view(app: &HubApp, account: AccountId) {
    let entry = app
        .store()
        .documents()
        .catalog_entries(account)
        .unwrap()
        .into_iter()
        .find(|entry| {
            entry.descriptor.account.as_ref().is_some_and(|body| {
                body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
            })
        })
        .unwrap();
    let descriptor =
        hub_store::DocumentDescriptor::new(account, entry.descriptor.account.unwrap()).unwrap();
    let snapshot = app
        .store()
        .documents()
        .get(account, descriptor.document_id)
        .unwrap()
        .unwrap();
    app.store()
        .documents()
        .compare_and_replace(
            &descriptor,
            Some(snapshot.revision),
            &snapshot.heads,
            &snapshot.bytes,
        )
        .unwrap();
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(account)
            .unwrap()
            .is_none()
    );
}

fn archive_count(local: &LocalAccount, peer: AccountId) -> usize {
    local
        .app
        .store()
        .message_archive()
        .page(local.account_id, peer, None, 100)
        .unwrap()
        .messages
        .len()
}

#[tokio::test]
async fn a_send_request_racing_local_revocation_never_retries_as_the_revoked_device() {
    let Friends { alice, bob } = friends_with_account_core().await;
    let owner = PendingSendOwner {
        account_id: alice.account_id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
    };
    let request_id = SendRequestId::from_bytes([0x5E; 16]);
    alice
        .app
        .store()
        .put_pending_send(owner, request_id, 2_000, b"sealed intent")
        .unwrap();
    let before_activity = alice
        .app
        .store()
        .packet_activity()
        .count(alice.account_id)
        .unwrap();
    let before_archive = archive_count(&alice, bob.account_id);
    let account = alice.account_id;
    let device = Arc::clone(&alice.device);
    crate::friend_test_hooks::set_before_generic_enqueue_hook(
        &alice.app,
        Box::new(move |app| {
            let root = AccountMnemonic::import(ALICE_WORDS)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let sibling = DeviceKeyBundle::generate(1, &mut PatternEntropy(202)).unwrap();
            let append = |operation: hub_core::governance::GovernanceEnvelope| {
                let before = app.current_manifest_authority(account).unwrap();
                let mut operations = before.operations().to_vec();
                operations.push(operation.clone());
                let governance = validate_complete_governance(account, &operations).unwrap();
                let manifest = governance.authority_snapshot().unwrap().manifest().clone();
                let mut catalog = hub_viewbase::ManifestCatalog::new();
                catalog.validate_and_insert(&manifest, &operations).unwrap();
                app.store()
                    .append_governance_with_manifest(
                        &operation,
                        before.manifest().id_body.governance_heads.as_slice(),
                        &catalog.validated_manifest(manifest.manifest_id).unwrap(),
                    )
                    .unwrap();
            };
            let before = app.current_manifest_authority(account).unwrap();
            let height = before
                .operations()
                .iter()
                .map(|operation| operation.unsigned.id_body.logical_height)
                .max()
                .unwrap()
                + 1;
            let add = root
                .authorize_device(
                    &sibling,
                    IrohEndpointId::from_bytes([203; 32]),
                    GovernanceRefs::new(
                        before
                            .manifest()
                            .id_body
                            .governance_heads
                            .as_slice()
                            .to_vec(),
                    )
                    .unwrap(),
                    height,
                )
                .unwrap();
            append(add.clone());
            let head = app
                .store()
                .local_sources()
                .head(hub_store::SourceSelector {
                    account_id: account,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                })
                .unwrap();
            let revoke = root
                .revoke_device(
                    device.device_id(),
                    device.generation(),
                    head.map_or(0, |head| head.source_seq),
                    head.map(|head| head.operation_id),
                    GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
                    height + 1,
                )
                .unwrap();
            append(revoke);
        }),
    );
    let result = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "revoked",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_100,
        request_id,
    );
    assert!(
        matches!(&result, Err(FriendPacketOutboundError::Authoring(error)) if matches!(error.as_ref(), crate::FriendPacketAuthoringError::Outbox(hub_store::OutboxStoreError::Governance(hub_store::GovernanceStoreError::FrontierConflict { .. })))),
        "{result:?}"
    );
    // The caller's retry of the same request authors nothing: the device is revoked now.
    let retried = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "revoked",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_200,
        request_id,
    );
    assert!(
        matches!(&retried, Err(FriendPacketOutboundError::Authoring(error)) if matches!(error.as_ref(), crate::FriendPacketAuthoringError::LocalDeviceInactive)),
        "{retried:?}"
    );
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 0);
    assert_eq!(archive_count(&alice, bob.account_id), before_archive);
    assert_eq!(
        alice
            .app
            .store()
            .packet_activity()
            .count(alice.account_id)
            .unwrap(),
        before_activity
    );
    assert_eq!(alice.app.store().pending_sends(owner).unwrap().len(), 1);
    assert!(
        alice
            .app
            .store()
            .send_receipt(owner, request_id)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_send_request_retries_view_invalidation_only_once() {
    let Friends { alice, bob } = friends_with_account_core().await;
    let owner = PendingSendOwner {
        account_id: alice.account_id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
    };
    let request_id = SendRequestId::from_bytes([0x5D; 16]);
    alice
        .app
        .store()
        .put_pending_send(owner, request_id, 2_000, b"sealed intent")
        .unwrap();
    let before_activity = alice
        .app
        .store()
        .packet_activity()
        .count(alice.account_id)
        .unwrap();
    let before_archive = archive_count(&alice, bob.account_id);
    let account = alice.account_id;
    crate::friend_test_hooks::set_before_generic_enqueue_hook(
        &alice.app,
        Box::new(move |app| {
            invalidate_view(app, account);
            crate::friend_test_hooks::set_before_generic_enqueue_hook(
                app,
                Box::new(move |app| invalidate_view(app, account)),
            );
        }),
    );
    let result = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "twice refused",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_100,
        request_id,
    );
    assert!(
        matches!(&result, Err(FriendPacketOutboundError::Authoring(error)) if matches!(error.as_ref(), crate::FriendPacketAuthoringError::Outbox(hub_store::OutboxStoreError::AccountViewUnavailable))),
        "{result:?}"
    );
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 0);
    assert_eq!(archive_count(&alice, bob.account_id), before_archive);
    assert_eq!(
        alice
            .app
            .store()
            .packet_activity()
            .count(alice.account_id)
            .unwrap(),
        before_activity
    );
    assert_eq!(alice.app.store().pending_sends(owner).unwrap().len(), 1);
    assert!(
        alice
            .app
            .store()
            .send_receipt(owner, request_id)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_send_request_racing_view_invalidation_rebuilds_and_commits_once() {
    let Friends { alice, bob } = friends_with_account_core().await;
    let owner = PendingSendOwner {
        account_id: alice.account_id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
    };
    let request_id = SendRequestId::from_bytes([0x5B; 16]);
    alice
        .app
        .store()
        .put_pending_send(owner, request_id, 2_000, b"sealed intent")
        .unwrap();
    let before_activity = alice
        .app
        .store()
        .packet_activity()
        .count(alice.account_id)
        .unwrap();
    let before_archive = archive_count(&alice, bob.account_id);
    let account = alice.account_id;
    crate::friend_test_hooks::set_before_generic_enqueue_hook(
        &alice.app,
        Box::new(move |app| invalidate_view(app, account)),
    );
    let delivery = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "after preflight",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_100,
        request_id,
    )
    .unwrap();
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 1);
    assert_eq!(archive_count(&alice, bob.account_id), before_archive + 1);
    assert_eq!(
        alice
            .app
            .store()
            .packet_activity()
            .count(alice.account_id)
            .unwrap(),
        before_activity + 1
    );
    assert!(alice.app.store().pending_sends(owner).unwrap().is_empty());
    let receipt = alice
        .app
        .store()
        .send_receipt(owner, request_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt,
        hub_store::SendReceipt::Direct {
            peer_account_id: bob.account_id,
            delivery_id: delivery.delivery_id,
            packet_id: delivery.packet_id,
        }
    );
    let again = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "after preflight",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_200,
        request_id,
    )
    .unwrap();
    assert_eq!(again.delivery_id, delivery.delivery_id);
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 1);
}

/// Holds `app`'s next account-view rebuild just before it publishes: the first receiver answers
/// once a rebuild got there, and sending on the second lets it publish.
fn hold_next_rebuild(app: &HubApp) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (entered, rebuilding) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
        app,
        Box::new(move |_| {
            entered.send(()).unwrap();
            released.recv().unwrap();
        }),
    );
    (rebuilding, release)
}

/// MEDIUM-1: the desktop queues a DM holding its `operations` lock, which every other command
/// (keeping the next unsent message among them) waits for. With the account view stale and
/// another reader rebuilding it, that enqueue neither waits for the rebuild nor runs one: it
/// fails at once as unavailable, keeping the request's row, and the send resolves the view with
/// the lock released, then commits.
#[tokio::test]
async fn a_send_holding_the_desktop_lock_never_waits_for_the_account_view() {
    let Friends { alice, bob } = friends_with_account_core().await;
    let owner = PendingSendOwner {
        account_id: alice.account_id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
    };
    let request_id = SendRequestId::from_bytes([0x5F; 16]);
    alice
        .app
        .store()
        .put_pending_send(owner, request_id, 2_000, b"sealed intent")
        .unwrap();
    // As the desktop queues it under `operations`.
    let enqueue = |at_ms: u64| {
        crate::with_stored_account_view(|| {
            enqueue_friend_packet_completing_send(
                &alice.app,
                &alice.device,
                alice.account_id,
                bob.account_id,
                ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                    .unwrap(),
                &hub_core::direct_message::DirectMessage::encode_text(
                    "under the lock",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
                at_ms,
                request_id,
            )
        })
    };
    invalidate_view(&alice.app, alice.account_id);
    let (rebuilding, release) = hold_next_rebuild(&alice.app);
    std::thread::scope(|scope| {
        let rebuilder = scope.spawn(|| alice.app.current_checkpoint(alice.account_id).unwrap());
        rebuilding.recv().unwrap();
        let started = std::time::Instant::now();
        let result = enqueue(2_100);
        let waited = started.elapsed();
        release.send(()).unwrap();
        rebuilder.join().unwrap();
        assert!(
            waited < std::time::Duration::from_secs(1),
            "the send waited {waited:?} under the lock for another reader's rebuild"
        );
        assert!(
            result
                .as_ref()
                .is_err_and(FriendPacketOutboundError::is_account_view_unavailable),
            "{result:?}"
        );
    });
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 0);
    assert_eq!(alice.app.store().pending_sends(owner).unwrap().len(), 1);

    // Nobody rebuilding: the send under the lock runs no rebuild either.
    invalidate_view(&alice.app, alice.account_id);
    let refreshes = alice.app.account_view_refreshes_for_test();
    let result = enqueue(2_200);
    assert!(
        result
            .as_ref()
            .is_err_and(FriendPacketOutboundError::is_account_view_unavailable),
        "{result:?}"
    );
    assert_eq!(alice.app.account_view_refreshes_for_test(), refreshes);
    assert_eq!(alice.app.store().pending_sends(owner).unwrap().len(), 1);

    // With the lock released the send makes the view current, then commits.
    assert!(alice.app.await_current_account_view(
        alice.account_id,
        std::time::Instant::now() + crate::ACCOUNT_VIEW_WAIT
    ));
    let delivery = enqueue(2_300).unwrap();
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 1);
    assert!(alice.app.store().pending_sends(owner).unwrap().is_empty());
    assert_eq!(
        alice
            .app
            .store()
            .send_receipt(owner, request_id)
            .unwrap()
            .unwrap(),
        hub_store::SendReceipt::Direct {
            peer_account_id: bob.account_id,
            delivery_id: delivery.delivery_id,
            packet_id: delivery.packet_id,
        }
    );
}

#[tokio::test]
async fn a_send_request_racing_a_block_or_unfriend_never_uses_stale_authorization() {
    for block in [true, false] {
        let Friends { alice, bob } = friends_with_account_core().await;
        let owner = PendingSendOwner {
            account_id: alice.account_id,
            device_id: alice.device.device_id(),
            device_generation: alice.device.generation(),
        };
        let request_id = SendRequestId::from_bytes([0x5C; 16]);
        alice
            .app
            .store()
            .put_pending_send(owner, request_id, 2_000, b"sealed intent")
            .unwrap();
        let device = Arc::clone(&alice.device);
        let peer = bob.account_id;
        let account = alice.account_id;
        let after_refusal = Arc::new(std::sync::Mutex::new(None));
        let hook_refusal = Arc::clone(&after_refusal);
        crate::friend_test_hooks::set_before_generic_enqueue_hook(
            &alice.app,
            Box::new(move |app| {
                if block {
                    app.friend_private_decisions()
                        .block_ending_friendship(&device, peer, 2_050)
                        .unwrap();
                } else {
                    app.friend_private_decisions()
                        .remove_friend(&device, peer, 2_050)
                        .unwrap();
                }
                invalidate_view(app, account);
                *hook_refusal.lock().unwrap() = Some((
                    app.store().packet_activity().count(account).unwrap(),
                    app.store()
                        .message_archive()
                        .page(account, peer, None, 100)
                        .unwrap()
                        .messages
                        .len(),
                    app.store()
                        .outbox()
                        .pending_account_page(account, None, 100)
                        .unwrap()
                        .0
                        .len(),
                ));
            }),
        );
        let result = enqueue_friend_packet_completing_send(
            &alice.app,
            &alice.device,
            alice.account_id,
            bob.account_id,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "refused",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            2_100,
            request_id,
        );
        assert!(
            matches!(&result, Err(FriendPacketOutboundError::Authoring(error))
                if matches!(error.as_ref(), crate::FriendPacketAuthoringError::ContactNotAccepted)),
            "{result:?}"
        );
        let (activity, archive, outbox) = after_refusal.lock().unwrap().unwrap();
        assert_eq!(
            alice
                .app
                .store()
                .packet_activity()
                .count(alice.account_id)
                .unwrap(),
            activity
        );
        assert_eq!(archive_count(&alice, bob.account_id), archive);
        assert_eq!(
            alice
                .app
                .store()
                .outbox()
                .pending_account_page(alice.account_id, None, 100)
                .unwrap()
                .0
                .len(),
            outbox
        );
        assert_eq!(text_deliveries_to(&alice, bob.account_id), 0);
        assert_eq!(alice.app.store().pending_sends(owner).unwrap().len(), 1);
        assert!(
            alice
                .app
                .store()
                .send_receipt(owner, request_id)
                .unwrap()
                .is_none()
        );
    }
}

/// A DM sent for a kept request removes the row as it is queued; sending the
/// same request again -- after a crash between the commit and its answer, or
/// after an answer that was lost -- answers with the same delivery and queues
/// no second DM, and the request no longer keeps a row. The same request
/// named for another conversation is refused.
#[tokio::test]
async fn a_dm_for_a_send_request_is_queued_once_and_a_retry_answers_with_it() {
    let Friends { alice, bob } = friends().await;
    let owner = PendingSendOwner {
        account_id: alice.account_id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
    };
    let request_id = SendRequestId::from_bytes([0x5A; 16]);
    assert_eq!(
        alice
            .app
            .store()
            .put_pending_send(owner, request_id, 2_000, b"sealed intent")
            .unwrap(),
        PendingSendPut::Added
    );
    let text =
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap();
    let first = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        text.clone(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "hello bob",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_100,
        request_id,
    )
    .unwrap();
    assert!(alice.app.store().pending_sends(owner).unwrap().is_empty());
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 1);

    let again = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        text.clone(),
        &hub_core::direct_message::DirectMessage::encode_text(
            "hello bob",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_200,
        request_id,
    )
    .unwrap();
    assert_eq!(again.delivery_id, first.delivery_id);
    assert_eq!(again.packet_id, first.packet_id);
    assert_eq!(
        text_deliveries_to(&alice, bob.account_id),
        1,
        "the retry queued no second DM"
    );
    assert!(matches!(
        alice
            .app
            .store()
            .put_pending_send(owner, request_id, 2_300, b"sealed intent")
            .unwrap(),
        PendingSendPut::AlreadySent(_)
    ));

    let elsewhere = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        AccountId::from_bytes([0x77; 32]),
        text,
        &hub_core::direct_message::DirectMessage::encode_text(
            "hello bob",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        2_400,
        request_id,
    );
    assert!(
        matches!(
            elsewhere,
            Err(FriendPacketOutboundError::SendRequestMismatch)
        ),
        "{elsewhere:?}"
    );
}
