//! Bounded outer carriers for pairing and mailbox control protocols.

use serde::{Deserialize, Serialize};

use crate::{
    account_governance::{AccountGovernancePage, AccountGovernanceRequest},
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalShapeError, WireBody, decode_canonical_body, encode_canonical_body,
        private,
    },
    ids::PairingSessionId,
    limits::{
        CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES, MAILBOX_COMMAND_BODY_BYTES,
        MAILBOX_RECORD_BODY_BYTES,
    },
    mailbox::{MailboxError, MailboxRecord},
    manifest_authority::ManifestAuthorityPage,
    message::MessageType,
    pairing::{
        PairingAuthorizationProposal, PairingAuthorizationRequest, PairingCompletion,
        PairingConfirmation, PairingPreAuthorizationTranscript, derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapConfirmation, PairingBootstrapEnvelope,
        derive_pairing_bootstrap_hash,
    },
    pairing_recovery::{
        PairingRecoveryBootstrap, PairingRecoveryInstalled, PairingRecoveryRequest,
    },
    wire::{MailboxCommandCarrierKind, PairingCarrierKind, WireVersion},
};

pub type ControlPayload = BoundedBytes<CONTROL_PAYLOAD_BYTES>;
pub type MailboxCommandPayload = BoundedBytes<MAILBOX_RECORD_BODY_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBody {
    pub version: WireVersion,
    pub control_kind: PairingCarrierKind,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub schema_version: u16,
    pub payload: ControlPayload,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxCommand {
    pub version: WireVersion,
    pub command_kind: MailboxCommandCarrierKind,
    pub schema_version: u16,
    pub payload: MailboxCommandPayload,
}

impl std::fmt::Debug for MailboxCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailboxCommand")
            .field("command_kind", &self.command_kind)
            .field("schema_version", &self.schema_version)
            .finish_non_exhaustive()
    }
}

impl PairingBody {
    pub fn from_manifest_authority_page(
        transcript: &PairingPreAuthorizationTranscript,
        page: &ManifestAuthorityPage,
    ) -> Result<Self, PairingControlError> {
        validate_manifest_authority_page_for_transcript(transcript, page)?;
        Self::from_payload(
            PairingCarrierKind::MANIFEST_AUTHORITY_PAGE,
            transcript,
            page,
        )
    }

    pub fn decode_manifest_authority_page_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<ManifestAuthorityPage, PairingControlError> {
        if self.control_kind != PairingCarrierKind::MANIFEST_AUTHORITY_PAGE {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let page = decode_canonical_body(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        validate_manifest_authority_page_for_transcript(transcript, &page)?;
        Ok(page)
    }

    pub fn from_pre_authorization(
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self, PairingControlError> {
        Self::from_payload(
            PairingCarrierKind::PRE_AUTHORIZATION,
            transcript,
            transcript,
        )
    }

    pub fn decode_pre_authorization(
        &self,
    ) -> Result<PairingPreAuthorizationTranscript, PairingControlError> {
        if self.control_kind != PairingCarrierKind::PRE_AUTHORIZATION {
            return Err(PairingControlError::UnexpectedKind);
        }
        let transcript =
            decode_canonical_body::<PairingPreAuthorizationTranscript>(self.payload.as_slice())
                .map_err(|_| PairingControlError::InvalidPayload)?;
        self.validate_transcript_envelope(&transcript)?;
        Ok(transcript)
    }

    pub fn from_confirmation(
        transcript: &PairingPreAuthorizationTranscript,
        confirmation: &PairingConfirmation,
    ) -> Result<Self, PairingControlError> {
        Self::from_payload(PairingCarrierKind::CONFIRMATION, transcript, confirmation)
    }

    pub fn decode_confirmation_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<PairingConfirmation, PairingControlError> {
        if self.control_kind != PairingCarrierKind::CONFIRMATION {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        decode_canonical_body(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)
    }

    pub fn from_completion(
        transcript: &PairingPreAuthorizationTranscript,
        initiator_confirmation: &PairingConfirmation,
    ) -> Result<Self, PairingControlError> {
        let completion = PairingCompletion::for_confirmation(
            transcript.offer.session_id,
            initiator_confirmation,
        )
        .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(PairingCarrierKind::COMPLETION, transcript, &completion)
    }

    pub fn decode_completion_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        initiator_confirmation: &PairingConfirmation,
    ) -> Result<PairingCompletion, PairingControlError> {
        if self.control_kind != PairingCarrierKind::COMPLETION {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let completion = decode_canonical_body::<PairingCompletion>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        let expected = PairingCompletion::for_confirmation(
            transcript.offer.session_id,
            initiator_confirmation,
        )
        .map_err(|_| PairingControlError::InvalidPayload)?;
        if completion != expected {
            return Err(PairingControlError::ConfirmationDigestMismatch);
        }
        Ok(completion)
    }

    pub fn from_authorization_request(
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self, PairingControlError> {
        let request = PairingAuthorizationRequest::for_transcript(transcript)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(
            PairingCarrierKind::AUTHORIZATION_REQUEST,
            transcript,
            &request,
        )
    }

    pub fn decode_authorization_request_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<PairingAuthorizationRequest, PairingControlError> {
        let request = self.decode_authorization_request()?;
        request
            .validate_for_transcript(transcript)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Ok(request)
    }

    pub fn decode_authorization_request(
        &self,
    ) -> Result<PairingAuthorizationRequest, PairingControlError> {
        if self.control_kind != PairingCarrierKind::AUTHORIZATION_REQUEST {
            return Err(PairingControlError::UnexpectedKind);
        }
        let request = decode_canonical_body::<PairingAuthorizationRequest>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        if self.session_id != request.session_id {
            return Err(PairingControlError::SessionMismatch);
        }
        if self.expires_at_ms != request.expires_at_ms {
            return Err(PairingControlError::ExpiryMismatch);
        }
        Ok(request)
    }

    pub fn from_authorization_proposal(
        transcript: &PairingPreAuthorizationTranscript,
        proposal: &PairingAuthorizationProposal,
    ) -> Result<Self, PairingControlError> {
        proposal
            .validate_for_transcript(transcript)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(
            PairingCarrierKind::AUTHORIZATION_PROPOSAL,
            transcript,
            proposal,
        )
    }

    pub fn from_authorization_proposal_for_request(
        request: &PairingAuthorizationRequest,
        proposal: &PairingAuthorizationProposal,
    ) -> Result<Self, PairingControlError> {
        request
            .validate_shape()
            .map_err(|_| PairingControlError::InvalidPayload)?;
        proposal
            .validate_shape()
            .map_err(|_| PairingControlError::InvalidPayload)?;
        if proposal.session_id != request.session_id
            || proposal.transcript_digest != request.transcript_digest
        {
            return Err(PairingControlError::InvalidPayload);
        }
        Ok(Self {
            version: WireVersion::new(),
            control_kind: PairingCarrierKind::AUTHORIZATION_PROPOSAL,
            session_id: request.session_id,
            expires_at_ms: request.expires_at_ms,
            schema_version: 1,
            payload: ControlPayload::new(
                encode_canonical_body(proposal).map_err(|_| PairingControlError::InvalidPayload)?,
            )
            .map_err(|_| PairingControlError::InvalidPayload)?,
        })
    }

    pub fn decode_authorization_proposal_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<PairingAuthorizationProposal, PairingControlError> {
        if self.control_kind != PairingCarrierKind::AUTHORIZATION_PROPOSAL {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let proposal =
            decode_canonical_body::<PairingAuthorizationProposal>(self.payload.as_slice())
                .map_err(|_| PairingControlError::InvalidPayload)?;
        proposal
            .validate_for_transcript(transcript)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Ok(proposal)
    }

    pub fn from_bootstrap_envelope(
        transcript: &PairingPreAuthorizationTranscript,
        envelope: &PairingBootstrapEnvelope,
    ) -> Result<Self, PairingControlError> {
        validate_bootstrap_envelope_for_transcript(transcript, envelope)?;
        Self::from_payload(PairingCarrierKind::BOOTSTRAP_ENVELOPE, transcript, envelope)
    }

    pub fn decode_bootstrap_envelope_for(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<PairingBootstrapEnvelope, PairingControlError> {
        if self.control_kind != PairingCarrierKind::BOOTSTRAP_ENVELOPE {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let envelope = decode_canonical_body::<PairingBootstrapEnvelope>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        validate_bootstrap_envelope_for_transcript(transcript, &envelope)?;
        Ok(envelope)
    }

    pub fn from_account_governance_request_for_bootstrap(
        transcript: &PairingPreAuthorizationTranscript,
        envelope: &PairingBootstrapEnvelope,
        bundle: &PairingBootstrapBundle,
        request: &AccountGovernanceRequest,
    ) -> Result<Self, PairingControlError> {
        validate_governance_request_for_bootstrap(transcript, envelope, bundle, request)?;
        Self::from_payload(
            PairingCarrierKind::ACCOUNT_GOVERNANCE_REQUEST,
            transcript,
            request,
        )
    }

    pub fn decode_account_governance_request_for_bootstrap(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        envelope: &PairingBootstrapEnvelope,
        bundle: &PairingBootstrapBundle,
    ) -> Result<AccountGovernanceRequest, PairingControlError> {
        if self.control_kind != PairingCarrierKind::ACCOUNT_GOVERNANCE_REQUEST {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let request = decode_canonical_body(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        validate_governance_request_for_bootstrap(transcript, envelope, bundle, &request)?;
        Ok(request)
    }

    pub fn from_account_governance_page_for_request(
        transcript: &PairingPreAuthorizationTranscript,
        request: &AccountGovernanceRequest,
        page: &AccountGovernancePage,
    ) -> Result<Self, PairingControlError> {
        page.validate_for_request(request)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(
            PairingCarrierKind::ACCOUNT_GOVERNANCE_PAGE,
            transcript,
            page,
        )
    }

    pub fn decode_account_governance_page_for_request(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        request: &AccountGovernanceRequest,
    ) -> Result<AccountGovernancePage, PairingControlError> {
        if self.control_kind != PairingCarrierKind::ACCOUNT_GOVERNANCE_PAGE {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        let page = decode_canonical_body::<AccountGovernancePage>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        page.validate_for_request(request)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Ok(page)
    }

    pub fn from_bootstrap_confirmation_for_envelope(
        transcript: &PairingPreAuthorizationTranscript,
        envelope: &PairingBootstrapEnvelope,
        confirmation: &PairingBootstrapConfirmation,
    ) -> Result<Self, PairingControlError> {
        validate_bootstrap_envelope_for_transcript(transcript, envelope)?;
        if confirmation.session_id != transcript.offer.session_id
            || confirmation.authorization_operation_id != envelope.authorization_operation_id
            || confirmation.bootstrap_hash != envelope.bootstrap_hash
        {
            return Err(PairingControlError::InvalidPayload);
        }
        Self::from_payload(
            PairingCarrierKind::BOOTSTRAP_CONFIRMATION,
            transcript,
            confirmation,
        )
    }

    pub fn decode_bootstrap_confirmation_for_envelope(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        envelope: &PairingBootstrapEnvelope,
    ) -> Result<PairingBootstrapConfirmation, PairingControlError> {
        if self.control_kind != PairingCarrierKind::BOOTSTRAP_CONFIRMATION {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(transcript)?;
        validate_bootstrap_envelope_for_transcript(transcript, envelope)?;
        let confirmation =
            decode_canonical_body::<PairingBootstrapConfirmation>(self.payload.as_slice())
                .map_err(|_| PairingControlError::InvalidPayload)?;
        if confirmation.session_id != transcript.offer.session_id
            || confirmation.authorization_operation_id != envelope.authorization_operation_id
            || confirmation.bootstrap_hash != envelope.bootstrap_hash
        {
            return Err(PairingControlError::InvalidPayload);
        }
        Ok(confirmation)
    }

    pub fn from_recovery_request(
        request: &PairingRecoveryRequest,
    ) -> Result<Self, PairingControlError> {
        request
            .validate_shape()
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(
            PairingCarrierKind::RECOVERY_REQUEST,
            &request.unsigned.transcript,
            request,
        )
    }

    pub fn decode_recovery_request(&self) -> Result<PairingRecoveryRequest, PairingControlError> {
        if self.control_kind != PairingCarrierKind::RECOVERY_REQUEST {
            return Err(PairingControlError::UnexpectedKind);
        }
        let request = decode_canonical_body::<PairingRecoveryRequest>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        request
            .validate_shape()
            .map_err(|_| PairingControlError::InvalidPayload)?;
        self.validate_transcript_envelope(&request.unsigned.transcript)?;
        Ok(request)
    }

    pub fn from_recovery_bootstrap(
        request: &PairingRecoveryRequest,
        bootstrap: &PairingRecoveryBootstrap,
    ) -> Result<Self, PairingControlError> {
        bootstrap
            .validate_for_request(request)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(
            PairingCarrierKind::RECOVERY_BOOTSTRAP,
            &request.unsigned.transcript,
            bootstrap,
        )
    }

    pub fn decode_recovery_bootstrap_for(
        &self,
        request: &PairingRecoveryRequest,
    ) -> Result<PairingRecoveryBootstrap, PairingControlError> {
        if self.control_kind != PairingCarrierKind::RECOVERY_BOOTSTRAP {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(&request.unsigned.transcript)?;
        let bootstrap = decode_canonical_body::<PairingRecoveryBootstrap>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        bootstrap
            .validate_for_request(request)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Ok(bootstrap)
    }

    pub fn from_account_governance_request_for_recovery(
        recovery_request: &PairingRecoveryRequest,
        bootstrap: &PairingRecoveryBootstrap,
        bundle: &PairingBootstrapBundle,
        request: &AccountGovernanceRequest,
    ) -> Result<Self, PairingControlError> {
        validate_governance_request_for_recovery(recovery_request, bootstrap, bundle, request)?;
        Self::from_payload(
            PairingCarrierKind::ACCOUNT_GOVERNANCE_REQUEST,
            &recovery_request.unsigned.transcript,
            request,
        )
    }

    pub fn decode_account_governance_request_for_recovery(
        &self,
        recovery_request: &PairingRecoveryRequest,
        bootstrap: &PairingRecoveryBootstrap,
        bundle: &PairingBootstrapBundle,
    ) -> Result<AccountGovernanceRequest, PairingControlError> {
        if self.control_kind != PairingCarrierKind::ACCOUNT_GOVERNANCE_REQUEST {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(&recovery_request.unsigned.transcript)?;
        let request = decode_canonical_body(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        validate_governance_request_for_recovery(recovery_request, bootstrap, bundle, &request)?;
        Ok(request)
    }

    pub fn from_recovery_installed(
        request: &PairingRecoveryRequest,
        bootstrap: &PairingRecoveryBootstrap,
        installed: &PairingRecoveryInstalled,
    ) -> Result<Self, PairingControlError> {
        bootstrap
            .validate_for_request(request)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        installed
            .validate_for_bootstrap(bootstrap)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Self::from_payload(
            PairingCarrierKind::RECOVERY_INSTALLED,
            &request.unsigned.transcript,
            installed,
        )
    }

    pub fn decode_recovery_installed_for(
        &self,
        request: &PairingRecoveryRequest,
        bootstrap: &PairingRecoveryBootstrap,
    ) -> Result<PairingRecoveryInstalled, PairingControlError> {
        if self.control_kind != PairingCarrierKind::RECOVERY_INSTALLED {
            return Err(PairingControlError::UnexpectedKind);
        }
        self.validate_transcript_envelope(&request.unsigned.transcript)?;
        bootstrap
            .validate_for_request(request)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        let installed = decode_canonical_body::<PairingRecoveryInstalled>(self.payload.as_slice())
            .map_err(|_| PairingControlError::InvalidPayload)?;
        installed
            .validate_for_bootstrap(bootstrap)
            .map_err(|_| PairingControlError::InvalidPayload)?;
        Ok(installed)
    }

    fn from_payload<T: CanonicalBody>(
        control_kind: PairingCarrierKind,
        transcript: &PairingPreAuthorizationTranscript,
        payload: &T,
    ) -> Result<Self, PairingControlError> {
        Ok(Self {
            version: WireVersion::new(),
            control_kind,
            session_id: transcript.offer.session_id,
            expires_at_ms: transcript.offer.expires_at_ms,
            schema_version: 1,
            payload: ControlPayload::new(
                encode_canonical_body(payload).map_err(|_| PairingControlError::InvalidPayload)?,
            )
            .map_err(|_| PairingControlError::InvalidPayload)?,
        })
    }

    fn validate_transcript_envelope(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingControlError> {
        if self.session_id != transcript.offer.session_id {
            return Err(PairingControlError::SessionMismatch);
        }
        if self.expires_at_ms != transcript.offer.expires_at_ms {
            return Err(PairingControlError::ExpiryMismatch);
        }
        Ok(())
    }

    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1 {
            return Err(ControlShapeError::InvalidPairingSchema);
        }
        if self.expires_at_ms == 0 {
            return Err(ControlShapeError::ZeroPairingExpiry);
        }
        if self.payload.is_empty() {
            return Err(ControlShapeError::EmptyPairingPayload);
        }
        Ok(())
    }
}

fn validate_manifest_authority_page_for_transcript(
    transcript: &PairingPreAuthorizationTranscript,
    page: &ManifestAuthorityPage,
) -> Result<(), PairingControlError> {
    transcript
        .validate_shape()
        .map_err(|_| PairingControlError::InvalidPayload)?;
    page.validate_shape()
        .map_err(|_| PairingControlError::InvalidPayload)?;
    let binding = &transcript.challenge.manifest_authority.binding;
    if page.binding_id != binding.binding_id || page.commitment != binding.unsigned.commitment {
        return Err(PairingControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_governance_request_for_bootstrap(
    transcript: &PairingPreAuthorizationTranscript,
    envelope: &PairingBootstrapEnvelope,
    bundle: &PairingBootstrapBundle,
    request: &AccountGovernanceRequest,
) -> Result<(), PairingControlError> {
    validate_bootstrap_envelope_for_transcript(transcript, envelope)?;
    bundle
        .validate_for_transcript(transcript)
        .map_err(|_| PairingControlError::InvalidPayload)?;
    let bootstrap_hash =
        derive_pairing_bootstrap_hash(bundle).map_err(|_| PairingControlError::InvalidPayload)?;
    if envelope.authorization_operation_id != bundle.authorization_operation_id
        || envelope.bootstrap_hash != bootstrap_hash
    {
        return Err(PairingControlError::InvalidPayload);
    }
    request
        .validate_shape()
        .map_err(|_| PairingControlError::InvalidPayload)?;
    let unsigned = &request.unsigned;
    if unsigned.account_id != transcript.challenge.requested_account_id
        || unsigned.target_manifest_id != bundle.manifest.manifest_id
        || unsigned.target_heads.as_slice() != bundle.catch_up.governance_heads.as_slice()
        || unsigned.limit != bundle.catch_up.governance_page_records
        || unsigned.bootstrap_hash != envelope.bootstrap_hash
        || unsigned.requester_device_id != transcript.offer.initiator_device_id
        || unsigned.requester_device_generation != transcript.offer.proposed_device_generation
        || unsigned.initiator_endpoint_id != transcript.offer.initiator_endpoint_id
        || unsigned.responder_endpoint_id != transcript.challenge.approver_endpoint_id
    {
        return Err(PairingControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_governance_request_for_recovery(
    recovery_request: &PairingRecoveryRequest,
    bootstrap: &PairingRecoveryBootstrap,
    bundle: &PairingBootstrapBundle,
    request: &AccountGovernanceRequest,
) -> Result<(), PairingControlError> {
    recovery_request
        .validate_shape()
        .map_err(|_| PairingControlError::InvalidPayload)?;
    bootstrap
        .validate_for_request(recovery_request)
        .map_err(|_| PairingControlError::InvalidPayload)?;
    bundle
        .validate_for_recovery(
            &recovery_request.unsigned.transcript,
            &recovery_request.unsigned.authorization_proposal,
            recovery_request.unsigned.source,
            recovery_request.unsigned.source_endpoint_id,
        )
        .map_err(|_| PairingControlError::InvalidPayload)?;
    let metadata = &bootstrap.unsigned.metadata;
    let bootstrap_hash =
        derive_pairing_bootstrap_hash(bundle).map_err(|_| PairingControlError::InvalidPayload)?;
    if metadata.authorization_operation_id != bundle.authorization_operation_id
        || metadata.bootstrap_hash != bootstrap_hash
    {
        return Err(PairingControlError::InvalidPayload);
    }
    request
        .validate_shape()
        .map_err(|_| PairingControlError::InvalidPayload)?;
    let unsigned = &request.unsigned;
    if unsigned.account_id != recovery_request.unsigned.requester.account_id
        || unsigned.target_manifest_id != bundle.manifest.manifest_id
        || unsigned.target_heads.as_slice() != bundle.catch_up.governance_heads.as_slice()
        || unsigned.limit != bundle.catch_up.governance_page_records
        || unsigned.bootstrap_hash != metadata.bootstrap_hash
        || unsigned.requester_device_id != recovery_request.unsigned.requester.device_id
        || unsigned.requester_device_generation
            != recovery_request.unsigned.requester.device_generation
        || unsigned.initiator_endpoint_id != recovery_request.unsigned.requester_endpoint_id
        || unsigned.responder_endpoint_id != recovery_request.unsigned.source_endpoint_id
    {
        return Err(PairingControlError::InvalidPayload);
    }
    Ok(())
}

fn validate_bootstrap_envelope_for_transcript(
    transcript: &PairingPreAuthorizationTranscript,
    envelope: &PairingBootstrapEnvelope,
) -> Result<(), PairingControlError> {
    envelope
        .validate_shape()
        .map_err(|_| PairingControlError::InvalidPayload)?;
    let digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| PairingControlError::InvalidPayload)?;
    if envelope.session_id != transcript.offer.session_id || envelope.transcript_digest != digest {
        return Err(PairingControlError::InvalidPayload);
    }
    Ok(())
}

impl MailboxCommand {
    pub fn from_record(record: &MailboxRecord) -> Result<Self, MailboxError> {
        Ok(Self {
            version: WireVersion::new(),
            command_kind: MailboxCommandCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: MailboxCommandPayload::new(encode_canonical_body(record)?)?,
        })
    }

    pub fn decode_record(&self) -> Result<MailboxRecord, MailboxError> {
        if self.schema_version != 1 {
            return Err(MailboxError::UnexpectedRecord);
        }
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1 {
            return Err(ControlShapeError::InvalidMailboxSchema);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlShapeError {
    #[error("pairing carrier schema version must be exactly one")]
    InvalidPairingSchema,
    #[error("mailbox carrier schema version must be exactly one")]
    InvalidMailboxSchema,
    #[error("pairing expiry must be nonzero")]
    ZeroPairingExpiry,
    #[error("pairing carrier payload must not be empty")]
    EmptyPairingPayload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingControlError {
    #[error("pairing carrier contains an invalid payload")]
    InvalidPayload,
    #[error("pairing carrier kind is not valid for this exchange step")]
    UnexpectedKind,
    #[error("pairing carrier session does not match the transcript")]
    SessionMismatch,
    #[error("pairing carrier expiry does not match the transcript")]
    ExpiryMismatch,
    #[error("pairing completion does not acknowledge the exact initiator confirmation")]
    ConfirmationDigestMismatch,
}

macro_rules! canonical_control_body {
    ($type:ty, $name:literal, $max:expr, $message_type:expr, $validator:path) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                $validator(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }

        impl WireBody for $type {
            const MESSAGE_TYPE: MessageType = $message_type;
        }
    };
}

canonical_control_body!(
    PairingBody,
    "pairing-body-v1",
    DEVICE_SYNC_CONTROL_BODY_BYTES,
    MessageType::Pairing,
    PairingBody::validate_shape
);
canonical_control_body!(
    MailboxCommand,
    "mailbox-command-v1",
    MAILBOX_COMMAND_BODY_BYTES,
    MessageType::MailboxCommand,
    MailboxCommand::validate_shape
);
