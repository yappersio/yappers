use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    codec::encode_canonical_body,
    device_sync::SyncBudget,
    device_sync::{
        DeviceSyncBody, DeviceSyncError, DeviceSyncRecord, SyncErrorDetail, SyncOpen,
        SyncSessionClose, SyncSessionError,
    },
    document::SyncDocumentDescriptor,
    ids::{AccountId, DeviceId},
    message::MessageType,
    wire::{DeviceSyncErrorCode, DeviceSyncRecordKind, DocumentKind, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    AuthenticatedTransportPeer, FrameIoError, HubBiStream, HubConnectError, HubConnection,
    HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolAcceptError, ProtocolLimits, ProtocolResourceError, read_frame, write_frame,
};
use hub_store::{
    AccountViewCheckpointStoreError, LocalDiagnosticDirection, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, RelationshipDocumentDescriptor,
};
use tokio::time::timeout;

use super::{
    AccountDocumentDescriptor, AuthorizedPeerError, DocumentActor, DocumentError, DocumentLimits,
    DocumentSyncSession, DocumentSyncSessionError, RelationshipSyncSession,
    RelationshipSyncSessionError,
};
use crate::{HubApp, SyncAuthorityStateError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceSyncRuntimeConfig {
    pub budget: SyncBudget,
    pub document_limits: DocumentLimits,
}

impl DeviceSyncRuntimeConfig {
    #[must_use]
    pub const fn production() -> Self {
        Self {
            budget: SyncBudget::profile_maximum(),
            document_limits: DocumentLimits::production(),
        }
    }
}

pub struct DeviceSyncHandler {
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    config: DeviceSyncRuntimeConfig,
    diagnostic_account_id: Option<AccountId>,
}

impl DeviceSyncHandler {
    #[must_use]
    pub const fn new(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        config: DeviceSyncRuntimeConfig,
    ) -> Self {
        Self {
            app,
            local_device,
            config,
            diagnostic_account_id: None,
        }
    }

    #[must_use]
    pub const fn with_local_diagnostics(mut self, account_id: AccountId) -> Self {
        self.diagnostic_account_id = Some(account_id);
        self
    }

    /// Serves one sibling document session on `stream`.
    async fn run_responder_stream(
        &self,
        connection: &HubConnection,
        mut stream: HubBiStream,
        report: &mut DeviceSyncReport,
        invalidation: &mut ConnectionInvalidation,
    ) -> Result<(), DeviceSyncNetworkError> {
        let peer = AuthenticatedTransportPeer::from_connection(connection);
        let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSync);
        // The account of an authorized sibling's relationship-document push, if this is one.
        let mut relationship_push = None;
        let result = async {
            let remote_open = read_record(&mut stream, limits, report)
                .await?
                .decode_sync_open()?;
            let descriptor = descriptor_from_open(&remote_open)?;
            // An account-core session rebuilds the responder's view before its final record, so
            // the initiator sees the view current once the session closes. Every other session
            // shares the connection's one baseline and rebuild.
            let rebuild_view = matches!(
                &descriptor,
                SelectedDocument::Account(descriptor)
                    if descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
            );
            let account_id = descriptor.account_id();
            let relationship_peer = match &descriptor {
                SelectedDocument::Relationship(descriptor) => Some(descriptor.id_body.peer_account),
                _ => None,
            };
            // Before any per-account state is read or kept: an unauthenticated open gets no
            // checkpoint read and no entry in the connection's invalidation map.
            let context = self.app.authorize_sync_peer(
                descriptor.account_id(),
                remote_open.device_id,
                remote_open.device_generation,
                peer.endpoint_id(),
            )?;
            let core_invalidation = if rebuild_view {
                Some(SyncInvalidationBaseline::capture(
                    self.app.as_ref(),
                    &descriptor,
                )?)
            } else {
                let entry = invalidation.accounts.entry(account_id).or_default();
                if entry.baseline.is_none() {
                    entry.baseline = Some(SyncInvalidationBaseline::capture(
                        self.app.as_ref(),
                        &descriptor,
                    )?);
                }
                None
            };
            if matches!(descriptor, SelectedDocument::Relationship(_)) {
                relationship_push = Some(account_id);
            }
            let local_open = match &descriptor {
                SelectedDocument::Account(descriptor) => {
                    self.app.validate_sync_open(
                        &context,
                        &remote_open,
                        descriptor,
                        self.config.budget,
                    )?;
                    self.app.build_document_sync_open(
                        descriptor,
                        &self.local_device,
                        self.config.budget,
                    )?
                }
                SelectedDocument::Relationship(descriptor) => {
                    self.app.validate_relationship_sync_open(
                        &context,
                        &remote_open,
                        descriptor,
                        self.config.budget,
                    )?;
                    self.app.build_relationship_sync_open(
                        descriptor,
                        &self.local_device,
                        self.config.budget,
                    )?
                }
            };
            write_record(
                &mut stream,
                &DeviceSyncRecord::from_sync_open(&local_open)?,
                limits,
                report,
            )
            .await?;
            let mut session = match descriptor {
                SelectedDocument::Account(descriptor) => ActiveSyncSession::Account(
                    DocumentSyncSession::open_on_cpu(
                        &self.app,
                        context,
                        &remote_open,
                        descriptor,
                        local_actor(&self.local_device)?,
                        self.config.document_limits,
                        self.config.budget,
                    )
                    .await?,
                ),
                SelectedDocument::Relationship(descriptor) => ActiveSyncSession::Relationship(
                    Box::pin(RelationshipSyncSession::open_on_cpu(
                        &self.app,
                        context,
                        &remote_open,
                        descriptor,
                        self.config.budget,
                    ))
                    .await?,
                ),
            };
            session
                .prepare_mailbox(&self.app, &self.local_device)
                .await?;
            let rebuild = rebuild_view.then_some((self.app.as_ref(), account_id));
            // Code review app-sync-dm #5: the view this session rebuilt, which finalize reuses.
            let mut rebuilt = None;
            let result = run_responder_turns(
                &mut stream,
                &mut session,
                limits,
                rebuild,
                &mut rebuilt,
                report,
            )
            .await;
            if result.is_err()
                && rebuild_view
                && rebuilt.is_none()
                && account_view_rebuild_needed(self.app.as_ref(), account_id, report)
                    .unwrap_or(true)
            {
                rebuilt = self.app.current_view(account_id).ok();
            }
            match core_invalidation {
                Some(invalidation) => {
                    let rebuilt_core =
                        rebuild_view && report.applied_changes > 0 && rebuilt.is_some();
                    let finalization =
                        invalidation.finalize(self.app.as_ref(), account_id, rebuilt, &[], report);
                    if result.is_ok() {
                        finalization?;
                        if rebuild_view && report.applied_changes > 0 {
                            self.app.refresh_own_devices(account_id);
                        }
                        session.finish_mailbox().await?;
                    } else {
                        // Committed core changes were rebuilt before the transport failed: refresh
                        // and invalidate the device cache too, preserving the transport error.
                        let _ = finalization;
                        if rebuilt_core {
                            self.app.refresh_own_devices(account_id);
                        }
                    }
                }
                None => {
                    // The connection's single rebuild and publication wait for its end.
                    publish_mailbox_changes(self.app.as_ref(), account_id, report);
                    let entry = invalidation.accounts.entry(account_id).or_default();
                    entry.applied_changes =
                        entry.applied_changes.saturating_add(report.applied_changes);
                    if let Some(peer) = relationship_peer {
                        entry.relationship_peers.insert(peer);
                    }
                    if result.is_ok() {
                        session.finish_mailbox().await?;
                    }
                }
            }
            result
        }
        .await;
        if let Err(error) = &result {
            let _ = write_session_error(&mut stream, error, limits, report).await;
            // A sibling's relationship lane this device cannot take by push -- it holds no
            // reservation or peer authority for that contact yet -- arrives only when this
            // device pulls, which prepares both first (P-SIBLING-SYNC).
            if let Some(account_id) = relationship_push
                && relationship_needs_local_pull(error)
            {
                self.app.wake_account_sync_from_sibling(account_id);
            }
        }
        result
    }
}

/// Whether a pushed relationship document failed for want of this device's own relationship
/// evidence, which its own pull from the sibling prepares: the authority of the contact who
/// wrote one of its lanes, or the reservation and publication state of that contact. A
/// document refused on its records is no sibling ahead: pulling it again meets the same
/// refusal (0.0.1 test #80).
fn relationship_needs_local_pull(error: &DeviceSyncNetworkError) -> bool {
    let registry = match error {
        DeviceSyncNetworkError::RelationshipSession(error) => match error.as_ref() {
            RelationshipSyncSessionError::Registry(error) => error.as_ref(),
            _ => return false,
        },
        DeviceSyncNetworkError::RelationshipRegistry(error) => error.as_ref(),
        _ => return false,
    };
    match registry {
        super::RelationshipDocumentRegistryError::RelationshipStore(error) => !matches!(
            error,
            hub_store::RelationshipStoreError::SyncedDocumentRejected(_)
        ),
        super::RelationshipDocumentRegistryError::Publication(error) => matches!(
            error.as_ref(),
            crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing
        ),
        _ => false,
    }
}

impl std::fmt::Debug for DeviceSyncHandler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceSyncHandler")
            .field("device_id", &self.local_device.device_id())
            .field("device_generation", &self.local_device.generation())
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl HubProtocolHandler for DeviceSyncHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let mut invalidation = ConnectionInvalidation::default();
        let result = self.accept_streams(&connection, &mut invalidation).await;
        let finished = crate::run_store_work(|| invalidation.finish(self.app.as_ref()));
        finished.map_err(ProtocolAcceptError::from_err)?;
        result
    }
}

impl DeviceSyncHandler {
    async fn accept_streams(
        &self,
        connection: &HubConnection,
        invalidation: &mut ConnectionInvalidation,
    ) -> Result<(), ProtocolAcceptError> {
        let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSync);
        let mut first_refusal: Option<DeviceSyncNetworkError> = None;
        let mut report = DeviceSyncReport::default();
        let result = async {
            let stream = match timeout(limits.frame_read_timeout, connection.accept_bi()).await {
                Ok(result) => result.map_err(DeviceSyncNetworkError::from)?,
                Err(_) => return Err(DeviceSyncNetworkError::ConnectionTimeout),
            };
            self.run_responder_stream(connection, stream, &mut report, invalidation)
                .await
        }
        .await;
        if let Some(account_id) = self.diagnostic_account_id {
            record_sync_diagnostic(
                &self.app,
                account_id,
                LocalDiagnosticDirection::Inbound,
                &result,
                report.total_bytes(),
            );
        }
        match result {
            Ok(()) => {}
            Err(error) if error.is_refusal() => first_refusal = Some(error),
            Err(error) => return Err(ProtocolAcceptError::from_err(error)),
        }
        loop {
            match timeout(hub_net::CONNECTION_IDLE_TIMEOUT, connection.accept_bi()).await {
                Ok(Ok(stream)) => {
                    let mut report = DeviceSyncReport::default();
                    let result = self
                        .run_responder_stream(connection, stream, &mut report, invalidation)
                        .await;
                    if let Some(account_id) = self.diagnostic_account_id {
                        record_sync_diagnostic(
                            &self.app,
                            account_id,
                            LocalDiagnosticDirection::Inbound,
                            &result,
                            report.total_bytes(),
                        );
                    }
                    match result {
                        Ok(()) => {}
                        Err(error) if error.is_refusal() => {
                            if first_refusal.is_none() {
                                first_refusal = Some(error);
                            }
                        }
                        Err(error) => return Err(ProtocolAcceptError::from_err(error)),
                    }
                }
                // A stream past the limit was refused; the connection stays.
                Ok(Err(HubStreamError::Resource(_))) => continue,
                // The client closed the connection: the normal end.
                Ok(Err(_)) => {
                    return first_refusal
                        .map_or(Ok(()), |error| Err(ProtocolAcceptError::from_err(error)));
                }
                Err(_) => {
                    connection.close(0u8.into(), b"device sync idle");
                    return first_refusal
                        .map_or(Ok(()), |error| Err(ProtocolAcceptError::from_err(error)));
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct DeviceSyncClient {
    dialer: HubDialer,
    config: DeviceSyncRuntimeConfig,
}

#[derive(Clone, Debug)]
pub struct DeviceSyncTarget {
    device_id: DeviceId,
    device_generation: u32,
    destination: IrohEndpointAddr,
}

impl DeviceSyncTarget {
    pub fn new(
        device_id: DeviceId,
        device_generation: u32,
        destination: IrohEndpointAddr,
    ) -> Result<Self, DeviceSyncNetworkError> {
        if device_generation == 0 {
            return Err(DeviceSyncNetworkError::InvalidTarget);
        }
        Ok(Self {
            device_id,
            device_generation,
            destination,
        })
    }
}

/// One sibling connection a sync pass reuses for all its document sessions (P-3).
pub(crate) struct DeviceSyncPass {
    connection: Option<HubConnection>,
    target: DeviceSyncTarget,
    /// Sessions started on the current connection; reset when it dials.
    sessions: u32,
}

impl DeviceSyncPass {
    /// The pass's connection, dialing on first use or after the sibling closed it.
    async fn connection(
        &mut self,
        client: &DeviceSyncClient,
        endpoint: &IrohEndpoint,
    ) -> Result<&HubConnection, DeviceSyncNetworkError> {
        if self
            .connection
            .as_ref()
            .is_some_and(HubConnection::is_closed)
        {
            self.connection = None;
        }
        if self.connection.is_none() {
            let connection = client
                .dialer
                .connect(endpoint, self.target.destination.clone())
                .await?;
            if AuthenticatedTransportPeer::from_connection(&connection).endpoint_id()
                != hub_core::ids::IrohEndpointId::from_bytes(*self.target.destination.id.as_bytes())
            {
                connection.close(0u8.into(), b"device sync endpoint mismatch");
                return Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
            }
            self.connection = Some(connection);
            self.sessions = 0;
        }
        self.sessions = self.sessions.saturating_add(1);
        Ok(self.connection.as_ref().expect("a pass connection is open"))
    }

    /// Ends the connection; the next session dials a new one.
    fn close_connection(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.close(0u8.into(), b"device sync connection lost");
        }
    }

    /// Ends the connection after a transport-level failure, so the next document dials again.
    fn close_after_transport_error(&mut self, error: &DeviceSyncNetworkError) {
        if error.is_transport_failure() {
            self.close_connection();
        }
    }
}

impl Drop for DeviceSyncPass {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.close(0u8.into(), b"device sync closed");
        }
    }
}

impl DeviceSyncClient {
    #[must_use]
    pub fn new(config: DeviceSyncRuntimeConfig) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::DeviceSync),
            config,
        }
    }

    /// A pass that dials when its first document session starts.
    pub(crate) fn open_pass(&self, target: DeviceSyncTarget) -> DeviceSyncPass {
        DeviceSyncPass {
            connection: None,
            target,
            sessions: 0,
        }
    }

    pub async fn sync_document(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: AccountDocumentDescriptor,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let mut pass = self.open_pass(target.clone());
        let selected = SelectedDocument::Account(descriptor);
        self.sync_selected(
            app,
            endpoint,
            target,
            local_device,
            selected,
            false,
            &mut pass,
        )
        .await
    }

    pub(crate) async fn sync_managed_document(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: AccountDocumentDescriptor,
        pass: &mut DeviceSyncPass,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let selected = SelectedDocument::Account(descriptor);
        self.sync_selected(app, endpoint, target, local_device, selected, true, pass)
            .await
    }

    pub async fn sync_relationship_document(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: RelationshipDocumentDescriptor,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let mut pass = self.open_pass(target.clone());
        let selected = SelectedDocument::Relationship(descriptor);
        self.sync_selected(
            app,
            endpoint,
            target,
            local_device,
            selected,
            false,
            &mut pass,
        )
        .await
    }

    pub(crate) async fn sync_managed_relationship_document(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: RelationshipDocumentDescriptor,
        pass: &mut DeviceSyncPass,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let selected = SelectedDocument::Relationship(descriptor);
        self.sync_selected(app, endpoint, target, local_device, selected, true, pass)
            .await
    }

    /// One initiator session of `selected`; a `managed` caller (account sync) finalizes the
    /// pass's invalidations itself.
    #[allow(clippy::too_many_arguments)]
    async fn sync_selected(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        selected: SelectedDocument,
        managed: bool,
        pass: &mut DeviceSyncPass,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let expected_endpoint =
            hub_core::ids::IrohEndpointId::from_bytes(*target.destination.id.as_bytes());
        let account_id = selected.account_id();
        let account_core = matches!(
            &selected,
            SelectedDocument::Account(descriptor)
                if descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
        );
        // A standalone relationship sync knows the one peer it moved; the managed
        // connection path collects the peers its sessions changed.
        let invalidation_peers = match &selected {
            SelectedDocument::Relationship(descriptor) => {
                vec![descriptor.id_body.peer_account]
            }
            SelectedDocument::Account(_) => Vec::new(),
        };
        let invalidation = (!managed)
            .then(|| SyncInvalidationBaseline::capture(app, &selected))
            .transpose()?;
        let mut report;
        let outbound = |result: &Result<(), DeviceSyncNetworkError>, bytes| {
            record_sync_diagnostic(
                app,
                account_id,
                LocalDiagnosticDirection::Outbound,
                result,
                bytes,
            );
        };
        let mut retried = false;
        let result = loop {
            report = DeviceSyncReport::default();
            let connection = match pass.connection(self, endpoint).await {
                Ok(connection) => connection,
                Err(error) => break Err(error),
            };
            let context = app.authorize_sync_peer(
                account_id,
                target.device_id,
                target.device_generation,
                expected_endpoint,
            )?;
            let result = match timeout(self.dialer.limits().connection_timeout, async {
                run_initiator(
                    app,
                    connection,
                    local_device,
                    selected.clone(),
                    context,
                    self.config,
                    &mut report,
                )
                .await
            })
            .await
            {
                Ok(result) => result,
                Err(_) => Err(DeviceSyncNetworkError::ConnectionTimeout),
            };
            let retry = !retried
                && result
                    .as_ref()
                    .err()
                    .is_some_and(DeviceSyncNetworkError::is_transport_failure)
                && pass.sessions > 1
                && report.received_bytes == 0;
            if retry {
                retried = true;
                pass.close_connection();
                continue;
            }
            break result;
        };
        if let Err(error) = &result {
            pass.close_after_transport_error(error);
        }
        outbound(&result, report.total_bytes());
        let finalization = invalidation.map(|invalidation| {
            invalidation.finalize(app, account_id, None, &invalidation_peers, &mut report)
        });
        if result.is_ok()
            && let Some(finalization) = finalization
        {
            finalization?;
        }
        if result.is_err() && account_core && report.applied_changes > 0 {
            app.refresh_own_devices(account_id);
        }
        result.map(|()| report)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceSyncReport {
    pub sent_messages: u32,
    pub received_messages: u32,
    pub applied_changes: u32,
    /// A fully validated mailbox image committed through this account-core session.
    pub mailbox_changed: bool,
    pub applied_document: Option<DeviceSyncAppliedDocument>,
    pub turns: u32,
    pub sent_bytes: u64,
    pub received_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSyncAppliedDocument {
    AccountCore,
    OtherAccount,
    Relationship,
}

impl DeviceSyncReport {
    #[must_use]
    pub const fn total_bytes(self) -> u64 {
        self.sent_bytes.saturating_add(self.received_bytes)
    }
}

async fn run_initiator(
    app: &HubApp,
    connection: &HubConnection,
    local_device: &DeviceKeyBundle,
    descriptor: SelectedDocument,
    context: super::AuthorizedPeerContext,
    config: DeviceSyncRuntimeConfig,
    report: &mut DeviceSyncReport,
) -> Result<(), DeviceSyncNetworkError> {
    // The caller checked the connection's authenticated endpoint against `context`.
    let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSync);
    let mut stream = connection.open_bi().await?;
    app.revalidate_sync_peer(&context)?;
    let local_open = match &descriptor {
        SelectedDocument::Account(descriptor) => {
            app.build_document_sync_open(descriptor, local_device, config.budget)?
        }
        SelectedDocument::Relationship(descriptor) => {
            app.build_relationship_sync_open(descriptor, local_device, config.budget)?
        }
    };
    app.revalidate_sync_peer(&context)?;
    write_record(
        &mut stream,
        &DeviceSyncRecord::from_sync_open(&local_open)?,
        limits,
        report,
    )
    .await?;
    let record = read_record(&mut stream, limits, report).await?;
    if record.record_kind == DeviceSyncRecordKind::SESSION_ERROR {
        return Err(remote_session_error(&record));
    }
    let remote_open = record.decode_sync_open()?;
    if remote_open.account_id != descriptor.account_id()
        || remote_open.document_id != descriptor.document_id()
        || remote_open.document != descriptor.wire_descriptor()
        || remote_open.device_id != context.peer_device_id()
        || remote_open.device_generation != context.peer_device_generation()
    {
        return Err(DeviceSyncNetworkError::UnexpectedDocument);
    }
    let account_id = descriptor.account_id();
    let core_commit = matches!(
        &descriptor,
        SelectedDocument::Account(descriptor)
            if descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
    )
    .then_some((app, account_id));
    let mut session = match descriptor {
        SelectedDocument::Account(descriptor) => {
            app.validate_sync_open(&context, &remote_open, &descriptor, config.budget)?;
            ActiveSyncSession::Account(
                DocumentSyncSession::open_on_cpu(
                    app,
                    context,
                    &remote_open,
                    descriptor,
                    local_actor(local_device)?,
                    config.document_limits,
                    config.budget,
                )
                .await?,
            )
        }
        SelectedDocument::Relationship(descriptor) => {
            app.validate_relationship_sync_open(
                &context,
                &remote_open,
                &descriptor,
                config.budget,
            )?;
            ActiveSyncSession::Relationship(
                Box::pin(RelationshipSyncSession::open_on_cpu(
                    app,
                    context,
                    &remote_open,
                    descriptor,
                    config.budget,
                ))
                .await?,
            )
        }
    };
    session.prepare_mailbox(app, local_device).await?;
    run_initiator_turns(&mut stream, &mut session, limits, report, core_commit).await?;
    session.finish_mailbox().await
}

async fn run_initiator_turns(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
    core_commit: Option<(&HubApp, AccountId)>,
) -> Result<(), DeviceSyncNetworkError> {
    loop {
        let (_, local_close) = write_next_turn(stream, session, limits, report).await?;
        let remote_close = receive_turn(stream, session, limits, report, core_commit).await?;
        report.turns = report.turns.saturating_add(1);
        if local_close && remote_close {
            stream.finish_session(limits.frame_read_timeout).await?;
            return Ok(());
        }
    }
}

async fn run_responder_turns(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession,
    limits: ProtocolLimits,
    rebuild: Option<(&HubApp, hub_core::ids::AccountId)>,
    rebuilt: &mut Option<std::sync::Arc<hub_store::CurrentAccountView>>,
    report: &mut DeviceSyncReport,
) -> Result<(), DeviceSyncNetworkError> {
    loop {
        let remote_close = receive_turn(stream, session, limits, report, rebuild).await?;
        let (record, local_close) = next_turn_record(session, report).await?;
        if let Some((app, account_id)) = rebuild {
            let rebuild_needed = local_close
                && remote_close
                && account_view_rebuild_needed(app, account_id, report)?;
            if should_rebuild_on_final_responder_close(local_close, remote_close, rebuild_needed) {
                *rebuilt = Some(app.current_view(account_id)?);
            }
        }
        write_record(stream, &record, limits, report).await?;
        report.turns = report.turns.saturating_add(1);
        if local_close && remote_close {
            stream.finish_session(limits.frame_read_timeout).await?;
            return Ok(());
        }
    }
}

async fn write_next_turn(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<(DeviceSyncRecordKind, bool), DeviceSyncNetworkError> {
    let (record, close) = next_turn_record(session, report).await?;
    let kind = record.record_kind;
    write_record(stream, &record, limits, report).await?;
    Ok((kind, close))
}

async fn next_turn_record(
    session: &mut ActiveSyncSession,
    report: &mut DeviceSyncReport,
) -> Result<(DeviceSyncRecord, bool), DeviceSyncNetworkError> {
    let (record, close) = match session.next_message().await? {
        Some(message) => {
            report.sent_messages = report.sent_messages.saturating_add(1);
            (DeviceSyncRecord::from_automerge_message(&message)?, false)
        }
        None => match session.next_mailbox_record().await? {
            Some(record) => (record, false),
            None => (
                DeviceSyncRecord::from_session_close(&SyncSessionClose {
                    ext: Default::default(),
                    version: WireVersion::new(),
                })?,
                true,
            ),
        },
    };
    Ok((record, close))
}

fn account_view_rebuild_needed(
    app: &HubApp,
    account_id: AccountId,
    report: &DeviceSyncReport,
) -> Result<bool, AccountViewCheckpointStoreError> {
    Ok(report.applied_changes > 0
        || app
            .store()
            .account_views()
            .current_view(account_id)?
            .is_none())
}

const fn should_rebuild_on_final_responder_close(
    local_close: bool,
    remote_close: bool,
    rebuild_needed: bool,
) -> bool {
    local_close && remote_close && rebuild_needed
}

async fn receive_turn(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
    core_commit: Option<(&HubApp, AccountId)>,
) -> Result<bool, DeviceSyncNetworkError> {
    let record = read_record(stream, limits, report).await?;
    if record.record_kind == DeviceSyncRecordKind::AUTOMERGE_MESSAGE {
        let applied_changes = session
            .receive_message(record.decode_automerge_message()?)
            .await?;
        if applied_changes > 0
            && let Some((app, account_id)) = core_commit
        {
            app.note_own_devices_refresh_needed(account_id);
        }
        report.received_messages = report.received_messages.saturating_add(1);
        report.applied_changes = report.applied_changes.saturating_add(applied_changes);
        return Ok(false);
    }
    if matches!(
        record.record_kind,
        DeviceSyncRecordKind::MAILBOX_STATE | DeviceSyncRecordKind::SLOT_PROPOSALS
    ) {
        report.mailbox_changed |= session.receive_mailbox_record(record).await?;
        return Ok(false);
    }
    if record.record_kind == DeviceSyncRecordKind::SESSION_CLOSE {
        record.decode_session_close()?;
        return Ok(true);
    }
    if record.record_kind == DeviceSyncRecordKind::SESSION_ERROR {
        return Err(remote_session_error(&record));
    }
    Err(DeviceSyncNetworkError::UnexpectedRecordKind(
        record.record_kind,
    ))
}

fn remote_session_error(record: &DeviceSyncRecord) -> DeviceSyncNetworkError {
    match record.decode_session_error() {
        Ok(error) => DeviceSyncNetworkError::RemoteError {
            code: error.error_code,
            detail: DeviceSyncErrorDetail::from_wire(error.detail.as_str()),
        },
        Err(error) => error.into(),
    }
}

async fn read_record(
    stream: &mut HubBiStream,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<DeviceSyncRecord, DeviceSyncNetworkError> {
    let frame = read_frame(
        stream.recv_mut(),
        &[MessageType::DeviceSync],
        limits.frame_read_timeout,
    )
    .await?;
    report.received_bytes = report
        .received_bytes
        .saturating_add(u64::try_from(frame.body().len()).unwrap_or(u64::MAX));
    Ok(frame.decode::<DeviceSyncBody>()?.decode_record()?)
}

async fn write_record(
    stream: &mut HubBiStream,
    record: &DeviceSyncRecord,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<(), DeviceSyncNetworkError> {
    let carrier = DeviceSyncBody::from_record(record)?;
    let encoded = encode_canonical_body(&carrier).map_err(FrameIoError::Canonical)?;
    write_frame(
        stream.send_mut(),
        MessageType::DeviceSync,
        &encoded,
        limits.frame_write_timeout,
    )
    .await?;
    report.sent_bytes = report
        .sent_bytes
        .saturating_add(u64::try_from(encoded.len()).unwrap_or(u64::MAX));
    Ok(())
}

async fn write_session_error(
    stream: &mut HubBiStream,
    error: &DeviceSyncNetworkError,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<(), DeviceSyncNetworkError> {
    let Some((error_code, detail)) = session_error_for(error) else {
        return Ok(());
    };
    let record = DeviceSyncRecord::from_session_error(&SyncSessionError {
        ext: Default::default(),
        version: WireVersion::new(),
        error_code,
        detail: SyncErrorDetail::new(detail.wire_name().to_owned())
            .expect("static device-sync error detail is bounded"),
    })?;
    write_record(stream, &record, limits, report).await?;
    let _ = stream.finish_session(limits.frame_read_timeout).await;
    Ok(())
}

/// What a peer is told about `error`: a code and a coarse detail, never local store state
/// (code review app-sync-dm #14). `None` for a failure of the connection itself.
fn session_error_for(
    error: &DeviceSyncNetworkError,
) -> Option<(DeviceSyncErrorCode, DeviceSyncErrorDetail)> {
    use DeviceSyncErrorCode as Code;
    use DeviceSyncErrorDetail as Detail;
    Some(match error {
        DeviceSyncNetworkError::Session(error) => document_session_error(error),
        DeviceSyncNetworkError::RelationshipSession(error) => relationship_session_error(error),
        DeviceSyncNetworkError::Authority(error) => authority_session_error(error),
        DeviceSyncNetworkError::UnexpectedDocument => (Code::INVALID_OPEN, Detail::InvalidOpen),
        DeviceSyncNetworkError::UnknownDocumentKind
        | DeviceSyncNetworkError::UnsupportedAutomergeFormat => {
            (Code::PROTOCOL, Detail::InvalidOpen)
        }
        // An unknown critical extension field or an unknown record/document kind in the remote
        // open is a newer sync format, not a malformed frame: the user is told to update.
        DeviceSyncNetworkError::Wire(error) if is_newer_sync_format(error) => {
            (Code::PROTOCOL, Detail::UnsupportedSyncFormat)
        }
        DeviceSyncNetworkError::Wire(_) | DeviceSyncNetworkError::UnexpectedRecordKind(_) => {
            (Code::PROTOCOL, Detail::Protocol)
        }
        DeviceSyncNetworkError::RelationshipRegistry(error) => relationship_registry_error(error),
        DeviceSyncNetworkError::Document(_)
        | DeviceSyncNetworkError::CatchUp(_)
        | DeviceSyncNetworkError::Store(_)
        | DeviceSyncNetworkError::AccountViewCheckpoint(_)
        | DeviceSyncNetworkError::Rebuild(_) => (Code::PROTOCOL, Detail::Rejected),
        DeviceSyncNetworkError::Connect(_)
        | DeviceSyncNetworkError::Stream(_)
        | DeviceSyncNetworkError::Frame(_)
        | DeviceSyncNetworkError::AuthenticatedEndpointChanged
        | DeviceSyncNetworkError::InvalidTarget
        | DeviceSyncNetworkError::RemoteError { .. }
        | DeviceSyncNetworkError::ConnectionTimeout => return None,
    })
}

/// Whether a device-sync decode error announces a newer format rather than corruption: an unknown
/// critical extension field, or an unknown record/document kind this build has no decoder for.
fn is_newer_sync_format(error: &DeviceSyncError) -> bool {
    matches!(
        error,
        DeviceSyncError::Canonical(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::CriticalField(_) | hub_core::codec::UnknownPart::Kind(_)
        ))
    )
}

fn authority_session_error(
    error: &SyncAuthorityStateError,
) -> (DeviceSyncErrorCode, DeviceSyncErrorDetail) {
    match error {
        SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::InvalidOpen(_)
            | AuthorizedPeerError::PeerSelectorMismatch
            | AuthorizedPeerError::DocumentMismatch,
        ) => (
            DeviceSyncErrorCode::INVALID_OPEN,
            DeviceSyncErrorDetail::InvalidOpen,
        ),
        _ => (
            DeviceSyncErrorCode::UNAUTHORIZED,
            DeviceSyncErrorDetail::Unauthorized,
        ),
    }
}

fn document_session_error(
    error: &DocumentSyncSessionError,
) -> (DeviceSyncErrorCode, DeviceSyncErrorDetail) {
    use DeviceSyncErrorCode as Code;
    use DeviceSyncErrorDetail as Detail;
    use DocumentSyncSessionError as Error;
    match error {
        Error::CpuUnavailable => (Code::BUSY, Detail::CpuUnavailable),
        Error::PeerStateChanged { .. } => (Code::CONFLICT, Detail::PeerStateChanged),
        Error::MessageMetadataExceeded
        | Error::MessageBytesExceeded
        | Error::SessionBytesExceeded
        | Error::SessionChangesExceeded => (Code::LIMIT_EXCEEDED, Detail::LimitExceeded),
        Error::Authority(_) | Error::Document(_) => (Code::UNAUTHORIZED, Detail::Rejected),
        Error::InvalidAutomergeMessage | Error::UnsupportedAutomergeMessageVersion => {
            (Code::PROTOCOL, Detail::InvalidMessage)
        }
        Error::SessionExpired => (Code::PROTOCOL, Detail::SessionExpired),
        Error::SessionTerminated => (Code::PROTOCOL, Detail::SessionTerminated),
        Error::DocumentOwnerUnavailable
        | Error::InvalidPersistedPeerState
        | Error::Registry(_)
        | Error::Mailbox(_)
        | Error::Store(_) => (Code::PROTOCOL, Detail::Rejected),
    }
}

fn relationship_session_error(
    error: &RelationshipSyncSessionError,
) -> (DeviceSyncErrorCode, DeviceSyncErrorDetail) {
    use DeviceSyncErrorCode as Code;
    use DeviceSyncErrorDetail as Detail;
    use RelationshipSyncSessionError as Error;
    match error {
        Error::PeerStateChanged { .. } => (Code::CONFLICT, Detail::PeerStateChanged),
        Error::MessageBytesExceeded
        | Error::SessionBytesExceeded
        | Error::SessionChangesExceeded => (Code::LIMIT_EXCEEDED, Detail::LimitExceeded),
        Error::Authority(_) | Error::Document(_) => (Code::UNAUTHORIZED, Detail::Rejected),
        Error::UnsupportedAutomergeMessageVersion => (Code::PROTOCOL, Detail::InvalidMessage),
        Error::Codec(error) => document_session_error(error),
        Error::SessionExpired => (Code::PROTOCOL, Detail::SessionExpired),
        Error::SessionTerminated => (Code::PROTOCOL, Detail::SessionTerminated),
        Error::Registry(error) => relationship_registry_error(error),
        Error::DocumentOwnerUnavailable | Error::Store(_) => (Code::PROTOCOL, Detail::Rejected),
    }
}

fn relationship_registry_error(
    error: &super::RelationshipDocumentRegistryError,
) -> (DeviceSyncErrorCode, DeviceSyncErrorDetail) {
    use super::RelationshipDocumentRegistryError as Error;
    match error {
        Error::RelationshipStore(
            hub_store::RelationshipStoreError::PublicationCasConflict
            | hub_store::RelationshipStoreError::RetirementCasConflict,
        ) => (
            DeviceSyncErrorCode::CONFLICT,
            DeviceSyncErrorDetail::PeerStateChanged,
        ),
        // The one refusal the opener acts on: it lets the sibling pull the document itself.
        Error::Publication(error)
            if matches!(
                **error,
                crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing
            ) =>
        {
            (
                DeviceSyncErrorCode::PROTOCOL,
                DeviceSyncErrorDetail::PeerAuthorityMissing,
            )
        }
        Error::RelationshipStore(hub_store::RelationshipStoreError::MissingPeerReservation) => (
            DeviceSyncErrorCode::PROTOCOL,
            DeviceSyncErrorDetail::PeerAuthorityMissing,
        ),
        Error::Authority(_) => (
            DeviceSyncErrorCode::UNAUTHORIZED,
            DeviceSyncErrorDetail::Rejected,
        ),
        _ => (
            DeviceSyncErrorCode::PROTOCOL,
            DeviceSyncErrorDetail::Rejected,
        ),
    }
}

fn record_sync_diagnostic(
    app: &HubApp,
    account_id: AccountId,
    direction: LocalDiagnosticDirection,
    result: &Result<(), DeviceSyncNetworkError>,
    byte_count: u64,
) {
    let outcome = match result {
        Ok(()) => LocalDiagnosticOutcome::Accepted,
        Err(error) => sync_diagnostic_outcome(error),
    };
    let _ = app.activity().record_local_diagnostic(
        account_id,
        unix_now_ms_saturating(),
        LocalDiagnosticObservation {
            direction,
            protocol: LocalDiagnosticProtocol::DeviceSync,
            outcome,
            byte_count,
            provider_detail: None,
        },
    );
}

fn sync_diagnostic_outcome(error: &DeviceSyncNetworkError) -> LocalDiagnosticOutcome {
    match error {
        DeviceSyncNetworkError::ConnectionTimeout
        | DeviceSyncNetworkError::Connect(HubConnectError::Timeout)
        | DeviceSyncNetworkError::Connect(HubConnectError::Resource(
            ProtocolResourceError::AcceptTimeout | ProtocolResourceError::ConnectionTimeout,
        ))
        | DeviceSyncNetworkError::Frame(FrameIoError::ReadTimeout | FrameIoError::WriteTimeout)
        | DeviceSyncNetworkError::Stream(
            HubStreamError::FinishTimeout | HubStreamError::AcknowledgementTimeout,
        )
        | DeviceSyncNetworkError::Stream(HubStreamError::Resource(
            ProtocolResourceError::AcceptTimeout | ProtocolResourceError::ConnectionTimeout,
        )) => LocalDiagnosticOutcome::TimedOut,
        DeviceSyncNetworkError::Connect(HubConnectError::Resource(
            ProtocolResourceError::ConnectionLimit | ProtocolResourceError::StreamLimit,
        ))
        | DeviceSyncNetworkError::Stream(HubStreamError::Resource(
            ProtocolResourceError::ConnectionLimit | ProtocolResourceError::StreamLimit,
        )) => LocalDiagnosticOutcome::RateLimited,
        DeviceSyncNetworkError::Wire(error) if is_newer_sync_format(error) => {
            LocalDiagnosticOutcome::Rejected
        }
        DeviceSyncNetworkError::Frame(
            FrameIoError::UnexpectedMessageType { .. }
            | FrameIoError::Frame(_)
            | FrameIoError::Canonical(_),
        )
        | DeviceSyncNetworkError::Wire(_)
        | DeviceSyncNetworkError::UnexpectedDocument
        | DeviceSyncNetworkError::UnexpectedRecordKind(_) => LocalDiagnosticOutcome::Malformed,
        DeviceSyncNetworkError::UnknownDocumentKind
        | DeviceSyncNetworkError::UnsupportedAutomergeFormat => LocalDiagnosticOutcome::Rejected,
        DeviceSyncNetworkError::Authority(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::InvalidOpen(_)
            | AuthorizedPeerError::PeerSelectorMismatch
            | AuthorizedPeerError::DocumentMismatch,
        )) => LocalDiagnosticOutcome::Malformed,
        DeviceSyncNetworkError::Connect(_)
        | DeviceSyncNetworkError::Stream(_)
        | DeviceSyncNetworkError::Frame(
            FrameIoError::ReadHeader(_)
            | FrameIoError::ReadBody(_)
            | FrameIoError::Write(_)
            | FrameIoError::Resource(_),
        ) => LocalDiagnosticOutcome::TransportError,
        DeviceSyncNetworkError::Session(error) => document_session_outcome(error),
        DeviceSyncNetworkError::RelationshipSession(error) => relationship_session_outcome(error),
        DeviceSyncNetworkError::Authority(_)
        | DeviceSyncNetworkError::AuthenticatedEndpointChanged
        | DeviceSyncNetworkError::RemoteError { .. }
        | DeviceSyncNetworkError::Document(_)
        | DeviceSyncNetworkError::CatchUp(_)
        | DeviceSyncNetworkError::RelationshipRegistry(_)
        | DeviceSyncNetworkError::Store(_)
        | DeviceSyncNetworkError::AccountViewCheckpoint(_)
        | DeviceSyncNetworkError::Rebuild(_)
        | DeviceSyncNetworkError::InvalidTarget => LocalDiagnosticOutcome::Rejected,
    }
}

fn document_session_outcome(error: &DocumentSyncSessionError) -> LocalDiagnosticOutcome {
    match error {
        DocumentSyncSessionError::CpuUnavailable => LocalDiagnosticOutcome::RateLimited,
        DocumentSyncSessionError::InvalidAutomergeMessage
        | DocumentSyncSessionError::UnsupportedAutomergeMessageVersion => {
            LocalDiagnosticOutcome::Malformed
        }
        DocumentSyncSessionError::MessageMetadataExceeded
        | DocumentSyncSessionError::MessageBytesExceeded
        | DocumentSyncSessionError::SessionBytesExceeded
        | DocumentSyncSessionError::SessionChangesExceeded => LocalDiagnosticOutcome::RateLimited,
        DocumentSyncSessionError::SessionExpired => LocalDiagnosticOutcome::TimedOut,
        DocumentSyncSessionError::DocumentOwnerUnavailable
        | DocumentSyncSessionError::InvalidPersistedPeerState
        | DocumentSyncSessionError::SessionTerminated
        | DocumentSyncSessionError::PeerStateChanged { .. }
        | DocumentSyncSessionError::Authority(_)
        | DocumentSyncSessionError::Registry(_)
        | DocumentSyncSessionError::Document(_)
        | DocumentSyncSessionError::Mailbox(_)
        | DocumentSyncSessionError::Store(_) => LocalDiagnosticOutcome::Rejected,
    }
}

fn relationship_session_outcome(error: &RelationshipSyncSessionError) -> LocalDiagnosticOutcome {
    match error {
        RelationshipSyncSessionError::UnsupportedAutomergeMessageVersion => {
            LocalDiagnosticOutcome::Malformed
        }
        RelationshipSyncSessionError::MessageBytesExceeded
        | RelationshipSyncSessionError::SessionBytesExceeded
        | RelationshipSyncSessionError::SessionChangesExceeded => {
            LocalDiagnosticOutcome::RateLimited
        }
        RelationshipSyncSessionError::SessionExpired => LocalDiagnosticOutcome::TimedOut,
        RelationshipSyncSessionError::Codec(error) => document_session_outcome(error),
        RelationshipSyncSessionError::DocumentOwnerUnavailable
        | RelationshipSyncSessionError::SessionTerminated
        | RelationshipSyncSessionError::PeerStateChanged { .. }
        | RelationshipSyncSessionError::Authority(_)
        | RelationshipSyncSessionError::Registry(_)
        | RelationshipSyncSessionError::Document(_)
        | RelationshipSyncSessionError::Store(_) => LocalDiagnosticOutcome::Rejected,
    }
}

fn descriptor_from_open(open: &SyncOpen) -> Result<SelectedDocument, DeviceSyncNetworkError> {
    let format_level = open
        .ext
        .automerge_format_level
        .unwrap_or(hub_core::device_sync::AUTOMERGE_FORMAT_LEVEL);
    if format_level != hub_core::device_sync::AUTOMERGE_FORMAT_LEVEL {
        return Err(DeviceSyncNetworkError::UnsupportedAutomergeFormat);
    }
    if !open.document.descriptor_kind.is_known() {
        return Err(DeviceSyncNetworkError::UnknownDocumentKind);
    }
    let descriptor = if let Some(body) = open.document.account.clone() {
        SelectedDocument::Account(
            AccountDocumentDescriptor::new(open.account_id, body)
                .map_err(|_| DeviceSyncNetworkError::UnexpectedDocument)?,
        )
    } else if let Some(body) = open.document.relationship.clone() {
        if body.owner_account != open.account_id {
            return Err(DeviceSyncNetworkError::UnexpectedDocument);
        }
        SelectedDocument::Relationship(
            RelationshipDocumentDescriptor::new(body)
                .map_err(|_| DeviceSyncNetworkError::UnexpectedDocument)?,
        )
    } else {
        return Err(DeviceSyncNetworkError::UnexpectedDocument);
    };
    if descriptor.document_id() != open.document_id {
        return Err(DeviceSyncNetworkError::UnexpectedDocument);
    }
    Ok(descriptor)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SelectedDocument {
    Account(AccountDocumentDescriptor),
    Relationship(RelationshipDocumentDescriptor),
}

impl SelectedDocument {
    fn applied_document(&self) -> DeviceSyncAppliedDocument {
        match self {
            Self::Account(descriptor)
                if descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE =>
            {
                DeviceSyncAppliedDocument::AccountCore
            }
            Self::Account(_) => DeviceSyncAppliedDocument::OtherAccount,
            Self::Relationship(_) => DeviceSyncAppliedDocument::Relationship,
        }
    }

    fn account_id(&self) -> hub_core::ids::AccountId {
        match self {
            Self::Account(descriptor) => descriptor.account_id,
            Self::Relationship(descriptor) => descriptor.account_id(),
        }
    }

    fn document_id(&self) -> hub_core::ids::DocumentId {
        match self {
            Self::Account(descriptor) => descriptor.document_id,
            Self::Relationship(descriptor) => descriptor.document_id,
        }
    }

    fn wire_descriptor(&self) -> SyncDocumentDescriptor {
        match self {
            Self::Account(descriptor) => SyncDocumentDescriptor::account(descriptor.body.clone()),
            Self::Relationship(descriptor) => {
                SyncDocumentDescriptor::relationship(descriptor.id_body.clone())
            }
        }
    }
}

struct SyncInvalidationBaseline {
    applied_document: DeviceSyncAppliedDocument,
    view: Option<std::sync::Arc<hub_store::CurrentAccountView>>,
    /// ADR 0055 plan slice S37f: the local account's Space directory before
    /// an account-core sync, left records included, which the checkpoint
    /// does not show; `None` for any other document, or when it could not
    /// be read.
    directory: Option<std::sync::Arc<hub_viewbase::SpaceDirectoryReduction>>,
}

/// What one sibling connection's relationship and other non-core sessions changed, so the
/// view is rebuilt and its invalidations published once when the connection ends (P-3). One
/// connection may carry sessions for more than one local account.
#[derive(Default)]
struct ConnectionInvalidation {
    accounts: BTreeMap<AccountId, AccountInvalidation>,
}

#[derive(Default)]
struct AccountInvalidation {
    baseline: Option<SyncInvalidationBaseline>,
    relationship_peers: BTreeSet<AccountId>,
    applied_changes: u32,
}

impl ConnectionInvalidation {
    /// Rebuilds each account's view once and publishes what this connection's non-core
    /// sessions changed, trying every account and returning the first error.
    fn finish(&mut self, app: &HubApp) -> Result<(), DeviceSyncNetworkError> {
        let mut first_error = None;
        for (account_id, account) in &mut self.accounts {
            if account.applied_changes == 0 {
                continue;
            }
            let rebuilt = match app.current_view(*account_id) {
                Ok(rebuilt) => rebuilt,
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error.into());
                    }
                    continue;
                }
            };
            let baseline = SyncInvalidationBaseline {
                applied_document: DeviceSyncAppliedDocument::Relationship,
                view: account.baseline.take().and_then(|baseline| baseline.view),
                directory: None,
            };
            let peers: Vec<_> = account.relationship_peers.iter().copied().collect();
            let mut report = DeviceSyncReport {
                applied_changes: account.applied_changes,
                ..DeviceSyncReport::default()
            };
            if let Err(error) =
                baseline.finalize(app, *account_id, Some(rebuilt), &peers, &mut report)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

impl SyncInvalidationBaseline {
    fn capture(
        app: &HubApp,
        descriptor: &SelectedDocument,
    ) -> Result<Self, AccountViewCheckpointStoreError> {
        let applied_document = descriptor.applied_document();
        let directory = (applied_document == DeviceSyncAppliedDocument::AccountCore)
            .then(|| crate::scoped_room::local_space_directory(app).ok())
            .flatten();
        Ok(Self {
            applied_document,
            view: app
                .store()
                .account_views()
                .current_view(descriptor.account_id())?
                .map(std::sync::Arc::new),
            directory,
        })
    }

    /// `rebuilt` is the view this session already rebuilt, if any; only without one is it
    /// rebuilt here. `peers` are the relationship peers this pass changed, if any.
    fn finalize(
        self,
        app: &HubApp,
        account_id: AccountId,
        rebuilt: Option<std::sync::Arc<hub_store::CurrentAccountView>>,
        peers: &[AccountId],
        report: &mut DeviceSyncReport,
    ) -> Result<(), DeviceSyncNetworkError> {
        publish_mailbox_changes(app, account_id, report);
        if report.applied_changes == 0 {
            return Ok(());
        }
        report.applied_document = Some(self.applied_document);
        let rebuilt = match rebuilt {
            Some(rebuilt) => rebuilt,
            None => app.current_view(account_id)?,
        };
        // ADR 0055 plan slice S37f: a changed Space directory changes the
        // Space list too -- a Space a sibling joined, left or is fetching.
        // Its left records count, which the view does not show: a joined and a
        // left record of one incarnation arriving together change no live
        // entry, yet hide the Space.
        let live_changed = self.view.as_ref().map_or_else(
            || !rebuilt.space_directory().is_empty(),
            |view| view.space_directory() != rebuilt.space_directory(),
        );
        let directory_changed = self.applied_document == DeviceSyncAppliedDocument::AccountCore
            && match (
                &self.directory,
                crate::scoped_room::local_space_directory(app).ok(),
            ) {
                (Some(before), Some(after)) => **before != *after,
                _ => live_changed,
            };
        let (projection_changed, routes_changed) = match self.applied_document {
            DeviceSyncAppliedDocument::AccountCore => self.view.as_ref().map_or_else(
                || {
                    let contacts_changed = rebuilt.contacts().next().is_some();
                    (
                        rebuilt.profile().is_some()
                            || !rebuilt.space_directory().is_empty()
                            || contacts_changed,
                        contacts_changed,
                    )
                },
                |view| {
                    let contacts_changed = view.contacts().ne(rebuilt.contacts());
                    (
                        view.profile() != rebuilt.profile()
                            || view.space_directory() != rebuilt.space_directory()
                            || contacts_changed,
                        contacts_changed,
                    )
                },
            ),
            DeviceSyncAppliedDocument::Relationship => self.view.as_ref().map_or_else(
                || {
                    let changed = peers.iter().any(|peer| {
                        rebuilt.peer(*peer).is_some_and(|row| {
                            row.contact.is_some() || !row.relationship_heads.is_empty()
                        })
                    });
                    (changed, changed)
                },
                |view| {
                    let changed = peers.iter().any(|peer| {
                        view.contact(*peer) != rebuilt.contact(*peer)
                            || view.peer(*peer).map(|row| &row.relationship_heads)
                                != rebuilt.peer(*peer).map(|row| &row.relationship_heads)
                    });
                    (changed, changed)
                },
            ),
            DeviceSyncAppliedDocument::OtherAccount => (false, false),
        };
        // The session runtimes read the directory again on the account's
        // projection changing.
        let projection_changed = projection_changed || directory_changed;
        if !projection_changed && !routes_changed {
            return Ok(());
        }
        let mut scopes = Vec::with_capacity(2);
        if projection_changed {
            scopes.push(match self.applied_document {
                DeviceSyncAppliedDocument::AccountCore
                | DeviceSyncAppliedDocument::Relationship => {
                    crate::StateInvalidationScope::AccountProjection
                }
                DeviceSyncAppliedDocument::OtherAccount => return Ok(()),
            });
        }
        if routes_changed {
            for peer in peers {
                app.network_route_changes.peer(account_id, *peer);
            }
            scopes.push(crate::StateInvalidationScope::NetworkRoutes);
        }
        if directory_changed {
            scopes.push(crate::StateInvalidationScope::SpaceList);
        }
        if routes_changed && !peers.is_empty() {
            // One precise hint and one combined event. Sending a separate
            // NetworkRoutes event first would expose an incomplete invalidation
            // batch and the generic publisher would schedule an unrelated audit.
            if projection_changed {
                app.scoped_room_runtime.blocks().invalidate();
            }
            let _ = app.state_invalidations.publish(account_id, scopes);
        } else {
            let _ = app.publish_state_invalidation(account_id, scopes);
        }
        Ok(())
    }
}

/// The mailbox wake block both the core path and the per-connection accumulator run at once.
fn publish_mailbox_changes(app: &HubApp, account_id: AccountId, report: &DeviceSyncReport) {
    if report.mailbox_changed {
        app.signal_mailbox_work(account_id);
        app.wake_mailbox_receive(account_id, crate::MailboxPollTrigger::ConfigurationChanged);
        app.wake_account_sync_from_sibling(account_id);
        let _ = app
            .publish_state_invalidation(account_id, [crate::StateInvalidationScope::NetworkRoutes]);
    }
}

// Active sessions own their existing sync state inline without another allocation per session.
#[allow(clippy::large_enum_variant)]
enum ActiveSyncSession {
    Account(DocumentSyncSession),
    Relationship(RelationshipSyncSession),
}

impl ActiveSyncSession {
    async fn finish_mailbox(&mut self) -> Result<(), DeviceSyncNetworkError> {
        if let Self::Account(session) = self {
            session.finish_mailbox_on_cpu().await?;
        }
        Ok(())
    }
    async fn prepare_mailbox(
        &mut self,
        app: &HubApp,
        device: &DeviceKeyBundle,
    ) -> Result<(), DeviceSyncNetworkError> {
        if let Self::Account(session) = self {
            let catalog = app
                .mailbox_catalog()
                .map_err(DocumentSyncSessionError::from)?;
            if let Some(account) = session
                .prepare_mailbox_on_cpu(catalog, device.mailbox_enrollment_signer())
                .await?
            {
                app.signal_mailbox_work(account);
                app.wake_account_sync_from_sibling(account);
            }
        }
        Ok(())
    }
    async fn next_mailbox_record(
        &mut self,
    ) -> Result<Option<DeviceSyncRecord>, DeviceSyncNetworkError> {
        match self {
            Self::Account(session) => Ok(session.next_mailbox_record_on_cpu().await?),
            Self::Relationship(_) => Ok(None),
        }
    }
    async fn receive_mailbox_record(
        &mut self,
        record: DeviceSyncRecord,
    ) -> Result<bool, DeviceSyncNetworkError> {
        match self {
            Self::Account(session) => Ok(session.receive_mailbox_record_on_cpu(record).await?),
            Self::Relationship(_) => Err(DeviceSyncNetworkError::UnexpectedRecordKind(
                DeviceSyncRecordKind::MAILBOX_STATE,
            )),
        }
    }
    async fn next_message(
        &mut self,
    ) -> Result<Option<hub_core::device_sync::AutomergeSyncMessage>, DeviceSyncNetworkError> {
        match self {
            Self::Account(session) => Ok(session.next_message_on_cpu().await?),
            Self::Relationship(session) => Ok(session.next_message_on_cpu().await?),
        }
    }

    async fn receive_message(
        &mut self,
        incoming: hub_core::device_sync::AutomergeSyncMessage,
    ) -> Result<u32, DeviceSyncNetworkError> {
        match self {
            Self::Account(session) => Ok(session
                .receive_message_on_cpu(incoming)
                .await?
                .applied_changes),
            Self::Relationship(session) => Ok(session.receive_message_on_cpu(incoming).await?),
        }
    }
}

fn local_actor(device: &DeviceKeyBundle) -> Result<DocumentActor, DocumentError> {
    DocumentActor::new(device.device_id(), device.generation())
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceSyncNetworkError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Wire(#[from] DeviceSyncError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    CatchUp(#[from] super::DocumentCatchUpError),
    #[error(transparent)]
    Session(Box<DocumentSyncSessionError>),
    #[error(transparent)]
    RelationshipSession(Box<RelationshipSyncSessionError>),
    #[error(transparent)]
    RelationshipRegistry(Box<super::RelationshipDocumentRegistryError>),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    AccountViewCheckpoint(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    Rebuild(Box<crate::RebuildAccountViewError>),
    #[error("device-sync peer selected an unexpected document")]
    UnexpectedDocument,
    #[error("device-sync peer selected a document kind unknown to this build")]
    UnknownDocumentKind,
    #[error("device-sync peer speaks an Automerge format this build does not")]
    UnsupportedAutomergeFormat,
    #[error("device-sync target generation must be nonzero")]
    InvalidTarget,
    #[error("Iroh authenticated endpoint changed after target authorization")]
    AuthenticatedEndpointChanged,
    #[error("unexpected device-sync record kind: {0:?}")]
    UnexpectedRecordKind(DeviceSyncRecordKind),
    #[error("remote device-sync session failed with {code:?} ({detail:?})")]
    RemoteError {
        code: hub_core::wire::DeviceSyncErrorCode,
        detail: DeviceSyncErrorDetail,
    },
    #[error("device-sync connection deadline elapsed")]
    ConnectionTimeout,
}

impl DeviceSyncNetworkError {
    /// Whether a device refused the session -- this one or the sibling, on the document, its
    /// authority or the store -- rather than the connection failing or timing out.
    #[must_use]
    pub fn is_refusal(&self) -> bool {
        sync_diagnostic_outcome(self) == LocalDiagnosticOutcome::Rejected
    }

    /// Whether the connection or a stream failed or timed out, as opposed to a device refusing
    /// the session or a local store failing.
    #[must_use]
    pub const fn is_transport_failure(&self) -> bool {
        matches!(
            self,
            Self::Connect(_) | Self::Stream(_) | Self::Frame(_) | Self::ConnectionTimeout
        )
    }

    /// Whether the sibling refused a pushed relationship document only because it holds no
    /// authority yet for the contact who wrote one of its lanes. That refusal makes the
    /// sibling pull the document itself, which refreshes the authority first (P-SIBLING-SYNC).
    #[must_use]
    pub const fn sibling_pulls_refused_relationship(&self) -> bool {
        matches!(
            self,
            Self::RemoteError {
                detail: DeviceSyncErrorDetail::PeerAuthorityMissing,
                ..
            }
        )
    }
}

/// The coarse reason a device-sync peer gives for ending a session: all a peer needs to act
/// on, and nothing about the sender's store (code review app-sync-dm #14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSyncErrorDetail {
    InvalidOpen,
    Unauthorized,
    Protocol,
    InvalidMessage,
    PeerStateChanged,
    LimitExceeded,
    SessionExpired,
    SessionTerminated,
    CpuUnavailable,
    /// The document, its registry or the store refused the session.
    Rejected,
    /// A pushed relationship names a contact the receiver holds no authority for yet: it pulls
    /// the document itself (P-SIBLING-SYNC).
    PeerAuthorityMissing,
    /// The remote open carries an unknown critical extension field: a newer sync format. The
    /// reader refuses it as unsupported, not as malformed.
    UnsupportedSyncFormat,
    Unknown,
}

/// Every detail: its wire name, then its local diagnostic names as a relationship-session
/// failure and as a peer's answer.
const DETAILS: [(DeviceSyncErrorDetail, &str, &str, &str); 13] = {
    use DeviceSyncErrorDetail as D;
    [
        (
            D::InvalidOpen,
            "invalid_open",
            "relationship_invalid_open",
            "remote_invalid_open",
        ),
        (
            D::Unauthorized,
            "unauthorized",
            "relationship_unauthorized",
            "remote_unauthorized",
        ),
        (
            D::Protocol,
            "protocol",
            "relationship_protocol",
            "remote_protocol",
        ),
        (
            D::InvalidMessage,
            "invalid_message",
            "relationship_invalid_message",
            "remote_invalid_message",
        ),
        (
            D::PeerStateChanged,
            "peer_state_changed",
            "relationship_peer_state_changed",
            "remote_peer_state_changed",
        ),
        (
            D::LimitExceeded,
            "limit_exceeded",
            "relationship_limit_exceeded",
            "remote_limit_exceeded",
        ),
        (
            D::SessionExpired,
            "session_expired",
            "relationship_session_expired",
            "remote_session_expired",
        ),
        (
            D::SessionTerminated,
            "session_terminated",
            "relationship_session_terminated",
            "remote_session_terminated",
        ),
        (
            D::CpuUnavailable,
            "cpu_unavailable",
            "relationship_cpu_unavailable",
            "remote_cpu_unavailable",
        ),
        (
            D::Rejected,
            "rejected",
            "relationship_rejected",
            "remote_rejected",
        ),
        (
            D::PeerAuthorityMissing,
            "peer_authority_missing",
            "relationship_peer_authority_missing",
            "remote_peer_authority_missing",
        ),
        (
            D::UnsupportedSyncFormat,
            "unsupported_sync_format",
            "relationship_unsupported_sync_format",
            "remote_unsupported_sync_format",
        ),
        (
            D::Unknown,
            "unknown",
            "relationship_unknown",
            "remote_unknown",
        ),
    ]
};

impl DeviceSyncErrorDetail {
    pub(crate) fn from_relationship_session(error: &RelationshipSyncSessionError) -> Self {
        relationship_session_error(error).1
    }

    fn from_wire(detail: &str) -> Self {
        DETAILS
            .iter()
            .find(|(_, wire, _, _)| *wire == detail)
            .map_or(Self::Unknown, |(detail, ..)| *detail)
    }

    const fn names(self) -> (&'static str, &'static str, &'static str) {
        let mut index = 0;
        while index < DETAILS.len() {
            let (detail, wire, relationship, remote) = DETAILS[index];
            if detail as u8 == self as u8 {
                return (wire, relationship, remote);
            }
            index += 1;
        }
        unreachable!()
    }

    const fn wire_name(self) -> &'static str {
        self.names().0
    }

    #[must_use]
    pub const fn relationship_diagnostic_name(self) -> &'static str {
        self.names().1
    }

    #[must_use]
    pub const fn remote_diagnostic_name(self) -> &'static str {
        self.names().2
    }
}

impl From<DocumentSyncSessionError> for DeviceSyncNetworkError {
    fn from(error: DocumentSyncSessionError) -> Self {
        Self::Session(Box::new(error))
    }
}

impl From<RelationshipSyncSessionError> for DeviceSyncNetworkError {
    fn from(error: RelationshipSyncSessionError) -> Self {
        Self::RelationshipSession(Box::new(error))
    }
}

impl From<super::RelationshipDocumentRegistryError> for DeviceSyncNetworkError {
    fn from(error: super::RelationshipDocumentRegistryError) -> Self {
        Self::RelationshipRegistry(Box::new(error))
    }
}

impl From<crate::RebuildAccountViewError> for DeviceSyncNetworkError {
    fn from(error: crate::RebuildAccountViewError) -> Self {
        Self::Rebuild(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finalize_reuses_the_view_the_session_rebuilt() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let app = fixture.app.as_ref();
        let account = fixture.local.account_id();
        let rebuilt = app.current_view(account).unwrap();
        let rebuilds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&rebuilds);
        crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
            app,
            Box::new(move |_| {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }),
        );
        let baseline = || SyncInvalidationBaseline {
            applied_document: DeviceSyncAppliedDocument::OtherAccount,
            view: Some(Arc::clone(&rebuilt)),
            directory: None,
        };
        let mut report = DeviceSyncReport {
            applied_changes: 1,
            ..DeviceSyncReport::default()
        };
        baseline()
            .finalize(app, account, Some(Arc::clone(&rebuilt)), &[], &mut report)
            .unwrap();
        assert_eq!(rebuilds.load(std::sync::atomic::Ordering::SeqCst), 0);
        hub_store::touch_account_evidence_for_test(app.store(), account);
        baseline()
            .finalize(app, account, None, &[], &mut report)
            .unwrap();
        assert_eq!(rebuilds.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn responder_rebuild_waits_for_final_dirty_close() {
        let dirty = true;
        let unchanged_with_current_checkpoint = false;

        assert!(!should_rebuild_on_final_responder_close(true, false, dirty));
        assert!(should_rebuild_on_final_responder_close(true, true, dirty));
        assert!(!should_rebuild_on_final_responder_close(
            true,
            true,
            unchanged_with_current_checkpoint,
        ));
    }

    #[test]
    fn diagnostic_outcomes_preserve_timeout_malformed_and_rate_limit() {
        for error in [
            DeviceSyncNetworkError::ConnectionTimeout,
            DeviceSyncNetworkError::Connect(HubConnectError::Timeout),
            DeviceSyncNetworkError::from(DocumentSyncSessionError::SessionExpired),
            DeviceSyncNetworkError::from(RelationshipSyncSessionError::SessionExpired),
        ] {
            assert_eq!(
                sync_diagnostic_outcome(&error),
                LocalDiagnosticOutcome::TimedOut
            );
        }
        assert_eq!(
            sync_diagnostic_outcome(&DeviceSyncNetworkError::from(
                DocumentSyncSessionError::InvalidAutomergeMessage,
            )),
            LocalDiagnosticOutcome::Malformed
        );
        assert_eq!(
            sync_diagnostic_outcome(&DeviceSyncNetworkError::Authority(
                SyncAuthorityStateError::Authorization(AuthorizedPeerError::InvalidOpen(
                    hub_core::device_sync::SyncOpenShapeError::ZeroDeviceGeneration,
                )),
            )),
            LocalDiagnosticOutcome::Malformed
        );
        assert_eq!(
            sync_diagnostic_outcome(&DeviceSyncNetworkError::from(
                DocumentSyncSessionError::MessageBytesExceeded,
            )),
            LocalDiagnosticOutcome::RateLimited
        );
        assert_eq!(
            sync_diagnostic_outcome(&DeviceSyncNetworkError::Frame(FrameIoError::Resource(
                ProtocolResourceError::AuthorityTransferByteLimit
            ),)),
            LocalDiagnosticOutcome::TransportError
        );
    }

    /// 0.0.1 test #80: a pairing reports a refused sync as such, not as a lost connection.
    #[test]
    fn refusals_are_told_apart_from_transport_failures() {
        assert!(
            DeviceSyncNetworkError::RemoteError {
                code: DeviceSyncErrorCode::PROTOCOL,
                detail: DeviceSyncErrorDetail::Rejected,
            }
            .is_refusal()
        );
        assert!(
            DeviceSyncNetworkError::from(RelationshipSyncSessionError::from(
                super::super::RelationshipDocumentRegistryError::from(
                    hub_store::RelationshipStoreError::SyncedDocumentRejected("refused")
                )
            ))
            .is_refusal()
        );
        assert!(!DeviceSyncNetworkError::ConnectionTimeout.is_refusal());
        assert!(!DeviceSyncNetworkError::Connect(HubConnectError::Timeout).is_refusal());
    }

    #[test]
    fn a_push_this_device_lacks_contact_authority_for_wakes_its_pull() {
        let refused = |error: super::super::RelationshipDocumentRegistryError| {
            DeviceSyncNetworkError::from(RelationshipSyncSessionError::from(error))
        };
        let missing_authority = refused(
            crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing.into(),
        );
        assert!(relationship_needs_local_pull(&missing_authority));
        assert!(relationship_needs_local_pull(&refused(
            hub_store::RelationshipStoreError::PublicationCasConflict.into()
        )));
        assert_eq!(
            session_error_for(&refused(
                hub_store::RelationshipStoreError::PublicationCasConflict.into()
            )),
            Some((
                DeviceSyncErrorCode::CONFLICT,
                DeviceSyncErrorDetail::PeerStateChanged
            )),
        );
        assert!(!relationship_needs_local_pull(&refused(
            crate::AccountViewPublicationError::EvidenceMismatch.into()
        )));
        // 0.0.1 test #80: a document refused on its records is no sibling ahead.
        assert!(!relationship_needs_local_pull(&refused(
            hub_store::RelationshipStoreError::SyncedDocumentRejected(
                "records not covered by verified reductions"
            )
            .into()
        )));

        let unreserved = refused(hub_store::RelationshipStoreError::MissingPeerReservation.into());
        assert!(relationship_needs_local_pull(&unreserved));
        let (code, detail) = session_error_for(&unreserved).unwrap();
        assert!(
            DeviceSyncNetworkError::RemoteError {
                code,
                detail: DeviceSyncErrorDetail::from_wire(detail.wire_name())
            }
            .sibling_pulls_refused_relationship()
        );

        // The opener reads that refusal as the sibling's own pull to come.
        let (code, detail) = session_error_for(&missing_authority).unwrap();
        let remote = DeviceSyncNetworkError::RemoteError {
            code,
            detail: DeviceSyncErrorDetail::from_wire(detail.wire_name()),
        };
        assert!(remote.sibling_pulls_refused_relationship());
        assert!(
            !DeviceSyncNetworkError::RemoteError {
                code,
                detail: DeviceSyncErrorDetail::Rejected,
            }
            .sibling_pulls_refused_relationship()
        );
    }

    #[test]
    fn remote_error_detail_accepts_only_closed_values() {
        for (detail, wire, ..) in DETAILS {
            assert_eq!(DeviceSyncErrorDetail::from_wire(wire), detail);
            assert_eq!(detail.wire_name(), wire);
        }
        // A store or registry failure reaches the peer only as `rejected`.
        assert_eq!(
            session_error_for(&DeviceSyncNetworkError::from(
                DocumentSyncSessionError::InvalidPersistedPeerState
            )),
            Some((
                DeviceSyncErrorCode::PROTOCOL,
                DeviceSyncErrorDetail::Rejected
            ))
        );
        assert_eq!(
            DeviceSyncErrorDetail::from_wire("peer supplied private detail"),
            DeviceSyncErrorDetail::Unknown
        );
        assert_eq!(
            DeviceSyncErrorDetail::from_wire("unsupported_sync_format"),
            DeviceSyncErrorDetail::UnsupportedSyncFormat
        );
    }

    const SYNC_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    use hub_crypto::{EntropyError, EntropySource};
    use hub_net::HubRouterBuilder;

    struct SyncEntropy(u8);

    impl EntropySource for SyncEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct SyncPair {
        _dir_a: tempfile::TempDir,
        _dir_b: tempfile::TempDir,
        app_a: Arc<HubApp>,
        app_b: Arc<HubApp>,
        device_a: Arc<DeviceKeyBundle>,
        device_b: Arc<DeviceKeyBundle>,
        endpoint_a: hub_net::IrohEndpoint,
        endpoint_b: hub_net::IrohEndpoint,
        endpoint_b_id: hub_core::ids::IrohEndpointId,
        core: AccountDocumentDescriptor,
        note: AccountDocumentDescriptor,
    }

    impl SyncPair {
        async fn new(seed: u8) -> Self {
            use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
            use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
            use hub_viewbase::validate_complete_governance;

            let root = hub_crypto::AccountMnemonic::import(SYNC_MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let account_id = root.account_id();
            let device_a = Arc::new(DeviceKeyBundle::generate(1, &mut SyncEntropy(seed)).unwrap());
            let device_b = Arc::new(
                DeviceKeyBundle::generate(1, &mut SyncEntropy(seed.wrapping_add(7))).unwrap(),
            );
            let secret_a = IrohSecretKey::from_bytes(&[seed; 32]);
            let secret_b = IrohSecretKey::from_bytes(&[seed.wrapping_add(1); 32]);
            let endpoint_a_id = IrohEndpointId::from_bytes(*secret_a.public().as_bytes());
            let endpoint_b_id = IrohEndpointId::from_bytes(*secret_b.public().as_bytes());
            let authorize_a = root
                .authorize_device(
                    &device_a,
                    endpoint_a_id,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let authorize_b = root
                .authorize_device(
                    &device_b,
                    endpoint_b_id,
                    GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
                    1,
                )
                .unwrap();
            validate_complete_governance(account_id, &[authorize_a.clone(), authorize_b.clone()])
                .unwrap();
            let core = AccountDocumentDescriptor::account_core(account_id).unwrap();
            let note = AccountDocumentDescriptor::note(account_id, 0, 1).unwrap();
            let dir_a = tempfile::tempdir().unwrap();
            let dir_b = tempfile::tempdir().unwrap();
            let app_a = Arc::new(HubApp::open(Some(dir_a.path())).unwrap());
            let app_b = Arc::new(HubApp::open(Some(dir_b.path())).unwrap());
            for app in [&app_a, &app_b] {
                let first = app.store().governance().append(&authorize_a, &[]).unwrap();
                app.store()
                    .governance()
                    .append(&authorize_b, &first)
                    .unwrap();
                app.rebuild_account(account_id, std::slice::from_ref(&core.body))
                    .unwrap();
            }
            let endpoint_a = EndpointConfig::new(secret_a, EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
            let endpoint_b = EndpointConfig::new(secret_b, EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
            Self {
                _dir_a: dir_a,
                _dir_b: dir_b,
                app_a,
                app_b,
                device_a,
                device_b,
                endpoint_a,
                endpoint_b,
                endpoint_b_id,
                core,
                note,
            }
        }

        fn context(&self) -> super::super::AuthorizedPeerContext {
            self.app_a
                .authorize_sync_peer(
                    self.core.account_id,
                    self.device_b.device_id(),
                    self.device_b.generation(),
                    self.endpoint_b_id,
                )
                .unwrap()
        }
    }

    #[derive(Debug)]
    struct ObservedDeviceSyncHandler {
        inner: DeviceSyncHandler,
        finished: Arc<tokio::sync::Notify>,
    }

    impl HubProtocolHandler for ObservedDeviceSyncHandler {
        async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
            let result = self.inner.accept(connection).await;
            self.finished.notify_one();
            result
        }
    }

    #[tokio::test]
    async fn a_second_document_stream_on_one_connection_is_served() {
        let pair = SyncPair::new(141).await;
        let core_context = pair.context();
        let note_context = pair.context();
        let router = HubRouterBuilder::new(pair.endpoint_b)
            .accept_handler(
                HubProtocol::DeviceSync,
                DeviceSyncHandler::new(
                    pair.app_b.clone(),
                    pair.device_b.clone(),
                    DeviceSyncRuntimeConfig::production(),
                ),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let connection = HubDialer::new(HubProtocol::DeviceSync)
            .connect(&pair.endpoint_a, router.endpoint().addr())
            .await
            .unwrap();
        for (descriptor, context) in [
            (pair.core.clone(), core_context),
            (pair.note.clone(), note_context),
        ] {
            let mut report = DeviceSyncReport::default();
            timeout(
                std::time::Duration::from_secs(10),
                run_initiator(
                    &pair.app_a,
                    &connection,
                    &pair.device_a,
                    SelectedDocument::Account(descriptor),
                    context,
                    DeviceSyncRuntimeConfig::production(),
                    &mut report,
                ),
            )
            .await
            .expect("document sync timed out")
            .expect("document sync succeeds");
            assert!(report.received_messages > 0);
        }

        connection.close(0u8.into(), b"two documents complete");
        pair.endpoint_a.close().await;
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn the_responder_ends_when_the_initiator_closes() {
        let pair = SyncPair::new(151).await;
        let context = pair.context();
        let finished = Arc::new(tokio::sync::Notify::new());
        let router = HubRouterBuilder::new(pair.endpoint_b)
            .accept_handler(
                HubProtocol::DeviceSync,
                ObservedDeviceSyncHandler {
                    inner: DeviceSyncHandler::new(
                        pair.app_b.clone(),
                        pair.device_b.clone(),
                        DeviceSyncRuntimeConfig::production(),
                    ),
                    finished: Arc::clone(&finished),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let connection = HubDialer::new(HubProtocol::DeviceSync)
            .connect(&pair.endpoint_a, router.endpoint().addr())
            .await
            .unwrap();
        let mut report = DeviceSyncReport::default();
        timeout(
            std::time::Duration::from_secs(10),
            run_initiator(
                &pair.app_a,
                &connection,
                &pair.device_a,
                SelectedDocument::Account(pair.core.clone()),
                context,
                DeviceSyncRuntimeConfig::production(),
                &mut report,
            ),
        )
        .await
        .expect("document sync timed out")
        .expect("document sync succeeds");
        connection.close(0u8.into(), b"initiator closed");
        timeout(std::time::Duration::from_secs(5), finished.notified())
            .await
            .expect("responder did not end after the initiator closed");

        pair.endpoint_a.close().await;
        router.shutdown().await.unwrap();
    }

    /// FC-15: a record kind a newer sibling syncs is a newer format, not a protocol error.
    #[test]
    fn an_unknown_record_kind_is_a_newer_sync_format_not_protocol() {
        let error = DeviceSyncNetworkError::Wire(DeviceSyncError::Canonical(
            hub_core::codec::CanonicalWireError::Unknown(hub_core::codec::UnknownPart::Kind(7)),
        ));
        assert_eq!(
            session_error_for(&error),
            Some((
                DeviceSyncErrorCode::PROTOCOL,
                DeviceSyncErrorDetail::UnsupportedSyncFormat
            ))
        );
        assert_eq!(
            sync_diagnostic_outcome(&error),
            LocalDiagnosticOutcome::Rejected
        );
    }

    #[test]
    fn an_open_with_an_unknown_critical_field_is_unsupported_not_malformed() {
        use hub_core::{
            bounded::BoundedBytes,
            codec::{OpaqueExtensions, encode_canonical_body},
            device_sync::{DeviceSyncRecordKind, SyncBudget},
            document::SyncDocumentDescriptor,
            governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
            ids::ManifestId,
        };

        let account_id = AccountId::from_bytes([1; 32]);
        let document = SyncDocumentDescriptor::account(DocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        });
        let open = SyncOpen {
            version: hub_core::wire::WireVersion::new(),
            account_id,
            document_id: document.derive_document_id().unwrap(),
            document,
            manifest_id: ManifestId::from_bytes([2; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            advertised_heads: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            budget: SyncBudget::profile_maximum(),
            ext: hub_core::device_sync::SyncOpenExt::default(),
        };
        // The typed encoder refuses an odd unknown field, so a newer build's bytes are simulated
        // by appending one region entry: field 3, five bytes.
        let mut payload = encode_canonical_body(&open).unwrap();
        payload.extend_from_slice(&[7, 3, 5, 7, 7, 7, 7, 7]);
        let record = DeviceSyncRecord {
            version: hub_core::wire::WireVersion::new(),
            record_kind: DeviceSyncRecordKind::SYNC_OPEN,
            schema_version: 1,
            payload: BoundedBytes::new(payload).unwrap(),
            ext: OpaqueExtensions::empty(),
        };
        let error = DeviceSyncNetworkError::Wire(record.decode_sync_open().unwrap_err());
        assert_eq!(
            session_error_for(&error),
            Some((
                DeviceSyncErrorCode::PROTOCOL,
                DeviceSyncErrorDetail::UnsupportedSyncFormat
            ))
        );
        assert!(error.is_refusal());
        assert_eq!(
            sync_diagnostic_outcome(&error),
            LocalDiagnosticOutcome::Rejected
        );
        assert_eq!(
            DeviceSyncErrorDetail::UnsupportedSyncFormat.wire_name(),
            "unsupported_sync_format"
        );
    }

    #[derive(Debug)]
    struct CountingDeviceSyncHandler {
        inner: DeviceSyncHandler,
        connections: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl HubProtocolHandler for CountingDeviceSyncHandler {
        async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
            self.connections
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.accept(connection).await
        }
    }

    #[tokio::test]
    async fn a_pass_syncs_three_documents_over_one_connection() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let pair = SyncPair::new(161).await;
        let connections = Arc::new(AtomicUsize::new(0));
        let router = HubRouterBuilder::new(pair.endpoint_b)
            .accept_handler(
                HubProtocol::DeviceSync,
                CountingDeviceSyncHandler {
                    inner: DeviceSyncHandler::new(
                        pair.app_b.clone(),
                        pair.device_b.clone(),
                        DeviceSyncRuntimeConfig::production(),
                    ),
                    connections: Arc::clone(&connections),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
        let target = DeviceSyncTarget::new(
            pair.device_b.device_id(),
            pair.device_b.generation(),
            router.endpoint().addr(),
        )
        .unwrap();
        let mut pass = client.open_pass(target.clone());
        for descriptor in [
            pair.core.clone(),
            AccountDocumentDescriptor::note(pair.core.account_id, 0, 1).unwrap(),
            AccountDocumentDescriptor::note(pair.core.account_id, 1, 1).unwrap(),
        ] {
            timeout(
                std::time::Duration::from_secs(10),
                client.sync_managed_document(
                    &pair.app_a,
                    &pair.endpoint_a,
                    target.clone(),
                    &pair.device_a,
                    descriptor,
                    &mut pass,
                ),
            )
            .await
            .expect("document sync timed out")
            .expect("document sync succeeds");
        }
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        drop(pass);
        pair.endpoint_a.close().await;
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_pass_redials_after_a_broken_connection() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let pair = SyncPair::new(171).await;
        let connections = Arc::new(AtomicUsize::new(0));
        let router = HubRouterBuilder::new(pair.endpoint_b)
            .accept_handler(
                HubProtocol::DeviceSync,
                CountingDeviceSyncHandler {
                    inner: DeviceSyncHandler::new(
                        pair.app_b.clone(),
                        pair.device_b.clone(),
                        DeviceSyncRuntimeConfig::production(),
                    ),
                    connections: Arc::clone(&connections),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
        let target = DeviceSyncTarget::new(
            pair.device_b.device_id(),
            pair.device_b.generation(),
            router.endpoint().addr(),
        )
        .unwrap();
        let mut pass = client.open_pass(target.clone());
        let first = AccountDocumentDescriptor::note(pair.core.account_id, 0, 1).unwrap();
        client
            .sync_managed_document(
                &pair.app_a,
                &pair.endpoint_a,
                target.clone(),
                &pair.device_a,
                first,
                &mut pass,
            )
            .await
            .unwrap();
        pass.connection
            .take()
            .expect("the first session opened a connection")
            .close(0u8.into(), b"responder closed");
        let second = AccountDocumentDescriptor::note(pair.core.account_id, 1, 1).unwrap();
        timeout(
            std::time::Duration::from_secs(10),
            client.sync_managed_document(
                &pair.app_a,
                &pair.endpoint_a,
                target,
                &pair.device_a,
                second,
                &mut pass,
            ),
        )
        .await
        .expect("second document sync timed out")
        .expect("second document sync succeeds on a fresh connection");
        assert_eq!(connections.load(Ordering::SeqCst), 2);

        drop(pass);
        pair.endpoint_a.close().await;
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_refused_session_keeps_the_connection_for_the_next_document() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let pair = SyncPair::new(181).await;
        let connections = Arc::new(AtomicUsize::new(0));
        let router = HubRouterBuilder::new(pair.endpoint_b)
            .accept_handler(
                HubProtocol::DeviceSync,
                CountingDeviceSyncHandler {
                    inner: DeviceSyncHandler::new(
                        pair.app_b.clone(),
                        pair.device_b.clone(),
                        DeviceSyncRuntimeConfig::production(),
                    ),
                    connections: Arc::clone(&connections),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
        let target = DeviceSyncTarget::new(
            pair.device_b.device_id(),
            pair.device_b.generation(),
            router.endpoint().addr(),
        )
        .unwrap();
        let mut pass = client.open_pass(target.clone());
        let refused =
            RelationshipDocumentDescriptor::new(hub_core::document::RelationshipDocumentIdBody {
                version: hub_core::wire::WireVersion::new(),
                owner_account: AccountId::from_bytes([0x99; 32]),
                peer_account: AccountId::from_bytes([0xEE; 32]),
                generation: 1,
            })
            .unwrap();
        let refusal = client
            .sync_managed_relationship_document(
                &pair.app_a,
                &pair.endpoint_a,
                target.clone(),
                &pair.device_a,
                refused,
                &mut pass,
            )
            .await
            .unwrap_err();
        assert!(refusal.is_refusal());
        let note = AccountDocumentDescriptor::note(pair.core.account_id, 0, 1).unwrap();
        timeout(
            std::time::Duration::from_secs(10),
            client.sync_managed_document(
                &pair.app_a,
                &pair.endpoint_a,
                target,
                &pair.device_a,
                note,
                &mut pass,
            ),
        )
        .await
        .expect("second document sync timed out")
        .expect("second document sync succeeds on the kept connection");
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        drop(pass);
        pair.endpoint_a.close().await;
        router.shutdown().await.unwrap();
    }

    #[derive(Debug)]
    struct OneSessionThenBreak {
        inner: DeviceSyncHandler,
        connections: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl HubProtocolHandler for OneSessionThenBreak {
        async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
            self.connections
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut invalidation = ConnectionInvalidation::default();
            let mut served = 0_usize;
            loop {
                let stream = match connection.accept_bi().await {
                    Ok(stream) => stream,
                    Err(HubStreamError::Resource(_)) => continue,
                    Err(_) => break,
                };
                served += 1;
                if served == 2 {
                    connection.close(0u8.into(), b"break after first session");
                    break;
                }
                let mut report = DeviceSyncReport::default();
                let _ = self
                    .inner
                    .run_responder_stream(&connection, stream, &mut report, &mut invalidation)
                    .await;
            }
            let _ = crate::run_store_work(|| invalidation.finish(self.inner.app.as_ref()));
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_session_on_a_dead_reused_connection_is_retried_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let pair = SyncPair::new(191).await;
        let connections = Arc::new(AtomicUsize::new(0));
        let router = HubRouterBuilder::new(pair.endpoint_b)
            .accept_handler(
                HubProtocol::DeviceSync,
                OneSessionThenBreak {
                    inner: DeviceSyncHandler::new(
                        pair.app_b.clone(),
                        pair.device_b.clone(),
                        DeviceSyncRuntimeConfig::production(),
                    ),
                    connections: Arc::clone(&connections),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = DeviceSyncClient::new(DeviceSyncRuntimeConfig::production());
        let target = DeviceSyncTarget::new(
            pair.device_b.device_id(),
            pair.device_b.generation(),
            router.endpoint().addr(),
        )
        .unwrap();
        let mut pass = client.open_pass(target.clone());
        let first = AccountDocumentDescriptor::note(pair.core.account_id, 0, 1).unwrap();
        client
            .sync_managed_document(
                &pair.app_a,
                &pair.endpoint_a,
                target.clone(),
                &pair.device_a,
                first,
                &mut pass,
            )
            .await
            .unwrap();
        let second = AccountDocumentDescriptor::note(pair.core.account_id, 1, 1).unwrap();
        timeout(
            std::time::Duration::from_secs(10),
            client.sync_managed_document(
                &pair.app_a,
                &pair.endpoint_a,
                target,
                &pair.device_a,
                second,
                &mut pass,
            ),
        )
        .await
        .expect("retried document sync timed out")
        .expect("second document sync succeeds after one retry");
        assert_eq!(connections.load(Ordering::SeqCst), 2);

        drop(pass);
        pair.endpoint_a.close().await;
        router.shutdown().await.unwrap();
    }
}
