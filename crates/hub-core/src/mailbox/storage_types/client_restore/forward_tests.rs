//! Local publication and recovery rows retain opaque future fields through updates.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::storage_types::client_control::forward_tests::forward;
#[test]
fn future_restore_fields_survive_progress_and_unknown_stays_retained() {
    let account = AccountId::from_bytes([1; 32]);
    let owner = ClientPublicationOwner {
        account,
        store: StoreId::from_bytes([2; 16]),
        device: crate::ids::DeviceId::from_bytes([3; 32]),
        generation: 1,
        slot: crate::mailbox::operation_tests::head().publisher_slot,
        identity: [4; 32],
        authority: [5; 32],
        manifest_id: [6; 32],
        control: [7; 32],
        roster: [8; 32],
        control_revision: 1,
        ext: Default::default(),
    };
    forward(
        ClientPublicationReference {
            job: [3; 16],
            ext: Default::default(),
        },
        |row| row.job = [4; 16],
    );
    forward(owner.clone(), |r| r.control_revision += 1);
    forward(
        ClientPublicationRow {
            account,
            store: StoreId::from_bytes([2; 16]),
            job: [3; 16],
            head: CanonicalBytes::from_value(&crate::mailbox::operation_tests::head()).unwrap(),
            recovery_seed: None,
            state: ClientPublicationState::READY,
            next_page: 0,
            retire_previous_day: 1,
            owner: CanonicalBytes::from_value(&owner).unwrap(),
            ext: Default::default(),
        },
        |r| r.next_page += 1,
    );
    forward(
        ClientRestoreJob {
            account,
            peer: account,
            store: StoreId::from_bytes([2; 16]),
            job: [3; 16],
            head: CanonicalBytes::from_value(&crate::mailbox::operation_tests::head()).unwrap(),
            next_page: 0,
            received_bytes: 0,
            state: RecordDownloadState::DOWNLOADING,
            updated_at_ms: 1,
            revision: 1,
            format_level: 1,
            latest: true,
            ext: Default::default(),
        },
        |r| r.revision += 1,
    );
    forward(
        ClientRestorePage {
            account,
            job: [3; 16],
            index: 0,
            bytes: BoundedBytes::new(vec![4; 10]).unwrap(),
            ext: Default::default(),
        },
        |r| r.index += 1,
    );
    use crate::mailbox::storage_types::client_control::forward_tests::{locator, ticket};
    use crate::mailbox::{
        records::{
            RecoveryContactState, RecoveryContactSummary, RetiredContact, RetiredContactState,
        },
        sync_types::ReceivedTicket,
    };
    forward(
        ClientRecoveryContactRow {
            account,
            peer: account,
            summary: CanonicalBytes::from_value(&RecoveryContactSummary {
                peer: account,
                name: BoundedBytes::new(Vec::new()).unwrap(),
                bootstrap: None,
                state: RecoveryContactState::PENDING,
                ext: Default::default(),
            })
            .unwrap(),
            ext: Default::default(),
        },
        |r| r.peer = AccountId::from_bytes([2; 32]),
    );
    forward(
        ClientRecoveryRetiredRow {
            account,
            peer: account,
            decision: CanonicalBytes::from_value(&RetiredContact {
                account,
                grant_revision: 1,
                state: RetiredContactState::REMOVED,
                ext: Default::default(),
            })
            .unwrap(),
            ext: Default::default(),
        },
        |r| r.peer = AccountId::from_bytes([2; 32]),
    );
    forward(
        ClientRecoveredTicketRow {
            account,
            peer: account,
            received: CanonicalBytes::from_value(&ReceivedTicket {
                peer: account,
                ticket: ticket(),
                authority: locator(),
                ext: Default::default(),
            })
            .unwrap(),
            ext: Default::default(),
        },
        |r| r.peer = AccountId::from_bytes([2; 32]),
    );
}
