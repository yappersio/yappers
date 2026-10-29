//! Setup permission shares the image transaction, preserves future data and cannot reopen on journal replay.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};

#[test]
fn image_commit_consumes_setup_atomically_without_dropping_extensions_or_reopening_on_replay() {
    let f = Fixture::new();
    let account = f.local.account();
    let mut intent = f.store.mailbox().initial_setup(account).unwrap().unwrap();
    assert!(!intent.completed);
    intent.ext = postcard::from_bytes(&[3, 2, 1, 7]).unwrap();
    {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        super::super::control::persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &key(account),
            &encode_canonical_body(&intent).unwrap(),
        )
        .unwrap();
        tx.commit().unwrap();
    }
    {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        complete(&tx, account).unwrap();
    }
    assert!(
        !f.store
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .unwrap()
            .completed
    );
    let image = f
        .store
        .mailbox()
        .prepare_control_image(account, owner_image(&f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let completed = f.store.mailbox().initial_setup(account).unwrap().unwrap();
    assert!(completed.completed);
    assert_eq!(completed.ext, intent.ext);
    let identity = f.store.local_identity().unwrap().unwrap();
    record(
        &f.store,
        &identity,
        GovernanceOpId::from_bytes(intent.authorization),
    )
    .unwrap();
    assert!(
        f.store
            .mailbox()
            .initial_setup(account)
            .unwrap()
            .unwrap()
            .completed
    );
}
