//! Packet, own-history and receipt admission use the same exact certified-author revocation scope.

use hub_core::{ids::DeviceId, mailbox::ticket::DeviceCertificate};

/// Restricts portable evidence to its exact certified generation and current revocation result.
pub fn certified_revocation(
    certificate: &DeviceCertificate,
    known_revoked: bool,
) -> impl Fn(DeviceId, u32) -> bool {
    let device = certificate.device_id;
    let generation = certificate.device_generation;
    move |candidate, version| candidate != device || version != generation || known_revoked
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::wire::Ed25519Signature;
    #[test]
    fn only_the_exact_unrevoked_certified_generation_can_pass() {
        let certificate = DeviceCertificate {
            device_id: DeviceId::from_bytes([1; 32]),
            device_generation: 7,
            signing_key: [2; 32],
            encryption_key: [3; 32],
            pending: false,
            authorization_id: [4; 32],
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let allowed = certified_revocation(&certificate, false);
        assert!(!allowed(certificate.device_id, 7));
        assert!(allowed(certificate.device_id, 8));
        assert!(allowed(DeviceId::from_bytes([9; 32]), 7));
        assert!(certified_revocation(&certificate, true)(
            certificate.device_id,
            7
        ));
    }
}
