//! P-ACCOUNT-LOG AL6 maintenance on a real store: declarations, rotation, re-apply, detach and
//! pruning, across restarts. A sibling's operations reach the store the way device sync
//! delivers them, as signed operations merged into its account-core documents. Rotation
//! thresholds are injected so a scenario needs a few profile edits rather than 256; time is
//! fixed.

use hub_core::{
    account_state_export::ExportPreferences,
    bounded::{BoundedString, BoundedVec},
    codec::decode_canonical_body,
    domain::{
        AccountCheckpointCoveredHead, ProfileSet, SpaceDirectoryJoined,
        derive_account_checkpoint_current_digest,
    },
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId, RoomOperationId},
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

/// The canonical account-operation payload of a checkpoint body, assembled without this build's
/// selected-body validation so a critical field it does not know can be tested.
fn checkpoint_payload(body: Vec<u8>) -> Vec<u8> {
    let mut payload = postcard::to_allocvec(&WireVersion::new()).unwrap();
    payload.extend(postcard::to_allocvec(&AccountOperationKind::ACCOUNT_CHECKPOINT).unwrap());
    payload
        .extend(postcard::to_allocvec(&OperationCausalParents::new(Vec::new()).unwrap()).unwrap());
    payload.extend(postcard::to_allocvec(&AccountOperationBody::new(body).unwrap()).unwrap());
    payload
}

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

    /// An independent store with the same identity and authority, but no account documents,
    /// local source rows or recovered state. Backup adoption must supply all signed state.
    fn empty_backup_recipient(&self, password: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let mut governance = load_governance(self.app().store(), self.account_id)
            .unwrap()
            .operations;
        governance.sort_by_key(|operation| operation.unsigned.id_body.logical_height);
        let initial = governance.remove(0);
        let vault = self.app().store().vault();
        let identity = hub_store::InitialIdentity::new(
            vault
                .load(VaultKey::new(self.account_id, VaultRecordKind::Root))
                .unwrap()
                .record()
                .clone(),
            vault
                .load(VaultKey::new(self.account_id, VaultRecordKind::Device))
                .unwrap()
                .record()
                .clone(),
            initial,
        )
        .unwrap();
        app.store().install_initial_identity(&identity).unwrap();
        let recipient = Self {
            directory,
            password: VaultPassword::new(password),
            app: Some(app),
            account_id: self.account_id,
            root: AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap(),
        };
        for operation in governance {
            recipient.append_governance(operation);
        }
        let identity = recipient.app().store().local_identity().unwrap().unwrap();
        recipient
            .app()
            .recover_local_account_core_document(identity)
            .unwrap();
        recipient
            .app()
            .rebuild_account_view(self.account_id)
            .unwrap();
        recipient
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
                    automated: None,
                },
                NOW,
            )
            .unwrap()
            .operation_id
    }

    fn declare(&self, device: &DeviceKeyBundle) -> Option<OperationId> {
        self.app()
            .account_checkpoints()
            .declare_device(device, NOW)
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

    fn append_governance(&self, operation: GovernanceEnvelope) {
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
        let (parents, height) = self.next_governance();
        self.append_governance(
            self.root
                .authorize_device(&key, IrohEndpointId::from_bytes([64; 32]), parents, height)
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

    /// Signs the sibling's next operation with raw account-operation payload bytes.
    fn sibling_payload_operation(
        &self,
        sibling: &mut Sibling,
        generation: u32,
        payload: Vec<u8>,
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
        let operation = build_operation_with_payload(
            &sibling.key,
            manifest,
            &descriptor,
            sibling.head,
            payload,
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
                test_origin_catalog(self.account_id),
            )
            .unwrap();
        assert_eq!(merge.refused, 0);
    }

    fn declare_sibling(&self, sibling: &mut Sibling) -> SignedOp {
        let declaration = self.sibling_operation(
            sibling,
            1,
            AccountOperationKind::DEVICE_FEATURES,
            encode_canonical_body(&DeviceFeatures {
                version: WireVersion::new(),
                features: 0,
                ext: Default::default(),
            })
            .unwrap(),
        );
        self.deliver(1, std::slice::from_ref(&declaration));
        declaration
    }

    /// The sibling's rotation of the account as this store holds it now: its checkpoint, the
    /// generation it opens, and that container's operations, still to be delivered.
    fn sibling_rotation(&self, sibling: &mut Sibling) -> (SignedOp, u32, Vec<SignedOp>) {
        let prepared = self.prepared();
        let applied = prepared.applied_checkpoint.as_ref();
        let heads = &prepared.base.profile().heads;
        let (checkpoint, head_ids) = prepare_rotating_account_checkpoint(
            applied,
            &prepared.sources,
            heads,
            &prepared.revoked,
        )
        .unwrap();
        let current = rotating_current_set(
            &prepared.sources,
            heads,
            applied.map(AppliedAccountCheckpoint::operation_id),
            &prepared.revoked,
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
                .filter(|operation| {
                    let id = operation.unsigned.operation_id;
                    current.contains(&id) || head_ids.contains(&id)
                })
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
        "one edit supersedes nothing"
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

/// Rule G (AP-5): a rotation opens the smallest generation above `max(anchor, applied)` that no
/// held container occupies, and refuses to open one beyond the anchor window.
#[test]
fn rotation_skips_a_held_container_and_stays_inside_the_window() {
    assert_eq!(next_core_generation(1, None, &BTreeSet::new()), Some(2));
    assert_eq!(
        next_core_generation(1, None, &BTreeSet::from([2, 3])),
        Some(4)
    );
    assert_eq!(
        next_core_generation(1, None, &(2..=1024).collect()),
        Some(1025)
    );
    assert_eq!(
        next_core_generation(1, None, &(2..=1025).collect()),
        None,
        "the next free generation lies beyond the window"
    );

    let fixture = Fixture::new("al6-window");
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    // Junk containers at a + 1 and a + 2 are held but do not apply, so the anchor stays one.
    for generation in [2, 3] {
        let descriptor =
            AccountDocumentDescriptor::account_core_generation(fixture.account_id, generation)
                .unwrap();
        let stored =
            hub_store::DocumentDescriptor::new(fixture.account_id, descriptor.body.clone())
                .unwrap();
        let mut document = SignedOpDocument::create(
            descriptor,
            DocumentActor::new(device.device_id(), device.generation()).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
        let bytes = document.save().unwrap();
        fixture
            .app()
            .store()
            .documents()
            .compare_and_replace(&stored, None, &[], &bytes)
            .unwrap();
    }
    assert_eq!(
        fixture
            .app()
            .store()
            .account_views()
            .anchor_generation(fixture.account_id)
            .unwrap(),
        1
    );
    fixture.edit(device, "two");
    fixture.edit(device, "three");
    let rotated = fixture
        .maintain(device)
        .rotated
        .expect("the rotation opens the next free generation");
    let prepared = fixture.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        rotated
    );
    assert_eq!(
        prepared
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .core_generation(),
        4,
        "generations two and three are held, so four is the first free one"
    );
}

/// Forward compatibility: a sibling checkpoint carrying a critical extension field this build
/// cannot read is a loud diagnostic that blocks rotation, and the checkpoint below stays applied.
#[test]
fn a_device_does_not_rotate_past_a_checkpoint_it_cannot_read() {
    let fixture = Fixture::new("al6-unreadable-checkpoint");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.edit(device, "two");
    fixture.edit(device, "three");
    let applied = fixture
        .maintain(device)
        .rotated
        .expect("the first rotation is due");

    let prepared = fixture.prepared();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        prepared.applied_checkpoint.as_ref(),
        &prepared.sources,
        &prepared.base.profile().heads,
        &prepared.revoked,
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    let unreadable = fixture.sibling_payload_operation(&mut sibling, 3, checkpoint_payload(body));
    fixture.deliver(3, std::slice::from_ref(&unreadable));
    // A rotation would be due without the unreadable checkpoint: two events supersede the applied
    // one even for the manifest's second-ranked device.
    fixture.edit(device, "four");
    fixture.edit(device, "five");

    let prepared = fixture.prepared();
    assert!(
        prepared
            .rotation_diagnostics
            .iter()
            .any(|diagnostic| matches!(
                diagnostic,
                RotationDiagnostic::UnknownToThisBuild { checkpoint }
                    if *checkpoint == unreadable.unsigned.operation_id
            ))
    );
    let report = fixture.maintain(device);
    assert_eq!(report.rotated, None);
    assert_eq!(
        report.diagnostic,
        Some(AccountCheckpointDiagnostic::CheckpointUnknownToThisBuild)
    );
    assert_eq!(
        fixture
            .prepared()
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .operation_id(),
        applied
    );
    assert_eq!(
        fixture.core_generations(),
        vec![1, 2, 3],
        "no generation opens past the unreadable checkpoint"
    );

    // Once the unreadable checkpoint's author leaves the current manifest, the diagnostic is gone
    // and this device writes the next rotation past the held generation.
    fixture.revoke(&sibling, &unreadable);
    let prepared = fixture.prepared();
    assert!(
        !prepared
            .rotation_diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "a removed author's unreadable checkpoint is a silent skip"
    );
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        applied,
        "the lower checkpoint still applies"
    );
    assert!(
        !fixture.core_generations().contains(&4),
        "the held generation is still the newest one"
    );

    let report = fixture.maintain(device);
    let rotated = report
        .rotated
        .expect("the next rotation is written after the author is removed");
    assert_eq!(report.diagnostic, None);
    let prepared = fixture.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        rotated,
        "the next rotation applies"
    );
    assert_eq!(
        prepared
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .core_generation(),
        4,
        "the held unreadable container makes four the next free generation"
    );
}

/// AP-5 coverage lifetime: an unreadable checkpoint whose author a revocation froze out is a
/// silent skip, so one compromised device cannot block its siblings' rotation.
#[test]
fn a_frozen_out_author_does_not_block_rotation_with_an_unreadable_checkpoint() {
    let fixture = Fixture::new("al6-frozen-unreadable-checkpoint");
    let mut sibling = fixture.authorize_sibling();
    let declaration = fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.edit(device, "two");
    fixture.edit(device, "three");
    fixture
        .maintain(device)
        .rotated
        .expect("the first rotation is due");

    let prepared = fixture.prepared();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        prepared.applied_checkpoint.as_ref(),
        &prepared.sources,
        &prepared.base.profile().heads,
        &prepared.revoked,
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    fixture.sibling_payload_operation(&mut sibling, 3, checkpoint_payload(body));

    // Freeze the sibling at its declaration: the unreadable checkpoint above it is FreezeExcluded
    // and the current manifest no longer lists the author.
    fixture.revoke(&sibling, &declaration);
    let prepared = fixture.prepared();
    assert!(
        !prepared
            .rotation_diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "a frozen-out author's unreadable checkpoint is a silent skip"
    );
    fixture.edit(device, "four");
    fixture.edit(device, "five");
    let report = fixture.maintain(device);
    assert_eq!(report.diagnostic, None);
    let rotated = report
        .rotated
        .expect("the frozen-out checkpoint does not block the next rotation");
    assert_eq!(
        fixture
            .prepared()
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .operation_id(),
        rotated
    );
}

/// AP-5 coverage lifetime: only an unknown critical field is loud. A truncated checkpoint body and
/// a non-canonical encoding stay silent skips and do not stop the next rotation.
#[test]
fn a_malformed_checkpoint_body_does_not_stop_rotation() {
    let fixture = Fixture::new("al6-malformed-checkpoint");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.edit(device, "two");
    let head = fixture.edit(device, "three");
    fixture
        .maintain(device)
        .rotated
        .expect("the first rotation is due");

    let prepared = fixture.prepared();
    let (checkpoint, _) = prepare_rotating_account_checkpoint(
        prepared.applied_checkpoint.as_ref(),
        &prepared.sources,
        &prepared.base.profile().heads,
        &prepared.revoked,
    )
    .unwrap();
    let mut truncated = encode_canonical_body(&checkpoint).unwrap();
    truncated.pop();
    let truncated =
        fixture.sibling_payload_operation(&mut sibling, 3, checkpoint_payload(truncated));

    let minimal = AccountCheckpoint {
        version: WireVersion::new(),
        previous: None,
        covered: BoundedVec::new(vec![AccountCheckpointCoveredHead {
            device_id: device.device_id(),
            device_generation: device.generation(),
            source_seq: 3,
            operation_id: head,
        }])
        .unwrap(),
        current_count: 0,
        current_digest: derive_account_checkpoint_current_digest(&BTreeSet::new()),
        ext: Default::default(),
    };
    let mut noncanonical = encode_canonical_body(&minimal).unwrap();
    assert_eq!(noncanonical[2], 0x01, "the one-head length prefix");
    noncanonical.splice(2..3, [0x81, 0x00]);
    assert!(matches!(
        decode_canonical_body::<AccountCheckpoint>(&noncanonical),
        Err(hub_core::codec::CanonicalWireError::NonCanonical)
    ));
    let noncanonical =
        fixture.sibling_payload_operation(&mut sibling, 3, checkpoint_payload(noncanonical));
    fixture.deliver(3, &[truncated, noncanonical]);
    fixture.edit(device, "seven");
    fixture.edit(device, "eight");
    fixture.edit(device, "nine");

    let prepared = fixture.prepared();
    assert!(
        !prepared
            .rotation_diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "malformed checkpoint bodies are not unreadable checkpoints"
    );
    let report = fixture.maintain(device);
    assert_eq!(report.diagnostic, None);
    let rotated = report
        .rotated
        .expect("a malformed checkpoint body does not stop the next rotation");
    assert_eq!(
        fixture
            .prepared()
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .operation_id(),
        rotated
    );
}

/// Forward compatibility: a device holding only the rotation containers still reports an active
/// sibling's unreadable checkpoint, even though its copy of the author's chain does not start at
/// source sequence one. The lower checkpoint stays applied.
#[test]
fn a_device_holding_only_the_rotation_containers_reports_an_unreadable_checkpoint() {
    let fixture = Fixture::new("al6-unreadable-rotation-only");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let features = encode_canonical_body(&DeviceFeatures {
        version: WireVersion::new(),
        features: 0,
        ext: Default::default(),
    })
    .unwrap();
    for _ in 0..2 {
        let operation = fixture.sibling_operation(
            &mut sibling,
            1,
            AccountOperationKind::DEVICE_FEATURES,
            features.clone(),
        );
        fixture.deliver(1, std::slice::from_ref(&operation));
    }
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.edit(device, "two");
    fixture.edit(device, "three");
    let applied = fixture
        .maintain(device)
        .rotated
        .expect("the first rotation is due");

    let prepared = fixture.prepared();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        prepared.applied_checkpoint.as_ref(),
        &prepared.sources,
        &prepared.base.profile().heads,
        &prepared.revoked,
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    let unreadable = fixture.sibling_payload_operation(&mut sibling, 3, checkpoint_payload(body));

    // A second store seeded with the same identity receives only the two containers; the
    // sibling's first two operations stay in the source store's generation one.
    let recipient = fixture.empty_backup_recipient("al6-unreadable-rotation-only-recipient");
    let generation_two =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, 2).unwrap();
    let bytes = fixture
        .app()
        .store()
        .documents()
        .get(fixture.account_id, generation_two.document_id)
        .unwrap()
        .unwrap()
        .bytes;
    let (extracted, _) =
        SignedOpDocument::extract_saved(generation_two, &bytes, DocumentLimits::production())
            .unwrap();
    recipient.deliver(2, &extracted.operations);
    recipient.deliver(3, std::slice::from_ref(&unreadable));
    assert_eq!(
        recipient.core_generations(),
        vec![2, 3],
        "the recipient holds only the rotation containers"
    );

    let prepared = recipient.prepared();
    assert!(
        prepared
            .rotation_diagnostics
            .iter()
            .any(|diagnostic| matches!(
                diagnostic,
                RotationDiagnostic::UnknownToThisBuild { checkpoint }
                    if *checkpoint == unreadable.unsigned.operation_id
            )),
        "the active sibling's unreadable checkpoint is reported from the containers alone"
    );
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        applied,
        "the lower checkpoint stays applied"
    );
}

/// Forward compatibility: the acceptance half on its own. An unreadable checkpoint whose author
/// stays active but whose final source does not accept the operation is a silent skip.
#[test]
fn an_active_authors_unaccepted_unreadable_checkpoint_is_silent() {
    let fixture = Fixture::new("al6-unreadable-unaccepted");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.edit(device, "two");
    fixture.edit(device, "three");
    let applied = fixture
        .maintain(device)
        .rotated
        .expect("the first rotation is due");

    let prepared = fixture.prepared();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        prepared.applied_checkpoint.as_ref(),
        &prepared.sources,
        &prepared.base.profile().heads,
        &prepared.revoked,
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    // A gap above the lower checkpoint's covered head: no checkpoint vouches for the missing
    // predecessor, so the author's final source buffers the operation.
    let descriptor =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, 3).unwrap();
    let manifest = fixture
        .app()
        .current_manifest_authority(fixture.account_id)
        .unwrap()
        .manifest()
        .manifest_id;
    let unreadable = build_operation_with_payload(
        &sibling.key,
        manifest,
        &descriptor,
        Some(SourceHead {
            source_seq: 8,
            operation_id: OperationId::from_bytes([0x99; 32]),
        }),
        checkpoint_payload(body),
        NOW,
    )
    .unwrap();
    fixture.deliver(3, std::slice::from_ref(&unreadable));

    let prepared = fixture.prepared();
    assert!(
        !prepared
            .rotation_diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "an operation the author's final source does not accept is a silent skip"
    );
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        applied,
        "the lower checkpoint stays applied"
    );
    assert!(
        fixture
            .app()
            .current_manifest_authority(fixture.account_id)
            .unwrap()
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == sibling.key.device_id()
                && entry.device_generation == sibling.key.generation()),
        "the fixture keeps the author active"
    );
}

/// Rule H (AP-5): the rotation carries every covered head operation into its container, so any
/// device holding only the container can prove each covered head.
#[test]
fn a_rotation_carries_every_covered_head() {
    let fixture = Fixture::new("al6-rule-h-heads");
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.edit(device, "one");
    fixture.edit(device, "two");
    let rotated = fixture
        .maintain(device)
        .rotated
        .expect("two superseded edits rotate the core");
    let generation_two =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, 2).unwrap();
    let bytes = fixture
        .app()
        .store()
        .documents()
        .get(fixture.account_id, generation_two.document_id)
        .unwrap()
        .unwrap()
        .bytes;
    let (extracted, _) =
        SignedOpDocument::extract_saved(generation_two, &bytes, DocumentLimits::production())
            .unwrap();
    let checkpoint_operation = extracted
        .operations
        .iter()
        .find(|operation| operation.unsigned.operation_id == rotated)
        .unwrap();
    let payload = decode_canonical_body::<hub_core::domain::AccountOperationPayload>(
        checkpoint_operation.unsigned.id_body.payload.as_slice(),
    )
    .unwrap();
    let checkpoint = decode_canonical_body::<hub_core::domain::AccountCheckpoint>(
        payload.operation_body.as_slice(),
    )
    .unwrap();
    let carried: BTreeSet<_> = extracted
        .operations
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    assert!(!checkpoint.covered.as_slice().is_empty());
    for head in checkpoint.covered.as_slice() {
        assert!(
            carried.contains(&head.operation_id),
            "covered head {:?} is not carried",
            head.operation_id
        );
    }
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
        features: 0,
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
        test_origin_catalog(fixture.account_id),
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
    assert!(
        SignedOpDocument::create_with_operations(
            core(1),
            actor,
            limits,
            &[earlier],
            test_origin_catalog(fixture.account_id),
        )
        .is_ok()
    );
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
            test_origin_catalog(fixture.account_id),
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
        AccountOperationKind::SPACE_DIRECTORY_LEFT,
        unjoined_left(66),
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
            test_origin_catalog(fixture.account_id),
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
            .accepts_source_operation(late_block.unsigned.operation_id),
        "the carried operation still folds after its generation left"
    );
    assert_eq!(fixture.profile_name(), "seven");
    assert_eq!(fixture.maintain(device), AccountCheckpointReport::default());
}

/// The end of an incarnation `marker` names, which no device joined: a record that carries state
/// but no profile.
fn unjoined_left(marker: u8) -> Vec<u8> {
    encode_canonical_body(&hub_core::domain::SpaceDirectoryLeft {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([marker; 32]),
        membership_operation_id: RoomOperationId::from_bytes([marker; 32]),
        reason: hub_core::wire::SpaceDirectoryLeftReason::LEFT,
        ext: Default::default(),
    })
    .unwrap()
}

/// The sibling's profile, an ended unjoined incarnation and a Space join, each signed into
/// generation one and delivered.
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
            banner: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let block = fixture.sibling_operation(
        sibling,
        1,
        AccountOperationKind::SPACE_DIRECTORY_LEFT,
        unjoined_left(70),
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

/// The sibling's state stands: the ended incarnation `block` names stays ended, by the original
/// record or, once the sibling is revoked and retired (H22), by a live device's verbatim copy.
fn holds_state(prepared: &PreparedAccountViewPublication, block: &SignedOp) {
    let left = decode_canonical_body::<hub_core::domain::AccountOperationPayload>(
        block.unsigned.id_body.payload.as_slice(),
    )
    .and_then(|payload| {
        decode_canonical_body::<hub_core::domain::SpaceDirectoryLeft>(
            payload.operation_body.as_slice(),
        )
    })
    .unwrap();
    assert!(
        prepared
            .base
            .space_directory()
            .has_left(left.room_id, left.membership_operation_id),
        "the ended incarnation stands"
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

#[test]
fn a_backup_with_frozen_rotations_restores_into_generation_one() {
    backup_with_frozen_rotations_restores_signed_state(false);
}

#[test]
fn a_backup_with_frozen_rotations_restores_later_signed_origins() {
    backup_with_frozen_rotations_restores_signed_state(true);
}

/// Rule G (AP-5): a restore seeds the backup's anchor before its first rebuild, so the restored
/// device applies the backup's rotation and bounds any later one by that anchor.
#[test]
fn a_restore_seeds_the_anchor_before_its_first_rebuild() {
    let fixture = Fixture::new("al6-restore-anchor");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    sibling_state(&fixture, &mut sibling, "restored");
    let newest = two_sibling_rotations(&fixture, &mut sibling);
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
        .export_account_state(Some(&root), backup_test_preferences(), &mut OsEntropy)
        .unwrap();
    let recipient = fixture.empty_backup_recipient("al6-restore-anchor");
    assert_eq!(
        recipient
            .app()
            .store()
            .account_views()
            .anchor_generation(fixture.account_id)
            .unwrap(),
        1,
        "the empty recipient starts at the default anchor"
    );
    let recipient_root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let adoption = recipient
        .app()
        .adopt_account_backup(Some(&recipient_root), backup.bytes())
        .unwrap();
    assert!(adoption.account_records_merged > 0);
    assert_eq!(
        recipient
            .app()
            .store()
            .account_views()
            .anchor_generation(recipient.account_id)
            .unwrap(),
        3,
        "the restore seeds the generation the backup applied"
    );
    let prepared = recipient.prepared();
    assert_eq!(
        prepared.applied_checkpoint.as_ref().unwrap().operation_id(),
        newest.unsigned.operation_id
    );
    assert_eq!(
        prepared
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .core_generation(),
        3
    );
    assert_eq!(
        next_core_generation(3, Some(3), &(4..=1027).collect()),
        None,
        "a full window above the seeded anchor refuses the next generation"
    );
}

fn backup_with_frozen_rotations_restores_signed_state(later_origin: bool) {
    let fixture = Fixture::new("as7-backup-no-applied");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.declare(device);
    let (block, join) = sibling_state(&fixture, &mut sibling, "restored");
    two_sibling_rotations(&fixture, &mut sibling);
    let edit = later_origin.then(|| fixture.edit(device, "local survives"));
    let expected_profile = if later_origin {
        "local survives"
    } else {
        "restored"
    };
    let expected_generations = if later_origin { vec![1, 3] } else { vec![1] };
    fixture.revoke(&sibling, &join);
    assert!(fixture.prepared().applied_checkpoint.is_none());
    assert_eq!(fixture.profile_name(), expected_profile);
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

    let plaintext = root.open_account_backup(backup.bytes()).unwrap();
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&plaintext).unwrap();
    assert!(snapshot.applied_checkpoint.is_none());
    if let Some(edit) = edit {
        let carried_edit = snapshot
            .account_carry
            .as_slice()
            .iter()
            .find(|operation| operation.unsigned.operation_id == edit)
            .expect("the backup carries the accepted profile edit");
        assert_eq!(
            carried_edit.unsigned.id_body.document_id,
            AccountDocumentDescriptor::account_core_generation(fixture.account_id, 3)
                .unwrap()
                .document_id
        );
    }

    let mut recipient = fixture.empty_backup_recipient("as7-backup-no-applied");
    assert_eq!(recipient.own_edits_named(device, "local survives"), 0);
    assert!(recipient.prepared().applied_checkpoint.is_none());
    assert!(recipient.prepared().base.profile().profile.is_none());
    assert!(
        recipient
            .prepared()
            .base
            .space_directory()
            .entries()
            .is_empty()
    );
    let recipient_root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let adoption = recipient
        .app()
        .adopt_account_backup(Some(&recipient_root), backup.bytes())
        .unwrap();
    assert!(adoption.account_records_merged > 0);
    assert_eq!(recipient.core_generations(), expected_generations);
    let prepared = recipient.prepared();
    assert!(prepared.applied_checkpoint.is_none());
    assert_eq!(recipient.profile_name(), expected_profile);
    assert_eq!(adoption.account_records_left, 0);
    holds_state(&prepared, &block);
    recipient_root.lock();
    recipient.reopen();
    assert_eq!(recipient.core_generations(), expected_generations);
    assert_eq!(recipient.profile_name(), expected_profile);
    holds_state(&recipient.prepared(), &block);
}

/// A numeric generation is not a work budget. An original-only core remains bounded even at
/// u32::MAX, across schema verification, backup validation, adoption and a cold restart.
#[test]
fn a_backup_restores_sparse_original_cores_without_inferring_generation_ranges() {
    let fixture = Fixture::new("as7-backup-sparse-origin");
    let mut sibling = fixture.authorize_sibling();
    let unlocked = fixture.unlock();
    fixture.declare(unlocked.signing_device());
    let profile = fixture.sibling_operation(
        &mut sibling,
        u32::MAX,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&ProfileSet {
            version: WireVersion::new(),
            revision: 1,
            profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            display_name: BoundedString::new("sparse original".to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let descriptor =
        AccountDocumentDescriptor::account_core_generation(fixture.account_id, u32::MAX).unwrap();
    let actor = DocumentActor::new(sibling.key.device_id(), sibling.key.generation()).unwrap();
    let mut original = SignedOpDocument::create_with_operations(
        descriptor.clone(),
        actor.clone(),
        DocumentLimits::production(),
        std::slice::from_ref(&profile),
        test_origin_catalog(fixture.account_id),
    )
    .unwrap();
    let mut cold = SignedOpDocument::load(
        descriptor.clone(),
        actor,
        &original.save().unwrap(),
        DocumentLimits::production(),
    )
    .unwrap();
    assert_eq!(cold.extract().unwrap().operations, vec![profile.clone()]);
    fixture.deliver(u32::MAX, std::slice::from_ref(&profile));
    assert_eq!(fixture.profile_name(), "sparse original");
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
        .export_account_state(Some(&root), backup_test_preferences(), &mut OsEntropy)
        .unwrap();
    let plaintext = root.open_account_backup(backup.bytes()).unwrap();
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&plaintext).unwrap();
    assert!(snapshot.applied_checkpoint.is_none());
    let version =
        hub_crypto::account_backup::verify_account_backup(backup.bytes(), fixture.account_id)
            .unwrap()
            .envelope()
            .unsigned
            .metadata
            .backup_version;

    let mut recipient = fixture.empty_backup_recipient("as7-backup-sparse-origin");
    let recipient_root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let adopted = recipient
        .app()
        .adopt_account_backup(Some(&recipient_root), backup.bytes())
        .unwrap();
    assert_eq!(adopted.account_records_left, 0);
    assert_eq!(recipient.core_generations(), vec![1, u32::MAX]);
    assert_eq!(recipient.profile_name(), "sparse original");
    let saved = recipient
        .app()
        .store()
        .documents()
        .get(recipient.account_id, descriptor.document_id)
        .unwrap()
        .unwrap();
    let (carried, _) = SignedOpDocument::extract_saved(
        descriptor.clone(),
        &saved.bytes,
        DocumentLimits::production(),
    )
    .unwrap();
    assert_eq!(
        carried.operations,
        vec![profile.clone()],
        "the original signature and document binding survive"
    );
    recipient_root.lock();
    recipient.reopen();
    assert_eq!(recipient.core_generations(), vec![1, u32::MAX]);
    assert_eq!(recipient.profile_name(), "sparse original");

    // Signed backup metadata never substitutes another descriptor for a signed document id.
    let mut malformed = descriptor.body.clone();
    malformed.partition = 1;
    let foreign = AccountDocumentDescriptor::account_core_generation(
        AccountId::from_bytes([80; 32]),
        u32::MAX,
    )
    .unwrap();
    let noncore = AccountDocumentDescriptor::note(fixture.account_id, 0, u32::MAX).unwrap();
    for wrong_origin in [malformed, foreign.body, noncore.body.clone()] {
        let mut invalid = snapshot.clone();
        invalid.origin_descriptors = BoundedVec::new(
            invalid
                .origin_descriptors
                .as_slice()
                .iter()
                .map(|body| {
                    if *body == descriptor.body {
                        wrong_origin.clone()
                    } else {
                        body.clone()
                    }
                })
                .collect(),
        )
        .unwrap();
        assert_later_record_is_refused(&fixture, &root, version, &invalid);
    }

    // Even a correctly signed, descriptor-bound record must pass domain and source admission.
    let manifest = profile.unsigned.id_body.author_manifest_id;
    let invalid_body = source_inert_operation(&sibling.key, manifest, &descriptor, None);
    let wrong_kind = build_operation(
        &sibling.key,
        manifest,
        &noncore,
        None,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&ProfileSet {
            version: WireVersion::new(),
            revision: 1,
            profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            display_name: BoundedString::new("not a core".to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        })
        .unwrap(),
        NOW,
    )
    .unwrap();
    for rejected in [invalid_body, wrong_kind] {
        let mut invalid = snapshot.clone();
        let mut records: Vec<_> = invalid
            .account_carry
            .as_slice()
            .iter()
            .filter(|record| record.unsigned.operation_id != profile.unsigned.operation_id)
            .cloned()
            .collect();
        records.push(rejected);
        records.sort_by_key(|record| record.unsigned.operation_id);
        invalid.account_carry = BoundedVec::new(records).unwrap();
        let mut origins = invalid.origin_descriptors.as_slice().to_vec();
        origins.push(noncore.body.clone());
        invalid.origin_descriptors = BoundedVec::new(origins).unwrap();
        assert_later_record_is_refused(&fixture, &root, version, &invalid);
    }
    let (parents, height) = fixture.next_governance();
    fixture.append_governance(
        fixture
            .root
            .revoke_device(
                sibling.key.device_id(),
                sibling.key.generation(),
                0,
                None,
                parents,
                height,
            )
            .unwrap(),
    );
    assert_later_record_is_refused(&fixture, &root, version, &snapshot);
}

fn assert_later_record_is_refused(
    source: &Fixture,
    root: &hub_crypto::RootVaultSession,
    version: hub_core::account_backup::AccountBackupVersion,
    snapshot: &hub_core::account_state_export::AccountStateExport,
) {
    let canonical = encode_canonical_body(snapshot);
    let malformed = canonical.is_err();
    let bytes = canonical.unwrap_or_else(|_| postcard::to_allocvec(snapshot).unwrap());
    let blob = root
        .seal_account_backup(
            version,
            hub_core::account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA,
            &bytes,
            &mut OsEntropy,
        )
        .unwrap();
    let mut recipient = source.empty_backup_recipient("as7-backup-sparse-origin");
    let root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let adoption = recipient.app().adopt_account_backup(Some(&root), &blob);
    if malformed {
        assert!(matches!(
            adoption,
            Err(crate::account_state_import::AccountBackupImportError::Malformed)
        ));
        assert!(recipient.core_generations().is_empty());
        assert!(recipient.prepared().base.profile().profile.is_none());
        return;
    }
    let adoption = adoption.unwrap();
    assert_eq!(adoption.account_records_left, 1);
    assert_eq!(
        recipient.core_generations(),
        vec![1],
        "refused metadata never creates a later container"
    );
    assert!(recipient.prepared().base.profile().profile.is_none());
    root.lock();
    recipient.reopen();
    assert_eq!(recipient.core_generations(), vec![1]);
    assert!(recipient.prepared().base.profile().profile.is_none());
}

fn backup_test_preferences() -> ExportPreferences {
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
    }
}

/// The source format intentionally treats the nested DOMAIN payload as opaque. The normal
/// authoring builder rejects malformed payloads, so sign a canonical outer record explicitly
/// to exercise source-accepted evidence that the domain decoder correctly folds into nothing.
fn source_inert_operation(
    device: &DeviceKeyBundle,
    manifest: ManifestId,
    descriptor: &AccountDocumentDescriptor,
    head: Option<SourceHead>,
) -> SignedOp {
    let operation = build_operation(
        device,
        manifest,
        descriptor,
        head,
        AccountOperationKind::DEVICE_FEATURES,
        encode_canonical_body(&DeviceFeatures {
            version: WireVersion::new(),
            features: 0,
            ext: Default::default(),
        })
        .unwrap(),
        NOW,
    )
    .unwrap();
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(vec![0xff]).unwrap(),
    };
    sign_with_payload_bytes(device, operation, postcard::to_allocvec(&payload).unwrap())
}

fn sign_with_payload_bytes(
    device: &DeviceKeyBundle,
    operation: SignedOp,
    payload: Vec<u8>,
) -> SignedOp {
    let mut unsigned = operation.unsigned.clone();
    unsigned.id_body.payload = DomainOperationPayload::new(payload).unwrap();
    unsigned.operation_id = derive_operation_id(&unsigned.id_body).unwrap();
    device.sign_operation(unsigned).unwrap()
}

#[test]
fn a_later_backup_origin_keeps_the_checkpoint_gap_in_its_source_chain() {
    let fixture = Fixture::new("as7-backup-checkpoint-gap");
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    fixture.declare(device);
    let omitted = fixture.edit(device, "superseded one");
    fixture.edit(device, "superseded two");
    fixture.edit(device, "checkpoint current");
    assert!(fixture.maintain(device).rotated.is_some());
    let prepared = fixture.prepared();
    assert_eq!(
        prepared
            .applied_checkpoint
            .as_ref()
            .unwrap()
            .core_generation(),
        2
    );
    let previous_profile = prepared.base.profile().profile.as_ref().unwrap();
    let manifest = fixture
        .app()
        .current_manifest_authority(fixture.account_id)
        .unwrap()
        .manifest()
        .manifest_id;
    let head = fixture
        .app()
        .store()
        .local_sources()
        .head(SourceSelector {
            account_id: fixture.account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        })
        .unwrap();
    let future = build_operation(
        device,
        manifest,
        &AccountDocumentDescriptor::account_core_generation(fixture.account_id, 3).unwrap(),
        head,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&ProfileSet {
            version: WireVersion::new(),
            revision: previous_profile.revision + 1,
            profile_parents: OperationCausalParents::new(vec![previous_profile.operation_id])
                .unwrap(),
            display_name: BoundedString::new("after compacted history".to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        })
        .unwrap(),
        NOW,
    )
    .unwrap();
    let mut payload: AccountOperationPayload =
        decode_canonical_body(future.unsigned.id_body.payload.as_slice()).unwrap();
    payload.causal_parents =
        OperationCausalParents::new(vec![previous_profile.operation_id]).unwrap();
    let future = sign_with_payload_bytes(device, future, encode_canonical_body(&payload).unwrap());
    fixture.deliver(3, std::slice::from_ref(&future));
    assert_eq!(fixture.profile_name(), "after compacted history");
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
        .export_account_state(Some(&root), backup_test_preferences(), &mut OsEntropy)
        .unwrap();
    let snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&root.open_account_backup(backup.bytes()).unwrap()).unwrap();
    assert!(snapshot.applied_checkpoint.is_some());
    assert!(
        !snapshot
            .account_carry
            .as_slice()
            .iter()
            .any(|record| record.unsigned.operation_id == omitted)
    );
    assert!(snapshot.account_carry.as_slice().contains(&future));
    let mut recipient = fixture.empty_backup_recipient("as7-backup-checkpoint-gap");
    let recipient_root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let adopted = recipient
        .app()
        .adopt_account_backup(Some(&recipient_root), backup.bytes())
        .unwrap();
    assert_eq!(adopted.account_records_left, 0);
    assert_eq!(recipient.core_generations(), vec![2, 3]);
    assert_eq!(recipient.profile_name(), "after compacted history");
    recipient_root.lock();
    recipient.reopen();
    assert_eq!(recipient.core_generations(), vec![2, 3]);
    assert_eq!(recipient.profile_name(), "after compacted history");
}

#[test]
fn a_later_backup_origin_retains_domain_inert_source_predecessors() {
    let fixture = Fixture::new("as7-backup-inert-ancestor");
    let mut sibling = fixture.authorize_sibling();
    let unlocked = fixture.unlock();
    fixture.declare(unlocked.signing_device());
    let manifest = fixture
        .app()
        .current_manifest_authority(fixture.account_id)
        .unwrap()
        .manifest()
        .manifest_id;
    let note = AccountDocumentDescriptor::note(fixture.account_id, 1, 1).unwrap();
    let anchor = build_operation(
        &sibling.key,
        manifest,
        &note,
        sibling.head,
        AccountOperationKind::DEVICE_FEATURES,
        encode_canonical_body(&DeviceFeatures {
            version: WireVersion::new(),
            features: 0,
            ext: Default::default(),
        })
        .unwrap(),
        NOW,
    )
    .unwrap();
    sibling.head = Some(SourceHead {
        source_seq: anchor.unsigned.id_body.source_seq,
        operation_id: anchor.unsigned.operation_id,
    });
    let merged = fixture
        .app()
        .local_documents()
        .merge_carried_operations(
            note.clone(),
            DocumentActor::new(sibling.key.device_id(), sibling.key.generation()).unwrap(),
            DocumentLimits::production(),
            std::slice::from_ref(&anchor),
            test_origin_catalog(fixture.account_id),
        )
        .unwrap();
    assert_eq!(merged.refused, 0);
    let profile = fixture.sibling_operation(
        &mut sibling,
        3,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&ProfileSet {
            version: WireVersion::new(),
            revision: 1,
            profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            display_name: BoundedString::new("after inert predecessor".to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    fixture.deliver(3, std::slice::from_ref(&profile));
    assert_eq!(fixture.profile_name(), "after inert predecessor");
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
        .export_account_state(Some(&root), backup_test_preferences(), &mut OsEntropy)
        .unwrap();
    let mut snapshot: hub_core::account_state_export::AccountStateExport =
        decode_canonical_body(&root.open_account_backup(backup.bytes()).unwrap()).unwrap();
    assert!(snapshot.account_carry.as_slice().contains(&anchor));
    assert!(snapshot.account_carry.as_slice().contains(&profile));
    let mut recipient = fixture.empty_backup_recipient("as7-backup-inert-ancestor");
    let recipient_root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let adopted = recipient
        .app()
        .adopt_account_backup(Some(&recipient_root), backup.bytes())
        .unwrap();
    assert_eq!(adopted.account_records_left, 0);
    assert_eq!(recipient.core_generations(), vec![1, 3]);
    assert_eq!(recipient.profile_name(), "after inert predecessor");
    recipient_root.lock();
    recipient.reopen();
    assert_eq!(recipient.core_generations(), vec![1, 3]);
    assert_eq!(recipient.profile_name(), "after inert predecessor");

    // Without legal metadata for the required original, refuse both it and the dependent state.
    snapshot.origin_descriptors = BoundedVec::new(
        snapshot
            .origin_descriptors
            .as_slice()
            .iter()
            .filter(|body| **body != note.body)
            .cloned()
            .collect(),
    )
    .unwrap();
    let version =
        hub_crypto::account_backup::verify_account_backup(backup.bytes(), fixture.account_id)
            .unwrap()
            .envelope()
            .unsigned
            .metadata
            .backup_version;
    let incomplete = root
        .seal_account_backup(
            version,
            hub_core::account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA,
            &encode_canonical_body(&snapshot).unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    let recipient = fixture.empty_backup_recipient("as7-backup-inert-ancestor");
    let recipient_root = recipient
        .app()
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(recipient.account_id, VaultRecordKind::Root),
            &recipient.password,
            NOW,
        )
        .unwrap();
    let refused = recipient
        .app()
        .adopt_account_backup(Some(&recipient_root), &incomplete)
        .unwrap();
    assert_eq!(refused.account_records_left, 2);
    assert_eq!(recipient.core_generations(), vec![1]);
    assert!(recipient.prepared().base.profile().profile.is_none());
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

/// #34: a declaration carries this device's label and time and is written again only a day
/// later or after a label change. A sibling's newest declaration is what the account's other
/// devices know of it: unused after 14 silent days, inactive after 30; this device never is.
#[test]
fn declarations_carry_labels_refresh_daily_and_age_a_silent_sibling() {
    let fixture = Fixture::new("own-devices");
    let mut sibling = fixture.authorize_sibling();
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let app = fixture.app();
    app.set_local_device_label("CANER-PC", "windows");
    let checkpoints = app.account_checkpoints();
    assert!(checkpoints.declare_device(device, NOW).unwrap().is_some());
    assert_eq!(checkpoints.declare_device(device, NOW + 1).unwrap(), None);
    let own = (device.device_id(), device.generation());
    let declared = fixture.prepared().base.device_features()[&own].clone();
    assert_eq!(declared.label.unwrap().name.as_str(), "CANER-PC");
    assert_eq!(declared.created_at_ms, NOW);
    let day = crate::own_devices::DECLARATION_REFRESH_MS;
    assert!(
        checkpoints
            .declare_device(device, NOW + day)
            .unwrap()
            .is_some()
    );
    app.set_local_device_label("CANER-LAPTOP", "windows");
    assert!(
        checkpoints
            .declare_device(device, NOW + day + 1)
            .unwrap()
            .is_some()
    );

    fixture.declare_sibling(&mut sibling);
    let key = (sibling.key.device_id(), sibling.key.generation());
    let at = |days: u64| NOW + days * day;
    let review = app.own_device_review(at(13)).unwrap();
    let seen = review
        .iter()
        .find(|seen| (seen.device_id, seen.device_generation) == key)
        .unwrap();
    assert_eq!(seen.last_seen_ms, Some(NOW));
    assert!(!seen.unused && !seen.inactive);
    let active = crate::DeviceAuthorityStatus::Active;
    assert!(app.own_device_seen(key, active, at(14)).unwrap().unused);
    assert!(!app.own_device_inactive(fixture.account_id, key, at(29)));
    assert!(app.own_device_inactive(fixture.account_id, key, at(30)));
    assert!(!app.own_device_inactive(fixture.account_id, own, at(60)));
}

/// #81: an automatic name follows the machine's new default, an explicit rename publishes its
/// chosen name, and resetting returns to the machine default.
#[test]
fn an_automatic_label_follows_the_machine_default_and_a_reset_drops_the_override() {
    let fixture = Fixture::new("own-device-label-refresh");
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let app = fixture.app();
    let own = (device.device_id(), device.generation());
    let shown = || {
        fixture.prepared().base.device_features()[&own]
            .label
            .as_ref()
            .unwrap()
            .name
            .as_str()
            .to_owned()
    };
    app.init_local_device_label("Old PC", "windows");
    assert!(
        app.account_checkpoints()
            .declare_device(device, NOW)
            .unwrap()
            .is_some()
    );
    assert_eq!(shown(), "Old PC");
    app.init_local_device_label("Study PC", "windows");
    assert!(
        app.account_checkpoints()
            .declare_device(device, NOW)
            .unwrap()
            .is_some(),
        "a changed machine name publishes without waiting for the daily refresh"
    );
    assert_eq!(shown(), "Study PC");
    app.rename_local_device(device, "Work phone", "windows", NOW + 1)
        .unwrap();
    assert_eq!(shown(), "Work phone");
    app.reset_local_device_label(device, "Study PC", "windows", NOW + 2)
        .unwrap();
    assert_eq!(shown(), "Study PC");
}

/// #81: reset on a machine without a host name uses the platform fallback instead of restoring
/// the signed name being cleared, and keeps that across a restart. With no fallback at all the
/// reset still clears the signed label.
#[test]
fn a_reset_without_a_host_name_does_not_restore_the_cleared_signed_label() {
    let mut fixture = Fixture::new("own-device-reset-fallback");
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let app = fixture.app();
    let own = (device.device_id(), device.generation());
    let shown = |fixture: &Fixture| {
        fixture
            .prepared()
            .base
            .device_features()
            .get(&own)
            .and_then(|declared| declared.label.as_ref())
            .map(|label| label.name.as_str().to_owned())
    };
    app.rename_local_device(device, "Work phone", "android", NOW)
        .unwrap();
    assert_eq!(shown(&fixture).as_deref(), Some("Work phone"));
    app.reset_local_device_label(device, "", "android", NOW + 1)
        .unwrap();
    assert_eq!(shown(&fixture).as_deref(), Some("android"));
    unlocked.lock();
    fixture.reopen();
    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    assert_eq!(
        shown(&fixture).as_deref(),
        Some("android"),
        "reopening keeps the fallback name, not the cleared signed name"
    );
    let app = fixture.app();
    app.init_local_device_label("", "android");
    let _ = app
        .account_checkpoints()
        .declare_device(device, NOW + 2)
        .unwrap();
    assert_eq!(shown(&fixture).as_deref(), Some("android"));

    app.rename_local_device(device, "Work phone", "android", NOW + 3)
        .unwrap();
    assert_eq!(shown(&fixture).as_deref(), Some("Work phone"));
    app.reset_local_device_label(device, "", "", NOW + 4)
        .unwrap();
    assert_eq!(
        shown(&fixture),
        None,
        "when no default can be resolved reset still clears instead of restoring the old name"
    );
}

/// #84: a verified connection contact that clears an unused warning refreshes the account
/// projection instead of leaving the desktop cache on the stale warning.
#[test]
fn a_verified_contact_clearing_a_warning_notifies_the_account_projection() {
    let fixture = Fixture::new("own-device-contact-clears-warning");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let key = (sibling.key.device_id(), sibling.key.generation());
    let identity = fixture.app().store().local_identity().unwrap().unwrap();
    let owner = crate::device_connection_observations::ObservationOwner {
        account_id: identity.account_id(),
        local_device_id: identity.device_id(),
        local_device_generation: identity.device_generation(),
    };
    let _actor = fixture
        .app()
        .device_connection_observations
        .activate(owner);
    let later = NOW + 15 * 24 * 60 * 60 * 1_000;
    let active = crate::DeviceAuthorityStatus::Active;
    let _ = fixture.app().own_device_review(later).unwrap();
    assert!(
        fixture
            .app()
            .own_device_seen(key, active, later)
            .unwrap()
            .unused
    );
    let mut invalidations = fixture.app().subscribe_state_invalidations();
    fixture.app().observe_current_sibling_connections(
        identity.account_id(),
        identity.device_id(),
        identity.device_generation(),
        &[key],
        later,
    );
    assert!(
        !fixture
            .app()
            .own_device_seen(key, active, later)
            .unwrap()
            .unused
    );
    assert!(
        std::iter::from_fn(|| invalidations.try_recv().ok()).any(|event| {
            event.account_id == fixture.account_id
                && event
                    .scopes
                    .as_slice()
                    .contains(&crate::StateInvalidationScope::AccountProjection)
        }),
        "the cleared warning invalidates the account projection"
    );
}

/// #84: a sibling with no declaration and no live observation has unknown last-seen evidence:
/// never unused, inactive or unseen since a restore (this isn't even a restored device here).
#[test]
fn an_unknown_sibling_is_never_unused() {
    let fixture = Fixture::new("own-device-unknown");
    let sibling = fixture.authorize_sibling();
    let key = (sibling.key.device_id(), sibling.key.generation());
    let now = NOW + 60 * crate::own_devices::DECLARATION_REFRESH_MS;
    let review = fixture.app().own_device_review(now).unwrap();
    let seen = review
        .iter()
        .find(|seen| (seen.device_id, seen.device_generation) == key)
        .unwrap();
    assert_eq!(seen.last_seen_ms, None);
    assert!(!seen.unused);
    assert!(!seen.unseen_since_restore);
    assert!(!seen.inactive);
    let direct = fixture
        .app()
        .own_device_seen(key, crate::DeviceAuthorityStatus::Active, now)
        .unwrap();
    assert!(!direct.unused && !direct.inactive);
}

/// A sibling's newer declaration reaches the label cache on refresh without a restart, so
/// the Devices page names a newly paired device as soon as its declaration is synced.
#[test]
fn a_synced_sibling_declaration_is_known_without_a_restart() {
    let fixture = Fixture::new("own-device-refresh");
    let mut sibling = fixture.authorize_sibling();
    let key = (sibling.key.device_id(), sibling.key.generation());
    let declaration = fixture.sibling_operation(
        &mut sibling,
        1,
        AccountOperationKind::DEVICE_FEATURES,
        encode_canonical_body(&DeviceFeatures {
            version: WireVersion::new(),
            features: 0,
            ext: hub_core::domain::DeviceFeaturesExt {
                label: Some(hub_core::domain::DeviceLabel {
                    name: BoundedString::new("PHONE".to_owned()).unwrap(),
                    platform: BoundedString::new("android".to_owned()).unwrap(),
                }),
                ..Default::default()
            },
        })
        .unwrap(),
    );
    fixture.deliver(1, std::slice::from_ref(&declaration));
    assert_eq!(
        fixture
            .app()
            .own_device_seen(key, crate::DeviceAuthorityStatus::Active, NOW)
            .unwrap()
            .name,
        None,
        "the declaration is in the store but not yet in the label cache"
    );
    fixture.app().refresh_own_devices(fixture.account_id);
    let seen = fixture
        .app()
        .own_device_seen(key, crate::DeviceAuthorityStatus::Active, NOW)
        .unwrap();
    assert_eq!(seen.name.as_deref(), Some("PHONE"));
    assert_eq!(seen.platform.as_deref(), Some("android"));
}

fn test_origin_catalog(account: AccountId) -> DocumentCatalog {
    DocumentCatalog::new(
        account,
        &(1..=32)
            .map(|generation| {
                AccountDocumentDescriptor::account_core_generation(account, generation)
                    .unwrap()
                    .body
            })
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

/// H22: a removed sibling's still-current records (its only Joined record of a live Space, its
/// feature declaration) do not keep it covered. The maintenance pass re-signs the Joined record
/// under this device, rotates and retires the sibling; the Space stays listed, the next rotation
/// carries the retired entry once more and the one after drops it, and the sibling's operations
/// are never accepted again.
#[test]
fn a_removed_siblings_records_are_adopted_and_the_sibling_retires() {
    let fixture = Fixture::new("h22-retire-sibling");
    let mut sibling = fixture.authorize_sibling();
    fixture.declare_sibling(&mut sibling);
    let joined = fixture.sibling_operation(
        &mut sibling,
        1,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        encode_canonical_body(&SpaceDirectoryJoined {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([81; 32]),
            membership_operation_id: RoomOperationId::from_bytes([82; 32]),
            bootstrap: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    );
    fixture.deliver(1, std::slice::from_ref(&joined));
    let selector = (sibling.key.device_id(), sibling.key.generation());
    assert_eq!(fixture.prepared().base.space_directory().entries().len(), 1);
    fixture.revoke(&sibling, &joined);

    let unlocked = fixture.unlock();
    let device = unlocked.signing_device();
    let mut first_retired = None;
    for round in 0..3 {
        fixture.edit(device, &format!("edit {round}"));
        fixture.edit(device, &format!("edit {round} again"));
        fixture
            .maintain(device)
            .rotated
            .unwrap_or_else(|| panic!("rotation {round} is written"));
        let prepared = fixture.prepared();
        assert_eq!(prepared.base.space_directory().entries().len(), 1);
        assert!(
            !prepared
                .base
                .accepts_source_operation(joined.unsigned.operation_id)
        );
        let checkpoint = prepared.applied_checkpoint.as_ref().unwrap().checkpoint();
        assert!(checkpoint.covered_head(selector.0, selector.1).is_none());
        let listed = checkpoint.retired_head(selector.0, selector.1).is_some();
        match first_retired {
            None => {
                assert!(
                    listed,
                    "the first rotation after the removal retires the sibling"
                );
                first_retired = Some(round);
            }
            Some(first) => assert_eq!(listed, round == first + 1, "round {round}"),
        }
    }
}
