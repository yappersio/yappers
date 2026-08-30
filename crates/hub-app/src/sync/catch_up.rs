use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    device_sync::SyncBudget,
    device_sync::SyncOpen,
    ids::{DeviceId, IrohEndpointId},
    limits::ACTIVE_DEVICES,
};
use hub_crypto::DeviceKeyBundle;

use super::{AccountDocumentDescriptor, AuthorizedPeerContext, DocumentError};
use crate::{HubApp, SyncAuthorityStateError};

#[derive(Debug, PartialEq, Eq)]
pub struct AuthorizedDocumentSyncOffer {
    context: AuthorizedPeerContext,
    open: SyncOpen,
}

impl AuthorizedDocumentSyncOffer {
    #[must_use]
    pub const fn new(context: AuthorizedPeerContext, open: SyncOpen) -> Self {
        Self { context, open }
    }

    #[must_use]
    pub const fn peer_device_id(&self) -> DeviceId {
        self.context.peer_device_id()
    }

    #[must_use]
    pub const fn peer_device_generation(&self) -> u32 {
        self.context.peer_device_generation()
    }

    #[must_use]
    pub const fn authenticated_endpoint_id(&self) -> IrohEndpointId {
        self.context.authenticated_endpoint_id()
    }

    #[must_use]
    pub const fn open(&self) -> &SyncOpen {
        &self.open
    }

    #[must_use]
    pub fn into_parts(self) -> (AuthorizedPeerContext, SyncOpen) {
        (self.context, self.open)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct DocumentCatchUpPlan {
    local_heads: Vec<[u8; 32]>,
    targets: Vec<AuthorizedDocumentSyncOffer>,
}

impl DocumentCatchUpPlan {
    #[must_use]
    pub fn local_heads(&self) -> &[[u8; 32]] {
        &self.local_heads
    }

    #[must_use]
    pub fn targets(&self) -> &[AuthorizedDocumentSyncOffer] {
        &self.targets
    }

    #[must_use]
    pub fn into_targets(self) -> Vec<AuthorizedDocumentSyncOffer> {
        self.targets
    }
}

impl HubApp {
    pub fn build_document_sync_open(
        &self,
        descriptor: &AccountDocumentDescriptor,
        local_device: &DeviceKeyBundle,
        budget: SyncBudget,
    ) -> Result<SyncOpen, DocumentCatchUpError> {
        self.build_managed_document_sync_open(descriptor, local_device, budget, None)
    }

    pub(crate) fn build_managed_document_sync_open(
        &self,
        descriptor: &AccountDocumentDescriptor,
        local_device: &DeviceKeyBundle,
        budget: SyncBudget,
        admission: Option<&hub_store::PreparedActivityRetentionAdmission>,
    ) -> Result<SyncOpen, DocumentCatchUpError> {
        descriptor.validate()?;
        self.ensure_managed_activity_document_retained(descriptor, admission)
            .map_err(DocumentCatchUpError::Authority)?;
        let before_document = self.document_snapshot(descriptor)?;
        let before = self
            .store()
            .governance()
            .persisted_frontier_token(descriptor.account_id)
            .map_err(SyncAuthorityStateError::from)?;
        let open = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&descriptor.account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state
                .owner
                .ensure_durable_frontier(&before)
                .map_err(SyncAuthorityStateError::from)?;
            state
                .owner
                .build_open(
                    local_device.device_id(),
                    local_device.generation(),
                    descriptor,
                    before_document.heads.clone(),
                    budget,
                )
                .map_err(SyncAuthorityStateError::from)?
        };
        self.ensure_governance_stable(descriptor.account_id, &before)?;
        if self.document_snapshot(descriptor)? != before_document {
            return Err(DocumentCatchUpError::DocumentChanged);
        }
        Ok(open)
    }

    pub fn plan_document_catch_up(
        &self,
        descriptor: &AccountDocumentDescriptor,
        offers: Vec<AuthorizedDocumentSyncOffer>,
        local_budget: SyncBudget,
    ) -> Result<DocumentCatchUpPlan, DocumentCatchUpError> {
        descriptor.validate()?;
        self.ensure_activity_document_retained(descriptor)
            .map_err(DocumentCatchUpError::Authority)?;
        local_budget
            .validate()
            .map_err(|_| DocumentCatchUpError::InvalidLocalBudget)?;
        if offers.len() > ACTIVE_DEVICES {
            return Err(DocumentCatchUpError::OfferLimit {
                actual: offers.len(),
                limit: ACTIVE_DEVICES,
            });
        }
        let before_document = self.document_snapshot(descriptor)?;
        let mut seen_peers = BTreeSet::new();
        let mut targets = BTreeMap::new();
        for offer in offers {
            self.validate_sync_open(&offer.context, &offer.open, descriptor, local_budget)?;
            let key = (
                *offer.peer_device_id().as_bytes(),
                offer.peer_device_generation(),
            );
            if !seen_peers.insert(key) {
                return Err(DocumentCatchUpError::DuplicatePeerOffer {
                    device_id: offer.peer_device_id(),
                    device_generation: offer.peer_device_generation(),
                });
            }
            if offer.open.advertised_heads.as_slice() != before_document.heads.as_slice() {
                targets.insert(key, offer);
            }
        }
        if self.document_snapshot(descriptor)? != before_document {
            return Err(DocumentCatchUpError::DocumentChanged);
        }
        Ok(DocumentCatchUpPlan {
            local_heads: before_document.heads,
            targets: targets.into_values().collect(),
        })
    }

    fn document_snapshot(
        &self,
        descriptor: &AccountDocumentDescriptor,
    ) -> Result<LocalDocumentSnapshot, DocumentCatchUpError> {
        let owner = self
            .document_owners
            .owner(descriptor.account_id, descriptor.document_id)
            .map_err(|_| DocumentCatchUpError::DocumentOwnerUnavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| DocumentCatchUpError::DocumentOwnerUnavailable)?;
        Ok(self
            .store()
            .documents()
            .get(descriptor.account_id, descriptor.document_id)?
            .map_or(
                LocalDocumentSnapshot {
                    revision: None,
                    heads: Vec::new(),
                },
                |snapshot| LocalDocumentSnapshot {
                    revision: Some(snapshot.revision),
                    heads: snapshot.heads,
                },
            ))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct LocalDocumentSnapshot {
    revision: Option<u64>,
    heads: Vec<[u8; 32]>,
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentCatchUpError {
    #[error("sync offer count exceeds limit: {actual} > {limit}")]
    OfferLimit { actual: usize, limit: usize },
    #[error("local sync budget is invalid")]
    InvalidLocalBudget,
    #[error("document owner is unavailable")]
    DocumentOwnerUnavailable,
    #[error("local document changed while planning sync")]
    DocumentChanged,
    #[error("duplicate sync offer for device {device_id:?} generation {device_generation}")]
    DuplicatePeerOffer {
        device_id: DeviceId,
        device_generation: u32,
    },
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
}
