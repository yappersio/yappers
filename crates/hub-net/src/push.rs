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
/// one before it while devices move over. Empty until the gateway's key
/// exists (`hub-push-gateway keygen` prints both values): a build without
/// one registers no device and runs exactly as without push.
// TODO_COORDINATOR_PUSH_KEYS: pin the deployed gateway public key and key id before enabling native push.
pub const YAPPERS_PUSH_GATEWAYS: &[PushGatewayDescriptor] = &[];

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
