//! In-process tests for governance through the subject model (ADR 0055 plan
//! slice S46m) over admission: design tests 12 and 23 with records moved
//! between apps through [`super::ScopedRoomUseCases::admit_batch`], two apps
//! fed one history in different orders and batch splits reaching the same
//! verdicts, frontiers and views, the cost guards on the room's governance
//! state and rows, and the future-dated wait against the admission clock.
//!
//! Records are authored by the real use cases, or signed through
//! `governance::sign` with the header the author's own evaluator drafts and
//! committed as a use case commits them; a deliberately malformed one is
//! signed again with its header changed by hand. No session or runtime
//! runs, so every test authors against small constants. `TestAccount` and
//! the fixtures are trimmed copies of `channel_access_tests.rs`' own, per
//! `history_tests.rs`' doc comment about copying rather than sharing helpers
//! across sibling test modules.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::encode_canonical_body,
    ids::{AccountId, ChainRef, RoomChannelId, RoomId, RoomOperationId},
    room::RoomName,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelUpdatedAction,
        RoomRoleDefinedAction, RoomScopedControlAction, RoomSpaceUpdatedAction,
    },
    room_scoped_governance::{
        ChannelField, GovernanceHeader, SubjectKey, decode_governance_record,
    },
    room_scoped_operation::{
        RoomScopedOperationUnsigned, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::{
    FUTURE_DATED_MS, GovernanceRejectReason, GovernanceState, REMOVED_CHAIN_BOUND,
    ScopedChannelKeyEpoch, ScopedSpaceChannel, ScopedSpaceRole, governance_chain_ref,
};
use hub_store::{LocalIdentity, RoomScopedIndexTable, gov_frontiers_key, gov_records_key};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    admission::{ScopedAdmissionRejectReason, ScopedAdmissionRejection, ScopedAdmissionReport},
    authoring, governance,
};

/// How many records one authored batch of [`author`] signs and commits.
const AUTHOR_BATCH: usize = 250;

/// The governance-table rows one stored record writes for itself: its
/// `GovRecords` and `GovPositions` rows, however long the room's history.
const RECORD_ROW_BOUND: usize = 2;

/// One locally created account plus its data directory, closed over its own
/// `HubApp`: `channel_access_tests.rs`' own.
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

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Admits `operations` into `to` through the whole admission pipeline, with
/// the channel object of every message among them as `from`'s store holds
/// it, and returns the report.
fn admit(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
) -> ScopedAdmissionReport {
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
    to.app
        .scoped_rooms()
        .admit_batch(room_id, operations, objects)
        .expect("admit the batch")
}

/// Admits `from`'s whole `scope` into `to` and requires nothing refused.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let report = admit(from, to, room_id, operations);
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// Admits `from`'s whole Space scope into `to`.
fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
}

/// Creates a Space as `owner` and has it and every one of `accounts`
/// register the others' account authority. Returns the room.
fn new_space(owner: &TestAccount, accounts: &[&TestAccount], at_ms: u64) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(accounts.iter().copied());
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
    room_id
}

/// Admits `member` into `owner`'s Space: the owner's invite and `member`'s
/// acceptance, admitted into the owner's store. Consumes
/// `at_ms ..= at_ms + 20`.
fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite member");
    import_space(owner, member, room_id);
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = admit(member, owner, room_id, vec![acceptance]);
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
}

/// A Space of `owner` that `member` joined, with the owner's Space scope
/// imported into the member. Consumes `at_ms ..= at_ms + 40`.
fn space_with_member(owner: &TestAccount, member: &TestAccount, at_ms: u64) -> RoomId {
    let room_id = new_space(owner, &[member], at_ms);
    join(owner, member, room_id, at_ms + 20);
    import_space(owner, member, room_id);
    room_id
}

fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

/// The Space's name number `index`: a record of the shared `SPACE_FIELD(name)`
/// subject, which any member holding `EDIT_INFO` ([`let_members_rename`])
/// may write, each one superseding the last.
fn rename(index: usize) -> RoomScopedControlAction {
    let action = RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(format!("Space {index}")).expect("a Space name")),
        description: None,
        ext: Default::default(),
    };
    RoomScopedControlAction::space_updated(&action).expect("encode the rename")
}

/// Lets every member of `owner`'s Space rename it (`EDIT_INFO`), so a plain
/// member authors Space-scope records of its own ([`rename`]), and imports
/// that into `member`.
fn let_members_rename(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            owner.device(),
            room_id,
            authoring::DEFAULT_MEMBER_PERMISSIONS.union(RoomPermissions::EDIT_INFO),
            at_ms,
        )
        .expect("let members rename the Space");
    import_space(owner, member, room_id);
}

/// Role number `index`'s definition: a record founding a subject of its own.
fn role(index: usize) -> RoomScopedControlAction {
    let action = RoomRoleDefinedAction {
        version: WireVersion::new(),
        name: RoomChannelName::new(format!("role {index}")).expect("a role name"),
        permissions: RoomPermissions::VIEW_CHANNEL,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    };
    RoomScopedControlAction::role_defined(&action).expect("encode the role")
}

/// Signs `controls` in order as `account`'s next records in `room_id`'s
/// Space scope, each after the one before it, with the headers its own
/// evaluator drafts (`governance::sign`); none is committed.
fn sign_space(
    account: &TestAccount,
    room_id: RoomId,
    controls: &[RoomScopedControlAction],
    at_ms: u64,
) -> Vec<SignedRoomScopedOperation> {
    let author = account
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the local authority");
    let space = authoring::space_scope(room_id);
    let mut batch: Vec<SignedRoomScopedOperation> = Vec::with_capacity(controls.len());
    for control in controls {
        let signed = governance::sign(
            &account.app,
            account.device(),
            space,
            &author,
            control,
            &batch,
            at_ms,
        )
        .expect("sign the record");
        batch.push(signed);
    }
    batch
}

/// Commits `operations`, records `account` signed, as a use case commits
/// what it authored.
fn commit(account: &TestAccount, room_id: RoomId, operations: Vec<SignedRoomScopedOperation>) {
    let rooms = account.app.scoped_rooms();
    let author = rooms
        .local_account_authority(room_id)
        .expect("the local authority");
    let mut authorities = BTreeMap::new();
    authorities.insert((room_id, author.account_id()), author);
    rooms
        .commit_operations(room_id, operations, Vec::new(), &authorities, Vec::new())
        .expect("commit the records");
}

/// Authors `controls` as `account`'s Space records, [`AUTHOR_BATCH`] to a
/// signed and committed batch, and returns them.
fn author(
    account: &TestAccount,
    room_id: RoomId,
    controls: &[RoomScopedControlAction],
    at_ms: u64,
) -> Vec<SignedRoomScopedOperation> {
    let mut authored = Vec::with_capacity(controls.len());
    for batch in controls.chunks(AUTHOR_BATCH) {
        let signed = sign_space(account, room_id, batch, at_ms);
        commit(account, room_id, signed.clone());
        authored.extend(signed);
    }
    authored
}

/// `account` renames `room_id` to its name number `index`: one record
/// authored and committed.
fn advertise(
    account: &TestAccount,
    room_id: RoomId,
    index: usize,
    at_ms: u64,
) -> SignedRoomScopedOperation {
    author(account, room_id, &[rename(index)], at_ms)
        .pop()
        .expect("one route")
}

/// `member`'s first rename of `room_id`, then two renames at the next
/// sequence, both following the first: a fork of its Space chain. The first
/// and the last are committed; the middle one, signed while the first was
/// its chain's tip, is not. Returns the three in that order. Consumes
/// `at_ms ..= at_ms + 20`.
fn forked_routes(
    member: &TestAccount,
    room_id: RoomId,
    at_ms: u64,
) -> [SignedRoomScopedOperation; 3] {
    let first = advertise(member, room_id, 1, at_ms);
    let forked = sign_space(member, room_id, &[rename(2)], at_ms + 10)
        .pop()
        .expect("one route");
    let second = advertise(member, room_id, 3, at_ms + 20);
    let (forked_body, second_body) = (&forked.unsigned.id_body, &second.unsigned.id_body);
    assert_eq!(forked_body.author_seq, second_body.author_seq);
    assert_eq!(
        forked_body.previous_operation_id,
        Some(first.unsigned.operation_id)
    );
    assert_eq!(
        second_body.previous_operation_id,
        Some(first.unsigned.operation_id)
    );
    [first, forked, second]
}

/// `operation`, a governance record `device` signed, signed again with its
/// header changed by `change`: the same chain position, parents and time
/// under a new id.
fn resigned(
    device: &DeviceKeyBundle,
    operation: &SignedRoomScopedOperation,
    change: impl FnOnce(&mut GovernanceHeader),
) -> SignedRoomScopedOperation {
    resigned_at(device, operation, 0, change)
}

/// [`resigned`] signed `later_ms` later, so several copies of one record get
/// distinct ids.
fn resigned_at(
    device: &DeviceKeyBundle,
    operation: &SignedRoomScopedOperation,
    later_ms: u64,
    change: impl FnOnce(&mut GovernanceHeader),
) -> SignedRoomScopedOperation {
    let mut record = decode_governance_record(operation).expect("decode the record");
    change(&mut record.header);
    let mut id_body = operation.unsigned.id_body.clone();
    id_body.created_at_ms = id_body.created_at_ms.saturating_add(later_ms);
    id_body.operation_body =
        BoundedBytes::new(encode_canonical_body(&record).expect("encode the record"))
            .expect("bound the record");
    let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign the record")
}

/// Changes every write of `header` to supersede `head`, which must be a
/// present record that does not write the write's subject: the evaluator
/// refuses the record as `InvalidSupersedes`.
fn name_a_foreign_head(header: &mut GovernanceHeader, head: RoomOperationId) {
    let mut writes = header.writes.clone().into_inner();
    for write in &mut writes {
        write.supersedes = BoundedVec::new(vec![head]).expect("one head");
    }
    header.writes = BoundedVec::new(writes).expect("bound the writes");
}

/// Whether `account`'s store holds `operation_id` in `scope`.
fn holds(account: &TestAccount, scope: RoomScopeIdBody, operation_id: RoomOperationId) -> bool {
    authoring::find_scope_operation(account.app.store(), scope, operation_id)
        .expect("read the scope")
        .is_some()
}

/// The heads of `subject` in `scope` among the records `account` holds.
fn subject_heads(
    account: &TestAccount,
    scope: RoomScopeIdBody,
    subject: &SubjectKey,
) -> Vec<RoomOperationId> {
    governance::subject_heads(&account.app, scope, subject).expect("read the subject's heads")
}

/// Every governance records row `account` stores for `room_id`.
fn record_rows(account: &TestAccount, room_id: RoomId) -> Vec<(Vec<u8>, Vec<u8>)> {
    account
        .app
        .store()
        .room_scoped_index_range(
            RoomScopedIndexTable::GovRecords,
            &gov_records_key(room_id, RoomOperationId::from_bytes([0; 32])),
            &gov_records_key(room_id, RoomOperationId::from_bytes([u8::MAX; 32])),
            usize::MAX,
        )
        .expect("read the records rows")
}

/// The frontiers `account` holds for `room_id`'s records, `loss`'s alone
/// when one is named, as governance frontiers rows, ascending by key.
fn frontier_rows(
    account: &TestAccount,
    room_id: RoomId,
    loss: Option<RoomOperationId>,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut rows: Vec<(Vec<u8>, Vec<u8>)> = governance::frontiers(&account.app, room_id, loss)
        .expect("read the frontiers")
        .into_iter()
        .map(|(record, chain, highest, maxima)| {
            let mut value = highest.to_be_bytes().to_vec();
            for maximal in maxima {
                value.extend_from_slice(maximal.as_bytes());
            }
            (gov_frontiers_key(record, chain).to_vec(), value)
        })
        .collect();
    rows.sort();
    rows
}

fn parents_of(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut parents = body.causal_parents.as_slice().to_vec();
    parents.extend(body.previous_operation_id);
    parents
}

/// The frontiers rows of `loss`, a record of `history`, one scope's
/// records, computed straight from the history: for every chain of the
/// loss's causal past there, the chain's highest sequence and its maximal
/// operations -- those no other one of the past follows on the chain --
/// ascending, keyed by chain.
fn expected_frontier(
    history: &[SignedRoomScopedOperation],
    loss: RoomOperationId,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let by_id: BTreeMap<RoomOperationId, &SignedRoomScopedOperation> = history
        .iter()
        .map(|operation| (operation.unsigned.operation_id, operation))
        .collect();
    let mut past = BTreeSet::new();
    let mut walk = parents_of(by_id[&loss]);
    while let Some(operation_id) = walk.pop() {
        if let Some(operation) = by_id.get(&operation_id)
            && past.insert(operation_id)
        {
            walk.extend(parents_of(operation));
        }
    }
    let shadowed: BTreeSet<RoomOperationId> = past
        .iter()
        .filter_map(|member| by_id[member].unsigned.id_body.previous_operation_id)
        .collect();
    let mut chains: BTreeMap<ChainRef, (u64, Vec<RoomOperationId>)> = BTreeMap::new();
    for member in past.iter().filter(|member| !shadowed.contains(member)) {
        let body = &by_id[member].unsigned.id_body;
        let chain = governance_chain_ref(body).expect("derive the chain");
        let (highest, maxima) = chains.entry(chain).or_default();
        *highest = (*highest).max(body.author_seq);
        maxima.push(*member);
    }
    chains
        .into_iter()
        .map(|(chain, (highest, mut maxima))| {
            maxima.sort_unstable();
            let mut value = highest.to_be_bytes().to_vec();
            for maximal in maxima {
                value.extend_from_slice(maximal.as_bytes());
            }
            (gov_frontiers_key(loss, chain).to_vec(), value)
        })
        .collect()
}

/// What the reads of a room's governance answer: members, permissions,
/// roles, channels, access, epochs and pins.
#[derive(Debug, PartialEq)]
struct View {
    owner: Option<AccountId>,
    members: Vec<(AccountId, RoomOperationId)>,
    banned: Vec<AccountId>,
    permissions: Vec<Option<RoomPermissions>>,
    roles: Vec<ScopedSpaceRole>,
    member_roles: Vec<BTreeSet<RoomOperationId>>,
    channels: Vec<(RoomChannelId, ScopedSpaceChannel)>,
    access: Vec<Option<RoomChannelAccessMode>>,
    grants: Vec<BTreeMap<RoomOperationId, (RoomChannelAccessGrantee, RoomChannelAccessMode)>>,
    epochs: Vec<Option<ScopedChannelKeyEpoch>>,
    all_epochs: Vec<Vec<ScopedChannelKeyEpoch>>,
    pins: Vec<Vec<(RoomOperationId, RoomOperationId)>>,
}

/// `state`'s [`View`], with the per-account reads for `accounts`.
fn view_of(state: &GovernanceState, accounts: &[AccountId]) -> View {
    let channels: Vec<(RoomChannelId, ScopedSpaceChannel)> = state
        .channels()
        .map(|(channel_id, channel)| (channel_id, channel.clone()))
        .collect();
    let ids: Vec<RoomChannelId> = channels.iter().map(|(channel_id, _)| *channel_id).collect();
    View {
        owner: state.owner_account_id(),
        members: state.members().collect(),
        banned: state.banned_accounts().collect(),
        permissions: accounts
            .iter()
            .map(|account_id| state.permission_of(*account_id))
            .collect(),
        roles: state.roles().collect(),
        member_roles: accounts
            .iter()
            .map(|account_id| state.member_roles(*account_id))
            .collect(),
        access: ids
            .iter()
            .flat_map(|channel_id| {
                accounts
                    .iter()
                    .map(|account_id| state.channel_access(*account_id, *channel_id))
            })
            .collect(),
        grants: ids
            .iter()
            .map(|channel_id| state.live_access_grants(*channel_id))
            .collect(),
        epochs: ids
            .iter()
            .map(|channel_id| state.channel_key_epoch(*channel_id).cloned())
            .collect(),
        all_epochs: ids
            .iter()
            .map(|channel_id| state.channel_key_epochs(*channel_id).cloned().collect())
            .collect(),
        pins: ids
            .iter()
            .map(|channel_id| state.live_pins(*channel_id).collect())
            .collect(),
        channels,
    }
}

/// Design test 12 (erratum E2) over admission: a record a kicked member
/// forges below the kick's frontier -- signed by its device at a sequence
/// the kick's author had seen, forking its own chain -- is admitted without
/// effect, while the record the kick's author saw at that sequence keeps
/// its effect.
#[test]
fn a_record_forged_below_a_kicks_frontier_is_admitted_without_effect() {
    let owner = TestAccount::create("s46m-forge-owner");
    let member = TestAccount::create("s46m-forge-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let_members_rename(&owner, &member, room_id, 1_050);
    let [first, forged, second] = forked_routes(&member, room_id, 1_100);
    let (first_id, second_id) = (first.unsigned.operation_id, second.unsigned.operation_id);
    let report = admit(&member, &owner, room_id, vec![first, second]);
    assert!(report.admitted.contains(&first_id), "{report:?}");
    assert!(report.admitted.contains(&second_id), "{report:?}");
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 1_200)
        .expect("the owner kicks the member");

    let forged_id = forged.unsigned.operation_id;
    let report = admit(&member, &owner, room_id, vec![forged]);
    assert_eq!(report.admitted, vec![forged_id], "{report:?}");
    assert!(holds(&owner, authoring::space_scope(room_id), forged_id));
    let state = space_state(&owner, room_id);
    assert!(state.denial(kick).is_some(), "the kick has effect");
    assert!(
        state.is_effective(second_id),
        "the record the kick's author saw keeps its effect"
    );
    assert!(state.is_admitted(forged_id));
    assert!(
        !state.is_effective(forged_id),
        "a fork below the kick's frontier keeps nothing"
    );
}

/// Design test 12 (design section 3.1.3) over admission: a record naming a
/// head that does not write its subject is refused `Governance(InvalidSupersedes)`
/// and never stored.
#[test]
fn a_record_naming_a_head_that_does_not_write_its_subject_is_refused() {
    let owner = TestAccount::create("s46m-clock-owner");
    let member = TestAccount::create("s46m-clock-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let genesis = space_state(&owner, room_id)
        .genesis_operation_id()
        .expect("the Space's genesis");
    let honest = sign_space(&owner, room_id, &[rename(1)], 1_100)
        .pop()
        .expect("one route");
    let invalid = resigned(owner.device(), &honest, |header| {
        name_a_foreign_head(header, genesis);
    });
    let invalid_id = invalid.unsigned.operation_id;

    let report = admit(&owner, &member, room_id, vec![invalid]);
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(
        report.rejected.iter().any(|rejection| {
            rejection.operation_id == invalid_id
                && rejection.reason
                    == ScopedAdmissionRejectReason::Governance(
                        GovernanceRejectReason::InvalidSupersedes,
                    )
        }),
        "{report:?}"
    );
    assert!(!holds(&member, authoring::space_scope(room_id), invalid_id));
}

/// Erratum-level guard on eviction (ADR 0055 plan slice S46m): a rejected
/// Admin appointment of a member arrives with a kick of that member naming
/// it as authority; the transfer is refused and leaves the evaluator, so
/// the kick waits on it, pending and unstored, as on a device that never
/// saw the transfer. The owner's own kick of the member arriving later is
/// effective, and a reload from the store reads the same verdict and view.
#[test]
fn a_rejected_record_leaves_the_evaluator_and_decides_nothing() {
    let owner = TestAccount::create("s46m-evict-owner");
    let target = TestAccount::create("s46m-evict-target");
    let receiver = TestAccount::create("s46m-evict-receiver");
    let room_id = new_space(&owner, &[&target, &receiver], 1_000);
    join(&owner, &target, room_id, 1_020);
    join(&owner, &receiver, room_id, 1_060);
    import_space(&owner, &receiver, room_id);
    let membership = space_state(&owner, room_id)
        .membership(target.account_id())
        .expect("the target's membership");
    // An owner-only record that is no title record (ADR 0063 F7 refuses a
    // re-signed title record at admission, before governance).
    let transfer = RoomScopedControlAction::admin_appointed(
        &hub_core::room_scoped_control::RoomAdminAppointedAction {
            version: WireVersion::new(),
            subject_account_id: target.account_id(),
            subject_membership_operation_id: membership,
            ext: Default::default(),
        },
    )
    .expect("encode the appointment");
    let honest = sign_space(&owner, room_id, &[transfer], 1_100)
        .pop()
        .expect("one transfer");
    // The honest transfer is never committed: the owner's evaluator drops it.
    governance::reload(&owner.app, room_id);
    let genesis = space_state(&owner, room_id)
        .genesis_operation_id()
        .expect("the Space's genesis");
    let rejected = resigned(owner.device(), &honest, |header| {
        name_a_foreign_head(header, genesis);
    });
    let rejected_id = rejected.unsigned.operation_id;
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, target.account_id(), 1_200)
        .expect("the owner kicks the target");
    let space = authoring::space_scope(room_id);
    let kick_operation = authoring::find_scope_operation(owner.app.store(), space, kick)
        .expect("read the owner's Space scope")
        .expect("the kick");
    let naming = resigned(owner.device(), &kick_operation, |header| {
        let mut authority = header.authority.clone().into_inner();
        authority.push(rejected_id);
        header.authority = BoundedVec::new(authority).expect("bound the authority");
    });
    let naming_id = naming.unsigned.operation_id;

    let report = admit(&owner, &receiver, room_id, vec![rejected, naming]);
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(
        report.rejected.iter().any(|rejection| {
            rejection.operation_id == rejected_id
                && matches!(rejection.reason, ScopedAdmissionRejectReason::Governance(_))
        }),
        "{report:?}"
    );
    assert!(
        report
            .pending
            .iter()
            .any(|pending| pending.operation_id == naming_id),
        "{report:?}"
    );
    assert!(!holds(&receiver, space, rejected_id));
    assert!(!holds(&receiver, space, naming_id));

    let report = admit(&owner, &receiver, room_id, vec![kick_operation]);
    assert!(report.admitted.contains(&kick), "{report:?}");
    let live = space_state(&receiver, room_id);
    assert!(live.is_effective(kick), "the owner's kick has effect");
    assert!(!live.is_member(target.account_id()));
    assert!(!live.is_admitted(naming_id));

    let accounts = [
        owner.account_id(),
        target.account_id(),
        receiver.account_id(),
    ];
    governance::reload(&receiver.app, room_id);
    let reloaded = space_state(&receiver, room_id);
    assert!(!Arc::ptr_eq(&live, &reloaded));
    assert_eq!(reloaded.is_effective(kick), live.is_effective(kick));
    assert_eq!(reloaded.denial(kick), live.denial(kick));
    assert_eq!(view_of(&reloaded, &accounts), view_of(&live, &accounts));
}

/// SW-16: has `account`'s store open its database again in place, as after
/// a disk that was full for a moment: a write that waits for the disk fails,
/// and the next store use opens the file again as the last durable commit
/// left it.
fn reopen_after_a_full_disk(account: &TestAccount) {
    let store = account.app.store();
    let reopens = store.database_reopens();
    store.set_disk_full_for_test(true);
    assert!(
        store.sync_room_scoped_last_seen().is_err(),
        "the disk is full"
    );
    store.set_disk_full_for_test(false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while store.database_reopens() == reopens {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again: {:?}",
            store.database_reopen_error()
        );
        let _ = store.relayed_dirty_since();
        let _ = store.database_generation();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// SW-16: the store opens its database again in place after an I/O error,
/// losing every relayed commit not on disk yet -- here a governance record
/// the receiver admitted from a peer. The room's evaluator is loaded again
/// from the store, as at a restart, once, on its next use: a record resting
/// on the lost one is judged against what the store holds, so it waits on
/// it unstored, and both are admitted once the lost record comes back, as
/// sync brings it.
#[test]
fn a_store_reopen_reloads_governance_without_the_records_it_lost() {
    let owner = TestAccount::create("sw16-gov-owner");
    let receiver = TestAccount::create("sw16-gov-receiver");
    let room_id = space_with_member(&owner, &receiver, 1_000);
    receiver
        .app
        .store()
        .flush_relayed_admissions()
        .expect("put the receiver's Space on disk");
    let mut authored = author(&owner, room_id, &[role(1), role(2)], 1_100);
    let dependent = authored.pop().expect("the second role");
    let lost = authored.pop().expect("the first role");
    let (lost_id, dependent_id) = (lost.unsigned.operation_id, dependent.unsigned.operation_id);
    assert_eq!(
        dependent.unsigned.id_body.previous_operation_id,
        Some(lost_id),
        "the second role rests on the first"
    );
    let space = authoring::space_scope(room_id);

    let report = admit(&owner, &receiver, room_id, vec![lost.clone()]);
    assert_eq!(report.admitted, vec![lost_id], "{report:?}");
    assert!(space_state(&receiver, room_id).is_effective(lost_id));
    reopen_after_a_full_disk(&receiver);
    assert!(
        !holds(&receiver, space, lost_id),
        "the reopen lost the relayed record"
    );

    let loads = governance::loads(&receiver.app);
    let report = admit(&owner, &receiver, room_id, vec![dependent]);
    assert!(
        report.admitted.is_empty(),
        "a record resting on the lost one was judged against it: {report:?}"
    );
    assert!(
        report
            .pending
            .iter()
            .any(|pending| pending.operation_id == dependent_id),
        "{report:?}"
    );
    assert!(!holds(&receiver, space, dependent_id));
    assert!(!space_state(&receiver, room_id).is_admitted(lost_id));
    assert_eq!(
        governance::loads(&receiver.app),
        loads + 1,
        "the evaluator is loaded again once, from the store"
    );

    admit(&owner, &receiver, room_id, vec![lost]);
    assert!(holds(&receiver, space, lost_id));
    assert!(holds(&receiver, space, dependent_id));
    let live = space_state(&receiver, room_id);
    assert!(live.is_effective(lost_id));
    assert!(live.is_effective(dependent_id));
    let accounts = [owner.account_id(), receiver.account_id()];
    governance::reload(&receiver.app, room_id);
    assert_eq!(
        view_of(&space_state(&receiver, room_id), &accounts),
        view_of(&live, &accounts)
    );
}

/// SW-16: a writer whose changes to the room's evaluator have not landed
/// when the store opens its database again in place cannot go on with them:
/// each later use of its own is refused, never served by an evaluator
/// loaded afresh without them, and once it lets go of the room's lock the
/// next use loads the room from the store, holding nothing of them.
#[test]
fn a_store_reopen_refuses_a_writers_changes_that_did_not_land() {
    let owner = TestAccount::create("sw16-writer-owner");
    let member = TestAccount::create("sw16-writer-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let lock = owner
        .app
        .scoped_rooms()
        .room_owner(room_id)
        .expect("the room's lock");
    let held = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let signed = sign_space(&owner, room_id, &[role(1)], 1_100)
        .pop()
        .expect("one role");
    reopen_after_a_full_disk(&owner);
    for _ in 0..2 {
        assert!(
            matches!(
                governance::state(&owner.app, room_id),
                Err(super::ScopedRoomError::StoreReopened)
            ),
            "the writer goes on with changes resting on a lost generation"
        );
    }
    drop(held);
    let loads = governance::loads(&owner.app);
    let state = space_state(&owner, room_id);
    assert_eq!(governance::loads(&owner.app), loads + 1);
    assert!(!state.is_admitted(signed.unsigned.operation_id));
    assert!(!holds(
        &owner,
        authoring::space_scope(room_id),
        signed.unsigned.operation_id
    ));
}

/// The evaluator's removal and the rejection budget (ADR 0055 plan slice
/// S46m): a member floods the owner, over its session, with 1,000 signed
/// governance records the owner's evaluator rejects for a named head that does
/// not write their subject. Each rejected record leaves the evaluator with no
/// reload -- counted through the test hook -- until the member has spent
/// `governance::REJECTION_BUDGET`, in the first batch; the rest of it, and
/// every later batch, is dropped unjudged.
/// Nothing is stored, and the evaluator equals one loaded afresh.
#[test]
fn a_flood_of_rejected_records_costs_no_reload() {
    const FLOOD: usize = 1_000;
    const BATCH: usize = 50;
    let owner = TestAccount::create("s46m-flood-owner");
    let member = TestAccount::create("s46m-flood-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let_members_rename(&owner, &member, room_id, 1_050);
    let genesis = space_state(&member, room_id)
        .genesis_operation_id()
        .expect("the Space's genesis");
    let honest = sign_space(&member, room_id, &[rename(1)], 1_100)
        .pop()
        .expect("one route");
    governance::reload(&member.app, room_id);
    let flood: Vec<SignedRoomScopedOperation> = (0..FLOOD)
        .map(|index| {
            let raise = u64::try_from(index).expect("an index") + 1;
            resigned_at(member.device(), &honest, raise, |header| {
                name_a_foreign_head(header, genesis);
            })
        })
        .collect();
    let accounts = [owner.account_id(), member.account_id()];
    let before = view_of(&space_state(&owner, room_id), &accounts);
    let verdicts = governance::verdicts(&owner.app, room_id).expect("read the verdicts");
    let loads = governance::loads(&owner.app);

    let rooms = owner.app.scoped_rooms();
    let (mut judged, mut throttled) = (0, 0);
    for batch in flood.chunks(BATCH) {
        let report = rooms
            .admit_batch_from_peer(room_id, batch.to_vec(), Vec::new(), member.account_id())
            .expect("admit the batch");
        assert!(report.admitted.is_empty(), "{report:?}");
        assert!(report.pending.is_empty(), "{report:?}");
        assert_eq!(report.rejected.len(), batch.len(), "{report:?}");
        for rejection in &report.rejected {
            match &rejection.reason {
                ScopedAdmissionRejectReason::Governance(_) => judged += 1,
                ScopedAdmissionRejectReason::GovernanceThrottled => throttled += 1,
                other => panic!("an unexpected rejection: {other:?}"),
            }
        }
    }
    let budget = usize::try_from(governance::REJECTION_BUDGET).expect("a budget");
    assert_eq!(judged, budget, "only the budget is judged");
    assert_eq!(throttled, FLOOD - budget);
    assert_eq!(
        governance::loads(&owner.app),
        loads,
        "a rejected record costs no reload"
    );
    let space = authoring::space_scope(room_id);
    assert!(
        flood
            .iter()
            .all(|operation| !holds(&owner, space, operation.unsigned.operation_id))
    );
    assert_eq!(
        governance::verdicts(&owner.app, room_id).expect("read the verdicts"),
        verdicts
    );
    assert_eq!(view_of(&space_state(&owner, room_id), &accounts), before);

    governance::reload(&owner.app, room_id);
    assert_eq!(
        governance::verdicts(&owner.app, room_id).expect("read the verdicts again"),
        verdicts
    );
    assert_eq!(view_of(&space_state(&owner, room_id), &accounts), before);
}

/// SC-04/SP-06: a refused record that was the use case's only uncommitted
/// one leaves the evaluator as one that never saw it, so letting go of the
/// room's lock does not reload the whole room.
#[test]
fn a_refused_record_does_not_reload_the_room() {
    let owner = TestAccount::create("sp06-refused-owner");
    let member = TestAccount::create("sp06-refused-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    space_state(&member, room_id);
    let loads = governance::loads(&member.app);
    // A member without `CREATE_INVITES` runs a use case that signs one
    // governance record; the evaluator refuses it.
    let refused = member.app.scoped_rooms().invite(
        member.device(),
        room_id,
        AccountId::from_bytes([91; 32]),
        1_100,
    );
    assert!(
        matches!(
            refused,
            Err(crate::scoped_room::ScopedRoomError::Rejected(_))
        ),
        "{refused:?}"
    );
    let live = space_state(&member, room_id);
    assert_eq!(
        governance::loads(&member.app),
        loads,
        "a refused sole record costs no reload"
    );
    governance::reload(&member.app, room_id);
    let reloaded = space_state(&member, room_id);
    assert_eq!(live.first_difference(&reloaded), None);
}

/// A refusal after an earlier record of the same use case was signed leaves
/// that record uncommitted, so letting go of the room's lock still reloads:
/// only a reload is certainly equal to the store.
#[test]
fn a_refusal_after_a_signed_record_still_reloads() {
    let owner = TestAccount::create("sp06-signed-owner");
    let member = TestAccount::create("sp06-signed-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let_members_rename(&owner, &member, room_id, 1_050);
    space_state(&member, room_id);
    let author = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the member's authority");
    let space = authoring::space_scope(room_id);
    let loads = governance::loads(&member.app);
    {
        let room_owner = member.app.scoped_rooms().room_owner(room_id).unwrap();
        let _held = room_owner.lock().unwrap();
        let signed = governance::sign(
            &member.app,
            member.device(),
            space,
            &author,
            &rename(1),
            &[],
            1_100,
        )
        .expect("the member may rename");
        let refused = governance::sign(
            &member.app,
            member.device(),
            space,
            &author,
            &role(1),
            &[signed],
            1_110,
        );
        assert!(
            matches!(
                refused,
                Err(crate::scoped_room::ScopedRoomError::Rejected(_))
            ),
            "{refused:?}"
        );
    }
    space_state(&member, room_id);
    assert_eq!(
        governance::loads(&member.app),
        loads + 1,
        "an earlier signed record makes the refusal reload once"
    );
}

/// The rejection budget through the pending buffer (ADR 0055 plan slice
/// S46m, wave-3 review B2): a member pushes the owner 100 records that wait
/// on a route of its the owner lacks, then the route. The route is admitted
/// and releases the 100 in one batch, which the owner's evaluator rejects
/// for a named head that does not write their subject: they are charged to the
/// member that pushed them as they are judged, so no more than
/// `governance::REJECTION_BUDGET` are judged and the rest are dropped
/// unjudged, not rejected as governance; the member's next record is dropped
/// too, and none cost a reload.
#[test]
fn rejections_released_from_the_pending_buffer_spend_their_pushers_budget() {
    const STAGED: usize = 100;
    let owner = TestAccount::create("s46m-staged-owner");
    let member = TestAccount::create("s46m-staged-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let_members_rename(&owner, &member, room_id, 1_050);
    let genesis = space_state(&owner, room_id)
        .genesis_operation_id()
        .expect("the Space's genesis");
    let mut routes = sign_space(&member, room_id, &[rename(1), rename(2)], 1_100);
    governance::reload(&member.app, room_id);
    let next = routes.pop().expect("the second route");
    let first = routes.pop().expect("the first route");
    let first_id = first.unsigned.operation_id;
    let invalid = |raise: u64| {
        resigned_at(member.device(), &next, raise, |header| {
            name_a_foreign_head(header, genesis);
        })
    };
    let staged: Vec<SignedRoomScopedOperation> = (0..STAGED)
        .map(|index| invalid(u64::try_from(index).expect("an index") + 1))
        .collect();
    space_state(&owner, room_id);
    let loads = governance::loads(&owner.app);
    let rooms = owner.app.scoped_rooms();

    let report = rooms
        .admit_batch_from_peer(room_id, staged.clone(), Vec::new(), member.account_id())
        .expect("stage the records");
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), STAGED, "{report:?}");

    let report = rooms
        .admit_batch_from_peer(room_id, vec![first], Vec::new(), member.account_id())
        .expect("release the records");
    assert!(report.admitted.contains(&first_id), "{report:?}");
    let (mut judged, mut dropped) = (BTreeSet::new(), BTreeSet::new());
    for rejection in &report.rejected {
        match &rejection.reason {
            ScopedAdmissionRejectReason::Governance(_) => judged.insert(rejection.operation_id),
            ScopedAdmissionRejectReason::GovernanceThrottled => {
                dropped.insert(rejection.operation_id)
            }
            other => panic!("an unexpected rejection: {other:?}"),
        };
    }
    let budget = usize::try_from(governance::REJECTION_BUDGET).expect("a budget");
    assert_eq!(judged.len(), budget, "{report:?}");
    assert_eq!(dropped.len(), STAGED - budget, "{report:?}");
    let staged_ids: BTreeSet<RoomOperationId> = staged
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let released: BTreeSet<RoomOperationId> = judged.union(&dropped).copied().collect();
    assert_eq!(released, staged_ids);

    let late = invalid(1_000);
    let late_id = late.unsigned.operation_id;
    let report = rooms
        .admit_batch_from_peer(room_id, vec![late], Vec::new(), member.account_id())
        .expect("admit one more");
    assert_eq!(
        report.rejected,
        vec![ScopedAdmissionRejection {
            operation_id: late_id,
            reason: ScopedAdmissionRejectReason::GovernanceThrottled,
        }]
    );
    assert_eq!(
        governance::loads(&owner.app),
        loads,
        "a rejected record costs no reload"
    );
    let space = authoring::space_scope(room_id);
    assert!(holds(&owner, space, first_id));
    assert!(
        staged
            .iter()
            .all(|operation| !holds(&owner, space, operation.unsigned.operation_id))
    );
}

/// Design test 12 (design section 3.1.3) over admission: a record that
/// leaves out a head it had seen is admitted and only concurrent with it --
/// both stand, both are the subject's heads, and the setting reads by the
/// conflict order: an Admin's topic that omits the owner's, though written
/// after it, loses to it on the owner's precedence.
#[test]
fn a_record_omitting_a_seen_head_is_only_concurrent_with_it() {
    let owner = TestAccount::create("s46m-omit-owner");
    let member = TestAccount::create("s46m-omit-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a channel");
    rooms
        .appoint_admin(owner.device(), room_id, member.account_id(), 1_110)
        .expect("appoint the member Admin");
    let owners = rooms
        .update_channel(
            owner.device(),
            room_id,
            channel_id,
            None,
            Some("the owner's topic"),
            None,
            1_120,
        )
        .expect("the owner sets the topic");
    let channel = authoring::channel_scope(room_id, channel_id);
    import_space(&owner, &member, room_id);
    import_scope(&owner, &member, room_id, channel);

    let topic = SubjectKey::ChannelField {
        channel_id,
        field: ChannelField::Topic,
    };
    let action = RoomChannelUpdatedAction {
        version: WireVersion::new(),
        name: None,
        topic: Some(RoomChannelTopic::new("the Admin's topic".to_owned()).expect("a topic")),
        icon: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_updated(&action).expect("encode the update");
    let author = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the member's authority");
    let honest = governance::sign(
        &member.app,
        member.device(),
        channel,
        &author,
        &control,
        &[],
        1_200,
    )
    .expect("the Admin sets the topic");
    let honest_record = decode_governance_record(&honest).expect("decode the record");
    let honest_write = honest_record
        .header
        .writes
        .as_slice()
        .iter()
        .find(|write| write.subject == topic)
        .expect("the update writes the topic");
    assert_eq!(honest_write.supersedes.as_slice(), &[owners]);
    let omitting = resigned(member.device(), &honest, |header| {
        let mut writes = header.writes.clone().into_inner();
        for write in writes.iter_mut().filter(|write| write.subject == topic) {
            write.supersedes = BoundedVec::new(Vec::new()).expect("supersede nothing");
        }
        header.writes = BoundedVec::new(writes).expect("bound the writes");
    });
    let omitting_id = omitting.unsigned.operation_id;

    let report = admit(&member, &owner, room_id, vec![omitting]);
    assert_eq!(report.admitted, vec![omitting_id], "{report:?}");
    let state = space_state(&owner, room_id);
    assert!(state.is_effective(owners));
    assert!(state.is_effective(omitting_id));
    let mut heads = vec![owners, omitting_id];
    heads.sort_unstable();
    assert_eq!(subject_heads(&owner, channel, &topic), heads);
    let shown = state
        .channel(channel_id)
        .and_then(|general| general.topic.as_ref())
        .map(|text| text.as_str().to_owned());
    assert_eq!(shown.as_deref(), Some("the owner's topic"));
}

/// Design test 12 (design section 3.1.10, erratum E6) over admission: a
/// kicked member's Space-scope records above the kick's frontier are stored,
/// without effect, up to `hub_room::REMOVED_CHAIN_BOUND`, one by one as they
/// arrive, and the next is refused `RefusedAboveCut`, never stored.
#[test]
fn a_removed_members_records_past_the_store_bound_are_refused() {
    let owner = TestAccount::create("s46m-bound-owner");
    let member = TestAccount::create("s46m-bound-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let_members_rename(&owner, &member, room_id, 1_050);
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 1_100)
        .expect("the owner kicks the member");
    let controls: Vec<RoomScopedControlAction> = (0..=REMOVED_CHAIN_BOUND).map(rename).collect();
    let routes = author(&member, room_id, &controls, 1_200);

    let space = authoring::space_scope(room_id);
    let mut stored = Vec::new();
    for (index, operation) in routes.into_iter().enumerate() {
        let operation_id = operation.unsigned.operation_id;
        let report = admit(&member, &owner, room_id, vec![operation]);
        if index < REMOVED_CHAIN_BOUND {
            assert_eq!(
                report.admitted,
                vec![operation_id],
                "record {index}: {report:?}"
            );
            stored.push(operation_id);
        } else {
            assert!(report.admitted.is_empty(), "{report:?}");
            assert!(
                report.rejected.iter().any(|rejection| {
                    rejection.operation_id == operation_id
                        && rejection.reason == ScopedAdmissionRejectReason::RefusedAboveCut
                }),
                "{report:?}"
            );
            assert!(!holds(&owner, space, operation_id));
        }
    }
    let state = space_state(&owner, room_id);
    assert!(
        stored
            .iter()
            .all(|operation_id| state.is_admitted(*operation_id)
                && !state.is_effective(*operation_id))
    );
}

/// Design test 23 (errata E2 and E3) over admission: two apps admitting the
/// same kick and its causal past -- one in a single batch as stored, the
/// other newest first, two records at a time -- store identical frontiers
/// rows for it, and every chain of its causal past is in them with exactly
/// its maximal operations: two for the member's forked chain.
#[test]
fn derived_frontier_is_deterministic() {
    let owner = TestAccount::create("s46m-frontier-owner");
    let member = TestAccount::create("s46m-frontier-member");
    let first = TestAccount::create("s46m-frontier-first");
    let second = TestAccount::create("s46m-frontier-second");
    let room_id = new_space(&owner, &[&member, &first, &second], 1_000);
    join(&owner, &member, room_id, 1_020);
    // A chain the kick's rules never read by chain: `first`'s join.
    join(&owner, &first, room_id, 1_050);
    let_members_rename(&owner, &member, room_id, 1_080);
    let routes = forked_routes(&member, room_id, 1_100).to_vec();
    let report = admit(&member, &owner, room_id, routes);
    assert_eq!(report.admitted.len(), 3, "{report:?}");
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 1_200)
        .expect("the owner kicks the member");
    let space = authoring::space_scope(room_id);
    let history = authoring::fetch_scope_operations(owner.app.store(), space)
        .expect("read the owner's Space scope");

    let report = admit(&owner, &first, room_id, history.clone());
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    let mut newest_first = history.clone();
    newest_first.reverse();
    for batch in newest_first.chunks(2) {
        let report = admit(&owner, &second, room_id, batch.to_vec());
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    for receiver in [&first, &second] {
        assert!(space_state(receiver, room_id).denial(kick).is_some());
    }

    let rows = frontier_rows(&first, room_id, Some(kick));
    assert_eq!(frontier_rows(&second, room_id, Some(kick)), rows);
    // A kick keeps only the chains its rules read by chain (the kicked
    // member's, those founding or denying it, and loss authors'); each one
    // it keeps is exact.
    let expected = expected_frontier(&history, kick);
    assert!(rows.iter().all(|row| expected.contains(row)), "{rows:?}");
    assert!(
        rows.len() < expected.len(),
        "{} of {}",
        rows.len(),
        expected.len()
    );
    assert!(
        rows.iter().any(|(_, value)| value.len() == 8 + 2 * 32),
        "the member's forked chain has two maximal records"
    );
}

/// Two apps fed the same governance history -- a Space with members, a role
/// and its assignment, a private channel with access grants, a leave and a
/// kick -- one in a single batch, the other newest first, three records at
/// a time, reach equal verdicts (governance records rows), frontiers
/// (governance frontiers rows) and views (the governance reads).
#[test]
fn one_history_in_any_order_gives_equal_verdicts_frontiers_and_views() {
    let owner = TestAccount::create("s46m-order-owner");
    let bob = TestAccount::create("s46m-order-bob");
    let carol = TestAccount::create("s46m-order-carol");
    let dave = TestAccount::create("s46m-order-dave");
    let first = TestAccount::create("s46m-order-first");
    let second = TestAccount::create("s46m-order-second");
    let room_id = new_space(&owner, &[&bob, &carol, &dave, &first, &second], 1_000);
    let mut step_ms = 1_020;
    for member in [&bob, &carol, &dave] {
        join(&owner, member, room_id, step_ms);
        step_ms += 40;
    }
    let rooms = owner.app.scoped_rooms();
    let moderators = rooms
        .define_role(
            owner.device(),
            room_id,
            "moderators",
            RoomPermissions::MANAGE_CHANNELS,
            Default::default(),
            1_200,
        )
        .expect("define a role");
    rooms
        .assign_role(owner.device(), room_id, moderators, bob.account_id(), 1_210)
        .expect("assign the role to bob");
    let grantee = |account: &TestAccount| RoomChannelAccessGrantee::Member {
        account_id: account.account_id(),
        membership_operation_id: space_state(&owner, room_id)
            .membership(account.account_id())
            .expect("a current member"),
    };
    let staff = rooms
        .create_channel_with_access(
            owner.device(),
            room_id,
            "staff",
            &[
                (grantee(&bob), RoomChannelAccessMode::READ_WRITE),
                (grantee(&carol), RoomChannelAccessMode::READ_ONLY),
            ],
            1_220,
        )
        .expect("create a private channel");
    let space = authoring::space_scope(room_id);
    let channel = authoring::channel_scope(room_id, staff);
    import_space(&owner, &carol, room_id);
    import_scope(&owner, &carol, room_id, channel);
    carol
        .app
        .scoped_rooms()
        .leave_space(carol.device(), room_id, 1_300)
        .expect("carol leaves");
    import_space(&carol, &owner, room_id);
    import_scope(&carol, &owner, room_id, channel);
    rooms
        .kick_member(owner.device(), room_id, dave.account_id(), 1_400)
        .expect("the owner kicks dave");

    let mut history =
        authoring::fetch_scope_operations(owner.app.store(), space).expect("read the Space");
    history.extend(
        authoring::fetch_scope_operations(owner.app.store(), channel).expect("read the channel"),
    );
    let report = admit(&owner, &first, room_id, history.clone());
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    let mut newest_first = history.clone();
    newest_first.reverse();
    for batch in newest_first.chunks(3) {
        let report = admit(&owner, &second, room_id, batch.to_vec());
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    let verdicts = record_rows(&first, room_id);
    assert_eq!(verdicts.len(), history.len());
    assert_eq!(record_rows(&second, room_id), verdicts);
    let frontiers = frontier_rows(&first, room_id, None);
    assert!(
        !frontiers.is_empty(),
        "the leave and the kick have frontiers"
    );
    assert_eq!(frontier_rows(&second, room_id, None), frontiers);
    let accounts = [
        owner.account_id(),
        bob.account_id(),
        carol.account_id(),
        dave.account_id(),
    ];
    let first_state = space_state(&first, room_id);
    let view = view_of(&first_state, &accounts);
    assert_eq!(view_of(&space_state(&second, room_id), &accounts), view);
    assert!(!first_state.is_member(carol.account_id()));
    assert!(!first_state.is_member(dave.account_id()));
    assert!(
        first_state
            .member_roles(bob.account_id())
            .contains(&moderators)
    );
    assert_eq!(
        first_state.channel_access(bob.account_id(), staff),
        Some(RoomChannelAccessMode::READ_WRITE)
    );
}

/// The cost guard on message delivery: in a Space holding 1,500 governance
/// records, admitting 1,000 messages another member wrote, in batches,
/// builds no governance state -- counted through the test hook, never by
/// time -- and admitting one governance record builds it at most once
/// before the next read returns.
#[test]
fn admitting_messages_builds_no_governance_state() {
    const GOVERNANCE_RECORDS: usize = 1_500;
    const MESSAGES: u64 = 1_000;
    const MESSAGE_BATCH: usize = 100;
    let owner = TestAccount::create("s46m-cost-owner");
    let member = TestAccount::create("s46m-cost-member");
    // A burst past the rate limit on purpose; the pacing rules have tests of their own.
    for account in [&owner, &member] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let room_id = space_with_member(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a channel");
    import_space(&owner, &member, room_id);
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    // The channel's key rides the owner's lane (ADR 0055 plan slice S46a).
    let owner_membership = space_state(&owner, room_id)
        .channel_lane_basis(channel_id, owner.account_id())
        .expect("the owner reads the channel");
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::writer_scope(room_id, channel_id, owner.account_id(), owner_membership),
    );
    let controls: Vec<RoomScopedControlAction> = (0..GOVERNANCE_RECORDS).map(role).collect();
    author(&owner, room_id, &controls, 1_200);
    assert!(space_state(&owner, room_id).roles().count() >= GOVERNANCE_RECORDS);
    let builds = governance::state_builds(&owner.app);

    let member_rooms = member.app.scoped_rooms();
    member_rooms
        .ensure_writer_lane(member.device(), room_id, channel_id, 2_000)
        .expect("open the member's writer lane");
    for index in 0..MESSAGES {
        member_rooms
            .send_text(member.device(), room_id, channel_id, "hello", 2_001 + index)
            .expect("send a message");
    }
    let membership = space_state(&member, room_id)
        .channel_lane_basis(channel_id, member.account_id())
        .expect("the member reads the channel");
    let lane = authoring::writer_scope(room_id, channel_id, member.account_id(), membership);
    let mut lane_operations = authoring::fetch_scope_operations(member.app.store(), lane)
        .expect("read the member's lane");
    lane_operations.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    for batch in lane_operations.chunks(MESSAGE_BATCH) {
        let report = admit(&member, &owner, room_id, batch.to_vec());
        assert_eq!(report.admitted.len(), batch.len(), "{report:?}");
    }
    assert_eq!(
        governance::state_builds(&owner.app),
        builds,
        "admitting messages built a governance state"
    );

    let_members_rename(&owner, &member, room_id, 3_050);
    let builds = governance::state_builds(&owner.app);
    let route = advertise(&member, room_id, 1, 3_100);
    let route_id = route.unsigned.operation_id;
    let report = admit(&member, &owner, room_id, vec![route]);
    assert!(report.admitted.contains(&route_id), "{report:?}");
    assert!(space_state(&owner, room_id).is_effective(route_id));
    assert!(
        governance::state_builds(&owner.app) <= builds + 1,
        "one governance record built the state more than once"
    );
}

/// The cost guards on the governance tables: after a history of a few
/// hundred governance records, admitting one more writes rows for itself
/// alone -- at most `RECORD_ROW_BOUND` of them, whatever the history -- and
/// dropping the room's evaluator makes the next read rebuild it from the
/// governance records rows in one pass, to the same state.
#[test]
fn one_more_record_writes_its_own_rows_and_a_reload_rebuilds_the_same_state() {
    const HISTORY_RECORDS: usize = 300;
    let owner = TestAccount::create("s46m-rows-owner");
    let member = TestAccount::create("s46m-rows-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let controls: Vec<RoomScopedControlAction> = (0..HISTORY_RECORDS).map(role).collect();
    author(&owner, room_id, &controls, 1_100);
    let_members_rename(&owner, &member, room_id, 1_900);
    assert!(record_rows(&owner, room_id).len() > HISTORY_RECORDS);

    let route = advertise(&member, room_id, 1, 2_000);
    let route_id = route.unsigned.operation_id;
    let report = admit(&member, &owner, room_id, vec![route]);
    assert!(report.admitted.contains(&route_id), "{report:?}");
    let revision = owner
        .app
        .store()
        .room_scoped_revision(room_id)
        .expect("read the revision");
    let rows = governance::rows(&owner.app, room_id, &[route_id], &BTreeSet::new(), revision)
        .expect("the record's rows");
    assert!(
        rows.len() <= RECORD_ROW_BOUND,
        "one record wrote {} rows",
        rows.len()
    );

    let accounts = [owner.account_id(), member.account_id()];
    let before = space_state(&owner, room_id);
    let builds = governance::state_builds(&owner.app);
    governance::reload(&owner.app, room_id);
    let after = space_state(&owner, room_id);
    assert_eq!(
        governance::state_builds(&owner.app),
        builds + 1,
        "the reload rebuilds the state once"
    );
    assert!(!Arc::ptr_eq(&before, &after));
    assert_eq!(view_of(&after, &accounts), view_of(&before, &accounts));
    assert!(after.is_effective(route_id));
}

/// SC-16: a load decodes each stored record's body once, whatever the
/// history, instead of once per check it runs.
#[test]
fn a_load_decodes_each_governance_record_once() {
    let owner = TestAccount::create("s46m-load-decodes-owner");
    let member = TestAccount::create("s46m-load-decodes-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let controls: Vec<RoomScopedControlAction> = (0..40).map(role).collect();
    author(&owner, room_id, &controls, 1_100);
    let stored = record_rows(&owner, room_id).len();
    assert!(stored > controls.len(), "the fixture has a history");

    governance::reload(&owner.app, room_id);
    let decoded = governance::load_record_decodes(&owner.app);
    let _ = space_state(&owner, room_id);
    assert_eq!(
        governance::load_record_decodes(&owner.app) - decoded,
        stored as u64,
        "one decode per stored record"
    );
}

/// The admission clock (`governance::set_admission_clock`): a record dated
/// more than `hub_room::FUTURE_DATED_MS` ahead of it waits in the pending
/// buffer, not stored, and once the clock moves forward and the room's
/// evaluator reloads, an admission retries it and stores it.
#[test]
fn future_dated_governance_waits_for_the_clock() {
    const CLOCK_MS: u64 = 10_000;
    let owner = TestAccount::create("s46m-clock-wait-owner");
    let member = TestAccount::create("s46m-clock-wait-member");
    governance::set_admission_clock(&member.app, CLOCK_MS);
    let room_id = space_with_member(&owner, &member, 1_000);
    let later_ms = CLOCK_MS + FUTURE_DATED_MS + 1;
    owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "Later", later_ms)
        .expect("create a category dated ahead");
    let space = authoring::space_scope(room_id);
    let dated = authoring::fetch_scope_operations(owner.app.store(), space)
        .expect("read the owner's Space scope")
        .into_iter()
        .find(|operation| operation.unsigned.id_body.created_at_ms == later_ms)
        .expect("the dated record");
    let dated_id = dated.unsigned.operation_id;

    let report = admit(&owner, &member, room_id, vec![dated]);
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(
        report
            .pending
            .iter()
            .any(|pending| pending.operation_id == dated_id),
        "{report:?}"
    );
    assert!(!holds(&member, space, dated_id));

    governance::set_admission_clock(&member.app, later_ms);
    governance::reload(&member.app, room_id);
    let report = member
        .app
        .scoped_rooms()
        .admit_batch(room_id, Vec::new(), Vec::new())
        .expect("retry the pending buffer");
    assert!(report.admitted.contains(&dated_id), "{report:?}");
    assert!(holds(&member, space, dated_id));
    assert!(space_state(&member, room_id).is_effective(dated_id));
}

/// The ids of `account`'s Space scope records of `room_id`.
fn space_ids(account: &TestAccount, room_id: RoomId) -> BTreeSet<RoomOperationId> {
    authoring::fetch_scope_operations(account.app.store(), authoring::space_scope(room_id))
        .expect("read the Space scope")
        .into_iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect()
}

/// CLK-1 / SP-5: a governance act signed while the owner's clock was years
/// ahead does not wedge the owner's chain once the clock is set right and
/// our servers agree on the time. The
/// next act is signed within the corrected clock, rests on nothing dated past
/// it, has effect on the owner's own device after a restart, and the member
/// admits it at once; the act after it chains on it. The far-dated record
/// stays held by both until its time.
#[test]
fn a_governance_act_on_a_clock_far_ahead_does_not_wedge_the_chain() {
    const NOW_MS: u64 = 10_000_000;
    const FAR_MS: u64 = NOW_MS + 4 * 365 * 24 * 60 * 60 * 1_000;
    let owner = TestAccount::create("clk1-wedge-owner");
    let member = TestAccount::create("clk1-wedge-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();

    governance::set_admission_clock(&owner.app, FAR_MS);
    governance::reload(&owner.app, room_id);
    let before = space_ids(&owner, room_id);
    rooms
        .create_category(owner.device(), room_id, "Far", FAR_MS)
        .expect("act while the clock is far ahead");
    let far: Vec<RoomOperationId> = space_ids(&owner, room_id)
        .difference(&before)
        .copied()
        .collect();
    assert!(!far.is_empty());

    // The clock is set right and the app restarts.
    for account in [&owner, &member] {
        governance::set_admission_clock(&account.app, NOW_MS);
        governance::reload(&account.app, room_id);
    }
    // Our servers agree the corrected clock is right.
    owner.app.message_clock().set_for_test(0, NOW_MS);
    let before = space_ids(&owner, room_id);
    rooms
        .create_category(owner.device(), room_id, "Now", NOW_MS)
        .expect("act on the corrected clock");
    let now: Vec<RoomOperationId> = space_ids(&owner, room_id)
        .difference(&before)
        .copied()
        .collect();
    assert!(!now.is_empty());
    let space = authoring::space_scope(room_id);
    let signed =
        authoring::fetch_scope_operations(owner.app.store(), space).expect("read the Space scope");
    for operation in &signed {
        if now.contains(&operation.unsigned.operation_id) {
            assert!(
                operation.unsigned.id_body.created_at_ms <= NOW_MS + FUTURE_DATED_MS,
                "signed within the corrected clock"
            );
        }
    }
    let state = space_state(&owner, room_id);
    for id in &now {
        assert!(state.is_effective(*id), "effective on the owner's device");
    }

    let report = admit(&owner, &member, room_id, signed);
    for id in &now {
        assert!(report.admitted.contains(id), "{report:?}");
        assert!(space_state(&member, room_id).is_effective(*id));
    }
    for id in &far {
        assert!(!holds(&member, space, *id), "the far-dated record waits");
    }

    // The next act chains on the corrected one.
    owner.app.message_clock().set_for_test(0, NOW_MS);
    let before = space_ids(&owner, room_id);
    rooms
        .create_category(owner.device(), room_id, "Next", NOW_MS + 1_000)
        .expect("act again");
    let next: Vec<RoomOperationId> = space_ids(&owner, room_id)
        .difference(&before)
        .copied()
        .collect();
    let signed =
        authoring::fetch_scope_operations(owner.app.store(), space).expect("read the Space scope");
    let report = admit(&owner, &member, room_id, signed);
    for id in &next {
        assert!(report.admitted.contains(id), "{report:?}");
        assert!(space_state(&member, room_id).is_effective(*id));
    }
}

/// How many records `account`'s own device chain in `room_id`'s Space scope
/// holds beyond one per sequence: its forks.
fn own_forks(account: &TestAccount, room_id: RoomId) -> usize {
    let mut by_seq: BTreeMap<u64, usize> = BTreeMap::new();
    for operation in
        authoring::fetch_scope_operations(account.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope")
    {
        let body = &operation.unsigned.id_body;
        if body.author_account_id == account.account_id()
            && body.author_device_id == account.device().device_id()
        {
            *by_seq.entry(body.author_seq).or_default() += 1;
        }
    }
    by_seq.values().map(|count| count - 1).sum()
}

/// CLK-1, review MAJOR 2: after the recovery from a far-dated record, a
/// member naming the owner's newest record before each of its next acts does
/// not fork the owner's chain again: one fork in all, the chain goes on
/// linearly from the corrected branch.
#[test]
fn a_recovered_chain_forks_once_however_often_others_name_it() {
    const NOW_MS: u64 = 10_000_000;
    const FAR_MS: u64 = NOW_MS + 4 * 365 * 24 * 60 * 60 * 1_000;
    let owner = TestAccount::create("clk1-once-owner");
    let member = TestAccount::create("clk1-once-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let_members_rename(&owner, &member, room_id, 1_100);
    let rooms = owner.app.scoped_rooms();
    governance::set_admission_clock(&owner.app, FAR_MS);
    governance::reload(&owner.app, room_id);
    rooms
        .create_category(owner.device(), room_id, "Far", FAR_MS)
        .expect("act while the clock is far ahead");
    for account in [&owner, &member] {
        governance::set_admission_clock(&account.app, NOW_MS);
        governance::reload(&account.app, room_id);
    }
    for round in 0..4_u64 {
        owner.app.message_clock().set_for_test(0, NOW_MS);
        rooms
            .create_category(
                owner.device(),
                room_id,
                &format!("Now {round}"),
                NOW_MS + round * 1_000,
            )
            .expect("act on the corrected clock");
        import_space(&owner, &member, room_id);
        // The member names the owner's newest record before its next act.
        let renamed = author(
            &member,
            room_id,
            &[rename(usize::try_from(round).unwrap())],
            NOW_MS + round * 1_000 + 500,
        );
        let report = admit(&member, &owner, room_id, renamed);
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    assert_eq!(
        own_forks(&owner, room_id),
        1,
        "one fork, at the far-dated record"
    );
}

/// CLK-2, review MAJOR 1: a hostile server pair agreeing on a time eighty
/// years ahead does not move the evaluator's clock past the raw clock plus a
/// day and the slack, so nothing dated further ahead can be admitted; and once
/// the offset lapses, the evaluator judges on the raw clock again.
#[test]
fn a_hostile_server_time_moves_admission_a_day_at_most_and_lapses() {
    const NOW_MS: u64 = 2_000_000_000_000;
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
    let owner = TestAccount::create("clk2-hostile-owner");
    let member = TestAccount::create("clk2-hostile-member");
    let room_id = space_with_member(&owner, &member, NOW_MS - DAY_MS);
    let_members_rename(&owner, &member, room_id, NOW_MS - DAY_MS + 100);
    governance::set_admission_clock(&member.app, NOW_MS);
    governance::reload(&member.app, room_id);
    let eighty_years = i64::try_from(80 * 365 * DAY_MS).unwrap();
    member
        .app
        .message_clock()
        .set_for_test(eighty_years, NOW_MS);
    author(&member, room_id, &[rename(1)], NOW_MS);
    let held = governance::evaluator_now_ms(&member.app, room_id).expect("the room is loaded");
    assert!(
        held <= NOW_MS + DAY_MS + FUTURE_DATED_MS,
        "a hostile offset moved the evaluator to {held}"
    );
    // A plausible offset moves it, and a lapsed one leaves nothing of it behind.
    member
        .app
        .message_clock()
        .set_for_test(i64::try_from(DAY_MS / 2).unwrap(), NOW_MS);
    governance::reload(&member.app, room_id);
    let _ = space_state(&member, room_id);
    assert!(governance::evaluator_now_ms(&member.app, room_id).unwrap() >= NOW_MS + DAY_MS / 2);
    member.app.message_clock().clear_for_test();
    let _ = space_state(&member, room_id);
    let held = governance::evaluator_now_ms(&member.app, room_id).expect("the room is loaded");
    assert!(
        held <= NOW_MS + FUTURE_DATED_MS,
        "the evaluator kept a server-derived clock: {held}"
    );
}

/// CLK-2: a device whose clock fell most of a day behind after it held the
/// Space keeps authoring governance once our servers agree on the time (an
/// offset of a day or more is never applied, review MAJOR 1): the record it signs rests on the Space's real-time records, its own
/// evaluator judges it against the agreed time instead of holding it, and
/// the member admits it.
#[test]
fn a_clock_far_behind_authors_governance_on_the_agreed_time() {
    const NOW_MS: u64 = 2_000_000_000_000;
    const BEHIND_BY_MS: u64 = 20 * 60 * 60 * 1_000;
    let owner = TestAccount::create("clk2-behind-owner");
    let member = TestAccount::create("clk2-behind-member");
    let room_id = space_with_member(&owner, &member, NOW_MS);
    let behind_ms = NOW_MS - BEHIND_BY_MS;
    governance::set_admission_clock(&owner.app, behind_ms);
    governance::reload(&owner.app, room_id);
    // Without our servers the clock cannot be told wrong: the act is refused
    // politely and nothing is signed, never a chain restarted below the Space.
    let untouched = space_ids(&owner, room_id);
    assert!(
        owner
            .app
            .scoped_rooms()
            .create_category(owner.device(), room_id, "Alone", behind_ms)
            .is_err()
    );
    assert_eq!(space_ids(&owner, room_id), untouched);
    owner
        .app
        .message_clock()
        .set_for_test(i64::try_from(BEHIND_BY_MS + 60_000).unwrap(), behind_ms);
    governance::reload(&owner.app, room_id);
    let before = space_ids(&owner, room_id);
    owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "Behind", behind_ms)
        .expect("author on a clock far behind");
    let new: Vec<RoomOperationId> = space_ids(&owner, room_id)
        .difference(&before)
        .copied()
        .collect();
    assert!(!new.is_empty());
    // The test clock stands still while real time runs, which the offset reads as a step of
    // the wall clock once a second has passed (the evaluator then reloads on the raw clock):
    // agreed again, as the next round would, and loaded on it.
    owner
        .app
        .message_clock()
        .set_for_test(i64::try_from(BEHIND_BY_MS + 60_000).unwrap(), behind_ms);
    governance::reload(&owner.app, room_id);
    let state = space_state(&owner, room_id);
    for id in &new {
        assert!(state.is_effective(*id));
    }
    let space = authoring::space_scope(room_id);
    let signed =
        authoring::fetch_scope_operations(owner.app.store(), space).expect("read the Space scope");
    let report = admit(&owner, &member, room_id, signed);
    for id in &new {
        assert!(report.admitted.contains(id), "{report:?}");
    }
}

/// P-SPACE-CHECKPOINTS SC4: no checkpoint is due before 256 records; once
/// they are, the owner writes one with effect on its own device and on a
/// member's, which attests it once; the owner keeps that attestation, sends
/// it as the newest checkpoint's, and refuses a forged one.
#[test]
fn a_due_checkpoint_is_written_attested_and_its_attestation_kept() {
    let owner = TestAccount::create("sc4-checkpoint-owner");
    let member = TestAccount::create("sc4-checkpoint-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    assert_eq!(
        owner_rooms
            .author_checkpoints(owner.device(), room_id, 1_050)
            .expect("check whether one is due"),
        Vec::new()
    );
    let controls: Vec<RoomScopedControlAction> = (0..256).map(role).collect();
    author(&owner, room_id, &controls, 1_100);
    assert!(
        owner_rooms
            .checkpoint_wait(room_id)
            .expect("check whether one is due")
            .is_some()
    );
    let written = owner_rooms
        .author_checkpoints(owner.device(), room_id, 2_000)
        .expect("write the checkpoint");
    let [checkpoint] = written.as_slice() else {
        panic!("one checkpoint is due: {written:?}");
    };
    let checkpoint = *checkpoint;
    assert!(space_state(&owner, room_id).is_effective(checkpoint));
    assert_eq!(
        owner_rooms
            .author_checkpoints(owner.device(), room_id, 2_010)
            .expect("check whether one is due"),
        Vec::new(),
        "the checkpoint just written covers everything"
    );

    import_space(&owner, &member, room_id);
    assert!(space_state(&member, room_id).is_effective(checkpoint));
    let member_rooms = member.app.scoped_rooms();
    let attestation = member_rooms
        .attest_checkpoint(member.device(), room_id, checkpoint)
        .expect("attest the checkpoint")
        .expect("it has effect here");
    assert_eq!(
        member_rooms
            .attest_checkpoint(member.device(), room_id, checkpoint)
            .expect("attest it again"),
        None
    );
    assert_eq!(
        member_rooms
            .newest_attestations(room_id)
            .expect("read the attestations"),
        vec![attestation.clone()]
    );

    let mut forged = attestation.clone();
    forged.unsigned.state_root = [0x5a; 32];
    assert!(
        !owner_rooms
            .keep_attestation(room_id, &forged)
            .expect("judge a forged attestation")
    );
    assert!(
        owner_rooms
            .keep_attestation(room_id, &attestation)
            .expect("keep the attestation")
    );
    assert!(
        !owner_rooms
            .keep_attestation(room_id, &attestation)
            .expect("keep it again")
    );
    assert_eq!(
        owner_rooms
            .newest_attestations(room_id)
            .expect("read the attestations"),
        vec![attestation]
    );
}

/// P-SPACE-CHECKPOINTS SC5: a channel's authority scope is checkpointed on
/// its own once 256 of its records lie above its last one, the first
/// following the channel's creation; the record has effect on its author's
/// device and on a reader's that imports the Space and the channel.
#[test]
fn a_channel_checkpoint_covers_its_own_scope() {
    let owner = TestAccount::create("sc5-checkpoint-owner");
    let member = TestAccount::create("sc5-checkpoint-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create a channel");
    for index in 0..256_u64 {
        owner_rooms
            .update_channel(
                owner.device(),
                room_id,
                channel_id,
                Some(&format!("general {index}")),
                None,
                None,
                1_200 + index,
            )
            .expect("rename the channel");
    }
    let written = owner_rooms
        .author_checkpoints(owner.device(), room_id, 2_000)
        .expect("write the checkpoints");
    let [checkpoint] = written.as_slice() else {
        panic!("only the channel's checkpoint is due: {written:?}");
    };
    let checkpoint = *checkpoint;
    assert!(space_state(&owner, room_id).is_effective(checkpoint));
    assert_eq!(
        owner_rooms
            .author_checkpoints(owner.device(), room_id, 2_010)
            .expect("check whether one is due"),
        Vec::new()
    );

    import_space(&owner, &member, room_id);
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    assert!(space_state(&member, room_id).is_effective(checkpoint));
}

// Synthetic source selectors below are CHANGE snapshots only. The assertions
// concern the real signed governance commit/land boundary, never attachment ACL.
fn mirror_source(
    account: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    create: RoomOperationId,
) -> hub_store::MirrorCustodySourceSnapshot {
    account
        .app
        .store()
        .capture_mirror_custody_source(
            hub_store::MirrorSourceTarget {
                room_id: room,
                channel_id: channel,
                local_account_id: account.account_id(),
                create_operation_id: create,
                origin_operation_id: create,
            },
            hub_store::MirrorContentBinding {
                content_id: hub_core::ids::ContentId::from_bytes([71; 32]),
                blob: hub_store::PhysicalBlobKey::from_bytes([72; 32]),
                exact_bytes: 17,
            },
            &[],
        )
        .unwrap()
}

#[test]
fn mirror_actor_rejects_real_signed_commit_before_land_and_unwitnessed_index_change() {
    let owner = TestAccount::create("mirror-actor-commit-land");
    let room = new_space(&owner, &[], 1_000);
    owner.app.store().begin_mirror_epoch(room, 0, true).unwrap();
    let rooms = owner.app.scoped_rooms();
    let room_owner = rooms.room_owner(room).unwrap();
    let held = room_owner.lock().unwrap();
    assert!(governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
    let channel = RoomChannelId::from_bytes([73; 32]);
    let create = RoomOperationId::from_bytes([74; 32]);
    let old = mirror_source(&owner, room, channel, create);
    assert!(
        governance::mirror_actor_read_held(&owner.app, &held, old.clone())
            .unwrap()
            .is_some()
    );
    let operations = sign_space(&owner, room, &[role(1)], 2_000);
    assert!(
        governance::mirror_actor_read_held(&owner.app, &held, old.clone())
            .unwrap()
            .is_none()
    );
    let revision = owner.app.store().room_scoped_revision(room).unwrap() + 1;
    let rows = governance::authored(&owner.app, room, &operations, revision)
        .unwrap()
        .unwrap()
        .rows;
    let authority = rooms.local_account_authority(room).unwrap();
    let tokens = operations
        .iter()
        .map(|operation| {
            let record = hub_core::room_scoped_support::RoomScopedSupportOperation {
                version: WireVersion::new(),
                scope: operation.unsigned.id_body.scope,
                operation_id: operation.unsigned.operation_id,
            };
            hub_room::verify_scoped_support_signature(&record, operation, &authority)
                .unwrap()
                .into_owned_token()
        })
        .collect();
    let batch = hub_store::RoomScopedAdmissionBatch {
        room_id: room,
        operations: BoundedVec::new(tokens).unwrap(),
        objects: BoundedVec::new(Vec::new()).unwrap(),
        index: rows,
        deletion_work: false,
        key_bundle_listings: Vec::new(),
    };
    let outcome = owner
        .app
        .store()
        .commit_room_scoped_admission(&batch, 64)
        .unwrap();
    let committed = mirror_source(&owner, room, channel, create);
    // Store has durable real signed role, while its writer still has not landed.
    assert!(
        owner
            .app
            .store()
            .room_scoped_durable_operation(
                hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room)).unwrap(),
                operations[0].unsigned.operation_id
            )
            .unwrap()
            .is_some()
    );
    assert!(
        governance::mirror_actor_read_held(&owner.app, &held, committed.clone())
            .unwrap()
            .is_none()
    );
    governance::note_mirror_commit(&owner.app, room, &outcome);
    assert!(
        governance::mirror_actor_read_held(&owner.app, &held, committed.clone())
            .unwrap()
            .is_none()
    );
    governance::committed(&owner.app, room, &operations);
    let actor = governance::mirror_actor_read_held(&owner.app, &held, committed.clone())
        .unwrap()
        .unwrap();
    assert!(
        actor
            .state()
            .role(operations[0].unsigned.operation_id)
            .is_some()
    );
    assert!(
        governance::mirror_actor_read_held(&owner.app, &held, old)
            .unwrap()
            .is_none()
    );
    let loads = governance::loads(&owner.app);
    for _ in 0..8 {
        assert!(
            governance::mirror_actor_read_held(&owner.app, &held, committed.clone())
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(governance::loads(&owner.app), loads);
    let mut external = hub_store::RoomScopedIndexDelta::for_room(room);
    external.put(RoomScopedIndexTable::GovSubjects, &[91; 64], b"outside-app");
    owner
        .app
        .store()
        .commit_room_scoped_index(&external)
        .unwrap();
    let changed = mirror_source(&owner, room, channel, create);
    assert!(
        governance::mirror_actor_read_held(&owner.app, &held, changed)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        governance::loads(&owner.app),
        loads,
        "stale proof must not reload history"
    );
}

#[test]
fn mirror_actor_is_identity_bound_and_content_only_app_commits_advance_exact_witness() {
    let owner = TestAccount::create("mirror-actor-content-owner");
    let other = TestAccount::create("mirror-actor-wrong-app");
    let room = new_space(&owner, &[], 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel = rooms
        .create_channel(owner.device(), room, "general", 1_100)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room, channel, 1_200)
        .unwrap();
    owner.app.store().begin_mirror_epoch(room, 0, true).unwrap();
    let room_owner = rooms.room_owner(room).unwrap();
    {
        let held = room_owner.lock().unwrap();
        assert!(governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
        let source = mirror_source(&owner, room, channel, RoomOperationId::from_bytes([74; 32]));
        assert!(
            governance::mirror_actor_read_held(&other.app, &held, source)
                .unwrap()
                .is_none()
        );
    }
    let loads = governance::loads(&owner.app);
    let before = owner.app.store().mirror_governance_stamp(room).unwrap();
    let sent = rooms
        .send_text(owner.device(), room, channel, "exact held Arc", 1_300)
        .unwrap();
    assert_ne!(
        owner.app.store().mirror_governance_stamp(room).unwrap(),
        before
    );
    let held = room_owner.lock().unwrap();
    let source = mirror_source(&owner, room, channel, sent.operation_id);
    let actor = governance::mirror_actor_read_held(&owner.app, &held, source)
        .unwrap()
        .unwrap();
    let view = rooms
        .mirror_message_view_held(owner.device(), &held, &actor)
        .unwrap()
        .unwrap();
    assert!(
        matches!(view.content,super::ScopedMessageContent::Available { text:Some(ref text),.. }
        if text=="exact held Arc")
    );
    assert_eq!(governance::loads(&owner.app), loads);
    assert!(!governance::prepare_mirror_actor_held(&other.app, &held).unwrap());
}

#[test]
fn mirror_held_read_opens_uncached_epoch_after_restart_without_reloading_actor_or_owner() {
    let owner = TestAccount::create("mirror-held-cold-key");
    let room = new_space(&owner, &[], 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room, channel, 1_200)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, channel, "cold exact Arc", 1_300)
        .unwrap();
    owner.app.store().begin_mirror_epoch(room, 0, true).unwrap();
    let TestAccount {
        _dir,
        app,
        identity,
        unlocked,
    } = owner;
    drop(app);
    let app = Arc::new(HubApp::open(Some(_dir.path())).unwrap());
    let owner = TestAccount {
        _dir,
        app,
        identity,
        unlocked,
    };
    let rooms = owner.app.scoped_rooms();
    let room_owner = rooms.room_owner(room).unwrap();
    let held = room_owner.lock().unwrap();
    assert!(governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
    let source = mirror_source(&owner, room, channel, sent.operation_id);
    let actor = governance::mirror_actor_read_held(&owner.app, &held, source)
        .unwrap()
        .unwrap();
    let loads = governance::loads(&owner.app);
    super::index::take_keys_sealed_reads();
    let view = rooms
        .mirror_message_view_held(owner.device(), &held, &actor)
        .unwrap()
        .unwrap();
    assert!(
        matches!(view.content,super::ScopedMessageContent::Available { text:Some(ref text),.. }
        if text=="cold exact Arc")
    );
    assert!(
        super::index::take_keys_sealed_reads() > 0,
        "real uncached sealed epoch grant must open"
    );
    assert_eq!(governance::loads(&owner.app), loads);
}

#[test]
fn mirror_cold_load_never_blesses_skipped_authority_evidence_after_restart() {
    for missing_original in [false, true] {
        let owner = TestAccount::create("mirror-incomplete-cold");
        let room = new_space(&owner, &[], 1_000);
        let channel = owner
            .app
            .scoped_rooms()
            .create_channel(owner.device(), room, "general", 1_100)
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .ensure_writer_lane(owner.device(), room, channel, 1_200)
            .unwrap();
        let operations = author(&owner, room, &[role(7)], 2_000);
        let id = operations[0].unsigned.operation_id;
        owner.app.store().begin_mirror_epoch(room, 0, true).unwrap();
        if !missing_original {
            let mut damage = hub_store::RoomScopedIndexDelta::for_room(room);
            damage.put(
                RoomScopedIndexTable::GovRecords,
                &gov_records_key(room, id),
                b"malformed-authority-row",
            );
            owner.app.store().commit_room_scoped_index(&damage).unwrap();
        }
        let path = owner.app.store().database_path();
        let TestAccount {
            _dir,
            app,
            identity,
            unlocked,
        } = owner;
        drop(app);
        if missing_original {
            let database = hub_store::open_database_file(path, false).unwrap();
            let write = database.begin_write().unwrap();
            let scope =
                hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room)).unwrap();
            let mut key = [0; 64];
            key[..32].copy_from_slice(scope.as_bytes());
            key[32..].copy_from_slice(id.as_bytes());
            {
                let table =
                    redb::TableDefinition::<&[u8], &[u8]>::new("room_scoped_durable_operations");
                write
                    .open_table(table)
                    .unwrap()
                    .remove(key.as_slice())
                    .unwrap();
            }
            write.commit().unwrap();
            drop(database);
        }
        let app = Arc::new(HubApp::open(Some(_dir.path())).unwrap());
        let owner = TestAccount {
            _dir,
            app,
            identity,
            unlocked,
        };
        // Ordinary startup and tolerant governance reads retain their contract.
        let ordinary = governance::state(&owner.app, room).unwrap();
        assert!(ordinary.role(id).is_none());
        let rooms = owner.app.scoped_rooms();
        let room_owner = rooms.room_owner(room).unwrap();
        let held = room_owner.lock().unwrap();
        assert!(!governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
        let source = mirror_source(
            &owner,
            room,
            RoomChannelId::from_bytes([73; 32]),
            RoomOperationId::from_bytes([74; 32]),
        );
        assert!(
            governance::mirror_actor_read_held(&owner.app, &held, source)
                .unwrap()
                .is_none()
        );
        // A subsequent real App commit cannot turn None into a latest-read blessing.
        drop(held);
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room,
                channel,
                "ordinary commit after skip",
                3_000,
            )
            .unwrap();
        let held = room_owner.lock().unwrap();
        let source = mirror_source(
            &owner,
            room,
            RoomChannelId::from_bytes([73; 32]),
            RoomOperationId::from_bytes([74; 32]),
        );
        assert!(
            governance::mirror_actor_read_held(&owner.app, &held, source)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn bounded_prepared_grants_open_real_ciphertext_detached_and_reject_stale_source() {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("mirror-prepared-real-key");
    let room = new_space(&owner, &[], 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel = rooms
        .create_channel(owner.device(), room, "general", 1_100)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room, channel, 1_200)
        .unwrap();
    let sent = rooms
        .send_text(owner.device(), room, channel, "bounded actual grant", 1_300)
        .unwrap();
    let setting = owner
        .app
        .store()
        .begin_mirror_epoch(room, 0, true)
        .unwrap()
        .epoch;
    let epoch = rooms
        .channel_current_epoch_id(room, channel)
        .unwrap()
        .unwrap();
    let room_owner = rooms.room_owner(room).unwrap();
    let held = room_owner.lock().unwrap();
    assert!(governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
    let source = mirror_source(&owner, room, channel, sent.operation_id);
    let actor = governance::mirror_actor_read_held(&owner.app, &held, source)
        .unwrap()
        .unwrap();
    let cancelled = AtomicBool::new(false);
    super::index::take_keys_sealed_reads();
    let prepared = rooms
        .prepare_mirror_epoch_grants(held, actor, setting, epoch, owner.device(), &cancelled)
        .unwrap()
        .unwrap();
    assert!(
        prepared.evidence_bytes()
            <= hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
    );
    {
        let held = room_owner.try_lock().unwrap();
        assert!(
            rooms
                .open_prepared_mirror_epoch_key(owner.device(), &prepared, &cancelled)
                .unwrap()
                .is_none()
        );
        drop(held);
    }
    let key = rooms
        .open_prepared_mirror_epoch_key(owner.device(), &prepared, &cancelled)
        .unwrap()
        .unwrap();
    assert_eq!(
        super::index::take_keys_sealed_reads(),
        0,
        "prepared path must bypass legacy all-grant scan"
    );
    let membership = space_state(&owner, room)
        .channel_lane_basis(channel, owner.account_id())
        .unwrap();
    let operation = authoring::find_scope_operation(
        owner.app.store(),
        authoring::writer_scope(room, channel, owner.account_id(), membership),
        sent.operation_id,
    )
    .unwrap()
    .unwrap();
    let publication = decode_scoped_channel_publication(&operation).unwrap();
    let object = owner
        .app
        .store()
        .room_scoped_object(
            derive_channel_object_commitment_digest(&publication.commitment).unwrap(),
        )
        .unwrap()
        .unwrap();
    let bytes = hub_crypto::open_channel_object_with_epoch(
        &key,
        &publication.commitment,
        &object.ciphertext,
    )
    .unwrap();
    let body = hub_core::channel_message_payload::ChannelMessageBody::decode(&bytes).unwrap();
    assert_eq!(
        body.payload.text.unwrap().into_inner(),
        "bounded actual grant"
    );
    let progress = owner.app.store().mirror_room_progress(room).unwrap();
    let interests = owner
        .app
        .store()
        .mirror_interest_page(room, None, 64)
        .unwrap();
    let mut changed = hub_store::RoomScopedIndexDelta::for_room(room);
    changed.put(
        RoomScopedIndexTable::Messages,
        &[91; 32],
        b"source changed below cursor",
    );
    owner
        .app
        .store()
        .commit_room_scoped_index(&changed)
        .unwrap();
    assert!(
        rooms
            .open_prepared_mirror_epoch_key(owner.device(), &prepared, &cancelled)
            .is_err()
    );
    assert_eq!(
        owner.app.store().mirror_room_progress(room).unwrap(),
        progress
    );
    assert_eq!(
        owner
            .app
            .store()
            .mirror_interest_page(room, None, 64)
            .unwrap(),
        interests
    );
}

#[test]
fn bounded_preparation_cancellation_and_cumulative_rows_never_become_prepared() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let owner = TestAccount::create("mirror-prepared-budget");
    let room = new_space(&owner, &[], 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel = rooms
        .create_channel(owner.device(), room, "general", 1_100)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room, channel, 1_200)
        .unwrap();
    let epoch = rooms
        .channel_current_epoch_id(room, channel)
        .unwrap()
        .unwrap();
    let setting = owner
        .app
        .store()
        .begin_mirror_epoch(room, 0, true)
        .unwrap()
        .epoch;
    let room_owner = rooms.room_owner(room).unwrap();
    {
        let held = room_owner.lock().unwrap();
        assert!(governance::prepare_mirror_actor_held(&owner.app, &held).unwrap());
        let source = mirror_source(&owner, room, channel, RoomOperationId::from_bytes([74; 32]));
        let actor = governance::mirror_actor_read_held(&owner.app, &held, source)
            .unwrap()
            .unwrap();
        assert!(
            rooms
                .prepare_mirror_epoch_grants(
                    held,
                    actor,
                    setting,
                    epoch,
                    owner.device(),
                    &AtomicBool::new(true)
                )
                .unwrap()
                .is_none()
        );
    }
    let mut many = hub_store::RoomScopedIndexDelta::for_room(room);
    for n in 0..1500_u64 {
        let mut operation = [0; 32];
        operation[24..].copy_from_slice(&n.to_be_bytes());
        many.put(
            RoomScopedIndexTable::KeyGrants,
            &hub_store::key_grants_key(
                epoch,
                owner.device().device_id(),
                RoomOperationId::from_bytes(operation),
                0,
            ),
            &[0; 101],
        );
    }
    owner.app.store().commit_room_scoped_index(&many).unwrap();
    let progress = owner.app.store().mirror_room_progress(room).unwrap();
    let held = room_owner.lock().unwrap();
    let source = mirror_source(&owner, room, channel, RoomOperationId::from_bytes([74; 32]));
    let actor = governance::mirror_actor_read_held(&owner.app, &held, source)
        .unwrap()
        .unwrap();
    let cancelled = AtomicBool::new(false);
    assert!(matches!(
        rooms.prepare_mirror_epoch_grants(held, actor, setting, epoch, owner.device(), &cancelled),
        Err(super::mirror_grants::MirrorGrantPreparationError::Source(
            hub_store::MirrorBookkeepingError::EvidenceLimit
        ))
    ));
    assert_eq!(
        owner.app.store().mirror_room_progress(room).unwrap(),
        progress
    );
    assert!(room_owner.try_lock().is_ok());
    cancelled.store(true, Ordering::Relaxed);
}

#[test]
fn prepared_grants_refuse_registry_only_authority_then_accept_durable_adoption() {
    use std::sync::atomic::AtomicBool;
    let owner = TestAccount::create("mirror-prepared-registry-owner");
    let member = TestAccount::create("mirror-prepared-registry-member");
    let room = space_with_member(&owner, &member, 1_000);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .unwrap();
    import_space(&owner, &member, room);
    import_scope(
        &owner,
        &member,
        room,
        authoring::channel_scope(room, channel),
    );
    let membership = space_state(&owner, room)
        .channel_lane_basis(channel, owner.account_id())
        .unwrap();
    import_scope(
        &owner,
        &member,
        room,
        authoring::writer_scope(room, channel, owner.account_id(), membership),
    );
    let rooms = member.app.scoped_rooms();
    assert!(
        !member
            .app
            .store()
            .peer_account_authority_stamp(member.account_id(), owner.account_id())
            .unwrap()
            .has_governance()
    );
    assert!(
        rooms.resolve_authority(room, owner.account_id()).is_ok(),
        "ordinary registry fallback preserved"
    );
    let setting = member
        .app
        .store()
        .begin_mirror_epoch(room, 0, true)
        .unwrap()
        .epoch;
    let epoch = rooms
        .channel_current_epoch_id(room, channel)
        .unwrap()
        .unwrap();
    let room_owner = rooms.room_owner(room).unwrap();
    let held = room_owner.lock().unwrap();
    assert!(governance::prepare_mirror_actor_held(&member.app, &held).unwrap());
    let source = mirror_source(
        &member,
        room,
        channel,
        RoomOperationId::from_bytes([74; 32]),
    );
    let actor = governance::mirror_actor_read_held(&member.app, &held, source)
        .unwrap()
        .unwrap();
    let cancelled = AtomicBool::new(false);
    let prepared = rooms
        .prepare_mirror_epoch_grants(held, actor, setting, epoch, member.device(), &cancelled)
        .unwrap()
        .unwrap();
    assert!(
        rooms
            .open_prepared_mirror_epoch_key(member.device(), &prepared, &cancelled)
            .unwrap()
            .is_none()
    );
    let authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room)
        .unwrap();
    rooms.persist_peer_account_authority(&authority).unwrap();
    assert!(
        rooms
            .open_prepared_mirror_epoch_key(member.device(), &prepared, &cancelled)
            .is_err(),
        "old capture cannot silently adopt new authority rows"
    );
    let held = room_owner.lock().unwrap();
    let source = mirror_source(
        &member,
        room,
        channel,
        RoomOperationId::from_bytes([74; 32]),
    );
    let actor = governance::mirror_actor_read_held(&member.app, &held, source)
        .unwrap()
        .unwrap();
    let prepared = rooms
        .prepare_mirror_epoch_grants(held, actor, setting, epoch, member.device(), &cancelled)
        .unwrap()
        .unwrap();
    assert!(
        rooms
            .open_prepared_mirror_epoch_key(member.device(), &prepared, &cancelled)
            .unwrap()
            .is_some()
    );
}

#[test]
fn channel_line_at_walks_once_per_anchor_and_late_original_revocation_invalidates_it() {
    let owner = TestAccount::create("kb4-cache-owner");
    let observer = TestAccount::create("kb4-cache-observer");
    let room = new_space(&owner, &[&observer], 1000);
    join(&owner, &observer, room, 1100);
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room, "private", &[], 1500)
        .unwrap();
    let grant = owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room,
            channel,
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_WRITE,
            1600,
        )
        .unwrap();
    import_space(&owner, &observer, room);
    let scope = authoring::channel_scope(room, channel);
    import_scope(&owner, &observer, room, scope);
    let space_line = governance::state(&observer.app, room).unwrap().space_line();
    let revoked = owner
        .app
        .scoped_rooms()
        .revoke_channel_access(owner.device(), room, channel, grant, 1700)
        .unwrap();
    // The named ORIGINAL is delayed. Cache the exact requested heads,
    // never treating the unknown revocation as authority.
    let heads = [grant, revoked];
    assert_eq!(
        governance::channel_line_at(&observer.app, room, channel, space_line, &heads).unwrap(),
        space_line
    );
    let walks = governance::channel_line_walks(&observer.app, room);
    assert_eq!(
        governance::channel_line_at(
            &observer.app,
            room,
            channel,
            space_line,
            &[revoked, grant, grant]
        )
        .unwrap(),
        space_line
    );
    assert_eq!(governance::channel_line_walks(&observer.app, room), walks);
    let other_space_line = RoomChannelId::from_bytes([0x7a; 32]);
    assert_eq!(
        governance::channel_line_at(&observer.app, room, channel, other_space_line, &heads)
            .unwrap(),
        other_space_line,
        "different semantic fallback argument must not hit the old memo entry"
    );
    assert_eq!(
        governance::channel_line_at(&observer.app, room, channel, space_line, &heads).unwrap(),
        space_line
    );
    import_space(&owner, &observer, room);
    import_scope(&owner, &observer, room, scope);
    assert_eq!(
        governance::channel_line_at(&observer.app, room, channel, space_line, &heads).unwrap(),
        channel
    );
    assert!(governance::channel_line_walks(&observer.app, room) > walks);
    governance::reload(&observer.app, room);
    assert_eq!(
        governance::channel_line_at(&observer.app, room, channel, space_line, &heads).unwrap(),
        channel
    );
    assert_eq!(governance::channel_line_walks(&observer.app, room), 1);
}

/// The owner changes the Everyone permissions as many times as `changes`
/// names, then creates an open channel, and the member opens its lane there
/// and writes: each commits at once, with no worker running. Each write first
/// reconciles the permission work the change left (`settle_permissions`),
/// which every write of the room waited on before (`Pending { missing: 0 }`);
/// the owner's lane the member took meanwhile, its key among it, is judged
/// again as the member's first write clears the marker.
async fn channel_after_everyone(changes: &[RoomPermissions]) {
    let owner = TestAccount::create("everyone-held-owner");
    let member = TestAccount::create("everyone-held-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let mut at_ms = 2_000;
    for &permissions in changes {
        rooms
            .set_everyone_permissions(owner.device(), room_id, permissions, at_ms)
            .expect("set the Everyone permissions");
        at_ms += 100;
    }
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", at_ms)
        .expect("create a channel after the Everyone change");
    import_space(&owner, &member, room_id);
    let channel_scope = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &member, room_id, channel_scope);
    for lane in authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the owner's lanes")
    {
        import_scope(&owner, &member, room_id, lane);
    }
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, at_ms + 100)
        .expect("open the member's lane");
    holds_lanes_within_a_sweep(&owner, &member, room_id, channel_id).await;
    member
        .app
        .scoped_rooms()
        .send_text(member.device(), room_id, channel_id, "hello", at_ms + 200)
        .expect("send in the new channel");
}

/// Waits until `holder` holds every operation of `from`'s lanes of
/// `channel_id`, failing should that take the periodic sweep's interval on
/// the paused clock: what the pending buffer took is judged once it settles.
async fn holds_lanes_within_a_sweep(
    from: &TestAccount,
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    let started = tokio::time::Instant::now();
    for lane in
        authoring::channel_writer_scopes(&from.app, room_id, channel_id).expect("list the lanes")
    {
        let operations =
            authoring::fetch_scope_operations(from.app.store(), lane).expect("read the lane");
        for operation in operations {
            while !holds(holder, lane, operation.unsigned.operation_id) {
                assert!(
                    started.elapsed() < super::registry::PENDING_SWEEP_INTERVAL,
                    "the buffer waited for the periodic sweep"
                );
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_channel_created_after_an_everyone_reduction_takes_writes() {
    let reduced = space_default_everyone().difference(RoomPermissions::ADD_REACTIONS);
    channel_after_everyone(&[reduced]).await;
}

#[tokio::test(start_paused = true)]
async fn a_channel_created_after_an_everyone_grant_takes_writes() {
    let granted = space_default_everyone().union(RoomPermissions::PIN_MESSAGES);
    channel_after_everyone(&[granted]).await;
}

#[tokio::test(start_paused = true)]
async fn a_channel_created_after_two_everyone_changes_takes_writes() {
    let reduced = space_default_everyone().difference(RoomPermissions::ADD_REACTIONS);
    channel_after_everyone(&[reduced, space_default_everyone()]).await;
}

fn space_default_everyone() -> RoomPermissions {
    use hub_room::GovernanceView;
    let owner = TestAccount::create("everyone-default");
    let room_id = new_space(&owner, &[], 1_000);
    space_state(&owner, room_id).everyone_permissions().standing
}

/// The reverse order: an open channel and the member's lane stand first, then
/// the owner changes the Everyone permissions twice; both still write there at
/// once, with no worker running.
#[test]
fn writes_after_everyone_changes_in_an_existing_channel_commit() {
    let owner = TestAccount::create("everyone-after-owner");
    let member = TestAccount::create("everyone-after-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 2_000)
        .expect("create a channel");
    import_space(&owner, &member, room_id);
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    for lane in authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the owner's lanes")
    {
        import_scope(&owner, &member, room_id, lane);
    }
    let member_rooms = member.app.scoped_rooms();
    member_rooms
        .ensure_writer_lane(member.device(), room_id, channel_id, 2_100)
        .expect("open the member's lane");
    let reduced = space_default_everyone().difference(RoomPermissions::ADD_REACTIONS);
    for (permissions, at_ms) in [(reduced, 3_000), (space_default_everyone(), 3_100)] {
        rooms
            .set_everyone_permissions(owner.device(), room_id, permissions, at_ms)
            .expect("set the Everyone permissions");
    }
    rooms
        .send_text(owner.device(), room_id, channel_id, "owner after", 3_200)
        .expect("the owner writes after the change");
    import_space(&owner, &member, room_id);
    member_rooms
        .send_text(member.device(), room_id, channel_id, "member after", 3_300)
        .expect("the member writes after the change");
}

/// Content `member` admits while an Everyone change's permission work stands:
/// the owner's write after the change waits in the member's pending buffer on
/// nothing an operation could wake. Returns both accounts, the room, its
/// channel, the owner's lane there and that write.
fn buffered_during_permission_work(
    name: &str,
) -> (
    TestAccount,
    TestAccount,
    RoomId,
    RoomChannelId,
    RoomScopeIdBody,
    RoomOperationId,
    RoomOperationId,
) {
    let owner = TestAccount::create(&format!("{name}-owner"));
    let member = TestAccount::create(&format!("{name}-member"));
    let room_id = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 2_000)
        .expect("create a channel");
    import_space(&owner, &member, room_id);
    let channel_scope = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &member, room_id, channel_scope);
    for lane in authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the owner's lanes")
    {
        import_scope(&owner, &member, room_id, lane);
    }
    let reduced = space_default_everyone().difference(RoomPermissions::ADD_REACTIONS);
    let loss = rooms
        .set_everyone_permissions(owner.device(), room_id, reduced, 3_000)
        .expect("reduce the Everyone permissions");
    let sent = rooms
        .send_text(owner.device(), room_id, channel_id, "during", 3_100)
        .expect("the owner writes after the change");

    // The member holds the change, its permission work not yet reconciled.
    import_space(&owner, &member, room_id);
    let owner_lane = authoring::writer_scope(
        room_id,
        channel_id,
        owner.account_id(),
        space_state(&owner, room_id)
            .channel_lane_basis(channel_id, owner.account_id())
            .expect("the owner reads the channel"),
    );
    let operations = authoring::fetch_scope_operations(owner.app.store(), owner_lane)
        .expect("read the owner's lane");
    let report = admit(&owner, &member, room_id, operations);
    assert!(
        report
            .pending
            .iter()
            .any(|pending| pending.operation_id == sent.operation_id),
        "{report:?}"
    );
    assert!(!holds(&member, owner_lane, sent.operation_id));
    (
        owner,
        member,
        room_id,
        channel_id,
        owner_lane,
        sent.operation_id,
        loss,
    )
}

/// Waits until `member` holds `operation_id` of `lane`, failing should that
/// take the periodic sweep's interval on the paused clock.
async fn held_within_a_sweep(
    member: &TestAccount,
    lane: RoomScopeIdBody,
    operation_id: RoomOperationId,
) {
    let interval = super::registry::PENDING_SWEEP_INTERVAL;
    let started = tokio::time::Instant::now();
    while !holds(member, lane, operation_id) {
        assert!(
            started.elapsed() < interval,
            "the buffer waited for the periodic sweep"
        );
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

/// Content a member admits while an Everyone change's permission work stands
/// waits in the pending buffer on nothing an operation could wake. Once a write
/// clears the room's last marker, the buffer is judged again at once -- well
/// within the periodic sweep's interval on the paused clock -- and the content
/// is stored.
#[tokio::test(start_paused = true)]
async fn content_buffered_during_permission_work_is_judged_once_it_settles() {
    let (_owner, member, room_id, _channel_id, owner_lane, sent, _loss) =
        buffered_during_permission_work("everyone-buffer");
    member
        .app
        .scoped_rooms()
        .settle_permissions(room_id, super::index::PermissionTarget::Global)
        .expect("reconcile the member's permission work");
    held_within_a_sweep(&member, owner_lane, sent).await;
}

/// R6-I-02: as [`content_buffered_during_permission_work_is_judged_once_it_settles`]
/// when a read -- the channel list -- clears the room's last marker, neither a
/// write nor the worker: the buffer is judged again at once all the same.
#[tokio::test(start_paused = true)]
async fn content_buffered_during_permission_work_is_judged_once_a_read_settles_it() {
    let (_owner, member, room_id, channel_id, owner_lane, sent, _loss) =
        buffered_during_permission_work("everyone-read");
    let store = member.app.store();
    let dirty = || {
        super::index::permission_target_dirty(store, room_id, None).unwrap()
            || super::index::permission_target_dirty(store, room_id, Some(channel_id)).unwrap()
    };
    assert!(dirty(), "the change's permission work stands");
    for _ in 0..256 {
        if !dirty() {
            break;
        }
        let _ = member.app.scoped_rooms().channels(room_id);
    }
    assert!(!dirty(), "reads reconciled the permission work");
    held_within_a_sweep(&member, owner_lane, sent).await;
}

/// The cost of the permission work an Everyone change leaves, by hand:
/// `cargo test -p hub-app --lib -- --ignored --nocapture` and this name. Five
/// accounts each write once in each of twenty channels (100 member lanes);
/// prints each reconciliation chunk's time and the lanes per chunk, from which
/// a larger Space's window is scaled.
#[ignore]
#[test]
fn measure_the_permission_reconciliation_window() {
    let owner = TestAccount::create("everyone-measure-owner");
    let members: Vec<TestAccount> = (0..4)
        .map(|index| TestAccount::create(&format!("everyone-measure-member-{index}")))
        .collect();
    let refs: Vec<&TestAccount> = members.iter().collect();
    let room_id = new_space(&owner, &refs, 1_000);
    for (index, member) in members.iter().enumerate() {
        join(&owner, member, room_id, 1_100 + 100 * index as u64);
    }
    let rooms = owner.app.scoped_rooms();
    let mut at_ms = 2_000;
    let mut channels = Vec::new();
    for index in 0..20 {
        channels.push(
            rooms
                .create_channel(owner.device(), room_id, &format!("c{index}"), at_ms)
                .expect("create a channel"),
        );
        at_ms += 10;
    }
    for member in &members {
        import_space(&owner, member, room_id);
        for channel_id in &channels {
            import_scope(
                &owner,
                member,
                room_id,
                authoring::channel_scope(room_id, *channel_id),
            );
            for lane in authoring::channel_writer_scopes(&owner.app, room_id, *channel_id)
                .expect("list the lanes")
            {
                import_scope(&owner, member, room_id, lane);
            }
            member
                .app
                .scoped_rooms()
                .send_text(member.device(), room_id, *channel_id, "hello", at_ms)
                .expect("write in the channel");
            at_ms += 10;
            for lane in authoring::channel_writer_scopes(&member.app, room_id, *channel_id)
                .expect("list the lanes")
            {
                let operations = authoring::fetch_scope_operations(member.app.store(), lane)
                    .expect("read the lane");
                admit(member, &owner, room_id, operations);
            }
        }
    }
    for channel_id in &channels {
        rooms
            .send_text(owner.device(), room_id, *channel_id, "owner", at_ms)
            .expect("the owner writes");
        at_ms += 10;
    }
    let reduced = space_default_everyone().difference(RoomPermissions::ADD_REACTIONS);
    rooms
        .set_everyone_permissions(owner.device(), room_id, reduced, at_ms)
        .expect("reduce the Everyone permissions");
    let lock = rooms.room_owner(room_id).expect("the room lock");
    let _guard = lock.lock().unwrap();
    let mut times = Vec::new();
    loop {
        let started = std::time::Instant::now();
        let chunk = super::index::reconcile_permission_chunk(&owner.app, room_id)
            .expect("reconcile one chunk");
        times.push(started.elapsed());
        if !chunk.pending {
            break;
        }
    }
    let total: std::time::Duration = times.iter().sum();
    eprintln!(
        "permission reconciliation: 100 member lanes, {} chunks, total {:?}, mean {:?}, max {:?}",
        times.len(),
        total,
        total / u32::try_from(times.len()).unwrap(),
        times.iter().max().unwrap()
    );
}
