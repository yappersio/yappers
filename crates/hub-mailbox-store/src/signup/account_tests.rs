//! Private allocation ownership never changes a friend's grant-based delivery path.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::test_support::Fixture;
use hub_crypto::{RootSigningKey, mailbox::MailboxRootSecrets};

fn root(seed: u8) -> RootSigningKey {
    struct Entropy(u8);
    impl hub_crypto::EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> std::result::Result<(), hub_crypto::EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }
    hub_crypto::AccountMnemonic::generate(&mut Entropy(seed))
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
}

fn signup(f: &Fixture, account: Option<&RootSigningKey>, seed: u8) -> Describe {
    let keys = MailboxRootSecrets::derive(&[seed; 64], f.store.config().store_id).unwrap();
    let mut body = SignupRequest {
        allocation: keys.allocation(),
        recovery_key: keys.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: keys.recovery_encryption().public_key().into_bytes(),
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    if let Some(account) = account {
        account
            .bind_mailbox_signup(f.store.config().store_id, f.service.public_key(), &mut body)
            .unwrap();
    }
    let ctx = f.context(0, 20);
    keys.recovery_signing()
        .sign_signup_describe(
            Describe {
                signup: Some(CanonicalBytes::from_value(&body).unwrap()),
                ext: Default::default(),
            },
            &ctx.exporter,
            &ctx.request_id,
        )
        .unwrap()
}

#[test]
fn private_signup_refuses_unlisted_missing_forged_and_second_allocation() {
    let owner = root(91);
    let stranger = root(92);
    let f = Fixture::private(1, &owner);
    for request in [
        signup(&f, None, 3),
        signup(&f, Some(&stranger), 3),
        signup(&f, Some(&owner), 3),
    ] {
        let error = f
            .store
            .signup(
                &f.context(0, 20),
                &request,
                &f.service,
                SignupOptions {
                    certificate_id: [21; 16],
                    require_work: false,
                },
                f.clock,
            )
            .err()
            .unwrap();
        assert_eq!(error.code(), hub_core::mailbox::error::ACCOUNT_NOT_ALLOWED);
    }
    let forged = signup(&f, Some(&stranger), 3);
    let mut body = forged.signup.as_ref().unwrap().decode().unwrap();
    body.ext.account = Some(owner.account_id());
    assert!(
        hub_crypto::mailbox::verify_signup_account(
            f.store.config().store_id,
            f.service.public_key(),
            &body
        )
        .is_err()
    );
}

#[test]
fn private_owner_accepts_friend_grant_writes_after_restart_and_removal_refuses_them() {
    let owner = root(91);
    let f = Fixture::private(1, &owner).reopen();
    let mut request = crate::put::tests::copy_request(&f, 74, hub_core::mailbox::copy::Wake::NONE);
    let mut friend = f.context(0, 50);
    friend.remote_endpoint = [230; 32];
    friend.exporter = [231; 32];
    request.signature = f
        .writer
        .sign_command(
            &friend.exporter,
            &friend.request_id,
            hub_core::mailbox::ops::FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _ = f.store.put(f.clock, None, &friend, &request).unwrap();
    let mut f = f;
    f.store.config.allowed_accounts.clear();
    f.store
        .config
        .allowed_accounts
        .insert(root(92).account_id());
    let request = crate::put::tests::copy_request(&f, 75, hub_core::mailbox::copy::Wake::NONE);
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &request),
        Err(StoreError::AccountNotAllowed)
    ));
}

#[test]
fn empty_allowlist_keeps_unbound_signup_open() {
    let f = Fixture::new(1);
    let _ = f
        .store
        .signup(
            &f.context(0, 20),
            &signup(&f, None, 3),
            &f.service,
            SignupOptions {
                certificate_id: [21; 16],
                require_work: false,
            },
            f.clock,
        )
        .unwrap();
}
