//! Real device removal commits both lane and acceptor-prefix openings without changing consent.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use hub_core::friend::FriendDecisionBody;
use hub_crypto::{VaultPassword, VaultRecordKind};

async fn befriend(from: &Account, to: &Account, now: u64) {
    let requested = from
        .app
        .friend_authoring()
        .request(
            from.device.as_ref(),
            from.app.current_manifest_authority(from.id).unwrap(),
            &from.card,
            &to.card,
            FriendDisplayName::new("Friend".into()).unwrap(),
            now,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    admission::admit(
        Arc::clone(&to.app),
        &to.device,
        &requested.request,
        &from.operations,
        now + 1,
    )
    .await
    .unwrap();
    let accepted = to
        .app
        .friend_authoring()
        .accept(
            to.device.as_ref(),
            to.app.current_manifest_authority(to.id).unwrap(),
            &to.card,
            from.id,
            requested.request_id,
            now + 2,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    receive(from, accepted.decision, &accepted.authority_plan);
    assert_eq!(from.state(to.id), Some(ContactState::ACCEPTED));
    assert_eq!(to.state(from.id), Some(ContactState::ACCEPTED));
}

fn receive(
    to: &Account,
    decision: FriendDecisionBody,
    plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
) {
    let mut sequence = ArtifactAuthorityPageSequence::new(&decision.authority).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    let evidence = sequence.finalize().unwrap();
    FriendRequestIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.app.current_manifest_authority(to.id).unwrap(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(FriendControlBody::decision(decision), &evidence)
    .unwrap();
}

#[tokio::test]
async fn requester_device_removal_preserves_accepted_consent_and_audits_both_prefixes_after_reopen()
{
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let alice = Account::new(ALICE, 71);
        let bob = Account::new(BOB, 81);
        alice.knows(&bob);
        bob.knows(&alice);
        befriend(&bob, &alice, 1000).await;
        let removed = alice
            .app
            .friend_authoring()
            .end_friendship(
                alice.device.as_ref(),
                alice.app.current_manifest_authority(alice.id).unwrap(),
                &alice.card,
                bob.id,
                2000,
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        assert_eq!(removed.len(), 1);
        for ended in removed {
            receive(&bob, ended.decision, &ended.authority_plan);
        }
        befriend(&alice, &bob, 3000).await;
        let password = VaultPassword::new("current-first-contact-fixture");
        let (directory, sibling, device) = paired::join(&alice.app, &password).await;
        let before = sibling.rebuild_account_view(alice.id).unwrap();
        assert_eq!(
            before
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .first()
                .unwrap()
                .state,
            ContactState::ACCEPTED
        );
        let prepared = sibling
            .devices()
            .prepare_revoke(alice.device.device_id(), alice.device.generation())
            .unwrap();
        let root = alice
            .app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(alice.id, VaultRecordKind::Root),
                &password,
                hub_core::time::unix_now_ms_saturating(),
            )
            .unwrap();
        sibling.devices().commit_revoke(root, prepared).unwrap();
        let after = sibling.rebuild_account_view(alice.id).unwrap();
        let contact = after.snapshot.id_body.contacts.as_slice().first().unwrap();
        assert_eq!(contact.state, ContactState::ACCEPTED);
        assert_eq!(
            contact.request_id,
            before
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .first()
                .unwrap()
                .request_id
        );
        assert!(
            !contact
                .requested
                .as_ref()
                .unwrap()
                .freeze_governance_ids
                .is_empty()
        );
        drop(before);
        drop(after);
        drop(sibling);
        let reopened = hub_app::HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .device_id(),
            device.device_id()
        );
        assert_eq!(
            reopened
                .rebuild_account_view(alice.id)
                .unwrap()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .first()
                .unwrap()
                .state,
            ContactState::ACCEPTED
        );
    })
    .await
    .expect("requester device removal and consent replay stay bounded");
}
