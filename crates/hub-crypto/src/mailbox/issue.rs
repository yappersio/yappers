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
