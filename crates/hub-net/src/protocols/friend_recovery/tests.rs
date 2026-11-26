//! Socket-free real handler/client regressions for the retained friend-history feature.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    friend_recovery::{
        FriendRecoveryOutcome, FriendRecoveryOutcomeCode as Outcome, RecoveryReadSnapshot,
        RecoveryReadUnsigned, RecoveryRoutes,
    },
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::IrohEndpointId,
    manifest::{ActiveDeviceEntry, DeviceManifest, ManifestIdBody, derive_manifest_id},
    manifest_authority::ManifestAuthorityCommitment,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::AsyncWriteExt;

mod attacks;
mod client_attacks;
mod vectors;

struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}
struct Fixture {
    root: hub_crypto::RootSigningKey,
    snapshot: RecoveryReadSnapshot,
    operations: Vec<hub_core::governance::GovernanceEnvelope>,
}
impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap();
        let first = DeviceKeyBundle::generate(1, &mut Entropy(20)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut Entropy(30)).unwrap();
        let mut operations = Vec::new();
        let mut devices = Vec::new();
        let mut heads = Vec::new();
        for (index, device) in [&first, &second].into_iter().enumerate() {
            let endpoint = IrohEndpointId::from_bytes([40 + index as u8; 32]);
            let operation = root
                .authorize_device(
                    device,
                    endpoint,
                    GovernanceRefs::new(heads).unwrap(),
                    index as u64,
                )
                .unwrap();
            heads = vec![operation.unsigned.governance_op_id];
            operations.push(operation);
            devices.push(ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: 1,
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: endpoint,
            });
        }
        devices.sort_by_key(|device| device.device_id);
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: 2,
            governance_heads: GovernanceRefs::new(heads).unwrap(),
            active_devices: BoundedVec::new(devices).unwrap(),
            ext: Default::default(),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&body).unwrap(),
            id_body: body,
        };
        let card = first
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 7,
                signer_device_id: first.device_id(),
                signer_device_generation: 1,
                signer_public_key: first.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([40; 32]),
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: 2,
                inline_manifest_proof: None,
                ext: Default::default(),
            })
            .unwrap();
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations)
                .unwrap();
        let snapshot = RecoveryReadSnapshot {
            version: WireVersion::new(),
            request_id: [1; 16],
            account_id: root.account_id(),
            service_endpoint_id: endpoint(72),
            claimant_endpoint_id: endpoint(71),
            nonce: [2; 32],
            commitment,
            manifest,
            card,
            routes: RecoveryRoutes::new(vec![]).unwrap(),
            ext: Default::default(),
        };
        Self {
            root,
            snapshot,
            operations,
        }
    }
    fn request(&self) -> RecoveryReadRequest {
        self.root
            .sign_friend_recovery_read(RecoveryReadUnsigned {
                version: WireVersion::new(),
                request_id: self.snapshot.request_id,
                account_id: self.root.account_id(),
                service_endpoint_id: self.snapshot.service_endpoint_id,
                claimant_endpoint_id: self.snapshot.claimant_endpoint_id,
                nonce: self.snapshot.nonce,
                expected: None,
                after: None,
                limit: 1,
                ext: hub_core::friend_recovery::RecoveryReadExt {
                    expires_at_ms: Some(
                        hub_core::time::unix_now_ms_saturating()
                            + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
                    ),
                    ..Default::default()
                },
            })
            .unwrap()
    }
    fn service(&self, mode: Mode) -> Service {
        Service {
            snapshot: self.snapshot.clone(),
            operations: self.operations.clone(),
            calls: Arc::new(AtomicUsize::new(0)),
            mode,
            local: AccountId::from_bytes([88; 32]),
        }
    }
}
#[derive(Clone, Copy, Debug)]
enum Mode {
    History,
    NotFound,
    Busy,
}
#[derive(Debug)]
struct Service {
    local: AccountId,
    snapshot: RecoveryReadSnapshot,
    operations: Vec<hub_core::governance::GovernanceEnvelope>,
    calls: Arc<AtomicUsize>,
    mode: Mode,
}
impl FriendRecoveryService for Service {
    fn local_account(&self) -> AccountId {
        self.local
    }
    async fn read(
        &self,
        request: VerifiedFriendRecoveryRead,
    ) -> Result<FriendRecoveryResponse, FriendRecoveryServiceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.mode {
            Mode::NotFound => Ok(FriendRecoveryResponse::NotFound),
            Mode::Busy => Err(FriendRecoveryServiceError::Busy),
            Mode::History => {
                let request = request.into_request();
                let mut snapshot = self.snapshot.clone();
                snapshot.request_id = request.unsigned.request_id;
                snapshot.nonce = request.unsigned.nonce;
                FriendRecoveryResponse::from_history(
                    snapshot,
                    &self.operations,
                    request.unsigned.limit,
                )
            }
        }
    }
}
fn endpoint(seed: u8) -> IrohEndpointId {
    hub_crypto::IrohEndpointSecret::from_bytes([seed; 32]).endpoint_id()
}
async fn pair() -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let network = MemoryNetwork::with_stream_window(8192);
    let listener = network.listen(endpoint(72), hub_core::ALPN_FRIEND_RECOVERY);
    let client = network
        .dialer(endpoint(71))
        .dial(
            crate::IrohEndpointAddr::new(
                iroh::EndpointId::from_bytes(endpoint(72).as_bytes()).unwrap(),
            ),
            hub_core::ALPN_FRIEND_RECOVERY,
        )
        .await
        .unwrap();
    (client, listener.accept().await.unwrap())
}
async fn start(service: Service) -> (Arc<dyn ScopedLink>, tokio::task::JoinHandle<()>) {
    let (client, server) = pair().await;
    let handler = FriendRecoveryHandler::new(service);
    let task = tokio::spawn(async move {
        handler.accept_link(endpoint(72), server).await.unwrap();
    });
    (client, task)
}
async fn raw(
    link: &Arc<dyn ScopedLink>,
    frame: &FriendRecoveryFrame,
) -> Result<FriendRecoveryFrame, ()> {
    let (mut send, mut recv) = link.open_bi_controlled().await.unwrap();
    let deadline = framing::deadline().unwrap();
    let mut budget = crate::AuthorityExchangeFrameBudget::new(MAX_FRIEND_RECOVERY_BYTES);
    framing::write(&mut send, frame, deadline, &mut budget)
        .await
        .unwrap();
    send.shutdown().await.unwrap();
    let mut budget = crate::AuthorityExchangeFrameBudget::new(MAX_FRIEND_RECOVERY_BYTES);
    framing::read(&mut recv, deadline, &mut budget, None)
        .await
        .map(|read| read.frame)
        .map_err(|_| ())
}

#[tokio::test]
async fn complete_multi_page_history_and_terminal_outcomes_cross_the_actual_handler() {
    let f = Fixture::new();
    for mode in [Mode::History, Mode::NotFound, Mode::Busy] {
        let service = f.service(mode);
        let calls = Arc::clone(&service.calls);
        let (link, task) = start(service).await;
        let result = FriendRecoveryClient::new()
            .fetch_on_link(endpoint(71), Arc::clone(&link), &f.request())
            .await;
        match mode {
            Mode::History => {
                let history = result.unwrap();
                assert_eq!(history.governance(), f.operations);
                assert_eq!(history.snapshot().card.unsigned.rotation_epoch, 7);
            }
            Mode::NotFound => assert!(matches!(result, Err(RecoveryReadError::HistoryNotFound))),
            Mode::Busy => assert!(matches!(result, Err(RecoveryReadError::Unavailable))),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        link.close(0, b"done");
        task.await.unwrap();
    }
}
