//! Fixed mailbox signature domains and session binding. No I/O. MB-AUTH:
//! verification keys come from a validated root, roster, grant or service pin;
//! cryptographic validity alone never grants an actor a role.

use hub_core::{
    ids::AccountId,
    wire::{Ed25519PublicKey, Ed25519Signature},
};

use super::{MailboxSigningKey, scalar, tx};
use crate::{CryptoError, provider};

/// The signed signup Describe's transcript domain.
pub(crate) const SIGNUP_DOMAIN: &str = "hub.mailbox.signup.v1";

/// Closed signature-domain registry; each variant fixes its extra context count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistentDomain {
    /// Pinned service signs its complete Descriptor.
    Descriptor,
    /// Pinned service signs a bundled catalog entry.
    Catalog,
    /// Issuer device signs ticket with issuer and contact AccountIds.
    Ticket,
    /// Account root signs a device certificate with AccountId context.
    DeviceCertificate,
    /// Pinned service signs a compact store introduction.
    StoreIntroduction,
    /// Account root signs request bootstrap with AccountId context.
    RequestBootstrap,
    /// Certified sender signs RequestPlain with sender AccountId context.
    Request,
    /// Certified sender signs exchange with sender and recipient AccountIds.
    TicketExchange,
    /// Certified artifact author signs offline authority with AccountId context.
    ArtifactAuthority,
    /// Service signs the allocation's admission certificate.
    Allocation,
    /// Seed-derived per-store recovery key signs the root slot roster.
    SlotRoster,
    /// Slot key signs proposal with account, device, generation, purpose, context.
    SlotProposal,
    /// Device signs a complete batch of possession-signed slot proposals.
    SlotProposals,
    /// Slot key signs RecordHead with StoreId and AllocationId context.
    Record,
    /// Device signs RecoveryStart with the eight explicit recovery context fields.
    RecoveryRecord,
    /// Device signs the complete AccountAuthorityStart.
    AccountAuthority,
    /// Recipient device signs a coalesced DeviceReceipt.
    DeviceReceipt,
    /// Store endpoint signs a bounded work offer with StoreId context.
    RequestWork,
}

impl PersistentDomain {
    fn descriptor(self) -> (&'static str, usize) {
        match self {
            Self::Descriptor => ("hub.mailbox.descriptor.v1", 0),
            Self::Catalog => ("hub.mailbox.catalog.v1", 0),
            Self::Ticket => ("hub.mailbox.ticket.v1", 2),
            Self::DeviceCertificate => ("hub.mailbox.device-certificate.v1", 1),
            Self::StoreIntroduction => ("hub.mailbox.store-introduction.v1", 0),
            Self::RequestBootstrap => ("hub.mailbox.request-bootstrap.v1", 1),
            Self::Request => ("hub.mailbox.request.v1", 1),
            Self::TicketExchange => ("hub.mailbox.ticket-exchange.v1", 2),
            Self::ArtifactAuthority => ("hub.mailbox.artifact-authority.v1", 1),
            Self::Allocation => ("hub.mailbox.allocation.v1", 0),
            Self::SlotRoster => ("hub.mailbox.slot-roster.v1", 0),
            Self::SlotProposal => ("hub.mailbox.slot-proposal.v1", 5),
            Self::SlotProposals => ("hub.mailbox.slot-proposals.v1", 0),
            Self::Record => ("hub.mailbox.record.v1", 2),
            Self::RecoveryRecord => ("hub.mailbox.recovery-record.v1", 8),
            Self::AccountAuthority => ("hub.mailbox.account-authority.v1", 0),
            Self::DeviceReceipt => ("hub.mailbox.device-receipt.v1", 0),
            Self::RequestWork => ("hub.mailbox.request-work.v1", 1),
        }
    }
}

impl MailboxSigningKey {
    /// Low-level signing of exact bytes under a registered domain and explicit context.
    /// This does not interpret critical fields; typed issuance must validate the body
    /// and check that this key is its designated actor before calling this primitive.
    pub fn sign_persistent(
        &self,
        domain: PersistentDomain,
        context: &[&[u8]],
        unsigned: &[u8],
    ) -> Result<Ed25519Signature, CryptoError> {
        Ok(self
            .0
            .sign(&persistent_transcript(domain, context, unsigned)?))
    }

    /// Signs possession-bound signup Describe, including work and both ext regions.
    pub fn sign_signup(
        &self,
        exporter: &[u8; 32],
        request_id: &[u8; 16],
        unsigned_describe: &[u8],
    ) -> Result<Ed25519Signature, CryptoError> {
        validate_command(request_id, unsigned_describe)?;
        Ok(self.0.sign(&tx(
            SIGNUP_DOMAIN,
            &[
                exporter,
                request_id,
                &scalar(hub_core::mailbox::ops::FrameKind::DESCRIBE.code())?,
                unsigned_describe,
            ],
        )?))
    }
}

/// Low-level signature verification using the key selected by the authority validator.
/// It enforces domain/context framing but does not authorize or interpret body fields.
pub fn verify_persistent(
    key: Ed25519PublicKey,
    domain: PersistentDomain,
    context: &[&[u8]],
    unsigned: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    provider::verify_strict(
        key,
        &persistent_transcript(domain, context, unsigned)?,
        signature,
    )
}

/// Low-level root signature check on unsigned certificate bytes.
/// Use [`super::verify_certificate`] to require understood fields before active effects.
pub fn verify_device_certificate(
    account: AccountId,
    unsigned: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    verify_persistent(
        Ed25519PublicKey::from_bytes(*account.as_bytes()),
        PersistentDomain::DeviceCertificate,
        &[account.as_bytes()],
        unsigned,
        signature,
    )
}

/// Low-level request-bootstrap signature check against the account's root identity.
/// Use [`super::verify_bootstrap_access`] to validate its interpreted authority.
pub fn verify_request_bootstrap(
    account: AccountId,
    unsigned: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    verify_persistent(
        Ed25519PublicKey::from_bytes(*account.as_bytes()),
        PersistentDomain::RequestBootstrap,
        &[account.as_bytes()],
        unsigned,
        signature,
    )
}

/// Encodes exporter/request/kind/exact unsigned command with the mailbox TX rules.
pub fn command_transcript(
    exporter: &[u8; 32],
    request_id: &[u8; 16],
    kind: u16,
    unsigned: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    validate_command(request_id, unsigned)?;
    tx(
        "hub.mailbox.command.v1",
        &[exporter, request_id, &scalar(kind)?, unsigned],
    )
}

/// Verifies a mutation proof; authorization and connection nonce uniqueness are separate checks.
pub fn verify_command(
    key: Ed25519PublicKey,
    exporter: &[u8; 32],
    request_id: &[u8; 16],
    kind: u16,
    unsigned: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    provider::verify_strict(
        key,
        &command_transcript(exporter, request_id, kind, unsigned)?,
        signature,
    )
}

/// Verifies recovery-key possession on Describe after omission of only signup.signature.
/// The dedicated core unsigned Describe encoder must retain signup.work and both regions.
pub fn verify_signup(
    key: Ed25519PublicKey,
    exporter: &[u8; 32],
    request_id: &[u8; 16],
    unsigned_describe: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    validate_command(request_id, unsigned_describe)?;
    let message = tx(
        SIGNUP_DOMAIN,
        &[
            exporter,
            request_id,
            &scalar(hub_core::mailbox::ops::FrameKind::DESCRIBE.code())?,
            unsigned_describe,
        ],
    )?;
    provider::verify_strict(key, &message, signature)
}

/// Exact context for 32-byte TLS export under label `hub.mailbox.session.v1`.
pub fn session_context(
    initiator: &[u8; 32],
    store_endpoint: &[u8; 32],
) -> Result<Vec<u8>, CryptoError> {
    tx(
        "hub.mailbox.session-context.v1",
        &[hub_core::ALPN_MAILBOX, initiator, store_endpoint],
    )
}

pub(crate) fn persistent_transcript(
    domain: PersistentDomain,
    context: &[&[u8]],
    unsigned: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let (label, count) = domain.descriptor();
    if context.len() != count || unsigned.len() > 64 * 1024 * 1024 {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut fields = Vec::with_capacity(count + 1);
    fields.extend_from_slice(context);
    fields.push(unsigned);
    tx(label, &fields)
}

fn validate_command(request_id: &[u8; 16], body: &[u8]) -> Result<(), CryptoError> {
    if request_id.iter().all(|byte| *byte == 0) || body.len() > 1048576 {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(())
}
