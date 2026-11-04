//! Typed mailbox issuance with existing root and device key ownership. No I/O.
//! I04/I15: public signing surfaces select fixed domains and enforce issuer identity.

use hub_core::{
    ids::AccountId,
    mailbox::{
        request::RequestBootstrap,
        ticket::{ContactTicket, DeviceCertificate},
    },
    wire::X25519PublicKey,
};

use super::{MailboxSigningKey, PersistentDomain, signatures::persistent_transcript};
use crate::{CryptoError, DeviceKeyBundle, RootSigningKey, provider};

impl RootSigningKey {
    /// Carries the root's service/recovery binding to paired devices before they propose slots.
    pub fn bind_mailbox_roster(
        &self,
        service: hub_core::wire::Ed25519PublicKey,
        roster: &mut hub_core::mailbox::provisioning::RootSlotRoster,
    ) -> Result<(), CryptoError> {
        let mut signup = roster_signup(self.account_id(), roster);
        self.bind_mailbox_signup(roster.store_id, service, &mut signup)?;
        roster.ext.service_key = Some(service.into_bytes());
        roster.ext.account_signature = signup.ext.account_signature;
        Ok(())
    }
    /// Proves this account owns the exact recovery keys at the independently pinned service.
    pub fn bind_mailbox_signup(
        &self,
        store: hub_core::mailbox::ids::StoreId,
        service: hub_core::wire::Ed25519PublicKey,
        signup: &mut hub_core::mailbox::provisioning::SignupRequest,
    ) -> Result<(), CryptoError> {
        signup.ext.account = Some(self.account_id());
        signup.ext.account_signature =
            Some(self.sign_mailbox_bytes(&signup_account_transcript(store, service, signup)?));
        Ok(())
    }
    /// Issues a device certificate with this account root, retaining its exact extensions.
    /// The account reducer must have accepted the corresponding authorization first.
    pub fn sign_mailbox_device_certificate(
        &self,
        mut certificate: DeviceCertificate,
    ) -> Result<DeviceCertificate, CryptoError> {
        crate::canonical::understood_body(&certificate)?;
        if certificate.device_generation == 0 || certificate.authorization_id == [0; 32] {
            return Err(CryptoError::InvalidProtocolBody);
        }
        provider::validate_hpke_public_key(X25519PublicKey::from_bytes(
            certificate.encryption_key,
        ))?;
        let unsigned = certificate
            .unsigned_bytes()
            .map_err(crate::canonical::error)?;
        certificate.root_signature = self.sign_mailbox_bytes(&persistent_transcript(
            PersistentDomain::DeviceCertificate,
            &[self.account_id().as_bytes()],
            &unsigned,
        )?);
        Ok(certificate)
    }

    /// Signs root-pinned first-contact keys and the authority-access commitment.
    pub fn sign_mailbox_request_bootstrap(
        &self,
        mut bootstrap: RequestBootstrap,
    ) -> Result<RequestBootstrap, CryptoError> {
        crate::canonical::understood_body(&bootstrap)?;
        provider::validate_hpke_public_key(X25519PublicKey::from_bytes(bootstrap.request_key))?;
        let unsigned = bootstrap
            .unsigned_bytes()
            .map_err(crate::canonical::error)?;
        bootstrap.root_signature = self.sign_mailbox_bytes(&persistent_transcript(
            PersistentDomain::RequestBootstrap,
            &[self.account_id().as_bytes()],
            &unsigned,
        )?);
        Ok(bootstrap)
    }
}

fn roster_signup(
    account: AccountId,
    roster: &hub_core::mailbox::provisioning::RootSlotRoster,
) -> hub_core::mailbox::provisioning::SignupRequest {
    hub_core::mailbox::provisioning::SignupRequest {
        allocation: roster.allocation,
        recovery_key: roster.recovery_key,
        recovery_encryption_key: roster.recovery_encryption_key,
        requested_plan: None,
        work: None,
        signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::provisioning::SignupAccountExtensions {
            account: Some(account),
            account_signature: roster.ext.account_signature,
            unknown: Default::default(),
        },
    }
}

/// Verifies an own-account roster's root-bound service pin and complete recovery signature.
pub fn verify_roster_account_binding(
    account: AccountId,
    roster: &hub_core::mailbox::provisioning::RootSlotRoster,
) -> Result<hub_core::wire::Ed25519PublicKey, CryptoError> {
    let service = hub_core::wire::Ed25519PublicKey::from_bytes(
        roster
            .ext
            .service_key
            .ok_or(CryptoError::InvalidProtocolBody)?,
    );
    verify_signup_account(roster.store_id, service, &roster_signup(account, roster))?;
    super::verify_roster(roster, service, roster.store_id, roster.allocation)?;
    Ok(service)
}

fn signup_account_transcript(
    store: hub_core::mailbox::ids::StoreId,
    service: hub_core::wire::Ed25519PublicKey,
    signup: &hub_core::mailbox::provisioning::SignupRequest,
) -> Result<Vec<u8>, CryptoError> {
    hub_core::mailbox::transcript::transcript(
        "hub.mailbox.signup-account.v1",
        &[
            store.as_bytes(),
            service.as_bytes(),
            signup
                .ext
                .account
                .ok_or(CryptoError::InvalidProtocolBody)?
                .as_bytes(),
            signup.allocation.as_bytes(),
            &signup.recovery_key,
            &signup.recovery_encryption_key,
        ],
    )
    .map_err(|_| CryptoError::InvalidProtocolBody)
}

/// Authenticates the account root's allocation binding; a supplied account ID alone grants nothing.
pub fn verify_signup_account(
    store: hub_core::mailbox::ids::StoreId,
    service: hub_core::wire::Ed25519PublicKey,
    signup: &hub_core::mailbox::provisioning::SignupRequest,
) -> Result<AccountId, CryptoError> {
    let account = signup.ext.account.ok_or(CryptoError::InvalidProtocolBody)?;
    provider::verify_strict(
        hub_core::wire::Ed25519PublicKey::from_bytes(account.into_bytes()),
        &signup_account_transcript(store, service, signup)?,
        signup
            .ext
            .account_signature
            .ok_or(CryptoError::InvalidProtocolBody)?,
    )?;
    Ok(account)
}

impl DeviceKeyBundle {
    /// Signs a contact ticket only when its issuer matches this device and generation.
    /// Account membership and intended-contact policy are selected by the account reducer.
    pub fn sign_mailbox_ticket(
        &self,
        issuer: AccountId,
        contact: AccountId,
        mut ticket: ContactTicket,
    ) -> Result<ContactTicket, CryptoError> {
        crate::canonical::understood_body(&ticket)?;
        if ticket.issuer_device != self.device_id() || ticket.issuer_generation != self.generation()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let (seed, _encryption) = self.secret_parts();
        let key = MailboxSigningKey::from_seed(seed);
        ticket.signature = key.sign_persistent(
            PersistentDomain::Ticket,
            &[issuer.as_bytes(), contact.as_bytes()],
            &ticket.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(ticket)
    }
}

#[cfg(test)]
mod signup_account_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hub_core::mailbox::{ids::StoreId, provisioning::SignupRequest};
    #[test]
    fn account_proof_binds_service_store_allocation_and_both_recovery_keys() {
        let root = RootSigningKey::from_seed([91; 32].into());
        let store = StoreId::from_bytes([1; 16]);
        let service = MailboxSigningKey::from_seed([92; 32].into()).public_key();
        let keys = super::super::MailboxRootSecrets::derive(&[93; 64], store).unwrap();
        let mut signup = SignupRequest {
            allocation: keys.allocation(),
            recovery_key: keys.recovery_signing().public_key().into_bytes(),
            recovery_encryption_key: keys.recovery_encryption().public_key().into_bytes(),
            requested_plan: None,
            work: None,
            signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        root.bind_mailbox_signup(store, service, &mut signup)
            .unwrap();
        assert_eq!(
            verify_signup_account(store, service, &signup).unwrap(),
            root.account_id()
        );
        assert!(verify_signup_account(StoreId::from_bytes([2; 16]), service, &signup).is_err());
        assert!(
            verify_signup_account(
                store,
                MailboxSigningKey::from_seed([94; 32].into()).public_key(),
                &signup
            )
            .is_err()
        );
        let mut changed = signup.clone();
        changed.recovery_key = [95; 32];
        assert!(verify_signup_account(store, service, &changed).is_err());
        let mut changed = signup.clone();
        changed.recovery_encryption_key = [96; 32];
        assert!(verify_signup_account(store, service, &changed).is_err());
        let mut changed = signup.clone();
        changed.allocation = hub_core::mailbox::ids::AllocationId::from_bytes([97; 32]);
        assert!(verify_signup_account(store, service, &changed).is_err());
        signup.ext.account = Some(RootSigningKey::from_seed([98; 32].into()).account_id());
        assert!(verify_signup_account(store, service, &signup).is_err());
    }
}
