//! Failed interpretation never consumes the same-format retry opportunity.

use super::*;

#[test]
fn selecting_or_deferring_for_the_wrong_local_device_does_not_mark_interpretation() {
    let f = Fixture::new();
    let case = accepted(&f, false);
    retain_old(&f, &case);
    let first = claim(&f);
    assert_eq!(first.row().format_level, 0);
    assert!(matches!(
        f.store
            .mailbox()
            .prepare_receipt_replay(first, &f.peer.device),
        Err(MailboxError::StateChanged)
    ));
    let retry = claim(&f);
    assert_eq!(retry.row().format_level, 0);
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_replay(retry, &f.local.device)
        .unwrap();
    assert!(
        !f.store
            .mailbox()
            .commit_receipt_replay(prepared)
            .unwrap()
            .retained_unknown
    );
    assert!(evidence_bytes(&f, &case).is_none());
    no_feedback(&f);
}

#[test]
fn a_real_disk_full_commit_failure_keeps_evidence_retryable_at_the_same_format() {
    let f = Fixture::new();
    let case = accepted(&f, false);
    retain_old(&f, &case);
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_replay(claim(&f), &f.local.device)
        .unwrap();
    f.store.set_disk_full_for_test(true);
    let result = f.store.mailbox().commit_receipt_replay(prepared);
    f.store.set_disk_full_for_test(false);
    assert!(
        matches!(result, Err(MailboxError::Store(_))),
        "unexpected disk-full result: {result:?}"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let result = (|| {
            let mut page = f
                .store
                .mailbox()
                .claim_receipt_evidence(f.local.account(), None)?;
            let claim = page
                .entries
                .pop()
                .ok_or(MailboxError::Integrity("failed replay lost its evidence"))?;
            if claim.row().format_level >= hub_core::FORMAT_LEVEL {
                return Err(MailboxError::Integrity("failed replay advanced its format"));
            }
            let prepared = f
                .store
                .mailbox()
                .prepare_receipt_replay(claim, &f.local.device)?;
            f.store.mailbox().commit_receipt_replay(prepared)
        })();
        match result {
            Ok(outcome) => {
                assert!(!outcome.retained_unknown);
                break;
            }
            Err(MailboxError::Store(_) | MailboxError::StateChanged)
                if std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            error => {
                assert!(
                    error.is_ok(),
                    "same-format replay did not recover: {error:?}"
                );
                break;
            }
        }
    }
    assert!(evidence_bytes(&f, &case).is_none());
    no_feedback(&f);
}
