//! C4b: a mailbox that serves an older recovery record than the one the account's sibling
//! locator names is refused; the named record and anything newer stand.
use super::*;
use hub_core::sibling_locator::{SiblingLocator, SiblingLocatorRecoveryHead};

fn locator(heads: Vec<SiblingLocatorRecoveryHead>) -> SiblingLocator {
    SiblingLocator {
        version: hub_core::wire::WireVersion::new(),
        issued_at_ms: 1,
        device_id: hub_core::ids::DeviceId::from_bytes([1; 32]),
        device_generation: 1,
        endpoint_id: hub_core::ids::IrohEndpointId::from_bytes([2; 32]),
        relay_url: None,
        recovery: hub_core::bounded::BoundedVec::new(heads).unwrap(),
        ext: Default::default(),
    }
}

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
    let (store, record_id, revision) = (candidate.source, candidate.record_id, candidate.revision);
    let head = |record_id, revision| SiblingLocatorRecoveryHead {
        store,
        record_id,
        revision,
    };
    // The account's devices already published a later record: this one is a replay.
    assert!(candidate.older_than(&locator(vec![head([0xee; 32], revision + 1)])));
    // Another record at the same revision is no current one either.
    assert!(candidate.older_than(&locator(vec![head([0xee; 32], revision)])));
    // The very record the locator names, or an older floor, stands.
    assert!(!candidate.older_than(&locator(vec![head(record_id, revision)])));
    assert!(!candidate.older_than(&locator(vec![head([0xee; 32], revision - 1)])));
    // A locator naming no head of this store judges nothing.
    assert!(!candidate.older_than(&locator(Vec::new())));
}
