use hub_core::{
    domains::{SignatureDomain, signature_preimage},
    message::MessageType,
};

#[test]
fn recovery_signature_domains_use_standard_hubsig_framing() {
    for (domain, bytes) in [
        (
            SignatureDomain::PairingRecoveryRequest,
            b"hub.pairing-recovery-request-signature.v1".as_slice(),
        ),
        (
            SignatureDomain::PairingRecoveryBootstrap,
            b"hub.pairing-recovery-bootstrap-signature.v1".as_slice(),
        ),
        (
            SignatureDomain::PairingRecoveryInstalled,
            b"hub.pairing-recovery-installed-signature.v1".as_slice(),
        ),
    ] {
        assert_eq!(domain.as_bytes(), bytes);
        assert_eq!(domain.message_type(), MessageType::Pairing);
        assert_eq!(
            &signature_preimage(domain, &[0x51]).unwrap()[..8],
            b"HUBSIG\0\0"
        );
    }
}
