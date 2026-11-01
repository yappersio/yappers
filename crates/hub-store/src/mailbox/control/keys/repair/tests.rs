//! Derived bindings repair current and retained receive paths without authoring policy.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{
    Fixture, install_receive_grants, owner_publication_image, owner_service,
};

#[test]
fn missing_receive_bindings_repair_in_bounded_turns_without_creating_grants() {
    for (retained, remove_decision) in [(false, false), (true, false), (false, true)] {
        let f = Fixture::new();
        install_receive_grants(&f);
        let account = f.local.account();
        let peer = f.peer.account();
        let service = Fixture::stores()[0];
        let ticket = f
            .store
            .mailbox()
            .owned_contact_ticket(account, peer, service)
            .unwrap();
        let tx = crate::durable_write(&f.store.database()).unwrap();
        persistence::remove(
            &tx,
            schema::MAILBOX_OWN_GRANTS,
            &binding_key(account, service, ticket.grant_id),
        )
        .unwrap();
        if remove_decision {
            persistence::remove(
                &tx,
                schema::MAILBOX_OWN_GRANTS,
                &owner::grant_decision_key(account, service, GrantKind::WRITE, ticket.grant_id),
            )
            .unwrap();
        }
        tx.commit().unwrap();
        if retained {
            let image = owner_publication_image(&f, 70, 1, 1);
            let prepared = f
                .store
                .mailbox()
                .prepare_control_image(account, image, |_| Some(owner_service().public_key()))
                .unwrap();
            f.store.mailbox().install_control_image(prepared).unwrap();
        }
        assert!(matches!(
            f.store
                .mailbox()
                .receive_key_candidates(account, service, ticket.grant_id, 1),
            Err(MailboxError::PendingAuthority)
        ));
        let first = f
            .store
            .mailbox()
            .repair_receive_bindings(account, None)
            .unwrap();
        assert_eq!(first.changed, !remove_decision);
        assert_eq!(first.issues, 0);
        assert_eq!(first.after.is_some(), retained);
        if let Some(after) = first.after {
            let rest = f
                .store
                .mailbox()
                .repair_receive_bindings(account, Some(after))
                .unwrap();
            assert!(rest.after.is_none());
            assert!(!rest.changed);
            assert_eq!(rest.issues, 0);
        }
        let result = f
            .store
            .mailbox()
            .receive_key_candidates(account, service, ticket.grant_id, 1);
        if remove_decision {
            assert!(matches!(result, Err(MailboxError::PendingAuthority)));
            assert!(
                f.store
                    .mailbox()
                    .own_grant_decision(account, service, GrantKind::WRITE, ticket.grant_id)
                    .unwrap()
                    .is_none()
            );
        } else {
            let keys = result.unwrap();
            assert_eq!(keys.len(), 1);
            assert_eq!(keys[0].peer(), peer);
        }
    }
}
