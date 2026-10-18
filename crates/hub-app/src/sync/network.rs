use std::{future::Future, sync::Arc};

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

    async fn run_responder(
        &self,
        connection: HubConnection,
        report: &mut DeviceSyncReport,
    ) -> Result<(), DeviceSyncNetworkError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSync);
        let mut stream = match timeout(limits.frame_read_timeout, connection.accept_bi()).await {
            Ok(result) => result?,
            Err(_) => return Err(DeviceSyncNetworkError::ConnectionTimeout),
        };
        // The account of an authorized sibling's relationship-document push, if this is one.
        let mut relationship_push = None;
        let result = async {
            let remote_open = read_record(&mut stream, limits, report)
                .await?
                .decode_sync_open()?;
            let descriptor = descriptor_from_open(&remote_open)?;
            let invalidation = SyncInvalidationBaseline::capture(self.app.as_ref(), &descriptor)?;
            // An account-core session rebuilds the responder's view before its final record, so
            // the initiator sees the view current once the session closes.
            let rebuild_view = matches!(
                &descriptor,
                SelectedDocument::Account(descriptor)
                    if descriptor.body.document_kind == DocumentKind::ACCOUNT_CORE
            );
            let account_id = descriptor.account_id();
            let context = self.app.authorize_sync_peer(
                descriptor.account_id(),
                remote_open.device_id,
                remote_open.device_generation,
                peer.endpoint_id(),
            )?;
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
                SelectedDocument::Relationship(descriptor) => {
                    ActiveSyncSession::Relationship(self.app.open_relationship_sync_session(
                        context,
                        &remote_open,
                        descriptor,
                        self.config.budget,
                    )?)
                }
            };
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
                rebuilt = self.app.rebuild_account_view(account_id).ok();
            }
            let finalization =
                invalidation.finalize(self.app.as_ref(), account_id, rebuilt, report);
            if result.is_ok() {
                finalization?;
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
/// wrote one of its lanes, or the reservation and publication state of that contact.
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
        super::RelationshipDocumentRegistryError::RelationshipStore(_) => true,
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
        let mut report = DeviceSyncReport::default();
        let result = self.run_responder(connection, &mut report).await;
        if let Some(account_id) = self.diagnostic_account_id {
            record_sync_diagnostic(
                &self.app,
                account_id,
                LocalDiagnosticDirection::Inbound,
                &result,
                report.total_bytes(),
            );
        }
        result.map_err(ProtocolAcceptError::from_err)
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

impl DeviceSyncClient {
    #[must_use]
    pub fn new(config: DeviceSyncRuntimeConfig) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::DeviceSync),
            config,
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
        self.sync_document_with_connection_hook(
            app,
            endpoint,
            target,
            local_device,
            descriptor,
            || async {},
        )
        .await
    }

    pub async fn sync_document_with_connection_hook<F, Fut>(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: AccountDocumentDescriptor,
        on_connected: F,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = ()> + Send,
    {
        self.sync_document_inner(
            app,
            endpoint,
            target,
            local_device,
            descriptor,
            false,
            on_connected,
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
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        self.sync_document_inner(
            app,
            endpoint,
            target,
            local_device,
            descriptor,
            true,
            || async {},
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn sync_document_inner<F, Fut>(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: AccountDocumentDescriptor,
        managed: bool,
        on_connected: F,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = ()> + Send,
    {
        let expected_endpoint =
            hub_core::ids::IrohEndpointId::from_bytes(*target.destination.id.as_bytes());
        let account_id = descriptor.account_id;
        let selected = SelectedDocument::Account(descriptor);
        let invalidation = SyncInvalidationBaseline::capture(app, &selected)?;
        let context = app.authorize_sync_peer(
            selected.account_id(),
            target.device_id,
            target.device_generation,
            expected_endpoint,
        )?;
        let mut report = DeviceSyncReport::default();
        let connection = match self.dialer.connect(endpoint, target.destination).await {
            Ok(connection) => connection,
            Err(error) => {
                let result = Err(DeviceSyncNetworkError::from(error));
                record_sync_diagnostic(
                    app,
                    account_id,
                    LocalDiagnosticDirection::Outbound,
                    &result,
                    0,
                );
                return result.map(|()| report);
            }
        };
        if AuthenticatedTransportPeer::from_connection(&connection).endpoint_id()
            != context.authenticated_endpoint_id()
        {
            connection.close(0u8.into(), b"device sync endpoint mismatch");
            let result = Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
            record_sync_diagnostic(
                app,
                account_id,
                LocalDiagnosticDirection::Outbound,
                &result,
                0,
            );
            return result.map(|()| report);
        }
        let result = match timeout(self.dialer.limits().connection_timeout, async {
            on_connected().await;
            run_initiator(
                app,
                &connection,
                local_device,
                selected,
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
        connection.close(0u8.into(), b"device sync closed");
        record_sync_diagnostic(
            app,
            account_id,
            LocalDiagnosticDirection::Outbound,
            &result,
            report.total_bytes(),
        );
        let finalization =
            (!managed).then(|| invalidation.finalize(app, account_id, None, &mut report));
        if result.is_ok()
            && let Some(finalization) = finalization
        {
            finalization?;
        }
        result.map(|()| report)
    }

    pub async fn sync_relationship_document(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: RelationshipDocumentDescriptor,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        self.sync_relationship_document_inner(
            app,
            endpoint,
            target,
            local_device,
            descriptor,
            false,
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
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        self.sync_relationship_document_inner(app, endpoint, target, local_device, descriptor, true)
            .await
    }

    async fn sync_relationship_document_inner(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: RelationshipDocumentDescriptor,
        managed: bool,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let account_id = descriptor.account_id();
        let selected = SelectedDocument::Relationship(descriptor);
        let invalidation = SyncInvalidationBaseline::capture(app, &selected)?;
        let expected_endpoint =
            hub_core::ids::IrohEndpointId::from_bytes(*target.destination.id.as_bytes());
        let context = app.authorize_sync_peer(
            selected.account_id(),
            target.device_id,
            target.device_generation,
            expected_endpoint,
        )?;
        let mut report = DeviceSyncReport::default();
        let connection = match self.dialer.connect(endpoint, target.destination).await {
            Ok(connection) => connection,
            Err(error) => {
                let result = Err(DeviceSyncNetworkError::from(error));
                record_sync_diagnostic(
                    app,
                    account_id,
                    LocalDiagnosticDirection::Outbound,
                    &result,
                    0,
                );
                return result.map(|()| report);
            }
        };
        if AuthenticatedTransportPeer::from_connection(&connection).endpoint_id()
            != context.authenticated_endpoint_id()
        {
            connection.close(0u8.into(), b"device sync endpoint mismatch");
            let result = Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
            record_sync_diagnostic(
                app,
                account_id,
                LocalDiagnosticDirection::Outbound,
                &result,
                0,
            );
            return result.map(|()| report);
        }
        let result = match timeout(
            self.dialer.limits().connection_timeout,
            run_initiator(
                app,
                &connection,
                local_device,
                selected,
                context,
                self.config,
                &mut report,
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(DeviceSyncNetworkError::ConnectionTimeout),
        };
        connection.close(0u8.into(), b"device sync closed");
        record_sync_diagnostic(
            app,
            account_id,
            LocalDiagnosticDirection::Outbound,
            &result,
            report.total_bytes(),
        );
        let finalization =
            (!managed).then(|| invalidation.finalize(app, account_id, None, &mut report));
        if result.is_ok()
            && let Some(finalization) = finalization
        {
            finalization?;
        }
        result.map(|()| report)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceSyncReport {
    pub sent_messages: u32,
    pub received_messages: u32,
    pub applied_changes: u32,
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
    let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSync);
    let peer = AuthenticatedTransportPeer::from_connection(connection);
    if peer.endpoint_id() != context.authenticated_endpoint_id() {
        return Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
    }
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
            ActiveSyncSession::Relationship(app.open_relationship_sync_session(
                context,
                &remote_open,
                descriptor,
                config.budget,
            )?)
        }
    };
    run_initiator_turns(&mut stream, &mut session, limits, report).await
}

async fn run_initiator_turns(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<(), DeviceSyncNetworkError> {
    loop {
        let (_, local_close) = write_next_turn(stream, session, limits, report).await?;
        let remote_close = receive_turn(stream, session, limits, report).await?;
        report.turns = report.turns.saturating_add(1);
        if local_close && remote_close {
            stream.finish_session(limits.frame_read_timeout).await?;
            return Ok(());
        }
    }
}

async fn run_responder_turns(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    rebuild: Option<(&HubApp, hub_core::ids::AccountId)>,
    rebuilt: &mut Option<hub_core::account_view::AccountViewCheckpoint>,
    report: &mut DeviceSyncReport,
) -> Result<(), DeviceSyncNetworkError> {
    loop {
        let remote_close = receive_turn(stream, session, limits, report).await?;
        let (record, local_close) = next_turn_record(session, report).await?;
        if let Some((app, account_id)) = rebuild {
            let rebuild_needed = local_close
                && remote_close
                && account_view_rebuild_needed(app, account_id, report)?;
            if should_rebuild_on_final_responder_close(local_close, remote_close, rebuild_needed) {
                *rebuilt = Some(app.rebuild_account_view(account_id)?);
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
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<(DeviceSyncRecordKind, bool), DeviceSyncNetworkError> {
    let (record, close) = next_turn_record(session, report).await?;
    let kind = record.record_kind;
    write_record(stream, &record, limits, report).await?;
    Ok((kind, close))
}

async fn next_turn_record(
    session: &mut ActiveSyncSession<'_>,
    report: &mut DeviceSyncReport,
) -> Result<(DeviceSyncRecord, bool), DeviceSyncNetworkError> {
    let (record, close) = match session.next_message().await? {
        Some(message) => {
            report.sent_messages = report.sent_messages.saturating_add(1);
            (DeviceSyncRecord::from_automerge_message(&message)?, false)
        }
        None => (
            DeviceSyncRecord::from_session_close(&SyncSessionClose {
                version: WireVersion::new(),
            })?,
            true,
        ),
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
            .load_current_checkpoint(account_id)?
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
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<bool, DeviceSyncNetworkError> {
    let record = read_record(stream, limits, report).await?;
    if record.record_kind == DeviceSyncRecordKind::AUTOMERGE_MESSAGE {
        let applied_changes = session
            .receive_message(record.decode_automerge_message()?)
            .await?;
        report.received_messages = report.received_messages.saturating_add(1);
        report.applied_changes = report.applied_changes.saturating_add(applied_changes);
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
        version: WireVersion::new(),
        error_code,
        detail: SyncErrorDetail::new(detail.to_owned())
            .expect("static device-sync error detail is bounded"),
    })?;
    write_record(stream, &record, limits, report).await?;
    let _ = stream.finish_session(limits.frame_read_timeout).await;
    Ok(())
}

fn session_error_for(
    error: &DeviceSyncNetworkError,
) -> Option<(DeviceSyncErrorCode, &'static str)> {
    let error = match error {
        DeviceSyncNetworkError::Session(error) => document_session_error(error),
        DeviceSyncNetworkError::RelationshipSession(error) => relationship_session_error(error),
        DeviceSyncNetworkError::Authority(error) => authority_session_error(error),
        DeviceSyncNetworkError::UnexpectedDocument => {
            (DeviceSyncErrorCode::INVALID_OPEN, "invalid_open")
        }
        DeviceSyncNetworkError::Wire(_) | DeviceSyncNetworkError::UnexpectedRecordKind(_) => {
            (DeviceSyncErrorCode::PROTOCOL, "protocol")
        }
        DeviceSyncNetworkError::Document(_) => (DeviceSyncErrorCode::PROTOCOL, "document_rejected"),
        DeviceSyncNetworkError::CatchUp(_) => (DeviceSyncErrorCode::PROTOCOL, "catch_up_rejected"),
        DeviceSyncNetworkError::RelationshipRegistry(error) => relationship_registry_error(error),
        DeviceSyncNetworkError::Store(_) => (DeviceSyncErrorCode::PROTOCOL, "store_rejected"),
        DeviceSyncNetworkError::AccountViewCheckpoint(_) => {
            (DeviceSyncErrorCode::PROTOCOL, "account_view_rejected")
        }
        DeviceSyncNetworkError::Rebuild(_) => (DeviceSyncErrorCode::PROTOCOL, "rebuild_rejected"),
        DeviceSyncNetworkError::Connect(_)
        | DeviceSyncNetworkError::Stream(_)
        | DeviceSyncNetworkError::Frame(_)
        | DeviceSyncNetworkError::AuthenticatedEndpointChanged
        | DeviceSyncNetworkError::InvalidTarget
        | DeviceSyncNetworkError::RemoteError { .. }
        | DeviceSyncNetworkError::ConnectionTimeout => return None,
    };
    Some(error)
}

fn authority_session_error(error: &SyncAuthorityStateError) -> (DeviceSyncErrorCode, &'static str) {
    match error {
        SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::InvalidOpen(_)
            | AuthorizedPeerError::PeerSelectorMismatch
            | AuthorizedPeerError::DocumentMismatch,
        ) => (DeviceSyncErrorCode::INVALID_OPEN, "invalid_open"),
        _ => (DeviceSyncErrorCode::UNAUTHORIZED, "unauthorized"),
    }
}

fn document_session_error(error: &DocumentSyncSessionError) -> (DeviceSyncErrorCode, &'static str) {
    match error {
        DocumentSyncSessionError::CpuUnavailable => (DeviceSyncErrorCode::BUSY, "cpu_unavailable"),
        DocumentSyncSessionError::PeerStateChanged { .. } => {
            (DeviceSyncErrorCode::CONFLICT, "peer_state_changed")
        }
        DocumentSyncSessionError::MessageMetadataExceeded
        | DocumentSyncSessionError::MessageBytesExceeded
        | DocumentSyncSessionError::SessionBytesExceeded
        | DocumentSyncSessionError::SessionChangesExceeded => {
            (DeviceSyncErrorCode::LIMIT_EXCEEDED, "limit_exceeded")
        }
        DocumentSyncSessionError::Authority(_) | DocumentSyncSessionError::Document(_) => {
            (DeviceSyncErrorCode::UNAUTHORIZED, "document_rejected")
        }
        DocumentSyncSessionError::InvalidAutomergeMessage
        | DocumentSyncSessionError::UnsupportedAutomergeMessageVersion => {
            (DeviceSyncErrorCode::PROTOCOL, "invalid_message")
        }
        DocumentSyncSessionError::DocumentOwnerUnavailable => {
            (DeviceSyncErrorCode::PROTOCOL, "document_owner_unavailable")
        }
        DocumentSyncSessionError::InvalidPersistedPeerState => {
            (DeviceSyncErrorCode::PROTOCOL, "invalid_peer_state")
        }
        DocumentSyncSessionError::SessionExpired => {
            (DeviceSyncErrorCode::PROTOCOL, "session_expired")
        }
        DocumentSyncSessionError::SessionTerminated => {
            (DeviceSyncErrorCode::PROTOCOL, "session_terminated")
        }
        DocumentSyncSessionError::Registry(_) => {
            (DeviceSyncErrorCode::PROTOCOL, "registry_rejected")
        }
        DocumentSyncSessionError::Store(_) => (DeviceSyncErrorCode::PROTOCOL, "store_rejected"),
    }
}

fn relationship_session_error(
    error: &RelationshipSyncSessionError,
) -> (DeviceSyncErrorCode, &'static str) {
    match error {
        RelationshipSyncSessionError::PeerStateChanged { .. } => {
            (DeviceSyncErrorCode::CONFLICT, "peer_state_changed")
        }
        RelationshipSyncSessionError::MessageBytesExceeded
        | RelationshipSyncSessionError::SessionBytesExceeded
        | RelationshipSyncSessionError::SessionChangesExceeded => {
            (DeviceSyncErrorCode::LIMIT_EXCEEDED, "limit_exceeded")
        }
        RelationshipSyncSessionError::Authority(_) | RelationshipSyncSessionError::Document(_) => {
            (DeviceSyncErrorCode::UNAUTHORIZED, "relationship_rejected")
        }
        RelationshipSyncSessionError::UnsupportedAutomergeMessageVersion => {
            (DeviceSyncErrorCode::PROTOCOL, "invalid_message")
        }
        RelationshipSyncSessionError::Codec(error) => document_session_error(error),
        RelationshipSyncSessionError::DocumentOwnerUnavailable => {
            (DeviceSyncErrorCode::PROTOCOL, "document_owner_unavailable")
        }
        RelationshipSyncSessionError::SessionExpired => {
            (DeviceSyncErrorCode::PROTOCOL, "session_expired")
        }
        RelationshipSyncSessionError::SessionTerminated => {
            (DeviceSyncErrorCode::PROTOCOL, "session_terminated")
        }
        RelationshipSyncSessionError::Registry(error) => relationship_registry_error(error),
        RelationshipSyncSessionError::Store(_) => (DeviceSyncErrorCode::PROTOCOL, "store_rejected"),
    }
}

fn relationship_registry_error(
    error: &super::RelationshipDocumentRegistryError,
) -> (DeviceSyncErrorCode, &'static str) {
    let detail = match error {
        super::RelationshipDocumentRegistryError::DescriptorMismatch => {
            "registry_descriptor_mismatch"
        }
        super::RelationshipDocumentRegistryError::PersistedHeadsMismatch => {
            "registry_heads_mismatch"
        }
        super::RelationshipDocumentRegistryError::OrphanPeerState => "registry_orphan_peer_state",
        super::RelationshipDocumentRegistryError::Document(_) => "registry_document_rejected",
        super::RelationshipDocumentRegistryError::Store(_) => "registry_store_rejected",
        super::RelationshipDocumentRegistryError::RelationshipStore(_) => {
            "registry_relationship_store_rejected"
        }
        super::RelationshipDocumentRegistryError::EvidenceStore(_) => {
            "registry_evidence_store_rejected"
        }
        super::RelationshipDocumentRegistryError::Publication(error) => {
            return account_view_publication_error(error);
        }
        super::RelationshipDocumentRegistryError::Authority(_) => {
            return (
                DeviceSyncErrorCode::UNAUTHORIZED,
                "registry_authority_rejected",
            );
        }
    };
    (DeviceSyncErrorCode::PROTOCOL, detail)
}

fn account_view_publication_error(
    error: &crate::AccountViewPublicationError,
) -> (DeviceSyncErrorCode, &'static str) {
    let detail = match error {
        crate::AccountViewPublicationError::Store(_) => "publication_store_rejected",
        crate::AccountViewPublicationError::GovernanceStore(_) => {
            "publication_governance_store_rejected"
        }
        crate::AccountViewPublicationError::Governance(_) => "publication_governance_rejected",
        crate::AccountViewPublicationError::Manifest(_) => "publication_manifest_rejected",
        crate::AccountViewPublicationError::DocumentCatalog(_) => {
            "publication_document_catalog_rejected"
        }
        crate::AccountViewPublicationError::Source(_) => "publication_source_rejected",
        crate::AccountViewPublicationError::Account(_) => "publication_account_rejected",
        crate::AccountViewPublicationError::Document(_) => "publication_document_rejected",
        crate::AccountViewPublicationError::RelationshipDocument(_) => {
            "publication_relationship_document_rejected"
        }
        crate::AccountViewPublicationError::View(_) => "publication_view_rejected",
        crate::AccountViewPublicationError::Canonical(_) => "publication_canonical_rejected",
        crate::AccountViewPublicationError::Limit(_) => "publication_limit_rejected",
        crate::AccountViewPublicationError::PeerGovernance(_) => {
            "publication_peer_governance_rejected"
        }
        crate::AccountViewPublicationError::RelationshipStoreShape(_) => {
            "publication_relationship_store_shape_rejected"
        }
        crate::AccountViewPublicationError::RelationshipStoreBuild(_) => {
            "publication_relationship_store_build_rejected"
        }
        crate::AccountViewPublicationError::RelationshipPolicy(_) => {
            "publication_relationship_policy_rejected"
        }
        crate::AccountViewPublicationError::Lane(_) => "publication_lane_rejected",
        crate::AccountViewPublicationError::Direction(_) => "publication_direction_rejected",
        crate::AccountViewPublicationError::Pair(_) => "publication_pair_rejected",
        crate::AccountViewPublicationError::Private(_) => "publication_private_rejected",
        crate::AccountViewPublicationError::EvidenceMismatch => "publication_evidence_mismatch",
        crate::AccountViewPublicationError::SyncedRelationshipDescriptorMismatch => {
            "publication_synced_relationship_descriptor_mismatch"
        }
        crate::AccountViewPublicationError::SyncedRelationshipGovernanceMismatch => {
            "publication_synced_relationship_governance_mismatch"
        }
        crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing => {
            "publication_synced_relationship_peer_authority_missing"
        }
    };
    (DeviceSyncErrorCode::PROTOCOL, detail)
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
            room_sync_failure: None,
            byte_count,
            provider_detail: None,
            stream_detail: None,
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
        DeviceSyncNetworkError::Frame(
            FrameIoError::UnexpectedMessageType { .. }
            | FrameIoError::Frame(_)
            | FrameIoError::Canonical(_),
        )
        | DeviceSyncNetworkError::Wire(_)
        | DeviceSyncNetworkError::UnexpectedDocument
        | DeviceSyncNetworkError::UnexpectedRecordKind(_) => LocalDiagnosticOutcome::Malformed,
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
    relationship_peer: Option<AccountId>,
    checkpoint: Option<hub_core::account_view::AccountViewCheckpoint>,
    /// ADR 0055 plan slice S37f: the local account's Space directory before
    /// an account-core sync, left records included, which the checkpoint
    /// does not show; `None` for any other document, or when it could not
    /// be read.
    directory: Option<std::sync::Arc<hub_viewbase::SpaceDirectoryReduction>>,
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
            relationship_peer: match descriptor {
                SelectedDocument::Relationship(descriptor) => Some(descriptor.id_body.peer_account),
                _ => None,
            },
            checkpoint: app
                .store()
                .account_views()
                .load_current_checkpoint(descriptor.account_id())?,
            directory,
        })
    }

    /// `rebuilt` is the view this session already rebuilt, if any; only without one is it
    /// rebuilt here.
    fn finalize(
        self,
        app: &HubApp,
        account_id: AccountId,
        rebuilt: Option<hub_core::account_view::AccountViewCheckpoint>,
        report: &mut DeviceSyncReport,
    ) -> Result<(), DeviceSyncNetworkError> {
        if report.applied_changes == 0 {
            return Ok(());
        }
        report.applied_document = Some(self.applied_document);
        let rebuilt = match rebuilt {
            Some(rebuilt) => rebuilt,
            None => app.rebuild_account_view(account_id)?,
        };
        // ADR 0055 plan slice S37f: a changed Space directory changes the
        // Space list too -- a Space a sibling joined, left or is fetching.
        // Its left records count, which the checkpoint does not show: a
        // joined and a left record of one incarnation arriving together
        // change no live entry, yet hide the Space.
        let live_changed = self.checkpoint.as_ref().map_or_else(
            || !rebuilt.snapshot.id_body.space_directory.is_empty(),
            |checkpoint| {
                checkpoint.snapshot.id_body.space_directory
                    != rebuilt.snapshot.id_body.space_directory
            },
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
            DeviceSyncAppliedDocument::AccountCore => self.checkpoint.as_ref().map_or_else(
                || {
                    let contacts_changed = !rebuilt.snapshot.id_body.contacts.is_empty();
                    (
                        rebuilt.snapshot.id_body.profile.is_some()
                            || !rebuilt.snapshot.id_body.space_directory.is_empty()
                            || contacts_changed,
                        contacts_changed,
                    )
                },
                |checkpoint| {
                    let contacts_changed =
                        checkpoint.snapshot.id_body.contacts != rebuilt.snapshot.id_body.contacts;
                    (
                        checkpoint.snapshot.id_body.profile != rebuilt.snapshot.id_body.profile
                            || checkpoint.snapshot.id_body.space_directory
                                != rebuilt.snapshot.id_body.space_directory
                            || contacts_changed,
                        contacts_changed,
                    )
                },
            ),
            DeviceSyncAppliedDocument::Relationship => self.checkpoint.as_ref().map_or_else(
                || {
                    let changed = !rebuilt.snapshot.id_body.relationship_heads.is_empty()
                        || !rebuilt.snapshot.id_body.contacts.is_empty();
                    (changed, changed)
                },
                |checkpoint| {
                    let changed = checkpoint.snapshot.id_body.relationship_heads
                        != rebuilt.snapshot.id_body.relationship_heads
                        || checkpoint.snapshot.id_body.contacts
                            != rebuilt.snapshot.id_body.contacts;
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
            if let Some(peer) = self.relationship_peer {
                app.network_route_changes.peer(account_id, peer);
            }
            scopes.push(crate::StateInvalidationScope::NetworkRoutes);
        }
        if directory_changed {
            scopes.push(crate::StateInvalidationScope::SpaceList);
        }
        if routes_changed && self.relationship_peer.is_some() {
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

// Active sessions own their existing sync state inline without another allocation per session.
#[allow(clippy::large_enum_variant)]
enum ActiveSyncSession<'app> {
    Account(DocumentSyncSession<'app>),
    Relationship(RelationshipSyncSession<'app>),
}

impl ActiveSyncSession<'_> {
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
    /// Whether the sibling refused a pushed relationship document only because it holds no
    /// authority yet for the contact who wrote one of its lanes. That refusal makes the
    /// sibling pull the document itself, which refreshes the authority first (P-SIBLING-SYNC).
    #[must_use]
    pub const fn sibling_pulls_refused_relationship(&self) -> bool {
        matches!(
            self,
            Self::RemoteError {
                detail: DeviceSyncErrorDetail::Publication(
                    AccountViewPublicationErrorDetail::SyncedRelationshipPeerAuthorityMissing
                ),
                ..
            }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSyncErrorDetail {
    InvalidOpen,
    Unauthorized,
    Protocol,
    DocumentRejected,
    RelationshipRejected,
    InvalidMessage,
    PeerStateChanged,
    LimitExceeded,
    DocumentOwnerUnavailable,
    InvalidPeerState,
    SessionExpired,
    SessionTerminated,
    CpuUnavailable,
    RegistryRejected,
    RegistryDescriptorMismatch,
    RegistryHeadsMismatch,
    RegistryOrphanPeerState,
    RegistryDocumentRejected,
    RegistryStoreRejected,
    RegistryRelationshipStoreRejected,
    RegistryEvidenceStoreRejected,
    RegistryPublicationRejected,
    RegistryAuthorityRejected,
    Publication(AccountViewPublicationErrorDetail),
    StoreRejected,
    CatchUpRejected,
    AccountViewRejected,
    RebuildRejected,
    Unknown,
}

impl DeviceSyncErrorDetail {
    pub(crate) fn from_relationship_session(error: &RelationshipSyncSessionError) -> Self {
        let (_, detail) = relationship_session_error(error);
        Self::from_wire(detail)
    }

    fn from_wire(detail: &str) -> Self {
        match detail {
            "invalid_open" => Self::InvalidOpen,
            "unauthorized" => Self::Unauthorized,
            "protocol" => Self::Protocol,
            "document_rejected" => Self::DocumentRejected,
            "relationship_rejected" => Self::RelationshipRejected,
            "invalid_message" => Self::InvalidMessage,
            "peer_state_changed" => Self::PeerStateChanged,
            "limit_exceeded" => Self::LimitExceeded,
            "document_owner_unavailable" => Self::DocumentOwnerUnavailable,
            "invalid_peer_state" => Self::InvalidPeerState,
            "session_expired" => Self::SessionExpired,
            "cpu_unavailable" => Self::CpuUnavailable,
            "session_terminated" => Self::SessionTerminated,
            "registry_rejected" => Self::RegistryRejected,
            "registry_descriptor_mismatch" => Self::RegistryDescriptorMismatch,
            "registry_heads_mismatch" => Self::RegistryHeadsMismatch,
            "registry_orphan_peer_state" => Self::RegistryOrphanPeerState,
            "registry_document_rejected" => Self::RegistryDocumentRejected,
            "registry_store_rejected" => Self::RegistryStoreRejected,
            "registry_relationship_store_rejected" => Self::RegistryRelationshipStoreRejected,
            "registry_evidence_store_rejected" => Self::RegistryEvidenceStoreRejected,
            "registry_publication_rejected" => Self::RegistryPublicationRejected,
            "registry_authority_rejected" => Self::RegistryAuthorityRejected,
            "store_rejected" => Self::StoreRejected,
            "catch_up_rejected" => Self::CatchUpRejected,
            "account_view_rejected" => Self::AccountViewRejected,
            "rebuild_rejected" => Self::RebuildRejected,
            detail => AccountViewPublicationErrorDetail::from_wire(detail)
                .map(Self::Publication)
                .unwrap_or(Self::Unknown),
        }
    }

    #[must_use]
    pub const fn relationship_diagnostic_name(self) -> &'static str {
        match self {
            Self::InvalidOpen => "relationship_invalid_open",
            Self::Unauthorized => "relationship_unauthorized",
            Self::Protocol => "relationship_protocol",
            Self::DocumentRejected => "relationship_document_rejected",
            Self::RelationshipRejected => "relationship_rejected",
            Self::InvalidMessage => "relationship_invalid_message",
            Self::PeerStateChanged => "relationship_peer_state_changed",
            Self::LimitExceeded => "relationship_limit_exceeded",
            Self::DocumentOwnerUnavailable => "relationship_document_owner_unavailable",
            Self::InvalidPeerState => "relationship_invalid_peer_state",
            Self::SessionExpired => "relationship_session_expired",
            Self::CpuUnavailable => "relationship_cpu_unavailable",
            Self::SessionTerminated => "relationship_session_terminated",
            Self::RegistryRejected => "relationship_registry_rejected",
            Self::RegistryDescriptorMismatch => "relationship_registry_descriptor_mismatch",
            Self::RegistryHeadsMismatch => "relationship_registry_heads_mismatch",
            Self::RegistryOrphanPeerState => "relationship_registry_orphan_peer_state",
            Self::RegistryDocumentRejected => "relationship_registry_document_rejected",
            Self::RegistryStoreRejected => "relationship_registry_store_rejected",
            Self::RegistryRelationshipStoreRejected => {
                "relationship_registry_relationship_store_rejected"
            }
            Self::RegistryEvidenceStoreRejected => "relationship_registry_evidence_store_rejected",
            Self::RegistryPublicationRejected => "relationship_registry_publication_rejected",
            Self::RegistryAuthorityRejected => "relationship_registry_authority_rejected",
            Self::Publication(detail) => detail.diagnostic_name(),
            Self::StoreRejected => "relationship_store_rejected",
            Self::CatchUpRejected => "relationship_catch_up_rejected",
            Self::AccountViewRejected => "relationship_account_view_rejected",
            Self::RebuildRejected => "relationship_rebuild_rejected",
            Self::Unknown => "relationship_unknown",
        }
    }

    #[must_use]
    pub const fn remote_diagnostic_name(self) -> &'static str {
        match self {
            Self::InvalidOpen => "remote_protocol_invalid_open",
            Self::Unauthorized => "remote_protocol_unauthorized",
            Self::Protocol => "remote_protocol",
            Self::DocumentRejected => "remote_document_rejected",
            Self::RelationshipRejected => "remote_relationship_rejected",
            Self::InvalidMessage => "remote_invalid_message",
            Self::PeerStateChanged => "remote_peer_state_changed",
            Self::LimitExceeded => "remote_protocol_limit_exceeded",
            Self::DocumentOwnerUnavailable => "remote_document_owner_unavailable",
            Self::InvalidPeerState => "remote_invalid_peer_state",
            Self::SessionExpired => "remote_session_expired",
            Self::CpuUnavailable => "remote_cpu_unavailable",
            Self::SessionTerminated => "remote_session_terminated",
            Self::RegistryRejected => "remote_registry_rejected",
            Self::RegistryDescriptorMismatch => "remote_registry_descriptor_mismatch",
            Self::RegistryHeadsMismatch => "remote_registry_heads_mismatch",
            Self::RegistryOrphanPeerState => "remote_registry_orphan_peer_state",
            Self::RegistryDocumentRejected => "remote_registry_document_rejected",
            Self::RegistryStoreRejected => "remote_registry_store_rejected",
            Self::RegistryRelationshipStoreRejected => {
                "remote_registry_relationship_store_rejected"
            }
            Self::RegistryEvidenceStoreRejected => "remote_registry_evidence_store_rejected",
            Self::RegistryPublicationRejected => "remote_registry_publication_rejected",
            Self::RegistryAuthorityRejected => "remote_registry_authority_rejected",
            Self::Publication(detail) => detail.diagnostic_name(),
            Self::StoreRejected => "remote_store_rejected",
            Self::CatchUpRejected => "remote_catch_up_rejected",
            Self::AccountViewRejected => "remote_account_view_rejected",
            Self::RebuildRejected => "remote_rebuild_rejected",
            Self::Unknown => "remote_protocol_unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountViewPublicationErrorDetail {
    Store,
    GovernanceStore,
    Governance,
    Manifest,
    DocumentCatalog,
    Source,
    Account,
    Document,
    RelationshipDocument,
    View,
    Canonical,
    Limit,
    PeerGovernance,
    RelationshipStoreShape,
    RelationshipStoreBuild,
    RelationshipPolicy,
    Lane,
    Direction,
    Pair,
    Private,
    EvidenceMismatch,
    SyncedRelationshipDescriptorMismatch,
    SyncedRelationshipGovernanceMismatch,
    SyncedRelationshipPeerAuthorityMissing,
}

impl AccountViewPublicationErrorDetail {
    fn from_wire(detail: &str) -> Option<Self> {
        Some(match detail {
            "publication_store_rejected" => Self::Store,
            "publication_governance_store_rejected" => Self::GovernanceStore,
            "publication_governance_rejected" => Self::Governance,
            "publication_manifest_rejected" => Self::Manifest,
            "publication_document_catalog_rejected" => Self::DocumentCatalog,
            "publication_source_rejected" => Self::Source,
            "publication_account_rejected" => Self::Account,
            "publication_document_rejected" => Self::Document,
            "publication_relationship_document_rejected" => Self::RelationshipDocument,
            "publication_view_rejected" => Self::View,
            "publication_canonical_rejected" => Self::Canonical,
            "publication_limit_rejected" => Self::Limit,
            "publication_peer_governance_rejected" => Self::PeerGovernance,
            "publication_relationship_store_shape_rejected" => Self::RelationshipStoreShape,
            "publication_relationship_store_build_rejected" => Self::RelationshipStoreBuild,
            "publication_relationship_policy_rejected" => Self::RelationshipPolicy,
            "publication_lane_rejected" => Self::Lane,
            "publication_direction_rejected" => Self::Direction,
            "publication_pair_rejected" => Self::Pair,
            "publication_private_rejected" => Self::Private,
            "publication_evidence_mismatch" => Self::EvidenceMismatch,
            "publication_synced_relationship_descriptor_mismatch" => {
                Self::SyncedRelationshipDescriptorMismatch
            }
            "publication_synced_relationship_governance_mismatch" => {
                Self::SyncedRelationshipGovernanceMismatch
            }
            "publication_synced_relationship_peer_authority_missing" => {
                Self::SyncedRelationshipPeerAuthorityMissing
            }
            _ => return None,
        })
    }

    #[must_use]
    pub const fn diagnostic_name(self) -> &'static str {
        match self {
            Self::Store => "publication_store_rejected",
            Self::GovernanceStore => "publication_governance_store_rejected",
            Self::Governance => "publication_governance_rejected",
            Self::Manifest => "publication_manifest_rejected",
            Self::DocumentCatalog => "publication_document_catalog_rejected",
            Self::Source => "publication_source_rejected",
            Self::Account => "publication_account_rejected",
            Self::Document => "publication_document_rejected",
            Self::RelationshipDocument => "publication_relationship_document_rejected",
            Self::View => "publication_view_rejected",
            Self::Canonical => "publication_canonical_rejected",
            Self::Limit => "publication_limit_rejected",
            Self::PeerGovernance => "publication_peer_governance_rejected",
            Self::RelationshipStoreShape => "publication_relationship_store_shape_rejected",
            Self::RelationshipStoreBuild => "publication_relationship_store_build_rejected",
            Self::RelationshipPolicy => "publication_relationship_policy_rejected",
            Self::Lane => "publication_lane_rejected",
            Self::Direction => "publication_direction_rejected",
            Self::Pair => "publication_pair_rejected",
            Self::Private => "publication_private_rejected",
            Self::EvidenceMismatch => "publication_evidence_mismatch",
            Self::SyncedRelationshipDescriptorMismatch => {
                "publication_synced_relationship_descriptor_mismatch"
            }
            Self::SyncedRelationshipGovernanceMismatch => {
                "publication_synced_relationship_governance_mismatch"
            }
            Self::SyncedRelationshipPeerAuthorityMissing => {
                "publication_synced_relationship_peer_authority_missing"
            }
        }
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
        let rebuilt = app.rebuild_account_view(account).unwrap();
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
            relationship_peer: None,
            checkpoint: Some(rebuilt.clone()),
            directory: None,
        };
        let mut report = DeviceSyncReport {
            applied_changes: 1,
            ..DeviceSyncReport::default()
        };
        baseline()
            .finalize(app, account, Some(rebuilt.clone()), &mut report)
            .unwrap();
        assert_eq!(rebuilds.load(std::sync::atomic::Ordering::SeqCst), 0);
        baseline()
            .finalize(app, account, None, &mut report)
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
        assert!(!relationship_needs_local_pull(&refused(
            crate::AccountViewPublicationError::EvidenceMismatch.into()
        )));

        // The opener reads that refusal as the sibling's own pull to come.
        let (code, detail) = session_error_for(&missing_authority).unwrap();
        let remote = DeviceSyncNetworkError::RemoteError {
            code,
            detail: DeviceSyncErrorDetail::from_wire(detail),
        };
        assert!(remote.sibling_pulls_refused_relationship());
        assert!(
            !DeviceSyncNetworkError::RemoteError {
                code,
                detail: DeviceSyncErrorDetail::RegistryRelationshipStoreRejected,
            }
            .sibling_pulls_refused_relationship()
        );
    }

    #[test]
    fn remote_error_detail_accepts_only_closed_values() {
        assert_eq!(
            DeviceSyncErrorDetail::from_wire("registry_orphan_peer_state"),
            DeviceSyncErrorDetail::RegistryOrphanPeerState
        );
        assert_eq!(
            DeviceSyncErrorDetail::from_wire("peer supplied private detail"),
            DeviceSyncErrorDetail::Unknown
        );
    }
}
