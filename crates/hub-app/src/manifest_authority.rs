use hub_core::{
    bounded::LimitError,
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{AccountId, CatalogRequestId, PairingSessionId, PeerGovernanceRequestId},
    limits::MANIFEST_PROOF_OPERATIONS,
    manifest::{
        DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthorityPage, ManifestAuthorityShapeError, ManifestAuthoritySubject,
        derive_receipt_authority_subject_id, paginate_manifest_authority_pages,
    },
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_viewbase::{CompleteGovernance, ManifestCatalog, validate_complete_governance};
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
        let inline_manifest_proof = if operations.len() <= MANIFEST_PROOF_OPERATIONS {
            let proof = ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: manifest.clone(),
                governance_operations: GovernanceProofOperations::new(operations.to_vec())?,
                checkpoint: None,
            };
            match encode_canonical_body(&proof) {
                Ok(encoded) => match ManifestProofBytes::new(encoded) {
                    Ok(proof) => Some(proof),
                    Err(LimitError::Bytes { .. }) => None,
                    Err(error) => return Err(error.into()),
                },
                Err(hub_core::codec::CanonicalWireError::BodyTooLarge { .. }) => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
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

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::{IrohEndpointId, MailboxInboxId},
        manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

    use super::*;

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
}
