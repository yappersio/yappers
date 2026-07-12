//! Independent device identity, signing key, and HPKE recipient key.

use std::fmt;

use hub_core::{
    codec::decode_canonical_body,
    governance::{SignedOpUnsignedV1, SignedOpV1},
    hub_card::{HubCardUnsignedV1, HubCardV1},
    ids::{DeviceId, EncryptionKeyId},
    manifest::{ManifestGovernanceProofV1, TransportBindingUnsignedV1, TransportBindingV1},
    packet::PacketSignableV1,
    relationship::{RelationshipEventUnsignedV1, SignedRelationshipEventV1},
    wire::{Ed25519PublicKeyV1, X25519PublicKeyV1, derive_encryption_key_id},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, EntropySource,
    provider::{HpkeRecipientSecret, SigningSecret},
    signing::{
        sign_catalog_page, sign_catalog_request, sign_device_operation, sign_hub_card,
        sign_mailbox_device_command, sign_packet, sign_peer_governance_page,
        sign_peer_governance_request, sign_receipt, sign_relationship_event,
        sign_transport_binding, verify_device_operation, verify_transport_binding,
    },
};

/// Proof that a signed source operation was authored by a specific local device bundle.
///
/// Construction is intentionally restricted to [`DeviceKeyBundle::prove_locally_authored`].
/// Possession proves local key ownership at the crypto boundary; it does not prove current
/// account governance authorization.
pub struct LocallyAuthoredSourceOperation(SignedOpV1);

impl LocallyAuthoredSourceOperation {
    #[must_use]
    pub fn operation(&self) -> &SignedOpV1 {
        &self.0
    }

    #[must_use]
    pub fn into_operation(self) -> SignedOpV1 {
        self.0
    }
}

impl fmt::Debug for LocallyAuthoredSourceOperation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocallyAuthoredSourceOperation")
            .field("operation", &self.0)
            .finish()
    }
}

pub struct DeviceSigningKey(SigningSecret);

impl DeviceSigningKey {
    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKeyV1 {
        self.0.public_key()
    }
}

impl fmt::Debug for DeviceSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceSigningKey")
            .field("public_key", &self.public_key())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub struct DeviceEncryptionKey(HpkeRecipientSecret);

impl DeviceEncryptionKey {
    #[must_use]
    pub fn public_key(&self) -> X25519PublicKeyV1 {
        self.0.public_key()
    }

    #[must_use]
    pub fn key_id(&self) -> EncryptionKeyId {
        derive_encryption_key_id(&self.public_key())
    }

    pub fn validate(&self) -> Result<(), CryptoError> {
        self.0.validate_keypair()
    }

    pub(crate) fn recipient_secret(&self) -> &HpkeRecipientSecret {
        &self.0
    }
}

impl fmt::Debug for DeviceEncryptionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceEncryptionKey")
            .field("public_key", &self.public_key())
            .field("key_id", &self.key_id())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub struct DeviceKeyBundle {
    device_id: DeviceId,
    generation: u32,
    signing_key: DeviceSigningKey,
    encryption_key: DeviceEncryptionKey,
}

impl DeviceKeyBundle {
    pub fn generate(
        generation: u32,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, CryptoError> {
        if generation == 0 {
            return Err(CryptoError::InvalidDeviceGeneration);
        }

        let mut device_id = [0_u8; 32];
        entropy.fill(&mut device_id)?;

        let mut signing_seed = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut signing_seed[..])?;

        let mut encryption_ikm = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut encryption_ikm[..])?;

        Ok(Self {
            device_id: DeviceId::from_bytes(device_id),
            generation,
            signing_key: DeviceSigningKey(SigningSecret::from_seed(signing_seed)),
            encryption_key: DeviceEncryptionKey(HpkeRecipientSecret::from_ikm(encryption_ikm)),
        })
    }

    pub(crate) fn from_secret_parts(
        device_id: DeviceId,
        generation: u32,
        signing_seed: Zeroizing<[u8; 32]>,
        encryption_secret: Zeroizing<[u8; 32]>,
    ) -> Result<Self, CryptoError> {
        if generation == 0 {
            return Err(CryptoError::InvalidDeviceGeneration);
        }
        Ok(Self {
            device_id,
            generation,
            signing_key: DeviceSigningKey(SigningSecret::from_seed(signing_seed)),
            encryption_key: DeviceEncryptionKey(HpkeRecipientSecret::from_secret_bytes(
                encryption_secret,
            )?),
        })
    }

    pub(crate) fn secret_parts(&self) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
        (
            self.signing_key.0.seed_bytes(),
            self.encryption_key.0.secret_bytes(),
        )
    }

    #[must_use]
    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    #[must_use]
    pub fn signing_key(&self) -> &DeviceSigningKey {
        &self.signing_key
    }

    #[must_use]
    pub fn encryption_key(&self) -> &DeviceEncryptionKey {
        &self.encryption_key
    }

    pub fn sign_operation(&self, unsigned: SignedOpUnsignedV1) -> Result<SignedOpV1, CryptoError> {
        unsigned
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.id_body.author_device_id != self.device_id
            || unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_device_operation(&self.signing_key.0, unsigned)
    }

    pub fn sign_relationship_event(
        &self,
        unsigned: RelationshipEventUnsignedV1,
    ) -> Result<SignedRelationshipEventV1, CryptoError> {
        unsigned
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.id_body.author_device_id != self.device_id
            || unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_relationship_event(&self.signing_key.0, unsigned)
    }

    pub fn sign_catalog_request(
        &self,
        unsigned: hub_core::device_catalog_v2::CatalogRequestUnsignedV2,
    ) -> Result<hub_core::device_catalog_v2::CatalogRequestV2, CryptoError> {
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_catalog_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_catalog_page(
        &self,
        unsigned: hub_core::device_catalog_v2::CatalogPageUnsignedV2,
    ) -> Result<hub_core::device_catalog_v2::CatalogPageV2, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_catalog_page(&self.signing_key.0, unsigned)
    }

    pub fn sign_peer_governance_request(
        &self,
        unsigned: hub_core::peer_governance_v2::PeerGovernanceRequestUnsignedV2,
    ) -> Result<hub_core::peer_governance_v2::PeerGovernanceRequestV2, CryptoError> {
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_peer_governance_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_peer_governance_page(
        &self,
        unsigned: hub_core::peer_governance_v2::PeerGovernancePageUnsignedV2,
    ) -> Result<hub_core::peer_governance_v2::PeerGovernancePageV2, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_peer_governance_page(&self.signing_key.0, unsigned)
    }

    /// Proves that `operation` was signed by this exact local device key bundle.
    pub fn prove_locally_authored(
        &self,
        operation: &SignedOpV1,
    ) -> Result<LocallyAuthoredSourceOperation, CryptoError> {
        operation
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if operation.unsigned.id_body.author_device_id != self.device_id
            || operation.unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        verify_device_operation(self.signing_key.public_key(), operation)?;
        Ok(LocallyAuthoredSourceOperation(operation.clone()))
    }

    pub fn sign_transport_binding(
        &self,
        unsigned: TransportBindingUnsignedV1,
    ) -> Result<TransportBindingV1, CryptoError> {
        unsigned
            .validate_hint_order()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_transport_binding(&self.signing_key.0, unsigned)
    }

    pub fn sign_hub_card(&self, unsigned: HubCardUnsignedV1) -> Result<HubCardV1, CryptoError> {
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
            || unsigned.signer_public_key != self.signing_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        verify_transport_binding(self.signing_key.public_key(), &unsigned.transport_binding)?;
        let card = sign_hub_card(&self.signing_key.0, unsigned)?;
        if let Some(proof_bytes) = &card.unsigned.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProofV1>(proof_bytes.as_slice())
                .map_err(|_| CryptoError::InvalidProtocolBody)?;
            crate::hub_card::verify_hub_card(&card, &proof.manifest)?;
        }
        Ok(card)
    }

    pub(crate) fn sign_packet(
        &self,
        signable: &PacketSignableV1,
    ) -> Result<hub_core::wire::Ed25519SignatureV1, CryptoError> {
        let packet_aad = &signable.packet_id_body.packet_aad;
        if packet_aad.from_device != self.device_id
            || packet_aad.from_device_generation != self.generation
        {
            return Err(CryptoError::SelectorMismatch);
        }
        sign_packet(&self.signing_key.0, signable)
    }

    pub fn sign_receipt(
        &self,
        unsigned: hub_core::receipt::ReceiptUnsignedV1,
    ) -> Result<hub_core::receipt::ReceiptV1, CryptoError> {
        if unsigned.receiving_device != self.device_id
            || unsigned.receiving_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_receipt(&self.signing_key.0, unsigned)
    }

    pub fn sign_mailbox_device_command(
        &self,
        unsigned: hub_core::mailbox::MailboxDeviceCommandUnsignedV1,
    ) -> Result<hub_core::mailbox::MailboxDeviceCommandV1, CryptoError> {
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_mailbox_device_command(&self.signing_key.0, unsigned)
    }
}

impl fmt::Debug for DeviceKeyBundle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceKeyBundle")
            .field("device_id", &self.device_id)
            .field("generation", &self.generation)
            .field("signing_public_key", &self.signing_key.public_key())
            .field("encryption_public_key", &self.encryption_key.public_key())
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}
