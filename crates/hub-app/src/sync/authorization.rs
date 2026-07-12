use std::collections::BTreeMap;

use hub_core::{
    bounded::BoundedVec,
    device_sync::SyncBudgetV1,
    device_sync_v2::{SyncOpenV2, SyncOpenV2ShapeError},
    document_v2::SyncDocumentDescriptorV2,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::{DeviceManifestV1, TransportBindingV1},
    wire::WireVersionV2,
};

use super::AccountDocumentDescriptor;
use crate::PersistedAccountRebuild;

#[derive(Debug, PartialEq, Eq)]
pub struct AuthorizedPeerContext {
    account_id: AccountId,
    manifest_id: ManifestId,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
    authenticated_endpoint_id: IrohEndpointId,
    addressing_generation: u32,
}

pub(crate) type CurrentTransportBindings = BTreeMap<(DeviceId, u32), TransportBindingV1>;

pub(crate) struct AccountAuthorityOwner {
    account_id: AccountId,
    current_manifest: DeviceManifestV1,
    current_bindings: CurrentTransportBindings,
    durable_governance_frontier: Vec<GovernanceOpId>,
}

impl AccountAuthorityOwner {
    pub(crate) fn new(
        rebuilt: &PersistedAccountRebuild,
        current_bindings: CurrentTransportBindings,
    ) -> Result<Self, AuthorizedPeerError> {
        let snapshot = rebuilt.account.snapshot();
        validate_binding_set(&snapshot.id_body.manifest, &current_bindings)?;
        Ok(Self {
            account_id: snapshot.id_body.account_id,
            current_manifest: snapshot.id_body.manifest.clone(),
            current_bindings,
            durable_governance_frontier: rebuilt.durable_governance_frontier.clone(),
        })
    }

    pub(crate) fn install_full_rebuild(
        &mut self,
        rebuilt: &PersistedAccountRebuild,
        current_bindings: CurrentTransportBindings,
    ) -> Result<(), AuthorizedPeerError> {
        let snapshot = rebuilt.account.snapshot();
        validate_binding_set(&snapshot.id_body.manifest, &current_bindings)?;
        self.install_manifest(snapshot.id_body.account_id, &snapshot.id_body.manifest)?;
        self.current_bindings = current_bindings;
        self.durable_governance_frontier = rebuilt.durable_governance_frontier.clone();
        Ok(())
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

    fn install_manifest(
        &mut self,
        account_id: AccountId,
        manifest: &DeviceManifestV1,
    ) -> Result<(), AuthorizedPeerError> {
        if account_id != self.account_id || manifest.id_body.account_id != self.account_id {
            return Err(AuthorizedPeerError::CurrentViewInvalid);
        }
        let current_generation = self.current_manifest.id_body.generation;
        let next_generation = manifest.id_body.generation;
        if next_generation < current_generation {
            return Err(AuthorizedPeerError::ManifestRollback);
        }
        if next_generation == current_generation
            && manifest.manifest_id != self.current_manifest.manifest_id
        {
            return Err(AuthorizedPeerError::ManifestEpochConflict);
        }
        if next_generation > current_generation {
            self.current_manifest = manifest.clone();
        }
        Ok(())
    }

    pub(crate) fn authorize_peer(
        &self,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        authenticated_endpoint_id: IrohEndpointId,
    ) -> Result<AuthorizedPeerContext, AuthorizedPeerError> {
        find_active_peer(
            &self.current_manifest,
            peer_device_id,
            peer_device_generation,
        )?;
        let binding = self.current_binding(peer_device_id, peer_device_generation)?;
        if binding.unsigned.iroh_endpoint_id != authenticated_endpoint_id {
            return Err(AuthorizedPeerError::EndpointMismatch);
        }
        Ok(AuthorizedPeerContext {
            account_id: self.account_id,
            manifest_id: self.current_manifest.manifest_id,
            peer_device_id,
            peer_device_generation,
            authenticated_endpoint_id,
            addressing_generation: binding.unsigned.addressing_generation,
        })
    }

    pub(crate) fn build_open(
        &self,
        local_device_id: DeviceId,
        local_device_generation: u32,
        descriptor: &AccountDocumentDescriptor,
        advertised_heads: Vec<[u8; 32]>,
        budget: SyncBudgetV1,
    ) -> Result<SyncOpenV2, AuthorizedPeerError> {
        descriptor
            .validate()
            .map_err(|_| AuthorizedPeerError::DocumentMismatch)?;
        self.build_open_descriptor(
            local_device_id,
            local_device_generation,
            descriptor.account_id,
            descriptor.document_id,
            SyncDocumentDescriptorV2::account_v1(descriptor.body.clone()),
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
        document: SyncDocumentDescriptorV2,
        advertised_heads: Vec<[u8; 32]>,
        budget: SyncBudgetV1,
    ) -> Result<SyncOpenV2, AuthorizedPeerError> {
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
        let open = SyncOpenV2 {
            version: WireVersionV2::new(),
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
        open: &SyncOpenV2,
        descriptor: &AccountDocumentDescriptor,
        local_budget: SyncBudgetV1,
    ) -> Result<NegotiatedSyncBudget, AuthorizedPeerError> {
        descriptor
            .validate()
            .map_err(|_| AuthorizedPeerError::DocumentMismatch)?;
        self.validate_open_descriptor(
            context,
            open,
            descriptor.account_id,
            descriptor.document_id,
            &SyncDocumentDescriptorV2::account_v1(descriptor.body.clone()),
            local_budget,
        )
    }

    pub(crate) fn validate_open_descriptor(
        &self,
        context: &AuthorizedPeerContext,
        open: &SyncOpenV2,
        account_id: AccountId,
        document_id: hub_core::ids::DocumentId,
        document: &SyncDocumentDescriptorV2,
        local_budget: SyncBudgetV1,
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
        Ok(NegotiatedSyncBudget(SyncBudgetV1 {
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

    pub(crate) fn revalidate(
        &self,
        context: &AuthorizedPeerContext,
    ) -> Result<(), AuthorizedPeerError> {
        if context.account_id != self.account_id
            || context.manifest_id != self.current_manifest.manifest_id
        {
            return Err(AuthorizedPeerError::CurrentManifestChanged);
        }
        find_active_peer(
            &self.current_manifest,
            context.peer_device_id,
            context.peer_device_generation,
        )?;
        let binding =
            self.current_binding(context.peer_device_id, context.peer_device_generation)?;
        if binding.unsigned.iroh_endpoint_id != context.authenticated_endpoint_id {
            return Err(AuthorizedPeerError::EndpointMismatch);
        }
        if binding.unsigned.addressing_generation != context.addressing_generation {
            return Err(AuthorizedPeerError::CurrentBindingChanged);
        }
        Ok(())
    }

    pub(crate) fn active_peer(
        &self,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<&hub_core::manifest::ActiveDeviceEntryV1, AuthorizedPeerError> {
        find_active_peer(&self.current_manifest, device_id, device_generation)
    }

    pub(crate) fn install_current_binding(
        &mut self,
        binding: TransportBindingV1,
    ) -> Result<(), AuthorizedPeerError> {
        let selector = (
            binding.unsigned.device_id,
            binding.unsigned.device_generation,
        );
        let active = self.active_peer(selector.0, selector.1)?;
        if binding.unsigned.account_id != self.account_id
            || binding.unsigned.account_id != active.transport_binding.unsigned.account_id
        {
            return Err(AuthorizedPeerError::BindingSelectorMismatch);
        }
        let current = self
            .current_bindings
            .get(&selector)
            .ok_or(AuthorizedPeerError::BindingSetIncomplete)?;
        match binding
            .unsigned
            .addressing_generation
            .cmp(&current.unsigned.addressing_generation)
        {
            std::cmp::Ordering::Less => Err(AuthorizedPeerError::AddressingRollback),
            std::cmp::Ordering::Equal if binding != *current => {
                Err(AuthorizedPeerError::AddressingConflict)
            }
            std::cmp::Ordering::Equal => Ok(()),
            std::cmp::Ordering::Greater => {
                self.current_bindings.insert(selector, binding);
                Ok(())
            }
        }
    }

    fn current_binding(
        &self,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<&TransportBindingV1, AuthorizedPeerError> {
        self.current_bindings
            .get(&(device_id, device_generation))
            .ok_or(AuthorizedPeerError::BindingSetIncomplete)
    }
}

fn validate_binding_set(
    manifest: &DeviceManifestV1,
    bindings: &CurrentTransportBindings,
) -> Result<(), AuthorizedPeerError> {
    if bindings.len() != manifest.id_body.active_devices.len() {
        return Err(AuthorizedPeerError::BindingSetIncomplete);
    }
    for entry in manifest.id_body.active_devices.as_slice() {
        let binding = bindings
            .get(&(entry.device_id, entry.device_generation))
            .ok_or(AuthorizedPeerError::BindingSetIncomplete)?;
        if binding.unsigned.account_id != manifest.id_body.account_id
            || binding.unsigned.device_id != entry.device_id
            || binding.unsigned.device_generation != entry.device_generation
            || binding.unsigned.addressing_generation
                < entry.transport_binding.unsigned.addressing_generation
        {
            return Err(AuthorizedPeerError::BindingSelectorMismatch);
        }
    }
    for (index, binding) in bindings.values().enumerate() {
        if bindings
            .values()
            .skip(index + 1)
            .any(|other| binding.unsigned.iroh_endpoint_id == other.unsigned.iroh_endpoint_id)
        {
            return Err(AuthorizedPeerError::EndpointReuse);
        }
    }
    Ok(())
}

fn find_active_peer(
    manifest: &DeviceManifestV1,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
) -> Result<&hub_core::manifest::ActiveDeviceEntryV1, AuthorizedPeerError> {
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

    #[must_use]
    pub const fn addressing_generation(&self) -> u32 {
        self.addressing_generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NegotiatedSyncBudget(SyncBudgetV1);

impl NegotiatedSyncBudget {
    #[must_use]
    pub const fn get(self) -> SyncBudgetV1 {
        self.0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthorizedPeerError {
    #[error("current account view is internally inconsistent")]
    CurrentViewInvalid,
    #[error("account manifest generation cannot move backward")]
    ManifestRollback,
    #[error("account manifest changed without advancing its generation")]
    ManifestEpochConflict,
    #[error("current account manifest changed after peer authorization")]
    CurrentManifestChanged,
    #[error("durable governance changed after the account authority rebuild")]
    DurableGovernanceChanged,
    #[error("peer device generation is not active in the current manifest")]
    PeerNotActive,
    #[error("authenticated Iroh endpoint does not match the active device binding")]
    EndpointMismatch,
    #[error("current transport binding changed after peer authorization")]
    CurrentBindingChanged,
    #[error("active device generations reuse an Iroh EndpointId")]
    EndpointReuse,
    #[error("current transport binding set does not cover every active device")]
    BindingSetIncomplete,
    #[error("transport binding selector does not match the active device")]
    BindingSelectorMismatch,
    #[error("transport addressing generation cannot move backward")]
    AddressingRollback,
    #[error("equal transport addressing generations contain different bindings")]
    AddressingConflict,
    #[error("sync-open peer selector does not match the authorized context")]
    PeerSelectorMismatch,
    #[error("sync-open document does not match the authorized local document")]
    DocumentMismatch,
    #[error("sync-open shape is invalid: {0}")]
    InvalidOpen(SyncOpenV2ShapeError),
    #[error("local sync budget is invalid: {0}")]
    InvalidLocalBudget(hub_core::device_sync::SyncOpenShapeError),
    #[error("local persisted document heads exceed the V2 sync-open limit")]
    InvalidAdvertisedHeads,
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        governance::{DocumentIdBodyV1, ScopeIdBodyV1, derive_scope_id},
        ids::MailboxInboxId,
        manifest::{
            ActiveDeviceEntryV1, ActiveDevicesV1, DirectAddressesV1, ManifestIdBodyV1, RelayUrlsV1,
            TransportBindingUnsignedV1, TransportBindingV1, derive_manifest_id,
        },
        wire::{
            DocumentKindV1, Ed25519PublicKeyV1, Ed25519SignatureV1, WireVersionV1,
            X25519PublicKeyV1,
        },
    };

    use super::*;

    fn descriptor() -> AccountDocumentDescriptor {
        let account_id = AccountId::from_bytes([1; 32]);
        AccountDocumentDescriptor::new(
            account_id,
            DocumentIdBodyV1 {
                version: WireVersionV1::new(),
                scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap(),
                document_kind: DocumentKindV1::ACCOUNT_CORE,
                partition: 0,
                generation: 1,
            },
        )
        .unwrap()
    }

    fn manifest(generation: u32, include_peer: bool) -> DeviceManifestV1 {
        let account_id = AccountId::from_bytes([1; 32]);
        let device_id = DeviceId::from_bytes([3; 32]);
        let devices = include_peer
            .then(|| ActiveDeviceEntryV1 {
                device_id,
                device_generation: 4,
                signing_public_key: Ed25519PublicKeyV1::from_bytes([6; 32]),
                encryption_public_key: X25519PublicKeyV1::from_bytes([7; 32]),
                transport_binding: TransportBindingV1 {
                    version: WireVersionV1::new(),
                    unsigned: TransportBindingUnsignedV1 {
                        version: WireVersionV1::new(),
                        account_id,
                        device_id,
                        device_generation: 4,
                        iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
                        addressing_generation: 1,
                        direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                        relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
                    },
                    device_signature: Ed25519SignatureV1::from_bytes([8; 64]),
                },
            })
            .into_iter()
            .collect();
        let id_body = ManifestIdBodyV1 {
            version: WireVersionV1::new(),
            account_id,
            generation,
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            active_devices: ActiveDevicesV1::new(devices).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([9; 32]),
        };
        DeviceManifestV1 {
            version: WireVersionV1::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn owner(manifest: DeviceManifestV1) -> AccountAuthorityOwner {
        let current_bindings = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|entry| {
                (
                    (entry.device_id, entry.device_generation),
                    entry.transport_binding.clone(),
                )
            })
            .collect();
        AccountAuthorityOwner {
            account_id: manifest.id_body.account_id,
            current_manifest: manifest,
            current_bindings,
            durable_governance_frontier: Vec::new(),
        }
    }

    fn open(manifest_id: ManifestId) -> SyncOpenV2 {
        let descriptor = descriptor();
        SyncOpenV2 {
            version: WireVersionV2::new(),
            account_id: descriptor.account_id,
            document_id: descriptor.document_id,
            document: SyncDocumentDescriptorV2::account_v1(descriptor.body),
            manifest_id,
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 4,
            advertised_heads: BoundedVec::new(Vec::new()).unwrap(),
            budget: SyncBudgetV1::profile_maximum(),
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
                SyncBudgetV1::profile_maximum(),
            )
            .unwrap()
            .get();
        assert_eq!(
            negotiated.max_message_bytes,
            remote.budget.max_message_bytes
        );
    }

    #[test]
    fn revoke_advance_invalidates_cached_context_and_blocks_rollback() {
        let old = manifest(1, true);
        let mut owner = owner(old.clone());
        let context = owner
            .authorize_peer(
                DeviceId::from_bytes([3; 32]),
                4,
                IrohEndpointId::from_bytes([5; 32]),
            )
            .unwrap();
        owner
            .install_manifest(AccountId::from_bytes([1; 32]), &manifest(2, false))
            .unwrap();
        assert!(matches!(
            owner.revalidate(&context),
            Err(AuthorizedPeerError::CurrentManifestChanged)
        ));
        assert!(matches!(
            owner.install_manifest(AccountId::from_bytes([1; 32]), &old),
            Err(AuthorizedPeerError::ManifestRollback)
        ));
    }

    #[test]
    fn same_generation_manifest_fork_is_rejected() {
        let mut owner = owner(manifest(1, true));
        assert!(matches!(
            owner.install_manifest(AccountId::from_bytes([1; 32]), &manifest(1, false)),
            Err(AuthorizedPeerError::ManifestEpochConflict)
        ));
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
    fn addressing_update_invalidates_context_and_rejects_rollback_or_conflict() {
        let mut owner = owner(manifest(1, true));
        let context = owner
            .authorize_peer(
                DeviceId::from_bytes([3; 32]),
                4,
                IrohEndpointId::from_bytes([5; 32]),
            )
            .unwrap();
        let mut update = owner
            .current_binding(DeviceId::from_bytes([3; 32]), 4)
            .unwrap()
            .clone();
        update.unsigned.addressing_generation = 2;
        owner.install_current_binding(update.clone()).unwrap();
        assert!(matches!(
            owner.revalidate(&context),
            Err(AuthorizedPeerError::CurrentBindingChanged)
        ));

        let mut conflict = update.clone();
        conflict.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([10; 32]);
        assert!(matches!(
            owner.install_current_binding(conflict),
            Err(AuthorizedPeerError::AddressingConflict)
        ));

        let mut rollback = update;
        rollback.unsigned.addressing_generation = 1;
        assert!(matches!(
            owner.install_current_binding(rollback),
            Err(AuthorizedPeerError::AddressingRollback)
        ));
    }

    #[test]
    fn endpoint_rotation_authorizes_only_new_authenticated_endpoint() {
        let mut owner = owner(manifest(1, true));
        let mut update = owner
            .current_binding(DeviceId::from_bytes([3; 32]), 4)
            .unwrap()
            .clone();
        update.unsigned.addressing_generation = 2;
        update.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([12; 32]);
        owner.install_current_binding(update).unwrap();

        assert!(matches!(
            owner.authorize_peer(
                DeviceId::from_bytes([3; 32]),
                4,
                IrohEndpointId::from_bytes([5; 32]),
            ),
            Err(AuthorizedPeerError::EndpointMismatch)
        ));
        assert_eq!(
            owner
                .authorize_peer(
                    DeviceId::from_bytes([3; 32]),
                    4,
                    IrohEndpointId::from_bytes([12; 32]),
                )
                .unwrap()
                .addressing_generation(),
            2
        );
    }

    #[test]
    fn selected_binding_set_rejects_endpoint_aliases() {
        let mut current_manifest = manifest(1, true);
        let first = current_manifest.id_body.active_devices.as_slice()[0].clone();
        let mut second = first.clone();
        second.device_id = DeviceId::from_bytes([13; 32]);
        second.device_generation = 1;
        second.signing_public_key = Ed25519PublicKeyV1::from_bytes([14; 32]);
        second.encryption_public_key = X25519PublicKeyV1::from_bytes([15; 32]);
        second.transport_binding.unsigned.device_id = second.device_id;
        second.transport_binding.unsigned.device_generation = second.device_generation;
        second.transport_binding.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([16; 32]);
        current_manifest.id_body.active_devices =
            ActiveDevicesV1::new(vec![first.clone(), second.clone()]).unwrap();
        current_manifest.manifest_id = derive_manifest_id(&current_manifest.id_body).unwrap();
        let mut selected = CurrentTransportBindings::from([
            (
                (first.device_id, first.device_generation),
                first.transport_binding,
            ),
            (
                (second.device_id, second.device_generation),
                second.transport_binding,
            ),
        ]);
        selected
            .get_mut(&(second.device_id, second.device_generation))
            .unwrap()
            .unsigned
            .iroh_endpoint_id = IrohEndpointId::from_bytes([5; 32]);

        assert!(matches!(
            validate_binding_set(&current_manifest, &selected),
            Err(AuthorizedPeerError::EndpointReuse)
        ));
    }
}
