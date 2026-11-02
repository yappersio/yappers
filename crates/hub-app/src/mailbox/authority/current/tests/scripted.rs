//! A real hosted store with bounded, adversarial owner-session reply substitution.
#![allow(clippy::panic)]
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{
        error::{ErrorCode, ErrorReply},
        ids::StoreId,
        ops::{FrameKind, MailboxFrame},
        records::RecordKind,
        replies::RecordGetReply,
        requests::{RecordGet, RecordPut},
    },
};
use hub_mailbox::{hosting::HostIdentity, mailbox::Service};
use hub_net::{
    EndpointConfig, HubProtocol, HubRouter, HubRouterBuilder,
    mailbox_catalog::MailboxCatalog,
    mailbox_probe::StorePin,
    protocols::mailbox::{
        MailboxHandler, MailboxService, ServiceError, ServiceRequest, ServiceResponse,
        SessionBinding,
    },
};
use std::{fmt, sync::Mutex};

pub(super) enum Fault {
    Silent,
    BeforePolicy,
    Pass,
    BeforePut,
    AfterPut,
    RefusePut(ErrorCode),
    Current(Option<RecordGetReply>),
    Pinned(RecordGetReply),
    PerDevice(Vec<([u8; 32], RecordGetReply)>),
}
pub(super) struct Script {
    pub fault: Fault,
    pub puts: Vec<RecordPut>,
    pub reads: usize,
}
struct Wrapped {
    service: Arc<Service>,
    script: Arc<Mutex<Script>>,
}
impl fmt::Debug for Wrapped {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ScriptedStore")
    }
}
struct BoundSession {
    inner: hub_mailbox::mailbox::Session,
    remote: [u8; 32],
}
impl MailboxService for Wrapped {
    type Session = BoundSession;
    fn session(&self, binding: SessionBinding) -> Self::Session {
        let remote = *binding.remote_endpoint();
        BoundSession {
            inner: self.service.session(binding),
            remote,
        }
    }
    async fn handle(
        &self,
        session: &Self::Session,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        let silent = matches!(self.script.lock().unwrap().fault, Fault::Silent);
        if silent {
            return std::future::pending().await;
        }
        let frame = request.frame();
        let mut after = false;
        let mut replacement = None;
        {
            let mut script = self.script.lock().unwrap();
            if frame.kind == FrameKind::RECORD_PUT {
                let put: RecordPut = decode_canonical_body(frame.payload.as_slice()).unwrap();
                if put.head.decode().unwrap().kind == RecordKind::REQUEST_POLICY
                    && matches!(script.fault, Fault::BeforePolicy)
                {
                    return Err(ServiceError::Shutdown);
                }
                if put.head.decode().unwrap().kind == RecordKind::ACCOUNT_AUTHORITY {
                    assert!(
                        script.puts.len() < 128,
                        "publication attempts remain bounded"
                    );
                    script.puts.push(put);
                    if matches!(script.fault, Fault::BeforePut) {
                        script.fault = Fault::Pass;
                        replacement = Some(error(frame.request_id, ErrorCode::RETRY_LATER));
                    } else if matches!(script.fault, Fault::AfterPut) {
                        script.fault = Fault::Pass;
                        after = true;
                    } else if let Fault::RefusePut(code) = &script.fault {
                        replacement = Some(error(frame.request_id, *code));
                    }
                }
            } else if frame.kind == FrameKind::RECORD_GET {
                let get: RecordGet = decode_canonical_body(frame.payload.as_slice()).unwrap();
                script.reads += 1;
                let substitute = match &script.fault {
                    Fault::Current(reply) if get.record_id.is_none() => Some(reply.as_ref()),
                    Fault::Pinned(reply) if get.record_id.is_some() => Some(Some(reply)),
                    Fault::PerDevice(views) if get.record_id.is_none() => views
                        .iter()
                        .find(|(remote, _)| *remote == session.remote)
                        .map(|(_, reply)| Some(reply)),
                    _ => None,
                };
                if get.kind == RecordKind::ACCOUNT_AUTHORITY
                    && let Some(reply) = substitute
                {
                    replacement = Some(if let Some(reply) = reply {
                        MailboxFrame {
                            kind: FrameKind::RECORD_GET_REPLY,
                            request_id: frame.request_id,
                            payload: BoundedBytes::new(encode_canonical_body(reply).unwrap())
                                .unwrap(),
                            ext: Default::default(),
                        }
                    } else {
                        error(frame.request_id, ErrorCode::NOT_FOUND)
                    });
                }
            }
        }
        if let Some(frame) = replacement {
            let (_, _, resources) = request.into_parts();
            let (_receive, response) = resources.into_parts();
            return response.prepare(vec![frame]);
        }
        let response = self.service.handle(&session.inner, request).await?;
        if after {
            drop(response);
            return Err(ServiceError::Shutdown);
        }
        Ok(response)
    }
}

mod resilience;
fn error(id: [u8; 16], code: ErrorCode) -> MailboxFrame {
    let body = ErrorReply {
        code,
        retry_after_ms: 100,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
        ext: Default::default(),
    };
    MailboxFrame {
        kind: FrameKind::ERROR,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body(&body).unwrap()).unwrap(),
        ext: Default::default(),
    }
}

pub(super) struct Host {
    pub script: Arc<Mutex<Script>>,
    pub service: Arc<Service>,
    pub store: Arc<hub_mailbox_store::Store>,
    pub offset: Arc<std::sync::atomic::AtomicU64>,
    pub clock: hub_mailbox::mailbox::ClockSource,
    router: HubRouter,
    catalog: MailboxCatalog,
    pub extra: Vec<(hub_mailbox::hosting::HostedService, tempfile::TempDir)>,
    _identity: Arc<HostIdentity>,
    _directory: tempfile::TempDir,
    _guard: tokio::sync::MutexGuard<'static, ()>,
}
impl Host {
    pub async fn new() -> Self {
        let guard = crate::service_test_support::SERVICE_TEST.lock().await;
        let directory = tempfile::tempdir().unwrap();
        let identity =
            Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([73; 16])).unwrap());
        let system = hub_mailbox::mailbox::system_clock();
        let offset = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let moved = Arc::clone(&offset);
        let clock: hub_mailbox::mailbox::ClockSource = Arc::new(move || {
            let mut sample = system()?;
            let offset = moved.load(std::sync::atomic::Ordering::Relaxed);
            sample.wall_ms += offset;
            sample.monotonic_ms += offset;
            Some(sample)
        });
        let sample = clock().unwrap();
        let config = identity.service_config(Arc::clone(&clock)).unwrap();
        let mut store_config = config.store_config(identity.store_id());
        store_config.cache_bytes = 8 * 1024 * 1024;
        let store = hub_mailbox_store::Store::open(
            directory.path().join("messages.redb"),
            directory.path().join("ledger.redb"),
            store_config,
            sample,
            [21; 16],
        )
        .unwrap();
        let store = Arc::new(store);
        let service = Service::new(Arc::clone(&store), config).unwrap();
        let script = Arc::new(Mutex::new(Script {
            fault: Fault::Pass,
            puts: Vec::new(),
            reads: 0,
        }));
        let endpoint = EndpointConfig::new(identity.endpoint_key(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let router = HubRouterBuilder::new(endpoint)
            .with_handshake_admission(hub_net::HandshakeAdmissionPolicy::MAILBOX_SERVICE)
            .accept_handler_with_limits(
                HubProtocol::Mailbox,
                MailboxHandler::new(Wrapped {
                    service: Arc::clone(&service),
                    script: Arc::clone(&script),
                }),
                hub_net::ProtocolLimits::mailbox_service(),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let entry = service.catalog_entry().unwrap();
        let catalog = MailboxCatalog::from_configuration(vec![(
            StorePin::configured(entry.store_id, service.service_key()),
            CanonicalBytes::from_value(&entry).unwrap(),
        )])
        .unwrap()
        .catalog;
        Self {
            script,
            service,
            store,
            offset,
            clock,
            router,
            catalog,
            extra: Vec::new(),
            _identity: identity,
            _directory: directory,
            _guard: guard,
        }
    }
    pub async fn pair() -> Self {
        let mut host = Self::new().await;
        host.add_store(74).await;
        host
    }
    pub async fn triple() -> Self {
        let mut host = Self::pair().await;
        host.add_store(75).await;
        host
    }
    async fn add_store(&mut self, id: u8) {
        let directory = tempfile::tempdir().unwrap();
        let identity =
            Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([id; 16])).unwrap());
        let service = hub_mailbox::hosting::HostedService::start(
            identity,
            hub_mailbox::hosting::ServeOptions {
                mode: EndpointMode::LocalOnly,
                cache_bytes: 8 * 1024 * 1024,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        self.extra.push((service, directory));
        let entries = std::iter::once(&self.service)
            .chain(self.extra.iter().map(|(service, _)| service.service()))
            .map(|service| {
                let entry = service.catalog_entry().unwrap();
                (
                    StorePin::configured(entry.store_id, service.service_key()),
                    CanonicalBytes::from_value(&entry).unwrap(),
                )
            })
            .collect();
        self.catalog = MailboxCatalog::from_configuration(entries).unwrap().catalog;
    }
    pub fn configure(&self, app: &HubApp) {
        app.configure_mailbox_catalog(self.catalog.clone()).unwrap();
        let mut addresses = vec![self.router.endpoint().addr()];
        addresses.extend(
            self.extra
                .iter()
                .map(|(service, _)| service.endpoint_addr()),
        );
        hub_net::swarm_hooks::set_endpoint_hints(addresses).unwrap();
    }
    pub fn lookup(&self, endpoint: &hub_net::IrohEndpoint) {
        let lookup = iroh::address_lookup::memory::MemoryLookup::new();
        lookup.add_endpoint_info(self.router.endpoint().addr());
        for (service, _) in &self.extra {
            lookup.add_endpoint_info(service.endpoint_addr());
        }
        endpoint.address_lookup().unwrap().add(lookup);
    }
    pub async fn account(&self) -> (tempfile::TempDir, Arc<HubApp>, LocalDeviceNode) {
        let (directory, app, node, root) = crate::service_test_support::fresh_account().await;
        self.configure(&app);
        self.lookup(node.endpoint());
        let now = hub_core::time::unix_now_ms_saturating();
        crate::mailbox::initial_setup::initialize(&app, &root, &node, now)
            .await
            .unwrap();
        for _ in 0..8 {
            if turn(&app, &node).await.complete() {
                return (directory, app, node);
            }
        }
        panic!("scripted service bootstrap must confirm its publications");
    }
    pub async fn current(&self, app: &HubApp, node: &LocalDeviceNode) -> RecordGetReply {
        let account = node.identity().account_id();
        let resources = app.mailbox_resources.get(account).unwrap();
        let connections = AccountMailboxConnections::with_account_resources(
            account,
            app.shared_store(),
            node.shared_signing_device(),
            app.mailbox_catalog().unwrap(),
            &resources,
            false,
        );
        let mut opportunity = resources.fetch.begin().unwrap();
        let connection = connections
            .connect_configured_slot(
                opportunity.deadline(),
                &mut opportunity,
                node.endpoint(),
                self.service.store_id(),
                None,
                hub_core::time::unix_now_ms_saturating(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        connection
            .owned_record(&mut opportunity, RecordKind::ACCOUNT_AUTHORITY, None, 0)
            .await
            .unwrap()
    }
    pub async fn shutdown(self) {
        for (service, _directory) in self.extra {
            service.shutdown().await.unwrap();
        }
        self.service.shutdown().await.unwrap();
        self.router.shutdown().await.unwrap();
    }
}
