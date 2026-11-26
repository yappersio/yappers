//! Failover between a contact's devices: an offline device recovers current
//! authority through a live sibling, and a sibling that cannot be refreshed
//! never stops the failover. The fixtures are shared with ring admission tests.
use super::*;
use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, DirectRouteAddress,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes, RelayUrls,
    },
    wire::{ContentType, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret, OsEntropy,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, FriendControlBody, FriendPacketHandler,
    HubProtocol, HubRouterBuilder, IrohSecretKey, ManifestRefreshHandler,
    live_audio::LiveAudioProtocolHandler,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) struct Seeded {
    seed: [u8; 32],
    sequence: u64,
}
impl Seeded {
    pub(crate) fn new(label: &str) -> Self {
        Self {
            seed: *blake3::hash(label.as_bytes()).as_bytes(),
            sequence: 0,
        }
    }
}
impl EntropySource for Seeded {
    fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
        self.sequence += 1;
        let mut input = self.seed.to_vec();
        input.extend(self.sequence.to_be_bytes());
        let mut xof = blake3::Hasher::new();
        xof.update(&input);
        xof.finalize_xof().fill(output);
        Ok(())
    }
}
pub(crate) fn clock() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}
/// One account with one device in its own data directory: the fixture the
/// C20 regressions and the DM call ring admission tests
/// (`crate::audio_runtime`) share.
pub(crate) struct Identity {
    pub(crate) app: Arc<HubApp>,
    pub(crate) root: RootSigningKey,
    pub(crate) device: Arc<DeviceKeyBundle>,
    secret: IrohSecretKey,
    _directory: tempfile::TempDir,
}
impl Identity {
    pub(crate) fn new(label: &str, device: Arc<DeviceKeyBundle>, secret: IrohSecretKey) -> Self {
        let mnemonic = AccountMnemonic::generate(&mut Seeded::new(label)).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*secret.public().as_bytes()),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let password = VaultPassword::new("c20-isolated-crypto-store-fixture");
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            root.account_id(),
            &device,
            &IrohEndpointSecret::from_bytes(secret.to_bytes()),
            &password,
            &mut OsEntropy,
        )
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.store()
            .install_initial_identity(
                &hub_store::InitialIdentity::new(root_vault, device_vault, authorization).unwrap(),
            )
            .unwrap();
        app.rebuild_current_account_authority(root.account_id())
            .unwrap();
        app.rebuild_account_view(root.account_id()).unwrap();
        crate::friend_test_support::install_local(
            &app,
            &mnemonic,
            &device,
            app.current_manifest_authority(root.account_id())
                .unwrap()
                .operations(),
        );
        Self {
            app,
            root,
            device,
            secret,
            _directory: directory,
        }
    }
    pub(crate) fn authority(&self) -> crate::CurrentManifestAuthority {
        self.app
            .current_manifest_authority(self.root.account_id())
            .unwrap()
    }
    pub(crate) fn card(
        &self,
        device: &DeviceKeyBundle,
        endpoint: IrohEndpointId,
        route: Option<hub_core::manifest::DeviceRouteEnvelope>,
    ) -> HubCard {
        let current = self.authority();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(current.manifest().clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(current.operations().to_vec())
                .unwrap(),
            checkpoint: None,
        };
        device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: endpoint,
                route,
                manifest_id: current.manifest().manifest_id,
                manifest_generation: current.manifest().id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                ),
            })
            .unwrap()
    }
    pub(crate) fn endpoint(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.secret.public().as_bytes())
    }
    pub(crate) fn append(&self, operation: &hub_core::governance::GovernanceEnvelope) {
        self.app
            .store()
            .governance()
            .append(operation, operation.unsigned.id_body.parents.as_slice())
            .unwrap();
        self.app
            .rebuild_current_account_authority(self.root.account_id())
            .unwrap();
        let current = self.authority();
        self.app
            .persist_validated_manifest(current.catalog(), current.manifest().manifest_id)
            .unwrap();
        self.app
            .rebuild_account_view(self.root.account_id())
            .unwrap();
        let mailbox = hub_viewbase::ValidatedMailboxAuthority::validate(
            self.root.account_id(),
            current.operations().to_vec(),
        )
        .unwrap();
        let prepared = self
            .app
            .store()
            .mailbox()
            .prepare_control_authority(self.root.account_id(), mailbox)
            .unwrap();
        self.app
            .store()
            .mailbox()
            .install_control_authority(prepared)
            .unwrap();
        let card = self.card(&self.device, self.endpoint(), None);
        crate::friend_test_support::publish_own_authority(
            self.app.store(),
            &self.device,
            &card,
            clock(),
        );
    }
}
fn finalized(
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
    let mut sequence =
        hub_core::sender_authority::ArtifactAuthorityPageSequence::new(carrier).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}
pub(crate) fn accept_pair(caller: &Identity, peer: &Identity, peer_low_card: &HubCard) {
    let caller_card = caller.card(&caller.device, caller.endpoint(), None);
    crate::friend_test_support::know_peer(&caller.app, &peer.app);
    let requested = caller
        .app
        .friend_authoring()
        .request(
            Arc::clone(&caller.device),
            caller.authority(),
            &caller_card,
            peer_low_card,
            hub_core::friend::FriendDisplayName::new("C20 peer".to_owned()).unwrap(),
            clock(),
            &mut OsEntropy,
        )
        .unwrap();
    let request_id = requested.request_id;
    crate::friend_test_support::admit_request(
        &peer.app,
        &peer.device,
        &requested.request,
        caller.authority().operations(),
        clock(),
    )
    .unwrap();
    let accepted = peer
        .app
        .friend_authoring()
        .accept(
            Arc::clone(&peer.device),
            peer.authority(),
            peer_low_card,
            caller.root.account_id(),
            request_id,
            clock(),
            &mut OsEntropy,
        )
        .unwrap();
    let evidence = finalized(&accepted.decision.authority, &accepted.authority_plan);
    crate::FriendRequestIngress::new_with_authority(
        Arc::clone(&caller.app),
        Arc::clone(&caller.device),
        caller.authority(),
    )
    .unwrap()
    .receive_with_finalized_authority(
        AuthenticatedTransportPeer::from_endpoint_id(peer.endpoint()),
        FriendControlBody::decision(accepted.decision),
        &evidence,
    )
    .unwrap();
    peer.app
        .import_contact_hub_card(peer.root.account_id(), &caller_card)
        .unwrap();
    peer.app
        .store()
        .outbox()
        .cancel(accepted.delivery.envelope.delivery_id, clock())
        .unwrap();
}

#[tokio::test]
async fn offline_lower_device_recovers_current_authority_via_live_higher_then_delivers_dm_and_rings_call()
 {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(
            "hub_app::dm_call=debug,hub_app::audio_runtime=debug,hub_net::router=debug",
        )
        .try_init();
    let first =
        Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new("c20-peer-device-a")).unwrap());
    let second =
        Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new("c20-peer-device-b")).unwrap());
    let (low, high) = if first.device_id() < second.device_id() {
        (first, second)
    } else {
        (second, first)
    };
    assert!(low.device_id() < high.device_id());
    let low_secret = IrohSecretKey::from_bytes(&[211; 32]);
    let low_endpoint = IrohEndpointId::from_bytes(*low_secret.public().as_bytes());
    // low_secret is never bound: it is a truly absent peer, not a scripted error.
    let peer = Identity::new(
        "c20-peer-root",
        Arc::clone(&high),
        IrohSecretKey::from_bytes(&[212; 32]),
    );
    let old = peer.authority();
    let low_auth = peer
        .root
        .authorize_device(
            &low,
            low_endpoint,
            GovernanceRefs::new(old.manifest().id_body.governance_heads.as_slice().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    peer.append(&low_auth);
    let caller_device =
        Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new("c20-caller-device")).unwrap());
    let caller = Identity::new(
        "c20-caller-root",
        caller_device,
        IrohSecretKey::from_bytes(&[213; 32]),
    );
    let high_endpoint = EndpointConfig::new(peer.secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let caller_endpoint = EndpointConfig::new(caller.secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mut direct = Vec::new();
    for socket in high_endpoint.bound_sockets() {
        if let std::net::IpAddr::V4(ip) = socket.ip() {
            direct.push(DirectRouteAddress::Ipv4 {
                octets: ip.octets(),
                port: socket.port(),
            });
        }
    }
    assert!(!direct.is_empty());
    let now = clock();
    let route = high
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: peer.root.account_id(),
            device_id: high.device_id(),
            device_generation: high.generation(),
            route_generation: 1,
            issued_at_ms: now,
            expires_at_ms: now + 300000,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(direct).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let low_card = peer.card(&low, low_endpoint, None);
    accept_pair(&caller, &peer, &low_card);
    caller
        .app
        .import_contact_hub_card(
            caller.root.account_id(),
            &peer.card(&high, peer.endpoint(), Some(route.clone())),
        )
        .unwrap();
    let queued = caller
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&caller.device),
            caller.authority(),
            peer.root.account_id(),
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "C20 exact queued bytes",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            clock(),
            &mut OsEntropy,
        )
        .unwrap();
    let before = peer.authority();
    let extra = DeviceKeyBundle::generate(1, &mut Seeded::new("c20-temporary-device")).unwrap();
    let add = peer
        .root
        .authorize_device(
            &extra,
            IrohEndpointId::from_bytes([214; 32]),
            GovernanceRefs::new(
                before
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            2,
        )
        .unwrap();
    peer.append(&add);
    let remove = peer
        .root
        .revoke_device(
            extra.device_id(),
            extra.generation(),
            0,
            None,
            GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
            3,
        )
        .unwrap();
    peer.append(&remove);
    let current = peer.authority();
    caller
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            caller.root.account_id(),
            peer.root.account_id(),
            current.operations(),
        )
        .unwrap();
    assert_ne!(
        caller
            .app
            .store()
            .hub_cards()
            .current(peer.root.account_id())
            .unwrap()
            .unwrap()
            .manifest_id(),
        current.manifest().manifest_id
    );
    let published = peer.card(&high, peer.endpoint(), Some(route));
    let validated = current
        .catalog()
        .validated_manifest(current.manifest().manifest_id)
        .unwrap();
    let verified = hub_crypto::verify_hub_card(
        &published,
        &hub_crypto::TestValidatedManifest(current.manifest()),
    )
    .unwrap();
    peer.app
        .store()
        .hub_cards()
        .put_current_local_route_with_route(&validated, &verified, clock())
        .unwrap();
    let identity = caller.app.store().local_identity().unwrap().unwrap();
    let routes = build_routes(
        &caller.app,
        identity,
        Arc::clone(&caller.device),
        &caller.authority(),
    )
    .unwrap();
    assert!(
        matches!(
            caller.app.store().peer_destinations().prepare_current(
                caller.root.account_id(),
                peer.root.account_id(),
                Some(&low_card)
            ),
            Err(hub_store::PeerDestinationStoreError::AuthorityMismatch)
        ),
        "a mailbox-only route must never confer a data permit"
    );
    assert_eq!(routes.report.unresolved_delivery_peers, 1);
    let refresh = crate::ManifestRefreshIngress::new(
        Arc::clone(&peer.app),
        Arc::clone(&high),
        crate::ManifestRefreshRoute::new(1),
    );
    let packets = crate::FriendPacketIngress::new_with_authority(
        Arc::clone(&peer.app),
        Arc::clone(&high),
        peer.authority(),
    )
    .unwrap();
    let (audio, _incoming) =
        crate::incoming_audio_responder(crate::AudioSessionResponderAuthService::new(
            Arc::clone(&peer.app),
            peer.root.account_id(),
            Arc::clone(&high),
        ));
    let router = HubRouterBuilder::new(high_endpoint)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(refresh),
        )
        .unwrap()
        .accept_handler(HubProtocol::FriendPacket, FriendPacketHandler::new(packets))
        .unwrap()
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(peer.endpoint(), audio),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let mut refresh_runtime = crate::ManifestRefreshRetryRuntime::spawn(
        Arc::clone(&caller.app),
        caller_endpoint.clone(),
        Arc::clone(&caller.device),
        routes.manifest_refresh.into_values().collect(),
        crate::ManifestRefreshRetryRuntimeConfig::default(),
    )
    .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(10), refresh_runtime.wait_startup())
        .await
        .expect("live higher device must recover within one trigger")
        .unwrap();
    assert_eq!(result.succeeded, 1);
    assert_eq!(result.manifest_id, Some(current.manifest().manifest_id));
    let refreshed = caller
        .app
        .store()
        .hub_cards()
        .current(peer.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.manifest_id(), current.manifest().manifest_id);
    let fresh_high = refreshed
        .cards()
        .iter()
        .find(|card| {
            card.unsigned.signer_device_id == high.device_id()
                && card.unsigned.signer_device_generation == high.generation()
        })
        .expect("refresh must adopt the live higher device's exact current card");
    let permit = caller
        .app
        .store()
        .peer_destinations()
        .prepare_current(
            caller.root.account_id(),
            peer.root.account_id(),
            Some(fresh_high),
        )
        .expect("private data reopens only after the exact fresh current card");
    assert_eq!(permit.selector().device_id, high.device_id());
    assert_eq!(
        permit.manifest().manifest_id,
        current.manifest().manifest_id
    );
    let routes = build_routes(
        &caller.app,
        identity,
        Arc::clone(&caller.device),
        &caller.authority(),
    )
    .unwrap();
    assert_eq!(routes.delivery.len(), 1);
    let mut delivery_runtime = crate::DeliveryRetryRuntime::spawn(
        Arc::clone(&caller.app),
        caller_endpoint.clone(),
        Arc::clone(&caller.device),
        routes.delivery,
        crate::DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(10), delivery_runtime.wait_startup())
        .await
        .unwrap()
        .unwrap();
    assert!(result.delivered > 0);
    assert_eq!(
        result.mailbox_acknowledged, 0,
        "this packet must arrive directly"
    );
    let stored = peer
        .app
        .store()
        .message_archive()
        .message(peer.root.account_id(), queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        crate::message_history::open_archived(&high, &stored)
            .unwrap()
            .text,
        "C20 exact queued bytes"
    );
    let higher_addr = router.endpoint().addr();
    let caller_addr = caller_endpoint.addr();
    let caller_link = caller.app.dm_calls().attach_network(
        caller_endpoint.clone(),
        caller.root.account_id(),
        Arc::clone(&caller.device),
        Arc::new(move |endpoint| {
            Some(if endpoint.as_bytes() == higher_addr.id.as_bytes() {
                higher_addr.clone()
            } else {
                IrohEndpointAddr::new(iroh::EndpointId::from_bytes(endpoint.as_bytes()).ok()?)
            })
        }),
    );
    let peer_link = peer.app.dm_calls().attach_network(
        router.endpoint().clone(),
        peer.root.account_id(),
        Arc::clone(&high),
        Arc::new(move |_| Some(caller_addr.clone())),
    );
    let (_media, io) = crate::live_audio_media_channel();
    caller
        .app
        .dm_calls()
        .start(peer.root.account_id(), io)
        .unwrap();
    let ringing = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if peer.app.dm_calls().current().is_some_and(|view| {
                view.peer_account_id == caller.root.account_id()
                    && view.direction == crate::DmCallDirection::Incoming
            }) && caller
                .app
                .dm_calls()
                .current()
                .is_some_and(|view| view.peer_ringing)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        ringing.is_ok(),
        "fresh authority must ring: caller={:?}, peer={:?}",
        caller.app.dm_calls().current(),
        peer.app.dm_calls().current()
    );
    caller.app.dm_calls().hang_up();
    peer.app.dm_calls().hang_up();
    drop(caller_link);
    drop(peer_link);
    delivery_runtime.shutdown().await.unwrap();
    refresh_runtime.shutdown().await.unwrap();
    caller_endpoint.close().await;
    router.shutdown().await.unwrap();
}

/// One current device that cannot be a refresh candidate (here its route is
/// issued beyond the clock allowance ahead of this observer) is skipped; the
/// contact's other device still is one, so failover never stops at it.
#[tokio::test]
async fn a_failing_sibling_leaves_the_live_device_a_refresh_candidate() {
    let first =
        Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new("c20-skip-peer-device-a")).unwrap());
    let second =
        Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new("c20-skip-peer-device-b")).unwrap());
    let (low, high) = if first.device_id() < second.device_id() {
        (first, second)
    } else {
        (second, first)
    };
    let low_endpoint =
        IrohEndpointId::from_bytes(*IrohSecretKey::from_bytes(&[221; 32]).public().as_bytes());
    let peer = Identity::new(
        "c20-skip-peer-root",
        Arc::clone(&high),
        IrohSecretKey::from_bytes(&[222; 32]),
    );
    let old = peer.authority();
    let low_auth = peer
        .root
        .authorize_device(
            &low,
            low_endpoint,
            GovernanceRefs::new(old.manifest().id_body.governance_heads.as_slice().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    peer.append(&low_auth);
    let caller_device =
        Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new("c20-skip-caller-device")).unwrap());
    let caller = Identity::new(
        "c20-skip-caller-root",
        caller_device,
        IrohSecretKey::from_bytes(&[223; 32]),
    );
    let low_card = peer.card(&low, low_endpoint, None);
    accept_pair(&caller, &peer, &low_card);
    let issued_at_ms = clock();
    let route = high
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: peer.root.account_id(),
            device_id: high.device_id(),
            device_generation: high.generation(),
            route_generation: 1,
            issued_at_ms,
            expires_at_ms: issued_at_ms + 300_000,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port: 9,
            }])
            .unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    caller
        .app
        .import_contact_hub_card(
            caller.root.account_id(),
            &peer.card(&high, peer.endpoint(), Some(route)),
        )
        .unwrap();
    caller
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            caller.root.account_id(),
            peer.root.account_id(),
            peer.authority().operations(),
        )
        .unwrap();
    // This observer's clock is behind the high device's route by more than the allowance.
    let observed_now_ms = issued_at_ms - hub_core::limits::ALLOWED_CLOCK_SKEW_MS - 1;
    let candidates = crate::delivery_retry::recipient_devices::refresh_candidates(
        &caller.app,
        caller.root.account_id(),
        peer.root.account_id(),
        observed_now_ms,
    )
    .expect("a failing sibling must not take the other device out of failover");
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| (candidate.device_id, candidate.generation))
            .collect::<Vec<_>>(),
        vec![(low.device_id(), low.generation())]
    );
    assert_eq!(
        candidates[0].destination.id.as_bytes(),
        low_endpoint.as_bytes()
    );
}
