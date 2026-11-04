use super::*;

fn decide(f: &Fixture, version: u64, enabled: bool) -> Result<StoreCommit<PushWakeReply>> {
    f.store.push_set(
        f.clock,
        &f.actors[0],
        &f.context(0, 190),
        &PushSet {
            decision_version: version,
            registration: enabled.then(|| registration(7)),
            ext: Default::default(),
        },
    )
}
fn row(f: &Fixture) -> SlotRecord {
    f.store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[0]),
            )?
            .unwrap())
        })
        .unwrap()
}
#[test]
fn both_push_preferences_reject_reordered_decisions_and_retain_disable_after_restart() {
    let f = Fixture::new(1);
    decide(&f, 1, true).unwrap().into_outcome();
    decide(&f, 2, false).unwrap().into_outcome();
    let f = f.reopen();
    assert_eq!(row(&f).push_decision_version, 2);
    assert!(row(&f).push_registration.is_none());
    assert!(matches!(decide(&f, 1, true), Err(StoreError::Stale)));
    decide(&f, 3, true).unwrap().into_outcome();
    assert!(matches!(decide(&f, 2, false), Err(StoreError::Stale)));
    // A duplicate version, even with different sealing bytes or preference,
    // cannot overwrite the previously committed decision.
    decide(&f, 3, false).unwrap().into_outcome();
    assert!(row(&f).push_registration.is_some());
    decide(&f, 4, false).unwrap().into_outcome();
    let f = f.reopen();
    assert!(matches!(decide(&f, 3, true), Err(StoreError::Stale)));
    assert_eq!(row(&f).push_decision_version, 4);
    assert!(row(&f).push_registration.is_none());
}
