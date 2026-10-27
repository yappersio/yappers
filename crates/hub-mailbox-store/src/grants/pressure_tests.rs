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
fn grant_revocation_survives_low_capacity_but_mixed_group_does_not_bypass_protection() {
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
    let refusal = f.store.commit_group(f.clock, &group).err().unwrap();
    assert_eq!(refusal.code(), hub_core::mailbox_next::error::STORE_FULL);
    let f = f.reopen();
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
    let current: Grant =
        decode_canonical_body(stored.update.decode().unwrap().payload.as_slice()).unwrap();
    assert_eq!(current.revision, 1);
    let result = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 83), &revoked, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(
        result.results.as_slice()[0].decode().unwrap().state,
        GrantResultState::APPLIED
    );
    assert!(matches!(
        f.store.put(
            f.clock,
            None,
            &f.context(0, 50),
            &crate::put::tests::copy_request(&f, 89, hub_core::mailbox_next::copy::Wake::NONE)
        ),
        Err(StoreError::Denied)
    ));
}
