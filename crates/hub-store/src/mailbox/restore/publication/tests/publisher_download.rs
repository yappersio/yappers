//! Digest failures and changing parked records keep only one indexed owner download.
use super::*;
#[test]
fn digest_failed_owner_download_can_restage_the_same_record_with_good_pages() {
    let (f, owner) = setup();
    let account = f.local.account();
    let job = [117; 16];
    let pages = vec![vec![7; 100]];
    let head = head(&pages);
    assert!(
        f.store
            .mailbox()
            .prepare_publisher_download(account, owner.store(), job)
            .unwrap()
    );
    f.store
        .mailbox()
        .begin_record_download(account, account, owner.store(), job, head.clone(), true, 1)
        .unwrap();
    f.store
        .mailbox()
        .stage_record_page(account, job, 0, &[8; 100], 1)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .complete_record_download(account, job)
            .is_err()
    );
    f.store.mailbox().discard_record_turn(account, job).unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_publisher_download(account, owner.store(), job)
            .unwrap()
    );
    f.store
        .mailbox()
        .begin_record_download(account, account, owner.store(), job, head, true, 2)
        .unwrap();
    f.store
        .mailbox()
        .stage_record_page(account, job, 0, &pages[0], 2)
        .unwrap();
    f.store
        .mailbox()
        .complete_record_download(account, job)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .release_publisher_download(account, owner.store())
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .record_progress(account, job)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_replaced_parked_job_remains_indexed_until_bounded_cleanup_finishes() {
    let (f, owner) = setup();
    let account = f.local.account();
    let pages = vec![vec![7; 100]; 65];
    let first = [118; 16];
    let second = [119; 16];
    assert!(
        f.store
            .mailbox()
            .prepare_publisher_download(account, owner.store(), first)
            .unwrap()
    );
    f.store
        .mailbox()
        .begin_record_download(
            account,
            account,
            owner.store(),
            first,
            head(&pages),
            true,
            1,
        )
        .unwrap();
    for (index, page) in pages.iter().enumerate() {
        f.store
            .mailbox()
            .stage_record_page(account, first, index as u32, page, 1)
            .unwrap();
    }
    f.store
        .mailbox()
        .complete_record_download(account, first)
        .unwrap();
    f.store
        .mailbox()
        .retain_record_unknown(account, first)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_publisher_download(account, owner.store(), first)
            .unwrap()
    );
    assert!(
        !f.store
            .mailbox()
            .prepare_publisher_download(account, owner.store(), second)
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .record_progress(account, second)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .prepare_publisher_download(account, owner.store(), second)
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .record_progress(account, first)
            .unwrap()
            .is_none()
    );
    let pages = vec![vec![8; 100]];
    f.store
        .mailbox()
        .begin_record_download(
            account,
            account,
            owner.store(),
            second,
            head(&pages),
            true,
            2,
        )
        .unwrap();
    f.store
        .mailbox()
        .stage_record_page(account, second, 0, &pages[0], 2)
        .unwrap();
    f.store
        .mailbox()
        .complete_record_download(account, second)
        .unwrap();
    f.store
        .mailbox()
        .retain_record_unknown(account, second)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .retire_publisher_download(account, owner.store(), None)
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .record_progress(account, second)
            .unwrap()
            .is_none()
    );
}
