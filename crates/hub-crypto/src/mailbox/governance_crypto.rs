//! Exact inbox-free governance signatures use the existing account signature domains.
//! This validates cryptography and shape; the shared governance DAG reducer grants authority.

use crate::{CryptoError, DeviceKeyBundle, RootSigningKey, provider::SigningSecret};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    governance::{
        DeviceActivatedPayload, DeviceRevokedWithLanesPayload, GovernanceSemantics,
        GovernanceSigner,
    },
    governance::{
        DeviceAuthorizedPayload, GovernanceActionKind, GovernanceEnvelope, GovernanceUnsigned,
    },
    ids::AccountId,
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use zeroize::Zeroizing;

/// Verifies the exact canonical inbox-free operation without translating its signed bytes.
///
/// An ignorable operation (an unknown even action) is verified by the signer it names under that
/// signer's existing domain. One that needs a newer app, or names an unknown signer, fails.
pub fn verify_mailbox_governance_operation(
    account: AccountId,
    operation: &GovernanceEnvelope,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(operation)?;
    if operation.unsigned.id_body.account_id != account {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    operation
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let (key, domain) = match operation.signer {
        GovernanceSigner::Root => (
            Ed25519PublicKey::from_bytes(account.into_bytes()),
            SignatureDomain::RootGovernance,
        ),
        GovernanceSigner::Device { signing_public_key } => {
            (signing_public_key, SignatureDomain::DeviceActivation)
        }
        GovernanceSigner::Unknown { .. } => return Err(CryptoError::InvalidProtocolBody),
    };
    crate::signing::verify_canonical(key, domain, &operation.unsigned, operation.signature)?;
    let body = &operation.unsigned.id_body;
    match operation.semantics() {
        GovernanceSemantics::Known => {}
        // An action this build does not read: its signature is the whole check here. Its signer's
        // authority is the governance reducer's to judge; it changes no device state.
        GovernanceSemantics::Ignorable => return Ok(()),
        GovernanceSemantics::NeedsNewerApp => return Err(CryptoError::InvalidProtocolBody),
    }
    match body.action_kind {
        GovernanceActionKind::AUTHORIZE => {
            let payload: DeviceAuthorizedPayload =
                decode_canonical_body(body.action_payload.as_slice())
                    .map_err(|_| CryptoError::InvalidProtocolBody)?;
            crate::provider::validate_hpke_public_key(payload.encryption_public_key)
        }
        GovernanceActionKind::REVOKE_WITH_LANES => {
            decode_canonical_body::<DeviceRevokedWithLanesPayload>(body.action_payload.as_slice())
                .map(|_| ())
                .map_err(|_| CryptoError::InvalidProtocolBody)
        }
        GovernanceActionKind::DEVICE_ACTIVATED => {
            decode_canonical_body::<DeviceActivatedPayload>(body.action_payload.as_slice())
                .map(|_| ())
                .map_err(|_| CryptoError::InvalidProtocolBody)
        }
        GovernanceActionKind::CHECKPOINT => decode_canonical_body::<
            hub_core::governance::GovernanceCheckpointPayload,
        >(body.action_payload.as_slice())
        .map(|_| ())
        .map_err(|_| CryptoError::InvalidProtocolBody),
        GovernanceActionKind::CHECKPOINT_SEEN => decode_canonical_body::<
            hub_core::governance::GovernanceCheckpointSeenPayload,
        >(body.action_payload.as_slice())
        .map(|_| ())
        .map_err(|_| CryptoError::InvalidProtocolBody),
        _ => Err(CryptoError::InvalidProtocolBody),
    }
}

impl RootSigningKey {
    /// Signs an inbox-free root authorization or revocation in the established account domain.
    pub fn sign_mailbox_governance(
        &self,
        unsigned: GovernanceUnsigned,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        if unsigned.id_body.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let mut operation = GovernanceEnvelope {
            signer: GovernanceSigner::Root,
            unsigned,
            signature: Ed25519Signature::from_bytes([0; 64]),
        };
        operation
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        operation.signature = self.sign_mailbox_bytes(&preimage(
            SignatureDomain::RootGovernance,
            &operation.unsigned,
        )?);
        verify_mailbox_governance_operation(self.account_id(), &operation)?;
        Ok(operation)
    }
}

impl DeviceKeyBundle {
    /// Signs only this device's inbox-free DEVICE_ACTIVATED operation.
    pub fn sign_mailbox_activation(
        &self,
        unsigned: GovernanceUnsigned,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        if unsigned.id_body.action_kind != GovernanceActionKind::DEVICE_ACTIVATED {
            return Err(CryptoError::InvalidProtocolBody);
        }
        let payload: DeviceActivatedPayload =
            decode_canonical_body(unsigned.id_body.action_payload.as_slice())
                .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if payload.device_id != self.device_id() || payload.device_generation != self.generation() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let (seed, _) = self.secret_parts();
        let key = SigningSecret::from_seed(seed);
        let mut operation = GovernanceEnvelope {
            signer: GovernanceSigner::Device {
                signing_public_key: key.public_key(),
            },
            unsigned,
            signature: Ed25519Signature::from_bytes([0; 64]),
        };
        operation
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        operation.signature = crate::signing::sign_canonical(
            &key,
            SignatureDomain::DeviceActivation,
            &operation.unsigned,
        )?;
        verify_mailbox_governance_operation(payload.account_id, &operation)?;
        Ok(operation)
    }
}

fn preimage(
    domain: SignatureDomain,
    unsigned: &GovernanceUnsigned,
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    let bytes = Zeroizing::new(
        encode_canonical_body(unsigned).map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
    );
    signature_preimage(domain, &bytes)
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}
