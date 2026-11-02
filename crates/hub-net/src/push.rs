//! R5 push, the device's side of the gateway: the gateway keys this build
//! pins. A device seals its push tokens to one of them
//! (`hub_crypto::push::seal_push_registration`) and leaves the result with
//! its mailbox (`MailboxClient::push_register`). The keys are pinned rather
//! than learned from the mailbox, so a mailbox can never swap in its own key
//! and read the tokens.

use hub_core::{push::PushGatewayKeyId, wire::X25519PublicKey};

/// One gateway key a registration may be sealed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushGatewayDescriptor {
    pub key_id: PushGatewayKeyId,
    pub public_key: X25519PublicKey,
}

/// The Yappers push gateway's keys, the current one first, then at most the
/// one before it while devices move over (`hub-push-gateway keygen` prints
/// both values). The current key is the eu-1 gateway's, made 2026-11-02.
pub const YAPPERS_PUSH_GATEWAYS: &[PushGatewayDescriptor] = &[PushGatewayDescriptor {
    key_id: PushGatewayKeyId([0x30, 0xf5, 0xcb, 0x2e, 0x27, 0x77, 0x92, 0x79]),
    public_key: X25519PublicKey::from_bytes([
        0xe3, 0x53, 0x3c, 0xdd, 0xee, 0xcd, 0x6d, 0xcd, 0xb1, 0x50, 0x2b, 0x27, 0x55, 0x77, 0x2b,
        0xa7, 0x4e, 0x95, 0xb4, 0x33, 0x3b, 0xd2, 0x49, 0x77, 0x60, 0x80, 0x74, 0xdf, 0x2c, 0xb6,
        0xef, 0x32,
    ]),
}];

#[cfg(test)]
mod tests {
    use super::YAPPERS_PUSH_GATEWAYS;

    /// Each pinned key id is the one its public key names.
    #[test]
    fn pinned_gateway_key_ids_match_their_keys() {
        assert!(YAPPERS_PUSH_GATEWAYS.len() <= 2);
        for gateway in YAPPERS_PUSH_GATEWAYS {
            assert_eq!(
                hub_crypto::push::push_gateway_key_id(gateway.public_key),
                gateway.key_id
            );
        }
    }
}
