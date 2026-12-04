use super::*;
use hub_core::{
    bounded::BoundedString,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{FriendRequestId, ManifestId},
    manifest::{
        DeviceManifest, DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes, RelayUrls,
    },
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipEventIdBody,
        RelationshipEventUnsigned, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_publication::RelationshipDocumentRecord,
    wire::{RelationshipEventKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    ManifestCatalog, RelationshipLaneInput, RelationshipLaneSelector, reduce_relationship_lane,
    validate_complete_governance,
};

struct Entropy {
    seed: u64,
    turn: u64,
}
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        let mut input = [0; 16];
        input[..8].copy_from_slice(&self.seed.to_be_bytes());
        input[8..].copy_from_slice(&self.turn.to_be_bytes());
        self.turn += 1;
        let value = blake3::hash(&input);
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = value.as_bytes()[i % 32];
        }
        Ok(())
    }
}

#[path = "route_reconcile_tests/request.rs"]
mod request;

struct Peer {
    mnemonic: AccountMnemonic,
    root: RootSigningKey,
    device: DeviceKeyBundle,
    governance: hub_viewbase::CompleteGovernance,
    manifest: DeviceManifest,
    catalog: ManifestCatalog,
    proof: ManifestGovernanceProof,
    endpoint: IrohEndpointId,
}
impl Peer {
    fn new(index: u64) -> Self {
        let mut entropy = Entropy {
            seed: index + 1000,
            turn: 0,
        };
        let mnemonic = AccountMnemonic::generate(&mut entropy).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint = IrohEndpointId::from_bytes(
            *iroh::SecretKey::from_bytes(blake3::hash(&index.to_be_bytes()).as_bytes())
                .public()
                .as_bytes(),
        );
        let authorization = root
            .authorize_device(&device, endpoint, GovernanceRefs::new(vec![]).unwrap(), 0)
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.reduction().manifest.as_ref().unwrap().clone();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorization.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, &[authorization])
            .unwrap();
        Self {
            mnemonic,
            root,
            device,
            governance,
            manifest,
            catalog,
            proof,
            endpoint,
        }
    }

    fn card(&self, epoch: u32, at: u64) -> HubCard {
        self.card_with_route(epoch, Some(at))
    }

    /// A card whose signed device route was issued `at`, or one without a
    /// route, which never expires.
    fn card_with_route(&self, epoch: u32, at: Option<u64>) -> HubCard {
        self.card_with_route_relays(epoch, at, &[])
    }

    /// [`Self::card_with_route`], its route naming `relays`.
    fn card_with_route_relays(&self, epoch: u32, at: Option<u64>, relays: &[&str]) -> HubCard {
        let relays = relays
            .iter()
            .map(|url| BoundedString::new((*url).to_owned()).unwrap())
            .collect::<Vec<_>>();
        let route = at.map(|at| {
            self.device
                .sign_device_route(DeviceRouteUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: self.root.account_id(),
                    device_id: self.device.device_id(),
                    device_generation: 1,
                    route_generation: u64::from(epoch),
                    issued_at_ms: at,
                    expires_at_ms: at + 600_000,
                    hint_mode: if relays.is_empty() {
                        DeviceRouteHintMode::ENDPOINT_ONLY
                    } else {
                        DeviceRouteHintMode::RELAY_ONLY
                    },
                    direct_addresses: DeviceRouteDirectAddresses::new(vec![]).unwrap(),
                    relay_urls: RelayUrls::new(relays.clone()).unwrap(),
                })
                .unwrap()
        });
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch: epoch,
                signer_device_id: self.device.device_id(),
                signer_device_generation: 1,
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: self.endpoint,
                route,
                manifest_id: self.manifest.manifest_id,
                manifest_generation: self.manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap(),
                ),
            })
            .unwrap()
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    peers: Vec<Peer>,
    root: RootSigningKey,
    /// `grow` imports cards without a device route, so no route expires.
    unrouted: bool,
    /// Build past the growth-rate gate with real records (the 3,000-friend measurement).
    fixture_growth: bool,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        #[cfg(windows)]
        let (device, root) = {
            let initialized = app
                .create_account(crate::InitialVaultProtector::WindowsUser)
                .unwrap();
            let root = AccountMnemonic::import(initialized.account().backup_words().unwrap())
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            (
                app.unlock_local_device_windows()
                    .unwrap()
                    .into_shared_signing_device(),
                root,
            )
        };
        #[cfg(not(windows))]
        let (device, root) = {
            let password = hub_crypto::VaultPassword::new("route fixture password");
            // A password account does not reveal its words when created, so seed it with fresh
            // words the fixture keeps, its vault left open so the network starts.
            let mnemonic = AccountMnemonic::generate(&mut hub_crypto::OsEntropy).unwrap();
            app.create_seeded_password_account_fixture(&mnemonic.expose_words(), &password);
            let root = mnemonic.derive_root_signing_key().unwrap();
            (
                app.unlock_local_device_password(&password, 0)
                    .unwrap()
                    .into_shared_signing_device(),
                root,
            )
        };
        let identity = app.store().local_identity().unwrap().unwrap();
        Self {
            _directory: directory,
            app,
            identity,
            device,
            peers: vec![],
            root,
            unrouted: false,
            fixture_growth: false,
        }
    }

    fn grow(&mut self, count: usize) {
        let local = self.identity.account_id();
        let authority = self.app.current_manifest_authority(local).unwrap();
        let mut local_catalog = ManifestCatalog::new();
        local_catalog
            .validate_and_insert(authority.manifest(), authority.operations())
            .unwrap();
        for index in self.peers.len()..count {
            let peer = Peer::new(index as u64);
            let issued_at = (!self.unrouted).then(|| now_ms().unwrap());
            self.app
                .import_hub_card(&peer.card_with_route(1, issued_at))
                .unwrap();
            let request_id = FriendRequestId::from_bytes([1; 16]);
            let request = request::signed(&peer, local, request_id);
            let requested_id =
                hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                    &request,
                )
                .unwrap();
            let accepted_body = RelationshipContactAccepted {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id,
                peer_account: peer.root.account_id(),
                requested_event_id: requested_id,
            };
            let accepted = event(
                &self.device,
                local,
                peer.root.account_id(),
                authority.manifest().manifest_id,
                RelationshipEventKind::CONTACT_ACCEPTED,
                encode_canonical_body(&accepted_body).unwrap(),
                vec![requested_id],
            );
            let own = reduce_relationship_lane(RelationshipLaneInput {
                selector: RelationshipLaneSelector {
                    event_account: local,
                    peer_account: peer.root.account_id(),
                    device_id: self.device.device_id(),
                    device_generation: self.device.generation(),
                    incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                },
                governance: authority.governance(),
                events: std::slice::from_ref(&accepted),
                freeze_openings: &[],
                manifests: &local_catalog,
            })
            .unwrap();
            assert_eq!(own.accepted().len(), 1);
            let descriptor = hub_store::RelationshipDocumentDescriptor::new(
                hub_core::document::RelationshipDocumentIdBody {
                    version: WireVersion::new(),
                    owner_account: local,
                    peer_account: peer.root.account_id(),
                    generation: 1,
                },
            )
            .unwrap();
            let mut document =
                hub_viewbase::RelationshipDocument::new(descriptor.id_body.clone()).unwrap();
            document
                .apply_records(&[
                    RelationshipDocumentRecord::mailbox_request(&request).unwrap(),
                    RelationshipDocumentRecord::relationship_event(&accepted).unwrap(),
                ])
                .unwrap();
            let expected_peer = self
                .app
                .store()
                .peer_governance()
                .snapshot(local, peer.root.account_id())
                .unwrap()
                .map(|snapshot| snapshot.frontier);
            let usage = self
                .app
                .store()
                .relationships()
                .prepare_sync_usage_guard(local)
                .unwrap();
            let mut reductions = vec![own];
            reductions.sort_by_key(|reduction| reduction.selector());
            let relationships = self.app.store().relationships();
            let peer_update = hub_store::PeerSyncStateUpdate {
                key: hub_store::PeerSyncKey::new(
                    local,
                    descriptor.document_id,
                    peer.device.device_id(),
                    1,
                )
                .unwrap(),
                expected_revision: None,
                bytes: vec![],
            };
            let authority = hub_store::PeerCommitAuthority::new(
                authority
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap();
            if self.fixture_growth {
                relationships
                    .commit_synced_document_for_fixture(
                        &descriptor,
                        None,
                        &authority,
                        expected_peer.as_ref(),
                        None,
                        &usage,
                        &mut document,
                        &reductions,
                        &peer_update,
                    )
                    .unwrap();
            } else {
                relationships
                    .commit_synced_document(
                        &descriptor,
                        None,
                        &authority,
                        expected_peer.as_ref(),
                        None,
                        &usage,
                        &mut document,
                        &reductions,
                        &peer_update,
                    )
                    .unwrap();
            }
            self.peers.push(peer);
        }
        let checkpoint = self.app.rebuild_account_view(local).unwrap();
        assert_eq!(checkpoint.snapshot.id_body.contacts.len(), count);
        assert!(
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .all(|c| c.state == ContactState::ACCEPTED)
        );
        // Warm startup already has all records; measure a new event after draining setup hints.
        while self.app.network_route_changes.has_pending(local) {
            self.app.network_route_changes.drain(local, 8);
        }
        self.app.network_route_changes.drain(local, 8);
    }
}

fn event(
    device: &DeviceKeyBundle,
    author: AccountId,
    peer: AccountId,
    manifest: ManifestId,
    kind: RelationshipEventKind,
    body: Vec<u8>,
    parents: Vec<hub_core::ids::RelationshipEventId>,
) -> SignedRelationshipEvent {
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: author,
        peer_account: peer,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(parents).unwrap(),
        created_at_ms: 1,
        event_kind: kind,
        event_body: hub_core::bounded::BoundedBytes::new(body).unwrap(),
    };
    device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

#[tokio::test]
async fn point_route_work_is_flat_at_64_and_512_signed_contacts_and_idle_touches_none() {
    let mut fixture = Fixture::new();
    // Routes signed during the 64 pass could expire during the 512 pass's idle
    // passes under load; this test measures point work, not expiry.
    fixture.unrouted = true;
    // The fixture's friends hold no profile cards: the network start would ask each for its
    // card (0.0.1 test #58), and those background sends are not the point work measured here.
    fixture
        .app
        .profile_card_asks
        .paused
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let local = fixture.identity.account_id();
    let mut costs = Vec::new();
    for count in [64, 512] {
        fixture.grow(count);
        let mailbox = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[230; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let mut runtime = AccountNetworkRuntime::start(
            Arc::clone(&fixture.app),
            hub_net::EndpointMode::LocalOnly,
        )
        .await
        .unwrap();
        assert_eq!(runtime.route_report.delivery_routes, count as u16);
        // Startup can defer a peer while a source changes. Keep that retry in this
        // fixture even when the timing race does not happen on this particular run.
        runtime.route_reconcile.deadline(
            fixture.peers[1].root.account_id(),
            now_ms().unwrap().saturating_add(2000),
        );
        let mut settled = false;
        for _ in 0..(count / POINT_BUDGET + 16) {
            runtime.reconcile_routes().await.unwrap();
            tokio::task::yield_now().await;
            if !fixture.app.network_route_changes.has_pending(local)
                && !runtime.route_reconcile.audit_active
            {
                if let Some(&(at, _)) = runtime.route_reconcile.deadlines.first() {
                    // This benchmark has no expiring routes. Run deferred startup work
                    // at its due time before measuring a fresh point and idle passes.
                    let clock = runtime
                        .route_reconcile
                        .clock
                        .unwrap_or_else(|| now_ms().unwrap());
                    runtime.route_reconcile.clock = Some(clock.max(at));
                } else {
                    settled = true;
                    break;
                }
            }
        }
        assert!(settled, "startup route work must settle before measurement");
        runtime.route_reconcile.work = RouteWork::default();
        let target = fixture.peers[0].root.account_id();
        fixture.app.notify_network_route_peer_changed(local, target);
        runtime.reconcile_routes().await.unwrap();
        let work = runtime.route_reconcile.work;
        assert_eq!(work.contacts, 1);
        assert_eq!(work.cards, 1);
        assert_eq!(work.builds, 1);
        assert_eq!(work.checkpoint_bytes, 0);
        assert!(runtime.delivery_peers.contains(&target));
        assert!(
            runtime.route_reconcile.deadlines.is_empty(),
            "nothing is due, so idle passes have nothing to select: {:?}",
            runtime.route_reconcile.deadlines,
        );
        for _ in 0..3 {
            runtime.reconcile_routes().await.unwrap();
        }
        assert_eq!(
            runtime.route_reconcile.work, work,
            "idle actor passes must perform no contact/card/build work"
        );
        costs.push(work);
        runtime.shutdown().await.unwrap();
        mailbox.close().await;
    }
    assert_eq!(costs[0], costs[1]);
}

#[test]
fn newer_peer_hint_survives_a_drained_epoch_and_unrelated_hint_does_not_invalidate_it() {
    let changes = crate::network_route_changes::NetworkRouteChanges::default();
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let other = AccountId::from_bytes([3; 32]);
    changes.peer(local, peer);
    let old = changes.peer_epoch(local, peer);
    assert_eq!(changes.drain(local, 8).0, [peer]);
    changes.peer(local, other);
    assert_eq!(changes.peer_epoch(local, peer), old);
    changes.peer(local, peer);
    assert_ne!(changes.peer_epoch(local, peer), old);
    let pending = changes.drain(local, 8).0;
    assert!(pending.contains(&peer));
    assert!(pending.contains(&other));
}

#[test]
fn endpoint_deltas_keep_shared_peer_and_sibling_references_until_the_last_owner_leaves() {
    let fixture = Fixture::new();
    let first = AccountId::from_bytes([2; 32]);
    let second = AccountId::from_bytes([3; 32]);
    let shared =
        IrohEndpointId::from_bytes(*iroh::SecretKey::from_bytes(&[10; 32]).public().as_bytes());
    let sibling =
        IrohEndpointId::from_bytes(*iroh::SecretKey::from_bytes(&[11; 32]).public().as_bytes());
    let mut book = RouteReconcileBook::default();
    book.endpoint_refs.insert(sibling, 1);
    fixture.app.known_peer_endpoints().replace(
        KnownPeerGroup::Account,
        [iroh::EndpointId::from_bytes(sibling.as_bytes()).unwrap()],
    );
    book.update_endpoints(&fixture.app, first, BTreeSet::from([shared, sibling]));
    book.update_endpoints(&fixture.app, second, BTreeSet::from([shared]));
    book.update_endpoints(&fixture.app, first, BTreeSet::new());
    assert!(
        fixture
            .app
            .known_peer_endpoints()
            .contains(&iroh::EndpointId::from_bytes(shared.as_bytes()).unwrap())
    );
    assert!(
        fixture
            .app
            .known_peer_endpoints()
            .contains(&iroh::EndpointId::from_bytes(sibling.as_bytes()).unwrap())
    );
    book.update_endpoints(&fixture.app, second, BTreeSet::new());
    assert!(
        !fixture
            .app
            .known_peer_endpoints()
            .contains(&iroh::EndpointId::from_bytes(shared.as_bytes()).unwrap())
    );
    assert_eq!(book.endpoint_refs[&sibling], 1);
}

#[test]
fn production_seed_counts_a_shared_sibling_endpoint_independently_of_the_peer() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let shared = fixture.peers[0].endpoint;
    let before = fixture.app.current_manifest_authority(local).unwrap();
    let extra = DeviceKeyBundle::generate(
        1,
        &mut Entropy {
            seed: 9999,
            turn: 0,
        },
    )
    .unwrap();
    let parents = before
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let authorize = fixture
        .root
        .authorize_device(
            &extra,
            shared,
            GovernanceRefs::new(parents.clone()).unwrap(),
            1,
        )
        .unwrap();
    fixture
        .app
        .store()
        .governance()
        .append(&authorize, &parents)
        .unwrap();
    let current = fixture.app.current_manifest_authority(local).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), current.operations())
        .unwrap();
    fixture
        .app
        .persist_validated_manifest(&catalog, current.manifest().manifest_id)
        .unwrap();
    let mut routes = build_routes(
        &fixture.app,
        fixture.identity,
        Arc::clone(&fixture.device),
        &current,
    )
    .unwrap();
    assert!(routes.sibling_endpoints.contains(&shared));
    assert!(routes.peer_endpoints[&peer].contains(&shared));
    publish_known_peers(&fixture.app, &routes.known_endpoints);
    let mut book = RouteReconcileBook::seed(&fixture.app, local, &mut routes);
    assert_eq!(book.endpoint_refs[&shared], 2);
    book.update_endpoints(&fixture.app, peer, BTreeSet::new());
    assert_eq!(book.endpoint_refs[&shared], 1);
    assert!(
        fixture
            .app
            .known_peer_endpoints()
            .contains(&iroh::EndpointId::from_bytes(shared.as_bytes()).unwrap())
    );
}

/// R7-4: privacy mode trusts the relays the account's own other devices name in their own
/// signed routes, read from the account's signed manifest and the routes admitted under it.
/// A contact's signed route naming its relay never counts, nor does this device's own.
#[test]
fn own_device_relays_come_from_the_accounts_own_signed_routes_alone() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let contact_relay = "https://contact-relay.example/";
    let peer = &fixture.peers[0];
    fixture
        .app
        .import_hub_card(&peer.card_with_route_relays(2, Some(now_ms().unwrap()), &[contact_relay]))
        .unwrap();
    let stored = fixture
        .app
        .store()
        .hub_cards()
        .current(peer.root.account_id())
        .unwrap()
        .unwrap();
    let names_contact_relay = |route: &hub_core::manifest::DeviceRouteEnvelope| {
        route
            .unsigned
            .relay_urls
            .as_slice()
            .iter()
            .any(|url| url.as_str() == contact_relay)
    };
    assert!(
        stored
            .cards()
            .iter()
            .filter_map(|card| card.unsigned.route.as_ref())
            .chain(stored.device_routes())
            .any(names_contact_relay),
        "the contact's signed route names its relay"
    );
    assert!(super::relay_plan::own_device_relays(&fixture.app).is_empty());

    // A second device of this account, on a relay of its own.
    let laptop = DeviceKeyBundle::generate(
        1,
        &mut Entropy {
            seed: 4242,
            turn: 0,
        },
    )
    .unwrap();
    let laptop_endpoint =
        IrohEndpointId::from_bytes(*iroh::SecretKey::from_bytes(&[0x4c; 32]).public().as_bytes());
    let before = fixture.app.current_manifest_authority(local).unwrap();
    let parents = before
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let authorize = fixture
        .root
        .authorize_device(
            &laptop,
            laptop_endpoint,
            GovernanceRefs::new(parents.clone()).unwrap(),
            1,
        )
        .unwrap();
    fixture
        .app
        .store()
        .governance()
        .append(&authorize, &parents)
        .unwrap();
    let current = fixture.app.current_manifest_authority(local).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), current.operations())
        .unwrap();
    fixture
        .app
        .persist_validated_manifest(&catalog, current.manifest().manifest_id)
        .unwrap();
    assert!(
        super::relay_plan::own_device_relays(&fixture.app).is_empty(),
        "a device without a route names no relay"
    );
    let now = now_ms().unwrap();
    let laptop_relay = "https://laptop-relay.example/";
    let route = laptop
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: local,
            device_id: laptop.device_id(),
            device_generation: laptop.generation(),
            route_generation: 1,
            issued_at_ms: now,
            expires_at_ms: now + 600_000,
            hint_mode: DeviceRouteHintMode::RELAY_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![]).unwrap(),
            relay_urls: RelayUrls::new(vec![BoundedString::new(laptop_relay.to_owned()).unwrap()])
                .unwrap(),
        })
        .unwrap();
    fixture
        .app
        .store()
        .device_routes()
        .admit(
            &current.governance().authority_snapshot().unwrap(),
            &route,
            now,
        )
        .unwrap();
    assert_eq!(
        super::relay_plan::own_device_relays(&fixture.app),
        BTreeSet::from([laptop_relay.parse::<iroh::RelayUrl>().unwrap()])
    );
}

#[test]
fn dirty_overflow_and_unknown_only_wakes_discover_latest_projection_peers_in_bounded_pages() {
    let mut fixture = Fixture::new();
    fixture.grow(513);
    let local = fixture.identity.account_id();
    let dropped = fixture.peers[512].root.account_id();
    for peer in &fixture.peers {
        fixture
            .app
            .notify_network_route_peer_changed(local, peer.root.account_id());
    }
    let mut book = RouteReconcileBook::default();
    let mut discovered = BTreeSet::new();
    for _ in 0..160 {
        let (page, _) = book.select(&fixture.app, local, now_ms().unwrap());
        assert!(page.len() <= POINT_BUDGET);
        discovered.extend(page.into_iter().map(|(peer, _)| peer));
        if !fixture.app.network_route_changes.has_pending(local) && !book.audit_active {
            break;
        }
    }
    assert_eq!(discovered.len(), 513);
    assert!(discovered.contains(&dropped));
    // A generic document mutation has no point peer hint; its latest trusted projection is still audited.
    let mut empty_book = RouteReconcileBook::default();
    fixture
        .app
        .publish_state_invalidation(local, [crate::StateInvalidationScope::NetworkRoutes])
        .unwrap();
    let mut generic = BTreeSet::new();
    for _ in 0..80 {
        let (page, _) = empty_book.select(&fixture.app, local, now_ms().unwrap());
        assert!(page.len() <= POINT_BUDGET);
        generic.extend(page.into_iter().map(|(peer, _)| peer));
        if !empty_book.audit_active {
            break;
        }
    }
    assert_eq!(generic, discovered);
}

async fn start_fixture(fixture: &Fixture) -> (AccountNetworkRuntime, hub_net::IrohEndpoint) {
    let mailbox = hub_net::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[231; 32]),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mut runtime =
        AccountNetworkRuntime::start(Arc::clone(&fixture.app), hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
    for _ in 0..20 {
        runtime.reconcile_routes().await.unwrap();
        if !fixture
            .app
            .network_route_changes
            .has_pending(fixture.identity.account_id())
            && !runtime.route_reconcile.audit_active
        {
            break;
        }
    }
    (runtime, mailbox)
}

#[tokio::test]
async fn changed_card_expiry_and_block_refresh_the_actual_actor_without_reviving_a_blocked_route() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    fixture.app.notify_network_route_peer_changed(local, peer);
    runtime.reconcile_routes().await.unwrap();
    let initial = runtime.route_reconcile.states[&peer].input_hash;
    fixture
        .app
        .import_hub_card(&fixture.peers[0].card(2, now_ms().unwrap()))
        .unwrap();
    runtime.reconcile_routes().await.unwrap();
    assert_ne!(runtime.route_reconcile.states[&peer].input_hash, initial);
    let deadline = runtime.route_reconcile.peer_deadline[&peer];
    let page = runtime
        .route_reconcile
        .select(&fixture.app, local, deadline)
        .0;
    assert_eq!(
        page,
        [(peer, false)],
        "expiry must create point work without a new card/hash"
    );
    fixture
        .app
        .friend_private_decisions()
        .block(&fixture.device, peer, now_ms().unwrap())
        .unwrap();
    runtime.reconcile_routes().await.unwrap();
    // AP-1: the block left the friendship standing, so the pass writes the removal it owes; the
    // pass the removal's own change wakes gives the peer only that removal's route, never an
    // ordinary one.
    runtime.reconcile_routes().await.unwrap();
    assert!(
        runtime.route_reconcile.states[&peer]
            .route
            .as_ref()
            .unwrap()
            .owns_removals_only()
    );
    assert!(fixture.app.network_route_changes.owns_removal(local, peer));
    assert!(
        crate::relationship_authoring::standing_friendships(&fixture.app, local, peer)
            .unwrap()
            .is_empty()
    );
    assert!(
        !fixture
            .app
            .store()
            .relationships()
            .pair_is_retired(local, peer)
            .unwrap(),
        "a former-friend block whose removal is in flight is not retirable"
    );
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn blocked_peer_reconciliation_keeps_only_its_owned_removal_route_until_settled() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    let blocked = fixture
        .app
        .friend_private_decisions()
        .block_ending_friendship(&fixture.device, peer, now_ms().unwrap())
        .unwrap();
    assert_eq!(blocked.ended.len(), 1);
    runtime.reconcile_routes().await.unwrap();
    assert!(
        runtime.route_reconcile.states[&peer]
            .route
            .as_ref()
            .unwrap()
            .owns_removals_only()
    );
    assert!(
        runtime
            .route_reconcile
            .endpoints
            .get(&peer)
            .is_none_or(BTreeSet::is_empty)
    );
    fixture
        .app
        .store()
        .outbox()
        .cancel(
            blocked.ended[0].delivery.envelope.delivery_id,
            now_ms().unwrap(),
        )
        .unwrap();
    fixture.app.notify_network_route_peer_changed(local, peer);
    runtime.reconcile_routes().await.unwrap();
    assert!(!runtime.delivery_peers.contains(&peer));
    assert!(
        !fixture
            .app
            .store()
            .relationships()
            .pair_is_retired(local, peer)
            .unwrap()
    );
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn newer_block_during_awaited_install_keeps_a_follow_up_and_cannot_publish_stale_endpoint_state()
 {
    tokio::time::timeout(std::time::Duration::from_secs(180), async {
        let mut fixture = Fixture::new();
        fixture.grow(1);
        let local = fixture.identity.account_id();
        let peer = fixture.peers[0].root.account_id();
        let (mut runtime, mailbox) = start_fixture(&fixture).await;
        fixture.app.notify_network_route_peer_changed(local, peer);
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        runtime.route_reconcile.before_install = Some((entered_tx, release_rx));
        let app = Arc::clone(&fixture.app);
        let device = Arc::clone(&fixture.device);
        let mutation = tokio::spawn(async move {
            entered_rx.await.unwrap();
            app.friend_private_decisions()
                .block(&device, peer, now_ms().unwrap())
                .unwrap();
            release_tx.send(()).unwrap();
        });
        runtime.reconcile_routes().await.unwrap();
        mutation.await.unwrap();
        assert!(fixture.app.network_route_changes.has_pending(local));
        assert!(
            !runtime.route_reconcile.states.contains_key(&peer),
            "old completion must not be installed into fingerprint cache"
        );
        runtime.reconcile_routes().await.unwrap();
        // AP-1: the owed removal is written; the pass its change wakes keeps only its route, never
        // an ordinary one.
        runtime.reconcile_routes().await.unwrap();
        assert!(
            runtime.route_reconcile.states[&peer]
                .route
                .as_ref()
                .unwrap()
                .owns_removals_only()
        );
        runtime.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("a newer block during the awaited install finishes");
}

/// A start builds every contact's route from the current view. The change hint that build raises
/// must not schedule a second, full audit over those same routes: the audit would make a later
/// peer hint look like an unchanged route and never reach the install under test above.
#[tokio::test]
async fn a_start_does_not_audit_the_routes_it_just_built() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let (runtime, mailbox) = start_fixture(&fixture).await;
    assert!(
        runtime.route_reconcile.states.is_empty(),
        "the start must not install routes in a second audit pass"
    );
    assert!(!fixture.app.network_route_changes.has_pending(local));
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn late_owned_removal_is_not_lost_behind_an_ordinary_pending_prefix_and_terminal_cleanup_removes_its_route()
 {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    // The fixture friend holds no profile card: the network start would queue a card request
    // to it (0.0.1 test #58), a row that is not this test's ordinary prefix.
    fixture
        .app
        .profile_card_asks
        .paused
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    let authority = fixture.app.current_manifest_authority(local).unwrap();
    let manifest = authority.manifest();
    let own_entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == fixture.device.device_id()
                && entry.device_generation == fixture.device.generation()
        })
        .unwrap();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(authority.operations().to_vec())
            .unwrap(),
        checkpoint: None,
    };
    let local_card = fixture
        .device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: local,
            rotation_epoch: 1,
            signer_device_id: fixture.device.device_id(),
            signer_device_generation: fixture.device.generation(),
            signer_public_key: fixture.device.signing_key().public_key(),
            iroh_endpoint_id: own_entry.iroh_endpoint_id,
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
        })
        .unwrap();
    hub_crypto::verify_hub_card(&local_card, &hub_crypto::TestValidatedManifest(manifest)).unwrap();
    // Enqueue real packets with deliberately earlier delivery identifiers; no index-row injection.
    struct LowIds(u16, u8);
    impl EntropySource for LowIds {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            if bytes.len() == 16 {
                bytes.fill(0);
                bytes[14..].copy_from_slice(&self.0.to_be_bytes());
                self.0 += 1;
            } else {
                bytes.fill(self.1);
                self.1 = self.1.wrapping_add(1);
            }
            Ok(())
        }
    }
    let mut entropy = LowIds(1, 11);
    let mut queued = Vec::new();
    for _ in 0..101 {
        let delivery = fixture
            .app
            .store()
            .outbox()
            .enqueue_new(
                hub_store::SenderSelector {
                    account_id: local,
                    device_id: fixture.device.device_id(),
                    device_generation: fixture.device.generation(),
                },
                peer,
                &mut entropy,
                |allocation, entropy| {
                    hub_crypto::encrypt_packet_with_nonce(
                        &fixture.device,
                        authority.manifest(),
                        &fixture.peers[0].manifest,
                        hub_crypto::PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: now_ms().unwrap(),
                            expires_at_ms: None,
                            kind: hub_core::wire::PacketKind::GENERIC,
                            content_type: hub_core::wire::ContentType::new(
                                "application/octet-stream".to_owned(),
                            )
                            .unwrap(),
                            schema_version: 1,
                            payload_class: hub_core::wire::PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"ordinary pending prefix",
                        entropy,
                    )
                },
            )
            .unwrap();
        queued.push(delivery);
    }
    let mut ended = fixture
        .app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&fixture.device),
            authority.clone(),
            &local_card,
            peer,
            now_ms().unwrap(),
            &mut Entropy {
                seed: 22222,
                turn: 0,
            },
        )
        .unwrap();
    let removal = ended.pop().unwrap().delivery;
    assert!(
        queued
            .iter()
            .all(|delivery| delivery.envelope.delivery_id < removal.envelope.delivery_id)
    );
    let projection = fixture.app.network_route_changes.projection(local).unwrap();
    let validated = fixture
        .app
        .network_route_changes
        .published(local)
        .unwrap()
        .0;
    assert!(
        !projection
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == peer)
    );
    let mut book = RouteReconcileBook::default();
    assert_eq!(
        book.scan_removal(
            &fixture.app,
            &fixture.device,
            &validated,
            peer,
            now_ms().unwrap()
        )
        .unwrap(),
        None
    );
    assert_eq!(book.work.removal_rows, 100);
    assert_eq!(
        book.scan_removal(
            &fixture.app,
            &fixture.device,
            &validated,
            peer,
            now_ms().unwrap()
        )
        .unwrap(),
        Some(Some(removal.envelope.delivery_id))
    );
    assert_eq!(book.work.removal_rows, 102);
    fixture.app.notify_network_route_peer_changed(local, peer);
    runtime.reconcile_routes().await.unwrap();
    assert!(!runtime.route_reconcile.states.contains_key(&peer));
    runtime.reconcile_routes().await.unwrap();
    assert!(
        runtime.route_reconcile.states[&peer]
            .route
            .as_ref()
            .unwrap()
            .owns_removals_only()
    );
    fixture
        .app
        .store()
        .outbox()
        .cancel_pending_for_route(local, peer, removal.envelope.delivery_id, now_ms().unwrap())
        .unwrap();
    fixture
        .app
        .publish_state_invalidation(
            local,
            [crate::StateInvalidationScope::Delivery {
                peer_account_id: peer,
                delivery_id: removal.envelope.delivery_id,
            }],
        )
        .unwrap();
    runtime.reconcile_routes().await.unwrap();
    runtime.reconcile_routes().await.unwrap();
    assert!(!runtime.delivery_peers.contains(&peer));
    assert!(!fixture.app.network_route_changes.owns_removal(local, peer));
    assert!(
        fixture
            .app
            .store()
            .relationships()
            .pair_is_retired(local, peer)
            .unwrap()
    );
    assert!(
        fixture
            .app
            .network_route_changes
            .published(local)
            .unwrap()
            .0
            .checkpoint()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .all(|contact| contact.peer_account != peer)
    );
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[test]
fn delayed_old_publication_cannot_replace_a_newer_route_projection_and_store_changes_invalidate_it()
{
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (old, old_receipt) = fixture.app.network_route_changes.published(local).unwrap();
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&old_receipt)
            .unwrap()
    );
    fixture
        .app
        .friend_private_decisions()
        .block(&fixture.device, peer, now_ms().unwrap())
        .unwrap();
    // The block's own write leaves the remembered projection stale; it materializes no whole
    // view, so the next reader publishes the newer one, as route planning does.
    assert!(
        !fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&old_receipt)
            .unwrap()
    );
    let (new, new_receipt) = fixture.app.action_projection(local).unwrap();
    assert!(new_receipt.generation() > old_receipt.generation());
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&new_receipt)
            .unwrap()
    );
    // P1's delayed post-commit continuation must not overwrite remembered P2.
    fixture
        .app
        .remember_network_route_projection(Arc::clone(&old), old_receipt.clone());
    let (remembered, receipt) = fixture.app.network_route_changes.published(local).unwrap();
    assert!(Arc::ptr_eq(&remembered, &new));
    assert_eq!(receipt.generation(), new_receipt.generation());
    let operations = revoked_primary_history(&fixture.peers[0]);
    fixture
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(local, peer, &operations)
        .unwrap();
    // There was no App projection rebuild or hint between this durable authority commit and this read.
    assert!(
        !fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&new_receipt)
            .unwrap()
    );
    assert!(Arc::ptr_eq(
        &fixture
            .app
            .network_route_changes
            .published(local)
            .unwrap()
            .0,
        &new
    ));
    fixture.app.rebuild_account_view(local).unwrap();
    let (_, fresh) = fixture.app.network_route_changes.published(local).unwrap();
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&fresh)
            .unwrap()
    );
    assert!(fresh.revision() > new_receipt.revision());
}

#[tokio::test]
async fn authority_committed_before_projection_is_rebuilt_before_point_route_planning() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    let (_, old_receipt) = fixture.app.network_route_changes.published(local).unwrap();
    let operations = revoked_primary_history(&fixture.peers[0]);
    fixture
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(local, peer, &operations)
        .unwrap();
    assert!(
        !fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&old_receipt)
            .unwrap()
    );
    runtime.route_reconcile.work = RouteWork::default();
    fixture.app.notify_network_route_peer_changed(local, peer);
    runtime.reconcile_routes().await.unwrap();
    assert!(
        runtime.route_reconcile.work.checkpoint_bytes > 0,
        "exceptional stale projection must be rebuilt rather than falsely credited as zero-byte point work"
    );
    assert_eq!(runtime.route_reconcile.work.contacts, 1);
    assert!(!runtime.delivery_peers.contains(&peer));
    let (_, fresh) = fixture.app.network_route_changes.published(local).unwrap();
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&fresh)
            .unwrap()
    );
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

fn revoked_primary_history(peer: &Peer) -> Vec<hub_core::governance::GovernanceEnvelope> {
    let replacement = DeviceKeyBundle::generate(
        1,
        &mut Entropy {
            seed: 88888,
            turn: 0,
        },
    )
    .unwrap();
    let add = peer
        .root
        .authorize_device(
            &replacement,
            IrohEndpointId::from_bytes(
                *iroh::SecretKey::from_bytes(&[233; 32]).public().as_bytes(),
            ),
            GovernanceRefs::new(peer.manifest.id_body.governance_heads.as_slice().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    let revoke = peer
        .root
        .revoke_device(
            peer.device.device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(vec![add.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut operations = peer.proof.governance_operations.as_slice().to_vec();
    operations.extend([add, revoke]);
    operations.sort_by_key(|op| op.unsigned.governance_op_id);
    let complete = validate_complete_governance(peer.root.account_id(), &operations).unwrap();
    let current = complete.authority_snapshot().unwrap();
    assert_eq!(current.manifest().id_body.active_devices.len(), 1);
    assert_eq!(
        current.manifest().id_body.active_devices.as_slice()[0].device_id,
        replacement.device_id()
    );
    operations
}

#[test]
fn unresolved_retries_back_off_from_two_seconds_to_five_minutes_and_start_over_on_change() {
    let mut book = RouteReconcileBook::default();
    let peer = AccountId::from_bytes([2; 32]);
    let other = AccountId::from_bytes([3; 32]);
    let waits = (0..10)
        .map(|_| book.next_unresolved_retry(peer))
        .collect::<Vec<_>>();
    assert_eq!(
        waits,
        [
            2_000, 4_000, 8_000, 16_000, 32_000, 64_000, 128_000, 256_000, 300_000, 300_000
        ]
    );
    assert_eq!(
        book.next_unresolved_retry(other),
        2_000,
        "backoff is per peer"
    );
    book.peer_changed(peer);
    assert_eq!(book.next_unresolved_retry(peer), 2_000);
}

#[tokio::test]
async fn a_signed_route_expiry_falls_due_by_the_pass_clock_not_wall_time() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    fixture.app.notify_network_route_peer_changed(local, peer);
    runtime.reconcile_routes().await.unwrap();
    let expires = runtime
        .route_reconcile
        .peer_deadline
        .get(&peer)
        .copied()
        .expect("the signed route's expiry is the peer's next deadline");
    runtime.route_reconcile.work = RouteWork::default();
    runtime.route_reconcile.clock = Some(expires - 1);
    runtime.reconcile_routes().await.unwrap();
    assert_eq!(runtime.route_reconcile.work.contacts, 0);
    runtime.route_reconcile.clock = Some(expires);
    // The expired route may not plan again; the point is that it is selected.
    let _ = runtime.reconcile_routes().await;
    assert_eq!(runtime.route_reconcile.work.contacts, 1);
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn ended_peers_that_cannot_retire_are_never_handed_to_retirement() {
    let mut fixture = Fixture::new();
    fixture.unrouted = true;
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    // Known from an earlier route, now with no contact and no relationship heads.
    let stranger = AccountId::from_bytes([0x5a; 32]);
    runtime.route_reconcile.known.insert(stranger);
    runtime.route_reconcile.work = RouteWork::default();
    fixture
        .app
        .notify_network_route_peer_changed(local, stranger);
    runtime.reconcile_routes().await.unwrap();
    assert_eq!(runtime.route_reconcile.work.contacts, 1);
    assert_eq!(runtime.route_reconcile.work.retirements, 0);
    assert_eq!(runtime.route_reconcile.work.checkpoint_bytes, 0);
    // Neither does an audit over every known peer.
    fixture.app.network_route_changes.unknown(local);
    for _ in 0..8 {
        runtime.reconcile_routes().await.unwrap();
        if !runtime.route_reconcile.audit_active {
            break;
        }
    }
    assert!(!runtime.route_reconcile.audit_active);
    assert_eq!(runtime.route_reconcile.work.retirements, 0);
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

/// S2: a full-plan request survives a failed full plan. The next pass must rebuild again
/// instead of falling back to the incremental book, which never learns a sibling route admitted
/// from the account authority record.
#[tokio::test]
async fn a_failed_full_plan_keeps_the_rebuild_request_for_the_next_pass() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    fixture.app.request_full_route_reconcile(local);
    assert!(
        fixture
            .app
            .network_route_changes
            .full_reconcile_pending(local)
    );
    {
        let _forced =
            crate::account_network_runtime::force_candidate_changed_through_route_rebuild_limit(
                local,
            );
        runtime.reconcile_routes().await.unwrap_err();
    }
    assert!(
        fixture
            .app
            .network_route_changes
            .full_reconcile_pending(local),
        "a failed full plan dropped the rebuild request"
    );
    runtime.reconcile_routes().await.unwrap();
    assert!(
        !fixture
            .app
            .network_route_changes
            .full_reconcile_pending(local),
        "a successful full plan did not clear the rebuild request"
    );
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

/// SW-26 (seed 3): a failed route pass leaves its pending peers in place for
/// the supervisor's failure backoff. It must not wake the next pass at once:
/// with an account view that could not be rebuilt, that wake retried the
/// rebuild every ~30 ms for the rest of the run.
#[tokio::test]
async fn a_failed_route_pass_leaves_its_retry_to_the_failure_backoff() {
    let mut fixture = Fixture::new();
    fixture.unrouted = true;
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let (mut runtime, mailbox) = start_fixture(&fixture).await;
    fixture.app.notify_network_route_peer_changed(local, peer);
    let mut notices = fixture.app.subscribe_state_invalidations();
    {
        let _forced =
            crate::account_network_runtime::force_candidate_changed_through_route_rebuild_limit(
                local,
            );
        runtime.reconcile_routes().await.unwrap_err();
    }
    assert!(fixture.app.network_route_changes.has_pending(local));
    tokio::time::sleep(Duration::from_millis(250)).await;
    while let Ok(notice) = notices.try_recv() {
        assert!(
            !notice
                .scopes
                .as_slice()
                .contains(&crate::StateInvalidationScope::NetworkRoutes),
            "a failed pass woke the next route pass at once"
        );
    }
    runtime.reconcile_routes().await.unwrap();
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

/// Code review P1 #1: more friends than the old 512-route cap still start the network.
#[tokio::test]
async fn an_account_with_more_than_512_contacts_starts_its_network() {
    let mut fixture = Fixture::new();
    fixture.unrouted = true;
    fixture.grow(520);
    let (runtime, mailbox) = start_fixture(&fixture).await;
    assert_eq!(runtime.route_report.delivery_routes, 520);
    assert_eq!(runtime.delivery_peers.len(), 520);
    runtime.shutdown().await.unwrap();
    mailbox.close().await;
}

/// Code review P1 #2: a sibling whose endpoint id is no usable key is skipped; the contact
/// routes and the start do not fail with it.
#[test]
fn a_sibling_with_an_unusable_endpoint_does_not_fail_the_route_build() {
    let mut fixture = Fixture::new();
    fixture.grow(1);
    let local = fixture.identity.account_id();
    let peer = fixture.peers[0].root.account_id();
    let unusable = (0_u8..=255)
        .map(|byte| IrohEndpointId::from_bytes([byte; 32]))
        .find(|id| hub_net::endpoint_addr_from_device_route(*id, None).is_err())
        .expect("some 32-byte pattern is no ed25519 point");
    let before = fixture.app.current_manifest_authority(local).unwrap();
    let extra = DeviceKeyBundle::generate(
        1,
        &mut Entropy {
            seed: 9998,
            turn: 0,
        },
    )
    .unwrap();
    let parents = before
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let authorize = fixture
        .root
        .authorize_device(
            &extra,
            unusable,
            GovernanceRefs::new(parents.clone()).unwrap(),
            1,
        )
        .unwrap();
    fixture
        .app
        .store()
        .governance()
        .append(&authorize, &parents)
        .unwrap();
    let current = fixture.app.current_manifest_authority(local).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), current.operations())
        .unwrap();
    fixture
        .app
        .persist_validated_manifest(&catalog, current.manifest().manifest_id)
        .unwrap();
    let routes = build_routes(
        &fixture.app,
        fixture.identity,
        Arc::clone(&fixture.device),
        &current,
    )
    .expect("one unusable sibling never fails the build");
    assert!(routes.delivery_peers.contains(&peer));
    assert!(
        routes.account_sync.is_empty(),
        "the only sibling has no usable route"
    );
}

/// Code review P1 #3: a peer whose planning fails waits out its own doubling backoff.
#[test]
fn a_failed_peer_is_deferred_by_its_own_backoff() {
    let mut book = RouteReconcileBook::default();
    let peer = AccountId::from_bytes([4; 32]);
    let error = AccountNetworkRuntimeError::ClockUnavailable;
    defer_failed_peer(&mut book, peer, 1_000, &error);
    assert_eq!(book.peer_deadline[&peer], 3_000);
    defer_failed_peer(&mut book, peer, 3_000, &error);
    assert_eq!(book.peer_deadline[&peer], 7_000);
    assert_eq!(book.deadlines.len(), 1, "one deadline per peer");
}

#[path = "route_reconcile_tests/backup_budget.rs"]
mod backup_budget;

#[path = "route_reconcile_tests/account_view_measurement.rs"]
mod account_view_measurement;
