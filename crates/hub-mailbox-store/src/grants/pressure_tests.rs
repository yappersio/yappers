//! Restrictive grants work below the inbox margin without exempting mixed growth.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{MutationRequest, ReadyMutation, test_support::Fixture};
use hub_core::bounded::BoundedBytes;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

fn revised(f: &Fixture, revision: u32, state: GrantState) -> GrantBatch {
    let stored: StoredGrant = f
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WRITE, f.grant_id),
            )?
            .unwrap())
        })
        .unwrap();
    let mut update = stored.update.decode().unwrap();
    let mut grant: Grant = decode_canonical_body(update.payload.as_slice()).unwrap();
    grant.revision = revision;
    grant.state = state;
    update.payload = BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap();
    GrantBatch {
        grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()]).unwrap(),
        ext: Default::default(),
    }
}

#[test]
/// MS-3: in a mixed group under the reserve, the growing grant fails alone
/// (it never bypasses the protection) and the revocation still commits.
fn grant_revocation_survives_low_capacity_and_a_mixed_group_fails_only_its_growth() {
    let free = Arc::new(AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = free.clone();
    let f = Fixture::with_config(1, move |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    let active = revised(&f, 2, GrantState::ACTIVE);
    let revoked = revised(&f, 3, GrantState::REVOKED);
    free.store(1024 * 1024, Ordering::SeqCst);
    let group = [active, revoked.clone()]
        .into_iter()
        .enumerate()
        .map(|(i, request)| ReadyMutation {
            context: f.context(0, 80 + i as u8),
            actor: Some(f.actors[0].clone()),
            request: MutationRequest::Grants(request),
        })
        .collect::<Vec<_>>();
    let results = f
        .store
        .commit_group(f.clock, &group)
        .unwrap()
        .into_outcome();
    assert!(matches!(&results[0], Err(StoreError::Full)));
    assert!(results[1].is_ok());
    let f = f.reopen();
    let stored: Option<StoredGrant> = f
        .store
        .read(|tx| {
            tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WRITE, f.grant_id),
            )
        })
        .unwrap();
    let usage: hub_core::mailbox::storage_types::control_rows::ControlUsage = f
        .store
        .read(|tx| Ok(tables::get(tx, schema::USAGE, &super::usage_key(f.allocation))?.unwrap()))
        .unwrap();
    assert!(
        stored.is_none() && usage.ext.grant_floor == Some(3),
        "the revocation committed: its row left and the floor took its revision"
    );
    assert!(matches!(
        f.store.put(
            f.clock,
            None,
            &f.context(0, 50),
            &crate::put::tests::copy_request(&f, 89, hub_core::mailbox::copy::Wake::NONE)
        ),
        Err(StoreError::Denied)
    ));
}
