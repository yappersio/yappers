//! Unsupported queue evidence cannot starve later indexed releases.
use super::resolution::candidate;
use super::*;

#[test]
fn undecodable_release_rows_are_retained_without_starving_the_next_valid_release() {
    let (f, owner) = setup();
    let account = f.local.account();
    let pages = vec![vec![7; 100]];
    let revision = u64::from(f.local.manifest().id_body.generation);
    let first = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 140),
            &f.local.authority,
            revision,
            true,
            None,
            [77; 32],
        )
        .unwrap();
    let latest = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 141),
            &f.local.authority,
            revision,
            true,
            Some(&first),
            [77; 32],
        )
        .unwrap();
    let anchor = publication_job(
        account,
        f.local.device.device_id(),
        1,
        owner.store(),
        RecordKind::ACCOUNT_AUTHORITY,
    );
    let prefix = [
        b"publication-release/".as_slice(),
        account.as_bytes(),
        &anchor,
    ]
    .concat();
    let tx = crate::durable_write(&f.store.database()).unwrap();
    for marker in 0..16 {
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &[prefix.clone(), vec![marker; 16]].concat(),
            &[255],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    for _ in 0..2 {
        f.store
            .mailbox()
            .release_publications(
                account,
                f.local.device.device_id(),
                1,
                owner.store(),
                RecordKind::ACCOUNT_AUTHORITY,
            )
            .unwrap();
    }
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, first.job())
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, latest.job())
            .unwrap()
            .is_some()
    );
    let db = f.store.database();
    let read = db.begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MAILBOX_RESTORE_JOBS)
            .unwrap()
            .get([prefix, vec![0; 16]].concat().as_slice())
            .unwrap()
            .unwrap()
            .value(),
        &[255]
    );
}
