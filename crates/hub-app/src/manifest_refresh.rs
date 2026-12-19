use hub_core::{
    ids::{AccountId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest_refresh::{
        ManifestRefreshPage, ManifestRefreshRequest, assemble_manifest_refresh_pages,
    },
};
use hub_net::AuthenticatedTransportPeer;
use hub_store::{
    AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError,
    SameAccountManifestAdoption, SameAccountManifestAdoptionError,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use crate::{AccountRebuildError, HubApp, SyncAuthorityStateError, rebuild::load_governance};

mod network;
#[cfg(test)]
pub(crate) use network::acquire_manifest_refresh_blocking_permit;
pub(crate) use network::drain_manifest_refresh_blocking_jobs;
#[cfg(test)]
pub(crate) use network::hold_peer_guard_for_test;
pub(crate) use network::process_state as manifest_refresh_process_state;

pub use network::{
    ManifestRefreshIngress, ManifestRefreshNetworkError, ManifestRefreshRoute,
    ManifestRefreshUseCases,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentAccountAuthorityReport {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub governance_frontier: Vec<GovernanceOpId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestRefreshConnection {
    local_endpoint_id: IrohEndpointId,
    remote: AuthenticatedTransportPeer,
}

impl ManifestRefreshConnection {
    #[must_use]
    pub const fn new(
        local_endpoint_id: IrohEndpointId,
        remote: AuthenticatedTransportPeer,
    ) -> Self {
        Self {
            local_endpoint_id,
            remote,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SameAccountManifestRefreshReport {
    pub durable: SameAccountManifestAdoption,
    pub live: CurrentAccountAuthorityReport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedContactManifestRefreshReport {
    pub durable: AcceptedContactManifestAdoption,
}

impl HubApp {
    pub fn adopt_accepted_contact_manifest_refresh(
        &self,
        connection: ManifestRefreshConnection,
        request: &ManifestRefreshRequest,
        pages: &[ManifestRefreshPage],
        now_ms: u64,
    ) -> Result<AcceptedContactManifestRefreshReport, AcceptedContactManifestRefreshError> {
        request.validate_shape()?;
        let unsigned = &request.unsigned;
        if unsigned.requester_account == unsigned.responder_account {
            return Err(AcceptedContactManifestRefreshError::NotCrossAccount);
        }
        if unsigned.initiator_endpoint_id != connection.local_endpoint_id
            || unsigned.responder_endpoint_id != connection.remote.endpoint_id()
        {
            return Err(AcceptedContactManifestRefreshError::EndpointMismatch);
        }

        let before = self
            .store
            .governance()
            .persisted_frontier_token(unsigned.requester_account)?;
        let requester = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&unsigned.requester_account)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state
                .owner
                .ensure_durable_frontier(&before)
                .map_err(SyncAuthorityStateError::from)?;
            state
                .owner
                .authorize_manifest_refresh_requester(
                    unsigned.requester_manifest_id,
                    unsigned.requester_device_id,
                    unsigned.requester_device_generation,
                    unsigned.initiator_endpoint_id,
                )
                .map_err(SyncAuthorityStateError::from)?
                .active()
                .clone()
        };
        hub_crypto::verify_manifest_refresh_request_signature(
            requester.signing_public_key,
            request,
        )?;

        let assembled = assemble_manifest_refresh_pages(request, pages)?;
        let governance = validate_complete_governance(
            unsigned.responder_account,
            assembled.envelopes.as_slice(),
        )?;
        if governance.reduction().needs_newer_app() {
            return Err(AcceptedContactManifestRefreshError::NeedsNewerApp);
        }
        let target = governance.authority_snapshot()?;
        if target.manifest().manifest_id != assembled.closure.target_manifest_id
            || target.governance_heads() != assembled.closure.target_governance_heads.as_slice()
        {
            return Err(AcceptedContactManifestRefreshError::TargetAuthorityMismatch);
        }
        let responder = active_device(
            target.manifest(),
            unsigned.responder_device_id,
            unsigned.responder_device_generation,
        )
        .ok_or(AcceptedContactManifestRefreshError::ResponderNotActive)?;
        if responder.iroh_endpoint_id != unsigned.responder_endpoint_id {
            return Err(AcceptedContactManifestRefreshError::EndpointMismatch);
        }
        for page in pages {
            hub_crypto::verify_manifest_refresh_page_signature(responder.signing_public_key, page)?;
        }
        let verified_card = hub_crypto::verify_hub_card(&assembled.route_card, &target)?;
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(target.manifest(), assembled.envelopes.as_slice())?;
        let validated_manifest = catalog
            .validated_manifest(target.manifest().manifest_id)
            .ok_or(AcceptedContactManifestRefreshError::TargetAuthorityMismatch)?;
        let baseline = self
            .store
            .account_views()
            .current_view(unsigned.requester_account)
            .ok()
            .flatten();
        let durable = self.store.adopt_accepted_contact_manifest(
            unsigned.requester_account,
            unsigned.responder_account,
            assembled.envelopes.as_slice(),
            &validated_manifest,
            &verified_card,
            now_ms,
        )?;
        if let Some(bytes) = pages
            .last()
            .and_then(|page| page.unsigned.ext.mailbox_ticket.as_ref())
        {
            let installed = (|| -> hub_store::mailbox::MailboxResult<()> {
                let exchange = bytes.decode()?;
                let local = unsigned.requester_account;
                let peer = unsigned.responder_account;
                let snapshot = self
                    .store
                    .peer_governance()
                    .snapshot(local, peer)
                    .map_err(|_| hub_store::mailbox::MailboxError::PendingAuthority)?
                    .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
                let current =
                    hub_viewbase::ValidatedMailboxAuthority::validate(peer, snapshot.operations)?;
                let repo = self.store.mailbox();
                let prepared = repo.prepare_control_authority(local, current)?;
                repo.install_control_authority(prepared)?;
                let current = repo
                    .load_control_authority(local, peer)?
                    .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
                let pins = self.mailbox_catalog()?;
                let ticket = repo.prepare_ticket_exchange(local, &exchange, &current, |id| {
                    pins.pin(id).map(|pin| pin.service_key())
                })?;
                repo.install_ticket(ticket)?;
                self.notify_network_route_peer_changed(local, peer);
                self.signal_delivery_retry_for_new_work(local, peer);
                Ok(())
            })();
            if let Err(error) = installed {
                tracing::debug!(%error, "mailbox ticket was not installed during authority refresh");
            }
        }
        let rebuilt = match self.rebuild_account_view(unsigned.requester_account) {
            Ok(rebuilt) => rebuilt,
            Err(source) => {
                return Err(AcceptedContactManifestRefreshError::PostCommit {
                    adoption: Box::new(durable),
                    source: Box::new(source),
                });
            }
        };
        let projection_changed = baseline.is_none_or(|view| {
            view.contacts()
                .ne(rebuilt.snapshot.id_body.contacts.as_slice().iter())
        });
        if durable.changed() || projection_changed {
            self.notify_account_state_changed(unsigned.requester_account);
        }
        Ok(AcceptedContactManifestRefreshReport { durable })
    }

    // A joiner must verify the same signed closure, but it cannot transition a
    // Ready writer or publish an account view until catch-up has finished.
    pub(crate) fn verify_same_account_manifest_refresh(
        &self,
        connection: ManifestRefreshConnection,
        request: &ManifestRefreshRequest,
        pages: &[ManifestRefreshPage],
    ) -> Result<
        hub_core::manifest_refresh::AssembledManifestRefreshClosure,
        SameAccountManifestRefreshError,
    > {
        request.validate_shape()?;
        let unsigned = &request.unsigned;
        if unsigned.requester_account != unsigned.responder_account {
            return Err(SameAccountManifestRefreshError::NotSameAccount);
        }
        if unsigned.initiator_endpoint_id != connection.local_endpoint_id
            || unsigned.responder_endpoint_id != connection.remote.endpoint_id()
        {
            return Err(SameAccountManifestRefreshError::EndpointMismatch);
        }

        let before = self
            .store
            .governance()
            .persisted_frontier_token(unsigned.requester_account)?;
        let requester = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&unsigned.requester_account)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state
                .owner
                .ensure_durable_frontier(&before)
                .map_err(SyncAuthorityStateError::from)?;
            state
                .owner
                .authorize_manifest_refresh_requester(
                    unsigned.requester_manifest_id,
                    unsigned.requester_device_id,
                    unsigned.requester_device_generation,
                    unsigned.initiator_endpoint_id,
                )
                .map_err(SyncAuthorityStateError::from)?
                .active()
                .clone()
        };
        hub_crypto::verify_manifest_refresh_request_signature(
            requester.signing_public_key,
            request,
        )?;

        let assembled = assemble_manifest_refresh_pages(request, pages)?;
        let governance = validate_complete_governance(
            unsigned.responder_account,
            assembled.envelopes.as_slice(),
        )?;
        if governance.reduction().needs_newer_app() {
            return Err(SameAccountManifestRefreshError::NeedsNewerApp);
        }
        let target = governance.authority_snapshot()?;
        if target.manifest().manifest_id != assembled.closure.target_manifest_id
            || target.governance_heads() != assembled.closure.target_governance_heads.as_slice()
        {
            return Err(SameAccountManifestRefreshError::TargetAuthorityMismatch);
        }
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(target.manifest(), assembled.envelopes.as_slice())?;

        let target_requester = active_device(
            target.manifest(),
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )
        .ok_or(SameAccountManifestRefreshError::RequesterRevoked)?;
        if target_requester.signing_public_key != requester.signing_public_key
            || target_requester.encryption_public_key != requester.encryption_public_key
            || target_requester.iroh_endpoint_id != requester.iroh_endpoint_id
            || target_requester.iroh_endpoint_id != unsigned.initiator_endpoint_id
        {
            return Err(SameAccountManifestRefreshError::RequesterKeyChanged);
        }
        let responder = active_device(
            target.manifest(),
            unsigned.responder_device_id,
            unsigned.responder_device_generation,
        )
        .ok_or(SameAccountManifestRefreshError::ResponderNotActive)?;
        for page in pages {
            hub_crypto::verify_manifest_refresh_page_signature(responder.signing_public_key, page)?;
        }
        hub_crypto::check_hub_card(&assembled.route_card, target.manifest())?;
        let route_card = &assembled.route_card.unsigned;
        let advertised_route = route_card
            .route
            .as_ref()
            .ok_or(SameAccountManifestRefreshError::RouteCardAuthorityMismatch)?;
        if route_card.account_id != unsigned.responder_account
            || route_card.signer_device_id != unsigned.responder_device_id
            || route_card.signer_device_generation != unsigned.responder_device_generation
            || route_card.iroh_endpoint_id != unsigned.responder_endpoint_id
            || responder.iroh_endpoint_id != route_card.iroh_endpoint_id
            || advertised_route.unsigned.account_id != unsigned.responder_account
            || advertised_route.unsigned.device_id != unsigned.responder_device_id
            || advertised_route.unsigned.device_generation != unsigned.responder_device_generation
        {
            return Err(SameAccountManifestRefreshError::RouteCardAuthorityMismatch);
        }

        Ok(assembled)
    }

    pub fn adopt_same_account_manifest_refresh(
        &self,
        connection: ManifestRefreshConnection,
        request: &ManifestRefreshRequest,
        pages: &[ManifestRefreshPage],
        now_ms: u64,
    ) -> Result<SameAccountManifestRefreshReport, SameAccountManifestRefreshError> {
        let assembled = self.verify_same_account_manifest_refresh(connection, request, pages)?;
        let unsigned = &request.unsigned;
        let baseline = self
            .store
            .account_views()
            .current_view(unsigned.requester_account)
            .ok()
            .flatten();
        let durable = self
            .store
            .adopt_same_account_manifest(request, &assembled, now_ms)?;
        let live = match self.rebuild_current_account_authority(unsigned.requester_account) {
            Ok(live) => live,
            Err(source) => {
                return Err(SameAccountManifestRefreshError::PostCommit {
                    adoption: Box::new(durable),
                    source: Box::new(source),
                });
            }
        };
        let rebuilt = match self.rebuild_account_view(unsigned.requester_account) {
            Ok(rebuilt) => rebuilt,
            Err(source) => {
                return Err(SameAccountManifestRefreshError::PostCommitView {
                    adoption: Box::new(durable),
                    source: Box::new(source),
                });
            }
        };
        let projection_changed =
            baseline.is_none_or(|view| view.manifest() != &rebuilt.snapshot.id_body.manifest);
        if durable.changed || projection_changed {
            self.notify_account_state_changed(unsigned.requester_account);
        }
        Ok(SameAccountManifestRefreshReport { durable, live })
    }

    pub fn rebuild_current_account_authority(
        &self,
        account_id: AccountId,
    ) -> Result<CurrentAccountAuthorityReport, CurrentAccountAuthorityError> {
        let loaded = load_governance(&self.store, account_id)?;
        let governance = validate_complete_governance(account_id, &loaded.operations)
            .map_err(AccountRebuildError::from)?;
        if governance.reduction().governance_heads != loaded.frontier {
            return Err(CurrentAccountAuthorityError::InvalidGovernance);
        }
        let authority = governance
            .authority_snapshot()
            .map_err(|_| CurrentAccountAuthorityError::InvalidGovernance)?;
        let manifest_id = authority.manifest().manifest_id;
        self.install_authority_snapshot(authority, &loaded.frontier)?;
        Ok(CurrentAccountAuthorityReport {
            account_id,
            manifest_id,
            governance_frontier: loaded.frontier,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptedContactManifestRefreshError {
    #[error("manifest refresh is not cross-account")]
    NotCrossAccount,
    #[error("manifest refresh EndpointIds do not match the authenticated connection")]
    EndpointMismatch,
    #[error("manifest refresh target authority does not match the assembled closure")]
    TargetAuthorityMismatch,
    /// The responder's governance holds an operation this build cannot read and may not ignore:
    /// the account needs a newer app, and its authority stays at what this build last accepted.
    #[error("manifest refresh needs a newer app")]
    NeedsNewerApp,
    #[error("manifest refresh responder is not active in the target manifest")]
    ResponderNotActive,
    #[error("manifest refresh committed durably but account-view rebuild failed: {source}")]
    PostCommit {
        adoption: Box<AcceptedContactManifestAdoption>,
        #[source]
        source: Box<crate::RebuildAccountViewError>,
    },
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_refresh::ManifestRefreshShapeError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    StoreGovernance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    Durable(#[from] AcceptedContactManifestAdoptionError),
}

fn active_device(
    manifest: &hub_core::manifest::DeviceManifest,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
) -> Option<&hub_core::manifest::ActiveDeviceEntry> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
}

#[derive(Debug, thiserror::Error)]
pub enum CurrentAccountAuthorityError {
    #[error("durable governance cannot produce one complete current authority")]
    InvalidGovernance,
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}

#[derive(Debug, thiserror::Error)]
pub enum SameAccountManifestRefreshError {
    #[error("manifest refresh is not a same-account device refresh")]
    NotSameAccount,
    #[error("manifest refresh EndpointIds do not match the authenticated connection")]
    EndpointMismatch,
    #[error("manifest refresh target authority does not match the assembled closure")]
    TargetAuthorityMismatch,
    /// The responder's governance holds an operation this build cannot read and may not ignore:
    /// the account needs a newer app, and its authority stays at what this build last accepted.
    #[error("manifest refresh needs a newer app")]
    NeedsNewerApp,
    #[error("manifest refresh requester is revoked in the target manifest")]
    RequesterRevoked,
    #[error("manifest refresh requester keys changed within one device generation")]
    RequesterKeyChanged,
    #[error("manifest refresh responder is not active in the target manifest")]
    ResponderNotActive,
    #[error("manifest refresh HubCard stable authority or optional route does not match responder")]
    RouteCardAuthorityMismatch,
    #[error("manifest refresh committed durably but live authority rebuild failed: {source}")]
    PostCommit {
        adoption: Box<SameAccountManifestAdoption>,
        #[source]
        source: Box<CurrentAccountAuthorityError>,
    },
    #[error("manifest refresh committed durably but account-view rebuild failed: {source}")]
    PostCommitView {
        adoption: Box<SameAccountManifestAdoption>,
        #[source]
        source: Box<crate::RebuildAccountViewError>,
    },
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_refresh::ManifestRefreshShapeError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    StoreGovernance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    Durable(#[from] SameAccountManifestAdoptionError),
}
