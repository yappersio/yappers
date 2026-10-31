//! Transfer interruption, untrusted framing and source-fresh installation boundaries.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_publication_image, owner_service};
use hub_core::{bounded::BoundedBytes, mailbox::sync_types::MailboxSyncState};

fn pages(state: &MailboxSyncState) -> Vec<MailboxStatePage> {
    pages_with_size(state, 1000)
}
fn pages_with_size(state: &MailboxSyncState, page_bytes: usize) -> Vec<MailboxStatePage> {
    let bytes = encode_canonical_body(state).unwrap();
    let digest = *blake3::hash(&bytes).as_bytes();
    let count = bytes.len().div_ceil(page_bytes) as u32;
    bytes
        .chunks(page_bytes)
        .enumerate()
        .map(|(index, payload)| MailboxStatePage {
            state_id: digest,
            publisher_revision: state.publisher_revision,
            index: index as u32,
            count,
            total_bytes: bytes.len() as u32,
            digest,
            payload: BoundedBytes::new(payload.to_vec()).unwrap(),
            ext: Default::default(),
        })
        .collect()
}

#[test]
fn frozen_sender_survives_restart_churn_and_advances_only_after_clean_completion() {
    let f = Fixture::new();
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    let initial = owner_publication_image(&f, 1, 1, 1);
    let source = f
        .store
        .mailbox()
        .capture_sync_source(
            account,
            peer,
            initial.clone(),
            1000,
            &mut crate::mailbox::test_support::Entropy(80),
        )
        .unwrap();
    let digest = source.digest;
    let id = source.state_id;
    let mut changed = initial.clone();
    changed.publisher_revision += 1;
    let same = f
        .store
        .mailbox()
        .capture_sync_source(
            account,
            peer,
            changed,
            1000,
            &mut crate::mailbox::test_support::Entropy(81),
        )
        .unwrap();
    assert_eq!(same.digest, digest);
    assert_eq!(same.next_page, 0);
    f.store
        .mailbox()
        .finish_sync_source(account, peer, id, 0, 1)
        .unwrap();
    let path = f.directory.path().to_owned();
    drop(f.store);
    let store = crate::Store::open(Some(&path)).unwrap();
    let current = store.mailbox().sync_source(account, peer).unwrap().unwrap();
    assert_eq!(current.next_page, 1);
    let reframed = store
        .mailbox()
        .capture_sync_source(
            account,
            peer,
            initial,
            800,
            &mut crate::mailbox::test_support::Entropy(82),
        )
        .unwrap();
    assert_eq!(reframed.digest, digest);
    assert_ne!(reframed.state_id, id);
    assert_eq!(reframed.next_page, 0);
    store
        .mailbox()
        .finish_sync_source(account, peer, id, 1, 1)
        .unwrap();
    assert_eq!(
        store
            .mailbox()
            .sync_source(account, peer)
            .unwrap()
            .unwrap()
            .next_page,
        0
    );
    let count = reframed
        .state
        .as_bytes()
        .len()
        .div_ceil(reframed.page_bytes as usize) as u32;
    store
        .mailbox()
        .finish_sync_source(account, peer, reframed.state_id, 0, count)
        .unwrap();
    assert!(
        store
            .mailbox()
            .sync_source(account, peer)
            .unwrap()
            .is_none()
    );
}

#[test]
fn out_of_order_pages_and_exact_duplicates_resume_without_partial_control() {
    let f = Fixture::new();
    let state = owner_publication_image(&f, 1, 1, 1);
    let mut pages = pages(&state);
    assert!(pages.len() > 1);
    pages.reverse();
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    let mut complete = None;
    for page in &pages {
        complete = f
            .store
            .mailbox()
            .stage_sync_page(account, peer, page)
            .unwrap()
            .or(complete);
        let duplicate = f
            .store
            .mailbox()
            .stage_sync_page(account, peer, page)
            .unwrap();
        if complete.is_none() {
            assert!(duplicate.is_none());
        }
        assert!(
            f.store
                .mailbox()
                .current_control_image(account)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(complete.unwrap(), encode_canonical_body(&state).unwrap());
    let retained = f
        .store
        .mailbox()
        .retained_sync_state(account, peer)
        .unwrap()
        .unwrap();
    assert_eq!(retained.1, encode_canonical_body(&state).unwrap());
    let path = f.directory.path().to_owned();
    drop(f.store);
    let store = crate::Store::open(Some(&path)).unwrap();
    assert_eq!(
        store
            .mailbox()
            .stage_sync_page(account, peer, &pages[0])
            .unwrap()
            .unwrap(),
        encode_canonical_body(&state).unwrap()
    );
}

#[test]
fn conflicting_metadata_payload_or_digest_never_installs() {
    let f = Fixture::new();
    let state = owner_publication_image(&f, 1, 1, 1);
    let pages = pages(&state);
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    f.store
        .mailbox()
        .stage_sync_page(account, peer, &pages[0])
        .unwrap();
    let mut conflict = pages[0].clone();
    conflict.publisher_revision += 1;
    assert!(matches!(
        f.store.mailbox().stage_sync_page(account, peer, &conflict),
        Err(MailboxError::ImmutableConflict)
    ));
    conflict = pages[0].clone();
    conflict.payload = BoundedBytes::new(vec![5; conflict.payload.len()]).unwrap();
    assert!(matches!(
        f.store.mailbox().stage_sync_page(account, peer, &conflict),
        Err(MailboxError::ImmutableConflict)
    ));
    let mut wrong = pages.clone();
    for page in &mut wrong {
        page.state_id = [8; 32];
        page.digest = [9; 32];
    }
    let mut error = None;
    for page in wrong {
        if let Err(value) = f.store.mailbox().stage_sync_page(account, peer, &page) {
            error = Some(value);
        }
    }
    assert!(matches!(error, Some(MailboxError::InvalidInput(_))));
    assert!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
}

#[test]
fn stale_authority_cannot_install_or_consume_a_complete_transfer() {
    let f = Fixture::new();
    let account = f.local.account();
    let peer = f.sibling.device_id();
    let state = owner_publication_image(&f, 1, 1, 1);
    let pages = pages(&state);
    for page in &pages {
        f.store
            .mailbox()
            .stage_sync_page(account, peer, page)
            .unwrap();
    }
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, state, |_| Some(owner_service().public_key()))
        .unwrap();
    let stale = crate::PeerCommitAuthority::new(vec![]).unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .install_synced_control(prepared, &stale, peer, &pages[0]),
        Err(MailboxError::StateChanged)
    ));
    assert!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .stage_sync_page(account, peer, &pages[0])
            .unwrap()
            .is_some()
    );
}

#[test]
fn unsupported_state_is_retained_without_repeated_interpretation_at_this_level() {
    let f = Fixture::new();
    let state = owner_publication_image(&f, 1, 1, 1);
    let pages = pages(&state);
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    for page in &pages {
        f.store
            .mailbox()
            .stage_sync_page(account, peer, page)
            .unwrap();
    }
    f.store
        .mailbox()
        .retain_unsupported_sync(account, peer, pages[0].digest)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .stage_sync_page(account, peer, &pages[0])
            .unwrap()
            .is_none()
    );
    let read = f.store.database().begin_read().unwrap();
    let prefix = page_prefix(account, peer, pages[0].state_id);
    assert_eq!(
        read.open_table(schema::MAILBOX_SYNC)
            .unwrap()
            .range(prefix.as_slice()..)
            .unwrap()
            .map(|e| e.unwrap().0.value().to_vec())
            .take_while(|key| key.starts_with(&prefix))
            .count(),
        pages.len()
    );
    assert!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_earlier_reader_refuses_a_larger_staging_pool_without_subtracting_an_unscanned_row() {
    let f = Fixture::new();
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    let page = MailboxStatePage {
        state_id: [8; 32],
        publisher_revision: 1,
        index: 0,
        count: 2,
        total_bytes: 480000,
        digest: [9; 32],
        payload: BoundedBytes::new(vec![3; 240000]).unwrap(),
        ext: Default::default(),
    };
    assert!(
        f.store
            .mailbox()
            .stage_sync_page(account, peer, &page)
            .unwrap()
            .is_none()
    );
    let tx = crate::durable_write(&f.store.database()).unwrap();
    for index in 0..MAX_ROWS as u32 {
        let key = [b"future/".as_slice(), &index.to_be_bytes()].concat();
        tx.open_table(schema::MAILBOX_SYNC)
            .unwrap()
            .insert(key.as_slice(), b"".as_slice())
            .unwrap();
    }
    tx.commit().unwrap();
    assert!(matches!(
        f.store.mailbox().stage_sync_page(account, peer, &page),
        Err(MailboxError::Capacity(MailboxPool::Control))
    ));
    let read = f.store.database().begin_read().unwrap();
    let key = [
        page_prefix(account, peer, page.state_id).as_slice(),
        &page.index.to_be_bytes(),
    ]
    .concat();
    assert_eq!(
        read.open_table(schema::MAILBOX_SYNC)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        encode_canonical_body(&page).unwrap()
    );
}

#[test]
fn a_reframed_same_digest_reclaims_only_its_incomplete_old_layout() {
    let f = Fixture::new();
    let state = owner_publication_image(&f, 1, 1, 1);
    let mut old = pages(&state);
    let account = f.local.account();
    let peer = f.sibling.device_id();
    f.store
        .mailbox()
        .stage_sync_page(account, peer, &old[0])
        .unwrap();
    let mut next = old.remove(0);
    next.state_id = [99; 32];
    f.store
        .mailbox()
        .stage_sync_page(account, peer, &next)
        .unwrap();
    let read = f.store.database().begin_read().unwrap();
    let table = read.open_table(schema::MAILBOX_SYNC).unwrap();
    let previous = page_prefix(account, peer, next.digest);
    assert!(
        table
            .range(previous.as_slice()..)
            .unwrap()
            .next()
            .transpose()
            .unwrap()
            .is_none_or(|entry| !entry.0.value().starts_with(&previous))
    );
}

#[test]
fn staging_a_complete_transfer_reads_payloads_linearly_and_releases_its_quota() {
    let f = Fixture::new();
    let state = owner_publication_image(&f, 1, 1, 1);
    let expected = encode_canonical_body(&state).unwrap();
    let pages = pages_with_size(&state, 128);
    assert!(pages.len() > 8);
    let (account, peer) = (f.local.account(), f.sibling.device_id());
    let before = ASSEMBLED_BYTES.with(std::cell::Cell::get);
    let mut complete = None;
    for page in &pages {
        complete = f
            .store
            .mailbox()
            .stage_sync_page(account, peer, page)
            .unwrap()
            .or(complete);
    }
    assert_eq!(complete.unwrap(), expected);
    assert_eq!(
        ASSEMBLED_BYTES.with(std::cell::Cell::get) - before,
        expected.len()
    );
    let delta = f
        .store
        .governance()
        .prepare_full_closure(
            f.local.authority.operations(),
            f.local.authority.governance_heads(),
        )
        .unwrap();
    f.store.governance().apply_prepared(&delta).unwrap();
    let authority =
        crate::PeerCommitAuthority::new(f.local.authority.governance_heads().to_vec()).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, state, |_| Some(owner_service().public_key()))
        .unwrap();
    f.store
        .mailbox()
        .install_synced_control(prepared, &authority, peer, pages.last().unwrap())
        .unwrap();
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let key = [
        b"transfer-count/".as_slice(),
        account.as_bytes(),
        peer.as_bytes(),
        &pages[0].state_id,
    ]
    .concat();
    assert!(
        tx.open_table(schema::MAILBOX_SYNC)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .is_none()
    );
    let usage: hub_core::mailbox::storage_types::client_control::ClientControlUsage =
        decode_canonical_body(
            tx.open_table(schema::MAILBOX_SYNC)
                .unwrap()
                .get(b"usage".as_slice())
                .unwrap()
                .unwrap()
                .value(),
        )
        .unwrap();
    assert_eq!(usage.rows, 1);
}

mod retention;
