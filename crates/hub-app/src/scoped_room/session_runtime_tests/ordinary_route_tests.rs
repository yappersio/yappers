use super::*;
use hub_core::manifest::{
    DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
    DirectRouteAddress,
};
use hub_net::endpoint_addr_from_device_route;
use hub_store::{DeviceRouteSelector, DeviceRouteStoreError, PeerDestinationStoreError};

struct ColdRecordingDialer {
    inner: Arc<dyn ScopedDialer>,
    required: Option<IrohEndpointAddr>,
    attempts: Arc<Mutex<Vec<IrohEndpointAddr>>>,
}

impl ScopedDialer for ColdRecordingDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.attempts.lock().unwrap().push(remote.clone());
        // This transport has no implicit address cache or discovery. It can
        // reach the peer only when the caller supplies its exact signed hints.
        if self
            .required
            .as_ref()
            .is_some_and(|required| required != &remote)
        {
            return Box::pin(async { Err(ScopedLinkError::Unreachable) });
        }
        self.inner.dial(remote, alpn)
    }
}

fn signed_route(
    member: &TestAccount,
    generation: u64,
    now_ms: u64,
    port: u16,
) -> DeviceRouteEnvelope {
    member
        .device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: member.account_id(),
            device_id: member.device.device_id(),
            device_generation: member.device.generation(),
            route_generation: generation,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + 60_000,
            hint_mode: DeviceRouteHintMode::DIRECT_AND_RELAY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port,
            }])
            .unwrap(),
            relay_urls: RelayUrls::new(vec![
                "https://scoped-route.example.invalid/"
                    .to_owned()
                    .try_into()
                    .unwrap(),
            ])
            .unwrap(),
        })
        .unwrap()
}

fn signed_route_card(
    member: &TestAccount,
    room_id: RoomId,
    route: DeviceRouteEnvelope,
    rotation_epoch: u32,
) -> HubCard {
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let manifest = authority.current_manifest();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: manifest.clone(),
        governance_operations: GovernanceProofOperations::new(
            authority.governance_envelopes().to_vec(),
        )
        .unwrap(),
        checkpoint: None,
    };
    member
        .device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: member.account_id(),
            rotation_epoch,
            signer_device_id: member.device.device_id(),
            signer_device_generation: member.device.generation(),
            signer_public_key: member.device.signing_key().public_key(),
            iroh_endpoint_id: member.endpoint_id(),
            route: Some(route),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
            mailbox_service_endpoint_id: member.endpoint_id(),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([0x73; 16]),
        })
        .unwrap()
}

fn recording_dialer(
    owner: &TestAccount,
    network: &MemoryNetwork,
    required: Option<IrohEndpointAddr>,
) -> (Arc<dyn ScopedDialer>, Arc<Mutex<Vec<IrohEndpointAddr>>>) {
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let dialer = Arc::new(ColdRecordingDialer {
        inner: network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        required,
        attempts: Arc::clone(&attempts),
    }) as Arc<dyn ScopedDialer>;
    (dialer, attempts)
}

async fn ordinary_attempt(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    dialer: Arc<dyn ScopedDialer>,
) -> Option<super::super::ScopedSyncHandle> {
    session_runtime::run_outbound_attempt(
        Arc::clone(&owner.app),
        dialer,
        Arc::clone(&owner.device),
        owner.account_id(),
        (
            room_id,
            session_runtime::SessionPeer::Member(member.account_id()),
        ),
        None,
    )
    .await
    .ok()
}

#[tokio::test(start_paused = true)]
async fn ordinary_member_cold_dial_recovers_signed_hints_and_completes_the_handshake() {
    let owner = TestAccount::create("a6-cold-route-owner").await;
    let member = TestAccount::create("a6-cold-route-member").await;
    let now_ms = test_now_ms();
    let (room_id, _) = join_space(&owner, &member, now_ms);
    let route = signed_route(&member, 1, now_ms, 44_391);
    let expected = endpoint_addr_from_device_route(member.endpoint_id(), Some(&route)).unwrap();
    owner
        .app
        .import_hub_card(&signed_route_card(&member, room_id, route, 1))
        .unwrap();
    let network = MemoryNetwork::new();
    let listener = network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let app = Arc::clone(&member.app);
    let device = Arc::clone(&member.device);
    let accepting = tokio::spawn(async move {
        let link = listener.accept().await.unwrap();
        let now_ms = test_now_ms();
        let session = scoped_session_accept(&app, Arc::clone(&link), &device, now_ms)
            .await
            .unwrap();
        establish_and_join_scoped_session(app, link, session, device, None, now_ms)
            .await
            .unwrap()
    });
    let (dialer, attempts) = recording_dialer(&owner, &network, Some(expected.clone()));
    let outgoing = ordinary_attempt(&owner, &member, room_id, dialer)
        .await
        .expect("an ordinary cold dial supplies the verified direct and relay hints");
    let incoming = accepting.await.unwrap();
    assert_eq!(*attempts.lock().unwrap(), vec![expected]);
    outgoing.stop().await.unwrap();
    incoming.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn ordinary_member_without_a_current_card_keeps_endpoint_only_discovery() {
    let owner = TestAccount::create("a6-no-card-owner").await;
    let member = TestAccount::create("a6-no-card-member").await;
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    assert!(
        owner
            .app
            .store()
            .hub_cards()
            .current(member.account_id())
            .unwrap()
            .is_none()
    );
    let network = MemoryNetwork::new();
    let (dialer, attempts) = recording_dialer(&owner, &network, None);
    assert!(
        ordinary_attempt(&owner, &member, room_id, dialer)
            .await
            .is_none()
    );
    assert_eq!(
        *attempts.lock().unwrap(),
        vec![endpoint_addr_from_id(member.endpoint_id()).unwrap()]
    );
}

/// Refuses every dial: in the handshake (D7), its refusal confirmed or not,
/// or as an unreachable peer.
struct RefusingDialer {
    /// `Some` refuses the protocol, with the block the refusal carries.
    refusal: Option<Option<Duration>>,
}

impl ScopedDialer for RefusingDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        let error = match self.refusal {
            Some(retry_after) => ScopedLinkError::PeerLacksProtocol(
                hub_net::PeerLacksProtocol::new(remote.id, alpn, retry_after),
            ),
            None => ScopedLinkError::Unreachable,
        };
        Box::pin(async move { Err(error) })
    }
}

/// D7: a member whose every endpoint refuses the session protocol with a
/// confirmed refusal is told apart, with the block, so the scheduler waits it
/// out; an unconfirmed refusal backs off as an unreachable member does.
#[tokio::test(start_paused = true)]
async fn ordinary_member_lacking_the_session_protocol_is_told_apart_from_unreachable() {
    let owner = TestAccount::create("d7-session-owner").await;
    let member = TestAccount::create("d7-session-member").await;
    let (room_id, _) = join_space(&owner, &member, test_now_ms());
    let block = Duration::from_secs(600);
    for (refusal, expected) in [
        (
            Some(Some(block)),
            session_runtime::OutboundAttemptFailure::PeerLacksProtocol(block),
        ),
        (Some(None), session_runtime::OutboundAttemptFailure::Other),
        (None, session_runtime::OutboundAttemptFailure::Other),
    ] {
        let attempt = session_runtime::run_outbound_attempt(
            Arc::clone(&owner.app),
            Arc::new(RefusingDialer { refusal }) as Arc<dyn ScopedDialer>,
            Arc::clone(&owner.device),
            owner.account_id(),
            (
                room_id,
                session_runtime::SessionPeer::Member(member.account_id()),
            ),
            None,
        )
        .await;
        assert_eq!(attempt.err(), Some(expected), "refusal: {refusal:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn ordinary_member_card_without_current_durable_authority_does_not_dial() {
    let owner = TestAccount::create("a6-no-current-authority-owner").await;
    let member = TestAccount::create("a6-no-current-authority-member").await;
    let now_ms = test_now_ms();
    let (room_id, _) = join_space(&owner, &member, now_ms);
    let card = signed_route_card(
        &member,
        room_id,
        signed_route(&member, 1, now_ms, 44_392),
        1,
    );
    let (validated, verified, _) = crate::friends::validate_import(&card).unwrap();
    owner
        .app
        .store()
        .hub_cards()
        .put(&validated, &verified)
        .unwrap();
    assert!(
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner.account_id(), member.account_id())
            .unwrap()
            .is_none()
    );
    let network = MemoryNetwork::new();
    let (dialer, attempts) = recording_dialer(&owner, &network, None);
    assert!(
        ordinary_attempt(&owner, &member, room_id, dialer)
            .await
            .is_none()
    );
    assert!(attempts.lock().unwrap().is_empty());
}

/// A contact's stored route expires unless the contact sends a fresh one, and a
/// Space member stays dialable all the while: past its route's expiry, the
/// member's still-active endpoint is dialed by its id alone, as one without a
/// card is (bloat run 2026-10-22: a friend's expired route kept every session,
/// and so every file fetch, from reaching an uploader online the whole run).
#[tokio::test(start_paused = true)]
async fn ordinary_member_expired_signed_route_dials_the_endpoint_alone() {
    let owner = TestAccount::create("a6-expired-route-owner").await;
    let member = TestAccount::create("a6-expired-route-member").await;
    let now_ms = test_now_ms();
    let (room_id, _) = join_space(&owner, &member, now_ms);
    let card = signed_route_card(
        &member,
        room_id,
        signed_route(&member, 1, now_ms, 44_393),
        1,
    );
    owner.app.import_hub_card(&card).unwrap();
    let prepared = owner
        .app
        .store()
        .peer_destinations()
        .prepare_current(owner.account_id(), member.account_id(), Some(&card))
        .unwrap();
    assert!(matches!(
        owner
            .app
            .store()
            .device_routes()
            .resolve_peer_failover_for_dial(&prepared, now_ms + 60_000),
        Err(PeerDestinationStoreError::DeviceRoute(
            DeviceRouteStoreError::RouteExpired { .. }
        ))
    ));
    let selector = DeviceRouteSelector {
        account_id: member.account_id(),
        device_id: member.device.device_id(),
        device_generation: member.device.generation(),
    };
    assert!(
        owner
            .app
            .store()
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .expired()
    );
    let network = MemoryNetwork::new();
    let (dialer, attempts) = recording_dialer(&owner, &network, None);
    assert!(
        ordinary_attempt(&owner, &member, room_id, dialer)
            .await
            .is_none()
    );
    assert_eq!(
        *attempts.lock().unwrap(),
        vec![endpoint_addr_from_id(member.endpoint_id()).unwrap()]
    );
}

#[tokio::test(start_paused = true)]
async fn ordinary_member_conflicting_signed_routes_do_not_fall_back_to_endpoint_only() {
    let owner = TestAccount::create("a6-conflicted-route-owner").await;
    let member = TestAccount::create("a6-conflicted-route-member").await;
    let now_ms = test_now_ms();
    let (room_id, _) = join_space(&owner, &member, now_ms);
    let first = signed_route_card(
        &member,
        room_id,
        signed_route(&member, 1, now_ms, 44_394),
        1,
    );
    owner.app.import_hub_card(&first).unwrap();
    let prepared = owner
        .app
        .store()
        .peer_destinations()
        .prepare_current(owner.account_id(), member.account_id(), Some(&first))
        .unwrap();
    owner
        .app
        .store()
        .device_routes()
        .resolve_peer_failover_for_dial(&prepared, now_ms)
        .unwrap();
    let conflicting = signed_route_card(
        &member,
        room_id,
        signed_route(&member, 1, now_ms, 44_395),
        2,
    );
    assert!(matches!(
        owner.app.import_hub_card(&conflicting),
        Err(crate::ImportHubCardError::Store(
            hub_store::HubCardStoreError::RouteGenerationConflicted { generation: 1 }
        ))
    ));
    // A rejected bootstrap import preserves the first card and route. A later
    // card may omit its hints, but that does not reset the canonical route fence.
    let no_hints = member
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch: 2,
            route: None,
            ..first.unsigned.clone()
        })
        .unwrap();
    owner.app.import_hub_card(&no_hints).unwrap();
    let later_conflict = member
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch: 3,
            ..conflicting.unsigned.clone()
        })
        .unwrap();
    owner.app.import_hub_card(&later_conflict).unwrap();
    let prepared = owner
        .app
        .store()
        .peer_destinations()
        .prepare_current(
            owner.account_id(),
            member.account_id(),
            Some(&later_conflict),
        )
        .unwrap();
    assert!(matches!(
        owner
            .app
            .store()
            .device_routes()
            .resolve_peer_failover_for_dial(&prepared, now_ms),
        Err(PeerDestinationStoreError::DeviceRoute(
            DeviceRouteStoreError::RouteGenerationConflicted { generation: 1 }
        ))
    ));
    let selector = DeviceRouteSelector {
        account_id: member.account_id(),
        device_id: member.device.device_id(),
        device_generation: member.device.generation(),
    };
    assert_eq!(
        owner
            .app
            .store()
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .conflict_digests()
            .len(),
        2
    );
    assert!(
        owner
            .app
            .store()
            .hub_cards()
            .current(member.account_id())
            .unwrap()
            .is_some_and(|current| current.cards().contains(&later_conflict))
    );
    let network = MemoryNetwork::new();
    let (dialer, attempts) = recording_dialer(&owner, &network, None);
    assert!(
        ordinary_attempt(&owner, &member, room_id, dialer)
            .await
            .is_none()
    );
    assert!(attempts.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn ordinary_member_revoked_card_endpoint_is_never_dialed() {
    let owner = TestAccount::create("a6-revoked-route-owner").await;
    let member = TestAccount::create("a6-revoked-route-member").await;
    let now_ms = test_now_ms();
    let (room_id, _) = join_space(&owner, &member, now_ms);
    let card = signed_route_card(
        &member,
        room_id,
        signed_route(&member, 1, now_ms, 44_396),
        1,
    );
    owner.app.import_hub_card(&card).unwrap();
    revoke_member_endpoint(&owner, &member, room_id);
    let network = MemoryNetwork::new();
    let (dialer, attempts) = recording_dialer(&owner, &network, None);
    assert!(
        ordinary_attempt(&owner, &member, room_id, dialer)
            .await
            .is_none()
    );
    assert!(
        attempts
            .lock()
            .unwrap()
            .iter()
            .all(|remote| remote.id.as_bytes() != member.endpoint_id().as_bytes())
    );
}
