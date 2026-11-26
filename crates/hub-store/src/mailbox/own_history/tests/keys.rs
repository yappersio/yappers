//! An absent target differs from a present target whose retained decryption key is missing.
use super::*;
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

struct KeyEntropy {
    step: u8,
    id: [u8; 32],
    signing: zeroize::Zeroizing<[u8; 32]>,
}
impl EntropySource for KeyEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        match self.step {
            0 => bytes.copy_from_slice(&self.id),
            1 => bytes.copy_from_slice(self.signing.as_slice()),
            _ => bytes.fill(201),
        };
        self.step += 1;
        Ok(())
    }
}
#[test]
fn absent_snapshot_target_acks_not_addressed_without_holder_evidence() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    let body = OwnBody::new(&fixture, message(&fixture), Targets::Author);
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history(
            body.input(account),
            &fixture.local.device,
            &[],
            &mut Entropy(155),
        )
        .unwrap();
    let result = fixture
        .store
        .mailbox()
        .commit_own_history(prepared)
        .unwrap();
    assert!(result.catchup_pending);
    assert!(!result.changed);
    assert_eq!(
        fixture
            .store
            .mailbox()
            .held_disposition(account, Fixture::stores()[0], body.header.copy_id)
            .unwrap(),
        Some(AckDisposition::NOT_ADDRESSED)
    );
    assert!(
        fixture
            .store
            .message_archive()
            .message(account, crate::dm_id_fixtures::bound_id(account, 61))
            .unwrap()
            .is_none()
    );
}
#[test]
fn missing_retained_key_never_acks_and_supplied_exact_key_recovers_offline() {
    let fixture = Fixture::new();
    let account = fixture.local.account();
    // Fixture local entropy starts at31: ID31, signing seed32, encryption IKM33.
    let signing = zeroize::Zeroizing::new([32; 32]);
    let retained = DeviceKeyBundle::generate(
        1,
        &mut KeyEntropy {
            step: 0,
            id: fixture.local.device.device_id().into_bytes(),
            signing,
        },
    )
    .unwrap();
    let body = OwnBody::new(&fixture, message(&fixture), Targets::Retained(&retained));
    assert!(matches!(
        fixture.store.mailbox().prepare_own_history(
            body.input(account),
            &fixture.local.device,
            &[],
            &mut Entropy(156)
        ),
        Err(super::super::super::MailboxError::Crypto(
            hub_crypto::CryptoError::RecipientSlotNotFound
        ))
    ));
    assert!(
        fixture
            .store
            .mailbox()
            .pending_acks(account, Fixture::stores()[0], 64)
            .unwrap()
            .is_empty()
    );
    let prepared = fixture
        .store
        .mailbox()
        .prepare_own_history(
            body.input(account),
            &fixture.local.device,
            &[&retained],
            &mut Entropy(157),
        )
        .unwrap();
    assert!(
        fixture
            .store
            .mailbox()
            .commit_own_history(prepared)
            .unwrap()
            .changed
    );
}
