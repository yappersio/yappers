//! #170: the waker side against a real two-member Space. A typed mention to
//! an asleep member reaches that member's mailbox exactly once inside the
//! coalescing window; an ordinary message in a mentions-only Space reaches
//! nobody. The fixtures are trimmed copies of `roles_tests.rs`' own, per the
//! sibling test modules' habit of copying rather than sharing helpers.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_message_payload::{TextRef, TextRefTarget},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    mailbox::ids::{GrantId, SlotId},
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        SignedPresenceState,
    },
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    space_wake::{
        SpaceWakeLevel, SpaceWakeMailboxRoute, SpaceWakeRegistration, SpaceWakeRegistrationExt,
        SpaceWakeStore,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{
    HubApp, InitialVaultProtector, UnlockedLocalDevice,
    scoped_room::{authoring, governance},
    space_waker::{SpaceWakeDelivery, SpaceWaker},
};

struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            _dir: dir,
            app,
            identity,
            unlocked,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn device_id(&self) -> DeviceId {
        self.device().device_id()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn install_mailbox(&self, password: &str) -> hub_crypto::AccountMnemonic {
        let root = self
            .app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(self.account_id(), hub_crypto::VaultRecordKind::Root),
                &VaultPassword::new(password),
                1,
            )
            .unwrap();
        let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
        let authority = self
            .app
            .current_manifest_authority(self.account_id())
            .unwrap();
        crate::friend_test_support::install_local(
            &self.app,
            &mnemonic,
            self.device(),
            authority.operations(),
        );
        mnemonic
    }
}

fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object id");
        if let Some(object) = from
            .app
            .store()
            .room_scoped_object(object_id)
            .expect("read channel object")
        {
            objects.push(object);
        }
    }
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
}

/// A Space and its `general` channel, owned by `owner`, with `members`
/// admitted and every scope imported both ways. `roles_tests.rs`' fixture,
/// trimmed to one channel.
fn room_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let owner_rooms = owner.app.scoped_rooms();
    let room_id = owner_rooms
        .create_space(owner.device(), "Space", base_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");
    let mut step_ms = base_ms + 20;
    for member in members {
        let member_rooms = member.app.scoped_rooms();
        let ticket = owner_rooms
            .invite(owner.device(), room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_space(owner, member, room_id);
        let request = member_rooms
            .request_join(member.device(), &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member_rooms
            .accept_join(member.device(), &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        owner_rooms
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: acceptance.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 30,
            )
            .expect("grant channel access");
        step_ms += 40;
    }
    // The channel's keys ride the owner's lane (ADR 0055 plan slice S46a).
    let owner_lane = {
        let membership = governance::state(&owner.app, room_id)
            .expect("read the Space")
            .channel_lane_basis(channel_id, owner.account_id())
            .expect("the owner holds channel access");
        authoring::writer_scope(room_id, channel_id, owner.account_id(), membership)
    };
    for member in members {
        import_space(owner, member, room_id);
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        import_scope(owner, member, room_id, owner_lane);
    }
    (room_id, channel_id)
}

fn registration(room_id: RoomId) -> SpaceWakeRegistration {
    SpaceWakeRegistration {
        version: WireVersion::new(),
        room: room_id,
        stores: BoundedVec::new(vec![SpaceWakeStore {
            mailbox: SpaceWakeMailboxRoute {
                store: hub_core::mailbox::ids::StoreId::from_bytes([9; 16]),
                endpoint: [9; 32],
                relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
            },
            grant_id: GrantId::from_bytes([8; 16]),
            slot: SlotId::from_bytes([7; 16]),
        }])
        .unwrap(),
        level: SpaceWakeLevel::MENTIONS,
        channels: BoundedVec::new(Vec::new()).unwrap(),
        revision: 1,
        issued_at_ms: 1_000,
        not_after_ms: 1_000_000,
        ext: SpaceWakeRegistrationExt::default(),
    }
}

/// Authors one message, optionally naming `mention`.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    mention: Option<AccountId>,
    at_ms: u64,
) -> RoomOperationId {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, at_ms)
        .expect("open the author's writer lane");
    let refs = mention.map_or_else(Vec::new, |account| {
        vec![TextRef {
            start: 0,
            end: 7,
            target: hub_core::channel_message_payload::TextRefTarget::Member(account),
        }]
    });
    scoped
        .author_text(
            author.device(),
            room_id,
            channel_id,
            text,
            &refs,
            None,
            None,
            at_ms + 1,
            None,
            None,
        )
        .expect("send a message")
        .operation_id
}

#[tokio::test]
async fn a_mention_wakes_an_asleep_member_once_and_ordinary_messages_do_not() {
    let owner = TestAccount::create("space-waker-owner");
    let member = TestAccount::create("space-waker-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    let registration = registration(room_id);
    owner
        .app
        .store()
        .set_space_wake_registration(
            room_id,
            member.account_id(),
            member.device_id(),
            &registration,
        )
        .unwrap();

    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);

    // An ordinary message in a mentions-only Space wakes nobody.
    let ordinary = send(&owner, room_id, channel_id, "just talking", None, 1_100);
    waker
        .wake_message(
            (room_id, channel_id, ordinary),
            1_101,
            11_101,
            tokio::time::Instant::now(),
        )
        .await;
    assert!(records.lock().unwrap().is_empty());

    // A typed mention wakes the member's own mailbox once.
    let mention = send(
        &owner,
        room_id,
        channel_id,
        "@asleep hi",
        Some(member.account_id()),
        1_200,
    );
    waker
        .wake_message(
            (room_id, channel_id, mention),
            1_201,
            11_201,
            tokio::time::Instant::now(),
        )
        .await;
    let delivered = records.lock().unwrap().clone();
    assert_eq!(delivered.len(), 1);
    assert_eq!(
        delivered[0].entries,
        vec![(GrantId::from_bytes([8; 16]), SlotId::from_bytes([7; 16]))]
    );

    // A second mention inside the thirty-second window adds no wake.
    let again = send(
        &owner,
        room_id,
        channel_id,
        "@asleep again",
        Some(member.account_id()),
        1_300,
    );
    waker
        .wake_message(
            (room_id, channel_id, again),
            1_301,
            11_301,
            tokio::time::Instant::now(),
        )
        .await;
    assert_eq!(records.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn registration_003_signed_online_desktop_keeps_the_sleeping_phone_eligible() {
    let owner = TestAccount::create("TEST Space wake owner");
    let desktop = TestAccount::create("TEST Space wake desktop");
    let (room_id, channel_id) = room_with_members(&owner, &[&desktop], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    let phone = DeviceId::from_bytes([0x5b; 32]);
    let mobile = registration(room_id);
    let mut desktop_registration = mobile.clone();
    desktop_registration.stores = BoundedVec::new(vec![SpaceWakeStore {
        slot: SlotId::from_bytes([6; 16]),
        ..mobile.stores.as_slice()[0].clone()
    }])
    .unwrap();
    for (device, row) in [(phone, mobile), (desktop.device_id(), desktop_registration)] {
        owner
            .app
            .store()
            .set_space_wake_registration(room_id, desktop.account_id(), device, &row)
            .unwrap();
    }
    let online = desktop
        .device()
        .sign_presence_state(PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id: desktop.account_id(),
            device_id: desktop.device_id(),
            device_generation: desktop.device().generation(),
            incarnation: PresenceIncarnation::from_bytes([7; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: 1_200,
            ext: PresenceStateExt::default(),
        })
        .unwrap();
    owner
        .app
        .scoped_room_runtime
        .space_presence()
        .admit_validated(room_id, vec![online], 1_200);
    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);
    let mention = send(
        &owner,
        room_id,
        channel_id,
        "@desktop hi",
        Some(desktop.account_id()),
        1_201,
    );
    waker
        .wake_message(
            (room_id, channel_id, mention),
            1_202,
            11_202,
            tokio::time::Instant::now(),
        )
        .await;
    let delivered = records.lock().unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(
        delivered[0].entries,
        vec![(GrantId::from_bytes([8; 16]), SlotId::from_bytes([7; 16]))]
    );
}

#[tokio::test]
async fn registration_003_prepared_space_wake_grant_dirties_only_the_sleeping_phone() {
    check_mailbox_routes(None).await;
}

#[tokio::test(start_paused = true)]
async fn fxb_accepted_unregistered_phone_still_reaches_its_working_mailbox() {
    check_mailbox_routes(Some(false)).await;
}

#[tokio::test(start_paused = true)]
async fn fxb_partially_accepted_frame_still_reaches_the_other_mailbox() {
    check_mailbox_routes(Some(true)).await;
}

// The optional first mailbox has the grant but no push registration for the
// phone. In the mixed case it can wake the other slot in the very same frame.
async fn check_mailbox_routes(mixed: Option<bool>) {
    use crate::push_registration::{
        SpaceWakeAction, SpaceWakeInput, SpaceWakeSettings, SpaceWakeWaker, plan,
    };
    use hub_core::{
        codec::encode_canonical_body,
        mailbox::{
            ops::FrameKind,
            replies::{ControlState, PushState},
            requests::{Auth, AuthRole, ControlMutation, GrantBatch, PushSet, SpaceWake},
        },
        push::{
            PushGatewayKeyId, PushWakeClass, SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES,
            SealedPushRegistration,
        },
        space_wake::SpaceWakeRegisteredState,
    };
    use hub_mailbox_store::{ClockSample, RequestContext, Store, StoreConfig};
    use hub_store::mailbox::{control::SpaceWakeGrantRequest, test_support::owner_service};

    let owner = TestAccount::create("wake sender");
    let phone = TestAccount::create("sleeping phone");
    let mnemonic = phone.install_mailbox("sleeping phone");
    let (room, channel) = room_with_members(&owner, &[&phone], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room]));
    let account = phone.account_id();
    let (routes, secret) = phone
        .app
        .scoped_rooms()
        .space_wake_mailboxes(account, phone.device())
        .unwrap();
    let route = &routes[0];
    let authority = owner
        .app
        .current_manifest_authority(owner.account_id())
        .unwrap();
    let endpoint = authority.manifest().id_body.active_devices.as_slice()[0].iroh_endpoint_id;
    let target = SpaceWakeWaker {
        endpoint,
        account: owner.account_id(),
        device: owner.device_id(),
        generation: owner.device().generation(),
        available_since_ms: 1_200,
        encryption_key: owner.device().encryption_key().public_key(),
        mirror: true,
    };
    let planned = plan(
        &hub_store::SpaceWakeMemberRecord {
            route: [7; 8],
            ..Default::default()
        },
        &SpaceWakeInput {
            room,
            membership: true,
            mailboxes: &routes[..1],
            wakers: &[target],
            settings: SpaceWakeSettings {
                enabled: true,
                level: SpaceWakeLevel::MENTIONS,
                channels: Vec::new(),
            },
            lost_standing: &[],
            observed_absences: &[],
            now_ms: 1_200,
            grant_id: &|store, allocation, waker| {
                secret
                    .space_wake_grant_id(store, allocation, room, waker, phone.device_id())
                    .ok()
            },
        },
    );
    let registration = planned
        .actions
        .iter()
        .find_map(|action| match action {
            SpaceWakeAction::Register { registration, .. } => Some(registration),
            _ => None,
        })
        .unwrap();
    let mail = phone.app.store().mailbox();
    let prepared = mail
        .prepare_space_wake_grant(
            phone.device(),
            account,
            &SpaceWakeGrantRequest {
                store: route.store,
                room,
                waker: endpoint,
                member_device: phone.device_id(),
                active: true,
                wakes_per_hour: 30,
                not_after_ms: registration.not_after_ms,
                renew_before_ms: 1_200,
                revision: 1,
            },
        )
        .unwrap();
    let sealed = hub_crypto::space_wake::seal_space_wake_registration(
        target.encryption_key,
        room,
        phone.device_id(),
        target.device,
        registration,
        phone.device(),
        &mut hub_crypto::OsEntropy,
    )
    .unwrap();
    let answer = owner.app.scoped_rooms().answer_space_wake_register(
        owner.device(),
        room,
        account,
        (phone.device_id(), phone.device().generation()),
        registration.revision,
        &sealed,
        1_200,
    );
    assert_eq!(answer.state, SpaceWakeRegisteredState::STORED);

    let directory = tempfile::tempdir().unwrap();
    let service = owner_service().public_key();
    let mut config = StoreConfig::reference(route.store, service, service);
    config.cache_bytes = 8 * 1024 * 1024;
    config.capacity_probe = Some(Arc::new(|_| Ok(64 * 1024 * 1024 * 1024)));
    let clock = |ms| ClockSample {
        wall_ms: ms,
        monotonic_ms: ms,
    };
    let store = Store::open(
        directory.path().join("messages.redb"),
        directory.path().join("admission.redb"),
        config.clone(),
        clock(1_200),
        [9; 16],
    )
    .unwrap();
    let signer = phone
        .device()
        .derive_mailbox_slot(route.store, route.allocation)
        .unwrap();
    let context = RequestContext {
        exporter: [10; 32],
        request_id: [11; 16],
        remote_endpoint: [12; 32],
    };
    // Enroll another push-capable slot in the same allocation. A broad
    // wake or a wake sent only to that slot must fail this test.
    let desktop = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let desktop_signer = desktop
        .derive_mailbox_slot(route.store, route.allocation)
        .unwrap();
    let desktop_slot =
        hub_crypto::mailbox::slot_id(desktop_signer.public_key(), route.store).unwrap();
    let mut roster = mail
        .store_control(account, route.store)
        .unwrap()
        .unwrap()
        .roster
        .decode()
        .unwrap();
    let mut slots = roster.slots.as_slice().to_vec();
    slots.push(
        hub_core::codec::CanonicalBytes::from_value(&hub_core::mailbox::provisioning::RosterSlot {
            slot: desktop_slot,
            slot_key: desktop_signer.public_key().into_bytes(),
            pending: false,
            activation_rule: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    slots.sort_by_key(|slot| slot.decode().unwrap().slot);
    roster.slots = BoundedVec::new(slots).unwrap();
    roster.revision += 1;
    let signed = mnemonic
        .derive_mailbox_root(route.store)
        .unwrap()
        .recovery_signing()
        .sign_root_slot_roster(service, roster)
        .unwrap();
    let mut allocate = ControlMutation {
        roster: hub_core::codec::CanonicalBytes::from_value(&signed).unwrap(),
        actor_slot: route.slot,
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    allocate.signature = signer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::ALLOCATE.code(),
            &allocate.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert_eq!(
        store
            .allocate(&context, &allocate, clock(1_200))
            .unwrap()
            .into_outcome()
            .state,
        ControlState::APPLIED
    );
    let register = |store: &Store,
                    slot,
                    key: &hub_crypto::mailbox::MailboxSigningKey,
                    tag,
                    enable_push: bool| {
        let context = RequestContext {
            request_id: [tag; 16],
            remote_endpoint: [tag; 32],
            exporter: [tag; 32],
        };
        let mut auth = Auth {
            role: AuthRole::SLOT,
            allocation: route.allocation,
            slot,
            activation: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        auth.signature = key
            .sign_command(
                &context.exporter,
                &context.request_id,
                FrameKind::AUTH.code(),
                &auth.unsigned_bytes().unwrap(),
            )
            .unwrap();
        let (actor, _) = store.authenticate(&context, &auth, clock(1_200)).unwrap();
        let provider = SealedPushRegistration {
            version: WireVersion::new(),
            gateway_key_id: PushGatewayKeyId([tag; 8]),
            hpke_enc: [tag; 32],
            ciphertext: BoundedBytes::new(vec![tag; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES])
                .unwrap(),
            ext: Default::default(),
        };
        let push = PushSet {
            decision_version: 1,
            registration: Some(
                BoundedBytes::new(encode_canonical_body(&provider).unwrap()).unwrap(),
            ),
            ext: Default::default(),
        };
        if enable_push {
            assert_eq!(
                store
                    .push_set(clock(1_200), &actor, &context, &push)
                    .unwrap()
                    .into_outcome()
                    .state,
                PushState::ACCEPTED
            );
        }
        (actor, provider, context)
    };
    let _desktop = register(&store, desktop_slot, &desktop_signer, 14, true);
    let (actor, provider, mut wake_context) = register(&store, route.slot, &signer, 13, true);
    let batch = GrantBatch {
        grants: BoundedVec::new(vec![prepared.update]).unwrap(),
        ext: Default::default(),
    };
    let result = store
        .grant_batch(&actor, &wake_context, &batch, clock(1_200))
        .unwrap()
        .into_outcome();
    assert_eq!(
        result.results.as_slice()[0].decode().unwrap().state,
        hub_core::mailbox::inbox::GrantResultState::APPLIED
    );

    // Two independent databases with the same signed allocation fixture at
    // distinct endpoints. Only the second stores the phone's PUSH_SET.
    let working = &registration.stores.as_slice()[0];
    let mut other = working.clone();
    other.mailbox.endpoint = [42; 32];
    let first = mixed.map(|partial| {
        use hub_core::codec::CanonicalBytes;
        use hub_core::mailbox::{
            allocation_binding::{AllocationBindingExtensions, grant_id},
            grants::{GrantKind, GrantState, GrantUpdate, WakeGrant},
        };
        let first = Store::open(
            directory.path().join("first.redb"),
            directory.path().join("first-admission.redb"),
            config,
            clock(1_200),
            [8; 16],
        )
        .unwrap();
        assert_eq!(
            first
                .allocate(&context, &allocate, clock(1_200))
                .unwrap()
                .into_outcome()
                .state,
            ControlState::APPLIED
        );
        let (actor, _, ctx) = register(&first, route.slot, &signer, 13, false);
        let applied = first
            .grant_batch(&actor, &ctx, &batch, clock(1_200))
            .unwrap()
            .into_outcome();
        assert_eq!(
            applied.results.as_slice()[0].decode().unwrap().state,
            hub_core::mailbox::inbox::GrantResultState::APPLIED
        );
        let mut both = registration.clone();
        both.stores = BoundedVec::new(vec![other.clone(), working.clone()]).unwrap();
        both.revision += 1;
        owner
            .app
            .store()
            .set_space_wake_registration(room, account, phone.device_id(), &both)
            .unwrap();
        if partial {
            let (actor, _, ctx) = register(&first, desktop_slot, &desktop_signer, 14, true);
            let tag = [17; 32];
            let id = grant_id(route.allocation, &tag).unwrap();
            let grant = WakeGrant {
                id,
                slot: desktop_slot,
                waker_endpoint: endpoint.into_bytes(),
                revision: 1,
                wakes_per_hour: 30,
                not_after_ms: registration.not_after_ms,
                state: GrantState::ACTIVE,
                ext: Default::default(),
            };
            let update = GrantUpdate {
                kind: GrantKind::WAKE,
                id,
                payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                ext: AllocationBindingExtensions::new(tag),
            };
            let grants = GrantBatch {
                grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                    .unwrap(),
                ext: Default::default(),
            };
            let applied = first
                .grant_batch(&actor, &ctx, &grants, clock(1_200))
                .unwrap()
                .into_outcome();
            assert_eq!(
                applied.results.as_slice()[0].decode().unwrap().state,
                hub_core::mailbox::inbox::GrantResultState::APPLIED
            );
            both.stores = BoundedVec::new(vec![SpaceWakeStore {
                slot: desktop_slot,
                grant_id: id,
                ..other.clone()
            }])
            .unwrap();
            owner
                .app
                .store()
                .set_space_wake_registration(room, account, desktop.device_id(), &both)
                .unwrap();
        }
        first
    });
    let (delivery, records) = SpaceWakeDelivery::delayed([(
        working.mailbox.endpoint,
        std::time::Duration::from_millis(25),
    )]);
    let (device, _) = owner
        .unlocked
        .duplicate_vault_session()
        .unwrap()
        .into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);
    let mention = send(&owner, room, channel, "@asleep hi", Some(account), 1_300);
    waker
        .wake_message(
            (room, channel, mention),
            1_301,
            11_301,
            tokio::time::Instant::now(),
        )
        .await;
    let delivered = records.lock().unwrap();
    wake_context.remote_endpoint = endpoint.into_bytes();
    for record in delivered.iter() {
        assert_eq!(record.store, route.store);
        let mailbox = if record.endpoint == working.mailbox.endpoint {
            assert_eq!(record.entries.len(), 1);
            &store
        } else {
            assert_eq!(record.endpoint, other.mailbox.endpoint);
            assert_eq!(record.entries.len(), 1 + usize::from(mixed == Some(true)));
            first.as_ref().unwrap()
        };
        let request = SpaceWake {
            entries: BoundedVec::new(record.entries.clone()).unwrap(),
            ext: Default::default(),
        };
        assert_eq!(
            mailbox
                .space_wake(clock(11_301), &wake_context, &request)
                .unwrap()
                .into_outcome()
                .state,
            PushState::ACCEPTED
        );
    }
    if let Some(first) = first {
        assert_eq!(delivered[0].endpoint, other.mailbox.endpoint);
        let wakes = first.take_wakes(clock(14_301)).unwrap().into_outcome();
        assert_eq!(wakes.len(), usize::from(mixed == Some(true)));
        assert!(
            wakes
                .iter()
                .all(|wake| wake.wake().registration != provider)
        );
    }
    assert_eq!(
        delivered.len(),
        1 + usize::from(mixed.is_some()),
        "missing fallback"
    );
    let wakes = store.take_wakes(clock(14_301)).unwrap().into_outcome();
    assert_eq!(
        wakes.len(),
        1,
        "ACCEPTED must actually dirty the sleeping phone"
    );
    assert_eq!(wakes[0].wake().registration, provider);
    assert_eq!(wakes[0].wake().class, PushWakeClass::MESSAGE);
}

/// Push review (multi-device): eligibility was decided per account and then every registered
/// device of it was woken, so one phone's choice woke a second phone that muted the channel.
/// Each device's registration answers for itself (#69).
#[tokio::test]
async fn a_device_that_muted_the_channel_is_not_woken_by_its_siblings_registration() {
    check_one_muted_phone(SpaceWakeLevel::MENTIONS, true).await;
}

#[tokio::test]
async fn fxb_an_ordinary_post_wakes_only_the_unmuted_all_phone() {
    check_one_muted_phone(SpaceWakeLevel::ALL, false).await;
}

async fn check_one_muted_phone(level: SpaceWakeLevel, direct: bool) {
    let owner = TestAccount::create("space-waker-two-phones-owner");
    let member = TestAccount::create("space-waker-two-phones-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    let mut muted = registration(room_id);
    muted.level = level;
    owner
        .app
        .store()
        .set_space_wake_registration(room_id, member.account_id(), member.device_id(), &muted)
        .unwrap();
    muted.stores = BoundedVec::new(vec![SpaceWakeStore {
        slot: SlotId::from_bytes([6; 16]),
        ..muted.stores.as_slice()[0].clone()
    }])
    .unwrap();
    muted.channels = BoundedVec::new(vec![hub_core::space_wake::SpaceWakeChannel {
        channel: channel_id,
        state: hub_core::space_wake::SpaceWakeChannelState::MUTED,
    }])
    .unwrap();
    owner
        .app
        .store()
        .set_space_wake_registration(
            room_id,
            member.account_id(),
            hub_core::ids::DeviceId::from_bytes([0x5a; 32]),
            &muted,
        )
        .unwrap();
    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);
    let post = send(
        &owner,
        room_id,
        channel_id,
        if direct {
            "@asleep hi"
        } else {
            "ordinary post"
        },
        direct.then(|| member.account_id()),
        1_200,
    );
    waker
        .wake_message(
            (room_id, channel_id, post),
            1_201,
            11_201,
            tokio::time::Instant::now(),
        )
        .await;
    let delivered = records.lock().unwrap().clone();
    assert_eq!(delivered.len(), 1);
    assert_eq!(
        delivered[0].entries,
        vec![(GrantId::from_bytes([8; 16]), SlotId::from_bytes([7; 16]))],
        "only the phone that did not mute the channel"
    );
}

/// Authors one message naming `role_id` in `text`.
fn send_role(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    role_id: RoomOperationId,
    at_ms: u64,
) -> RoomOperationId {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, at_ms)
        .expect("open the author's writer lane");
    let refs = vec![TextRef {
        start: 0,
        end: text.len(),
        target: TextRefTarget::Role(role_id),
    }];
    scoped
        .author_text(
            author.device(),
            room_id,
            channel_id,
            text,
            &refs,
            None,
            None,
            at_ms + 1,
            None,
            None,
        )
        .expect("send a role mention")
        .operation_id
}

/// Review scoped-room-rest: a role assigned after the waker index was built
/// still receives the mention; the role change drops the cached index.
#[tokio::test]
async fn a_role_assigned_after_the_index_was_built_receives_its_mention() {
    let owner = TestAccount::create("space-waker-roles-owner");
    let member = TestAccount::create("space-waker-roles-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    owner
        .app
        .store()
        .set_space_wake_registration(
            room_id,
            member.account_id(),
            member.device_id(),
            &registration(room_id),
        )
        .unwrap();
    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);

    // The first ordinary message builds the index while the member has no
    // roles.
    let ordinary = send(&owner, room_id, channel_id, "just talking", None, 1_100);
    waker
        .wake_message(
            (room_id, channel_id, ordinary),
            1_101,
            11_101,
            tokio::time::Instant::now(),
        )
        .await;
    assert!(records.lock().unwrap().is_empty());

    let role = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Crew",
            hub_core::room_permissions::RoomPermissions::VIEW_CHANNEL,
            crate::scoped_room::ScopedRoleLook::default(),
            1_200,
        )
        .expect("define the role");
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room_id, role, member.account_id(), 1_210)
        .expect("assign the role");

    let mention = send_role(&owner, room_id, channel_id, "@Crew", role, 1_300);
    waker
        .wake_message(
            (room_id, channel_id, mention),
            1_301,
            11_301,
            tokio::time::Instant::now(),
        )
        .await;
    assert_eq!(
        records.lock().unwrap().len(),
        1,
        "a role assigned after the index was built still wakes its holder"
    );
}

/// Review scoped-room-rest: an ordinary message with no reference and no
/// `ALL` registration checks no channel reader set; the waker's work grows
/// with the message's targets, not with the member count.
#[tokio::test]
async fn an_ordinary_message_builds_no_channel_reader_set() {
    let owner = TestAccount::create("space-waker-cost-owner");
    let member = TestAccount::create("space-waker-cost-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    owner
        .app
        .store()
        .set_space_wake_registration(
            room_id,
            member.account_id(),
            member.device_id(),
            &registration(room_id),
        )
        .unwrap();
    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);
    hub_room::GovernanceState::take_channel_reader_calls_for_test();

    let ordinary = send(&owner, room_id, channel_id, "just talking", None, 1_100);
    waker
        .wake_message(
            (room_id, channel_id, ordinary),
            1_101,
            11_101,
            tokio::time::Instant::now(),
        )
        .await;
    assert!(records.lock().unwrap().is_empty());
    assert_eq!(
        hub_room::GovernanceState::take_channel_reader_calls_for_test(),
        0,
        "the waker materialised the channel's readers for an untargeted message"
    );
}

/// S10: an expired registration is not a target and is pruned from the store.
#[tokio::test]
async fn an_expired_registration_is_skipped_and_pruned() {
    let owner = TestAccount::create("space-waker-expired-owner");
    let member = TestAccount::create("space-waker-expired-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    let mut expired = registration(room_id);
    expired.not_after_ms = 1_500;
    owner
        .app
        .store()
        .set_space_wake_registration(room_id, member.account_id(), member.device_id(), &expired)
        .unwrap();
    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);
    let mention = send(
        &owner,
        room_id,
        channel_id,
        "@asleep hi",
        Some(member.account_id()),
        2_000,
    );
    waker
        .wake_message(
            (room_id, channel_id, mention),
            2_001,
            12_001,
            tokio::time::Instant::now(),
        )
        .await;
    assert!(records.lock().unwrap().is_empty());
    assert_eq!(
        owner
            .app
            .store()
            .space_wake_registration(room_id, member.account_id(), member.device_id())
            .unwrap(),
        None
    );
}

/// Item 8: a registration level this build does not know acts as MENTIONS;
/// an unknown channel override is ignored, so level ALL still applies.
#[tokio::test]
async fn unknown_levels_and_overrides_keep_their_safety_meaning() {
    use hub_core::space_wake::{SpaceWakeChannel, SpaceWakeChannelState};

    let owner = TestAccount::create("space-waker-unknown-owner");
    let member = TestAccount::create("space-waker-unknown-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    let (delivery, records) = SpaceWakeDelivery::recording();
    let session = owner.unlocked.duplicate_vault_session().unwrap();
    let (device, _endpoint) = session.into_parts();
    let mut waker = SpaceWaker::new(Arc::clone(&owner.app), Arc::new(device), delivery);

    let mut all = registration(room_id);
    all.level = SpaceWakeLevel::ALL;
    all.channels = BoundedVec::new(vec![SpaceWakeChannel {
        channel: channel_id,
        state: SpaceWakeChannelState(9),
    }])
    .unwrap();
    all.revision = 1;
    owner
        .app
        .store()
        .set_space_wake_registration(room_id, member.account_id(), member.device_id(), &all)
        .unwrap();
    let ordinary = send(&owner, room_id, channel_id, "all level", None, 1_100);
    waker
        .wake_message(
            (room_id, channel_id, ordinary),
            1_101,
            11_101,
            tokio::time::Instant::now(),
        )
        .await;
    assert_eq!(records.lock().unwrap().len(), 1, "level ALL still wakes");

    // An unknown level is mentions-only: an ordinary message no longer wakes.
    let (other_room, other_channel) = room_with_members(&owner, &[&member], 2_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([other_room]));
    let mut unknown = registration(other_room);
    unknown.level = SpaceWakeLevel(9);
    unknown.revision = 1;
    owner
        .app
        .store()
        .set_space_wake_registration(
            other_room,
            member.account_id(),
            member.device_id(),
            &unknown,
        )
        .unwrap();
    let before = records.lock().unwrap().len();
    let ordinary = send(&owner, other_room, other_channel, "nothing", None, 2_100);
    waker
        .wake_message(
            (other_room, other_channel, ordinary),
            2_101,
            12_101,
            tokio::time::Instant::now(),
        )
        .await;
    assert_eq!(records.lock().unwrap().len(), before);
}

/// Item 1: a plain member's raw presence hint (fields 4 and 6) with the
/// lowest device id never becomes a waker; only an account that passes
/// `grants_mirror` with a manifest device does.
#[tokio::test]
async fn a_plain_member_announcing_mirror_and_waker_hints_with_a_low_device_id_is_ignored() {
    let owner = TestAccount::create("space-waker-hint-owner");
    let member = TestAccount::create("space-waker-hint-member");
    let (room_id, _channel) = room_with_members(&owner, &[&member], 1_000);
    let now = 2_000;
    let hint = |account_id: AccountId, device_id: DeviceId| SignedPresenceState {
        version: WireVersion::new(),
        unsigned: PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id,
            device_id,
            device_generation: 1,
            incarnation: PresenceIncarnation::from_bytes([7; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: now,
            ext: PresenceStateExt {
                mirror: Some(()),
                waker: Some(()),
                ..PresenceStateExt::default()
            },
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    };
    owner
        .app
        .scoped_room_runtime
        .space_presence()
        .admit_validated(
            room_id,
            vec![
                hint(member.account_id(), DeviceId::from_bytes([1; 32])),
                hint(owner.account_id(), owner.device_id()),
            ],
            now,
        );
    let rooms = owner.app.scoped_rooms();
    assert!(!rooms.space_wake_active_waker(room_id, DeviceId::from_bytes([1; 32]), now));
    assert!(rooms.space_wake_active_waker(room_id, owner.device_id(), now));
    // Only the local device is left standing, and a member never registers
    // with itself.
    assert!(
        rooms
            .space_wake_wakers(room_id, owner.device_id(), now)
            .unwrap()
            .is_empty()
    );
}

/// M10: an explicit All choice for one channel must not turn every unconfigured channel into
/// All; those keep the mentions-only default.
#[tokio::test]
async fn a_single_all_channel_stays_a_channel_override() {
    use hub_core::sibling_wake::WakeChannel;

    let owner = TestAccount::create("space-wake-all-channel");
    let room_id = RoomId::from_bytes([3; 32]);
    let all_channel = RoomChannelId::from_bytes([4; 32]);
    let muted_channel = RoomChannelId::from_bytes([5; 32]);
    owner
        .app
        .set_sibling_wake_interests(
            owner.account_id(),
            true,
            vec![
                WakeChannel {
                    room: room_id,
                    channel: all_channel,
                    all: true,
                },
                WakeChannel {
                    room: room_id,
                    channel: muted_channel,
                    all: false,
                },
            ],
            Vec::new(),
        )
        .unwrap();
    let settings = owner
        .app
        .scoped_rooms()
        .space_wake_settings(owner.account_id(), room_id)
        .unwrap();
    assert_eq!(settings.level, SpaceWakeLevel::MENTIONS);
    assert_eq!(
        settings
            .channels
            .iter()
            .find(|choice| choice.channel == all_channel)
            .map(|choice| choice.all),
        Some(true)
    );
    assert_eq!(
        settings
            .channels
            .iter()
            .find(|choice| choice.channel == muted_channel)
            .map(|choice| choice.all),
        Some(false)
    );
}

/// Push review: a Space set to "All" used to reach the waker as per-channel ALL entries under
/// a mentions level, so a channel the expansion missed (new, unlisted, past the bound, or a
/// failed lookup -- here the room is unknown, so the lookup finds none) silently woke for
/// mentions only. The Space is registered at level ALL, its channel mutes the only overrides.
#[tokio::test]
async fn a_space_set_to_all_registers_its_level_with_mutes_as_overrides() {
    use hub_core::sibling_wake::WakeChannel;

    let owner = TestAccount::create("space-wake-all-space");
    let room_id = RoomId::from_bytes([3; 32]);
    let muted_channel = RoomChannelId::from_bytes([5; 32]);
    std::sync::Arc::clone(&owner.app)
        .set_sibling_wake_space_interests(
            owner.account_id(),
            true,
            vec![room_id],
            vec![WakeChannel {
                room: room_id,
                channel: muted_channel,
                all: false,
            }],
            Vec::new(),
        )
        .expect("the local policy is accepted before room metadata arrives");
    let settings = owner
        .app
        .scoped_rooms()
        .space_wake_settings(owner.account_id(), room_id)
        .unwrap();
    assert_eq!(settings.level, SpaceWakeLevel::ALL);
    assert_eq!(settings.channels.len(), 1);
    assert_eq!(settings.channels[0].channel, muted_channel);
    assert!(!settings.channels[0].all);
    // Another Space keeps the mentions-only default.
    let other = owner
        .app
        .scoped_rooms()
        .space_wake_settings(owner.account_id(), RoomId::from_bytes([9; 32]))
        .unwrap();
    assert_eq!(other.level, SpaceWakeLevel::MENTIONS);
}

#[tokio::test]
async fn registration_003_rejected_account_cannot_change_the_all_snapshot() {
    use hub_core::sibling_wake::WakeChannel;

    let owner = TestAccount::create("TEST Space wake policy owner");
    let room_id = RoomId::from_bytes([3; 32]);
    let muted_channel = RoomChannelId::from_bytes([5; 32]);
    let rooms = owner.app.scoped_rooms();
    assert!(
        rooms
            .space_wake_settings(owner.account_id(), room_id)
            .is_none()
    );
    assert_eq!(
        rooms.space_wake_member_membership(room_id, owner.account_id()),
        None
    );
    assert_eq!(
        rooms.space_wake_waker_permitted(room_id, owner.account_id()),
        None
    );
    owner
        .app
        .set_sibling_wake_space_interests(
            owner.account_id(),
            true,
            vec![room_id],
            vec![WakeChannel {
                room: room_id,
                channel: muted_channel,
                all: false,
            }],
            Vec::new(),
        )
        .expect("the local policy is accepted before room metadata arrives");
    let before = rooms
        .space_wake_settings(owner.account_id(), room_id)
        .unwrap();
    assert_eq!(before.level, SpaceWakeLevel::ALL);
    assert_eq!(
        owner.app.set_sibling_wake_space_interests(
            AccountId::from_bytes([0x5f; 32]),
            false,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
        Err("wake_account_mismatch"),
    );
    assert_eq!(
        rooms.space_wake_settings(owner.account_id(), room_id),
        Some(before)
    );
}

#[tokio::test]
async fn registration_003_sibling_frame_overflow_keeps_the_full_local_policy() {
    use hub_core::sibling_wake::MAX_WAKE_MUTED_SPACES;

    let owner = TestAccount::create("TEST sibling wake mute overflow");
    let account = owner.account_id();
    let room = |index: usize| {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
        RoomId::from_bytes(bytes)
    };
    let muted: Vec<_> = (1..=MAX_WAKE_MUTED_SPACES + 1).map(room).collect();
    let omitted = room(MAX_WAKE_MUTED_SPACES + 1);
    let all_room = room(MAX_WAKE_MUTED_SPACES + 2);
    owner
        .app
        .set_sibling_wake_space_interests(account, true, vec![all_room], Vec::new(), muted)
        .expect("the local policy is accepted before room metadata arrives");
    assert!(!owner.app.sibling_wake.local(account).unwrap().enabled);
    let rooms = owner.app.scoped_rooms();
    assert!(!rooms.space_wake_settings(account, omitted).unwrap().enabled);
    let preserved = rooms.space_wake_settings(account, all_room).unwrap();
    assert!(preserved.enabled);
    assert_eq!(preserved.level, SpaceWakeLevel::ALL);
}

#[tokio::test]
async fn registration_003_cold_presence_and_unseen_membership_remain_unknown() {
    let owner = TestAccount::create("TEST Space wake waker");
    let member = TestAccount::create("TEST Space wake member");
    let (room_id, _) = room_with_members(&owner, &[&member], 1_000);
    let rooms = member.app.scoped_rooms();
    assert_eq!(
        rooms.space_wake_member_membership(room_id, member.account_id()),
        Some(true)
    );
    assert_eq!(
        rooms.space_wake_member_membership(room_id, AccountId::from_bytes([0x5c; 32])),
        None
    );
    assert!(
        rooms
            .space_wake_wakers(room_id, member.device_id(), 1_200)
            .is_none()
    );
    let signed_waker = owner
        .device()
        .sign_presence_state(PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id: owner.account_id(),
            device_id: owner.device_id(),
            device_generation: owner.device().generation(),
            incarnation: PresenceIncarnation::from_bytes([7; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: 1_200,
            ext: PresenceStateExt {
                waker: Some(()),
                ..PresenceStateExt::default()
            },
        })
        .unwrap();
    member
        .app
        .scoped_room_runtime
        .space_presence()
        .admit_validated(room_id, vec![signed_waker], 1_200);
    let wakers = rooms
        .space_wake_wakers(room_id, member.device_id(), 1_200)
        .unwrap();
    assert_eq!(wakers.len(), 1);
    assert_eq!(wakers[0].device, owner.device_id());
    rooms.leave_space(member.device(), room_id, 1_300).unwrap();
    assert_eq!(
        rooms.space_wake_member_membership(room_id, member.account_id()),
        Some(false)
    );
}

/// M2/M9: the waker's answer carries the revision it holds, so a stale
/// registration re-bases above it instead of being counted as stored, and a
/// clear at a newer revision removes the row.
#[tokio::test]
async fn a_stale_registration_answers_the_held_revision_and_a_newer_clear_removes_it() {
    use hub_core::space_wake::SpaceWakeRegisteredState;
    use hub_crypto::OsEntropy;

    let owner = TestAccount::create("space-waker-stale-owner");
    let member = TestAccount::create("space-waker-stale-member");
    let (room_id, _channel) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_waker_spaces(BTreeSet::from([room_id]));
    let deliver_answer = |registration: &SpaceWakeRegistration, sealed| {
        owner.app.scoped_rooms().answer_space_wake_register(
            owner.device(),
            room_id,
            member.account_id(),
            (member.device_id(), member.device().generation()),
            registration.revision,
            &sealed,
            2_000,
        )
    };

    let mut current = registration(room_id);
    current.revision = 2;
    let sealed = hub_crypto::space_wake::seal_space_wake_registration(
        owner.device().encryption_key().public_key(),
        room_id,
        member.device_id(),
        owner.device_id(),
        &current,
        member.device(),
        &mut OsEntropy,
    )
    .unwrap();
    let stored = deliver_answer(&current, sealed);
    assert_eq!(stored.state, SpaceWakeRegisteredState::STORED);
    assert_eq!(stored.current, 2);

    let mut stale = registration(room_id);
    stale.revision = 1;
    let sealed = hub_crypto::space_wake::seal_space_wake_registration(
        owner.device().encryption_key().public_key(),
        room_id,
        member.device_id(),
        owner.device_id(),
        &stale,
        member.device(),
        &mut OsEntropy,
    )
    .unwrap();
    let answer = deliver_answer(&stale, sealed);
    assert_eq!(answer.state, SpaceWakeRegisteredState::STALE);
    assert_eq!(answer.current, 2);

    let mut clear = registration(room_id);
    clear.revision = 3;
    clear.stores = BoundedVec::new(Vec::new()).unwrap();
    clear.channels = BoundedVec::new(Vec::new()).unwrap();
    clear.not_after_ms = 0;
    let sealed = hub_crypto::space_wake::seal_space_wake_registration(
        owner.device().encryption_key().public_key(),
        room_id,
        member.device_id(),
        owner.device_id(),
        &clear,
        member.device(),
        &mut OsEntropy,
    )
    .unwrap();
    assert_eq!(
        deliver_answer(&clear, sealed).state,
        SpaceWakeRegisteredState::STORED
    );
    assert_eq!(
        owner
            .app
            .store()
            .space_wake_registration(room_id, member.account_id(), member.device_id())
            .unwrap(),
        None
    );
    let send = |registration: &SpaceWakeRegistration| {
        let sealed = hub_crypto::space_wake::seal_space_wake_registration(
            owner.device().encryption_key().public_key(),
            room_id,
            member.device_id(),
            owner.device_id(),
            registration,
            member.device(),
            &mut OsEntropy,
        )
        .unwrap();
        deliver_answer(registration, sealed)
    };
    current.revision = 3;
    assert_eq!(send(&current).state, SpaceWakeRegisteredState::STALE);
    current.revision = 4;
    assert_eq!(send(&current).state, SpaceWakeRegisteredState::STORED);
}

#[tokio::test]
async fn registration_003_review_pending_rejoin_defers_old_leave() {
    use hub_core::{
        codec::encode_canonical_body,
        domain::{
            AccountOperationBody, AccountOperationPayload, OperationCausalParents,
            SpaceDirectoryJoined,
        },
        governance::{
            DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id,
        },
        wire::{AccountOperationKind, DeviceOperationKind},
    };
    use hub_store::SourceSelector;

    let owner = TestAccount::create("TEST pending rejoin owner");
    let member = TestAccount::create("TEST pending rejoin member");
    let (room, _) = room_with_members(&owner, &[&member], 1_000);
    let rooms = member.app.scoped_rooms();
    let account = member.account_id();
    let old = governance::state(&member.app, room)
        .unwrap()
        .membership(account)
        .unwrap();
    rooms
        .record_space_left(member.device(), room, old, 1_200)
        .unwrap();
    assert_eq!(
        rooms.space_wake_member_membership(room, account),
        Some(false),
        "the sibling departure wins even while local governance shows a member"
    );
    rooms.leave_space(member.device(), room, 1_300).unwrap();
    assert_eq!(
        rooms.space_wake_member_membership(room, account),
        Some(false)
    );

    let authority = member.app.current_manifest_authority(account).unwrap();
    let descriptor = crate::sync::AccountDocumentDescriptor::account_core(account).unwrap();
    let selector = SourceSelector {
        account_id: account,
        device_id: member.device_id(),
        device_generation: member.device().generation(),
    };
    let head = member.app.store().local_sources().head(selector).unwrap();
    let membership_operation_id = RoomOperationId::from_bytes([71; 32]);
    let joined = SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: room,
        membership_operation_id,
        bootstrap: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::SPACE_DIRECTORY_JOINED,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(&joined).unwrap()).unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: member.device_id(),
        author_device_generation: member.device().generation(),
        author_manifest_id: authority.manifest().manifest_id,
        source_seq: head.map_or(1, |head| head.source_seq + 1),
        previous_operation_id: head.map(|head| head.operation_id),
        created_at_ms: 1_400,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let signed = member
        .device()
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    member
        .app
        .local_documents()
        .publish_at_governance_frontier(
            &signed,
            head,
            authority.manifest().id_body.governance_heads.as_slice(),
            descriptor,
            crate::sync::DocumentActor::new(member.device_id(), member.device().generation())
                .unwrap(),
            crate::sync::DocumentLimits::production(),
        )
        .unwrap();

    assert!(
        rooms
            .space_directory()
            .unwrap()
            .entries()
            .iter()
            .any(|entry| entry.membership_operation_id == membership_operation_id)
    );
    assert_eq!(rooms.space_wake_member_membership(room, account), None);
}

#[tokio::test]
async fn registration_003_review_exact_waker_loses_authority_when_admin_is_removed() {
    let owner = TestAccount::create("TEST wake authority owner");
    let peer = TestAccount::create("TEST wake authority peer");
    let (room, _) = room_with_members(&owner, &[&peer], 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .appoint_admin(owner.device(), room, peer.account_id(), 1_200)
        .unwrap();
    let signed = peer
        .device()
        .sign_presence_state(PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id: room,
            account_id: peer.account_id(),
            device_id: peer.device_id(),
            device_generation: peer.device().generation(),
            incarnation: PresenceIncarnation::from_bytes([16; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: 1_201,
            ext: PresenceStateExt {
                waker: Some(()),
                ..Default::default()
            },
        })
        .unwrap();
    owner
        .app
        .scoped_room_runtime
        .space_presence()
        .admit_validated(room, vec![signed], 1_201);
    let waker = rooms
        .space_wake_wakers(room, owner.device_id(), 1_201)
        .unwrap()[0];
    assert!(rooms.space_wake_current_waker(room, waker, 1_201));
    let mut stale = waker;
    stale.generation += 1;
    assert!(!rooms.space_wake_current_waker(room, stale, 1_201));
    rooms
        .remove_admin(owner.device(), room, peer.account_id(), 1_210)
        .unwrap();
    assert!(!rooms.space_wake_current_waker(room, waker, 1_211));
}

struct MemberTest {
    phone: TestAccount,
    peer: TestAccount,
    room: RoomId,
    now: u64,
}

impl MemberTest {
    fn new() -> Self {
        let phone = TestAccount::create("member test phone");
        phone.install_mailbox("member test phone");
        let peer = TestAccount::create("member test peer");
        let (room, _) = room_with_members(&phone, &[&peer], 1_000);
        phone
            .app
            .scoped_rooms()
            .appoint_admin(phone.device(), room, peer.account_id(), 1_200)
            .unwrap();
        import_space(&phone, &peer, room);
        peer.app
            .scoped_rooms()
            .set_waker_spaces(BTreeSet::from([room]));
        let now = hub_core::time::unix_now_ms_saturating();
        let (device, _) = phone
            .unlocked
            .duplicate_vault_session()
            .unwrap()
            .into_parts();
        let presence = phone.app.scoped_room_runtime.space_presence();
        presence
            .register(&phone.app, room, phone.account_id(), &Arc::new(device))
            .unwrap();
        let signed = peer
            .device()
            .sign_presence_state(PresenceStateUnsigned {
                version: WireVersion::new(),
                room_id: room,
                account_id: peer.account_id(),
                device_id: peer.device_id(),
                device_generation: peer.device().generation(),
                incarnation: PresenceIncarnation::from_bytes([4; 16]),
                sequence: 1,
                flags: PresenceFlags::NONE,
                created_at_ms: now,
                ext: PresenceStateExt {
                    waker: Some(()),
                    ..Default::default()
                },
            })
            .unwrap();
        presence.admit_validated(room, vec![signed], now);
        phone
            .app
            .store()
            .ensure_space_wake_route(phone.account_id(), [7; 8])
            .unwrap();
        Self {
            phone,
            peer,
            room,
            now,
        }
    }

    fn member(&self) -> crate::push_registration::WakeMember<'_> {
        crate::push_registration::WakeMember {
            app: &self.phone.app,
            account_id: self.phone.account_id(),
        }
    }

    fn policy(&self) {
        self.phone
            .app
            .set_sibling_wake_interests(self.phone.account_id(), true, vec![], vec![])
            .unwrap();
    }

    fn saved(&self) -> hub_store::SpaceWakeMemberRecord {
        self.phone
            .app
            .store()
            .space_wake_member(self.phone.account_id(), self.room)
            .unwrap()
            .unwrap()
    }

    fn save(&self, saved: &hub_store::SpaceWakeMemberRecord) {
        self.phone
            .app
            .store()
            .set_space_wake_member(self.phone.account_id(), self.room, saved)
            .unwrap();
    }

    fn check_grants(&self, saved: &hub_store::SpaceWakeMemberRecord, active: bool) {
        use hub_core::{
            codec::decode_canonical_body,
            mailbox::grants::{GrantKind, GrantState, WakeGrant},
        };
        let account = self.phone.account_id();
        let (routes, _) = self
            .phone
            .app
            .scoped_rooms()
            .space_wake_mailboxes(account, self.phone.device())
            .unwrap();
        assert!(!saved.wakers.is_empty());
        for row in &saved.wakers {
            let route = routes
                .iter()
                .find(|route| route.allocation == row.allocation)
                .unwrap();
            let update = self
                .phone
                .app
                .store()
                .mailbox()
                .own_grant_decision(account, route.store, GrantKind::WAKE, row.grant_id)
                .unwrap()
                .unwrap()
                .decode()
                .unwrap();
            let grant: WakeGrant = decode_canonical_body(update.payload.as_slice()).unwrap();
            assert_eq!(
                grant.state == GrantState::ACTIVE,
                active,
                "ledger must agree with the validated standing"
            );
        }
    }
}

#[derive(Default)]
struct TestSessions<'a> {
    recipient: Option<&'a MemberTest>,
    sent: std::cell::RefCell<Vec<hub_core::ids::IrohEndpointId>>,
    pause: Option<tokio::sync::Notify>,
}

impl crate::push_registration::MemberSessions for TestSessions<'_> {
    async fn dial(&self, _: RoomId, _: AccountId, _: DeviceId) {
        if let Some(pause) = &self.pause {
            pause.notified().await;
        }
    }

    async fn send(
        &self,
        room: RoomId,
        endpoint: hub_core::ids::IrohEndpointId,
        revision: u32,
        sealed: hub_core::space_wake::SealedSpaceWakeRegistration,
    ) -> Option<super::SpaceWakeAck> {
        self.sent.borrow_mut().push(endpoint);
        let Some(f) = self.recipient else {
            return Some(super::SpaceWakeAck::Refused);
        };
        let answer = f.peer.app.scoped_rooms().answer_space_wake_register(
            f.peer.device(),
            room,
            f.phone.account_id(),
            (f.phone.device_id(), f.phone.device().generation()),
            revision,
            &sealed,
            f.now,
        );
        if answer.state == hub_core::space_wake::SpaceWakeRegisteredState::STORED {
            Some(super::SpaceWakeAck::Stored {
                revision: answer.current,
            })
        } else {
            Some(super::SpaceWakeAck::Refused)
        }
    }
}

impl MemberTest {
    async fn register(&self) -> hub_store::SpaceWakeMemberRecord {
        self.policy();
        let sessions = TestSessions {
            recipient: Some(self),
            ..Default::default()
        };
        assert!(
            !self
                .member()
                .reconcile_space_wake(&sessions, self.room, self.now)
                .await
                .unwrap()
        );
        assert_eq!(sessions.sent.borrow().len(), 1);
        let saved = self.saved();
        self.check_grants(&saved, true);
        saved
    }
}

#[tokio::test]
async fn registration_003_space_wake_expiry_during_dial_preserves_acked_grants() {
    let f = MemberTest::new();
    let saved = f.register().await;
    let sessions = TestSessions {
        pause: Some(Default::default()),
        ..Default::default()
    };
    let member = f.member();
    // Request a new policy now, then let the presence lease expire during the dial.
    f.phone
        .app
        .set_sibling_wake_interests(
            f.phone.account_id(),
            true,
            vec![hub_core::sibling_wake::WakeChannel {
                room: f.room,
                channel: RoomChannelId::from_bytes([8; 32]),
                all: true,
            }],
            vec![],
        )
        .unwrap();
    let pass = member.reconcile_space_wake(&sessions, f.room, f.now + 1);
    tokio::pin!(pass);
    tokio::select! {
        biased;
        result = &mut pass => panic!("dial should be pending: {result:?}"),
        () = tokio::task::yield_now() => {}
    }
    super::space_presence::tick(&f.phone.app, f.room, f.now + 86_400_000);
    sessions.pause.as_ref().unwrap().notify_one();
    assert!(pass.await.unwrap());
    assert!(sessions.sent.borrow().is_empty());
    f.check_grants(&saved, true);
    assert_eq!(f.saved().registrations, saved.registrations);
}

#[tokio::test]
async fn registration_003_space_wake_unknown_second_authority_keeps_returning_phone_covered() {
    let f = MemberTest::new();
    let mut saved = f.register().await;
    for row in &mut saved.wakers {
        row.last_seen_ms = f.now - 8 * 86_400_000;
    }
    saved.registrations[0].issued_at_ms = f.now - 8 * 86_400_000;
    let prior = saved.clone();
    saved
        .registrations
        .push(hub_store::SpaceWakeRegistrationRecord {
            endpoint: [99; 32],
            account: AccountId::from_bytes([99; 32]),
            device: [99; 32],
            ..saved.registrations[0]
        });
    for mut row in prior.wakers.clone() {
        row.endpoint = [99; 32];
        row.grant_id = GrantId::from_bytes([99; 16]);
        saved.wakers.push(row);
    }
    f.save(&saved);
    let sessions = TestSessions {
        recipient: Some(&f),
        ..Default::default()
    };
    f.member()
        .reconcile_space_wake(&sessions, f.room, f.now + 1)
        .await
        .unwrap();
    assert_eq!(
        sessions.sent.into_inner(),
        vec![hub_core::ids::IrohEndpointId::from_bytes(
            prior.registrations[0].endpoint
        )]
    );
    f.check_grants(&prior, true);
    let next = f.saved();
    assert!(next.registrations[0].revision > prior.registrations[0].revision);
    assert_eq!(next.registrations[1], saved.registrations[1]);
}

#[tokio::test]
async fn registration_003_space_wake_demotion_without_a_new_packet_revokes() {
    let f = MemberTest::new();
    let saved = f.register().await;
    f.phone.app.sibling_wake.take_member_waker_rooms();
    f.phone
        .app
        .scoped_rooms()
        .remove_admin(f.phone.device(), f.room, f.peer.account_id(), 1_300)
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if f.phone
                .app
                .sibling_wake
                .take_member_waker_rooms()
                .contains(&f.room)
            {
                break;
            }
            f.phone
                .app
                .sibling_wake
                .member_waker_changed
                .notified()
                .await;
        }
    })
    .await
    .expect("demotion schedules the member pass");
    assert!(
        f.phone
            .app
            .scoped_room_runtime
            .space_presence()
            .next_waker(f.room, None, f.now, false)
            .is_none()
    );
    let sessions = TestSessions::default();
    f.member()
        .reconcile_space_wake(&sessions, f.room, f.now + 1)
        .await
        .unwrap();
    f.check_grants(&saved, false);
    assert!(!sessions.sent.borrow().is_empty());
}

#[tokio::test]
async fn registration_003_space_wake_old_leave_does_not_cover_an_admitted_join() {
    let owner = TestAccount::create("new join owner");
    let member = TestAccount::create("new join member");
    let (room, _) = room_with_members(&owner, &[&member], 1_000);
    let rooms = member.app.scoped_rooms();
    let incarnation = || {
        governance::state(&member.app, room)
            .unwrap()
            .membership(member.account_id())
            .unwrap()
    };
    let previous = incarnation();
    rooms
        .record_space_left(member.device(), room, previous, 1_200)
        .unwrap();
    rooms.leave_space(member.device(), room, 1_250).unwrap();
    import_space(&member, &owner, room);
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.account_id(), 1_300)
        .unwrap();
    import_space(&owner, &member, room);
    let request = rooms.request_join(member.device(), &ticket, 1_310).unwrap();
    rooms
        .accept_join(member.device(), &ticket, request, 1_320)
        .unwrap();
    assert_ne!(incarnation(), previous);
    assert!(rooms.space_directory().unwrap().is_departed(room));
    assert_eq!(
        rooms.space_wake_member_membership(room, member.account_id()),
        None
    );
}

fn seed_saved_wakers(
    f: &MemberTest,
    both_removed: bool,
) -> [crate::push_registration::SpaceWakeWaker; 2] {
    use crate::push_registration::{SpaceWakeInput, SpaceWakeSettings, plan};
    use hub_core::ids::IrohEndpointId;
    use hub_store::mailbox::control::SpaceWakeGrantRequest;
    let app = &f.phone.app;
    let rooms = app.scoped_rooms();
    let account = f.phone.account_id();
    let device = f.phone.device_id();
    let (routes, secret) = rooms
        .space_wake_mailboxes(account, f.phone.device())
        .unwrap();
    let current = rooms.space_wake_wakers(f.room, device, f.now).unwrap()[0];
    // A second, formerly admitted device no longer appears in the same manifest.
    let removed = crate::push_registration::SpaceWakeWaker {
        endpoint: IrohEndpointId::from_bytes([72; 32]),
        device: DeviceId::from_bytes([72; 32]),
        ..current
    };
    let current = if both_removed {
        crate::push_registration::SpaceWakeWaker {
            endpoint: IrohEndpointId::from_bytes([73; 32]),
            device: DeviceId::from_bytes([73; 32]),
            ..current
        }
    } else {
        current
    };
    let then = f.now - 8 * 86_400_000;
    let saved = plan(
        &hub_store::SpaceWakeMemberRecord {
            route: [7; 8],
            ..Default::default()
        },
        &SpaceWakeInput {
            room: f.room,
            membership: true,
            mailboxes: &routes,
            wakers: &[current, removed],
            settings: SpaceWakeSettings {
                enabled: true,
                level: SpaceWakeLevel::MENTIONS,
                channels: vec![],
            },
            lost_standing: &[],
            observed_absences: &[],
            now_ms: then,
            grant_id: &|store, allocation, waker| {
                secret
                    .space_wake_grant_id(store, allocation, f.room, waker, device)
                    .ok()
            },
        },
    )
    .state;
    for row in &saved.wakers {
        let route = routes
            .iter()
            .find(|route| route.allocation == row.allocation)
            .unwrap();
        app.store()
            .mailbox()
            .prepare_space_wake_grant(
                f.phone.device(),
                account,
                &SpaceWakeGrantRequest {
                    store: route.store,
                    room: f.room,
                    waker: IrohEndpointId::from_bytes(row.endpoint),
                    member_device: device,
                    active: true,
                    wakes_per_hour: 30,
                    not_after_ms: row.not_after_ms,
                    renew_before_ms: then,
                    revision: 1,
                },
            )
            .unwrap();
    }
    f.save(&saved);
    [current, removed]
}

#[tokio::test]
async fn registration_003_space_wake_missing_preferences_only_clears_proven_loss() {
    let f = MemberTest::new();
    let [current, removed] = seed_saved_wakers(&f, false);
    assert!(
        f.phone
            .app
            .scoped_rooms()
            .space_wake_settings(f.phone.account_id(), f.room)
            .is_none()
    );
    let sessions = TestSessions::default();
    f.member()
        .reconcile_space_wake(&sessions, f.room, f.now)
        .await
        .unwrap();
    let mut sent = sessions.sent.into_inner();
    sent.dedup();
    assert_eq!(sent, vec![removed.endpoint]);
    for (endpoint, active) in [(current.endpoint, true), (removed.endpoint, false)] {
        let mut subset = f.saved();
        subset
            .wakers
            .retain(|row| row.endpoint == endpoint.into_bytes());
        f.check_grants(&subset, active);
    }
}

#[tokio::test]
async fn registration_003_space_wake_replacement_is_stored_despite_two_refusals() {
    let f = MemberTest::new();
    let old = seed_saved_wakers(&f, true);
    let prior = f.saved();
    let refusals = TestSessions::default();
    assert!(
        f.member()
            .reconcile_space_wake(&refusals, f.room, f.now)
            .await
            .unwrap()
    );
    f.check_grants(&prior, false);
    assert_eq!(f.saved().registrations.len(), 2);
    f.policy();
    let sessions = TestSessions {
        recipient: Some(&f),
        ..Default::default()
    };
    f.member()
        .reconcile_space_wake(&sessions, f.room, f.now + 5_000)
        .await
        .unwrap();
    let stored = f
        .peer
        .app
        .store()
        .space_wake_registration(f.room, f.phone.account_id(), f.phone.device_id())
        .unwrap()
        .expect("replacement was registered");
    assert!(stored.issued_at_ms - f.now < 60_000);
    assert!(stored.revision > prior.revision);
    let mut next = f.saved();
    next.wakers.retain(|row| row.active);
    assert!(next.wakers.iter().all(|row| {
        old.iter()
            .all(|peer| peer.endpoint.into_bytes() != row.endpoint)
    }));
    f.check_grants(&next, true);
    f.check_grants(&prior, false);
}
