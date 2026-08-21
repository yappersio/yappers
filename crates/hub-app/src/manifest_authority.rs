use hub_core::{
    bounded::LimitError,
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{
        AccountId, CatalogRequestId, DeviceId, GovernanceOpId, PairingSessionId,
        PeerGovernanceRequestId, RoomJoinSessionAuthoritySubjectId, RoomSessionAuthoritySubjectId,
        RoomSiblingAuthoritySubjectId, SpaceBlobPreflightAuthoritySubjectId,
    },
    limits::MANIFEST_PROOF_OPERATIONS,
    mailbox::MailboxMutationAuthority,
    manifest::{
        ActiveDeviceEntry, DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthorityPage, ManifestAuthorityShapeError, ManifestAuthoritySubject,
        derive_receipt_authority_subject_id, paginate_manifest_authority_pages,
    },
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactSubject, CurrentCarriageProofUnsigned,
        prepare_packet_authority as prepare_core_packet_authority,
        prepare_receipt_authority as prepare_core_receipt_authority,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, verify_packet_signature, verify_receipt_for_manifest};
use hub_viewbase::{
    CompleteGovernance, HistoricalPacketAuthorError, ManifestCatalog, TrustedHistoricalManifest,
    evaluate_historical_packet_author, validate_complete_governance,
};
use std::sync::Arc;

use crate::{AccountRebuildError, HubApp, rebuild::load_governance};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentManifestAuthority {
    manifest: DeviceManifest,
    operations: Arc<[RootGovernanceEnvelope]>,
    governance: Arc<CompleteGovernance>,
    catalog: Arc<ManifestCatalog>,
    commitment: ManifestAuthorityCommitment,
    inline_manifest_proof: Option<ManifestProofBytes>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestAuthorityExchange {
    pub carrier: ManifestAuthorityCarrier,
    pub pages: Vec<ManifestAuthorityPage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalManifestAuthority {
    Inline(ManifestProofBytes),
    Current(Box<CurrentManifestAuthority>),
}

#[derive(Clone, Debug)]
pub struct PacketRetryAuthorship {
    historical: TrustedHistoricalManifest,
    author_device_id: DeviceId,
    author_device_generation: u32,
}

#[derive(Clone, Debug)]
pub struct PacketRetryCurrentAdmission {
    current: Arc<CurrentManifestAuthority>,
    author_device_id: DeviceId,
    author_device_generation: u32,
}

#[derive(Clone, Debug)]
pub struct PacketRetryAuthority {
    envelope: Arc<PacketEnvelope>,
    authorship: PacketRetryAuthorship,
    current_admission: PacketRetryCurrentAdmission,
}

#[derive(Debug)]
pub struct PreparedPacketAuthority {
    pub carrier: ArtifactAuthorityCarrier,
    pub page_plan: ArtifactAuthorityPagePlan,
    authority: PacketRetryAuthority,
}

#[derive(Debug)]
pub struct PreparedReceiptAuthority {
    pub carrier: ArtifactAuthorityCarrier,
    pub page_plan: ArtifactAuthorityPagePlan,
    receipt: Arc<Receipt>,
    historical: TrustedHistoricalManifest,
    current: Arc<CurrentManifestAuthority>,
}

#[derive(Debug)]
pub struct PreparedMailboxMutationAuthority {
    pub authority: MailboxMutationAuthority,
    pub page_plan: ArtifactAuthorityPagePlan,
}

impl PacketRetryAuthorship {
    #[must_use]
    pub const fn historical(&self) -> &TrustedHistoricalManifest {
        &self.historical
    }

    #[must_use]
    pub fn author_entry(&self) -> &ActiveDeviceEntry {
        active_entry(
            self.historical.manifest(),
            self.author_device_id,
            self.author_device_generation,
        )
        .expect("validated packet author remains in historical manifest")
    }
}

impl PacketRetryCurrentAdmission {
    #[must_use]
    pub fn authority(&self) -> &CurrentManifestAuthority {
        &self.current
    }

    #[must_use]
    pub fn governance_frontier(&self) -> &[GovernanceOpId] {
        &self.current.governance().reduction().governance_heads
    }

    #[must_use]
    pub fn author_entry(&self) -> &ActiveDeviceEntry {
        active_entry(
            self.current.manifest(),
            self.author_device_id,
            self.author_device_generation,
        )
        .expect("compatible packet author remains in current manifest")
    }
}

impl PacketRetryAuthority {
    #[must_use]
    pub fn envelope(&self) -> &PacketEnvelope {
        &self.envelope
    }

    #[must_use]
    pub const fn authorship(&self) -> &PacketRetryAuthorship {
        &self.authorship
    }

    #[must_use]
    pub const fn current_admission(&self) -> &PacketRetryCurrentAdmission {
        &self.current_admission
    }

    pub fn prepare_authority(
        self,
        local_device: &DeviceKeyBundle,
    ) -> Result<PreparedPacketAuthority, ManifestAuthorityError> {
        let historical = historical_evidence_source(&self.authorship.historical)?;
        let current = current_carriage_source(
            &self.current_admission.current,
            local_device,
            ArtifactSubject::packet(self.envelope.packet_id),
        )?;
        let (carrier, page_plan) =
            prepare_core_packet_authority(&self.envelope, historical, Some(current))?.into_parts();
        Ok(PreparedPacketAuthority {
            carrier,
            page_plan,
            authority: self,
        })
    }
}

impl PreparedPacketAuthority {
    #[must_use]
    pub fn packet(&self) -> &PacketEnvelope {
        &self.authority.envelope
    }

    #[must_use]
    pub const fn historical(&self) -> &PacketRetryAuthorship {
        &self.authority.authorship
    }

    #[must_use]
    pub const fn current(&self) -> &PacketRetryCurrentAdmission {
        &self.authority.current_admission
    }

    pub fn prepare_mailbox_mutation_authority(
        &self,
        local_device: &DeviceKeyBundle,
    ) -> Result<PreparedMailboxMutationAuthority, ManifestAuthorityError> {
        if local_device.device_id() != self.packet().from_device
            || local_device.generation() != self.packet().from_device_generation
        {
            return Err(ManifestAuthorityError::SubjectMismatch);
        }
        prepare_current_packet_mutation(self.packet(), self.current().authority(), local_device)
    }
}

impl PreparedReceiptAuthority {
    #[must_use]
    pub fn receipt(&self) -> &Receipt {
        &self.receipt
    }

    #[must_use]
    pub const fn historical(&self) -> &TrustedHistoricalManifest {
        &self.historical
    }

    #[must_use]
    pub fn current(&self) -> &CurrentManifestAuthority {
        &self.current
    }

    pub fn prepare_mailbox_mutation_authority(
        &self,
        local_device: &DeviceKeyBundle,
    ) -> Result<PreparedMailboxMutationAuthority, ManifestAuthorityError> {
        if local_device.device_id() != self.receipt().unsigned.receiving_device
            || local_device.generation() != self.receipt().unsigned.receiving_device_generation
        {
            return Err(ManifestAuthorityError::SubjectMismatch);
        }
        prepare_current_receipt_mutation(self.receipt(), self.current(), local_device)
    }
}

impl From<ManifestProofBytes> for LocalManifestAuthority {
    fn from(proof: ManifestProofBytes) -> Self {
        Self::Inline(proof)
    }
}

impl From<CurrentManifestAuthority> for LocalManifestAuthority {
    fn from(authority: CurrentManifestAuthority) -> Self {
        Self::Current(Box::new(authority))
    }
}

impl CurrentManifestAuthority {
    pub(crate) fn from_manifest_and_operations(
        manifest: DeviceManifest,
        operations: Vec<RootGovernanceEnvelope>,
    ) -> Result<Self, ManifestAuthorityError> {
        let governance = validate_complete_governance(manifest.id_body.account_id, &operations)?;
        Self::from_validated(manifest, operations, governance)
    }

    pub(crate) fn from_validated(
        manifest: DeviceManifest,
        operations: Vec<RootGovernanceEnvelope>,
        governance: CompleteGovernance,
    ) -> Result<Self, ManifestAuthorityError> {
        Self::from_validated_shared(manifest, operations.into(), Arc::new(governance))
    }

    pub(crate) fn from_validated_shared(
        manifest: DeviceManifest,
        operations: Arc<[RootGovernanceEnvelope]>,
        governance: Arc<CompleteGovernance>,
    ) -> Result<Self, ManifestAuthorityError> {
        if governance.authority_snapshot()?.manifest() != &manifest {
            return Err(ManifestAuthorityError::GovernanceFrontierMismatch);
        }
        let mut catalog = ManifestCatalog::new();
        catalog.seed_from_complete_governance(&manifest, &operations, &governance)?;
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations)?;
        let inline_manifest_proof = inline_manifest_proof_for(&manifest, &operations)?;
        Ok(Self {
            manifest,
            operations,
            governance,
            catalog: Arc::new(catalog),
            commitment,
            inline_manifest_proof,
        })
    }

    #[must_use]
    pub const fn manifest(&self) -> &DeviceManifest {
        &self.manifest
    }

    #[must_use]
    pub const fn commitment(&self) -> &ManifestAuthorityCommitment {
        &self.commitment
    }

    #[must_use]
    pub const fn inline_manifest_proof(&self) -> Option<&ManifestProofBytes> {
        self.inline_manifest_proof.as_ref()
    }

    #[must_use]
    pub fn operations(&self) -> &[RootGovernanceEnvelope] {
        &self.operations
    }

    #[must_use]
    pub fn governance(&self) -> &CompleteGovernance {
        &self.governance
    }

    #[must_use]
    pub fn catalog(&self) -> &ManifestCatalog {
        self.catalog.as_ref()
    }

    fn evidence_source(&self) -> Result<ArtifactAuthorityEvidenceSource, ManifestAuthorityError> {
        Ok(ArtifactAuthorityEvidenceSource::new(
            self.manifest.clone(),
            self.operations.clone(),
            self.inline_manifest_proof.clone(),
        )?)
    }

    fn current_carriage_source(
        &self,
        device: &DeviceKeyBundle,
        subject: ArtifactSubject,
    ) -> Result<
        (
            hub_core::sender_authority::CurrentCarriageProof,
            ArtifactAuthorityEvidenceSource,
        ),
        ManifestAuthorityError,
    > {
        let entry = active_entry(&self.manifest, device.device_id(), device.generation())
            .ok_or(ManifestAuthorityError::DeviceInactive)?;
        if entry.signing_public_key != device.signing_key().public_key()
            || entry.encryption_public_key != device.encryption_key().public_key()
        {
            return Err(ManifestAuthorityError::DeviceKeyMismatch);
        }
        let source = self.evidence_source()?;
        let proof = device.sign_current_carriage_proof(CurrentCarriageProofUnsigned {
            version: WireVersion::new(),
            subject,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            current_authority: source.commitment().clone(),
        })?;
        Ok((proof, source))
    }

    pub fn for_packet(
        &self,
        device: &DeviceKeyBundle,
        packet: &PacketEnvelope,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        if packet.from_account != self.manifest.id_body.account_id
            || packet.sender_manifest_id != self.manifest.manifest_id
            || packet.from_device != device.device_id()
            || packet.from_device_generation != device.generation()
        {
            return Err(ManifestAuthorityError::SubjectMismatch);
        }
        self.for_subject(device, ManifestAuthoritySubject::Packet(packet.packet_id))
    }

    pub fn for_receipt(
        &self,
        device: &DeviceKeyBundle,
        receipt: &Receipt,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        let unsigned = &receipt.unsigned;
        if unsigned.receiver_account != self.manifest.id_body.account_id
            || unsigned.recipient_manifest_id != self.manifest.manifest_id
            || unsigned.receiving_device != device.device_id()
            || unsigned.receiving_device_generation != device.generation()
        {
            return Err(ManifestAuthorityError::SubjectMismatch);
        }
        self.for_subject(
            device,
            ManifestAuthoritySubject::Receipt(derive_receipt_authority_subject_id(receipt)?),
        )
    }

    pub fn for_pairing(
        &self,
        device: &DeviceKeyBundle,
        session_id: PairingSessionId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        self.for_subject(device, ManifestAuthoritySubject::Pairing(session_id))
    }

    pub fn for_catalog_request(
        &self,
        device: &DeviceKeyBundle,
        request_id: CatalogRequestId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        self.for_subject(device, ManifestAuthoritySubject::Catalog(request_id))
    }

    pub fn for_peer_governance_request(
        &self,
        device: &DeviceKeyBundle,
        request_id: PeerGovernanceRequestId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        self.for_subject(device, ManifestAuthoritySubject::PeerGovernance(request_id))
    }

    pub fn for_room_session(
        &self,
        device: &DeviceKeyBundle,
        subject_id: RoomSessionAuthoritySubjectId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        self.for_subject(device, ManifestAuthoritySubject::RoomSession(subject_id))
    }

    pub(crate) fn for_historical_room_session(
        &self,
        device: &DeviceKeyBundle,
        historical_manifest: &DeviceManifest,
        subject_id: RoomSessionAuthoritySubjectId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        let historical =
            self.validate_historical_room_session_device(device, historical_manifest)?;

        let operations = historical.operations().cloned().collect::<Vec<_>>();
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            historical.manifest(),
            &operations,
        )?;
        let inline_manifest_proof = inline_manifest_proof_for(historical.manifest(), &operations)?;
        let binding = device.sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::RoomSession(subject_id),
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            commitment,
        })?;
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding,
            inline_manifest_proof,
        };
        let pages = if carrier.requires_pages() {
            paginate_manifest_authority_pages(&carrier, &operations).map_err(
                |error| match error {
                    ManifestAuthorityShapeError::InvalidPage
                    | ManifestAuthorityShapeError::InvalidPagination => {
                        ManifestAuthorityError::Pagination
                    }
                    error => ManifestAuthorityError::Shape(error),
                },
            )?
        } else {
            Vec::new()
        };
        Ok(ManifestAuthorityExchange { carrier, pages })
    }

    pub(crate) fn validate_historical_room_session_device(
        &self,
        device: &DeviceKeyBundle,
        historical_manifest: &DeviceManifest,
    ) -> Result<TrustedHistoricalManifest, ManifestAuthorityError> {
        let current_entry = active_entry(&self.manifest, device.device_id(), device.generation())
            .ok_or(ManifestAuthorityError::DeviceInactive)?;
        if current_entry.signing_public_key != device.signing_key().public_key()
            || current_entry.encryption_public_key != device.encryption_key().public_key()
        {
            return Err(ManifestAuthorityError::DeviceKeyMismatch);
        }

        let anchor = self
            .catalog
            .trusted_manifest_anchor(self.manifest.manifest_id)?;
        let historical = self
            .catalog
            .validate_historical_manifest(historical_manifest, &anchor)?;
        let historical_entry = active_entry(
            historical.manifest(),
            device.device_id(),
            device.generation(),
        )
        .ok_or(ManifestAuthorityError::HistoricalDeviceInactive)?;
        if historical_entry.signing_public_key != current_entry.signing_public_key
            || historical_entry.encryption_public_key != current_entry.encryption_public_key
        {
            return Err(ManifestAuthorityError::HistoricalDeviceKeyMismatch);
        }
        Ok(historical)
    }

    pub(crate) fn for_room_join_session(
        &self,
        device: &DeviceKeyBundle,
        subject_id: RoomJoinSessionAuthoritySubjectId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        let mut exchange = self.for_subject(
            device,
            ManifestAuthoritySubject::RoomJoinSession(subject_id),
        )?;
        if exchange.carrier.inline_manifest_proof.take().is_some() {
            exchange.pages = paginate_manifest_authority_pages(&exchange.carrier, &self.operations)
                .map_err(|error| match error {
                    ManifestAuthorityShapeError::InvalidPage
                    | ManifestAuthorityShapeError::InvalidPagination => {
                        ManifestAuthorityError::Pagination
                    }
                    error => ManifestAuthorityError::Shape(error),
                })?;
        }
        Ok(exchange)
    }

    pub fn for_room_sibling_session(
        &self,
        device: &DeviceKeyBundle,
        subject_id: RoomSiblingAuthoritySubjectId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        self.for_subject(
            device,
            ManifestAuthoritySubject::RoomSiblingSession(subject_id),
        )
    }

    pub(crate) fn for_space_blob_preflight(
        &self,
        device: &DeviceKeyBundle,
        subject_id: SpaceBlobPreflightAuthoritySubjectId,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        self.for_subject(
            device,
            ManifestAuthoritySubject::SpaceBlobPreflight(subject_id),
        )
    }

    pub(crate) fn pages_for_carrier(
        &self,
        carrier: &ManifestAuthorityCarrier,
    ) -> Result<Vec<ManifestAuthorityPage>, ManifestAuthorityError> {
        if carrier.binding.unsigned.commitment != self.commitment {
            return Err(ManifestAuthorityError::SubjectMismatch);
        }
        if let Some(proof) = &carrier.inline_manifest_proof {
            if Some(proof) != self.inline_manifest_proof.as_ref() {
                return Err(ManifestAuthorityError::SubjectMismatch);
            }
            return Ok(Vec::new());
        }
        Ok(paginate_manifest_authority_pages(
            carrier,
            &self.operations,
        )?)
    }

    fn for_subject(
        &self,
        device: &DeviceKeyBundle,
        subject: ManifestAuthoritySubject,
    ) -> Result<ManifestAuthorityExchange, ManifestAuthorityError> {
        let entry = self
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == device.device_id()
                    && entry.device_generation == device.generation()
            })
            .ok_or(ManifestAuthorityError::DeviceInactive)?;
        if entry.signing_public_key != device.signing_key().public_key()
            || entry.encryption_public_key != device.encryption_key().public_key()
        {
            return Err(ManifestAuthorityError::DeviceKeyMismatch);
        }
        let binding = device.sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            commitment: self.commitment.clone(),
        })?;
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding,
            inline_manifest_proof: self.inline_manifest_proof.clone(),
        };
        let pages = if carrier.requires_pages() {
            paginate_manifest_authority_pages(&carrier, &self.operations).map_err(|error| {
                match error {
                    ManifestAuthorityShapeError::InvalidPage
                    | ManifestAuthorityShapeError::InvalidPagination => {
                        ManifestAuthorityError::Pagination
                    }
                    error => ManifestAuthorityError::Shape(error),
                }
            })?
        } else {
            Vec::new()
        };
        Ok(ManifestAuthorityExchange { carrier, pages })
    }
}

impl HubApp {
    pub fn prepare_packet_authority(
        &self,
        envelope: &PacketEnvelope,
        local_device: &DeviceKeyBundle,
    ) -> Result<PreparedPacketAuthority, PacketRetryAuthorityError> {
        self.packet_retry_authority(envelope, local_device)?
            .prepare_authority(local_device)
            .map_err(PacketRetryAuthorityError::ManifestAuthority)
    }

    pub fn prepare_receipt_authority(
        &self,
        receipt: &Receipt,
        local_device: &DeviceKeyBundle,
    ) -> Result<PreparedReceiptAuthority, PreparedReceiptAuthorityError> {
        let current = Arc::new(self.current_manifest_authority(receipt.unsigned.receiver_account)?);
        let historical_manifest = self
            .store()
            .manifests()
            .get_trusted(
                receipt.unsigned.receiver_account,
                receipt.unsigned.recipient_manifest_id,
            )?
            .ok_or(PreparedReceiptAuthorityError::HistoricalManifestMissing)?;
        if historical_manifest.manifest_id != receipt.unsigned.recipient_manifest_id
            || historical_manifest.id_body.account_id != receipt.unsigned.receiver_account
        {
            return Err(PreparedReceiptAuthorityError::SubjectMismatch);
        }
        let anchor = current
            .catalog()
            .trusted_manifest_anchor(current.manifest().manifest_id)?;
        let historical = current
            .catalog()
            .validate_historical_manifest(&historical_manifest, &anchor)?;
        verify_receipt_for_manifest(receipt, historical.manifest())?;
        let historical_source = historical_evidence_source(&historical)?;
        let receipt_subject = derive_receipt_authority_subject_id(receipt)
            .map_err(|_| PreparedReceiptAuthorityError::SubjectMismatch)?;
        let current_source = current_carriage_source(
            &current,
            local_device,
            ArtifactSubject::receipt(receipt_subject),
        )?;
        let (carrier, page_plan) =
            prepare_core_receipt_authority(receipt, historical_source, Some(current_source))
                .map_err(ManifestAuthorityError::from)?
                .into_parts();
        Ok(PreparedReceiptAuthority {
            carrier,
            page_plan,
            receipt: Arc::new(receipt.clone()),
            historical,
            current,
        })
    }

    pub fn packet_retry_authority(
        &self,
        envelope: &PacketEnvelope,
        local_device: &DeviceKeyBundle,
    ) -> Result<PacketRetryAuthority, PacketRetryAuthorityError> {
        self.packet_retry_authority_inner(envelope, local_device, || {})
    }

    fn packet_retry_authority_inner(
        &self,
        envelope: &PacketEnvelope,
        local_device: &DeviceKeyBundle,
        before_final_check: impl FnOnce(),
    ) -> Result<PacketRetryAuthority, PacketRetryAuthorityError> {
        envelope
            .validate_integrity()
            .map_err(|_| PacketRetryAuthorityError::InvalidEnvelope)?;
        let current = Arc::new(self.current_manifest_authority(envelope.from_account)?);
        if current.manifest().id_body.account_id != envelope.from_account {
            return Err(PacketRetryAuthorityError::SubjectMismatch);
        }
        let anchor = current
            .catalog()
            .trusted_manifest_anchor(current.manifest().manifest_id)?;
        let historical_manifest = self
            .store()
            .manifests()
            .get_trusted(envelope.from_account, envelope.sender_manifest_id)?
            .ok_or(PacketRetryAuthorityError::HistoricalManifestMissing)?;
        if historical_manifest.manifest_id != envelope.sender_manifest_id
            || historical_manifest.id_body.account_id != envelope.from_account
        {
            return Err(PacketRetryAuthorityError::SubjectMismatch);
        }
        let historical = current
            .catalog()
            .validate_historical_manifest(&historical_manifest, &anchor)?;
        evaluate_historical_packet_author(
            &historical,
            &anchor,
            envelope.from_device,
            envelope.from_device_generation,
        )?;
        let historical_entry = active_entry(
            historical.manifest(),
            envelope.from_device,
            envelope.from_device_generation,
        )
        .ok_or(HistoricalPacketAuthorError::HistoricalAuthorMissing)?;
        verify_packet_signature(historical_entry.signing_public_key, envelope)
            .map_err(|_| PacketRetryAuthorityError::InvalidPacketSignature)?;
        if local_device.device_id() != envelope.from_device
            || local_device.generation() != envelope.from_device_generation
        {
            return Err(PacketRetryAuthorityError::LocalAuthorMismatch);
        }
        if local_device.signing_key().public_key() != historical_entry.signing_public_key
            || local_device.encryption_key().public_key() != historical_entry.encryption_public_key
        {
            return Err(PacketRetryAuthorityError::LocalAuthorKeyMismatch);
        }

        let _current_entry = active_entry(
            current.manifest(),
            envelope.from_device,
            envelope.from_device_generation,
        )
        .expect("compatibility evaluation requires current author entry");
        let expected_frontier = current.governance().reduction().governance_heads.as_slice();

        before_final_check();

        if self
            .store()
            .governance()
            .persisted_frontier_token(envelope.from_account)?
            != expected_frontier
        {
            return Err(PacketRetryAuthorityError::GovernanceChangedDuringBuild);
        }

        Ok(PacketRetryAuthority {
            envelope: Arc::new(envelope.clone()),
            authorship: PacketRetryAuthorship {
                historical,
                author_device_id: envelope.from_device,
                author_device_generation: envelope.from_device_generation,
            },
            current_admission: PacketRetryCurrentAdmission {
                current,
                author_device_id: envelope.from_device,
                author_device_generation: envelope.from_device_generation,
            },
        })
    }

    pub fn current_manifest_authority(
        &self,
        account_id: AccountId,
    ) -> Result<CurrentManifestAuthority, ManifestAuthorityError> {
        let loaded = load_governance(self.store(), account_id)?;
        let governance = validate_complete_governance(account_id, &loaded.operations)?;
        let manifest = governance.authority_snapshot()?.manifest().clone();
        let authority =
            CurrentManifestAuthority::from_validated(manifest, loaded.operations, governance)?;
        if authority.governance().reduction().governance_heads != loaded.frontier {
            return Err(ManifestAuthorityError::GovernanceFrontierMismatch);
        }
        Ok(authority)
    }
}

fn active_entry(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    device_generation: u32,
) -> Option<&ActiveDeviceEntry> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
}

fn historical_evidence_source(
    historical: &TrustedHistoricalManifest,
) -> Result<ArtifactAuthorityEvidenceSource, ManifestAuthorityError> {
    Ok(ArtifactAuthorityEvidenceSource::from_closure_source(
        historical.manifest().clone(),
        historical.closure_source().clone(),
        inline_manifest_proof_for_iter(historical.manifest(), historical.operations())?,
    )?)
}

fn current_carriage_source(
    current: &CurrentManifestAuthority,
    device: &DeviceKeyBundle,
    subject: ArtifactSubject,
) -> Result<
    (
        hub_core::sender_authority::CurrentCarriageProof,
        ArtifactAuthorityEvidenceSource,
    ),
    ManifestAuthorityError,
> {
    current.current_carriage_source(device, subject)
}

fn prepare_current_packet_mutation(
    packet: &PacketEnvelope,
    current: &CurrentManifestAuthority,
    device: &DeviceKeyBundle,
) -> Result<PreparedMailboxMutationAuthority, ManifestAuthorityError> {
    let (proof, source) =
        current_carriage_source(current, device, ArtifactSubject::packet(packet.packet_id))?;
    let prepared = prepare_core_packet_authority(packet, source.clone(), Some((proof, source)))?;
    prepared_mailbox_mutation_authority(prepared.into_parts())
}

fn prepare_current_receipt_mutation(
    receipt: &Receipt,
    current: &CurrentManifestAuthority,
    device: &DeviceKeyBundle,
) -> Result<PreparedMailboxMutationAuthority, ManifestAuthorityError> {
    let subject = derive_receipt_authority_subject_id(receipt)
        .map_err(|_| ManifestAuthorityError::SubjectMismatch)?;
    let (proof, source) =
        current_carriage_source(current, device, ArtifactSubject::receipt(subject))?;
    let prepared = prepare_core_receipt_authority(receipt, source.clone(), Some((proof, source)))?;
    prepared_mailbox_mutation_authority(prepared.into_parts())
}

fn prepared_mailbox_mutation_authority(
    (carrier, page_plan): (ArtifactAuthorityCarrier, ArtifactAuthorityPagePlan),
) -> Result<PreparedMailboxMutationAuthority, ManifestAuthorityError> {
    let current = carrier
        .current
        .ok_or(ManifestAuthorityError::SubjectMismatch)?;
    if current.evidence_ref != 0 {
        return Err(ManifestAuthorityError::SubjectMismatch);
    }
    let evidence = carrier
        .evidence
        .as_slice()
        .first()
        .cloned()
        .ok_or(ManifestAuthorityError::SubjectMismatch)?;
    let authority = MailboxMutationAuthority {
        version: WireVersion::new(),
        subject: carrier.subject,
        current,
        evidence,
    };
    authority.validate_shape()?;
    Ok(PreparedMailboxMutationAuthority {
        authority,
        page_plan,
    })
}

fn inline_manifest_proof_for(
    manifest: &DeviceManifest,
    operations: &[RootGovernanceEnvelope],
) -> Result<Option<ManifestProofBytes>, ManifestAuthorityError> {
    inline_manifest_proof_for_iter(manifest, operations.iter())
}

fn inline_manifest_proof_for_iter<'a>(
    manifest: &DeviceManifest,
    operations: impl ExactSizeIterator<Item = &'a RootGovernanceEnvelope>,
) -> Result<Option<ManifestProofBytes>, ManifestAuthorityError> {
    if operations.len() > MANIFEST_PROOF_OPERATIONS {
        return Ok(None);
    }
    let operations = operations.cloned().collect::<Vec<_>>();
    let proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: manifest.clone(),
        governance_operations: GovernanceProofOperations::new(operations)?,
        checkpoint: None,
    };
    match encode_canonical_body(&proof) {
        Ok(encoded) => match ManifestProofBytes::new(encoded) {
            Ok(proof) => Ok(Some(proof)),
            Err(LimitError::Bytes { .. }) => Ok(None),
            Err(error) => Err(error.into()),
        },
        Err(hub_core::codec::CanonicalWireError::BodyTooLarge { .. }) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PacketRetryAuthorityError {
    #[error("retry packet envelope has invalid canonical integrity")]
    InvalidEnvelope,
    #[error("retry packet selectors do not match authority")]
    SubjectMismatch,
    #[error("trusted historical sender manifest is missing")]
    HistoricalManifestMissing,
    #[error("retry packet signature is invalid under historical authorship")]
    InvalidPacketSignature,
    #[error("local device is not the immutable packet author")]
    LocalAuthorMismatch,
    #[error("local device keys do not match the immutable packet author")]
    LocalAuthorKeyMismatch,
    #[error("durable governance changed during retry authority build")]
    GovernanceChangedDuringBuild,
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestAuthorityError),
    #[error(transparent)]
    HistoricalAuthor(#[from] HistoricalPacketAuthorError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
}

#[derive(Debug, thiserror::Error)]
pub enum PreparedReceiptAuthorityError {
    #[error("receipt selectors do not match trusted authority")]
    SubjectMismatch,
    #[error("trusted historical receipt manifest is missing")]
    HistoricalManifestMissing,
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestAuthorityError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestAuthorityError {
    #[error("durable governance frontier differs from its complete reduction")]
    GovernanceFrontierMismatch,
    #[error("local manifest authority subject selectors mismatch")]
    SubjectMismatch,
    #[error("local manifest authority signer device is inactive")]
    DeviceInactive,
    #[error("local manifest authority signer keys mismatch")]
    DeviceKeyMismatch,
    #[error("historical manifest authority signer device is inactive")]
    HistoricalDeviceInactive,
    #[error("historical manifest authority signer keys differ from current authority")]
    HistoricalDeviceKeyMismatch,
    #[error("manifest authority pagination failed")]
    Pagination,
    #[error(transparent)]
    Rebuild(Box<AccountRebuildError>),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_authority::ManifestAuthorityShapeError),
    #[error(transparent)]
    ArtifactAuthority(#[from] hub_core::sender_authority::ArtifactAuthorityShapeError),
    #[error(transparent)]
    Mailbox(#[from] hub_core::mailbox::MailboxShapeError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
}

impl From<AccountRebuildError> for ManifestAuthorityError {
    fn from(error: AccountRebuildError) -> Self {
        Self::Rebuild(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::RoomSessionAuthoritySubjectId, manifest_authority::ManifestAuthoritySubject,
    };
    use hub_crypto::VaultPassword;

    use super::*;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn historical_authority_carrier_binds_exact_subject_and_manifest() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("historical-authority-carrier");
        let app = HubApp::open(Some(directory.path())).unwrap();
        assert!(
            app.import_account(MNEMONIC, crate::InitialVaultProtector::Password(&password))
                .unwrap()
                .is_ready()
        );
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let authority = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let historical = authority.manifest().clone();
        let subject = RoomSessionAuthoritySubjectId::from_bytes([7; 32]);
        let exchange = authority
            .for_historical_room_session(local.signing_device(), &historical, subject)
            .unwrap();

        assert_eq!(
            exchange.carrier.binding.unsigned.subject,
            ManifestAuthoritySubject::RoomSession(subject)
        );
        assert_eq!(
            exchange
                .carrier
                .binding
                .unsigned
                .commitment
                .target_manifest_id,
            historical.manifest_id
        );
        assert_eq!(
            authority.pages_for_carrier(&exchange.carrier).unwrap(),
            exchange.pages
        );
    }
}
