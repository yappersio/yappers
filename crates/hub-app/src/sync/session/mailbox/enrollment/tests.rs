//! Actual authenticated account sessions carry both state and independent slot proofs through tiny budgets.
use super::super::tests::sessions;
use super::*;
use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;
use hub_core::{
    bounded::BoundedVec, codec::CanonicalBytes, device_sync::SyncBudget,
    mailbox::storage_types::client_enrollment::ClientPendingEnrollment,
};
use hub_crypto::{VaultPassword, VaultRecordKind};

#[tokio::test]
async fn kind_six_waits_for_offline_sibling_then_root_approves_only_its_proven_slots() {
    let f = AcceptedFixture::new();
    let (_directory, replica) = f.install_second_device_app();
    let account = f.local.account_id();
    let authority = hub_viewbase::ValidatedMailboxAuthority::validate(
        account,
        f.local.proof.governance_operations.as_slice().to_vec(),
    )
    .unwrap();
    let prepared = replica
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    replica
        .store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let before = f
        .app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let roster = before.rosters.as_slice().first().unwrap().decode().unwrap();
    let store = roster.store_id;
    let route = before
        .own_authority
        .decode()
        .unwrap()
        .routes
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    let (descriptor, introduction) = hub_store::mailbox::test_support::owner_description(
        &route.store.decode().unwrap(),
        roster.plan.clone(),
        1000,
    );
    let first = f.local.device(0);
    let own = first
        .mailbox_enrollment_signer()
        .propose(account, &roster.certificate.decode().unwrap())
        .unwrap();
    f.app
        .store()
        .mailbox()
        .begin_store_enrollment(
            ClientPendingEnrollment {
                account,
                store,
                certificate: roster.certificate.clone(),
                descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
                introduction: CanonicalBytes::from_value(&introduction).unwrap(),
                missing: BoundedVec::new(Vec::new()).unwrap(),
                ext: Default::default(),
            },
            own,
        )
        .unwrap();
    let root = f
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, VaultRecordKind::Root),
            &VaultPassword::new("relationship-lifecycle-test"),
            4000,
        )
        .unwrap();
    assert!(
        !crate::mailbox::enrollment::complete_store_enrollment(&f.app, &root, store, 4000).unwrap()
    );
    assert!(
        f.app
            .store()
            .mailbox()
            .store_control(account, store)
            .unwrap()
            .unwrap()
            .roster
            == CanonicalBytes::from_value(&roster).unwrap()
    );
    let budget = SyncBudget {
        max_message_bytes: 1024,
        max_session_bytes: 4096,
        ..SyncBudget::profile_maximum()
    };
    let mut carried = false;
    for _ in 0..64 {
        let [mut source, mut recipient] = sessions(&f, &replica, budget).await;
        while let Some(record) = source.next_mailbox_record_on_cpu().await.unwrap() {
            assert!(wire_bytes(&record).unwrap() <= 1024);
            recipient
                .receive_mailbox_record_on_cpu(record)
                .await
                .unwrap();
        }
        while let Some(record) = recipient.next_mailbox_record_on_cpu().await.unwrap() {
            carried |= record.record_kind == DeviceSyncRecordKind::SLOT_PROPOSALS;
            source.receive_mailbox_record_on_cpu(record).await.unwrap();
        }
        source.finish_mailbox_on_cpu().await.unwrap();
        recipient.finish_mailbox_on_cpu().await.unwrap();
        if f.app
            .store()
            .mailbox()
            .store_enrollment_readiness(account, store)
            .unwrap()
            .missing
            .is_empty()
        {
            break;
        }
    }
    assert!(carried);
    assert!(
        crate::mailbox::enrollment::complete_store_enrollment(&f.app, &root, store, 4000).unwrap()
    );
    assert!(
        f.app
            .store()
            .mailbox()
            .pending_store_enrollments(account)
            .unwrap()
            .is_empty()
    );
    let after = f
        .app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    assert!(after.mrs == before.mrs);
    let enrolled = f
        .app
        .store()
        .mailbox()
        .store_control(account, store)
        .unwrap()
        .unwrap();
    assert!(
        !enrolled.ready,
        "remote control still needs its own authenticated reconciliation"
    );
    let enrolled = enrolled.roster.decode().unwrap();
    assert!(enrolled.revision > roster.revision);
    for index in 0..2 {
        let device = f.local.device(index);
        let key = device
            .derive_mailbox_slot(store, roster.allocation)
            .unwrap();
        assert!(
            enrolled
                .slots
                .as_slice()
                .iter()
                .any(|value| value.decode().unwrap().slot_key == key.public_key().into_bytes())
        );
    }
    let first = f.local.device(0);
    for _ in 0..64 {
        let [mut source, mut recipient] = sessions(&f, &replica, budget).await;
        while let Some(record) = source.next_mailbox_record_on_cpu().await.unwrap() {
            recipient
                .receive_mailbox_record_on_cpu(record)
                .await
                .unwrap();
        }
        source.finish_mailbox_on_cpu().await.unwrap();
        recipient.finish_mailbox_on_cpu().await.unwrap();
        if replica
            .store()
            .mailbox()
            .approved_slot_proposals(account)
            .unwrap()
            .iter()
            .flat_map(|row| row.proposals.as_slice())
            .any(|exact| exact.decode().unwrap().device == first.device_id())
        {
            return;
        }
    }
    panic!("completed enrollment must sync the first device's verified slot mapping");
}
