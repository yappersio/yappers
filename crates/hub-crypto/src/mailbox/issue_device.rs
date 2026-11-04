//! Typed certified-device issuance. No I/O. I04/I15: the device's ID,
//! generation and key must match the designated root-certified author.

use hub_core::{
    ids::AccountId,
    mailbox::{
        authority::OfflineAuthority,
        receipt::DeviceReceipt,
        request::{RequestPlain, TicketExchange},
        ticket::DeviceCertificate,
    },
};

use super::{MailboxSigningKey, PersistentDomain, verify_certificate, verify_contact_ticket};
use crate::{CryptoError, DeviceKeyBundle};

impl DeviceKeyBundle {
    /// Signs exact artifact evidence after matching its certificate, activation,
    /// pinned locator and artifact hash. Known revocation policy belongs to the caller.
    pub fn sign_mailbox_offline_authority(
        &self,
        account: AccountId,
        mut evidence: OfflineAuthority,
        artifact: &[u8],
    ) -> Result<OfflineAuthority, CryptoError> {
        crate::canonical::understood_body(&evidence)?;
        let certificate = evidence
            .certificate
            .decode()
            .map_err(crate::canonical::error)?;
        require_device(self, account, &certificate)?;
        if blake3::hash(artifact).as_bytes() != &evidence.artifact_hash {
            return Err(CryptoError::ArtifactHashMismatch);
        }
        let (seed, _) = self.secret_parts();
        evidence.signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::ArtifactAuthority,
            &[account.as_bytes()],
            &evidence.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        super::verify_offline_authority(
            account,
            self.device_id(),
            self.generation(),
            &evidence,
            artifact,
            |_, _| false,
        )?;
        Ok(evidence)
    }

    /// Signs a receipt only as its issuing recipient device. The account reducer
    /// supplies the recipient's root certificate and authorizes persisted states.
    pub fn sign_mailbox_device_receipt(
        &self,
        certificate: &DeviceCertificate,
        mut receipt: DeviceReceipt,
    ) -> Result<DeviceReceipt, CryptoError> {
        crate::canonical::understood_body(&receipt)?;
        require_device(self, receipt.recipient, certificate)?;
        if receipt.device != self.device_id() || receipt.device_generation != self.generation() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let (seed, _) = self.secret_parts();
        receipt.signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::DeviceReceipt,
            &[],
            &receipt.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(receipt)
    }

    /// Signs a request as its certified sender and checks its same-device reply
    /// ticket. Current membership, bootstrap freshness and expiry are caller policy.
    pub fn sign_mailbox_request(
        &self,
        mut request: RequestPlain,
    ) -> Result<RequestPlain, CryptoError> {
        crate::canonical::understood_body(&request)?;
        if request.ext.author_manifest_id.is_none() || request.sender == request.recipient {
            return Err(CryptoError::InvalidProtocolBody);
        }
        if let Some(card) = &request.ext.direct_card {
            let card = hub_core::codec::decode_canonical_body::<hub_core::hub_card::HubCard>(
                card.as_slice(),
            )
            .map_err(crate::canonical::error)?;
            crate::signing::verify_hub_card_signature(&card)?;
            if card.unsigned.account_id != request.sender
                || card.unsigned.signer_device_id != self.device_id()
                || card.unsigned.signer_device_generation != self.generation()
                || card.unsigned.signer_public_key != self.signing_key().public_key()
            {
                return Err(CryptoError::SigningIdentityMismatch);
            }
        } else {
            let certificate = request
                .mailbox()
                .map_err(crate::canonical::error)?
                .certificate
                .decode()
                .map_err(crate::canonical::error)?;
            require_device(self, request.sender, &certificate)?;
            let verified = verify_certificate(request.sender, &certificate)?;
            let ticket = request
                .mailbox()
                .map_err(crate::canonical::error)?
                .reply_ticket
                .decode()
                .map_err(crate::canonical::error)?;
            verify_contact_ticket(&verified, request.recipient, &ticket)?;
        }
        let (seed, _) = self.secret_parts();
        request.signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::Request,
            &[request.sender.as_bytes()],
            &request.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(request)
    }

    /// Signs a ticket exchange with its certified issuing device and validates
    /// the enclosed ticket for its exact recipient. Current membership is external.
    pub fn sign_mailbox_ticket_exchange(
        &self,
        mut exchange: TicketExchange,
    ) -> Result<TicketExchange, CryptoError> {
        crate::canonical::understood_body(&exchange)?;
        let certificate = exchange
            .certificate
            .decode()
            .map_err(crate::canonical::error)?;
        require_device(self, exchange.sender, &certificate)?;
        let verified = verify_certificate(exchange.sender, &certificate)?;
        let ticket = exchange.ticket.decode().map_err(crate::canonical::error)?;
        verify_contact_ticket(&verified, exchange.recipient, &ticket)?;
        let (seed, _) = self.secret_parts();
        exchange.signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::TicketExchange,
            &[exchange.sender.as_bytes(), exchange.recipient.as_bytes()],
            &exchange.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(exchange)
    }
}

pub(super) fn require_device(
    device: &DeviceKeyBundle,
    account: AccountId,
    certificate: &DeviceCertificate,
) -> Result<(), CryptoError> {
    verify_certificate(account, certificate)?;
    if certificate.device_id != device.device_id()
        || certificate.device_generation != device.generation()
        || certificate.signing_key != device.signing_key().public_key().into_bytes()
        || certificate.encryption_key != device.encryption_key().public_key().into_bytes()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(())
}
