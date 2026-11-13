//! The grant GC rule (`hub_core::mailbox::grants::retained_in_ledger`): a revoked
//! provider-check grant leaves the store's grant table and digest exactly as it leaves the
//! client's ledger, a write under it is refused, and a revoked contact grant stays as its own
//! revision floor.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        grant_digest::grant_digest,
        grant_merge::merge_grant_updates,
        grants::{GrantExtensions, StoreGrantState},
        ops::FrameKind,
        requests::Put,
    },
    wire::Ed25519Signature,
};

const PROBE_TAG: [u8; 32] = [202; 32];

fn probe_key() -> hub_crypto::mailbox::MailboxSigningKey {
    hub_crypto::mailbox::MailboxSigningKey::from_seed([203; 32].into())
}

fn probe(f: &Fixture, revision: u32, state: GrantState) -> CanonicalBytes<GrantUpdate, 219> {
    let id = hub_core::mailbox::allocation_binding::grant_id(f.allocation, &PROBE_TAG).unwrap();
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id,
        payload: BoundedBytes::new(
            encode_canonical_body(&Grant {
                id,
                write_key: probe_key().public_key().into_bytes(),
                revision,
                max_items: 1,
                max_bytes: 8192,
                message_wakes_per_hour: 0,
                call_wakes_per_hour: 0,
                state,
                ext: GrantExtensions {
                    probe_slot: Some(f.slots[0]),
                    ..Default::default()
                },
            })
            .unwrap(),
        )
        .unwrap(),
        ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(PROBE_TAG),
    })
    .unwrap()
}

fn apply(
    f: &Fixture,
    request: u8,
    updates: Vec<CanonicalBytes<GrantUpdate, 219>>,
) -> GrantBatchReply {
    f.store
        .grant_batch(
            &f.actors[0],
            &f.context(0, request),
            &GrantBatch {
                grants: BoundedVec::new(updates).unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap()
        .into_outcome()
}

fn probe_put(f: &Fixture, request: u8) -> Put {
    let old = crate::put::tests::copy_request(f, 72, hub_core::mailbox::copy::Wake::NONE);
    let mut copy = old.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.grant_id =
        hub_core::mailbox::allocation_binding::grant_id(f.allocation, &PROBE_TAG).unwrap();
    header.not_after = f.clock.wall_ms + 600_000;
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    let context = f.context(0, request);
    let mut put = Put {
        copy: CanonicalBytes::from_value(&copy).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    put.signature = probe_key()
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::PUT.code(),
            &put.unsigned_bytes().unwrap(),
        )
        .unwrap();
    put
}

#[test]
fn a_revoked_probe_leaves_both_digests_and_its_writes_are_refused() {
    let f = Fixture::new(1);
    let contact_active = super::tests::known(&f, 77, 1, GrantState::ACTIVE);
    apply(
        &f,
        1,
        vec![contact_active.clone(), probe(&f, 1, GrantState::ACTIVE)],
    );
    let _ = f
        .store
        .put(f.clock, None, &f.context(0, 2), &probe_put(&f, 2))
        .unwrap();

    let contact_revoked = super::tests::known(&f, 77, 2, GrantState::REVOKED);
    let reply = apply(
        &f,
        3,
        vec![contact_revoked.clone(), probe(&f, 2, GrantState::REVOKED)],
    );
    // The client's ledger after the same decisions, through the shared merge rule.
    let empty = StoreGrantState {
        store_id: f.store.config.store_id,
        updates: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    let created = merge_grant_updates(
        &empty,
        f.store.config.store_id,
        &[contact_active, probe(&f, 1, GrantState::ACTIVE)],
    )
    .unwrap();
    let client = merge_grant_updates(
        &created,
        f.store.config.store_id,
        &[contact_revoked.clone(), probe(&f, 2, GrantState::REVOKED)],
    )
    .unwrap();
    assert!(client.updates.as_slice() == [contact_revoked]);
    assert_eq!(reply.digest, grant_digest(&client, f.allocation).unwrap());
    let usage: ControlUsage = f
        .store
        .read(|tx| Ok(tables::get(tx, schema::USAGE, &usage_key(f.allocation))?.unwrap()))
        .unwrap();
    assert_eq!(
        (usage.active, usage.retired),
        (0, 1),
        "only the contact floor stays"
    );

    // A ticket's write under the collected probe grant is refused.
    assert!(
        f.store
            .put(f.clock, None, &f.context(0, 4), &probe_put(&f, 4))
            .is_err()
    );
    // A revocation sent again finds nothing to retire and changes nothing.
    let again = apply(&f, 5, vec![probe(&f, 2, GrantState::REVOKED)]);
    assert_eq!(again.digest, reply.digest);
}

#[test]
fn a_reactivated_contact_grant_stays_above_its_revoked_floor() {
    let f = Fixture::new(1);
    apply(
        &f,
        1,
        vec![super::tests::known(&f, 77, 1, GrantState::ACTIVE)],
    );
    apply(
        &f,
        2,
        vec![super::tests::known(&f, 77, 2, GrantState::REVOKED)],
    );
    let old = apply(
        &f,
        3,
        vec![super::tests::known(&f, 77, 1, GrantState::ACTIVE)],
    );
    assert_eq!(
        old.results.as_slice()[0].decode().unwrap().state,
        GrantResultState::STALE,
        "an old ACTIVE decision never reopens a revoked grant"
    );
    let reactivated = apply(
        &f,
        4,
        vec![super::tests::known(&f, 77, 3, GrantState::ACTIVE)],
    );
    let result = reactivated.results.as_slice()[0].decode().unwrap();
    assert_eq!(result.state, GrantResultState::APPLIED);
    assert_eq!(result.revision, 3);
}
