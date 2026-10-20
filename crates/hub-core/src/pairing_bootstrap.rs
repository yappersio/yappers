//! Bounded root-free pairing bootstrap bodies.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceRefs, ScopeIdBody, derive_scope_id,
    },
    ids::{DeviceId, DocumentId, GovernanceOpId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::{
        PAIRING_BOOTSTRAP_BUNDLE_BYTES, PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS,
        PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES, PAIRING_BOOTSTRAP_CONFIRMATION_BYTES,
        PAIRING_BOOTSTRAP_ENVELOPE_BYTES, PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS,
        SYNC_OFFER_DOCUMENTS,
    },
    manifest::{DeviceManifest, DeviceRouteEnvelope, DirectAddresses, RelayUrls},
    pairing::{
        PairingAuthorizationProposal, PairingPreAuthorizationTranscript,
        derive_pairing_transcript_digest,
    },
    pairing_recovery::PairingRecoveryDeviceSelector,
    wire::{
        FriendSubmissionSecret, HpkeEncapsulation, PairingConfirmationCiphertext,
        PairingTranscriptDigest, WireVersion,
    },
};

pub type PairingBootstrapDocuments = BoundedVec<PairingBootstrapDocumentHint, SYNC_OFFER_DOCUMENTS>;
pub type PairingBootstrapCiphertext = BoundedBytes<PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapHash([u8; 32]);

impl PairingBootstrapHash {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapDocumentHint {
    pub document_id: DocumentId,
    pub document: SyncDocumentDescriptor,
    pub heads: SyncHeads,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapCatchUpPlan {
    pub governance_heads: GovernanceRefs,
    pub governance_page_records: u16,
    pub document_catalog_page_records: u16,
    pub require_complete_governance: bool,
    pub require_complete_document_catalog: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapAccountRoute {
    pub rotation_epoch: u32,
    pub mailbox_service_endpoint_id: IrohEndpointId,
    pub mailbox_service_direct_addresses: DirectAddresses,
    pub mailbox_service_relay_urls: RelayUrls,
    pub mailbox_inbox_id: MailboxInboxId,
    pub friend_submission_secret: FriendSubmissionSecret,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapBundle {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub authorization_operation_id: GovernanceOpId,
    pub authorization_operation: GovernanceEnvelope,
    pub manifest: DeviceManifest,
    pub source_device_id: DeviceId,
    pub source_device_generation: u32,
    pub source_endpoint_id: IrohEndpointId,
    pub source_route: Option<DeviceRouteEnvelope>,
    pub account_route: Option<PairingBootstrapAccountRoute>,
    pub catch_up: PairingBootstrapCatchUpPlan,
    pub document_hints: PairingBootstrapDocuments,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapEnvelope {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub authorization_operation_id: GovernanceOpId,
    pub bootstrap_hash: PairingBootstrapHash,
    pub encapsulation: HpkeEncapsulation,
    pub ciphertext: PairingBootstrapCiphertext,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapConfirmation {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub authorization_operation_id: GovernanceOpId,
    /// Exact delivered bundle, bound by this connection's PSK/exporter proof.
    /// The activation separately commits to the bootstrap already installed durably.
    pub bootstrap_hash: PairingBootstrapHash,
    pub encapsulation: HpkeEncapsulation,
    pub ciphertext: PairingConfirmationCiphertext,
    pub activation: GovernanceEnvelope,
    pub ext: crate::codec::OpaqueExtensions,
}

impl PairingBootstrapDocumentHint {
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        if self
            .document
            .derive_document_id()
            .map_err(|_| PairingBootstrapShapeError::InvalidDocument)?
            != self.document_id
            || self
                .heads
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(PairingBootstrapShapeError::InvalidDocument);
        }
        Ok(())
    }
}

impl PairingBootstrapBundle {
    /// The bootstrap target may be pending. Only the serving source must be
    /// active; complete governance admission later proves this selected root op.
    pub fn authorized_target(&self) -> Result<DeviceAuthorizedPayload, PairingBootstrapShapeError> {
        crate::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
            self.authorization_operation
                .unsigned
                .id_body
                .action_payload
                .as_slice(),
        )
        .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)
    }
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        validate_public_binding(
            self.session_id,
            self.transcript_digest,
            self.authorization_operation_id,
        )?;
        self.authorization_operation
            .validate_integrity()
            .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)?;
        self.manifest
            .validate_integrity()
            .map_err(|_| PairingBootstrapShapeError::InvalidManifest)?;
        if self.authorization_operation.unsigned.governance_op_id != self.authorization_operation_id
            || self.authorization_operation.unsigned.id_body.account_id
                != self.manifest.id_body.account_id
            || self.authorization_operation.unsigned.id_body.action_kind
                != crate::wire::GovernanceActionKind::AUTHORIZE
        {
            return Err(PairingBootstrapShapeError::InvalidAuthorization);
        }
        let source = self
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == self.source_device_id
                    && entry.device_generation == self.source_device_generation
            })
            .ok_or(PairingBootstrapShapeError::InvalidSourceBinding)?;
        if self.source_device_id.as_bytes() == &[0; 32]
            || self.source_device_generation == 0
            || self.source_endpoint_id.as_bytes() == &[0; 32]
            || self.source_endpoint_id != source.iroh_endpoint_id
        {
            return Err(PairingBootstrapShapeError::InvalidSourceBinding);
        }
        if self.catch_up.governance_heads != self.manifest.id_body.governance_heads
            || self.catch_up.governance_page_records == 0
            || usize::from(self.catch_up.governance_page_records)
                > PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS
            || self.catch_up.document_catalog_page_records == 0
            || usize::from(self.catch_up.document_catalog_page_records)
                > PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS
            || !self.catch_up.require_complete_governance
            || !self.catch_up.require_complete_document_catalog
        {
            return Err(PairingBootstrapShapeError::InvalidCatchUpPlan);
        }
        if self.account_route.as_ref().is_some_and(|route| {
            route.rotation_epoch == 0
                || route.mailbox_inbox_id != self.manifest.id_body.mailbox_inbox_id
                || !strictly_sorted_unique(&route.mailbox_service_direct_addresses)
                || !strictly_sorted_unique(&route.mailbox_service_relay_urls)
        }) {
            return Err(PairingBootstrapShapeError::InvalidAccountRoute);
        }
        if self
            .document_hints
            .as_slice()
            .windows(2)
            .any(|pair| pair[0].document_id >= pair[1].document_id)
        {
            return Err(PairingBootstrapShapeError::DocumentsNotSortedUnique);
        }
        for document in self.document_hints.as_slice() {
            document.validate_shape()?;
            let account = self.manifest.id_body.account_id;
            let account_scope = derive_scope_id(&ScopeIdBody::account(account))
                .map_err(|_| PairingBootstrapShapeError::DocumentAccountMismatch)?;
            let matches = document
                .document
                .account
                .as_ref()
                .is_some_and(|body| body.scope_id == account_scope)
                || document
                    .document
                    .relationship
                    .as_ref()
                    .is_some_and(|body| body.owner_account == account);
            if !matches {
                return Err(PairingBootstrapShapeError::DocumentAccountMismatch);
            }
        }
        Ok(())
    }

    /// Current peer/new-install admission; persisted signed artifact shape is
    /// validated independently by validate_shape and complete authority evidence.
    pub fn validate_pairing_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        self.validate_shape()?;
        if self
            .authorization_operation
            .unsigned
            .id_body
            .action_schema_version
            != 2
        {
            return Err(PairingBootstrapShapeError::InvalidAuthorization);
        }
        Ok(())
    }

    pub fn validate_for_transcript(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingBootstrapShapeError> {
        self.validate_pairing_shape()?;
        self.validate_transcript_target(transcript)?;
        if self.source_device_id != transcript.challenge.approver_device_id
            || self.source_device_generation != transcript.challenge.approver_device_generation
            || self.source_endpoint_id != transcript.challenge.approver_endpoint_id
        {
            return Err(PairingBootstrapShapeError::InvalidSourceBinding);
        }
        Ok(())
    }

    pub fn validate_for_recovery(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        proposal: &PairingAuthorizationProposal,
        source: PairingRecoveryDeviceSelector,
        source_endpoint_id: IrohEndpointId,
    ) -> Result<(), PairingBootstrapShapeError> {
        self.validate_pairing_shape()?;
        proposal
            .validate_for_transcript(transcript)
            .map_err(|_| PairingBootstrapShapeError::TargetDeviceMismatch)?;
        self.validate_transcript_target(transcript)?;
        if source.account_id != self.manifest.id_body.account_id
            || self.source_device_id != source.device_id
            || self.source_device_generation != source.device_generation
            || self.source_endpoint_id != source_endpoint_id
        {
            return Err(PairingBootstrapShapeError::InvalidSourceBinding);
        }
        let target = self.authorized_target()?;
        if target.signing_public_key != proposal.signing_public_key
            || target.encryption_public_key != proposal.encryption_public_key
            || target.iroh_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
        {
            return Err(PairingBootstrapShapeError::TargetDeviceMismatch);
        }
        Ok(())
    }

    fn validate_transcript_target(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingBootstrapShapeError> {
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingBootstrapShapeError::TranscriptMismatch)?;
        if self.session_id != transcript.offer.session_id || self.transcript_digest != digest {
            return Err(PairingBootstrapShapeError::TranscriptMismatch);
        }
        let target = self.authorized_target()?;
        let payload = crate::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
            self.authorization_operation
                .unsigned
                .id_body
                .action_payload
                .as_slice(),
        )
        .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)?;
        if self.manifest.id_body.account_id != transcript.challenge.requested_account_id
            || target.device_id != transcript.offer.initiator_device_id
            || target.device_generation != transcript.offer.proposed_device_generation
            || target.signing_public_key != transcript.offer.signing_public_key
            || target.encryption_public_key != transcript.offer.encryption_public_key
            || target.iroh_endpoint_id != transcript.offer.initiator_endpoint_id
            || payload.device_id != target.device_id
            || payload.device_generation != target.device_generation
            || payload.signing_public_key != target.signing_public_key
            || payload.encryption_public_key != target.encryption_public_key
            || payload.iroh_endpoint_id != target.iroh_endpoint_id
            || payload.mailbox_inbox_id != self.manifest.id_body.mailbox_inbox_id
        {
            return Err(PairingBootstrapShapeError::TargetDeviceMismatch);
        }
        Ok(())
    }
}

impl PairingBootstrapBundle {
    pub fn validate_source_route_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        if let Some(route) = &self.source_route {
            route
                .validate_shape()
                .map_err(|_| PairingBootstrapShapeError::InvalidSourceRoute)?;
            if route.unsigned.account_id != self.manifest.id_body.account_id
                || route.unsigned.device_id != self.source_device_id
                || route.unsigned.device_generation != self.source_device_generation
            {
                return Err(PairingBootstrapShapeError::InvalidSourceRoute);
            }
        }
        Ok(())
    }
}

impl PairingBootstrapEnvelope {
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        validate_public_binding(
            self.session_id,
            self.transcript_digest,
            self.authorization_operation_id,
        )?;
        if all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.encapsulation.as_bytes())
            || self.ciphertext.is_empty()
        {
            return Err(PairingBootstrapShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

impl PairingBootstrapConfirmation {
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        if all_zero(self.session_id.as_bytes())
            || all_zero(self.authorization_operation_id.as_bytes())
            || all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.encapsulation.as_bytes())
            || all_zero(self.ciphertext.as_bytes())
        {
            return Err(PairingBootstrapShapeError::InvalidCiphertext);
        }
        {
            let activation = &self.activation;
            activation
                .validate_integrity()
                .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)?;
            let payload = crate::codec::decode_canonical_body::<
                crate::governance::DeviceActivatedPayload,
            >(activation.unsigned.id_body.action_payload.as_slice())
            .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)?;
            if payload.authorization_op_id != self.authorization_operation_id {
                return Err(PairingBootstrapShapeError::InvalidAuthorization);
            }
        }
        Ok(())
    }
}

pub fn derive_pairing_bootstrap_hash(
    bundle: &PairingBootstrapBundle,
) -> Result<PairingBootstrapHash, crate::codec::CanonicalWireError> {
    let canonical = encode_canonical_body(bundle)?;
    Ok(PairingBootstrapHash::from_bytes(blake3::derive_key(
        "hub.pairing-bootstrap-hash.v1",
        &canonical,
    )))
}

fn validate_public_binding(
    session_id: PairingSessionId,
    transcript_digest: PairingTranscriptDigest,
    operation_id: GovernanceOpId,
) -> Result<(), PairingBootstrapShapeError> {
    if all_zero(session_id.as_bytes())
        || all_zero(transcript_digest.as_bytes())
        || all_zero(operation_id.as_bytes())
    {
        return Err(PairingBootstrapShapeError::InvalidPublicBinding);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl std::fmt::Debug for PairingBootstrapBundle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingBootstrapBundle")
            .field("document_hint_count", &self.document_hints.len())
            .field("manifest_id", &self.manifest.manifest_id)
            .finish_non_exhaustive()
    }
}

macro_rules! redacted_debug {
    ($type:ty, $name:literal) => {
        impl std::fmt::Debug for $type {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(concat!($name, "([REDACTED])"))
            }
        }
    };
}
redacted_debug!(PairingBootstrapEnvelope, "PairingBootstrapEnvelope");
redacted_debug!(PairingBootstrapConfirmation, "PairingBootstrapConfirmation");

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingBootstrapShapeError {
    #[error("pairing bootstrap public binding is invalid")]
    InvalidPublicBinding,
    #[error("pairing bootstrap authorization operation is invalid")]
    InvalidAuthorization,
    #[error("pairing bootstrap manifest is invalid")]
    InvalidManifest,
    #[error("pairing bootstrap stable source selector or EndpointId is invalid")]
    InvalidSourceBinding,
    #[error("pairing bootstrap source route is invalid")]
    InvalidSourceRoute,
    #[error("pairing bootstrap document hint is invalid")]
    InvalidDocument,
    #[error("pairing bootstrap document hints must be sorted and unique")]
    DocumentsNotSortedUnique,
    #[error("pairing bootstrap document belongs to another account")]
    DocumentAccountMismatch,
    #[error("pairing bootstrap catch-up plan is incomplete or out of bounds")]
    InvalidCatchUpPlan,
    #[error("pairing bootstrap account mailbox route is invalid")]
    InvalidAccountRoute,
    #[error("pairing bootstrap transcript does not match")]
    TranscriptMismatch,
    #[error("pairing bootstrap target device is absent")]
    TargetDeviceMissing,
    #[error("pairing bootstrap target device does not match transcript")]
    TargetDeviceMismatch,
    #[error("pairing bootstrap ciphertext is invalid")]
    InvalidCiphertext,
}

fn strictly_sorted_unique<T, const N: usize>(values: &BoundedVec<T, N>) -> bool
where
    T: AsRef<str>,
{
    values
        .as_slice()
        .windows(2)
        .all(|pair| pair[0].as_ref() < pair[1].as_ref())
}

canonical_body!(
    PairingBootstrapBundle,
    "pairing-bootstrap-bundle-v1",
    PAIRING_BOOTSTRAP_BUNDLE_BYTES,
    PairingBootstrapBundle::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PairingBootstrapBundle| {
crate::codec::validate_nested_body(&value.authorization_operation)?;
if let Some(nested_0) = &value.source_route {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    PairingBootstrapEnvelope,
    "pairing-bootstrap-envelope-v1",
    PAIRING_BOOTSTRAP_ENVELOPE_BYTES,
    PairingBootstrapEnvelope::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    PairingBootstrapConfirmation,
    "pairing-bootstrap-confirmation-v1",
    PAIRING_BOOTSTRAP_CONFIRMATION_BYTES,
    PairingBootstrapConfirmation::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PairingBootstrapConfirmation| crate::codec::validate_nested_body(&value.activation)
);
