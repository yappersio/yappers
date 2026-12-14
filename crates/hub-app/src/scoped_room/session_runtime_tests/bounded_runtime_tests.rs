use super::*;

#[tokio::test(start_paused = true)]
async fn an_idle_pass_touches_no_room() {
    let owner = TestAccount::create("b1-idle").await;
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    runtime.reconcile_work(true).await;
    for _ in 0..10 {
        assert!(
            runtime
                .connected_peers(RoomId::from_bytes([9; 32]))
                .await
                .is_empty()
        );
    }
    settle().await;
    assert_eq!(
        runtime.reconcile_work(false).await,
        (0, 0),
        "idle command/event work never reconciles a room"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_reconcile_pass_stays_flat_from_10_to_200_spaces() {
    for count in [10, 200] {
        let owner = TestAccount::create(&format!("b1-flat-{count}")).await;
        for index in 0..count {
            owner
                .app
                .scoped_rooms()
                .create_space(
                    &owner.device,
                    &format!("Space {index}"),
                    test_now_ms() + index,
                )
                .unwrap();
        }
        let network = MemoryNetwork::new();
        let runtime = start_inbound_runtime(&owner, &network);
        settle().await;
        let initial = runtime.reconcile_work(true).await;
        assert_eq!(initial.0, count, "startup reconciles the actual rooms once");
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(
            runtime.reconcile_work(true).await,
            (0, 0),
            "idle time must not audit rooms at {count} Spaces"
        );
        settle().await;
        assert_eq!(runtime.reconcile_work(false).await, (0, 0));
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_dropped_session_is_redialed_on_the_next_pass() {
    let owner = TestAccount::create("b1-drop-owner").await;
    let member = TestAccount::create("b1-drop-member").await;
    let (room, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dials),
    );
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    wait_for(|| dials.load(Ordering::SeqCst) >= 1).await;
    settle().await;
    assert_eq!(runtime.installed_session_count(room).await, 1);
    runtime.reconcile_work(true).await;
    network.partition(owner.endpoint_id(), member.endpoint_id());
    settle().await;
    let work = runtime.reconcile_work(true).await;
    assert!(
        work.0 >= 1,
        "actual task completion marks its room immediately"
    );
    assert_eq!(
        work.1, 0,
        "no audit timer was advanced to find the dropped session"
    );
    assert_eq!(runtime.installed_session_count(room).await, 0);
    network.heal(owner.endpoint_id(), member.endpoint_id());
    wait_for(|| dials.load(Ordering::SeqCst) >= 2).await;
    settle().await;
    assert_eq!(
        runtime.connected_peers(room).await,
        vec![member.account_id()]
    );
    runtime.shutdown().await.unwrap();
    acceptor.abort();
}

#[tokio::test(start_paused = true)]
async fn a_suspended_phone_keeps_only_its_reduced_budget_without_visits_and_keeps_a_call() {
    crate::scoped_room::test_support::bounded_session(suspend_and_resume_phone()).await;
}

async fn suspend_and_resume_phone() {
    use crate::{
        ScopedSessionNotificationLevel as Level, ScopedSessionPriorityChoice,
        ScopedSessionPriorityUpdate as Update,
    };
    let owner = TestAccount::create("b2-background-owner").await;
    let member = TestAccount::create("b2-background-member").await;
    let mut rooms = Vec::new();
    for _ in 0..30 {
        rooms.push(join_space(&owner, &member, test_now_ms()).0);
    }
    let group = owner
        .app
        .scoped_rooms()
        .create_group(&owner.device, "Call", test_now_ms())
        .unwrap();
    let call_room = group.room_id;
    join_room(&owner, &member, call_room, test_now_ms());
    let mut choices: Vec<ScopedSessionPriorityChoice> = rooms
        .iter()
        .enumerate()
        .map(|(index, room)| ScopedSessionPriorityChoice {
            space_id: *room,
            level: if index == 0 {
                Level::All
            } else {
                Level::Mentions
            },
        })
        .collect();
    choices.push(ScopedSessionPriorityChoice {
        space_id: call_room,
        level: Level::Mentions,
    });
    owner
        .app
        .update_scoped_session_priorities(Update::Snapshot {
            choices,
            muted_spaces: vec![],
            muted_channels: vec![],
        })
        .unwrap();
    // A group call in a Space not set to every message must still keep its link.
    owner.app.scoped_room_runtime.group_calls().sample(
        call_room,
        group.voice_channel_id,
        owner.account_id(),
        vec![owner.account_id()],
        test_now_ms(),
    );
    owner.app.scoped_rooms().set_on_screen(None, None).unwrap();
    let network = MemoryNetwork::new();
    let count = Arc::new(AtomicUsize::new(0));
    let acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&count),
    );
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let snapshot = runtime.session_budget_snapshot(None).await;
        if snapshot.off_screen_live >= 10 && runtime.installed_session_count(call_room).await > 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the normal profile must fill its budget first: {snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    owner.app.set_mobile_background(true);
    settle().await;
    tokio::time::advance(Duration::from_secs(1)).await;
    settle().await;
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    let suspended = loop {
        let snapshot = runtime.session_budget_snapshot(None).await;
        if snapshot.planned_persistent_rooms == 2 && snapshot.off_screen_live <= 6 {
            break snapshot;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a suspended phone must cut back to the reduced profile: {snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(suspended.planned_persistent_slots, 2);
    assert!(
        runtime.installed_session_count(call_room).await > 0,
        "the call keeps its link through the switch"
    );

    let visits = suspended.completed_visits;
    for _ in 0..10 {
        tokio::time::advance(Duration::from_secs(30)).await;
        settle().await;
        let snapshot = runtime.session_budget_snapshot(None).await;
        assert_eq!(
            snapshot.completed_visits, visits,
            "a suspended phone dials no visit"
        );
        assert!(snapshot.off_screen_live <= 6);
    }

    // The call renews its voice presence; the profile must have kept its link on the way
    // back too.
    owner.app.scoped_room_runtime.group_calls().sample(
        call_room,
        group.voice_channel_id,
        owner.account_id(),
        vec![owner.account_id()],
        test_now_ms(),
    );
    owner.app.set_mobile_background(false);
    settle().await;
    assert!(runtime.installed_session_count(call_room).await > 0);
    tokio::time::advance(Duration::from_secs(1)).await;
    settle().await;
    let resumed = runtime.session_budget_snapshot(None).await;
    assert_eq!(resumed.requested_off_screen_limit, 24);
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        tokio::time::advance(Duration::from_secs(30)).await;
        settle().await;
        let snapshot = runtime.session_budget_snapshot(None).await;
        if snapshot.completed_visits > visits && snapshot.planned_persistent_slots == 24 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the normal budget and visits must return after resume: {snapshot:?}"
        );
    }
    runtime.shutdown().await.unwrap();
    acceptor.abort();
}

#[tokio::test(start_paused = true)]
async fn completion_before_install_is_reaped_without_closing_the_next_session() {
    crate::scoped_room::test_support::bounded_session(exercise_early_completion()).await;
}

async fn exercise_early_completion() {
    let owner = TestAccount::create("b1-early-owner").await;
    let member = TestAccount::create("b1-early-member").await;
    let (room, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        session_runtime::ScopedSessionFanout {
            outbound_target_per_room: 1,
            inbound_limit_per_room: 15,
        },
    );
    settle().await;
    let acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dials),
    );
    let (created, release) = runtime.pause_next_outbound_install().await;
    let client = runtime.clone();
    let peer = member.account_id();
    let attempt = tokio::spawn(async move { client.ensure_session_with(room, peer).await });
    // The hook only fires for a successful dial. If it failed there is
    // no next notification to wait for.
    tokio::time::timeout(WAIT_FOR_HARD_BOUND, created.notified())
        .await
        .expect("the outbound attempt never reached the installation gate");
    assert_eq!(
        runtime.installed_session_count(room).await,
        0,
        "the real sync handle exists inside the paused outbound attempt"
    );
    runtime.reconcile_work(true).await;
    network.partition(owner.endpoint_id(), member.endpoint_id());
    network.heal(owner.endpoint_id(), member.endpoint_id());
    settle().await;
    let work = runtime.reconcile_work(true).await;
    assert!(
        work.0 >= 1,
        "the actual sync completion is processed before installation"
    );
    assert_eq!(work.1, 0);
    assert_eq!(runtime.installed_session_count(room).await, 0);
    release.notify_one();
    assert!(
        !tokio::time::timeout(WAIT_FOR_HARD_BOUND, attempt)
            .await
            .expect("the released installation never completed")
            .unwrap()
    );
    settle().await;
    assert_eq!(
        runtime.installed_session_count(room).await,
        0,
        "the pre-install tombstone reaps the completed handle"
    );
    assert!(runtime.ensure_session_with(room, member.account_id()).await);
    settle().await;
    assert_eq!(dials.load(Ordering::SeqCst), 2);
    assert_eq!(runtime.installed_session_count(room).await, 1);
    assert_eq!(
        runtime.connected_peers(room).await,
        vec![member.account_id()]
    );
    runtime.shutdown().await.unwrap();
    acceptor.abort();
}

#[tokio::test(start_paused = true)]
async fn off_screen_private_reader_cover_does_not_churn_above_the_random_target() {
    let owner = TestAccount::create("b1-cover-owner").await;
    let mut members = Vec::new();
    for index in 0..3 {
        members.push(TestAccount::create(&format!("b1-cover-reader-{index}")).await);
    }
    let refs: Vec<_> = members.iter().collect();
    let (room, _) = join_space_with_members(&owner, &refs, test_now_ms());
    for (index, member) in members.iter().enumerate() {
        let incarnation = governance::state(&owner.app, room)
            .unwrap()
            .membership(member.account_id())
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .create_channel_with_access(
                &owner.device,
                room,
                &format!("private {index}"),
                &[(
                    RoomChannelAccessGrantee::Member {
                        account_id: member.account_id(),
                        membership_operation_id: incarnation,
                    },
                    RoomChannelAccessMode::READ_WRITE,
                )],
                test_now_ms() + 100 + index as u64,
            )
            .unwrap();
    }
    let shown = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Shown elsewhere", test_now_ms() + 200)
        .unwrap()
        .room_id;
    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let mut acceptors = Vec::new();
    for member in &members {
        acceptors.push(spawn_manual_acceptor(
            Arc::clone(&member.app),
            Arc::clone(&member.device),
            network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                as Arc<dyn ScopedListener>,
            Arc::clone(&dials),
        ));
    }
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    wait_for(|| dials.load(Ordering::SeqCst) == 3).await;
    settle().await;
    assert_eq!(runtime.outbound_session_count(room).await, 3);
    owner
        .app
        .scoped_rooms()
        .set_on_screen(Some(shown), None)
        .unwrap();
    settle().await;
    for _ in 0..10 {
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(
            runtime.connected_peers(room).await.len(),
            3,
            "each private channel still holds its sole fellow reader"
        );
    }
    assert_eq!(
        dials.load(Ordering::SeqCst),
        3,
        "off-screen trimming and audits never replace protected reader sessions"
    );
    runtime.shutdown().await.unwrap();
    for acceptor in acceptors {
        acceptor.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_membership_reconciles_and_authors_only_its_changed_room() {
    let owner = TestAccount::create("b1-new-member-room").await;
    let network = MemoryNetwork::new();
    for index in 0..10 {
        owner
            .app
            .scoped_rooms()
            .create_space(
                &owner.device,
                &format!("Existing {index}"),
                test_now_ms() + index,
            )
            .unwrap();
    }
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    runtime.reconcile_work(true).await;
    let before = tokio::time::Instant::now();
    let created = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "New membership", test_now_ms() + 20)
        .unwrap();
    settle().await;
    let work = runtime.reconcile_work(false).await;
    assert!(
        work.0 >= 1 && work.0 <= 2,
        "only the new room and its directory delta run: {work:?}"
    );
    assert_eq!(
        tokio::time::Instant::now(),
        before,
        "membership fixture and event passes do not advance the audit clock"
    );
    assert_eq!(work.1, 0);
    let directory = owner.app.scoped_rooms().space_directory().unwrap();
    assert!(
        directory
            .entries()
            .iter()
            .any(|entry| entry.room_id == created.room_id)
    );
    assert_eq!(directory.entries().len(), 11);
    runtime.shutdown().await.unwrap();
}

struct ViewerRecordingDialer {
    inner: Arc<dyn ScopedDialer>,
    attempts: Arc<Mutex<Vec<IrohEndpointAddr>>>,
}
impl ScopedDialer for ViewerRecordingDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.attempts.lock().unwrap().push(remote.clone());
        self.inner.dial(remote, alpn)
    }
}

// Genuine generated members follow hub-scale-lab's PoolMember pattern. Only
// peers participating in the wire exchange need an App, vault and room store.
struct GeneratedViewerMember {
    account: AccountId,
    device: DeviceKeyBundle,
    manifest: hub_core::ids::ManifestId,
    commitment: hub_core::manifest_authority::ManifestAuthorityCommitment,
    envelopes: Vec<hub_core::governance::GovernanceEnvelope>,
}
impl GeneratedViewerMember {
    fn generate() -> Self {
        let root = hub_crypto::AccountMnemonic::generate(&mut OsEntropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let endpoint = IrohEndpointSecret::generate(&mut OsEntropy)
            .unwrap()
            .endpoint_id();
        let authorization = root
            .authorize_device(
                &device,
                endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let envelopes = vec![authorization];
        let governance =
            hub_viewbase::validate_complete_governance(root.account_id(), &envelopes).unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        let commitment =
            hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &manifest, &envelopes,
            )
            .unwrap();
        Self {
            account: root.account_id(),
            device,
            manifest: manifest.manifest_id,
            commitment,
            envelopes,
        }
    }
    fn authority(&self, room: RoomId) -> Arc<AcceptedRoomAccountAuthority> {
        Arc::new(
            AcceptedRoomAccountAuthority::new(
                room,
                self.account,
                self.commitment.clone(),
                self.envelopes.clone(),
                Vec::new(),
            )
            .unwrap(),
        )
    }
    fn accept(
        &self,
        ticket: &ScopedInviteTicket,
        now: u64,
    ) -> hub_core::room_scoped_operation::SignedRoomScopedOperation {
        use hub_core::{
            bounded::{BoundedBytes, BoundedVec},
            room_operation::RoomOperationKind,
            room_scoped_control::{RoomScopedControlAction, RoomTargetInviteAcceptanceAction},
            room_scoped_governance::GovernanceRecord,
            room_scoped_operation::{
                RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
                derive_room_scoped_operation_id,
            },
            room_target_join::RoomTargetJoinRequestUnsigned,
        };
        let invite_id = ticket.invite_operation.unsigned.operation_id;
        let request = self
            .device
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: ticket.room_id,
                invite_operation_id: invite_id,
                requester_account_id: self.account,
                requester_device_id: self.device.device_id(),
                requester_device_generation: self.device.generation(),
                requester_manifest_id: self.manifest,
                request_nonce: [0x72; 32],
                requested_at_ms: now,
            })
            .unwrap();
        let control =
            RoomScopedControlAction::target_invite_accepted(&RoomTargetInviteAcceptanceAction {
                version: WireVersion::new(),
                invite_operation_id: invite_id,
                target_account_id: self.account,
                request,
                ext: Default::default(),
            })
            .unwrap();
        let invite =
            hub_room::GovernanceInput::from_operation(Arc::new(ticket.invite_operation.clone()))
                .unwrap();
        let decoded = control.decode().unwrap();
        let scope = authoring::space_scope(ticket.room_id);
        let header = hub_room::acceptance_header(
            invite_id,
            &invite.header,
            &hub_room::GovernanceDraft {
                scope,
                author_account_id: self.account,
                author_device_id: self.device.device_id(),
                author_device_generation: self.device.generation(),
                author_seq: 1,
                action: &decoded,
            },
        )
        .unwrap();
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope,
            author_account_id: self.account,
            author_device_id: self.device.device_id(),
            author_device_generation: self.device.generation(),
            author_manifest_id: self.manifest,
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(vec![invite_id]).unwrap(),
            authority: authoring::space_authority(ticket.room_id).unwrap(),
            created_at_ms: now,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(
                encode_canonical_body(&GovernanceRecord {
                    header,
                    action: control,
                })
                .unwrap(),
            )
            .unwrap(),
        };
        self.device
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id: derive_room_scoped_operation_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn viewer_answer_dials_a_member_outside_the_128_sample_and_refuses_blocked_and_nonmembers() {
    let setup_started = std::time::Instant::now();
    let owner = TestAccount::create("b1-view-owner").await;
    let informer = TestAccount::create("b1-view-informer").await;
    let rare = TestAccount::create("b1-view-rare").await;
    let blocked = TestAccount::create("b1-view-blocked").await;
    let outsider = TestAccount::create("b1-view-outsider").await;
    let (room, channel) =
        join_space_with_members(&owner, &[&informer, &rare, &blocked], test_now_ms());
    let base = test_now_ms();
    for index in 0..127 {
        let member = GeneratedViewerMember::generate();
        owner
            .app
            .scoped_rooms()
            .register_account_authority(member.authority(room));
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room, member.account, base + 1000 + index * 2)
            .unwrap();
        let accepted = member.accept(&ticket, base + 1001 + index * 2);
        let id = accepted.unsigned.operation_id;
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room, vec![accepted], Vec::new())
            .unwrap();
        assert!(report.admitted.contains(&id));
    }
    let state = governance::state(&owner.app, room).unwrap();
    let ordered: Vec<_> = state.members().map(|(account, _)| account).collect();
    assert_eq!(
        ordered.len(),
        131,
        "all generated and live members have admitted real governance"
    );
    eprintln!(
        "B1 viewer fixture: 131 genuine members prepared in {:?}",
        setup_started.elapsed()
    );
    let index = ordered
        .iter()
        .position(|peer| *peer == rare.account_id())
        .unwrap();
    let start = ordered[(index + 1) % ordered.len()];
    let sampled: Vec<_> = state
        .members_from_wrapping(start, 128)
        .map(|(peer, _)| peer)
        .collect();
    assert_eq!(sampled.len(), 128);
    assert!(!sampled.contains(&rare.account_id()));
    owner.app.scoped_rooms().register_account_authority(
        outsider
            .app
            .scoped_rooms()
            .local_account_authority(room)
            .unwrap(),
    );
    blocks::set_blocked_for_test(&owner.app, &[blocked.account_id()]);
    owner
        .app
        .scoped_rooms()
        .set_on_screen(Some(room), None)
        .unwrap();
    let network = MemoryNetwork::new();
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let runtime = ScopedRoomSessionRuntime::spawn_with_candidate_start_for_test(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        Arc::new(ViewerRecordingDialer {
            inner: network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
            attempts: Arc::clone(&attempts),
        }),
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        start,
    );
    settle().await;
    assert!(
        attempts
            .lock()
            .unwrap()
            .iter()
            .all(|remote| remote.id.as_bytes() != rare.endpoint_id().as_bytes()),
        "the genuine 128-member sample never dials the excluded viewer"
    );
    let rare_dials = Arc::new(AtomicUsize::new(0));
    let rare_acceptor = spawn_manual_acceptor(
        Arc::clone(&rare.app),
        Arc::clone(&rare.device),
        network.listen(rare.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&rare_dials),
    );
    let informer_listener =
        network.listen(informer.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>;
    let info_app = Arc::clone(&informer.app);
    let info_device = Arc::clone(&informer.device);
    let (topic, viewers) = (
        derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap(),
        hub_core::room_scoped_session::RoomScopedViewers::new(
            BTreeSet::from([
                blocked.account_id(),
                outsider.account_id(),
                rare.account_id(),
            ])
            .into_iter()
            .collect(),
        )
        .unwrap(),
    );
    let (queried, query_seen) = tokio::sync::oneshot::channel();
    let (send_hint, hint) = tokio::sync::oneshot::channel();
    let (written, hint_written) = tokio::sync::oneshot::channel();
    let informer_task = tokio::spawn(async move {
        let link = informer_listener.accept().await.unwrap();
        scoped_session_accept(&info_app, Arc::clone(&link), &info_device, test_now_ms())
            .await
            .unwrap();
        let (mut send, mut recv) = link.accept_bi().await.unwrap();
        loop {
            let raw = hub_net::read_frame_generic(
                &mut recv,
                &[MessageType::RoomScoped],
                Duration::from_secs(5),
            )
            .await
            .expect("viewer query frame");
            let frame: RoomScopedFrame =
                hub_core::codec::decode_canonical_body(raw.body()).unwrap();
            if let RoomScopedFrameKind::ViewersQuery { topic: asked } = frame.kind {
                assert_eq!(asked, topic);
                break;
            }
        }
        queried.send(()).unwrap();
        hint.await.unwrap();
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Viewers { topic, viewers },
        };
        let body = encode_canonical_body(&frame).unwrap();
        write_frame_generic(
            &mut send,
            MessageType::RoomScoped,
            &body,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        written.send(()).expect("viewer test waits for the frame");
        let _ = tokio::io::copy(&mut recv, &mut tokio::io::sink()).await;
    });
    assert!(
        runtime
            .ensure_session_with(room, informer.account_id())
            .await
    );
    settle().await;
    owner
        .app
        .scoped_rooms()
        .set_on_screen(Some(room), Some(channel))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), query_seen)
        .await
        .expect("the owner asks its established session")
        .expect("the informer read the query");
    settle().await;
    // Clear the channel-open event before measuring the answer alone.
    runtime.reconcile_work(true).await;
    let before = tokio::time::Instant::now();
    send_hint.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), hint_written)
        .await
        .expect("the answer must arrive within the frame budget")
        .expect("informer must encode and write a valid viewer frame");
    settle().await;
    let work = runtime.reconcile_work(true).await;
    assert!(
        work.0 >= 1,
        "a genuine Viewers wire answer marks its room immediately"
    );
    assert_eq!(
        work.1, 0,
        "the viewer hint is processed before any audit timer"
    );
    assert_eq!(tokio::time::Instant::now(), before);
    while !runtime
        .connected_peers(room)
        .await
        .contains(&rare.account_id())
    {
        let rare_attempted = attempts
            .lock()
            .unwrap()
            .iter()
            .any(|remote| remote.id.as_bytes() == rare.endpoint_id().as_bytes());
        let budget = runtime.session_budget_snapshot(Some(room)).await;
        assert!(
            tokio::time::Instant::now().duration_since(before) < Duration::from_secs(2),
            "direct viewer cover waited for a distant audit or random sample; rare_attempted={}, admitted={}, budget={:?}",
            rare_attempted,
            rare_dials.load(Ordering::SeqCst),
            budget,
        );
        tokio::time::advance(Duration::from_millis(50)).await;
        settle().await;
    }
    assert_eq!(rare_dials.load(Ordering::SeqCst), 1);
    let dials = attempts.lock().unwrap().clone();
    assert!(
        dials
            .iter()
            .all(|remote| remote.id.as_bytes() != blocked.endpoint_id().as_bytes())
    );
    assert!(
        dials
            .iter()
            .all(|remote| remote.id.as_bytes() != outsider.endpoint_id().as_bytes()),
        "a routable nonmember named in the viewer answer is never dialed"
    );
    runtime.shutdown().await.unwrap();
    rare_acceptor.abort();
    informer_task.abort();
}

#[tokio::test(start_paused = true)]
async fn native_priority_preferences_and_notice_expiry_are_point_events_while_activation_is_parked()
{
    use crate::{
        ScopedSessionNotificationLevel as Level, ScopedSessionPriorityChannel,
        ScopedSessionPriorityChoice, ScopedSessionPriorityUpdate as Update,
    };
    let owner = TestAccount::create("b2-priority-owner").await;
    let member = TestAccount::create("b2-priority-member").await;
    let (room, channel) = join_space_with_members(&owner, &[&member], test_now_ms());
    let base = test_now_ms();
    for index in 0..99 {
        let generated = GeneratedViewerMember::generate();
        owner
            .app
            .scoped_rooms()
            .register_account_authority(generated.authority(room));
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room, generated.account, base + index * 2)
            .unwrap();
        let accepted = generated.accept(&ticket, base + index * 2 + 1);
        let id = accepted.unsigned.operation_id;
        assert!(
            owner
                .app
                .scoped_rooms()
                .import_operations(room, vec![accepted], Vec::new())
                .unwrap()
                .admitted
                .contains(&id)
        );
    }
    assert_eq!(
        governance::state(&owner.app, room).unwrap().member_count(),
        101
    );
    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let initial: super::super::SessionBudgetSnapshot =
        runtime.session_budget_snapshot(Some(room)).await;
    assert!(!initial.budget_enforced);
    assert!(!initial.unread_signal_available);
    assert_eq!(initial.fallback.name(), "headless_compatibility");
    assert_eq!(
        initial.room_priority.unwrap().notification,
        super::super::session_budget::NotificationPriority::Mentions,
        "the runtime derives the >=100 native default"
    );
    owner
        .app
        .update_scoped_session_priorities(Update::Snapshot {
            choices: vec![ScopedSessionPriorityChoice {
                space_id: room,
                level: Level::All,
            }],
            muted_spaces: vec![],
            muted_channels: vec![],
        })
        .unwrap();
    settle().await;
    assert_eq!(
        runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .notification,
        super::super::session_budget::NotificationPriority::All
    );
    owner.app.scoped_room_runtime.note_pending_mention(
        room,
        channel,
        RoomOperationId::from_bytes([0x21; 32]),
    );
    settle().await;
    assert!(
        runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .pending_mention
    );
    owner
        .app
        .update_scoped_session_priorities(Update::Snapshot {
            choices: vec![],
            muted_spaces: vec![],
            muted_channels: vec![ScopedSessionPriorityChannel {
                space_id: room,
                channel_id: channel,
            }],
        })
        .unwrap();
    settle().await;
    assert!(
        !runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .pending_mention,
        "a channel mute suppresses an existing pending hint immediately"
    );
    // A muted incoming notice cannot introduce a new pending-priority lease.
    tokio::time::advance(Duration::from_secs(30)).await;
    settle().await;
    assert!(
        !runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .pending_mention
    );
    owner.app.scoped_room_runtime.note_pending_mention(
        room,
        channel,
        RoomOperationId::from_bytes([0x22; 32]),
    );
    settle().await;
    assert!(
        !runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .pending_mention
    );
    owner
        .app
        .update_scoped_session_priorities(Update::Snapshot {
            choices: vec![],
            muted_spaces: vec![room],
            muted_channels: vec![],
        })
        .unwrap();
    settle().await;
    assert_eq!(
        runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .notification,
        super::super::session_budget::NotificationPriority::Nothing
    );
    runtime.set_mirror_priority(room, true).await;
    assert!(
        runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .mirrored
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn thirty_real_rooms_complete_bidirectional_visits_with_actual_budget_and_delivery() {
    crate::scoped_room::test_support::bounded_session(visit_thirty_rooms()).await;
}

async fn visit_thirty_rooms() {
    let owner = TestAccount::create("b2-fallback-owner").await;
    let member = TestAccount::create("b2-fallback-member").await;
    let mut rooms = Vec::new();
    for _ in 0..30 {
        rooms.push(join_space(&owner, &member, test_now_ms()).0);
    }
    for room in &rooms {
        owner
            .app
            .scoped_rooms()
            .rename_space(&owner.device, *room, "Before opening", test_now_ms())
            .unwrap();
    }
    owner.app.scoped_rooms().set_on_screen(None, None).unwrap();
    let network = MemoryNetwork::new();
    let count = Arc::new(AtomicUsize::new(0));
    let acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&count),
    );
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    let mut authored_after_opening = false;
    let snapshot = loop {
        let snapshot = runtime.session_budget_snapshot(None).await;
        assert!(
            snapshot.off_screen_live + snapshot.in_flight <= 24,
            "new catalog peers must count actual handles and dials under the budget"
        );
        if !authored_after_opening && snapshot.completed_visits > 0 {
            // Real rounds have already been sent/completed. A second durable
            // operation must reach both persistent and subsequently revisited rooms.
            for room in &rooms {
                owner
                    .app
                    .scoped_rooms()
                    .rename_space(&owner.device, *room, "After opening", test_now_ms())
                    .unwrap();
            }
            authored_after_opening = true;
        }
        let delivered = authored_after_opening
            && rooms.iter().all(|room| {
                governance::state(&member.app, *room)
                    .ok()
                    .and_then(|state| state.name().map(|name| name.as_str() == "After opening"))
                    .unwrap_or(false)
            });
        if delivered && snapshot.completed_visits >= 10 && snapshot.budget_enforced {
            break snapshot;
        }
        if tokio::time::Instant::now() >= deadline {
            let mut missing = Vec::new();
            for room in &rooms {
                let name = governance::state(&member.app, *room)
                    .map(|state| state.name().map(|name| name.as_str().to_owned()));
                if !matches!(&name, Ok(Some(name)) if name=="After opening") {
                    let details = tokio::time::timeout(Duration::from_millis(100), async {
                        (
                            runtime.session_budget_snapshot(Some(*room)).await,
                            runtime.opening_diagnostics(*room).await,
                        )
                    })
                    .await;
                    missing.push((*room, name, details));
                }
            }
            eprintln!("30-room missing delivery details: {missing:?}");
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "all thirty real rooms must receive the newer operation through persistent sessions and completed bidirectional visits; authored={authored_after_opening}, snapshot={snapshot:?}, actual room names={:?}",
            rooms
                .iter()
                .map(|room| (
                    *room,
                    governance::state(&member.app, *room)
                        .map(|state| state.name().map(|name| name.as_str().to_owned()))
                ))
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(snapshot.budget_enforced);
    assert_eq!(snapshot.fallback.name(), "none");
    assert_eq!(snapshot.indexed_rooms, 30);
    assert_eq!(snapshot.requested_off_screen_limit, 24);
    assert_eq!(snapshot.planned_persistent_slots, 24);
    assert_eq!(snapshot.planned_persistent_rooms, 20);
    assert!(snapshot.off_screen_live <= 24);
    assert!(snapshot.observed_peak_off_screen <= 24);
    assert_eq!(snapshot.uncatalogued_rooms, 0);
    assert_eq!(snapshot.catalog_pending_sessions, 0);
    assert!(snapshot.completed_visits >= 10);
    assert_eq!(snapshot.on_screen_live, 0);
    // The runtime keeps visiting while the handles are counted: compare the diagnostics with
    // them at a moment no visit opened or closed one in between, not across such a change.
    let consistent_deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        let reported = runtime.session_budget_snapshot(None).await.off_screen_live;
        let mut actual = 0;
        for room in &rooms {
            actual += runtime.installed_session_count(*room).await;
        }
        let after = runtime.session_budget_snapshot(None).await.off_screen_live;
        if reported == after && actual == reported {
            break;
        }
        assert!(
            tokio::time::Instant::now() < consistent_deadline,
            "diagnostics report actual session handles instead of the requested allocation: \
             reported={reported}, actual={actual}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    runtime.shutdown().await.unwrap();
    acceptor.abort();
}

/// What a visit counts: once the opening's exchange is done, a new local
/// operation does not undo it. The operation reaches the peer over the same
/// live session, and the completion a closed session leaves stays what it
/// exchanged; the room's activity revision, never the visit, keeps such an
/// operation for the next maintenance round.
#[tokio::test(start_paused = true)]
async fn a_completed_exchange_stays_complete_after_a_new_local_operation() {
    let owner = TestAccount::create("b2-stale-round-owner").await;
    let member = TestAccount::create("b2-stale-round-member").await;
    let (room, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let receiver = start_inbound_runtime(&member, &network);
    let handle = establish_inbound_member(&member, &owner, &network, &receiver, room).await;
    wait_for(|| handle.opening_status() == sync::OpeningStatus::Complete).await;
    assert_eq!(handle.exchange_status(), sync::OpeningStatus::Complete);
    owner
        .app
        .scoped_rooms()
        .rename_space(&owner.device, room, "New after round", test_now_ms())
        .unwrap();
    assert_eq!(
        handle.exchange_status(),
        sync::OpeningStatus::Complete,
        "a new local operation does not undo what the opening exchanged"
    );
    wait_for(|| {
        governance::state(&member.app, room)
            .ok()
            .and_then(|state| state.name().map(|name| name.as_str() == "New after round"))
            .unwrap_or(false)
    })
    .await;
    let completion = handle.opening_completion_guard();
    handle.stop().await.unwrap();
    assert!(completion.exchanged());
    owner
        .app
        .scoped_rooms()
        .rename_space(&owner.device, room, "After stop", test_now_ms())
        .unwrap();
    assert!(
        completion.exchanged(),
        "a closed session's completion is what it exchanged, not the heads now"
    );
    receiver.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_targeted_session_at_zero_fanout_serves_a_pending_permit_and_then_expires() {
    crate::scoped_room::test_support::bounded_session(serve_targeted_permit()).await;
}

async fn serve_targeted_permit() {
    let owner = TestAccount::create("service-zero-owner").await;
    let member = TestAccount::create("service-zero-member").await;
    let (room, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let listener =
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>;
    let app = Arc::clone(&member.app);
    let device = Arc::clone(&member.device);
    let (started, request_started) = tokio::sync::oneshot::channel();
    let (release, reply_release) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let link = listener.accept().await.unwrap();
        scoped_session_accept(&app, Arc::clone(&link), &device, test_now_ms())
            .await
            .unwrap();
        let (mut send, mut recv) = link.accept_bi().await.unwrap();
        let (origin, nonce) = loop {
            let frame = hub_net::read_frame_generic(
                &mut recv,
                &[MessageType::RoomScoped],
                Duration::from_secs(30),
            )
            .await
            .unwrap();
            let decoded: RoomScopedFrame =
                hub_core::codec::decode_canonical_body(frame.body()).unwrap();
            if let RoomScopedFrameKind::AttachmentPermitRequest {
                origin_operation_id,
                nonce,
                ..
            } = decoded.kind
            {
                break (origin_operation_id, nonce);
            }
        };
        started.send(()).unwrap();
        reply_release.await.unwrap();
        let reply = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::AttachmentPermitResponse {
                origin_operation_id: origin,
                nonce,
                result: hub_core::room_scoped_session::RoomScopedAttachmentPermitResult::Refused(
                    RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT,
                ),
            },
        };
        let bytes = encode_canonical_body(&reply).unwrap();
        write_frame_generic(
            &mut send,
            MessageType::RoomScoped,
            &bytes,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let _ = tokio::io::copy(&mut recv, &mut tokio::io::sink()).await;
    });
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let service = runtime
        .acquire_service_demand(room, member.account_id())
        .await
        .expect("a bounded caller service pin");
    assert!(runtime.ensure_session_with(room, member.account_id()).await);
    settle().await;
    assert_eq!(
        runtime.outbound_session_count(room).await,
        1,
        "explicit service survives the immediate zero-target reconcile"
    );
    tokio::time::advance(Duration::from_secs(6)).await;
    settle().await;
    let client = runtime.clone();
    let peer = member.account_id();
    let request = tokio::spawn(async move {
        client
            .request_attachment_permit(
                room,
                peer,
                RoomOperationId::from_bytes([0x7b; 32]),
                whole_blob_ranges(),
            )
            .await
    });
    tokio::time::timeout(WAIT_FOR_HARD_BOUND, request_started)
        .await
        .expect("the service peer never received a permit request")
        .expect("a real permit request reached the peer");
    tokio::time::advance(Duration::from_secs(6)).await;
    settle().await;
    assert_eq!(
        runtime.outbound_session_count(room).await,
        1,
        "the pending-request pin survives the original idle lease deadline"
    );
    release.send(()).unwrap();
    let error = tokio::time::timeout(WAIT_FOR_HARD_BOUND, request)
        .await
        .expect("the released permit response never completed")
        .unwrap()
        .unwrap_err();
    assert!(matches!(
        error,
        super::super::sync::ScopedAttachmentPermitRequestError::Refused(
            RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT
        )
    ));
    settle().await;
    assert_eq!(
        runtime.outbound_session_count(room).await,
        1,
        "a short release grace preserves the fetch continuation"
    );
    drop(service);
    tokio::time::advance(Duration::from_secs(6)).await;
    settle().await;
    assert_eq!(
        runtime.outbound_session_count(room).await,
        0,
        "service demand never becomes a permanent fanout exemption"
    );
    runtime.shutdown().await.unwrap();
    server.abort();
}

/// A maintenance visit in a busy Space: the owner keeps two persistent
/// sessions of its three members and authors one message every second, so
/// its round visits the third member while new operations keep coming. The
/// visit completes once each side holds what the other advertised at its
/// opening -- well before the visit's 60 s cutoff -- and the round ends
/// complete; the operations authored meanwhile are the live path's, never
/// a reason to hold the visit open.
#[tokio::test(start_paused = true)]
async fn a_maintenance_visit_under_steady_traffic_completes_before_its_cutoff() {
    crate::scoped_room::test_support::bounded_session(visit_under_traffic()).await;
}

async fn visit_under_traffic() {
    let owner = TestAccount::create("maint-traffic-owner").await;
    let member_1 = TestAccount::create("maint-traffic-member-1").await;
    let member_2 = TestAccount::create("maint-traffic-member-2").await;
    let member_3 = TestAccount::create("maint-traffic-member-3").await;
    let members = [&member_1, &member_2, &member_3];
    let base_ms = test_now_ms();
    let (room, channel) = join_space_with_members(&owner, &members, base_ms);
    owner.app.scoped_rooms().set_on_screen(None, None).unwrap();
    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let acceptors: Vec<_> = members
        .iter()
        .map(|member| {
            spawn_manual_acceptor(
                Arc::clone(&member.app),
                Arc::clone(&member.device),
                network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                    as Arc<dyn ScopedListener>,
                Arc::clone(&dials),
            )
        })
        .collect();
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    while runtime.connected_peers(room).await.len() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the owner never held its two persistent sessions"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let started = tokio::time::Instant::now();
    let mut seconds = 0_u64;
    let snapshot = loop {
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room,
                channel,
                &format!("tick {seconds}"),
                base_ms + 1_000 + seconds * 1_000,
            )
            .expect("the owner sends its message of the second");
        seconds += 1;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let snapshot = runtime.session_budget_snapshot(Some(room)).await;
        if snapshot.completed_visits > 0 || seconds >= 45 {
            break snapshot;
        }
    };
    let diagnostics = runtime.opening_diagnostics(room).await;
    assert!(
        snapshot.completed_visits > 0,
        "no visit completed under one operation a second after {seconds} s: \
         snapshot={snapshot:?}, openings={diagnostics:?}"
    );
    assert_eq!(snapshot.failed_visits, 0, "{snapshot:?}");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the visit completed only after {:?}",
        started.elapsed()
    );
    runtime.shutdown().await.unwrap();
    for acceptor in acceptors {
        acceptor.abort();
    }
}

/// Every dial hangs, as one to an offline member's stale address does.
struct StallingDialer {
    dials: Arc<AtomicUsize>,
}
impl ScopedDialer for StallingDialer {
    fn dial<'a>(
        &'a self,
        _remote: IrohEndpointAddr,
        _alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
}

/// Report B: "Add friend" on an unreachable member's profile hears
/// `NoLiveSession` after the user-action deadline, not the 20 s an
/// establish attempt may take -- whether it dials now or joins the
/// background attempt already in flight -- and a second press does too.
#[tokio::test(start_paused = true)]
async fn a_member_invite_ask_of_an_unreachable_member_ends_at_the_user_action_deadline() {
    let owner = TestAccount::create("b-invite-dial-owner").await;
    let member = TestAccount::create("b-invite-dial-member").await;
    let (room, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let dials = Arc::new(AtomicUsize::new(0));
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        Arc::new(StallingDialer {
            dials: Arc::clone(&dials),
        }) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    settle().await;
    for _ in 0..2 {
        let started = tokio::time::Instant::now();
        let result = runtime
            .request_member_invite(room, member.account_id())
            .await;
        assert!(matches!(
            result,
            Err(sync::ScopedMemberInviteError::NoLiveSession)
        ));
        assert_eq!(
            started.elapsed(),
            session_runtime::MEMBER_INVITE_DIAL_DEADLINE
        );
        assert!(
            session_runtime::MEMBER_INVITE_DIAL_DEADLINE <= Duration::from_secs(3),
            "a person waits on this dial"
        );
    }
    assert!(
        dials.load(Ordering::SeqCst) >= 1,
        "the member was dialed, so the deadline, not a missing address, ended the wait"
    );
    runtime.shutdown().await.unwrap();
}

/// Report B: once a session with the member is live, "Add friend" waits at
/// most [`session_runtime::MEMBER_INVITE_ASK_DEADLINE`] for the member's
/// device to answer, then hears `TimedOut` (`member_invite_timeout`). The
/// member here completes the handshake and then never reads or answers.
#[tokio::test(start_paused = true)]
async fn a_member_invite_ask_of_a_live_but_silent_member_ends_at_the_ask_deadline() {
    let owner = TestAccount::create("b-invite-ask-owner").await;
    let member = TestAccount::create("b-invite-ask-member").await;
    let (room, _) = join_space(&owner, &member, test_now_ms());
    let network = MemoryNetwork::new();
    let listener = network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let (app, device) = (Arc::clone(&member.app), Arc::clone(&member.device));
    let silent_member = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok(link) = listener.accept().await {
            if let Ok(session) =
                scoped_session_accept(&app, Arc::clone(&link), &device, test_now_ms()).await
            {
                held.push((link, session));
            }
        }
    });
    let runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    settle().await;
    assert!(
        runtime.ensure_session_with(room, member.account_id()).await,
        "the session with the member is live before the ask"
    );
    let started = tokio::time::Instant::now();
    let result = runtime
        .request_member_invite(room, member.account_id())
        .await;
    assert!(matches!(
        result,
        Err(sync::ScopedMemberInviteError::TimedOut)
    ));
    assert_eq!(
        started.elapsed(),
        session_runtime::MEMBER_INVITE_ASK_DEADLINE
    );
    assert!(session_runtime::MEMBER_INVITE_ASK_DEADLINE <= Duration::from_secs(5));
    runtime.shutdown().await.unwrap();
    silent_member.abort();
}
