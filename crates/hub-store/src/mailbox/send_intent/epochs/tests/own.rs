//! Root-signed owner state is the only grant-zero epoch authority.

use super::*;
use crate::mailbox::test_support::{owner_image, owner_service};

fn install(f: &Fixture, epoch: u32) {
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(f, epoch, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
}

#[test]
fn installed_root_roster_derives_own_variant_and_rechecks_exact_owner_cas() {
    let f = Fixture::new();
    let mut packet = fixtures::packet(true);
    packet.from_account = f.local.account();
    packet.to_account = f.local.account();
    packet.packet_id = hub_core::packet::derive_packet_id(&packet.packet_id_body()).unwrap();
    let compact =
        CompactSend::own_history(&packet, DeliveryId::from_bytes([44; 16]), 1, [45; 32]).unwrap();
    let row = f.store.mailbox().insert_compact_send(&compact).unwrap();
    let row = f
        .store
        .mailbox()
        .prepare_send(
            compact.key(),
            row.generation,
            &[
                fixtures::ticket(1, true, 86400),
                fixtures::ticket(2, true, 3600),
            ],
        )
        .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(fixtures::authority(&artifact)),
        172_800_000,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    let row = f
        .store
        .mailbox()
        .freeze_send(compact.key(), row.generation, &frozen)
        .unwrap();
    assert!(matches!(
        f.store.mailbox().prepare_own_epoch_variant(
            compact.key(),
            row.generation,
            Fixture::stores()[0],
            172_800_001
        ),
        Err(MailboxError::PendingAuthority)
    ));
    install(&f, 2);
    let stale = f
        .store
        .mailbox()
        .prepare_own_epoch_variant(
            compact.key(),
            row.generation,
            Fixture::stores()[0],
            172_800_001,
        )
        .unwrap()
        .unwrap();
    install(&f, 3);
    assert!(matches!(
        f.store.mailbox().install_epoch_variant(stale),
        Err(MailboxError::StateChanged)
    ));
    let prepared = f
        .store
        .mailbox()
        .prepare_own_epoch_variant(
            compact.key(),
            row.generation,
            Fixture::stores()[0],
            172_800_001,
        )
        .unwrap()
        .unwrap();
    let installed = f.store.mailbox().install_epoch_variant(prepared).unwrap();
    let destination = installed.destinations.as_slice()[0].decode().unwrap();
    let ticket = destination.ticket.decode().unwrap();
    assert_eq!(ticket.epoch, 3);
    assert!(ticket.grant_id.is_zero());
    assert_eq!(ticket.write_seed, [0; 32]);
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes([37; 32].into());
    assert_eq!(
        ticket.outer_key,
        secret
            .outer_key(ticket.store_id, 3)
            .unwrap()
            .public_key()
            .into_bytes()
    );
    assert_eq!(
        ticket.copy_key,
        *secret.own_copy_key(ticket.store_id).unwrap()
    );
    assert_eq!(installed.not_after, row.not_after);
    assert_eq!(
        f.store
            .mailbox()
            .load_send(compact.key())
            .unwrap()
            .unwrap()
            .inner
            .as_deref(),
        Some(frozen.inner())
    );
}
