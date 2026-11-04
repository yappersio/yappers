//! Portable contact write capabilities and root-issued device certificates (I04).

use super::ids::*;
use super::mailbox_body;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedVec, codec::CanonicalShapeError, ids::DeviceId, wire::Ed25519Signature,
};

crate::codec::extensions! {
    /// Signed precedence for deliberate provider replacement, including switching back.
    pub struct ContactTicketExtensions {
        /// Root-controlled authority-access generation at issuance.
        1 => provider_revision: u32,
    }
}

mailbox_body! {
    /// One store's private write/copy capability; never log its contents.
    StoreTicket, max=207, ext=64, {
        /// Pinned store identity.
        store_id: StoreId,
        /// Nonzero recipient-issued contact grant.
        grant_id: GrantId,
        /// Exact grant revision to reconcile with recipient state.
        grant_revision: u32,
        /// Ed25519 write-signing seed for this grant revision.
        write_seed: [u8; 32],
        /// X25519 public key for the allocation epoch.
        outer_key: [u8; 32],
        /// Allocation encryption epoch.
        epoch: u32,
        /// Keyed copy-identity secret shared with this contact.
        copy_key: [u8; 32],
        /// Store retention allowance in seconds.
        retention_seconds: u32,
    }
}
mailbox_body! {
    /// Device-signed one/two-store capability, bound to issuer and intended contact.
    ContactTicket, max=584, ext=64, ext_type=ContactTicketExtensions, {
        /// Distinct destination stores; one-store delivery is supported.
        stores: BoundedVec<CanonicalBytes<StoreTicket, 207>, 2>,
        /// Root-certified issuing device.
        issuer_device: DeviceId,
        /// Issuing device generation.
        issuer_generation: u32,
        /// Device signature under hub.mailbox.ticket.v1.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_ticket
}
fn validate_ticket(value: &ContactTicket) -> Result<(), CanonicalShapeError> {
    if value.stores.is_empty() || value.issuer_generation == 0 {
        return Err(CanonicalShapeError::new(
            "ticket requires a store and current issuer generation",
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    for bytes in value.stores.as_slice() {
        let store = bytes.decode().map_err(super::validation::child_error)?;
        if store.grant_id.is_zero() || !ids.insert(store.store_id) {
            return Err(CanonicalShapeError::new(
                "ticket requires distinct stores and contact grants",
            ));
        }
    }
    Ok(())
}
mailbox_body! {
    /// Root-attested device keys; pending status never grants active effects alone.
    DeviceCertificate, max=262, ext=64, {
        /// Device whose author signature is certified.
        device_id: DeviceId,
        /// Certified generation; revocation checks remain mandatory.
        device_generation: u32,
        /// Certified Ed25519 public key.
        signing_key: [u8; 32],
        /// Certified X25519 public key.
        encryption_key: [u8; 32],
        /// Whether matching DEVICE_ACTIVATED evidence is required.
        pending: bool,
        /// Exact AUTHORIZE operation binding for this device.
        authorization_id: [u8; 32],
        /// Account-root signature under hub.mailbox.device-certificate.v1.
        root_signature: Ed25519Signature,
    }; signature = root_signature; validate = validate_certificate
}

fn validate_certificate(value: &DeviceCertificate) -> Result<(), CanonicalShapeError> {
    if value.device_generation == 0
        || value.signing_key == [0; 32]
        || value.encryption_key == [0; 32]
        || value.authorization_id == [0; 32]
    {
        return Err(CanonicalShapeError::new(
            "certificate requires current generation and bound keys",
        ));
    }
    Ok(())
}
