//! Real signed decisions and receipts preserve the sender's frozen receipt preference.
use super::*;
use hub_store::{
    OutboxReceiptApplyOutcome, OutboxState, mailbox_next::receipt_intent::ReceiptPreference,
};

#[path = "../../src/friend_request_outbound/receipt.rs"]
mod classification;

#[tokio::test]
async fn disabled_receipts_never_select_direct_delivery_after_a_real_signed_decision() {
    for (enabled, marker) in [(true, 51), (false, 61)] {
        let alice = Account::new(ALICE, marker);
        let bob = Account::new(BOB, marker + 1);
        alice.knows(&bob);
        bob.knows(&alice);
        bob.app
            .store()
            .mailbox()
            .set_receipt_preference(
                bob.id,
                if enabled {
                    ReceiptPreference::Enabled
                } else {
                    ReceiptPreference::Disabled
                },
            )
            .unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        let requested = alice
            .app
            .friend_authoring()
            .request(
                alice.device.as_ref(),
                alice.app.current_manifest_authority(alice.id).unwrap(),
                &alice.card,
                &bob.card,
                FriendDisplayName::new("Alice".to_owned()).unwrap(),
                now,
                &mut Entropy(marker + 3),
            )
            .unwrap();
        admission::admit(
            Arc::clone(&bob.app),
            &bob.device,
            &requested.request,
            &alice.operations,
            now + 1,
        )
        .await
        .unwrap();
        let accepted = bob
            .app
            .friend_authoring()
            .accept(
                bob.device.as_ref(),
                bob.app.current_manifest_authority(bob.id).unwrap(),
                &bob.card,
                alice.id,
                requested.request_id,
                now + 2,
                &mut Entropy(marker + 4),
            )
            .unwrap();
        let ingress = FriendRequestIngress::new_with_authority(
            Arc::clone(&alice.app),
            Arc::clone(&alice.device),
            alice.app.current_manifest_authority(alice.id).unwrap(),
        )
        .unwrap();
        let prepared = ingress
            .receive_from_mailbox_with_finalized_authority(
                FriendControlBody::decision(accepted.decision.clone()),
                &finalize(&accepted),
            )
            .unwrap();
        assert_eq!(alice.state(bob.id), Some(ContactState::ACCEPTED));
        let mut pages = ArtifactAuthorityPageSequence::new(&prepared.body.authority).unwrap();
        prepared
            .authority_plan
            .for_each_page(|page| pages.accept_page(page).unwrap())
            .unwrap();
        pages.accept_eof().unwrap();
        let receipt = hub_net::FriendReceipt {
            body: prepared.body,
            authority: pages.finalize().unwrap(),
        };
        let outcome = bob
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&receipt, hub_core::time::unix_now_ms_saturating())
            .unwrap();
        assert_eq!(classification::current_delivery_evidence(&outcome), enabled);
        assert!(if enabled {
            matches!(outcome, OutboxReceiptApplyOutcome::Applied { .. })
        } else {
            matches!(outcome, OutboxReceiptApplyOutcome::SignalDisabled { .. })
        });
        let stored = bob
            .app
            .store()
            .outbox()
            .status(accepted.delivery.envelope.delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.state,
            if enabled {
                OutboxState::Delivered
            } else {
                OutboxState::Pending
            }
        );
    }
}
