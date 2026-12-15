//! C4b: a mailbox that serves an older recovery record than the one the account's sibling
//! locator names is refused; the named record and anything newer stand.
use super::*;

#[test]
fn an_old_recovery_record_a_mailbox_serves_is_refused() {
    let f = Fixture::new();
    stage(&f, [214; 16], false, false);
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [214; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let binding = f
        .store
        .account_backup_adoptions()
        .restore_identity(f.local.account())
        .unwrap();
    let head = candidate.recovery_head();
    assert!(
        !f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    assert!(
        f.store
            .observe_verified_recovery_head(binding, head)
            .unwrap()
    );
    assert!(
        !f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    let fork = SiblingLocatorRecoveryHead {
        record_id: [0xee; 32],
        ..head
    };
    assert!(
        f.store
            .verified_recovery_head_refuses(binding, fork)
            .unwrap()
    );
    assert!(
        !f.store
            .observe_verified_recovery_head(binding, fork)
            .unwrap()
    );
    assert!(
        f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    let newer = SiblingLocatorRecoveryHead {
        revision: head.revision + 1,
        ..fork
    };
    assert!(
        f.store
            .observe_verified_recovery_head(binding, newer)
            .unwrap()
    );
    assert!(
        f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    assert!(
        !f.store
            .verified_recovery_head_refuses(binding, newer)
            .unwrap()
    );
}
