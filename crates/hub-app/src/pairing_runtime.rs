//! Runtime preparation shared by desktop and CLI device pairing flows.

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, encode_canonical_body},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    pairing::{
        PairingApproverChallenge, PairingPreAuthorizationTranscript, PairingQrPayload,
        PairingShapeError,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{EndpointHintError, IrohEndpoint, IrohEndpointAddr, endpoint_addr_from_hints};
use hub_store::LocalIdentity;
use hub_viewbase::{CompleteGovernanceError, ManifestError, validate_complete_governance};

use crate::{
    AccountRebuildError, HubApp, LocalDeviceNode, LocalTransportBindingError,
    rebuild::load_governance,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPairingTranscript {
    transcript: PairingPreAuthorizationTranscript,
    destination: IrohEndpointAddr,
}

impl PreparedPairingTranscript {
    #[must_use]
    pub const fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    #[must_use]
    pub fn destination(&self) -> IrohEndpointAddr {
        self.destination.clone()
    }

    #[must_use]
    pub fn into_transcript(self) -> PairingPreAuthorizationTranscript {
        self.transcript
    }
}

impl HubApp {
    pub fn prepare_pairing_transcript<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        qr: &PairingQrPayload,
        now_ms: u64,
        entropy: &mut E,
    ) -> Result<PreparedPairingTranscript, PairingRuntimeError> {
        self.prepare_pairing_transcript_for_active_device(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            qr,
            now_ms,
            entropy,
        )
    }

    pub(crate) fn prepare_pairing_transcript_for_active_device<E: EntropySource>(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        qr: &PairingQrPayload,
        now_ms: u64,
        entropy: &mut E,
    ) -> Result<PreparedPairingTranscript, PairingRuntimeError> {
        qr.validate_shape()?;
        if qr.offer.mode != PairingMode::QR || now_ms >= qr.offer.expires_at_ms {
            return Err(PairingRuntimeError::ExpiredOffer);
        }
        let approver_transport_binding =
            self.refresh_local_transport_binding(identity, endpoint, device)?;
        let proof = self.current_manifest_proof(identity.account_id())?;
        let decoded =
            hub_core::codec::decode_canonical_body::<ManifestGovernanceProof>(proof.as_slice())?;
        let approver = decoded
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == identity.device_id()
                    && entry.device_generation == identity.device_generation()
            })
            .ok_or(PairingRuntimeError::ApproverNotActive)?;
        if approver.signing_public_key != device.signing_key().public_key()
            || approver.encryption_public_key != device.encryption_key().public_key()
            || approver.transport_binding.unsigned.iroh_endpoint_id != identity.iroh_endpoint_id()
            || endpoint.id().as_bytes() != identity.iroh_endpoint_id().as_bytes()
        {
            return Err(PairingRuntimeError::ApproverIdentityMismatch);
        }

        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: qr.offer.session_id,
            requested_account_id: identity.account_id(),
            approver_endpoint_id: identity.iroh_endpoint_id(),
            approver_device_id: identity.device_id(),
            approver_device_generation: identity.device_generation(),
            approver_manifest_id: decoded.manifest.manifest_id,
            approver_encryption_public_key: approver.encryption_public_key,
            approver_transport_binding,
            approver_nonce: PairingNonce::from_bytes(nonce),
            manifest_governance_proof: proof,
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: qr.offer.clone(),
            challenge,
        };
        transcript.validate_shape()?;
        let destination = endpoint_addr_from_hints(
            transcript.offer.initiator_endpoint_id,
            &transcript.offer.direct_addresses,
            &transcript.offer.relay_urls,
        )?;
        Ok(PreparedPairingTranscript {
            transcript,
            destination,
        })
    }

    pub fn current_manifest_proof(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<ManifestProofBytes, PairingRuntimeError> {
        let loaded = load_governance(self.store(), account_id)?;
        let governance = validate_complete_governance(account_id, &loaded.operations)?;
        if governance.reduction().governance_heads != loaded.frontier {
            return Err(PairingRuntimeError::GovernanceFrontierMismatch);
        }
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: governance.authority_snapshot()?.manifest().clone(),
            governance_operations: GovernanceProofOperations::new(loaded.operations)?,
            checkpoint: None,
        };
        Ok(ManifestProofBytes::new(encode_canonical_body(&proof)?)?)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRuntimeError {
    #[error("pairing offer is expired")]
    ExpiredOffer,
    #[error("local approver device is not active in the current manifest")]
    ApproverNotActive,
    #[error("local approver keys or endpoint do not match the current manifest")]
    ApproverIdentityMismatch,
    #[error("durable governance frontier does not match its reduction")]
    GovernanceFrontierMismatch,
    #[error(transparent)]
    PairingShape(#[from] PairingShapeError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    EndpointHint(#[from] EndpointHintError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    LocalBinding(#[from] LocalTransportBindingError),
}
