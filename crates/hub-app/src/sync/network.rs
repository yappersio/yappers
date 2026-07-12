use std::{future::Future, sync::Arc};

use hub_core::{
    device_sync::SyncBudgetV1,
    device_sync_v2::{
        DeviceSyncBodyV2, DeviceSyncRecordV2, DeviceSyncV2Error, SyncOpenV2, SyncSessionCloseV2,
    },
    document_v2::SyncDocumentDescriptorV2,
    ids::DeviceId,
    message::MessageTypeV2,
    wire::{DeviceSyncRecordKindV2, WireVersionV2},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    AuthenticatedTransportPeer, FrameIoError, HubBiStream, HubConnectError, HubConnection,
    HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolAcceptError, ProtocolLimits, read_frame_v2, write_v2_frame,
};
use tokio::time::timeout;

use super::{
    AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, DocumentSyncSession,
    DocumentSyncSessionError,
};
use crate::{HubApp, SyncAuthorityStateError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceSyncRuntimeConfig {
    pub budget: SyncBudgetV1,
    pub document_limits: DocumentLimits,
}

impl DeviceSyncRuntimeConfig {
    #[must_use]
    pub const fn production() -> Self {
        Self {
            budget: SyncBudgetV1::profile_maximum(),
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
        let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSyncV2);
        let remote_open = read_record(&mut stream, limits).await?.decode_sync_open()?;
        let descriptor = descriptor_from_open(&remote_open)?;
        let context = self.app.authorize_sync_peer(
            remote_open.account_id,
            remote_open.device_id,
            remote_open.device_generation,
            peer.endpoint_id(),
        )?;
        self.app
            .validate_sync_open(&context, &remote_open, &descriptor, self.config.budget)?;
        let local_open = self.app.build_document_sync_open(
            &descriptor,
            &self.local_device,
            self.config.budget,
        )?;
        write_record(
            &mut stream,
            &DeviceSyncRecordV2::from_sync_open(&local_open)?,
            limits,
        )
        .await?;
        let actor = local_actor(&self.local_device)?;
        let mut session = self.app.open_document_sync_session(
            context,
            &remote_open,
            descriptor,
            actor,
            self.config.document_limits,
            self.config.budget,
        )?;
        run_responder_turns(&mut stream, &mut session, limits).await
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
            dialer: HubDialer::new(HubProtocol::DeviceSyncV2),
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
            AuthenticatedTransportPeer::from_iroh_endpoint_id(target.destination.id).endpoint_id();
        let context = app.authorize_sync_peer(
            descriptor.account_id,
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
                descriptor,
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
    descriptor: AccountDocumentDescriptor,
    context: super::AuthorizedPeerContext,
    config: DeviceSyncRuntimeConfig,
) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
    let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceSyncV2);
    let peer = AuthenticatedTransportPeer::from_connection(connection);
    if peer.endpoint_id() != context.authenticated_endpoint_id() {
        return Err(DeviceSyncNetworkError::AuthenticatedEndpointChanged);
    }
    let mut stream = connection.open_bi().await?;
    app.revalidate_sync_peer(&context)?;
    let local_open = app.build_document_sync_open(&descriptor, local_device, config.budget)?;
    app.revalidate_sync_peer(&context)?;
    write_record(
        &mut stream,
        &DeviceSyncRecordV2::from_sync_open(&local_open)?,
        limits,
    )
    .await?;
    let remote_open = read_record(&mut stream, limits).await?.decode_sync_open()?;
    if remote_open.account_id != descriptor.account_id
        || remote_open.document_id != descriptor.document_id
        || remote_open.document != SyncDocumentDescriptorV2::account_v1(descriptor.body.clone())
        || remote_open.device_id != context.peer_device_id()
        || remote_open.device_generation != context.peer_device_generation()
    {
        return Err(DeviceSyncNetworkError::UnexpectedDocument);
    }
    app.validate_sync_open(&context, &remote_open, &descriptor, config.budget)?;
    let actor = local_actor(local_device)?;
    let mut session = app.open_document_sync_session(
        context,
        &remote_open,
        descriptor,
        actor,
        config.document_limits,
        config.budget,
    )?;
    run_initiator_turns(&mut stream, &mut session, limits).await
}

async fn run_initiator_turns(
    stream: &mut HubBiStream,
    session: &mut DocumentSyncSession<'_>,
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
    session: &mut DocumentSyncSession<'_>,
    limits: ProtocolLimits,
) -> Result<DeviceSyncReport, DeviceSyncNetworkError> {
    let mut report = DeviceSyncReport::default();
    loop {
        let remote_close = receive_turn(stream, session, limits, &mut report).await?;
        let local_close = write_next_turn(stream, session, limits, &mut report).await?;
        report.turns = report.turns.saturating_add(1);
        if local_close && remote_close {
            stream.finish_session(limits.frame_read_timeout).await?;
            return Ok(report);
        }
    }
}

async fn write_next_turn(
    stream: &mut HubBiStream,
    session: &mut DocumentSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<bool, DeviceSyncNetworkError> {
    let (record, close) = match session.next_message()? {
        Some(message) => {
            report.sent_messages = report.sent_messages.saturating_add(1);
            (DeviceSyncRecordV2::from_automerge_message(&message)?, false)
        }
        None => (
            DeviceSyncRecordV2::from_session_close(&SyncSessionCloseV2 {
                version: WireVersionV2::new(),
            })?,
            true,
        ),
    };
    write_record(stream, &record, limits).await?;
    Ok(close)
}

async fn receive_turn(
    stream: &mut HubBiStream,
    session: &mut DocumentSyncSession<'_>,
    limits: ProtocolLimits,
    report: &mut DeviceSyncReport,
) -> Result<bool, DeviceSyncNetworkError> {
    let record = read_record(stream, limits).await?;
    if record.record_kind == DeviceSyncRecordKindV2::AUTOMERGE_MESSAGE {
        let received = session.receive_message(&record.decode_automerge_message()?)?;
        report.received_messages = report.received_messages.saturating_add(1);
        report.applied_changes = report
            .applied_changes
            .saturating_add(received.applied_changes);
        return Ok(false);
    }
    if record.record_kind == DeviceSyncRecordKindV2::SESSION_CLOSE {
        record.decode_session_close()?;
        return Ok(true);
    }
    if record.record_kind == DeviceSyncRecordKindV2::SESSION_ERROR {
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
) -> Result<DeviceSyncRecordV2, DeviceSyncNetworkError> {
    Ok(read_frame_v2(
        stream.recv_mut(),
        &[MessageTypeV2::DeviceSync],
        limits.frame_read_timeout,
    )
    .await?
    .decode::<DeviceSyncBodyV2>()?
    .decode_record()?)
}

async fn write_record(
    stream: &mut HubBiStream,
    record: &DeviceSyncRecordV2,
    limits: ProtocolLimits,
) -> Result<(), DeviceSyncNetworkError> {
    let carrier = DeviceSyncBodyV2::from_record(record)?;
    write_v2_frame(stream.send_mut(), &carrier, limits.frame_write_timeout).await?;
    Ok(())
}

fn descriptor_from_open(
    open: &SyncOpenV2,
) -> Result<AccountDocumentDescriptor, DeviceSyncNetworkError> {
    let body = open
        .document
        .account_v1
        .clone()
        .ok_or(DeviceSyncNetworkError::UnexpectedDocument)?;
    let descriptor = AccountDocumentDescriptor::new(open.account_id, body)?;
    if descriptor.document_id != open.document_id {
        return Err(DeviceSyncNetworkError::UnexpectedDocument);
    }
    Ok(descriptor)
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
    Wire(#[from] DeviceSyncV2Error),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
    #[error(transparent)]
    CatchUp(#[from] super::DocumentCatchUpError),
    #[error(transparent)]
    Session(Box<DocumentSyncSessionError>),
    #[error("device-sync peer selected an unexpected document")]
    UnexpectedDocument,
    #[error("device-sync target generation must be nonzero")]
    InvalidTarget,
    #[error("Iroh authenticated endpoint changed after target authorization")]
    AuthenticatedEndpointChanged,
    #[error("unexpected device-sync record kind: {0:?}")]
    UnexpectedRecordKind(DeviceSyncRecordKindV2),
    #[error("remote device-sync session failed with {0:?}")]
    RemoteError(hub_core::wire::DeviceSyncErrorCodeV1),
    #[error("device-sync connection deadline elapsed")]
    ConnectionTimeout,
}

impl From<DocumentSyncSessionError> for DeviceSyncNetworkError {
    fn from(error: DocumentSyncSessionError) -> Self {
        Self::Session(Box::new(error))
    }
}
