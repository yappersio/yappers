use std::{future::Future, sync::Arc};

use hub_core::{
    device_sync::SyncBudget,
    device_sync::{DeviceSyncBody, DeviceSyncError, DeviceSyncRecord, SyncOpen, SyncSessionClose},
    document::SyncDocumentDescriptor,
    ids::DeviceId,
    message::MessageType,
    wire::{DeviceSyncRecordKind, DocumentKind, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    AuthenticatedTransportPeer, FrameIoError, HubBiStream, HubConnectError, HubConnection,
    HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolAcceptError, ProtocolLimits, read_frame, write_wire_body,
};
use hub_store::RelationshipDocumentDescriptor;
use tokio::time::timeout;

use super::{
    AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, DocumentSyncSession,
    DocumentSyncSessionError, RelationshipSyncSession, RelationshipSyncSessionError,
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
        }
    }

    async fn run_responder(
        &self,
        connection: HubConnection,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection.accept_bi().await?;
        let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSync);
        let remote_open = read_record(&mut stream, limits).await?.decode_sync_open()?;
        let descriptor = descriptor_from_open(&remote_open)?;
        let rebuild_retention = matches!(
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
        )
        .await?;
        let mut session = match descriptor {
            SelectedDocument::Account(descriptor) => {
                ActiveSyncSession::Account(self.app.open_document_sync_session(
                    context,
                    &remote_open,
                    descriptor,
                    local_actor(&self.local_device)?,
                    self.config.document_limits,
                    self.config.budget,
                )?)
            }
            SelectedDocument::Relationship(descriptor) => {
                ActiveSyncSession::Relationship(self.app.open_relationship_sync_session(
                    context,
                    &remote_open,
                    descriptor,
                    self.config.budget,
                )?)
            }
        };
        let retention = rebuild_retention.then_some((self.app.as_ref(), account_id));
        let report = run_responder_turns(&mut stream, &mut session, limits, retention).await;
        let final_rebuild = if rebuild_retention {
            self.app.rebuild_account_view(account_id).map(drop)
        } else {
            Ok(())
        };
        match (report, final_rebuild) {
            (Ok(report), Ok(())) => Ok(report),
            (Ok(_), Err(error)) => Err(error.into()),
            (Err(error), _) => Err(error),
        }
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
        self.run_responder(connection)
            .await
            .map(drop)
            .map_err(ProtocolAcceptError::from_err)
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
        let expected_endpoint =
            hub_core::ids::IrohEndpointId::from_bytes(*target.destination.id.as_bytes());
        let selected = SelectedDocument::Account(descriptor);
        let context = app.authorize_sync_peer(
            selected.account_id(),
            target.device_id,
            target.device_generation,
            expected_endpoint,
        )?;
        let connection = self.dialer.connect(endpoint, target.destination).await?;
        if AuthenticatedTransportPeer::from_connection(&connection).endpoint_id()
            != context.authenticated_endpoint_id()
        {
            connection.close(0u8.into(), b"device sync endpoint mismatch");
            return Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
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
            )
            .await
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(DeviceSyncNetworkError::ConnectionTimeout),
        };
        connection.close(0u8.into(), b"device sync closed");
        result
    }

    pub async fn sync_relationship_document(
        &self,
        app: &HubApp,
        endpoint: &IrohEndpoint,
        target: DeviceSyncTarget,
        local_device: &DeviceKeyBundle,
        descriptor: RelationshipDocumentDescriptor,
    ) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
        let selected = SelectedDocument::Relationship(descriptor);
        let expected_endpoint =
            hub_core::ids::IrohEndpointId::from_bytes(*target.destination.id.as_bytes());
        let context = app.authorize_sync_peer(
            selected.account_id(),
            target.device_id,
            target.device_generation,
            expected_endpoint,
        )?;
        let connection = self.dialer.connect(endpoint, target.destination).await?;
        if AuthenticatedTransportPeer::from_connection(&connection).endpoint_id()
            != context.authenticated_endpoint_id()
        {
            connection.close(0u8.into(), b"device sync endpoint mismatch");
            return Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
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
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(DeviceSyncNetworkError::ConnectionTimeout),
        };
        connection.close(0u8.into(), b"device sync closed");
        result
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceSyncReport {
    pub sent_messages: u32,
    pub received_messages: u32,
    pub applied_changes: u32,
    pub turns: u32,
}

async fn run_initiator(
    app: &HubApp,
    connection: &HubConnection,
    local_device: &DeviceKeyBundle,
    descriptor: SelectedDocument,
    context: super::AuthorizedPeerContext,
    config: DeviceSyncRuntimeConfig,
) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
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
    )
    .await?;
    let remote_open = read_record(&mut stream, limits).await?.decode_sync_open()?;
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
            ActiveSyncSession::Account(app.open_document_sync_session(
                context,
                &remote_open,
                descriptor,
                local_actor(local_device)?,
                config.document_limits,
                config.budget,
            )?)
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
    run_initiator_turns(&mut stream, &mut session, limits).await
}

async fn run_initiator_turns(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
    let mut report = DeviceSyncReport::default();
    loop {
        let local_close = write_next_turn(stream, session, limits, &mut report).await?;
        let remote_close = receive_turn(stream, session, limits, &mut report).await?;
        report.turns = report.turns.saturating_add(1);
        if local_close && remote_close {
            stream.finish_session(limits.frame_read_timeout).await?;
            return Ok(report);
        }
    }
}

async fn run_responder_turns(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    retention: Option<(&HubApp, hub_core::ids::AccountId)>,
) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
    let mut report = DeviceSyncReport::default();
    loop {
        let remote_close = receive_turn(stream, session, limits, &mut report).await?;
        let (record, local_close) = next_turn_record(session, &mut report)?;
        if local_close && let Some((app, account_id)) = retention {
            app.rebuild_account_view(account_id)?;
        }
        write_record(stream, &record, limits).await?;
        report.turns = report.turns.saturating_add(1);
        if local_close && remote_close {
            stream.finish_session(limits.frame_read_timeout).await?;
            return Ok(report);
        }
    }
}

async fn write_next_turn(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<bool, DeviceSyncNetworkError> {
    let (record, close) = next_turn_record(session, report)?;
    write_record(stream, &record, limits).await?;
    Ok(close)
}

fn next_turn_record(
    session: &mut ActiveSyncSession<'_>,
    report: &mut DeviceSyncReport,
) -> Result<(DeviceSyncRecord, bool), DeviceSyncNetworkError> {
    let (record, close) = match session.next_message()? {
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

async fn receive_turn(
    stream: &mut HubBiStream,
    session: &mut ActiveSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<bool, DeviceSyncNetworkError> {
    let record = read_record(stream, limits).await?;
    if record.record_kind == DeviceSyncRecordKind::AUTOMERGE_MESSAGE {
        let applied_changes = session.receive_message(&record.decode_automerge_message()?)?;
        report.received_messages = report.received_messages.saturating_add(1);
        report.applied_changes = report.applied_changes.saturating_add(applied_changes);
        return Ok(false);
    }
    if record.record_kind == DeviceSyncRecordKind::SESSION_CLOSE {
        record.decode_session_close()?;
        return Ok(true);
    }
    if record.record_kind == DeviceSyncRecordKind::SESSION_ERROR {
        let error = record.decode_session_error()?;
        return Err(DeviceSyncNetworkError::RemoteError(error.error_code));
    }
    Err(DeviceSyncNetworkError::UnexpectedRecordKind(
        record.record_kind,
    ))
}

async fn read_record(
    stream: &mut HubBiStream,
    limits: ProtocolLimits,
) -> Result<DeviceSyncRecord, DeviceSyncNetworkError> {
    Ok(read_frame(
        stream.recv_mut(),
        &[MessageType::DeviceSync],
        limits.frame_read_timeout,
    )
    .await?
    .decode::<DeviceSyncBody>()?
    .decode_record()?)
}

async fn write_record(
    stream: &mut HubBiStream,
    record: &DeviceSyncRecord,
    limits: ProtocolLimits,
) -> Result<(), DeviceSyncNetworkError> {
    let carrier = DeviceSyncBody::from_record(record)?;
    write_wire_body(stream.send_mut(), &carrier, limits.frame_write_timeout).await?;
    Ok(())
}

fn descriptor_from_open(open: &SyncOpen) -> Result<SelectedDocument, DeviceSyncNetworkError> {
    let descriptor = if let Some(body) = open.document.account.clone() {
        SelectedDocument::Account(AccountDocumentDescriptor::new(open.account_id, body)?)
    } else if let Some(body) = open.document.relationship.clone() {
        if body.owner_account != open.account_id {
            return Err(DeviceSyncNetworkError::UnexpectedDocument);
        }
        SelectedDocument::Relationship(RelationshipDocumentDescriptor::new(body)?)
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

enum ActiveSyncSession<'app> {
    Account(DocumentSyncSession<'app>),
    Relationship(RelationshipSyncSession<'app>),
}

impl ActiveSyncSession<'_> {
    fn next_message(
        &mut self,
    ) -> Result<Option<hub_core::device_sync::AutomergeSyncMessage>, DeviceSyncNetworkError> {
        match self {
            Self::Account(session) => Ok(session.next_message()?),
            Self::Relationship(session) => Ok(session.next_message()?),
        }
    }

    fn receive_message(
        &mut self,
        incoming: &hub_core::device_sync::AutomergeSyncMessage,
    ) -> Result<u32, DeviceSyncNetworkError> {
        match self {
            Self::Account(session) => Ok(session.receive_message(incoming)?.applied_changes),
            Self::Relationship(session) => Ok(session.receive_message(incoming)?),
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
    Rebuild(Box<crate::RebuildAccountViewError>),
    #[error("device-sync peer selected an unexpected document")]
    UnexpectedDocument,
    #[error("device-sync target generation must be nonzero")]
    InvalidTarget,
    #[error("Iroh authenticated endpoint changed after target authorization")]
    AuthenticatedEndpointChanged,
    #[error("unexpected device-sync record kind: {0:?}")]
    UnexpectedRecordKind(DeviceSyncRecordKind),
    #[error("remote device-sync session failed with {0:?}")]
    RemoteError(hub_core::wire::DeviceSyncErrorCode),
    #[error("device-sync connection deadline elapsed")]
    ConnectionTimeout,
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
