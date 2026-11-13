//! Every friend has an independently signed durable control; admission is paced across restart.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::{
    send_intent::{CompactSend, SendKey},
    test_support::{Fixture, TestAccount, owner_image, owner_service},
};
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    ids::DeliveryId,
    mailbox::{
        copy::InnerKind,
        request::TicketExchange,
        sync_types::MailboxSyncState,
        ticket::{ContactTicket, StoreTicket},
    },
    wire::Ed25519Signature,
};

fn draft(local: &TestAccount, state: &MailboxSyncState, job: &ClientMailboxUpdate) -> CompactSend {
    let roster = state.rosters.as_slice()[0].decode().unwrap();
    let service = roster.store_id;
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(state.mrs.into());
    let grant = secret
        .grant_id(service, roster.allocation, job.peer)
        .unwrap();
    let capability = StoreTicket {
        store_id: service,
        grant_id: grant,
        grant_revision: 1,
        write_seed: *secret
            .grant_write_key(service, job.peer, 1)
            .unwrap()
            .export_seed(),
        outer_key: secret
            .outer_key(service, state.epoch)
            .unwrap()
            .public_key()
            .into_bytes(),
        epoch: state.epoch,
        copy_key: *secret.copy_key(service, job.peer).unwrap(),
        retention_seconds: 86400,
        ext: Default::default(),
    };
    let ticket = local
        .device
        .sign_mailbox_ticket(
            local.account(),
            job.peer,
            ContactTicket {
                stores: BoundedVec::new(vec![CanonicalBytes::from_value(&capability).unwrap()])
                    .unwrap(),
                issuer_device: local.device.device_id(),
                issuer_generation: local.device.generation(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: hub_core::mailbox::ticket::ContactTicketExtensions {
                    provider_revision: Some(state.authority_epoch),
                    ..Default::default()
                },
            },
        )
        .unwrap();
    let mut locator = state.own_authority.decode().unwrap();
    locator.manifest_id = [0; 32];
    locator.revision = 0;
    locator.plaintext_hash = [0; 32];
    let routes = locator
        .routes
        .into_inner()
        .into_iter()
        .map(|value| {
            let mut route = value.decode().unwrap();
            route.record_id = [0; 32];
            CanonicalBytes::from_value(&route).unwrap()
        })
        .collect();
    locator.routes = BoundedVec::new(routes).unwrap();
    let exchange = local
        .device
        .sign_mailbox_ticket_exchange(TicketExchange {
            logical_id: job.logical,
            sender: job.account,
            recipient: job.peer,
            certificate: CanonicalBytes::from_value(&local.certificate).unwrap(),
            ticket: CanonicalBytes::from_value(&ticket).unwrap(),
            authority: CanonicalBytes::from_value(&locator).unwrap(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: hub_core::mailbox::request::TicketExchangeExtensions {
                bootstrap: Some(state.root_bootstrap.clone()),
                ..Default::default()
            },
        })
        .unwrap();
    CompactSend::provider_update(
        &exchange,
        job.created_at,
        job.seed,
        &[capability],
        job.generation,
    )
    .unwrap()
}

#[test]
fn three_thousand_friend_updates_are_signed_once_paced_and_resume_at_the_next_friend_after_restart()
{
    let f = Fixture::new();
    let account = f.local.account();
    let state = owner_image(&f, 1, 2, 2);
    let image = f
        .store
        .mailbox()
        .prepare_control_image(account, state.clone(), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let jobs = (1u32..=3000)
        .map(|index| {
            let mut peer = [0; 32];
            peer[..4].copy_from_slice(&index.to_be_bytes());
            peer[31] = 1;
            let mut logical = [0; 16];
            logical[..4].copy_from_slice(&index.to_be_bytes());
            ClientMailboxUpdate {
                account,
                peer: AccountId::from_bytes(peer),
                generation: 2,
                logical: DeliveryId::from_bytes(logical),
                seed: [index as u8; 32],
                created_at: 1000,
                staged: false,
                ext: Default::default(),
            }
        })
        .collect::<Vec<_>>();
    let tx = crate::durable_write(&f.store.database()).unwrap();
    queue_updates(&tx, &jobs).unwrap();
    tx.commit().unwrap();
    let first = f
        .store
        .mailbox()
        .next_mailbox_update(account)
        .unwrap()
        .unwrap();
    assert_eq!(first.logical, jobs[0].logical);
    assert!(
        f.store
            .mailbox()
            .stage_mailbox_update(&first, &draft(&f.local, &state, &first), 1000)
            .unwrap()
    );
    let second = f
        .store
        .mailbox()
        .next_mailbox_update(account)
        .unwrap()
        .unwrap();
    let second_draft = draft(&f.local, &state, &second);
    assert!(
        !f.store
            .mailbox()
            .stage_mailbox_update(&second, &second_draft, 1000)
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .load_send(second_draft.key())
            .unwrap()
            .is_none()
    );
    let Fixture {
        store,
        directory,
        local,
        ..
    } = f;
    drop(store);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .unwrap()
            .logical,
        second.logical
    );
    assert!(
        !store
            .mailbox()
            .mailbox_update_ready(account, 2, 1249)
            .unwrap()
    );
    assert!(
        store
            .mailbox()
            .stage_mailbox_update(&second, &second_draft, 1250)
            .unwrap()
    );
    for (index, job) in jobs.iter().enumerate().skip(2) {
        assert!(
            store
                .mailbox()
                .stage_mailbox_update(
                    job,
                    &draft(&local, &state, job),
                    1000 + index as u64 * MAILBOX_UPDATE_SPACING_MS
                )
                .unwrap()
        );
    }
    assert!(
        store
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.mailbox().mailbox_update_progress(account, 2).unwrap(),
        (3000, 3000, 0)
    );
    // Inspect real artifacts and their recipient signatures; there are no fabricated storage receipts.
    for job in jobs.iter().step_by(73) {
        let key = SendKey {
            account,
            logical_id: job.logical,
            revision: 0,
            kind: InnerKind::TICKET_EXCHANGE,
        };
        let send = store.mailbox().load_send(key).unwrap().unwrap();
        let exchange: TicketExchange =
            decode_canonical_body(send.artifact.as_ref().unwrap()).unwrap();
        assert_eq!(exchange.recipient, job.peer);
        assert_eq!(exchange.logical_id, job.logical);
        let certificate = exchange.certificate.decode().unwrap();
        let issuer = hub_crypto::mailbox::verify_certificate(account, &certificate).unwrap();
        hub_crypto::mailbox::verify_contact_ticket(
            &issuer,
            job.peer,
            &exchange.ticket.decode().unwrap(),
        )
        .unwrap();
    }
}

/// MC-7: a closed store's final read stops being due once the longest retention has passed
/// since this device first wanted it; a new closing revision starts the wait afresh.
#[test]
fn a_closed_store_read_expires_after_the_longest_retention() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let mailbox = store.mailbox();
    let (account, device, service) = (
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([2; 32]),
        StoreId::from_bytes([3; 16]),
    );
    let retention = u64::from(hub_core::mailbox::provisioning::MAX_RETENTION_SECONDS) * 1_000;
    let start = 1_000_000;
    assert!(
        !mailbox
            .closed_mailbox_read_expired(account, device, service, 4, start)
            .unwrap()
    );
    assert!(
        !mailbox
            .closed_mailbox_read_expired(account, device, service, 4, start + retention - 1)
            .unwrap()
    );
    assert!(
        mailbox
            .closed_mailbox_read_expired(account, device, service, 4, start + retention)
            .unwrap()
    );
    assert!(
        !mailbox
            .closed_mailbox_read_expired(account, device, service, 5, start + retention)
            .unwrap(),
        "another closing revision waits afresh"
    );
}

/// MC-8: a pace written before the clock moved back does not hold the queue until the clock
/// catches up; a pace within one spacing still waits.
#[test]
fn a_pace_from_before_a_clock_step_back_is_due() {
    assert!(!pace_due(1_000 + MAILBOX_UPDATE_SPACING_MS, 1_000));
    assert!(pace_due(
        1_000 + MAILBOX_UPDATE_SPACING_MS,
        1_000 + MAILBOX_UPDATE_SPACING_MS
    ));
    assert!(pace_due(10_000_000, 1_000), "a day-old clock step back");
}
