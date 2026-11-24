//! Hostile receiver scenarios with six identities: an Owner, two Admins and
//! three ordinary members (end_to_end_tests runs the five non-Owner clients
//! over live sessions). These tests drive the SAME production
//! receiver admission pipeline with genuinely signed hostile records.
//! No malformed-header/signature substitute for the requested policy checks.
use super::{
    ScopedMessageContent, ScopedMessagePageRequest,
    admission::{ScopedAdmissionRejectReason, ScopedAdmissionReport},
    authoring, governance, index,
};
use crate::{HubApp, InitialVaultProtector, ScopedRoleLook, UnlockedLocalDevice};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    channel_tombstone::ChannelMessageTombstone,
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room::RoomName,
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomRoleAssignedAction,
        RoomScopedChainCutoff, RoomScopedControlAction, RoomScopedDenialAction,
        RoomScopedDenialKind, RoomSpaceUpdatedAction,
    },
    room_scoped_governance::GovernanceRecord,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::{
    GovernanceDraft, GovernanceEvaluator, GovernanceInput, GovernanceRejectReason, GovernanceState,
    ScopedRejectReason,
};
use hub_store::LocalIdentity;
use std::sync::Arc;

const OWNER: usize = 0;
const ADMIN_A: usize = 1;
const ADMIN_B: usize = 2;
const READER_A: usize = 3;
const READER_B: usize = 4;
const ACTOR: usize = 5;
const READERS: [usize; 2] = [READER_A, READER_B];
struct Account {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
}
impl Account {
    fn new(label: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = VaultPassword::new(label);
        let identity = app
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap()
            .account()
            .identity();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        Self {
            _dir: dir,
            app,
            identity,
            unlocked,
        }
    }
    fn id(&self) -> AccountId {
        self.identity.account_id()
    }
    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }
}
struct World {
    accounts: Vec<Account>,
    room: RoomId,
    channel: RoomChannelId,
}
impl World {
    fn new() -> Self {
        let accounts = (0..6)
            .map(|n| Account::new(&format!("g1-identity-{n}")))
            .collect::<Vec<_>>();
        let owner = &accounts[OWNER];
        let rooms = owner.app.scoped_rooms();
        let room = rooms
            .create_space(owner.device(), "G1", 1000)
            .unwrap()
            .room_id;
        for a in &accounts {
            for b in &accounts {
                if a.id() != b.id() {
                    a.app.scoped_rooms().register_account_authority(
                        b.app.scoped_rooms().local_account_authority(room).unwrap(),
                    );
                }
            }
        }
        let channel = rooms
            .create_channel(owner.device(), room, "general", 1010)
            .unwrap();
        let world = Self {
            accounts,
            room,
            channel,
        };
        for member in 1..6 {
            let now = 1020 + (member as u64) * 50;
            let owner = &world.accounts[OWNER];
            let target = &world.accounts[member];
            let ticket = owner
                .app
                .scoped_rooms()
                .invite(owner.device(), room, target.id(), now)
                .unwrap();
            let bootstrap =
                authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                    .unwrap();
            let report = world.admit(OWNER, member, bootstrap);
            assert!(
                report.rejected.is_empty() && report.pending.is_empty(),
                "{report:?}"
            );
            let request = target
                .app
                .scoped_rooms()
                .request_join(target.device(), &ticket, now + 1)
                .unwrap();
            let accepted = target
                .app
                .scoped_rooms()
                .accept_join(target.device(), &ticket, request, now + 2)
                .unwrap();
            let membership = accepted.unsigned.operation_id;
            let report = world.admit(member, OWNER, vec![accepted]);
            assert!(report.rejected.is_empty(), "{report:?}");
            owner
                .app
                .scoped_rooms()
                .grant_channel_access(
                    owner.device(),
                    room,
                    channel,
                    RoomChannelAccessGrantee::Member {
                        account_id: target.id(),
                        membership_operation_id: membership,
                    },
                    RoomChannelAccessMode::READ_WRITE,
                    now + 3,
                )
                .unwrap();
        }
        let owner = &world.accounts[OWNER];
        for (index, at) in [(ADMIN_A, 1500), (ADMIN_B, 1510)] {
            owner
                .app
                .scoped_rooms()
                .appoint_admin(owner.device(), room, world.accounts[index].id(), at)
                .unwrap();
        }
        world.copy_to_all(OWNER);
        for who in 0..6 {
            let state = world.state(who);
            assert_eq!(state.members().count(), 6);
            assert!(state.is_admin(world.accounts[ADMIN_A].id()));
            assert!(state.is_admin(world.accounts[ADMIN_B].id()));
        }
        world
    }
    fn state(&self, who: usize) -> Arc<GovernanceState> {
        governance::state(&self.accounts[who].app, self.room).unwrap()
    }
    fn operations(&self, who: usize) -> Vec<SignedRoomScopedOperation> {
        self.accounts[who]
            .app
            .store()
            .room_scoped_known_scopes(self.room)
            .unwrap()
            .into_iter()
            .flat_map(|scope| {
                authoring::fetch_scope_operations(self.accounts[who].app.store(), scope).unwrap()
            })
            .collect()
    }
    fn admit(
        &self,
        from: usize,
        to: usize,
        operations: Vec<SignedRoomScopedOperation>,
    ) -> ScopedAdmissionReport {
        let mut objects = Vec::new();
        for operation in &operations {
            operation.validate_integrity().unwrap();
            if operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE {
                let publication = decode_scoped_channel_publication(operation).unwrap();
                let id = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
                if let Some(object) = self.accounts[from]
                    .app
                    .store()
                    .room_scoped_object(id)
                    .unwrap()
                {
                    objects.push(object);
                }
            }
        }
        self.accounts[to]
            .app
            .scoped_rooms()
            .admit_batch_from_peer(self.room, operations, objects, self.accounts[from].id())
            .unwrap()
    }
    fn copy(&self, from: usize, to: usize) {
        super::test_support::finish_deferred_index(&self.accounts[to].app, self.room);
        let report = self.admit(from, to, self.operations(from));
        assert!(report.rejected.is_empty(), "copy rejected: {report:?}");
        super::automatic_cuts::copy_for_tests(
            &self.accounts[from].app,
            &self.accounts[to].app,
            self.room,
            true,
        );
        // Referenced openings may have woken content from this same snapshot.
        let report = self.admit(from, to, self.operations(from));
        assert!(
            report.rejected.is_empty() && report.pending.is_empty(),
            "copy incomplete: {report:?}"
        );
        super::test_support::finish_deferred_index(&self.accounts[to].app, self.room);
    }
    fn copy_to_all(&self, from: usize) {
        for to in 0..6 {
            if to != from {
                self.copy(from, to);
            }
        }
    }
    fn send(&self, who: usize, text: &str, at: u64) -> RoomOperationId {
        let account = &self.accounts[who];
        let rooms = account.app.scoped_rooms();
        rooms
            .ensure_writer_lane(account.device(), self.room, self.channel, at)
            .unwrap();
        rooms
            .send_text(account.device(), self.room, self.channel, text, at + 1)
            .unwrap()
            .operation_id
    }
    fn has_text(&self, who: usize, text: &str) -> bool {
        let account = &self.accounts[who];
        account.app.scoped_rooms().messages(account.device(),self.room,self.channel,ScopedMessagePageRequest{before:None,limit:50}).unwrap().messages.iter()
            .any(|m|matches!(&m.content,ScopedMessageContent::Available{text:Some(value),..} if value==text))
    }
    fn deleted(&self, who: usize, create: RoomOperationId) -> bool {
        self.accounts[who]
            .app
            .scoped_rooms()
            .indexed_message(self.room, self.channel, create)
            .unwrap()
            .unwrap()
            .deleted
    }
    fn unread(&self, who: usize) -> u32 {
        self.accounts[who]
            .app
            .scoped_rooms()
            .channels(self.room)
            .unwrap()
            .iter()
            .find(|c| c.channel_id == self.channel)
            .unwrap()
            .unread_count
    }
    fn role(&self, holder: usize, bits: RoomPermissions, at: u64) -> RoomOperationId {
        let owner = &self.accounts[OWNER];
        let rooms = owner.app.scoped_rooms();
        let role = rooms
            .define_role(
                owner.device(),
                self.room,
                "G1 authority",
                bits,
                ScopedRoleLook::default(),
                at,
            )
            .unwrap();
        rooms
            .assign_role(
                owner.device(),
                self.room,
                role,
                self.accounts[holder].id(),
                at + 1,
            )
            .unwrap();
        self.copy_to_all(OWNER);
        role
    }
    fn operation(&self, who: usize, id: RoomOperationId) -> SignedRoomScopedOperation {
        self.operations(who)
            .into_iter()
            .find(|op| op.unsigned.operation_id == id)
            .unwrap()
    }
    fn raw_governance(
        &self,
        who: usize,
        scope: RoomScopeIdBody,
        control: RoomScopedControlAction,
        at: u64,
    ) -> SignedRoomScopedOperation {
        let account = &self.accounts[who];
        let device = account.device();
        let authority = account
            .app
            .scoped_rooms()
            .local_account_authority(self.room)
            .unwrap();
        let (author_seq, previous_operation_id, causal_parents) =
            authoring::next_step_after(account.app.store(), scope, account.id(), device, &[])
                .unwrap();
        let mut evaluator = GovernanceEvaluator::new(self.room, 100_000);
        let inputs = self
            .operations(who)
            .into_iter()
            .filter(|op| op.unsigned.id_body.operation_kind == RoomOperationKind::GOVERNANCE)
            .map(|op| GovernanceInput::from_operation(Arc::new(op)).unwrap())
            .collect();
        evaluator.insert(inputs);
        let action = control.decode().unwrap();
        let header = evaluator
            .draft_header(&GovernanceDraft {
                scope,
                author_account_id: account.id(),
                author_device_id: device.device_id(),
                author_device_generation: device.generation(),
                author_seq,
                action: &action,
            })
            .unwrap();
        let record = GovernanceRecord {
            header,
            action: control,
        };
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope,
            author_account_id: account.id(),
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: authority.current_manifest().manifest_id,
            author_seq,
            previous_operation_id,
            causal_parents,
            authority: match scope.channel_id {
                Some(channel) => authoring::channel_grant_authority(self.room, channel).unwrap(),
                None => authoring::space_authority(self.room).unwrap(),
            },
            created_at_ms: at,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(encode_canonical_body(&record).unwrap()).unwrap(),
        };
        raw_sign(device, body)
    }
    fn rule_denied(
        &self,
        who: usize,
        op: &SignedRoomScopedOperation,
        expected: ScopedRejectReason,
    ) {
        let report = self.admit(ACTOR, who, vec![op.clone()]);
        assert!(
            report.pending.is_empty(),
            "not a missing-evidence substitute: {report:?}"
        );
        let id = op.unsigned.operation_id;
        let state = self.state(who);
        if report.rejected.is_empty() {
            assert!(report.admitted.contains(&id));
            assert_eq!(state.ineffective_reason(id), Some(expected));
        } else {
            assert_eq!(report.rejected.len(), 1);
            assert!(
                matches!(report.rejected[0].reason,ScopedAdmissionRejectReason::Governance(GovernanceRejectReason::Rule(reason))|ScopedAdmissionRejectReason::Authorization(reason) if reason==expected),
                "wrong refusal: {report:?}"
            );
            assert!(
                authoring::find_scope_operation(
                    self.accounts[who].app.store(),
                    op.unsigned.id_body.scope,
                    id
                )
                .unwrap()
                .is_none()
            );
        }
        assert!(!state.is_effective(id));
    }
}
fn raw_sign(
    device: &DeviceKeyBundle,
    id_body: RoomScopedOperationIdBody,
) -> SignedRoomScopedOperation {
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}
fn rename(name: &str) -> RoomScopedControlAction {
    RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(name.to_owned()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap()
}

mod hostile;
mod repair;
