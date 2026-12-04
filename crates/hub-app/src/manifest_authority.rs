use hub_core::{
    bounded::LimitError,
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{
        AccountId, CatalogRequestId, DeviceId, GovernanceOpId, PairingSessionId,
        PeerGovernanceRequestId,
    },
    limits::MANIFEST_PROOF_OPERATIONS,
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
use hub_crypto::{
    DeviceKeyBundle, verify_packet_signature, verify_receipt_for_manifest, verify_receipt_signature,
};
use hub_viewbase::{
    CompleteGovernance, HistoricalPacketAuthorError, ManifestCatalog, TrustedHistoricalManifest,
    evaluate_historical_packet_author, validate_complete_governance,
};
use std::sync::Arc;

use crate::{AccountRebuildError, HubApp, rebuild::load_governance};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentManifestAuthority {
    manifest: DeviceManifest,
    operations: Arc<[GovernanceEnvelope]>,
    governance: Arc<CompleteGovernance>,
    catalog: Arc<ManifestCatalog>,
    commitment: ManifestAuthorityCommitment,
    inline_manifest_proof: Option<ManifestProofBytes>,
}

/// M-07: built only from complete validated governance whose snapshot is this manifest
/// (`Self::from_validated_shared`).
impl hub_crypto::GovernanceValidatedManifest for CurrentManifestAuthority {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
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
}

#[derive(Clone, Debug)]
pub struct PacketRetryCurrentAdmission {
    current: Arc<CurrentManifestAuthority>,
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

impl PacketRetryAuthorship {
    #[must_use]
    pub const fn historical(&self) -> &TrustedHistoricalManifest {
        &self.historical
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
        operations: Vec<GovernanceEnvelope>,
    ) -> Result<Self, ManifestAuthorityError> {
        let governance = validate_complete_governance(manifest.id_body.account_id, &operations)?;
        Self::from_validated(manifest, operations, governance)
    }

    pub(crate) fn from_validated(
        manifest: DeviceManifest,
        operations: Vec<GovernanceEnvelope>,
        governance: CompleteGovernance,
    ) -> Result<Self, ManifestAuthorityError> {
        Self::from_validated_shared(manifest, operations.into(), Arc::new(governance))
    }

    pub(crate) fn from_validated_shared(
        manifest: DeviceManifest,
        operations: Arc<[GovernanceEnvelope]>,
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
    pub fn operations(&self) -> &[GovernanceEnvelope] {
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
            ext: Default::default(),
            version: WireVersion::new(),
            subject,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            current_authority: source.commitment().clone(),
        })?;
        Ok((proof, source))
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
            ext: Default::default(),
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
        let historical = match self.named_historical_manifest(
            &current,
            receipt.unsigned.receiver_account,
            receipt.unsigned.recipient_manifest_id,
        )? {
            NamedHistorical::Named(historical) => {
                verify_receipt_for_manifest(receipt, historical.manifest())?;
                historical
            }
            NamedHistorical::BelowBase(historical) => {
                let author = checkpoint_author_entry(
                    &current,
                    receipt.unsigned.receiving_device,
                    receipt.unsigned.receiving_device_generation,
                    receipt.unsigned.received_at_ms,
                )
                .ok_or(PreparedReceiptAuthorityError::HistoricalManifestMissing)?;
                verify_receipt_signature(&author, receipt)?;
                historical
            }
            NamedHistorical::Missing => {
                return Err(PreparedReceiptAuthorityError::HistoricalManifestMissing);
            }
        };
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
        let (historical, below_base) = match self.named_historical_manifest(
            &current,
            envelope.from_account,
            envelope.sender_manifest_id,
        )? {
            NamedHistorical::Named(historical) => (historical, false),
            NamedHistorical::BelowBase(historical) => (historical, true),
            NamedHistorical::Missing => {
                return Err(PacketRetryAuthorityError::HistoricalManifestMissing);
            }
        };
        // Below the base checkpoint the carried historical manifest is the current one, so this
        // also refuses an author the current manifest no longer holds active.
        evaluate_historical_packet_author(
            &historical,
            &anchor,
            envelope.from_device,
            envelope.from_device_generation,
        )?;
        let historical_entry = if below_base {
            let author = checkpoint_author_entry(
                &current,
                envelope.from_device,
                envelope.from_device_generation,
                envelope.created_at_ms,
            )
            .ok_or(HistoricalPacketAuthorError::HistoricalAuthorMissing)?;
            if Some(&author)
                != active_entry(
                    historical.manifest(),
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            {
                return Err(HistoricalPacketAuthorError::GovernanceEntryChanged.into());
            }
            author
        } else {
            active_entry(
                historical.manifest(),
                envelope.from_device,
                envelope.from_device_generation,
            )
            .ok_or(HistoricalPacketAuthorError::HistoricalAuthorMissing)?
            .clone()
        };
        let historical_entry = &historical_entry;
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
        // `evaluate_historical_packet_author` already refused an author the current manifest
        // no longer holds active.
        let expected_frontier = current.governance().reduction().governance_heads.as_slice();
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
            authorship: PacketRetryAuthorship { historical },
            current_admission: PacketRetryCurrentAdmission { current },
        })
    }

    /// The historical manifest an artifact naming `named` is carried with (Blocker 2, option C).
    /// A manifest at or above the base checkpoint is carried as itself. One below it -- or
    /// unknown while a base exists: every manifest at or above it is derivable -- is carried as
    /// the current, checkpoint-rooted manifest, and the author is checked against the
    /// checkpoint's generation table, as every receiver does. Whether this device still holds
    /// the older history does not matter, so a full-history and a pruned sender carry the same.
    fn named_historical_manifest(
        &self,
        current: &CurrentManifestAuthority,
        account_id: AccountId,
        named: hub_core::ids::ManifestId,
    ) -> Result<NamedHistorical, NamedHistoricalError> {
        let anchor = current
            .catalog()
            .trusted_manifest_anchor(current.manifest().manifest_id)?;
        let reduction = current.governance().reduction();
        let stored = self
            .store()
            .manifests()
            .get_trusted(account_id, named)?
            .filter(|manifest| !reduction.below_base(manifest.id_body.governance_heads.as_slice()));
        if let Some(manifest) = stored {
            if manifest.manifest_id != named || manifest.id_body.account_id != account_id {
                return Err(NamedHistoricalError::SubjectMismatch);
            }
            return Ok(NamedHistorical::Named(
                current
                    .catalog()
                    .validate_historical_manifest(&manifest, &anchor)?,
            ));
        }
        if reduction.base_checkpoint.is_none() {
            return Ok(NamedHistorical::Missing);
        }
        Ok(NamedHistorical::BelowBase(
            current
                .catalog()
                .validate_historical_manifest(current.manifest(), &anchor)?,
        ))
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

/// Where [`HubApp::named_historical_manifest`] found an artifact's named manifest.
enum NamedHistorical {
    /// At or above the base checkpoint: carried as itself.
    Named(TrustedHistoricalManifest),
    /// Below the base checkpoint: the current manifest, checked against the checkpoint.
    BelowBase(TrustedHistoricalManifest),
    /// Unknown and no base checkpoint.
    Missing,
}

#[derive(Debug, thiserror::Error)]
enum NamedHistoricalError {
    #[error("trusted historical manifest selectors do not match")]
    SubjectMismatch,
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
}

impl From<NamedHistoricalError> for PacketRetryAuthorityError {
    fn from(error: NamedHistoricalError) -> Self {
        match error {
            NamedHistoricalError::SubjectMismatch => Self::SubjectMismatch,
            NamedHistoricalError::Catalog(error) => Self::Catalog(error),
            NamedHistoricalError::ManifestStore(error) => Self::ManifestStore(error),
        }
    }
}

impl From<NamedHistoricalError> for PreparedReceiptAuthorityError {
    fn from(error: NamedHistoricalError) -> Self {
        match error {
            NamedHistoricalError::SubjectMismatch => Self::SubjectMismatch,
            NamedHistoricalError::Catalog(error) => Self::Catalog(error),
            NamedHistoricalError::ManifestStore(error) => Self::ManifestStore(error),
        }
    }
}

/// The author's entry from the current governance's checkpoint generation table, still active
/// at the artifact's own instant (the receivers' rule in `hub_viewbase` sender authority).
fn checkpoint_author_entry(
    current: &CurrentManifestAuthority,
    device_id: DeviceId,
    device_generation: u32,
    at_ms: u64,
) -> Option<ActiveDeviceEntry> {
    current
        .governance()
        .reduction()
        .checkpoint_author(device_id, device_generation)
        .filter(|author| author.active_at_ms(at_ms))
        .map(|author| author.entry)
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

fn inline_manifest_proof_for(
    manifest: &DeviceManifest,
    operations: &[GovernanceEnvelope],
) -> Result<Option<ManifestProofBytes>, ManifestAuthorityError> {
    inline_manifest_proof_for_iter(manifest, operations.iter())
}

fn inline_manifest_proof_for_iter<'a>(
    manifest: &DeviceManifest,
    operations: impl ExactSizeIterator<Item = &'a GovernanceEnvelope>,
) -> Result<Option<ManifestProofBytes>, ManifestAuthorityError> {
    if operations.len() > MANIFEST_PROOF_OPERATIONS {
        return Ok(None);
    }
    let operations = operations.cloned().collect::<Vec<_>>();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(manifest)?,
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
