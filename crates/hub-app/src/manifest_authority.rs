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
    manifest::{
        ActiveDeviceEntry, DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes, TransportBinding,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthorityPage, ManifestAuthorityShapeError, ManifestAuthoritySubject,
        derive_receipt_authority_subject_id, paginate_manifest_authority_pages,
    },
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        AuthorityRole, PreparedSenderAuthority, SelectedTransportEvidence,
        SenderAuthorityBindingUnsigned, SenderAuthorityClosureSource,
        SenderAuthorityEvidenceSource, SenderAuthorityPagePlan, SenderAuthoritySubject,
        derive_selected_transport_evidence_digest, prepare_sender_authority,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, verify_packet_signature, verify_transport_binding};
use hub_store::{TransportBindingSelector, TransportBindingStoreError};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketRetryTransportMode {
    Baseline,
    Dynamic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketRetrySelectedTransport {
    mode: PacketRetryTransportMode,
    binding: TransportBinding,
    canonical_bytes: Arc<[u8]>,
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
    selected_transport: PacketRetrySelectedTransport,
}

#[derive(Clone, Debug)]
pub struct PacketRetryAuthority {
    envelope: Arc<PacketEnvelope>,
    authorship: PacketRetryAuthorship,
    current_admission: PacketRetryCurrentAdmission,
}

#[derive(Debug)]
pub struct PacketRetryAuthorityProjection {
    prepared: PreparedSenderAuthority,
}

impl PacketRetrySelectedTransport {
    #[must_use]
    pub const fn mode(&self) -> PacketRetryTransportMode {
        self.mode
    }

    #[must_use]
    pub const fn binding(&self) -> &TransportBinding {
        &self.binding
    }

    #[must_use]
    pub const fn addressing_generation(&self) -> u32 {
        self.binding.unsigned.addressing_generation
    }

    #[must_use]
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical_bytes
    }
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

    #[must_use]
    pub const fn selected_transport(&self) -> &PacketRetrySelectedTransport {
        &self.selected_transport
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

    pub fn project_sender_authority(
        &self,
        local_device: &DeviceKeyBundle,
    ) -> Result<PacketRetryAuthorityProjection, PacketRetryAuthorityProjectionError> {
        let envelope = self.envelope();
        if local_device.device_id() != envelope.from_device
            || local_device.generation() != envelope.from_device_generation
        {
            return Err(PacketRetryAuthorityProjectionError::LocalAuthorMismatch);
        }
        let current = self.current_admission.authority();
        let (historical_closure, historical_inline) = if self
            .authorship
            .historical()
            .manifest()
            .manifest_id
            == current.manifest().manifest_id
        {
            (
                SenderAuthorityClosureSource::from_arc(Arc::clone(&current.operations)),
                current.inline_manifest_proof.clone(),
            )
        } else {
            let closure = self.authorship.historical().closure_source().clone();
            let inline = inline_manifest_proof_for_iter(
                self.authorship.historical().manifest(),
                closure.iter(),
            )?;
            (closure, inline)
        };
        let authorship_source = SenderAuthorityEvidenceSource::from_closure_source(
            self.authorship.historical().manifest().clone(),
            historical_closure,
            historical_inline,
        )?;
        let current_source = SenderAuthorityEvidenceSource::new(
            current.manifest.clone(),
            Arc::clone(&current.operations),
            current.inline_manifest_proof.clone(),
        )?;
        let selected_transport = match self.current_admission.selected_transport().mode() {
            PacketRetryTransportMode::Baseline => SelectedTransportEvidence::Baseline(
                self.current_admission
                    .selected_transport()
                    .binding()
                    .clone(),
            ),
            PacketRetryTransportMode::Dynamic => SelectedTransportEvidence::Dynamic(
                self.current_admission
                    .selected_transport()
                    .binding()
                    .clone(),
            ),
        };
        let subject = SenderAuthoritySubject::Packet(envelope.packet_id);
        let authorship_binding =
            local_device.sign_sender_authority_binding(SenderAuthorityBindingUnsigned {
                version: WireVersion::new(),
                role: AuthorityRole::Authorship,
                subject,
                signer_device_id: envelope.from_device,
                signer_device_generation: envelope.from_device_generation,
                commitment: authorship_source.commitment().clone(),
                selected_transport_digest: None,
            })?;
        let current_binding =
            local_device.sign_sender_authority_binding(SenderAuthorityBindingUnsigned {
                version: WireVersion::new(),
                role: AuthorityRole::Current,
                subject,
                signer_device_id: envelope.from_device,
                signer_device_generation: envelope.from_device_generation,
                commitment: current_source.commitment().clone(),
                selected_transport_digest: Some(derive_selected_transport_evidence_digest(
                    &selected_transport,
                )?),
            })?;
        let prepared = prepare_sender_authority(
            authorship_binding,
            current_binding,
            selected_transport,
            authorship_source,
            current_source,
        )?;
        prepared.bundle().validate_packet_same_author()?;
        Ok(PacketRetryAuthorityProjection { prepared })
    }
}

impl PacketRetryAuthorityProjection {
    #[must_use]
    pub fn bundle(&self) -> &hub_core::sender_authority::SenderAuthorityBundle {
        self.prepared.bundle()
    }

    #[must_use]
    pub const fn page_plan(&self) -> &SenderAuthorityPagePlan {
        self.prepared.page_plan()
    }

    #[must_use]
    pub fn into_prepared(self) -> PreparedSenderAuthority {
        self.prepared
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
            binding,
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
            binding,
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

        let current_entry = active_entry(
            current.manifest(),
            envelope.from_device,
            envelope.from_device_generation,
        )
        .expect("compatibility evaluation requires current author entry");
        let selector = TransportBindingSelector {
            account_id: envelope.from_account,
            device_id: envelope.from_device,
            device_generation: envelope.from_device_generation,
        };
        let selected_binding = self.load_packet_retry_binding(selector)?;
        let selected_transport =
            packet_retry_selected_transport(current_entry, selected_binding.clone())?;
        let expected_frontier = current.governance().reduction().governance_heads.as_slice();

        before_final_check();

        let final_binding = self.load_packet_retry_binding(selector)?;
        if final_binding != selected_binding {
            return Err(PacketRetryAuthorityError::TransportBindingChangedDuringBuild);
        }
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
                selected_transport,
            },
        })
    }

    fn load_packet_retry_binding(
        &self,
        selector: TransportBindingSelector,
    ) -> Result<TransportBinding, PacketRetryAuthorityError> {
        match self.store().transport_bindings().get(selector) {
            Ok(Some(binding)) => Ok(binding),
            Ok(None) | Err(TransportBindingStoreError::MissingBaseline) => {
                Err(PacketRetryAuthorityError::SelectedTransportBindingMissing)
            }
            Err(TransportBindingStoreError::AddressingGenerationConflicted { generation }) => {
                Err(PacketRetryAuthorityError::SelectedTransportBindingConflicted { generation })
            }
            Err(error) => Err(PacketRetryAuthorityError::TransportBindingStore(error)),
        }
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

fn packet_retry_selected_transport(
    current_entry: &ActiveDeviceEntry,
    binding: TransportBinding,
) -> Result<PacketRetrySelectedTransport, PacketRetryAuthorityError> {
    if binding.unsigned.account_id != current_entry.transport_binding.unsigned.account_id
        || binding.unsigned.device_id != current_entry.device_id
        || binding.unsigned.device_generation != current_entry.device_generation
    {
        return Err(PacketRetryAuthorityError::SelectedTransportBindingInvalid);
    }
    verify_transport_binding(current_entry.signing_public_key, &binding)
        .map_err(|_| PacketRetryAuthorityError::SelectedTransportBindingInvalid)?;
    let mode = if binding == current_entry.transport_binding {
        PacketRetryTransportMode::Baseline
    } else if binding.unsigned.addressing_generation
        > current_entry
            .transport_binding
            .unsigned
            .addressing_generation
    {
        PacketRetryTransportMode::Dynamic
    } else {
        return Err(PacketRetryAuthorityError::SelectedTransportBindingInvalid);
    };
    let canonical_bytes: Arc<[u8]> = encode_canonical_body(&binding)?.into();
    Ok(PacketRetrySelectedTransport {
        mode,
        binding,
        canonical_bytes,
    })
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
    #[error("selected local transport binding is missing")]
    SelectedTransportBindingMissing,
    #[error("selected local transport binding generation {generation} is conflicted")]
    SelectedTransportBindingConflicted { generation: u32 },
    #[error("selected local transport binding is not valid under current authority")]
    SelectedTransportBindingInvalid,
    #[error("selected local transport binding changed during retry authority build")]
    TransportBindingChangedDuringBuild,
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
    TransportBindingStore(TransportBindingStoreError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
}

#[derive(Debug, thiserror::Error)]
pub enum PacketRetryAuthorityProjectionError {
    #[error("local device is not the immutable packet author")]
    LocalAuthorMismatch,
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestAuthorityError),
    #[error(transparent)]
    SenderAuthority(#[from] hub_core::sender_authority::SenderAuthorityShapeError),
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
        governance::GovernanceRefs,
        ids::{
            AccountId, DeliveryId, IrohEndpointId, MailboxInboxId, ReceiptAuthoritySubjectId,
            RoomSessionAuthoritySubjectId, RoomSiblingAuthoritySubjectId,
        },
        manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
        sender_authority::{AuthorityRole, SelectedTransportEvidence},
        wire::{ContentType, PacketKind, PacketNonce, PayloadClass},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata,
        VaultPassword, VaultRecordKind, encrypt_packet_with_nonce,
        verify_manifest_authority_binding_signature, verify_sender_authority_binding_signature,
    };
    use hub_store::VaultKey;

    use super::*;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct CounterEntropy(u64);

    impl EntropySource for CounterEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(0);
            destination[..8].copy_from_slice(&self.0.to_le_bytes());
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn byte_heavy_inline_authority_falls_back_to_pages_before_512_operations() {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let account_id = root.account_id();
        let mut operations = Vec::new();
        let mut entropy = CounterEntropy(1);
        let mut height = 0;
        let stable = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let stable_binding = stable
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id: stable.device_id(),
                device_generation: stable.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([1; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let stable_authorization = root
            .authorize_device(
                &stable,
                stable_binding,
                MailboxInboxId::from_bytes([9; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                height,
            )
            .unwrap();
        let mut frontier = vec![stable_authorization.unsigned.governance_op_id];
        height += 1;
        operations.push(stable_authorization);
        while operations.len() < MANIFEST_PROOF_OPERATIONS {
            let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
            let device_id = device.device_id();
            let mut endpoint = [0_u8; 32];
            endpoint[..8].copy_from_slice(&(operations.len() as u64).to_le_bytes());
            let binding = device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id,
                    device_id,
                    device_generation: device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes(endpoint),
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap();
            let authorize = root
                .authorize_device(
                    &device,
                    binding,
                    MailboxInboxId::from_bytes([9; 32]),
                    GovernanceRefs::new(frontier.clone()).unwrap(),
                    height,
                )
                .unwrap();
            frontier = vec![authorize.unsigned.governance_op_id];
            height += 1;
            operations.push(authorize);
            if operations.len() == MANIFEST_PROOF_OPERATIONS {
                break;
            }
            let revoke = root
                .revoke_device(
                    device_id,
                    1,
                    0,
                    None,
                    GovernanceRefs::new(frontier.clone()).unwrap(),
                    height,
                )
                .unwrap();
            frontier = vec![revoke.unsigned.governance_op_id];
            height += 1;
            operations.push(revoke);
        }
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let governance = validate_complete_governance(account_id, &operations).unwrap();
        assert_eq!(
            governance.reduction().accepted.len(),
            MANIFEST_PROOF_OPERATIONS
        );
        assert!(governance.reduction().rejected.is_empty());
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        let encoded_proof = encode_canonical_body(&ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: manifest.clone(),
            governance_operations: GovernanceProofOperations::new(operations.clone()).unwrap(),
            checkpoint: None,
        });
        assert!(matches!(
            encoded_proof,
            Err(hub_core::codec::CanonicalWireError::BodyTooLarge { .. })
        ));
        let authority =
            CurrentManifestAuthority::from_validated(manifest, operations, governance).unwrap();
        assert!(authority.inline_manifest_proof().is_none());
        let exchange = authority
            .for_pairing(&stable, PairingSessionId::from_bytes([7; 16]))
            .unwrap();
        assert!(exchange.carrier.inline_manifest_proof.is_none());
        assert!(!exchange.pages.is_empty());
    }

    #[test]
    fn room_sibling_session_authority_is_typed_and_requires_current_device() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("room-sibling-session-authority");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let authority = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let sibling_subject = RoomSiblingAuthoritySubjectId::from_bytes([7; 32]);
        let sibling = authority
            .for_room_sibling_session(local.signing_device(), sibling_subject)
            .unwrap();
        assert_eq!(
            sibling.carrier.binding.unsigned.subject,
            ManifestAuthoritySubject::RoomSiblingSession(sibling_subject)
        );
        assert_eq!(
            authority.pages_for_carrier(&sibling.carrier).unwrap(),
            sibling.pages
        );

        let room_subject = RoomSessionAuthoritySubjectId::from_bytes([7; 32]);
        let room = authority
            .for_room_session(local.signing_device(), room_subject)
            .unwrap();
        assert_ne!(
            sibling.carrier.binding.unsigned.subject,
            room.carrier.binding.unsigned.subject
        );

        let inactive = DeviceKeyBundle::generate(1, &mut CounterEntropy(700)).unwrap();
        assert!(matches!(
            authority.for_room_sibling_session(&inactive, sibling_subject),
            Err(ManifestAuthorityError::DeviceInactive)
        ));
    }

    #[test]
    fn historical_room_session_authority_uses_exact_ancestor_after_benign_advance() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("historical-room-session-authority");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let initial = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let historical_manifest = initial.manifest().clone();
        let expected_commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &historical_manifest,
            initial.operations(),
        )
        .unwrap();
        let expected_inline =
            inline_manifest_proof_for(&historical_manifest, initial.operations()).unwrap();

        let root = unlock_root(&app, identity.account_id(), &password);
        let added = DeviceKeyBundle::generate(1, &mut CounterEntropy(701)).unwrap();
        append_and_persist_authorization(&app, root.root(), &initial, &added, 91);
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        assert_ne!(
            current.manifest().manifest_id,
            historical_manifest.manifest_id
        );

        let subject = RoomSessionAuthoritySubjectId::from_bytes([8; 32]);
        let exchange = current
            .for_historical_room_session(local.signing_device(), &historical_manifest, subject)
            .unwrap();
        assert_eq!(
            exchange.carrier.binding.unsigned.subject,
            ManifestAuthoritySubject::RoomSession(subject)
        );
        assert_eq!(
            exchange.carrier.binding.unsigned.commitment,
            expected_commitment
        );
        assert_ne!(
            exchange.carrier.binding.unsigned.commitment,
            *current.commitment()
        );
        assert_eq!(exchange.carrier.inline_manifest_proof, expected_inline);
        assert!(exchange.pages.is_empty());
        verify_manifest_authority_binding_signature(
            local.signing_device().signing_key().public_key(),
            &exchange.carrier.binding,
        )
        .unwrap();
    }

    #[test]
    fn historical_room_session_authority_rejects_device_absent_from_ancestor() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("historical-room-session-device-absence");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let initial = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let historical_manifest = initial.manifest().clone();
        let root = unlock_root(&app, identity.account_id(), &password);
        let added = DeviceKeyBundle::generate(1, &mut CounterEntropy(702)).unwrap();
        append_and_persist_authorization(&app, root.root(), &initial, &added, 92);
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();

        assert!(matches!(
            current.for_historical_room_session(
                &added,
                &historical_manifest,
                RoomSessionAuthoritySubjectId::from_bytes([9; 32]),
            ),
            Err(ManifestAuthorityError::HistoricalDeviceInactive)
        ));
    }

    #[test]
    fn retry_builder_preserves_packet_identity_across_benign_advance_and_restart() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("retry-authority-restart");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let historical = app
            .current_manifest_authority(identity.account_id())
            .unwrap()
            .manifest()
            .clone();
        let envelope = retry_packet(local.signing_device(), &historical, 7);
        let original_bytes = encode_canonical_body(&envelope).unwrap();

        let root = unlock_root(&app, identity.account_id(), &password);
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let added = DeviceKeyBundle::generate(1, &mut CounterEntropy(80)).unwrap();
        append_and_persist_authorization(&app, root.root(), &current, &added, 80);
        let built = app
            .packet_retry_authority(&envelope, local.signing_device())
            .unwrap();
        assert_eq!(built.envelope(), &envelope);
        assert_eq!(
            encode_canonical_body(built.envelope()).unwrap(),
            original_bytes
        );
        assert_eq!(built.envelope().packet_id, envelope.packet_id);
        assert_eq!(built.envelope().delivery_id, envelope.delivery_id);
        assert_eq!(
            built.envelope().delivery_revision,
            envelope.delivery_revision
        );
        assert_eq!(
            built.authorship().historical().manifest().manifest_id,
            envelope.sender_manifest_id
        );
        assert_ne!(
            built.current_admission().authority().manifest().manifest_id,
            envelope.sender_manifest_id
        );
        assert_eq!(
            built.current_admission().selected_transport().mode(),
            PacketRetryTransportMode::Baseline
        );
        let projection = built
            .project_sender_authority(local.signing_device())
            .unwrap();
        let bundle = projection.bundle();
        assert_eq!(bundle.roles[0].role, AuthorityRole::Authorship);
        assert_eq!(bundle.roles[1].role, AuthorityRole::Current);
        assert_ne!(
            bundle.roles[0].binding.binding_id,
            bundle.roles[1].binding.binding_id
        );
        assert_eq!(bundle.evidence.len(), 2);
        assert_ne!(
            bundle.roles[0].governance_evidence_ref,
            bundle.roles[1].governance_evidence_ref
        );
        assert_eq!(
            bundle.evidence.as_slice()[bundle.roles[0].governance_evidence_ref as usize].commitment,
            bundle.roles[0].binding.unsigned.commitment
        );
        assert_eq!(
            bundle.evidence.as_slice()[bundle.roles[1].governance_evidence_ref as usize].commitment,
            bundle.roles[1].binding.unsigned.commitment
        );
        for slot in &bundle.roles {
            verify_sender_authority_binding_signature(
                local.signing_device().signing_key().public_key(),
                &slot.binding,
            )
            .unwrap();
            assert_eq!(
                slot.binding.unsigned.subject,
                SenderAuthoritySubject::Packet(envelope.packet_id)
            );
        }
        let key = local.signing_device().signing_key().public_key();
        let old = local
            .signing_device()
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Packet(envelope.packet_id),
                signer_device_id: envelope.from_device,
                signer_device_generation: envelope.from_device_generation,
                commitment: bundle.roles[0].binding.unsigned.commitment.clone(),
            })
            .unwrap();
        let mut old_signature_on_sender = bundle.roles[0].binding.clone();
        old_signature_on_sender.device_signature = old.device_signature;
        assert!(verify_sender_authority_binding_signature(key, &old_signature_on_sender).is_err());
        let mut sender_signature_on_old = old.clone();
        sender_signature_on_old.device_signature = bundle.roles[0].binding.device_signature;
        assert!(
            verify_manifest_authority_binding_signature(key, &sender_signature_on_old).is_err()
        );

        let mut role_swap = bundle.roles[0].binding.clone();
        role_swap.unsigned.role = AuthorityRole::Current;
        role_swap.unsigned.selected_transport_digest =
            bundle.roles[1].binding.unsigned.selected_transport_digest;
        role_swap.binding_id =
            hub_core::sender_authority::derive_sender_authority_binding_id(&role_swap.unsigned)
                .unwrap();
        assert!(verify_sender_authority_binding_signature(key, &role_swap).is_err());

        let receipt_subject =
            SenderAuthoritySubject::Receipt(ReceiptAuthoritySubjectId::from_bytes([71; 32]));
        let mut packet_as_receipt = bundle.roles[0].binding.clone();
        packet_as_receipt.unsigned.subject = receipt_subject;
        packet_as_receipt.binding_id =
            hub_core::sender_authority::derive_sender_authority_binding_id(
                &packet_as_receipt.unsigned,
            )
            .unwrap();
        assert!(verify_sender_authority_binding_signature(key, &packet_as_receipt).is_err());
        let receipt_binding = local
            .signing_device()
            .sign_sender_authority_binding(SenderAuthorityBindingUnsigned {
                version: WireVersion::new(),
                role: AuthorityRole::Authorship,
                subject: receipt_subject,
                signer_device_id: envelope.from_device,
                signer_device_generation: envelope.from_device_generation,
                commitment: bundle.roles[0].binding.unsigned.commitment.clone(),
                selected_transport_digest: None,
            })
            .unwrap();
        let mut receipt_as_packet = receipt_binding;
        receipt_as_packet.unsigned.subject = SenderAuthoritySubject::Packet(envelope.packet_id);
        receipt_as_packet.binding_id =
            hub_core::sender_authority::derive_sender_authority_binding_id(
                &receipt_as_packet.unsigned,
            )
            .unwrap();
        assert!(verify_sender_authority_binding_signature(key, &receipt_as_packet).is_err());
        assert_eq!(
            encode_canonical_body(built.envelope()).unwrap(),
            original_bytes
        );

        root.lock();
        local.lock();
        drop(app);

        let reopened = HubApp::open(Some(directory.path())).unwrap();
        let local = reopened.unlock_local_device_password(&password, 2).unwrap();
        let rebuilt = reopened
            .packet_retry_authority(&envelope, local.signing_device())
            .unwrap();
        assert_eq!(rebuilt.envelope(), &envelope);
        assert_eq!(
            rebuilt.authorship().historical().operation_ids(),
            built.authorship().historical().operation_ids()
        );
        assert_eq!(
            rebuilt.current_admission().governance_frontier(),
            built.current_admission().governance_frontier()
        );
    }

    #[test]
    fn retry_builder_preserves_dynamic_binding_provenance_across_restart() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("retry-authority-dynamic");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let envelope = retry_packet(local.signing_device(), current.manifest(), 8);
        let baseline = active_entry(
            current.manifest(),
            local.signing_device().device_id(),
            local.signing_device().generation(),
        )
        .unwrap();
        let dynamic = local
            .signing_device()
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: identity.account_id(),
                device_id: local.signing_device().device_id(),
                device_generation: local.signing_device().generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([91; 32]),
                addressing_generation: baseline.transport_binding.unsigned.addressing_generation
                    + 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let snapshot = current.governance().authority_snapshot().unwrap();
        app.store()
            .transport_bindings()
            .install_update(&snapshot, &dynamic)
            .unwrap();

        let dynamic_bytes = encode_canonical_body(&dynamic).unwrap();
        local.lock();
        drop(app);

        let reopened = HubApp::open(Some(directory.path())).unwrap();
        let local = reopened.unlock_local_device_password(&password, 2).unwrap();
        let built = reopened
            .packet_retry_authority(&envelope, local.signing_device())
            .unwrap();
        let selected = built.current_admission().selected_transport();
        assert_eq!(selected.mode(), PacketRetryTransportMode::Dynamic);
        assert_eq!(selected.binding(), &dynamic);
        assert_eq!(
            selected.addressing_generation(),
            dynamic.unsigned.addressing_generation
        );
        assert_eq!(selected.canonical_bytes(), dynamic_bytes);
        assert_eq!(
            selected.binding().unsigned.iroh_endpoint_id,
            IrohEndpointId::from_bytes([91; 32])
        );
        let projection = built
            .project_sender_authority(local.signing_device())
            .unwrap();
        match projection.bundle().roles[1]
            .selected_transport
            .as_ref()
            .unwrap()
        {
            SelectedTransportEvidence::Dynamic(binding) => {
                assert_eq!(binding, &dynamic);
                assert_eq!(encode_canonical_body(binding).unwrap(), dynamic_bytes);
            }
            SelectedTransportEvidence::Baseline(_) => panic!("dynamic provenance was downgraded"),
        }
    }

    #[test]
    fn retry_builder_rejects_transport_binding_changed_during_build_without_mutating_packet() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("retry-authority-binding-race");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let envelope = retry_packet(local.signing_device(), current.manifest(), 11);
        let original_bytes = encode_canonical_body(&envelope).unwrap();
        let baseline = active_entry(
            current.manifest(),
            local.signing_device().device_id(),
            local.signing_device().generation(),
        )
        .unwrap();
        let dynamic = local
            .signing_device()
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: identity.account_id(),
                device_id: local.signing_device().device_id(),
                device_generation: local.signing_device().generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([93; 32]),
                addressing_generation: baseline.transport_binding.unsigned.addressing_generation
                    + 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let snapshot = current.governance().authority_snapshot().unwrap();
        let manifest_usage = app
            .store()
            .manifests()
            .trusted_usage(identity.account_id())
            .unwrap();

        let error = app
            .packet_retry_authority_inner(&envelope, local.signing_device(), || {
                app.store()
                    .transport_bindings()
                    .install_update(&snapshot, &dynamic)
                    .unwrap();
            })
            .unwrap_err();

        assert!(matches!(
            error,
            PacketRetryAuthorityError::TransportBindingChangedDuringBuild
        ));
        assert_eq!(encode_canonical_body(&envelope).unwrap(), original_bytes);
        assert_eq!(
            app.store()
                .manifests()
                .trusted_usage(identity.account_id())
                .unwrap(),
            manifest_usage
        );
        assert_eq!(
            app.store()
                .transport_bindings()
                .get(TransportBindingSelector {
                    account_id: identity.account_id(),
                    device_id: local.signing_device().device_id(),
                    device_generation: local.signing_device().generation(),
                })
                .unwrap(),
            Some(dynamic)
        );
    }

    #[test]
    fn retry_builder_fails_closed_when_selected_binding_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("retry-authority-missing-binding");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let initial = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let root = unlock_root(&app, identity.account_id(), &password);
        let added = DeviceKeyBundle::generate(1, &mut CounterEntropy(110)).unwrap();
        append_and_persist_authorization(&app, root.root(), &initial, &added, 110);
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let envelope = retry_packet(&added, current.manifest(), 12);

        assert_eq!(
            app.store()
                .transport_bindings()
                .get(TransportBindingSelector {
                    account_id: identity.account_id(),
                    device_id: added.device_id(),
                    device_generation: added.generation(),
                })
                .unwrap(),
            None
        );
        assert!(matches!(
            app.packet_retry_authority(&envelope, &added),
            Err(PacketRetryAuthorityError::SelectedTransportBindingMissing)
        ));
    }

    #[test]
    fn retry_builder_types_persisted_transport_conflict() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("retry-authority-conflict");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let envelope = retry_packet(local.signing_device(), current.manifest(), 9);
        let baseline = active_entry(
            current.manifest(),
            local.signing_device().device_id(),
            local.signing_device().generation(),
        )
        .unwrap();
        let conflicting = local
            .signing_device()
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: identity.account_id(),
                device_id: local.signing_device().device_id(),
                device_generation: local.signing_device().generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([92; 32]),
                addressing_generation: baseline.transport_binding.unsigned.addressing_generation,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let snapshot = current.governance().authority_snapshot().unwrap();
        assert!(matches!(
            app.store()
                .transport_bindings()
                .install_update(&snapshot, &conflicting),
            Err(TransportBindingStoreError::AddressingGenerationConflicted { .. })
        ));

        assert!(matches!(
            app.packet_retry_authority(&envelope, local.signing_device()),
            Err(PacketRetryAuthorityError::SelectedTransportBindingConflicted { generation })
                if generation == conflicting.unsigned.addressing_generation
        ));
    }

    #[test]
    fn governance_frontier_race_is_typed_and_builder_has_no_persistence_effect() {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new("retry-authority-race");
        let app = initialized_app(directory.path(), &password);
        let identity = app.store().local_identity().unwrap().unwrap();
        let local = app.unlock_local_device_password(&password, 1).unwrap();
        let current = app
            .current_manifest_authority(identity.account_id())
            .unwrap();
        let envelope = retry_packet(local.signing_device(), current.manifest(), 10);
        let root = unlock_root(&app, identity.account_id(), &password);
        let added = DeviceKeyBundle::generate(1, &mut CounterEntropy(100)).unwrap();
        let operation = authorization_operation(root.root(), &current, &added, 100);
        let initial_frontier = current.governance().reduction().governance_heads.clone();
        let manifest_usage = app
            .store()
            .manifests()
            .trusted_usage(identity.account_id())
            .unwrap();
        let selector = TransportBindingSelector {
            account_id: identity.account_id(),
            device_id: local.signing_device().device_id(),
            device_generation: local.signing_device().generation(),
        };
        let selected_binding = app.store().transport_bindings().get(selector).unwrap();

        let error = app
            .packet_retry_authority_inner(&envelope, local.signing_device(), || {
                app.store()
                    .governance()
                    .append(&operation, &initial_frontier)
                    .unwrap();
            })
            .unwrap_err();
        assert!(matches!(
            error,
            PacketRetryAuthorityError::GovernanceChangedDuringBuild
        ));
        assert_eq!(
            app.store()
                .manifests()
                .trusted_usage(identity.account_id())
                .unwrap(),
            manifest_usage
        );
        assert_eq!(
            app.store().transport_bindings().get(selector).unwrap(),
            selected_binding
        );
    }

    fn initialized_app(path: &std::path::Path, password: &VaultPassword) -> HubApp {
        let app = HubApp::open(Some(path)).unwrap();
        assert!(
            app.import_account(MNEMONIC, crate::InitialVaultProtector::Password(password))
                .unwrap()
                .is_ready()
        );
        app
    }

    fn unlock_root(
        app: &HubApp,
        account_id: AccountId,
        password: &VaultPassword,
    ) -> hub_crypto::RootVaultSession {
        app.store()
            .vault()
            .unlock_root_password(
                VaultKey::new(account_id, VaultRecordKind::Root),
                password,
                1,
            )
            .unwrap()
    }

    fn retry_packet(
        device: &DeviceKeyBundle,
        historical: &DeviceManifest,
        marker: u8,
    ) -> PacketEnvelope {
        encrypt_packet_with_nonce(
            device,
            historical,
            historical,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: u32::from(marker),
                packet_seq: u64::from(marker),
                created_at_ms: 1_000,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            PacketNonce::from_bytes([marker; 24]),
            b"historical retry packet",
            &mut CounterEntropy(u64::from(marker) + 1_000),
        )
        .unwrap()
    }

    fn append_and_persist_authorization(
        app: &HubApp,
        root: &hub_crypto::RootSigningKey,
        current: &CurrentManifestAuthority,
        added: &DeviceKeyBundle,
        marker: u8,
    ) {
        let operation = authorization_operation(root, current, added, marker);
        app.store()
            .governance()
            .append(
                &operation,
                &current.governance().reduction().governance_heads,
            )
            .unwrap();
        let mut operations = current.operations().to_vec();
        operations.push(operation);
        let complete =
            validate_complete_governance(current.manifest().id_body.account_id, &operations)
                .unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = ManifestCatalog::new();
        catalog
            .seed_from_complete_governance(&manifest, &operations, &complete)
            .unwrap();
        app.store()
            .manifests()
            .put_trusted(&catalog.validated_manifest(manifest.manifest_id).unwrap())
            .unwrap();
    }

    fn authorization_operation(
        root: &hub_crypto::RootSigningKey,
        current: &CurrentManifestAuthority,
        added: &DeviceKeyBundle,
        marker: u8,
    ) -> RootGovernanceEnvelope {
        let binding = added
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: current.manifest().id_body.account_id,
                device_id: added.device_id(),
                device_generation: added.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let logical_height = current
            .operations()
            .iter()
            .map(|operation| operation.unsigned.id_body.logical_height)
            .max()
            .unwrap()
            + 1;
        root.authorize_device(
            added,
            binding,
            current.manifest().id_body.mailbox_inbox_id,
            GovernanceRefs::new(current.governance().reduction().governance_heads.clone()).unwrap(),
            logical_height,
        )
        .unwrap()
    }
}
