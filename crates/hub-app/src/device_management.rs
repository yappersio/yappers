use std::time::Duration;

use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, OperationId},
    relationship_smt::{
        RelationshipLaneFreezeOpening, RelationshipLaneHead, RelationshipLaneMap,
        derive_relationship_lane_map_key,
    },
    room_cutoff::{
        RoomAuthorLaneHead, RoomGenesisAuthorityHead, RoomGenesisFreezeOpening,
        RoomLaneFreezeOpening, RoomLaneMap, derive_room_genesis_map_key, derive_room_lane_map_key,
    },
    wire::WireVersion,
};
use hub_crypto::RootVaultSession;
use hub_store::{
    AppendRevokeWithManifestAndFreezesInput, PreparedRevokeAccountEvidence,
    RelationshipDocumentDescriptor, RelationshipFreezePublication, RoomFreezePublication,
    RoomGenesisFreezePublication, SourceSelector,
};
use hub_viewbase::{
    CompleteGovernance, CompleteGovernanceError, ManifestCatalog, ManifestCatalogError,
    validate_complete_governance,
};

use crate::{
    AccountViewPublicationError, HubAccountRebuildError, HubApp, LocalAccountActivationError,
    PairingRootAuthorizationError, RebuildAccountViewError,
    pairing_authorization::{GovernanceSnapshot, load_current_governance},
};

const ROOT_REVOKE_SESSION_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceAuthorityStatus {
    Active,
    Revoked,
    Conflict,
    Inactive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountDevice {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub status: DeviceAuthorityStatus,
    pub is_local: bool,
    pub iroh_endpoint_id: Option<IrohEndpointId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountDeviceList {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub devices: Vec<AccountDevice>,
}

pub struct PreparedDeviceRevoke {
    account_id: AccountId,
    target_device_id: DeviceId,
    target_device_generation: u32,
    frozen_seq: u64,
    frozen_head: Option<OperationId>,
    relationship_freezes: Vec<PreparedRelationshipFreeze>,
    room_freezes: Vec<PreparedRoomFreeze>,
    room_genesis_freezes: Vec<PreparedRoomGenesisFreeze>,
    account_documents: Vec<hub_core::governance::DocumentIdBody>,
    account_evidence: PreparedRevokeAccountEvidence,
    governance: GovernanceSnapshot,
}

struct PreparedRelationshipFreeze {
    lane_head: RelationshipLaneHead,
    descriptor: RelationshipDocumentDescriptor,
    expected_revision: u64,
}

struct PreparedRoomFreeze {
    room_id: hub_core::ids::RoomId,
    lane_head: RoomAuthorLaneHead,
    expected_room_core_revision: u64,
}

struct PreparedRoomGenesisFreeze {
    room_id: hub_core::ids::RoomId,
    genesis_head: RoomGenesisAuthorityHead,
    expected_room_core_revision: u64,
}

impl PreparedDeviceRevoke {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn target_device_id(&self) -> DeviceId {
        self.target_device_id
    }

    #[must_use]
    pub const fn target_device_generation(&self) -> u32 {
        self.target_device_generation
    }

    #[must_use]
    pub const fn frozen_seq(&self) -> u64 {
        self.frozen_seq
    }

    #[must_use]
    pub const fn frozen_head(&self) -> Option<OperationId> {
        self.frozen_head
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRevokeReport {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub governance_op_id: GovernanceOpId,
    pub manifest_id: ManifestId,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
    pub view_refresh_degraded: bool,
}

pub struct DeviceManagementUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> DeviceManagementUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub fn list(&self) -> Result<AccountDeviceList, DeviceManagementError> {
        let identity = self
            .app
            .activate_local_account()?
            .ok_or(DeviceManagementError::AccountNotInitialized)?;
        let governance = load_current_governance(self.app.store(), identity.account_id())?;
        Self::list_from_complete(identity, governance.complete())
    }

    pub(crate) fn list_from_projection_source(
        &self,
        identity: hub_store::LocalIdentity,
        governance_frontier: &[GovernanceOpId],
        governance_operations: &[hub_core::governance::RootGovernanceEnvelope],
    ) -> Result<AccountDeviceList, DeviceManagementError> {
        let complete = validate_complete_governance(identity.account_id(), governance_operations)?;
        if complete.reduction().governance_heads.as_slice() != governance_frontier {
            return Err(DeviceManagementError::InvalidCurrentGovernance);
        }
        Self::list_from_complete(identity, &complete)
    }

    fn list_from_complete(
        identity: hub_store::LocalIdentity,
        complete: &CompleteGovernance,
    ) -> Result<AccountDeviceList, DeviceManagementError> {
        let manifest = complete.authority_snapshot()?.manifest().clone();
        let devices = complete
            .reduction()
            .devices
            .iter()
            .flat_map(|device| {
                device.generations.iter().map(|generation| AccountDevice {
                    device_id: device.device_id,
                    device_generation: generation.device_generation,
                    status: if generation.active {
                        DeviceAuthorityStatus::Active
                    } else if !generation.freezes.is_empty() {
                        DeviceAuthorityStatus::Revoked
                    } else if generation.conflicting_authorizations && !generation.conflict_resolved
                    {
                        DeviceAuthorityStatus::Conflict
                    } else {
                        DeviceAuthorityStatus::Inactive
                    },
                    is_local: device.device_id == identity.device_id()
                        && generation.device_generation == identity.device_generation(),
                    iroh_endpoint_id: generation.authorization.as_ref().map(|authorization| {
                        authorization
                            .initial_transport_binding
                            .unsigned
                            .iroh_endpoint_id
                    }),
                })
            })
            .collect();
        Ok(AccountDeviceList {
            account_id: identity.account_id(),
            manifest_id: manifest.manifest_id,
            devices,
        })
    }

    pub fn prepare_revoke(
        &self,
        target_device_id: DeviceId,
        target_device_generation: u32,
    ) -> Result<PreparedDeviceRevoke, DeviceManagementError> {
        let identity = self
            .app
            .activate_local_account()?
            .ok_or(DeviceManagementError::AccountNotInitialized)?;
        if target_device_id == identity.device_id()
            && target_device_generation == identity.device_generation()
        {
            return Err(DeviceManagementError::CannotRevokeLocalDevice);
        }
        let account_id = identity.account_id();
        let governance = load_current_governance(self.app.store(), account_id)?;
        let complete = validate_complete_governance(account_id, governance.operations())?;
        let generation = complete
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == target_device_id)
            .and_then(|device| {
                device
                    .generations
                    .iter()
                    .find(|generation| generation.device_generation == target_device_generation)
            })
            .ok_or(DeviceManagementError::DeviceGenerationUnknown)?;
        if !generation.active {
            return Err(DeviceManagementError::DeviceGenerationNotActive);
        }

        let prepared = crate::account_view_publication::prepare_rebuilt_account_view(
            self.app.store(),
            account_id,
        )?;
        let checkpoint = prepared.checkpoint.checkpoint();
        let manifest = complete.authority_snapshot()?;
        if checkpoint.snapshot.id_body.manifest.manifest_id != manifest.manifest().manifest_id {
            return Err(DeviceManagementError::StaleAccountView);
        }
        let source_head = checkpoint
            .snapshot
            .id_body
            .source_heads
            .as_slice()
            .iter()
            .find(|head| {
                head.device_id == target_device_id
                    && head.device_generation == target_device_generation
            });
        let (frozen_seq, frozen_head) =
            source_head.map_or((0, None), |head| (head.source_seq, Some(head.operation_id)));
        let lane_heads = checkpoint
            .snapshot
            .id_body
            .relationship_heads
            .as_slice()
            .iter()
            .filter(|head| {
                head.event_account == account_id
                    && head.device_id == target_device_id
                    && head.device_generation == target_device_generation
            })
            .map(|head| RelationshipLaneHead {
                version: WireVersion::new(),
                account_id,
                device_id: head.device_id,
                device_generation: head.device_generation,
                peer_account: head.peer_account,
                lane_seq: head.lane_seq,
                event_id: head.event_id,
            })
            .collect::<Vec<_>>();
        let relationship_freezes = lane_heads
            .into_iter()
            .map(|lane_head| {
                let frontier = checkpoint
                    .frontier
                    .documents
                    .as_slice()
                    .iter()
                    .find(|frontier| {
                        frontier
                            .descriptor
                            .relationship
                            .as_ref()
                            .is_some_and(|descriptor| {
                                descriptor.owner_account == account_id
                                    && descriptor.peer_account == lane_head.peer_account
                            })
                    })
                    .ok_or(DeviceManagementError::StaleAccountView)?;
                let descriptor = RelationshipDocumentDescriptor::new(
                    frontier
                        .descriptor
                        .relationship
                        .clone()
                        .ok_or(DeviceManagementError::StaleAccountView)?,
                )?;
                Ok(PreparedRelationshipFreeze {
                    lane_head,
                    descriptor,
                    expected_revision: frontier.revision,
                })
            })
            .collect::<Result<Vec<_>, DeviceManagementError>>()?;
        let mut room_freezes = Vec::new();
        let mut room_genesis_freezes = Vec::new();
        for snapshot in self.app.store().room_core().list()? {
            let genesis_head = RoomGenesisAuthorityHead::from_genesis(&snapshot.genesis)?;
            if genesis_head.creator_account_id == account_id
                && genesis_head.creator_device_id == target_device_id
                && genesis_head.creator_device_generation == target_device_generation
            {
                room_genesis_freezes.push(PreparedRoomGenesisFreeze {
                    room_id: snapshot.room_id,
                    genesis_head,
                    expected_room_core_revision: snapshot.revision,
                });
            }
            let mut matching = snapshot.room_lanes.iter().filter(|lane| {
                lane.account_id == account_id
                    && lane.head.device_id == target_device_id
                    && lane.head.device_generation == target_device_generation
            });
            let Some(lane) = matching.next() else {
                continue;
            };
            if matching.next().is_some() {
                return Err(DeviceManagementError::InvalidCurrentRoomState);
            }
            room_freezes.push(PreparedRoomFreeze {
                room_id: snapshot.room_id,
                lane_head: lane.head.clone(),
                expected_room_core_revision: snapshot.revision,
            });
        }
        let account_documents = checkpoint
            .frontier
            .documents
            .as_slice()
            .iter()
            .filter_map(|entry| entry.descriptor.account.clone())
            .collect();
        let selector = SourceSelector {
            account_id,
            device_id: target_device_id,
            device_generation: target_device_generation,
        };
        let account_evidence = prepared
            .evidence
            .into_prepared_revoke_account_evidence(&prepared.checkpoint, selector)
            .map_err(AccountViewPublicationError::from)?;
        Ok(PreparedDeviceRevoke {
            account_id,
            target_device_id,
            target_device_generation,
            frozen_seq,
            frozen_head,
            relationship_freezes,
            room_freezes,
            room_genesis_freezes,
            account_documents,
            account_evidence,
            governance,
        })
    }

    pub fn commit_revoke(
        &self,
        root: RootVaultSession,
        prepared: PreparedDeviceRevoke,
    ) -> Result<DeviceRevokeReport, DeviceManagementError> {
        if root.root().account_id() != prepared.account_id {
            root.lock();
            return Err(DeviceManagementError::WrongRootAccount);
        }
        if root.unlocked_elapsed() >= ROOT_REVOKE_SESSION_TTL {
            root.lock();
            return Err(DeviceManagementError::RootSessionExpired);
        }
        let reduction =
            validate_complete_governance(prepared.account_id, prepared.governance.operations())?;
        let parents = GovernanceRefs::new(reduction.reduction().governance_heads.clone())
            .map_err(|_| DeviceManagementError::InvalidCurrentGovernance)?;
        let logical_height = next_logical_height(reduction.reduction())?;
        let lane_heads = prepared
            .relationship_freezes
            .iter()
            .map(|freeze| freeze.lane_head.clone())
            .collect::<Vec<_>>();
        let lane_map = RelationshipLaneMap::from_heads(&lane_heads)?;
        let lane_map_root = lane_map.root();
        let room_lane_heads = prepared
            .room_freezes
            .iter()
            .map(|freeze| freeze.lane_head.clone())
            .collect::<Vec<_>>();
        let room_genesis_heads = prepared
            .room_genesis_freezes
            .iter()
            .map(|freeze| freeze.genesis_head.clone())
            .collect::<Vec<_>>();
        let room_lane_map =
            RoomLaneMap::from_untrusted_entries(&room_lane_heads, &room_genesis_heads)?;
        let operation = root.root().revoke_device_with_lanes(
            prepared.target_device_id,
            prepared.target_device_generation,
            prepared.frozen_seq,
            prepared.frozen_head,
            lane_map_root,
            Some(room_lane_map.root()),
            parents,
            logical_height,
        )?;
        root.lock();

        let mut candidate = prepared.governance.operations().to_vec();
        candidate.push(operation.clone());
        let updated = validate_complete_governance(prepared.account_id, &candidate)?;
        let operation_id = operation.unsigned.governance_op_id;
        if !updated
            .reduction()
            .accepted
            .iter()
            .any(|node| node.governance_op_id == operation_id)
        {
            return Err(DeviceManagementError::RevokeRejected);
        }
        let target_active = updated
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == prepared.target_device_id)
            .and_then(|device| {
                device.generations.iter().find(|generation| {
                    generation.device_generation == prepared.target_device_generation
                })
            })
            .is_some_and(|generation| generation.active);
        if target_active {
            return Err(DeviceManagementError::RevokeRejected);
        }
        let manifest = updated.authority_snapshot()?.manifest().clone();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &candidate)?;
        let validated = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(DeviceManagementError::RevokeRejected)?;
        let freeze_publications = prepared
            .relationship_freezes
            .iter()
            .map(|freeze| {
                let map_key = derive_relationship_lane_map_key(&freeze.lane_head.key_body())?;
                Ok(RelationshipFreezePublication {
                    descriptor: freeze.descriptor.clone(),
                    expected_revision: freeze.expected_revision,
                    opening: RelationshipLaneFreezeOpening {
                        version: WireVersion::new(),
                        revoke_governance_op_id: operation_id,
                        map_key,
                        lane_head: freeze.lane_head.clone(),
                        proof: lane_map.opening(map_key)?,
                    },
                })
            })
            .collect::<Result<Vec<_>, DeviceManagementError>>()?;
        let room_freeze_publications = prepared
            .room_freezes
            .iter()
            .map(|freeze| {
                let map_key = derive_room_lane_map_key(&freeze.lane_head.key_body())?;
                Ok(RoomFreezePublication {
                    account_id: prepared.account_id,
                    room_id: freeze.room_id,
                    expected_room_core_revision: freeze.expected_room_core_revision,
                    opening: RoomLaneFreezeOpening {
                        version: WireVersion::new(),
                        revoke_governance_op_id: operation_id,
                        map_key,
                        lane_head: freeze.lane_head.clone(),
                        proof: room_lane_map.opening(map_key)?,
                    },
                })
            })
            .collect::<Result<Vec<_>, DeviceManagementError>>()?;
        let room_genesis_freeze_publications = prepared
            .room_genesis_freezes
            .iter()
            .map(|freeze| {
                let map_key = derive_room_genesis_map_key(&freeze.genesis_head.key_body())?;
                Ok(RoomGenesisFreezePublication {
                    account_id: prepared.account_id,
                    room_id: freeze.room_id,
                    expected_room_core_revision: freeze.expected_room_core_revision,
                    opening: RoomGenesisFreezeOpening {
                        version: WireVersion::new(),
                        revoke_governance_op_id: operation_id,
                        map_key,
                        genesis_head: freeze.genesis_head.clone(),
                        proof: room_lane_map.genesis_opening(map_key)?,
                    },
                })
            })
            .collect::<Result<Vec<_>, DeviceManagementError>>()?;
        let commit = self.app.store().append_revoke_with_manifest_and_freezes(
            AppendRevokeWithManifestAndFreezesInput {
                operation: &operation,
                expected_frontier: prepared.governance.frontier(),
                manifest: &validated,
                account_evidence: &prepared.account_evidence,
                relationship_publications: &freeze_publications,
                room_publications: &room_freeze_publications,
                room_genesis_publications: &room_genesis_freeze_publications,
            },
        );
        if matches!(
            &commit,
            Err(hub_store::GovernanceManifestCommitError::StaleRevokeAccountEvidence)
        ) {
            return Err(DeviceManagementError::StaleRevokeCeremony);
        }
        commit?;

        let account_rebuild_failed = self
            .app
            .rebuild_account(
                prepared.account_id,
                &prepared.account_documents,
                &hub_viewbase::ExternalContactEvidenceCatalog::empty(),
            )
            .is_err();
        let view_rebuild_failed = self.app.rebuild_account_view(prepared.account_id).is_err();
        let authority_rebuild_failed = self
            .app
            .rebuild_current_account_authority(prepared.account_id)
            .is_err();
        let view_refresh_degraded =
            account_rebuild_failed || view_rebuild_failed || authority_rebuild_failed;
        if !view_refresh_degraded {
            self.app.notify_account_state_changed(prepared.account_id);
        }
        Ok(DeviceRevokeReport {
            account_id: prepared.account_id,
            device_id: prepared.target_device_id,
            device_generation: prepared.target_device_generation,
            governance_op_id: operation_id,
            manifest_id: manifest.manifest_id,
            frozen_seq: prepared.frozen_seq,
            frozen_head: prepared.frozen_head,
            view_refresh_degraded,
        })
    }
}

fn next_logical_height(
    reduction: &hub_viewbase::GovernanceReduction,
) -> Result<u64, DeviceManagementError> {
    if reduction.governance_heads.is_empty() {
        return Ok(0);
    }
    let maximum = reduction
        .governance_heads
        .iter()
        .map(|head| {
            reduction
                .accepted
                .iter()
                .find_map(|node| (node.governance_op_id == *head).then_some(node.logical_height))
                .ok_or(DeviceManagementError::InvalidCurrentGovernance)
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
        .ok_or(DeviceManagementError::InvalidCurrentGovernance)?;
    maximum
        .checked_add(1)
        .ok_or(DeviceManagementError::LogicalHeightOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceManagementError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("device generation is unknown")]
    DeviceGenerationUnknown,
    #[error("device generation is not active")]
    DeviceGenerationNotActive,
    #[error("the currently running local device cannot revoke itself")]
    CannotRevokeLocalDevice,
    #[error("account view is stale relative to current governance")]
    StaleAccountView,
    #[error("unlocked root belongs to a different account")]
    WrongRootAccount,
    #[error("root revoke ceremony expired")]
    RootSessionExpired,
    #[error("account evidence changed after the revoke ceremony was prepared")]
    StaleRevokeCeremony,
    #[error("current durable governance is incomplete or inconsistent")]
    InvalidCurrentGovernance,
    #[error("current durable room state is incomplete or inconsistent")]
    InvalidCurrentRoomState,
    #[error("governance logical height overflowed")]
    LogicalHeightOverflow,
    #[error("signed device revoke was not accepted by governance reduction")]
    RevokeRejected,
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
    #[error(transparent)]
    GovernanceSnapshot(#[from] PairingRootAuthorizationError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] ManifestCatalogError),
    #[error(transparent)]
    AccountView(Box<AccountViewPublicationError>),
    #[error(transparent)]
    RelationshipMap(#[from] hub_core::relationship_smt::RelationshipSmtError),
    #[error(transparent)]
    RoomMap(#[from] hub_core::room_cutoff::RoomCutoffError),
    #[error(transparent)]
    Document(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    RoomCore(#[from] hub_store::RoomCoreStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Commit(#[from] hub_store::GovernanceManifestCommitError),
    #[error(transparent)]
    Rebuild(#[from] HubAccountRebuildError),
    #[error(transparent)]
    RebuildView(#[from] RebuildAccountViewError),
}

impl From<AccountViewPublicationError> for DeviceManagementError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::AccountView(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
