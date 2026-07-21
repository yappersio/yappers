use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
    ids::AccountId,
    limits::MANIFEST_PROOF_OPERATIONS,
    manifest::{
        DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthorityPage, ManifestAuthorityPageEnvelopes, ManifestAuthoritySubject,
        derive_receipt_authority_subject_id,
    },
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_viewbase::{CompleteGovernance, ManifestCatalog, validate_complete_governance};

use crate::{AccountRebuildError, HubApp, rebuild::load_governance};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentManifestAuthority {
    manifest: DeviceManifest,
    operations: Vec<RootGovernanceEnvelope>,
    governance: CompleteGovernance,
    catalog: ManifestCatalog,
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

    fn from_validated(
        manifest: DeviceManifest,
        operations: Vec<RootGovernanceEnvelope>,
        governance: CompleteGovernance,
    ) -> Result<Self, ManifestAuthorityError> {
        if governance.authority_snapshot()?.manifest() != &manifest {
            return Err(ManifestAuthorityError::GovernanceFrontierMismatch);
        }
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations)?;
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations)?;
        let inline_manifest_proof = if operations.len() <= MANIFEST_PROOF_OPERATIONS {
            let proof = ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: manifest.clone(),
                governance_operations: GovernanceProofOperations::new(operations.clone())?,
                checkpoint: None,
            };
            Some(ManifestProofBytes::new(encode_canonical_body(&proof)?)?)
        } else {
            None
        };
        Ok(Self {
            manifest,
            operations,
            governance,
            catalog,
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
        &self.catalog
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
            paginate(&carrier, &self.operations)?
        } else {
            Vec::new()
        };
        Ok(ManifestAuthorityExchange { carrier, pages })
    }
}

impl HubApp {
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

fn paginate(
    carrier: &ManifestAuthorityCarrier,
    operations: &[RootGovernanceEnvelope],
) -> Result<Vec<ManifestAuthorityPage>, ManifestAuthorityError> {
    let mut pages = Vec::new();
    let mut start = 0usize;
    while start < operations.len() {
        let maximum =
            (start + MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES).min(operations.len());
        let mut selected = None;
        for end in (start + 1..=maximum).rev() {
            let complete = end == operations.len();
            let envelopes = operations[start..end].to_vec();
            let page = ManifestAuthorityPage {
                version: WireVersion::new(),
                binding_id: carrier.binding.binding_id,
                commitment: carrier.binding.unsigned.commitment.clone(),
                page_index: u32::try_from(pages.len())
                    .map_err(|_| ManifestAuthorityError::Pagination)?,
                next_cursor: (!complete).then(|| {
                    envelopes
                        .last()
                        .expect("authority page is non-empty")
                        .unsigned
                        .governance_op_id
                }),
                envelopes: ManifestAuthorityPageEnvelopes::new(envelopes)?,
                complete,
            };
            if encode_canonical_body(&page).is_ok() {
                selected = Some((end, page));
                break;
            }
        }
        let (end, page) = selected.ok_or(ManifestAuthorityError::Pagination)?;
        pages.push(page);
        start = end;
    }
    hub_core::manifest_authority::assemble_manifest_authority_pages(carrier, &pages)?;
    Ok(pages)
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
