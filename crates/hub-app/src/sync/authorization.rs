use hub_core::{
    bounded::BoundedVec,
    device_sync::SyncBudget,
    device_sync::{SyncOpen, SyncOpenShapeError},
    document::SyncDocumentDescriptor,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::DeviceManifest,
    wire::WireVersion,
};

use super::AccountDocumentDescriptor;

#[derive(Debug, PartialEq, Eq)]
pub struct AuthorizedPeerContext {
    account_id: AccountId,
    manifest_id: ManifestId,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
    authenticated_endpoint_id: IrohEndpointId,
}

pub(crate) struct AuthorizedManifestRefreshRequester<'a> {
    active: &'a hub_core::manifest::ActiveDeviceEntry,
}

impl AuthorizedManifestRefreshRequester<'_> {
    pub(crate) const fn active(&self) -> &hub_core::manifest::ActiveDeviceEntry {
        self.active
    }
}

pub(crate) struct AccountAuthorityOwner {
    account_id: AccountId,
    current_manifest: DeviceManifest,
    durable_governance_frontier: Vec<GovernanceOpId>,
}

impl AccountAuthorityOwner {
    pub(crate) fn from_governance_authority(
        authority: &hub_viewbase::GovernanceAuthoritySnapshot,
        durable_governance_frontier: Vec<GovernanceOpId>,
    ) -> Result<Self, AuthorizedPeerError> {
        let manifest = authority.manifest();
        if manifest.id_body.governance_heads.as_slice() != durable_governance_frontier {
            return Err(AuthorizedPeerError::DurableGovernanceChanged);
        }
        Ok(Self {
            account_id: manifest.id_body.account_id,
            current_manifest: manifest.clone(),
            durable_governance_frontier,
        })
    }

    pub(crate) fn ensure_durable_frontier(
        &self,
        durable_frontier: &[GovernanceOpId],
    ) -> Result<(), AuthorizedPeerError> {
        if durable_frontier != self.durable_governance_frontier {
            return Err(AuthorizedPeerError::DurableGovernanceChanged);
        }
        Ok(())
    }

    pub(crate) fn authorize_peer(
        &self,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        authenticated_endpoint_id: IrohEndpointId,
    ) -> Result<AuthorizedPeerContext, AuthorizedPeerError> {
        let active = find_active_peer(
            &self.current_manifest,
            peer_device_id,
            peer_device_generation,
        )?;
        if active.iroh_endpoint_id != authenticated_endpoint_id {
            return Err(AuthorizedPeerError::EndpointMismatch);
        }
        Ok(AuthorizedPeerContext {
            account_id: self.account_id,
            manifest_id: self.current_manifest.manifest_id,
            peer_device_id,
            peer_device_generation,
            authenticated_endpoint_id,
        })
    }

    pub(crate) fn build_open(
        &self,
        local_device_id: DeviceId,
        local_device_generation: u32,
        descriptor: &AccountDocumentDescriptor,
        advertised_heads: Vec<[u8; 32]>,
        budget: SyncBudget,
    ) -> Result<SyncOpen, AuthorizedPeerError> {
        descriptor
            .validate()
            .map_err(|_| AuthorizedPeerError::DocumentMismatch)?;
        self.build_open_descriptor(
            local_device_id,
            local_device_generation,
            descriptor.account_id,
            descriptor.document_id,
            SyncDocumentDescriptor::account(descriptor.body.clone()),
            advertised_heads,
            budget,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_open_descriptor(
        &self,
        local_device_id: DeviceId,
        local_device_generation: u32,
        account_id: AccountId,
        document_id: hub_core::ids::DocumentId,
        document: SyncDocumentDescriptor,
        advertised_heads: Vec<[u8; 32]>,
        budget: SyncBudget,
    ) -> Result<SyncOpen, AuthorizedPeerError> {
        find_active_peer(
            &self.current_manifest,
            local_device_id,
            local_device_generation,
        )?;
        if account_id != self.account_id || document.derive_document_id().ok() != Some(document_id)
        {
            return Err(AuthorizedPeerError::DocumentMismatch);
        }
        budget
            .validate()
            .map_err(AuthorizedPeerError::InvalidLocalBudget)?;
        let advertised_heads = BoundedVec::new(advertised_heads)
            .map_err(|_| AuthorizedPeerError::InvalidAdvertisedHeads)?;
        let open = SyncOpen {
            // Level 1 is the default and is omitted; a later level is sent so
            // a build that does not know it refuses the open.
            ext: hub_core::device_sync::SyncOpenExt::default(),
            version: WireVersion::new(),
            account_id,
            document_id,
            document,
            manifest_id: self.current_manifest.manifest_id,
            device_id: local_device_id,
            device_generation: local_device_generation,
            advertised_heads,
            budget,
        };
        open.validate_shape()
            .map_err(AuthorizedPeerError::InvalidOpen)?;
        Ok(open)
    }

    pub(crate) fn validate_open(
        &self,
        context: &AuthorizedPeerContext,
        open: &SyncOpen,
        descriptor: &AccountDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<NegotiatedSyncBudget, AuthorizedPeerError> {
        descriptor
            .validate()
            .map_err(|_| AuthorizedPeerError::DocumentMismatch)?;
        self.validate_open_descriptor(
            context,
            open,
            descriptor.account_id,
            descriptor.document_id,
            &SyncDocumentDescriptor::account(descriptor.body.clone()),
            local_budget,
        )
    }

    pub(crate) fn validate_open_descriptor(
        &self,
        context: &AuthorizedPeerContext,
        open: &SyncOpen,
        account_id: AccountId,
        document_id: hub_core::ids::DocumentId,
        document: &SyncDocumentDescriptor,
        local_budget: SyncBudget,
    ) -> Result<NegotiatedSyncBudget, AuthorizedPeerError> {
        self.revalidate(context)?;
        open.validate_shape()
            .map_err(AuthorizedPeerError::InvalidOpen)?;
        local_budget
            .validate()
            .map_err(AuthorizedPeerError::InvalidLocalBudget)?;
        if open.account_id != context.account_id
            || open.manifest_id != context.manifest_id
            || open.device_id != context.peer_device_id
            || open.device_generation != context.peer_device_generation
        {
            return Err(AuthorizedPeerError::PeerSelectorMismatch);
        }
        if account_id != context.account_id
            || open.document_id != document_id
            || &open.document != document
            || document.derive_document_id().ok() != Some(document_id)
        {
            return Err(AuthorizedPeerError::DocumentMismatch);
        }
        Ok(NegotiatedSyncBudget(SyncBudget {
            max_message_bytes: local_budget
                .max_message_bytes
                .min(open.budget.max_message_bytes),
            max_session_bytes: local_budget
                .max_session_bytes
                .min(open.budget.max_session_bytes),
            max_session_changes: local_budget
                .max_session_changes
                .min(open.budget.max_session_changes),
            max_session_duration_ms: local_budget
                .max_session_duration_ms
                .min(open.budget.max_session_duration_ms),
        }))
    }

    /// The (device, generation) pairs active in the current manifest.
    pub(crate) fn active_devices(&self) -> Vec<(DeviceId, u32)> {
        self.current_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| (entry.device_id, entry.device_generation))
            .collect()
    }

    pub(crate) fn revalidate(
        &self,
        context: &AuthorizedPeerContext,
    ) -> Result<(), AuthorizedPeerError> {
        if context.account_id != self.account_id
            || context.manifest_id != self.current_manifest.manifest_id
        {
            return Err(AuthorizedPeerError::CurrentManifestChanged);
        }
        let active = find_active_peer(
            &self.current_manifest,
            context.peer_device_id,
            context.peer_device_generation,
        )?;
        if active.iroh_endpoint_id != context.authenticated_endpoint_id {
            return Err(AuthorizedPeerError::EndpointMismatch);
        }
        Ok(())
    }

    pub(crate) fn active_peer(
        &self,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<&hub_core::manifest::ActiveDeviceEntry, AuthorizedPeerError> {
        find_active_peer(&self.current_manifest, device_id, device_generation)
    }

    pub(crate) fn authorize_manifest_refresh_requester(
        &self,
        manifest_id: ManifestId,
        device_id: DeviceId,
        device_generation: u32,
        endpoint_id: IrohEndpointId,
    ) -> Result<AuthorizedManifestRefreshRequester<'_>, AuthorizedPeerError> {
        if self.current_manifest.manifest_id != manifest_id {
            return Err(AuthorizedPeerError::CurrentManifestChanged);
        }
        let active = self.active_peer(device_id, device_generation)?;
        if active.iroh_endpoint_id != endpoint_id {
            return Err(AuthorizedPeerError::EndpointMismatch);
        }
        Ok(AuthorizedManifestRefreshRequester { active })
    }
}

fn find_active_peer(
    manifest: &DeviceManifest,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
) -> Result<&hub_core::manifest::ActiveDeviceEntry, AuthorizedPeerError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == peer_device_id && entry.device_generation == peer_device_generation
        })
        .ok_or(AuthorizedPeerError::PeerNotActive)
}

impl AuthorizedPeerContext {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub const fn peer_device_id(&self) -> DeviceId {
        self.peer_device_id
    }

    #[must_use]
    pub const fn peer_device_generation(&self) -> u32 {
        self.peer_device_generation
    }

    #[must_use]
    pub const fn authenticated_endpoint_id(&self) -> IrohEndpointId {
        self.authenticated_endpoint_id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NegotiatedSyncBudget(SyncBudget);

impl NegotiatedSyncBudget {
    #[must_use]
    pub const fn get(self) -> SyncBudget {
        self.0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthorizedPeerError {
    #[error("current account view is internally inconsistent")]
    CurrentViewInvalid,
    #[error("current account manifest changed after peer authorization")]
    CurrentManifestChanged,
    #[error("durable governance changed after the account authority rebuild")]
    DurableGovernanceChanged,
    #[error("peer device generation is not active in the current manifest")]
    PeerNotActive,
    #[error("authenticated Iroh endpoint does not match the active device binding")]
    EndpointMismatch,
    #[error("sync-open peer selector does not match the authorized context")]
    PeerSelectorMismatch,
    #[error("sync-open document does not match the authorized local document")]
    DocumentMismatch,
    #[error("sync-open shape is invalid: {0}")]
    InvalidOpen(SyncOpenShapeError),
    #[error("local sync budget is invalid: {0}")]
    InvalidLocalBudget(hub_core::device_sync::SyncOpenShapeError),
    #[error("local persisted document heads exceed the sync-open limit")]
    InvalidAdvertisedHeads,
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        manifest::{ActiveDeviceEntry, ActiveDevices, ManifestIdBody, derive_manifest_id},
        wire::{DocumentKind, Ed25519PublicKey, WireVersion, X25519PublicKey},
    };

    use super::*;

    fn descriptor() -> AccountDocumentDescriptor {
        let account_id = AccountId::from_bytes([1; 32]);
        AccountDocumentDescriptor::new(
            account_id,
            DocumentIdBody {
                version: WireVersion::new(),
                scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
                document_kind: DocumentKind::ACCOUNT_CORE,
                partition: 0,
                generation: 1,
            },
        )
        .unwrap()
    }

    fn manifest(generation: u32, include_peer: bool) -> DeviceManifest {
        let account_id = AccountId::from_bytes([1; 32]);
        let device_id = DeviceId::from_bytes([3; 32]);
        let devices = include_peer
            .then(|| ActiveDeviceEntry {
                device_id,
                device_generation: 4,
                signing_public_key: Ed25519PublicKey::from_bytes([6; 32]),
                encryption_public_key: X25519PublicKey::from_bytes([7; 32]),
                iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
            })
            .into_iter()
            .collect();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation,
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(devices).unwrap(),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn owner(manifest: DeviceManifest) -> AccountAuthorityOwner {
        AccountAuthorityOwner {
            account_id: manifest.id_body.account_id,
            current_manifest: manifest,
            durable_governance_frontier: Vec::new(),
        }
    }

    fn open(manifest_id: ManifestId) -> SyncOpen {
        let descriptor = descriptor();
        SyncOpen {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: descriptor.account_id,
            document_id: descriptor.document_id,
            document: SyncDocumentDescriptor::account(descriptor.body),
            manifest_id,
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 4,
            advertised_heads: BoundedVec::new(Vec::new()).unwrap(),
            budget: SyncBudget::profile_maximum(),
        }
    }

    #[test]
    fn owner_negotiates_valid_open() {
        let owner = owner(manifest(1, true));
        let context = owner
            .authorize_peer(
                DeviceId::from_bytes([3; 32]),
                4,
                IrohEndpointId::from_bytes([5; 32]),
            )
            .unwrap();
        let mut remote = open(owner.current_manifest.manifest_id);
        remote.budget.max_message_bytes /= 2;
        let negotiated = owner
            .validate_open(
                &context,
                &remote,
                &descriptor(),
                SyncBudget::profile_maximum(),
            )
            .unwrap()
            .get();
        assert_eq!(
            negotiated.max_message_bytes,
            remote.budget.max_message_bytes
        );
    }

    /// FC-06: a peer advertising above the local profile succeeds, and the session uses the
    /// local profile's values.
    #[test]
    fn a_higher_remote_budget_is_accepted_and_clamped_to_local() {
        let owner = owner(manifest(1, true));
        let context = owner
            .authorize_peer(
                DeviceId::from_bytes([3; 32]),
                4,
                IrohEndpointId::from_bytes([5; 32]),
            )
            .unwrap();
        let local = SyncBudget::profile_maximum();
        let mut remote = open(owner.current_manifest.manifest_id);
        remote.budget = SyncBudget {
            max_message_bytes: local.max_message_bytes.saturating_add(1),
            max_session_bytes: local.max_session_bytes.saturating_add(1),
            max_session_changes: local.max_session_changes.saturating_add(1),
            max_session_duration_ms: local.max_session_duration_ms.saturating_add(1),
        };
        let negotiated = owner
            .validate_open(&context, &remote, &descriptor(), local)
            .unwrap()
            .get();
        assert_eq!(negotiated, local);
    }

    #[test]
    fn the_author_omits_the_default_automerge_level() {
        let owner = owner(manifest(1, true));
        let open = owner
            .build_open(
                DeviceId::from_bytes([3; 32]),
                4,
                &descriptor(),
                Vec::new(),
                SyncBudget::profile_maximum(),
            )
            .unwrap();
        assert!(open.ext.automerge_format_level.is_none());
        assert!(open.ext.unknown.is_empty());
    }

    #[test]
    fn durable_governance_change_invalidates_owner() {
        let owner = owner(manifest(1, true));
        assert!(matches!(
            owner.ensure_durable_frontier(&[GovernanceOpId::from_bytes([11; 32])]),
            Err(AuthorizedPeerError::DurableGovernanceChanged)
        ));
    }

    #[test]
    fn revoked_peer_is_not_authorized_for_sync() {
        let owner = owner(manifest(2, false));
        assert!(matches!(
            owner.authorize_peer(
                DeviceId::from_bytes([3; 32]),
                4,
                IrohEndpointId::from_bytes([5; 32]),
            ),
            Err(AuthorizedPeerError::PeerNotActive)
        ));
    }
}
