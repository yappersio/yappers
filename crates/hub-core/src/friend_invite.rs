//! Self-contained V2 friend-invite codec.

use data_encoding::BASE64URL_NOPAD;

use crate::{
    codec::{decode_canonical_body, encode_canonical_body},
    hub_card::HubCard,
    limits::QR_HUB_CARD_PAYLOAD_BYTES,
};

pub const FRIEND_INVITE_PREFIX: &str = "hubfriend2:";
const FRIEND_INVITE_VERSION: u8 = 2;
const FRIEND_INVITE_CHECKSUM_BYTES: usize = 4;
const FRIEND_INVITE_CHECKSUM_CONTEXT: &str = "hub.friend-invite-checksum.v2";
const FRIEND_INVITE_BINARY_BYTES: usize =
    1 + QR_HUB_CARD_PAYLOAD_BYTES + FRIEND_INVITE_CHECKSUM_BYTES;
pub const FRIEND_INVITE_VISIBLE_CHARS: usize =
    FRIEND_INVITE_PREFIX.len() + (FRIEND_INVITE_BINARY_BYTES * 4).div_ceil(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendInvite {
    card: HubCard,
}

impl FriendInvite {
    pub fn new(card: HubCard) -> Result<Self, FriendInviteError> {
        card.validate_shape()
            .map_err(|_| FriendInviteError::InvalidCard)?;
        let encoded = encode_canonical_body(&card).map_err(|_| FriendInviteError::InvalidCard)?;
        if encoded.len() > QR_HUB_CARD_PAYLOAD_BYTES {
            return Err(FriendInviteError::CardTooLarge);
        }
        Ok(Self { card })
    }

    #[must_use]
    pub const fn card(&self) -> &HubCard {
        &self.card
    }

    pub fn encode(&self) -> Result<String, FriendInviteError> {
        let card = encode_canonical_body(&self.card).map_err(|_| FriendInviteError::InvalidCard)?;
        if card.len() > QR_HUB_CARD_PAYLOAD_BYTES {
            return Err(FriendInviteError::CardTooLarge);
        }
        let mut binary = Vec::with_capacity(1 + card.len() + FRIEND_INVITE_CHECKSUM_BYTES);
        binary.push(FRIEND_INVITE_VERSION);
        binary.extend_from_slice(&card);
        let checksum = checksum(&binary);
        binary.extend_from_slice(&checksum);
        Ok(format!(
            "{FRIEND_INVITE_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        ))
    }

    pub fn parse(input: &str) -> Result<Self, FriendInviteError> {
        if !input.is_ascii() {
            return Err(FriendInviteError::NonAscii);
        }
        if input.len() > FRIEND_INVITE_VISIBLE_CHARS {
            return Err(FriendInviteError::InputTooLong);
        }
        let body = input
            .strip_prefix(FRIEND_INVITE_PREFIX)
            .ok_or(FriendInviteError::InvalidPrefix)?;
        let binary = BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| FriendInviteError::InvalidEncoding)?;
        if binary.len() < 1 + FRIEND_INVITE_CHECKSUM_BYTES
            || binary.len() > FRIEND_INVITE_BINARY_BYTES
        {
            return Err(FriendInviteError::InvalidEncoding);
        }
        if BASE64URL_NOPAD.encode(&binary) != body {
            return Err(FriendInviteError::InvalidEncoding);
        }
        if binary[0] != FRIEND_INVITE_VERSION {
            return Err(FriendInviteError::UnsupportedVersion);
        }
        let checksum_start = binary.len() - FRIEND_INVITE_CHECKSUM_BYTES;
        if binary[checksum_start..] != checksum(&binary[..checksum_start]) {
            return Err(FriendInviteError::ChecksumMismatch);
        }
        let card = decode_canonical_body::<HubCard>(&binary[1..checksum_start])
            .map_err(|_| FriendInviteError::InvalidCard)?;
        Self::new(card)
    }
}

fn checksum(input: &[u8]) -> [u8; FRIEND_INVITE_CHECKSUM_BYTES] {
    let derived = blake3::derive_key(FRIEND_INVITE_CHECKSUM_CONTEXT, input);
    [derived[0], derived[1], derived[2], derived[3]]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendInviteError {
    #[error("friend invite must contain only ASCII characters")]
    NonAscii,
    #[error("friend invite exceeds the visible character limit")]
    InputTooLong,
    #[error("friend invite prefix is invalid")]
    InvalidPrefix,
    #[error("friend invite encoding is invalid or non-canonical")]
    InvalidEncoding,
    #[error("friend invite version is unsupported")]
    UnsupportedVersion,
    #[error("friend invite checksum does not match")]
    ChecksumMismatch,
    #[error("friend invite HubCard is invalid")]
    InvalidCard,
    #[error("friend invite HubCard exceeds the QR payload limit")]
    CardTooLarge,
}

#[cfg(test)]
mod tests {
    use crate::{
        hub_card::{HubCard, HubCardUnsigned},
        ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
        manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
        wire::{Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, WireVersion},
    };

    use super::*;

    fn card() -> HubCard {
        HubCard {
            version: WireVersion::new(),
            unsigned: HubCardUnsigned {
                version: WireVersion::new(),
                account_id: AccountId::from_bytes([1; 32]),
                rotation_epoch: 1,
                signer_device_id: DeviceId::from_bytes([2; 32]),
                signer_device_generation: 1,
                signer_public_key: Ed25519PublicKey::from_bytes([3; 32]),
                transport_binding: TransportBinding {
                    version: WireVersion::new(),
                    unsigned: TransportBindingUnsigned {
                        version: WireVersion::new(),
                        account_id: AccountId::from_bytes([1; 32]),
                        device_id: DeviceId::from_bytes([2; 32]),
                        device_generation: 1,
                        iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
                        addressing_generation: 1,
                        direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                        relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    },
                    device_signature: Ed25519Signature::from_bytes([5; 64]),
                },
                manifest_id: ManifestId::from_bytes([6; 32]),
                manifest_generation: 1,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([7; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: MailboxInboxId::from_bytes([8; 32]),
                friend_submission_secret: FriendSubmissionSecret::from_bytes([9; 16]),
            },
            device_signature: Ed25519Signature::from_bytes([10; 64]),
        }
    }

    #[test]
    fn round_trip_is_canonical_and_tamper_detected() {
        let invite = FriendInvite::new(card()).unwrap();
        let encoded = invite.encode().unwrap();
        assert_eq!(FriendInvite::parse(&encoded).unwrap(), invite);

        let mut tampered = encoded.into_bytes();
        let last = tampered.last_mut().unwrap();
        *last = if *last == b'A' { b'B' } else { b'A' };
        assert!(FriendInvite::parse(std::str::from_utf8(&tampered).unwrap()).is_err());
    }

    #[test]
    fn legacy_code_and_non_ascii_are_rejected() {
        assert_eq!(
            FriendInvite::parse("hub1-yret-nret-nret-nret-nret-nret-nre1-1da"),
            Err(FriendInviteError::InvalidPrefix)
        );
        assert_eq!(
            FriendInvite::parse("hubfriend2:ş"),
            Err(FriendInviteError::NonAscii)
        );
    }
}
