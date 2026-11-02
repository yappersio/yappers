//! Actual authenticated document sessions enforce bounded transfer and the account-source boundary.
use super::*;
use crate::sync::{DocumentActor, DocumentLimits};
use crate::{HubApp, friend_private_decision::lifecycle_tests::AcceptedFixture};
use hub_core::device_sync::SyncBudget;

pub(super) async fn sessions(
    f: &AcceptedFixture,
    replica: &HubApp,
    budget: SyncBudget,
) -> [DocumentSyncSession; 2] {
    let account = f.local.account_id();
    let mut result = Vec::new();
    for (app, peer, local_index, peer_index) in [
        (f.app.as_ref(), replica, 0, 1),
        (replica, f.app.as_ref(), 1, 0),
    ] {
        let local_device = f.local.device(local_index);
        let peer_device = f.local.device(peer_index);
        let open = peer
            .build_document_sync_open(&f.descriptor, &peer_device, budget)
            .unwrap();
        let context = app
            .authorize_sync_peer(
                account,
                peer_device.device_id(),
                peer_device.generation(),
                f.local.endpoint_id(peer_index),
            )
            .unwrap();
        let mut session = DocumentSyncSession::open_on_cpu(
            app,
            context,
            &open,
            f.descriptor.clone(),
            DocumentActor::new(local_device.device_id(), local_device.generation()).unwrap(),
            DocumentLimits::production(),
            budget,
        )
        .await
        .unwrap();
        session
            .prepare_mailbox_on_cpu(
                f.app.mailbox_catalog().unwrap(),
                local_device.mailbox_enrollment_signer(),
            )
            .await
            .unwrap();
        result.push(session);
    }
    result
        .try_into()
        .ok()
        .expect("the two authenticated session roles")
}

#[tokio::test]
async fn a_repeated_complete_private_image_does_not_report_progress() {
    let f = AcceptedFixture::new();
    let (_directory, replica) = f.install_second_device_app();
    for expected in [true, false] {
        let [mut source, mut recipient] =
            sessions(&f, &replica, SyncBudget::profile_maximum()).await;
        let page = source.next_mailbox_record_on_cpu().await.unwrap().unwrap();
        assert!(source.next_mailbox_record_on_cpu().await.unwrap().is_none());
        assert_eq!(
            recipient.receive_mailbox_record_on_cpu(page).await.unwrap(),
            expected
        );
        source.finish_mailbox_on_cpu().await.unwrap();
    }
}

#[tokio::test]
async fn small_negotiated_sessions_resume_exact_state_and_install_only_when_complete() {
    let f = AcceptedFixture::new();
    let (_directory, replica) = f.install_second_device_app();
    let account = f.local.account_id();
    let expected = f
        .app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let expected_bytes = encode_canonical_body(&expected).unwrap();
    let budget = SyncBudget {
        max_message_bytes: 1024,
        max_session_bytes: 4096,
        ..SyncBudget::profile_maximum()
    };
    let mut installed = false;
    let mut sessions_used = 0;
    for _ in 0..32 {
        let [mut source, mut recipient] = sessions(&f, &replica, budget).await;
        let page = source.next_mailbox_record_on_cpu().await.unwrap().unwrap();
        assert!(encode_canonical_body(&page).unwrap().len() <= 1024);
        assert!(source.next_mailbox_record_on_cpu().await.unwrap().is_none());
        installed = recipient.receive_mailbox_record_on_cpu(page).await.unwrap();
        source.finish_mailbox_on_cpu().await.unwrap();
        sessions_used += 1;
        if installed {
            break;
        }
        assert!(
            replica
                .store()
                .mailbox()
                .current_control_image(account)
                .unwrap()
                .is_none()
        );
    }
    assert!(installed && sessions_used > 1);
    assert_eq!(
        encode_canonical_body(
            &replica
                .store()
                .mailbox()
                .current_sync_state(account)
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        expected_bytes
    );
}

#[tokio::test]
async fn complete_hash_valid_state_cannot_install_under_a_different_authenticated_account() {
    let f = AcceptedFixture::new();
    let (_directory, replica) = f.install_second_device_app();
    let account = f.local.account_id();
    let mut state = f
        .app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    state.account = f.peer.account_id();
    let bytes = encode_canonical_body(&state).unwrap();
    let digest = *blake3::hash(&bytes).as_bytes();
    let page = MailboxStatePage {
        state_id: digest,
        publisher_revision: state.publisher_revision,
        index: 0,
        count: 1,
        total_bytes: bytes.len() as u32,
        digest,
        payload: BoundedBytes::new(bytes).unwrap(),
        ext: Default::default(),
    };
    let [_, mut recipient] = sessions(&f, &replica, SyncBudget::profile_maximum()).await;
    assert!(
        !recipient
            .receive_mailbox_record_on_cpu(
                DeviceSyncRecord::from_mailbox_state_page(&page).unwrap()
            )
            .await
            .unwrap(),
        "a rejected optional state never grants mailbox policy"
    );
    assert!(
        replica
            .store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    drop(recipient);
    let [_, mut next] = sessions(&f, &replica, SyncBudget::profile_maximum()).await;
    assert!(
        next.next_message_on_cpu().await.unwrap().is_some(),
        "the second document session still progresses"
    );
    assert!(
        !next
            .receive_mailbox_record_on_cpu(
                DeviceSyncRecord::from_mailbox_state_page(&page).unwrap()
            )
            .await
            .unwrap(),
        "the same rejected digest is a quiet no-op"
    );
    assert!(
        replica
            .store()
            .mailbox()
            .retained_sync_state(account, f.local.device(0).device_id())
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn absent_local_pins_defer_only_mailbox_state_and_the_exact_transfer_can_resume() {
    let f = AcceptedFixture::new();
    let (_directory, replica) = f.install_second_device_app();
    let account = f.local.account_id();
    let [mut source, mut recipient] = sessions(&f, &replica, SyncBudget::profile_maximum()).await;
    recipient
        .prepare_mailbox_on_cpu(
            Arc::new(MailboxCatalog::default()),
            f.local.device(1).mailbox_enrollment_signer(),
        )
        .await
        .unwrap();
    let page = source.next_mailbox_record_on_cpu().await.unwrap().unwrap();
    assert_eq!(page.decode_mailbox_state_page().unwrap().count, 1);
    assert!(
        !recipient
            .receive_mailbox_record_on_cpu(page.clone())
            .await
            .unwrap()
    );
    assert!(
        replica
            .store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    assert!(recipient.next_message_on_cpu().await.unwrap().is_some());
    recipient
        .prepare_mailbox_on_cpu(
            f.app.mailbox_catalog().unwrap(),
            f.local.device(1).mailbox_enrollment_signer(),
        )
        .await
        .unwrap();
    assert!(!recipient.receive_mailbox_record_on_cpu(page).await.unwrap());
    assert!(
        replica
            .store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn changing_source_does_not_starve_a_bounded_multisession_state_transfer() {
    let f = AcceptedFixture::new();
    let (_directory, replica) = f.install_second_device_app();
    let account = f.local.account_id();
    let budget = SyncBudget {
        max_message_bytes: 1024,
        max_session_bytes: 4096,
        ..SyncBudget::profile_maximum()
    };
    let catalog = f.app.mailbox_catalog().unwrap();
    let mut installed = false;
    for _ in 0..64 {
        let [mut source, mut recipient] = sessions(&f, &replica, budget).await;
        while let Some(record) = source.next_mailbox_record_on_cpu().await.unwrap() {
            installed |= recipient
                .receive_mailbox_record_on_cpu(record)
                .await
                .unwrap();
        }
        source.finish_mailbox_on_cpu().await.unwrap();
        if installed {
            break;
        }
        let mut next = f
            .app
            .store()
            .mailbox()
            .current_sync_state(account)
            .unwrap()
            .unwrap();
        next.publisher_revision += 1;
        let prepared = f
            .app
            .store()
            .mailbox()
            .prepare_control_image(account, next, |store| {
                catalog.pin(store).map(|pin| pin.service_key())
            })
            .unwrap();
        f.app
            .store()
            .mailbox()
            .install_control_image(prepared)
            .unwrap();
    }
    assert!(
        installed,
        "a frozen coherent state must finish while newer control changes accumulate"
    );
}
