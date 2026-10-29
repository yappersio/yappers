//! Known artifact verification after portable offline authority. No I/O. I04:
//! packet sender/manifest and receipt issuing recipient are exact identity checks;
//! addressing/decryption/history commit remain the receive reducer's responsibility.

use hub_core::{
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{AccountId, DeviceId},
    mailbox::{authority::OfflineAuthority, receipt::DeviceReceipt},
    packet::PacketEnvelope,
};

use super::{
    PersistentDomain, VerifiedOfflineAuthority, verify_offline_authority, verify_persistent,
};
use crate::{CryptoError, verify_packet_signature};

/// Authenticated artifact ready for semantic processing or exact-byte parking.
pub enum AuthenticatedArtifact<T> {
    /// The artifact envelope and signatures were understood and verified.
    /// Retained open entries still require individual interpretation before effects.
    Known(T),
    /// Portable author evidence authenticates bytes this build cannot interpret.
    Unknown(AuthenticatedUnknownArtifact),
}

/// Exact future artifact authenticated against the writing grant's contact.
/// This grants no delivery, read or addressing semantics; parking must commit first.
pub struct AuthenticatedUnknownArtifact {
    artifact: Vec<u8>,
    authority: VerifiedOfflineAuthority,
    unknown: UnknownPart,
}

impl AuthenticatedUnknownArtifact {
    /// Exact author-authenticated bytes to retain for a future reader.
    pub fn artifact(&self) -> &[u8] {
        &self.artifact
    }

    /// Certified author checked against the writing grant's contact account.
    pub fn authority(&self) -> &VerifiedOfflineAuthority {
        &self.authority
    }

    /// First uninterpreted component reported by the house codec.
    pub const fn unknown(&self) -> UnknownPart {
        self.unknown
    }
}

pub(super) fn authenticate_unknown_artifact(
    evidence: &OfflineAuthority,
    artifact: &[u8],
    grant_contact: AccountId,
    unknown: UnknownPart,
    is_revoked: impl Fn(DeviceId, u32) -> bool,
) -> Result<AuthenticatedUnknownArtifact, CryptoError> {
    let certificate = evidence
        .certificate
        .decode()
        .map_err(crate::canonical::error)?;
    let authority = verify_offline_authority(
        grant_contact,
        certificate.device_id,
        certificate.device_generation,
        evidence,
        artifact,
        is_revoked,
    )?;
    Ok(AuthenticatedUnknownArtifact {
        artifact: artifact.to_vec(),
        authority,
        unknown,
    })
}

/// Signed packet with validated root/offline author evidence and matching manifest ID.
pub struct VerifiedPacketArtifact {
    packet: PacketEnvelope,
    authority: VerifiedOfflineAuthority,
}

impl VerifiedPacketArtifact {
    /// Immutable signed envelope; actual recipient-device decryption is still required.
    pub fn packet(&self) -> &PacketEnvelope {
        &self.packet
    }
    /// Certified author identity checked against this exact packet.
    pub fn authority(&self) -> &VerifiedOfflineAuthority {
        &self.authority
    }
}

/// Verifies a packet/own-history artifact in the required root-to-packet order.
/// `grant_contact` is the writing grant's authenticated contact account. Unknown
/// bodies authenticate against that account before becoming eligible for parking.
/// Known non-addressed packets fail before durable holder evidence may be created.
pub fn verify_packet_artifact(
    evidence: &OfflineAuthority,
    artifact: &[u8],
    grant_contact: AccountId,
    recipient: AccountId,
    is_revoked: impl Fn(DeviceId, u32) -> bool,
) -> Result<AuthenticatedArtifact<VerifiedPacketArtifact>, CryptoError> {
    let packet = match decode_canonical_body::<PacketEnvelope>(artifact) {
        Ok(packet) => packet,
        Err(CanonicalWireError::Unknown(unknown)) => {
            return authenticate_unknown_artifact(
                evidence,
                artifact,
                grant_contact,
                unknown,
                is_revoked,
            )
            .map(AuthenticatedArtifact::Unknown);
        }
        Err(error) => return Err(crate::canonical::error(error)),
    };
    if packet.from_account != grant_contact {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let authority = verify_offline_authority(
        packet.from_account,
        packet.from_device,
        packet.from_device_generation,
        evidence,
        artifact,
        is_revoked,
    )?;
    verify_packet_signature(authority.signing_key(), &packet)?;
    if packet.sender_manifest_id.as_bytes() != authority.manifest_id()
        || packet.to_account != recipient
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(AuthenticatedArtifact::Known(VerifiedPacketArtifact {
        packet,
        authority,
    }))
}

/// Recipient-device signed receipt set with verified issuing-account authority.
pub struct VerifiedReceiptArtifact {
    receipt: DeviceReceipt,
    authority: VerifiedOfflineAuthority,
}

impl VerifiedReceiptArtifact {
    /// Exact latest-per-item receipts; no cumulative watermark can be inferred.
    /// Decode each entry before applying it; an unknown entry is retained without
    /// effects and must not prevent processing other understood receipt entries.
    pub fn receipt(&self) -> &DeviceReceipt {
        &self.receipt
    }
    /// Recipient-device identity that issued the receipts.
    pub fn authority(&self) -> &VerifiedOfflineAuthority {
        &self.authority
    }
}

/// Verifies receipt evidence against its issuing recipient, then its device signature.
/// `original_sender` is this receipt's intended account; receipt handling creates no new receipt.
/// `grant_contact` is the writing grant's contact, used even when receipt semantics are unknown.
pub fn verify_receipt_artifact(
    evidence: &OfflineAuthority,
    artifact: &[u8],
    grant_contact: AccountId,
    original_sender: AccountId,
    is_revoked: impl Fn(DeviceId, u32) -> bool,
) -> Result<AuthenticatedArtifact<VerifiedReceiptArtifact>, CryptoError> {
    let receipt = match decode_canonical_body::<DeviceReceipt>(artifact) {
        Ok(receipt) => receipt,
        Err(CanonicalWireError::Unknown(unknown)) => {
            return authenticate_unknown_artifact(
                evidence,
                artifact,
                grant_contact,
                unknown,
                is_revoked,
            )
            .map(AuthenticatedArtifact::Unknown);
        }
        Err(error) => return Err(crate::canonical::error(error)),
    };
    if receipt.recipient != grant_contact {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let authority = verify_offline_authority(
        receipt.recipient,
        receipt.device,
        receipt.device_generation,
        evidence,
        artifact,
        is_revoked,
    )?;
    verify_persistent(
        authority.signing_key(),
        PersistentDomain::DeviceReceipt,
        &[],
        &receipt.unsigned_bytes().map_err(crate::canonical::error)?,
        receipt.signature,
    )?;
    if receipt.sender != original_sender {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(AuthenticatedArtifact::Known(VerifiedReceiptArtifact {
        receipt,
        authority,
    }))
}
