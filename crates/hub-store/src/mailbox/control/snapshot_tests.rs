//! Current own-target rechecks point-read trusted state under the same committing writer.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::{Fixture, authorize};
#[test]
fn cached_target_manifest_change_refuses_the_old_frozen_snapshot() {
    let f = Fixture::new();
    let account = f.local.account();
    let before = f.local.manifest().manifest_id.into_bytes();
    let cached = f
        .store
        .mailbox()
        .control_authority_snapshot(
            account,
            account,
            f.local.device.device_id(),
            f.local.device.generation(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(cached.manifest_id().map(|id| id.into_bytes()), Some(before));
    {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        check_current_manifest_in_write(&tx, account, account, before).unwrap();
        assert!(matches!(
            check_current_manifest_in_write(&tx, account, AccountId::from_bytes([99; 32]), before),
            Err(MailboxError::StateChanged)
        ));
    }
    let device =
        hub_crypto::DeviceKeyBundle::generate(1, &mut crate::mailbox::test_support::Entropy(121))
            .unwrap();
    let op = authorize(
        &f.local.root,
        &device,
        hub_crypto::IrohEndpointSecret::from_bytes([122; 32]).endpoint_id(),
        f.local.authority.governance_heads().to_vec(),
        2,
    );
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(op);
    let next = ValidatedMailboxAuthority::validate(account, operations).unwrap();
    let after = next.manifest().unwrap().manifest_id.into_bytes();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(account, next)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let cached = f
        .store
        .mailbox()
        .control_authority_snapshot(
            account,
            account,
            f.local.device.device_id(),
            f.local.device.generation(),
        )
        .unwrap()
        .unwrap();
    assert!(cached.active());
    assert_eq!(cached.manifest_id().map(|id| id.into_bytes()), Some(after));
    let tx = crate::durable_write(&f.store.database()).unwrap();
    assert!(matches!(
        check_current_manifest_in_write(&tx, account, account, before),
        Err(MailboxError::StateChanged)
    ));
    check_current_manifest_in_write(&tx, account, account, after).unwrap();
}
