//! P-ACCOUNT-LOG AL6 maintenance on a real store: the gate, rotation, re-apply, detach and pruning,
//! across restarts. A sibling's operations reach the store the way device sync delivers them, as
//! signed operations merged into its account-core documents. Rotation thresholds are injected so
//! a scenario needs a few profile edits rather than 256; time is fixed.

use hub_core::{
    account_state_export::ExportPreferences,
    bounded::{BoundedString, BoundedVec},
    codec::decode_canonical_body,
    domain::{ProfileSet, SpaceDirectoryJoined},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{DeviceId, IrohEndpointId, RoomId, RoomOperationId},
};
use hub_crypto::{
    AccountMnemonic, EntropyError, EntropySource, OsEntropy, RootSigningKey, VaultPassword,
    VaultRecordKind,
};
use hub_store::VaultKey;
use hub_viewbase::ManifestCatalog;

use super::*;
use crate::{
    InitialVaultProtector, ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate,
    UnlockedLocalDevice, rebuild::load_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// Rotates once one superseded account event lies above the applied checkpoint, two for the
/// manifest's second device.
const EAGER: RotationPolicy = RotationPolicy {
    superseded_operations: 1,
    superseded_bytes: u64::MAX,
    core_bytes: u64::MAX,
    core_bytes_step: 0,
    trails: true,
};

/// Rotates once two superseded account events lie above the applied checkpoint, four for the
/// manifest's second device. A fixture's own device key is random, so its place in the manifest
/// is too: under [`EAGER`] one superseded event rotates the first device only, under this
/// neither. It also never trails (D9 cadence), so a sibling's rotation stays the applied one.
const PATIENT: RotationPolicy = RotationPolicy {
    superseded_operations: 2,
    trails: false,
    ..EAGER
};

const NOW: u64 = 1_000;

struct Fixture {
    directory: tempfile::TempDir,
    password: VaultPassword,
    app: Option<HubApp>,
    account_id: AccountId,
    root: RootSigningKey,
}

struct Sibling {
    key: DeviceKeyBundle,
    head: Option<SourceHead>,
}

impl Fixture {
    fn new(password: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let password = VaultPassword::new(password);
        let app = HubApp::open(Some(directory.path())).unwrap();
        let crate::AccountInitializationOutcome::Ready(initialized) = app
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap()
        else {
            panic!("a fresh store creates the account");
        };
        let account_id = initialized.identity().account_id();
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        Self {
            directory,
            password,
            app: Some(app),
            account_id,
            root,
        }
    }

    fn app(&self) -> &HubApp {
        self.app.as_ref().unwrap()
    }

    fn unlock(&self) -> UnlockedLocalDevice {
        self.app()
            .unlock_local_device_password(&self.password, 1)
            .unwrap()
    }

    /// Closes the store as a crash would leave it and opens it again.
    fn reopen(&mut self) {
        self.app = None;
        self.app = Some(HubApp::open(Some(self.directory.path())).unwrap());
    }

    fn edit(&self, device: &DeviceKeyBundle, name: &str) -> OperationId {
        self.app()
            .profile_authoring()
            .set(
                device,
                ProfileUpdate {
                    display_name: BoundedString::new(name.to_owned()).unwrap(),
                    about: None,
                    status: None,
                    avatar: ProfileAvatarUpdate::Keep,
                    banner: ProfileBannerUpdate::Keep,
                },
                NOW,
            )
            .unwrap()
            .operation_id
    }

    fn declare(&self, device: &DeviceKeyBundle) -> Option<OperationId> {
        self.app()
            .account_checkpoints()
            .declare_support(device, NOW)
            .unwrap()
    }

    fn maintain(&self, device: &DeviceKeyBundle) -> AccountCheckpointReport {
        self.maintain_with(device, EAGER)
    }

    fn maintain_with(
        &self,
        device: &DeviceKeyBundle,
        policy: RotationPolicy,
    ) -> AccountCheckpointReport {
        self.app()
            .account_checkpoints()
            .maintain_with(device, NOW, policy)
            .unwrap()
    }

    fn prepared(&self) -> PreparedAccountViewPublication {
        self.app()
            .prepare_rebuilt_account_view(self.account_id)
            .unwrap()
    }

    fn snapshot(&self) -> hub_core::account_view::AccountViewSnapshot {
        self.app()
            .rebuild_account_view(self.account_id)
            .unwrap()
            .snapshot
    }

    fn profile_name(&self) -> String {
        self.prepared()
            .base
            .profile()
            .profile
            .as_ref()
            .unwrap()
            .display_name
            .as_str()
            .to_owned()
    }

    fn core_generations(&self) -> Vec<u32> {
        let mut generations: Vec<_> = self
            .app()
            .store()
            .documents()
            .catalog_entries(self.account_id)
            .unwrap()
            .into_iter()
            .filter_map(|entry| entry.descriptor.account)
            .filter(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
            .map(|body| body.generation)
            .collect();
        generations.sort_unstable();
        generations
    }

    fn append_governance(&self, operation: RootGovernanceEnvelope) {
        let loaded = load_governance(self.app().store(), self.account_id).unwrap();
        let mut operations = loaded.operations;
        operations.push(operation.clone());
        let manifest = validate_complete_governance(self.account_id, &operations)
            .unwrap()
            .reduction()
            .manifest
            .clone()
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        self.app()
            .store()
            .append_governance_with_manifest(
                &operation,
                &loaded.frontier,
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
        self.app()
            .rebuild_current_account_authority(self.account_id)
            .unwrap();
        self.app().rebuild_account_view(self.account_id).unwrap();
    }

    fn next_governance(&self) -> (GovernanceRefs, u64) {
        let loaded = load_governance(self.app().store(), self.account_id).unwrap();
        let height = loaded
            .operations
            .iter()
            .map(|operation| operation.unsigned.id_body.logical_height)
            .max()
            .unwrap()
            + 1;
        (GovernanceRefs::new(loaded.frontier).unwrap(), height)
    }

    /// A second device of the account, authorized by the root.
    fn authorize_sibling(&self) -> Sibling {
        let key = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[61; 32], [62; 32], [63; 32]],
                index: 0,
            },
        )
        .unwrap();
        let mailbox = self
            .app()
            .current_manifest_authority(self.account_id)
            .unwrap()
            .manifest()
            .id_body
            .mailbox_inbox_id;
        let (parents, height) = self.next_governance();
        self.append_governance(
            self.root
                .authorize_device(
                    &key,
                    IrohEndpointId::from_bytes([64; 32]),
                    mailbox,
                    parents,
                    height,
                )
                .unwrap(),
        );
        Sibling { key, head: None }
    }

    fn revoke(&self, sibling: &Sibling, frozen: &SignedOp) {
        let (parents, height) = self.next_governance();
        self.append_governance(
            self.root
                .revoke_device(
                    sibling.key.device_id(),
                    sibling.key.generation(),
                    frozen.unsigned.id_body.source_seq,
                    Some(frozen.unsigned.operation_id),
                    parents,
                    height,
                )
                .unwrap(),
        );
    }

    /// Signs the sibling's next operation into account-core `generation`.
    fn sibling_operation(
        &self,
        sibling: &mut Sibling,
        generation: u32,
        kind: AccountOperationKind,
        body: Vec<u8>,
    ) -> SignedOp {
        let manifest = self
            .app()
            .current_manifest_authority(self.account_id)
            .unwrap()
            .manifest()
            .manifest_id;
        let descriptor =
            AccountDocumentDescriptor::account_core_generation(self.account_id, generation)
                .unwrap();
        let operation = build_operation(
            &sibling.key,
            manifest,
            &descriptor,
            sibling.head,
            kind,
            body,
            NOW,
        )
        .unwrap();
        sibling.head = Some(SourceHead {
            source_seq: operation.unsigned.id_body.source_seq,
            operation_id: operation.unsigned.operation_id,
        });
        operation
    }

    /// Delivers `operations` into account-core `generation`, as device sync would.
    fn deliver(&self, generation: u32, operations: &[SignedOp]) {
        let descriptor =
            AccountDocumentDescriptor::account_core_generation(self.account_id, generation)
                .unwrap();
        let merge = self
            .app()
            .local_documents()
            .merge_carried_operations(
                descriptor,
                DocumentActor::new(DeviceId::from_bytes([65; 32]), 1).unwrap(),
                DocumentLimits::production(),
                operations,
            )
            .unwrap();
        assert_eq!(merge.refused, 0);
    }

    fn declare_sibling(&self, sibling: &mut Sibling) {
        let declaration = self.sibling_operation(
            sibling,
            1,
            AccountOperationKind::DEVICE_FEATURES,
            encode_canonical_body(&DeviceFeatures {
                version: WireVersion::new(),
                features: DEVICE_FEATURE_CORE_ROTATION_V1,
                ext: Default::default(),
            })
            .unwrap(),
        );
        self.deliver(1, &[declaration]);
    }

    /// The sibling's rotation of the account as this store holds it now: its checkpoint, the
    /// generation it opens, and that container's operations, still to be delivered.
    fn sibling_rotation(&self, sibling: &mut Sibling) -> (SignedOp, u32, Vec<SignedOp>) {
        let prepared = self.prepared();
        let applied = prepared.applied_checkpoint.as_ref();
        let heads = &prepared.base.profile().heads;
        let checkpoint =
            prepare_rotating_account_checkpoint(applied, &prepared.sources, heads).unwrap();
        let current = rotating_current_set(
            &prepared.sources,
            heads,
            applied.map(AppliedAccountCheckpoint::operation_id),
        );
        let generation = self.core_generations().last().unwrap() + 1;
        let operation = self.sibling_operation(
            sibling,
            generation,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            encode_canonical_body(&checkpoint).unwrap(),
        );
        let mut container = vec![operation.clone()];
        container.extend(
            prepared
                .sources
                .iter()
                .flat_map(SourceReduction::accepted)
                .map(|accepted| accepted.operation())
                .filter(|operation| current.contains(&operation.unsigned.operation_id))
                .cloned(),
        );
        (operation, generation, container)
    }

    /// Profile edits of this store's own device naming `name`, as its source log holds them.
    fn own_edits_named(&self, device: &DeviceKeyBundle, name: &str) -> usize {
        self.app()
            .store()
            .local_sources()
            .load_chain(SourceSelector {
                account_id: self.account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
            })
            .unwrap()
            .iter()
            .filter(|operation| {
                decode_canonical_body::<AccountOperationPayload>(
                    operation.unsigned.id_body.payload.as_slice(),
                )
                .ok()
                .filter(|payload| payload.operation_kind == AccountOperationKind::PROFILE_SET)
                .and_then(|payload| {
                    decode_canonical_body::<ProfileSet>(payload.operation_body.as_slice()).ok()
                })
                .is_some_and(|set| set.display_name.as_str() == name)
            })
            .count()
    }
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

/// A store from before AL6 holds generation one only and keeps loading. Its first pass declares
/// support, a later one rotates, every write after it lands in the new generation, and the
/// generation two below the applied one is detached while the store prunes its superseded rows.
/// Every restart reads the same account, and an unchanged account costs a pass nothing.
#[test]
fn generation_one_store_declares_rotates_detaches_and_prunes_across_restarts() {
    let mut fixture = Fixture::new("al6-upgrade");
    let unlocked = fixture.unlock();
    fixture.edit(unlocked.signing_device(), "one");
    assert_eq!(fixture.core_generations(), vec![1]);
    let before = fixture.snapshot();
    unlocked.lock();
    fixture.reopen();
    assert_eq!(
        fixture.snapshot(),
        before,
        "a generation-one store loads as it was"
    );

    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    assert_eq!(
        fixture.maintain(device),
        AccountCheckpointReport::default(),
        "no rotation before this device declared support"
    );
    assert!(fixture.declare(device).is_some());
    assert_eq!(fixture.declare(device), None, "declared once");
    assert_eq!(
        fixture.maintain(device),
        AccountCheckpointReport::default(),
        "nothing superseded yet"
    );

    fixture.edit(device, "two");
    fixture.edit(device, "three");
    let rotated = fixture.maintain(device);
    let first_rotation = rotated
        .rotated
        .expect("two superseded edits rotate the core");
    assert_eq!(fixture.core_generations(), vec![1, 2]);
    assert_eq!(fixture.profile_name(), "three");
    let prepared = fixture.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        first_rotation
    );
    assert_eq!(
        prepared
            .core_authoring_target()
            .unwrap()
            .descriptor()
            .body
            .generation,
        2
    );
    let rotated_view = fixture.snapshot();
    unlocked.lock();
    fixture.reopen();
    assert_eq!(fixture.snapshot(), rotated_view);

    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let four = fixture.edit(device, "four");
    let generation_two =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, 2).unwrap();
    let (extracted, _) = SignedOpDocument::extract_saved(
        generation_two.clone(),
        &fixture
            .app()
            .store()
            .documents()
            .get(fixture.account_id, generation_two.document_id)
            .unwrap()
            .unwrap()
            .bytes,
        DocumentLimits::production(),
    )
    .unwrap();
    assert!(
        extracted
            .operations
            .iter()
            .any(|operation| operation.unsigned.operation_id == four),
        "a write after the rotation lands in its generation"
    );
    fixture.edit(device, "five");
    let report = fixture.maintain(device);
    assert!(report.rotated.is_some());
    assert_eq!(fixture.core_generations(), vec![2, 3]);
    assert!(report.detached_documents >= 1);
    assert!(
        report.pruned_rows >= 2,
        "edits the second-newest checkpoint covered and the newest superseded are pruned"
    );
    assert_eq!(fixture.profile_name(), "five");
    let settled = fixture.snapshot();
    assert_eq!(fixture.maintain(device), AccountCheckpointReport::default());
    unlocked.lock();
    fixture.reopen();
    assert_eq!(fixture.snapshot(), settled);
    let unlocked = fixture.unlock();
    assert_eq!(
        fixture.maintain(unlocked.signing_device()),
        AccountCheckpointReport::default()
    );
}

/// Rotation waits for every active device's declaration; a sibling's declaration, arriving by
/// sync, opens the gate.
#[test]
fn rotation_waits_for_every_active_device_to_declare_support() {
    let fixture = Fixture::new("al6-gate");
    let mut sibling = fixture.authorize_sibling();
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    for name in ["one", "two", "three"] {
        fixture.edit(device, name);
    }
    assert!(fixture.declare(device).is_some());
    assert!(
        fixture.maintain(device).rotated.is_none(),
        "the sibling has not declared support"
    );
    assert_eq!(fixture.core_generations(), vec![1]);
    fixture.declare_sibling(&mut sibling);
    assert!(fixture.maintain(device).rotated.is_some());
    assert_eq!(fixture.core_generations(), vec![1, 2]);
}

/// B1: a rotated account core holds original signed operations of the account's earlier core
/// generations, and nothing else. An operation naming a later generation or another of the
/// account's documents is refused, generation one carries nothing, and a stored container loads
/// through the ordinary path that device sync and the view use.
#[test]
fn rotated_container_carries_only_earlier_core_generations() {
    let fixture = Fixture::new("al6-b1");
    let mut sibling = fixture.authorize_sibling();
    let declaration = encode_canonical_body(&DeviceFeatures {
        version: WireVersion::new(),
        features: DEVICE_FEATURE_CORE_ROTATION_V1,
        ext: Default::default(),
    })
    .unwrap();
    let kind = AccountOperationKind::DEVICE_FEATURES;
    let earlier = fixture.sibling_operation(&mut sibling, 1, kind, declaration.clone());
    let own = fixture.sibling_operation(&mut sibling, 2, kind, declaration.clone());
    let later = fixture.sibling_operation(&mut sibling, 3, kind, declaration.clone());
    let note = AccountDocumentDescriptor::note(fixture.account_id, 1, 1).unwrap();
    let manifest = fixture
        .app()
        .current_manifest_authority(fixture.account_id)
        .unwrap()
        .manifest()
        .manifest_id;
    let noted = build_operation(
        &sibling.key,
        manifest,
        &note,
        sibling.head,
        kind,
        declaration,
        NOW,
    )
    .unwrap();
    let actor = DocumentActor::new(DeviceId::from_bytes([67; 32]), 1).unwrap();
    let limits = DocumentLimits::production();
    let core = |generation| {
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, generation).unwrap()
    };
    let mut container = SignedOpDocument::create_with_operations(
        core(2),
        actor.clone(),
        limits,
        &[own.clone(), earlier.clone()],
    )
    .unwrap();
    let bytes = container.save().unwrap();
    let mut loaded = SignedOpDocument::load(core(2), actor.clone(), &bytes, limits).unwrap();
    let mut held = loaded.extract().unwrap().operations;
    held.sort_by_key(|operation| operation.unsigned.id_body.source_seq);
    assert_eq!(held, vec![earlier.clone(), own]);
    for refused in [later, noted] {
        assert!(matches!(
            loaded.append(&refused),
            Err(DocumentError::OperationDescriptorMismatch)
        ));
    }
    assert!(SignedOpDocument::create_with_operations(core(1), actor, limits, &[earlier]).is_ok());
    assert!(
        SignedOpDocument::create_with_operations(
            core(1),
            DocumentActor::new(DeviceId::from_bytes([68; 32]), 1).unwrap(),
            limits,
            &[fixture.sibling_operation(
                &mut sibling,
                2,
                kind,
                encode_canonical_body(&DeviceFeatures {
                    version: WireVersion::new(),
                    features: 0,
                    ext: Default::default(),
                })
                .unwrap(),
            )],
        )
        .is_err(),
        "generation one carries nothing"
    );
}

/// B2 with the owner's re-apply: an edit concurrent with a sibling's rotation loses, its device
/// writes it again on top exactly once, and the result survives a restart. The sibling is then
/// revoked at its checkpoint, the rotation's sole author: the rotation stays, and this device
/// writes into it and rotates past it.
#[test]
fn a_profile_edit_that_loses_to_a_sibling_rotation_is_reapplied_once() {
    let mut fixture = Fixture::new("al6-reapply");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.declare(device);

    // The sibling rotates; before its container arrives, this device edits generation one.
    let (checkpoint, generation, container) = fixture.sibling_rotation(&mut sibling);
    let late = fixture.edit(device, "late");
    fixture.deliver(generation, &container);
    let profile = fixture.prepared().base.profile().clone();
    assert!(
        profile
            .rejected
            .iter()
            .any(|rejected| rejected.operation_id == late
                && rejected.reason == ProfileRejectionReason::LateAfterRotation),
        "the concurrent edit loses to the rotation"
    );
    assert_eq!(fixture.profile_name(), "one");
    let report = fixture.maintain_with(device, PATIENT);
    let reapplied = report.reapplied.expect("the losing edit is written again");
    assert_ne!(reapplied, late);
    assert_eq!(fixture.profile_name(), "late");
    assert_eq!(fixture.maintain_with(device, PATIENT).reapplied, None);
    assert_eq!(
        fixture.own_edits_named(device, "late"),
        2,
        "the losing edit and exactly one re-apply"
    );
    let view = fixture.snapshot();
    unlocked.lock();
    fixture.reopen();
    assert_eq!(fixture.snapshot(), view);

    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.revoke(&sibling, &checkpoint);
    let prepared = fixture.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        checkpoint.unsigned.operation_id,
        "the revoked author's checkpoint stays authoritative"
    );
    assert_eq!(fixture.profile_name(), "late");
    fixture.edit(device, "after revoke");
    fixture.edit(device, "again");
    assert!(fixture.maintain_with(device, PATIENT).rotated.is_some());
    assert_eq!(fixture.profile_name(), "again");
    assert_eq!(*fixture.core_generations().last().unwrap(), 3);
}

/// Each step is its own transaction, so a crash between any two leaves a store that loads as it
/// was and that the next pass finishes: a rotation whose source head moved writes nothing; a
/// restart after the rotation commit detaches on the next pass; a restart between the carry and
/// the detach carries again idempotently; an interrupted prune resumes behind its cursor.
#[test]
fn rotation_crash_points_finish_on_the_next_pass() {
    let mut fixture = Fixture::new("al6-crash");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let selector = SourceSelector {
        account_id: fixture.account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
    };

    // A rotation whose source head moved writes neither its checkpoint nor its container.
    fixture.declare(device);
    for name in ["one", "two", "three"] {
        fixture.edit(device, name);
    }
    assert!(fixture.maintain(device).rotated.is_some());
    for name in ["four", "five", "six"] {
        fixture.edit(device, name);
    }
    let stale = fixture.prepared();
    fixture.edit(device, "seven");
    let head = fixture
        .app()
        .store()
        .local_sources()
        .head(selector)
        .unwrap();
    let generations = fixture.core_generations();
    assert!(matches!(
        AccountCheckpointUseCases::new(fixture.app())
            .rotate_if_due(selector, device, NOW, EAGER, &stale)
            .unwrap(),
        Step::Conflict
    ));
    assert_eq!(
        fixture
            .app()
            .store()
            .local_sources()
            .head(selector)
            .unwrap(),
        head
    );
    assert_eq!(fixture.core_generations(), generations);

    // Rotate again, stopping after the commit, before its detach.
    let use_cases = AccountCheckpointUseCases::new(fixture.app());
    let mut prepared = fixture.prepared();
    let second = use_cases
        .retry(&mut prepared, |prepared| {
            use_cases.rotate_if_due(selector, device, NOW, EAGER, prepared)
        })
        .unwrap()
        .expect("a rotation is due");
    assert_eq!(fixture.core_generations(), vec![1, 2, 3]);
    let view = fixture.snapshot();
    unlocked.lock();
    fixture.reopen();
    assert_eq!(fixture.snapshot(), view);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();

    // A sibling operation only generation one holds, above the applied checkpoint's covered
    // head: the carry must bring it into generation three before generation one goes.
    let late_block = fixture.sibling_operation(
        &mut sibling,
        1,
        AccountOperationKind::CONTACT_BLOCKED,
        encode_canonical_body(&hub_core::domain::AccountContactBlocked {
            version: WireVersion::new(),
            peer_account: AccountId::from_bytes([66; 32]),
            request_id: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    fixture.deliver(1, std::slice::from_ref(&late_block));
    let prepared = fixture.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        second
    );
    // Crash after the carry, before the detach.
    let target = prepared.core_authoring_target().unwrap();
    fixture
        .app()
        .local_documents()
        .merge_carried_operations(
            target.descriptor().clone(),
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
            std::slice::from_ref(&late_block),
        )
        .unwrap();
    let view = fixture.snapshot();
    unlocked.lock();
    fixture.reopen();
    assert_eq!(fixture.snapshot(), view);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();

    // Interrupt the prune after one row, then let the pass finish everything.
    let prepared = fixture.prepared();
    let applied = prepared.applied_checkpoint.clone().unwrap();
    let retention = rotation_retention(
        &applied,
        &prepared.sources,
        &DocumentCatalog::new(fixture.account_id, &account_descriptors(&prepared)).unwrap(),
        (device.device_id(), device.generation()),
    );
    let ceiling = retention
        .fallback
        .unwrap()
        .checkpoint
        .covered_head(device.device_id(), device.generation())
        .unwrap()
        .source_seq;
    let first = fixture
        .app()
        .store()
        .local_sources()
        .prune_covered_rows(selector, applied.operation_id(), ceiling, 1, |operation| {
            applied.prunes(operation)
        })
        .unwrap();
    assert!(!first.complete);
    unlocked.lock();
    fixture.reopen();
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let report = fixture.maintain(device);
    assert!(report.detached_documents >= 1);
    assert_eq!(
        report.carried, 0,
        "the earlier carry already holds the operation"
    );
    assert!(report.pruned_rows >= 1);
    assert_eq!(fixture.core_generations(), vec![2, 3]);
    assert!(
        fixture
            .prepared()
            .base
            .contacts()
            .accepted
            .iter()
            .any(|accepted| accepted.operation_id == late_block.unsigned.operation_id),
        "the carried operation still folds after its generation left"
    );
    assert_eq!(fixture.profile_name(), "seven");
    assert_eq!(fixture.maintain(device), AccountCheckpointReport::default());
}

/// The sibling's profile, block and Space join, each signed into generation one and delivered.
fn sibling_state(fixture: &Fixture, sibling: &mut Sibling, name: &str) -> (SignedOp, SignedOp) {
    let profile = fixture.sibling_operation(
        sibling,
        1,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&ProfileSet {
            version: WireVersion::new(),
            revision: 1,
            profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            display_name: BoundedString::new(name.to_owned()).unwrap(),
            about: None,
            status: None,
            small_avatar: None,
            banner: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let block = fixture.sibling_operation(
        sibling,
        1,
        AccountOperationKind::CONTACT_BLOCKED,
        encode_canonical_body(&hub_core::domain::AccountContactBlocked {
            version: WireVersion::new(),
            peer_account: AccountId::from_bytes([70; 32]),
            request_id: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let join = fixture.sibling_operation(
        sibling,
        1,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        encode_canonical_body(&SpaceDirectoryJoined {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([71; 32]),
            membership_operation_id: RoomOperationId::from_bytes([72; 32]),
            bootstrap: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    );
    fixture.deliver(1, &[profile, block.clone(), join.clone()]);
    (block, join)
}

/// The sibling rotates twice; each container arrives as sync delivers it. Returns the newest
/// checkpoint.
fn two_sibling_rotations(fixture: &Fixture, sibling: &mut Sibling) -> SignedOp {
    let (_, generation, container) = fixture.sibling_rotation(sibling);
    fixture.deliver(generation, &container);
    let (newest, generation, container) = fixture.sibling_rotation(sibling);
    fixture.deliver(generation, &container);
    assert_eq!(generation, 3);
    assert_eq!(
        fixture
            .prepared()
            .applied_checkpoint
            .unwrap()
            .operation_id(),
        newest.unsigned.operation_id
    );
    newest
}

fn holds_state(prepared: &PreparedAccountViewPublication, block: &SignedOp) {
    assert!(
        prepared
            .base
            .contacts()
            .accepted
            .iter()
            .any(|accepted| accepted.operation_id == block.unsigned.operation_id),
        "the block stands"
    );
    assert_eq!(
        prepared.base.space_directory().entries().len(),
        1,
        "the Space stands"
    );
}

/// F1: both rotations this device applies have one author, the sibling, so it keeps generation
/// one and prunes nothing. The sibling is then revoked with a freeze below both rotations, as a
/// device away for both would set it: the view falls back to the full fold with nothing lost,
/// this device writes into generation one, which it still holds and offers to siblings, and a
/// rotation of its own carries on.
#[test]
fn a_stale_revocation_of_the_author_of_two_rotations_keeps_the_view_whole() {
    let fixture = Fixture::new("al6-stale-freeze");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.declare(device);
    // A superseded own edit: pruning it, or dropping generation one, would leave a gap in this
    // device's chain once no checkpoint applies.
    fixture.edit(device, "draft");
    fixture.edit(device, "mine");
    let (block, join) = sibling_state(&fixture, &mut sibling, "sibling");
    two_sibling_rotations(&fixture, &mut sibling);
    let report = fixture.maintain(device);
    assert_eq!(report.detached_documents, 0);
    assert_eq!(report.pruned_rows, 0);
    assert_eq!(fixture.core_generations(), vec![1, 2, 3]);
    fixture.edit(device, "written into three");

    fixture.revoke(&sibling, &join);
    let prepared = fixture.prepared();
    assert!(
        prepared.applied_checkpoint.is_none(),
        "both rotations are frozen out"
    );
    assert_eq!(fixture.profile_name(), "written into three");
    holds_state(&prepared, &block);
    assert_eq!(
        fixture
            .app()
            .account_core_target_generation(fixture.account_id)
            .unwrap(),
        1
    );
    let entries: Vec<_> = fixture
        .app()
        .store()
        .documents()
        .catalog_entries(fixture.account_id)
        .unwrap()
        .into_iter()
        .map(|entry| hub_core::device_catalog::CatalogEntry {
            version: WireVersion::new(),
            document_id: entry.document_id,
            descriptor: entry.descriptor,
            heads: hub_core::device_sync::SyncHeads::new(entry.heads).unwrap(),
        })
        .collect();
    let synced: Vec<_> = crate::device_catalog::synced_core_entries(&entries, 1)
        .into_iter()
        .filter_map(|entry| Some(entry.descriptor.account.as_ref()?.generation))
        .collect();
    assert_eq!(
        synced,
        vec![3, 2, 1],
        "the generation written to is offered"
    );

    fixture.edit(device, "after");
    assert_eq!(
        fixture.core_generations(),
        vec![1, 2, 3],
        "generation one is written to as held, never recreated"
    );
    assert_eq!(fixture.profile_name(), "after");
    assert!(fixture.maintain(device).rotated.is_some());
    assert_eq!(*fixture.core_generations().last().unwrap(), 4);
    assert_eq!(fixture.profile_name(), "after");
    holds_state(&fixture.prepared(), &block);
}

/// F2: a backup taken after two rotations restores the whole account on a store that lost
/// every account core and has no sibling to sync from: the backup's operations go into the
/// container of its applied rotation, which carries those of the earlier generations.
#[test]
fn a_backup_after_two_rotations_restores_profile_contacts_and_spaces() {
    let fixture = Fixture::new("al6-backup");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.declare(device);
    let (block, _) = sibling_state(&fixture, &mut sibling, "restored");
    let newest = two_sibling_rotations(&fixture, &mut sibling);
    assert_eq!(fixture.profile_name(), "restored");
    let root = fixture
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(fixture.account_id, VaultRecordKind::Root),
            &fixture.password,
            NOW,
        )
        .unwrap();
    let backup = fixture
        .app()
        .export_account_state(
            Some(&root),
            ExportPreferences {
                language: BoundedString::new("en".to_owned()).unwrap(),
                theme: BoundedString::new("dark".to_owned()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: BoundedVec::new(Vec::new()).unwrap(),
                spaces: BoundedVec::new(Vec::new()).unwrap(),
                desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
                ext: Default::default(),
            },
            &mut OsEntropy,
        )
        .unwrap();

    // Every account core is lost; only this device's own source log remains, from which
    // startup recovery writes generation one again.
    let documents = fixture.app().store().documents();
    for entry in documents.catalog_entries(fixture.account_id).unwrap() {
        if entry
            .descriptor
            .account
            .is_some_and(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
        {
            documents
                .detach(fixture.account_id, entry.document_id, entry.revision)
                .unwrap();
        }
    }
    let identity = fixture.app().store().local_identity().unwrap().unwrap();
    fixture
        .app()
        .recover_local_account_core_document(identity)
        .unwrap();
    fixture
        .app()
        .rebuild_account_view(fixture.account_id)
        .unwrap();
    assert!(fixture.prepared().base.profile().profile.is_none());

    let adoption = fixture
        .app()
        .adopt_account_backup(Some(&root), backup.bytes())
        .unwrap();
    assert!(adoption.account_records_merged > 0);
    assert_eq!(adoption.account_records_left, 0);
    assert_eq!(fixture.core_generations(), vec![1, 3]);
    let prepared = fixture.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        newest.unsigned.operation_id
    );
    assert_eq!(fixture.profile_name(), "restored");
    holds_state(&prepared, &block);
}

/// D9 cadence: in a two-device account the sibling does every threshold rotation, and this
/// device's own threshold never fires. Trailing the sibling's rotations, it rotates at any
/// backlog whenever it has no fallback by the sibling's other author within one generation, so
/// it never holds more than a few core generations and its superseded rows are pruned.
#[test]
fn a_device_trailing_a_siblings_rotations_rotates_and_stays_bounded() {
    const NEVER: RotationPolicy = RotationPolicy {
        superseded_operations: u64::MAX,
        superseded_bytes: u64::MAX,
        core_bytes: u64::MAX,
        core_bytes_step: 0,
        trails: true,
    };
    let fixture = Fixture::new("al6-trailing");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.declare(device);
    let mut rotated = 0;
    let mut pruned = 0;
    for round in 0..6 {
        fixture.edit(device, &format!("round {round} a"));
        fixture.edit(device, &format!("round {round} b"));
        let (_, generation, container) = fixture.sibling_rotation(&mut sibling);
        fixture.deliver(generation, &container);
        // One edit above the sibling's checkpoint, superseded by the next: a backlog of one.
        fixture.edit(device, &format!("round {round} c"));
        fixture.edit(device, &format!("round {round} d"));
        let report = fixture.maintain_with(device, NEVER);
        rotated += usize::from(report.rotated.is_some());
        pruned += report.pruned_rows;
        assert!(
            fixture.core_generations().len() <= 3,
            "round {round} holds {:?}",
            fixture.core_generations()
        );
        assert_eq!(fixture.profile_name(), format!("round {round} d"));
        assert_eq!(
            fixture.maintain_with(device, NEVER).rotated,
            None,
            "no rotation in turn"
        );
    }
    assert_eq!(
        rotated, 3,
        "every other sibling rotation leaves this device trailing"
    );
    assert!(pruned > 0);
    assert_eq!(
        fixture.own_edits_named(device, "round 0 a"),
        0,
        "a superseded own row is pruned"
    );
}
