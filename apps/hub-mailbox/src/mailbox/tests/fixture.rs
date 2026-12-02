//! Production service and redb stores connected only through MemoryNetwork.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::{Service, ServiceConfig};
use hub_core::ids::IrohEndpointId;
pub(super) use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        allocation_binding::{self, AllocationBindingExtensions},
        copy::{Copy, CopyHeader, SizeClass, Wake, ciphertext_size},
        grants::{Grant, GrantKind, GrantState, GrantUpdate, WakeGrant},
        ids::{CopyId, GrantId, SlotId, StoreId},
        ops::{FrameKind, MailboxFrame},
        provisioning::{RootSlotRoster, RosterSlot, SignupRequest},
        replies::*,
        requests::*,
    },
    wire::Ed25519Signature,
};
pub(super) use hub_crypto::mailbox::{MailboxRootSecrets, MailboxSigningKey};
use hub_mailbox_store::{ClockSample, Store};
use hub_net::{
    MemoryNetwork, ScopedDialer, ScopedListener,
    protocols::mailbox::{MailboxHandler, MailboxSession, ReceiveBudget},
};
use std::sync::Arc;

pub(crate) struct Fixture {
    pub service: Arc<Service>,
    pub session: MailboxSession,
    pub network: MemoryNetwork,
    pub recovery: MailboxRootSecrets,
    pub keys: Vec<MailboxSigningKey>,
    pub slots: Vec<SlotId>,
    pub roster: RootSlotRoster,
    pub writer: MailboxSigningKey,
    pub grant: GrantId,
    pub clock: ClockSample,
    _directory: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    pub async fn new(seed: u8) -> Self {
        Self::with_push(seed, false).await
    }
    pub async fn with_push(seed: u8, enabled: bool) -> Self {
        let recovery =
            MailboxRootSecrets::derive(&[seed; 64], StoreId::from_bytes([seed; 16])).unwrap();
        Self::with_recovery(seed, enabled, recovery).await
    }
    /// Uses actual full-mnemonic-derived recovery material for root-offline protocol tests.
    pub async fn with_recovery(seed: u8, enabled: bool, recovery: MailboxRootSecrets) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service_key = MailboxSigningKey::from_seed([seed; 32].into());
        let service_public = service_key.public_key();
        let endpoint = MailboxSigningKey::from_seed([seed + 1; 32].into());
        let endpoint_id = endpoint.public_key().into_bytes();
        let store_id = StoreId::from_bytes([seed; 16]);
        let clock = ClockSample {
            wall_ms: 1_800_000_000_000,
            monotonic_ms: 1000,
        };
        let config = ServiceConfig::new(service_key, endpoint, Arc::new(move || Some(clock)))
            .unwrap()
            .push_enabled(enabled);
        let mut store_config = config.store_config(store_id);
        store_config.cache_bytes = 8 * 1024 * 1024;
        // These fixtures sign up without solving work.
        store_config.signup_min_bits = 0;
        store_config.capacity_probe = Some(Arc::new(|_| Ok(64 * 1024 * 1024 * 1024)));
        let store = Arc::new(
            Store::open(
                directory.path().join("messages"),
                directory.path().join("ledger"),
                store_config,
                clock,
                [seed; 16],
            )
            .unwrap(),
        );
        let service = Service::new(store, config).unwrap();
        let network = MemoryNetwork::with_stream_window(8192);
        let listener = network.listen(
            IrohEndpointId::from_bytes(endpoint_id),
            hub_core::ALPN_MAILBOX,
        );
        let handler = MailboxHandler::new(Arc::clone(&service));
        let server = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    link=listener.accept()=>match link {
                        Ok(link)=>{let handler=handler.clone();tasks.spawn(async move {let _=handler.accept_link(endpoint_id,link).await;});},
                        Err(_)=>break,
                    },
                    _=tasks.join_next(),if !tasks.is_empty()=>{},
                }
            }
        });
        let session = connect(&network, endpoint_id, 99).await;
        let signup = recovery
            .recovery_signing()
            .sign_signup_describe(
                Describe {
                    signup: Some(
                        CanonicalBytes::from_value(&SignupRequest {
                            allocation: recovery.allocation(),
                            recovery_key: recovery.recovery_signing().public_key().into_bytes(),
                            recovery_encryption_key: recovery
                                .recovery_encryption()
                                .public_key()
                                .into_bytes(),
                            requested_plan: None,
                            work: None,
                            signature: zero(),
                            ext: Default::default(),
                        })
                        .unwrap(),
                    ),
                    ext: Default::default(),
                },
                session.binding().exporter(),
                &[1; 16],
            )
            .unwrap();
        let description: DescribeReply = call(&session, FrameKind::DESCRIBE, 1, &signup).await;
        let certificate = description.certificate.unwrap();
        let keys = vec![
            MailboxSigningKey::from_seed([20; 32].into()),
            MailboxSigningKey::from_seed([21; 32].into()),
        ];
        let slots = keys
            .iter()
            .map(|key| hub_crypto::mailbox::slot_id(key.public_key(), store_id).unwrap())
            .collect::<Vec<_>>();
        let mut bindings = keys
            .iter()
            .zip(&slots)
            .map(|(key, slot)| {
                CanonicalBytes::from_value(&RosterSlot {
                    slot: *slot,
                    slot_key: key.public_key().into_bytes(),
                    pending: false,
                    activation_rule: None,
                    ext: Default::default(),
                })
                .unwrap()
            })
            .collect::<Vec<_>>();
        bindings.sort_by_key(|bytes| bytes.decode().unwrap().slot);
        let roster = recovery
            .recovery_signing()
            .sign_root_slot_roster(
                service_public,
                RootSlotRoster {
                    store_id,
                    allocation: recovery.allocation(),
                    recovery_key: recovery.recovery_signing().public_key().into_bytes(),
                    recovery_encryption_key: recovery
                        .recovery_encryption()
                        .public_key()
                        .into_bytes(),
                    plan: certificate.decode().unwrap().plan.clone(),
                    certificate,
                    revision: 1,
                    epoch: 1,
                    slots: BoundedVec::new(bindings).unwrap(),
                    signature: zero(),
                    ext: Default::default(),
                },
            )
            .unwrap();
        let grant = allocation_binding::grant_id(recovery.allocation(), &[77; 32]).unwrap();
        let result = Self {
            service,
            session,
            network,
            recovery,
            keys,
            slots,
            roster,
            writer: MailboxSigningKey::from_seed([82; 32].into()),
            grant,
            clock,
            _directory: directory,
            server,
        };
        let request = result.control(
            result.roster.clone(),
            FrameKind::ALLOCATE,
            2,
            0,
            &result.session,
        );
        let _: ControlReply = call(&result.session, FrameKind::ALLOCATE, 2, &request).await;
        result.authenticate(&result.session, 0, 3).await;
        let _: GrantBatchReply =
            call(&result.session, FrameKind::GRANT_BATCH, 4, &result.grants()).await;
        result
    }
    pub fn grants(&self) -> GrantBatch {
        let grant = Grant {
            id: self.grant,
            write_key: self.writer.public_key().into_bytes(),
            revision: 1,
            max_items: 2500,
            max_bytes: 4 * 1024 * 1024,
            message_wakes_per_hour: 120,
            call_wakes_per_hour: 30,
            state: GrantState::ACTIVE,
            ext: Default::default(),
        };
        GrantBatch {
            grants: BoundedVec::new(vec![
                CanonicalBytes::from_value(&GrantUpdate {
                    kind: GrantKind::WRITE,
                    id: self.grant,
                    payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                    ext: AllocationBindingExtensions::new([77; 32]),
                })
                .unwrap(),
            ])
            .unwrap(),
            ext: Default::default(),
        }
    }
    pub fn control(
        &self,
        roster: RootSlotRoster,
        kind: FrameKind,
        id: u8,
        actor: usize,
        session: &MailboxSession,
    ) -> ControlMutation {
        let roster = self
            .recovery
            .recovery_signing()
            .sign_root_slot_roster(self.service.service_key(), roster)
            .unwrap();
        let mut request = ControlMutation {
            roster: CanonicalBytes::from_value(&roster).unwrap(),
            actor_slot: self.slots[actor],
            activation: None,
            signature: zero(),
            ext: Default::default(),
        };
        request.signature = self.keys[actor]
            .sign_command(
                session.binding().exporter(),
                &[id; 16],
                kind.code(),
                &request.unsigned_bytes().unwrap(),
            )
            .unwrap();
        request
    }
    pub async fn authenticate(&self, session: &MailboxSession, slot: usize, id: u8) -> AuthReply {
        let mut request = Auth {
            role: AuthRole::SLOT,
            allocation: self.recovery.allocation(),
            slot: self.slots[slot],
            activation: None,
            signature: zero(),
            ext: Default::default(),
        };
        request.signature = self.keys[slot]
            .sign_command(
                session.binding().exporter(),
                &[id; 16],
                FrameKind::AUTH.code(),
                &request.unsigned_bytes().unwrap(),
            )
            .unwrap();
        call(session, FrameKind::AUTH, id, &request).await
    }
    pub fn copy(&self, id: u8, class: SizeClass) -> Copy {
        Copy {
            header: CanonicalBytes::from_value(&CopyHeader {
                copy_id: CopyId::from_bytes([id; 32]),
                grant_id: self.grant,
                epoch: self.roster.epoch,
                not_after: self.clock.wall_ms + 600_000,
                wake: Wake::NONE,
                size_class: class,
                ext: Default::default(),
            })
            .unwrap(),
            enc: [5; 32],
            ciphertext: BoundedBytes::new(vec![id; ciphertext_size(class).unwrap()]).unwrap(),
            ext: Default::default(),
        }
    }
    pub fn put(&self, id: u8) -> Put {
        let mut request = Put {
            copy: CanonicalBytes::from_value(&self.copy(id, SizeClass::KIB_1)).unwrap(),
            signature: zero(),
            ext: Default::default(),
        };
        request.signature = self
            .writer
            .sign_command(
                self.session.binding().exporter(),
                &[id; 16],
                FrameKind::PUT.code(),
                &request.unsigned_bytes().unwrap(),
            )
            .unwrap();
        request
    }
    pub async fn close(self) {
        self.service.shutdown().await.unwrap();
        self.server.abort();
        let _ = self.server.await;
    }
}

pub(super) fn zero() -> Ed25519Signature {
    Ed25519Signature::from_bytes([0; 64])
}
pub(super) async fn connect(
    network: &MemoryNetwork,
    endpoint: [u8; 32],
    local: u8,
) -> MailboxSession {
    let local = *iroh::SecretKey::from_bytes(&[local; 32])
        .public()
        .as_bytes();
    let link = network
        .dialer(IrohEndpointId::from_bytes(local))
        .dial(
            hub_net::IrohEndpointAddr::new(iroh::EndpointId::from_bytes(&endpoint).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    MailboxSession::from_link(local, link, ReceiveBudget::default()).unwrap()
}
pub(super) async fn raw<Q: CanonicalBody>(
    session: &MailboxSession,
    kind: FrameKind,
    id: u8,
    body: &Q,
) -> MailboxFrame {
    let response = session
        .exchange(
            MailboxFrame {
                kind,
                request_id: [id; 16],
                payload: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
                ext: Default::default(),
            },
            1,
        )
        .await
        .unwrap();
    response.frames().first().unwrap().frame.clone()
}
pub(super) async fn call<Q: CanonicalBody, R: CanonicalBody>(
    session: &MailboxSession,
    kind: FrameKind,
    id: u8,
    body: &Q,
) -> R {
    let response = raw(session, kind, id, body).await;
    assert_eq!(
        response.kind.code(),
        kind.code() | 0x80,
        "operation {} refused: {:?}",
        kind.code(),
        response.payload.as_slice()
    );
    decode_canonical_body(response.payload.as_slice()).unwrap()
}
