//! P-ACCOUNT-LOG AL6: account-core rotation across devices and arrival orders.
//!
//! A small simulator holds, per device, the account-core documents it stores and its source head.
//! Devices author, rotate, re-apply lost profile edits, carry and detach the way the hub-app
//! maintenance pass does (under `rotation_retention`), and sync the core generations device
//! sync offers and fetches: the newest two, each device's target, and any other both hold.
//! Every scenario ends with all devices on one snapshot, and with the same verdicts a store that
//! kept every superseded operation reaches.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountCheckpoint, AccountCheckpointCoveredHead, AccountOperationBody,
        AccountOperationPayload, OperationCausalParents, ProfileSet, SpaceDirectoryJoined,
        SpaceDirectoryLeft, derive_account_checkpoint_current_digest,
    },
    governance::{
        DomainOperationPayload, GovernanceEnvelope, GovernanceRefs, OperationIdBody, SignedOp,
        SignedOpUnsigned, derive_operation_id,
    },
    ids::{AccountId, IrohEndpointId, OperationId, RoomId, RoomOperationId},
    wire::{AccountOperationKind, DeviceOperationKind, SpaceDirectoryLeftReason, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    AccountReducerInput, AccountReduction, AppliedAccountCheckpoint, CompleteGovernance,
    DocumentCatalog, ExtractedDocument, ManifestCatalog, SourceReduction,
    account_document::AccountDocumentDescriptor,
    checkpoint::{
        RotatingCheckpointDocument, RotationDiagnostic, prepare_rotating_account_checkpoint,
        reduce_store_admitted_account_sources_with_rotation,
        reduce_verified_account_sources_with_rotation, reduction_anchor, retirement_adoptions,
        revoked_selectors, rotating_current_set, rotation_retention, rotation_trails,
    },
    domain::DecodedDomainBody,
    profile::ProfileRejectionReason,
    reduce_account,
    reducer::reduce_account_with_rotation,
    validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct World {
    root: RootSigningKey,
    account_id: AccountId,
    keys: Vec<DeviceKeyBundle>,
    governance_operations: Vec<GovernanceEnvelope>,
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
    origins: std::cell::RefCell<
        BTreeMap<hub_core::ids::DocumentId, hub_core::governance::DocumentIdBody>,
    >,
}

impl World {
    fn new(devices: u8) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let keys: Vec<_> = (0..devices).map(|index| device_key(index + 1)).collect();
        let mut governance_operations: Vec<GovernanceEnvelope> = Vec::new();
        for (height, key) in keys.iter().enumerate() {
            let parents = governance_operations
                .last()
                .map(|operation| vec![operation.unsigned.governance_op_id])
                .unwrap_or_default();
            governance_operations.push(
                root.authorize_device(
                    key,
                    IrohEndpointId::from_bytes([20 + height as u8; 32]),
                    GovernanceRefs::new(parents).unwrap(),
                    height as u64,
                )
                .unwrap(),
            );
        }
        let account_id = root.account_id();
        let governance = validate_complete_governance(account_id, &governance_operations).unwrap();
        let mut manifests = ManifestCatalog::new();
        manifests
            .validate_and_insert(
                governance.reduction().manifest.as_ref().unwrap(),
                &governance_operations,
            )
            .unwrap();
        Self {
            root,
            account_id,
            keys,
            governance_operations,
            governance,
            manifests,
            origins: Default::default(),
        }
    }

    /// Revokes device `index`, frozen at `frozen`, its last operation the account keeps.
    fn revoke(&mut self, index: usize, frozen: &SignedOp) {
        let key = &self.keys[index];
        let operation = self
            .root
            .revoke_device(
                key.device_id(),
                key.generation(),
                frozen.unsigned.id_body.source_seq,
                Some(frozen.unsigned.operation_id),
                GovernanceRefs::new(self.governance.reduction().governance_heads.clone()).unwrap(),
                self.governance_operations.len() as u64,
            )
            .unwrap();
        self.governance_operations.push(operation);
        self.governance =
            validate_complete_governance(self.account_id, &self.governance_operations).unwrap();
        self.manifests
            .validate_and_insert(
                self.governance.reduction().manifest.as_ref().unwrap(),
                &self.governance_operations,
            )
            .unwrap();
    }

    fn core(&self, generation: u32) -> AccountDocumentDescriptor {
        let descriptor =
            AccountDocumentDescriptor::account_core_generation(self.account_id, generation)
                .unwrap();
        self.origins
            .borrow_mut()
            .insert(descriptor.document_id, descriptor.body.clone());
        descriptor
    }

    #[allow(clippy::too_many_arguments)]
    fn sign(
        &self,
        device: usize,
        source_seq: u64,
        previous: Option<OperationId>,
        kind: AccountOperationKind,
        causal_parents: &[OperationId],
        body: Vec<u8>,
        generation: u32,
    ) -> SignedOp {
        let payload = AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: kind,
            causal_parents: OperationCausalParents::new(causal_parents.to_vec()).unwrap(),
            operation_body: AccountOperationBody::new(body).unwrap(),
        };
        self.sign_payload(
            device,
            source_seq,
            previous,
            encode_canonical_body(&payload).unwrap(),
            generation,
        )
    }

    /// Signs an operation whose account-operation payload bytes this build may not be able to
    /// encode itself, such as a checkpoint carrying a critical field it does not know.
    fn sign_payload(
        &self,
        device: usize,
        source_seq: u64,
        previous: Option<OperationId>,
        payload: Vec<u8>,
        generation: u32,
    ) -> SignedOp {
        self.sign_payload_at(
            device,
            source_seq,
            previous,
            payload,
            generation,
            source_seq * 1_000,
        )
    }

    /// [`Self::sign_payload`] at the signed time `created_at_ms`.
    fn sign_payload_at(
        &self,
        device: usize,
        source_seq: u64,
        previous: Option<OperationId>,
        payload: Vec<u8>,
        generation: u32,
        created_at_ms: u64,
    ) -> SignedOp {
        let descriptor = self.core(generation);
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id,
            scope_id: descriptor.body.scope_id,
            document_id: descriptor.document_id,
            author_device_id: self.keys[device].device_id(),
            author_device_generation: self.keys[device].generation(),
            author_manifest_id: self
                .governance
                .reduction()
                .manifest
                .as_ref()
                .unwrap()
                .manifest_id,
            source_seq,
            previous_operation_id: previous,
            created_at_ms,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(payload).unwrap(),
        };
        self.keys[device]
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }
}

/// The account-core documents one device stores, by generation, and its own source head.
#[derive(Clone)]
struct Device {
    index: usize,
    documents: BTreeMap<u32, BTreeMap<OperationId, SignedOp>>,
    head: Option<(u64, OperationId)>,
    /// Every operation the device ever stored, for the keep-everything oracle.
    history: BTreeMap<OperationId, SignedOp>,
    /// Rule G (AP-5): the sticky account-core generation this device applied or was seeded with.
    anchor: std::cell::Cell<u32>,
}

struct View {
    applied: Option<AppliedAccountCheckpoint>,
    sources: Vec<SourceReduction>,
    reduction: AccountReduction,
    diagnostics: Vec<RotationDiagnostic>,
}

impl View {
    fn rotating(&self) -> Option<&AppliedAccountCheckpoint> {
        self.applied
            .as_ref()
            .filter(|applied| applied.core_generation() >= 2)
    }

    fn profile_name(&self) -> String {
        self.reduction
            .profile()
            .profile
            .as_ref()
            .map(|profile| profile.display_name.as_str().to_owned())
            .unwrap_or_default()
    }
}

fn document_bodies(
    world: &World,
    documents: &BTreeMap<u32, BTreeMap<OperationId, SignedOp>>,
) -> Vec<hub_core::governance::DocumentIdBody> {
    let mut bodies = BTreeMap::new();
    for (generation, operations) in documents {
        let container = world.core(*generation);
        bodies.insert(container.document_id, container.body);
        for operation in operations.values() {
            let id = operation.unsigned.id_body.document_id;
            bodies.insert(id, world.origins.borrow().get(&id).unwrap().clone());
        }
    }
    bodies.into_values().collect()
}

/// Folds `documents` as a store holding exactly them does, under `anchor` -- the sticky
/// account-core generation the store holds for the device.
fn fold(
    world: &World,
    documents: &BTreeMap<u32, BTreeMap<OperationId, SignedOp>>,
    anchor: u32,
) -> View {
    fold_through(world, documents, anchor, false)
}

/// [`fold`] through either source admission: verified input, or the store-admitted path that
/// skips the device signatures of operations the local journal admitted.
fn fold_through(
    world: &World,
    documents: &BTreeMap<u32, BTreeMap<OperationId, SignedOp>>,
    anchor: u32,
    store_admitted: bool,
) -> View {
    let bodies = document_bodies(world, documents);
    let catalog = DocumentCatalog::new(world.account_id, &bodies).unwrap();
    let mut chains = BTreeMap::<_, Vec<SignedOp>>::new();
    let mut seen = BTreeSet::new();
    let mut rotations = BTreeMap::new();
    for (generation, operations) in documents {
        let extracted = ExtractedDocument {
            origin_descriptors: bodies
                .iter()
                .filter(|body| body.generation < *generation)
                .cloned()
                .collect(),
            operations: operations.values().cloned().collect(),
            rejected: Vec::new(),
            change_count: 0,
            operation_count: 0,
            canonical_bytes: 0,
        };
        if let Some(container) =
            RotatingCheckpointDocument::from_extracted(&world.core(*generation), &extracted)
        {
            rotations.insert(*generation, container);
        }
        for operation in operations.values() {
            if seen.insert(operation.unsigned.operation_id) {
                let body = &operation.unsigned.id_body;
                chains
                    .entry((body.author_device_id, body.author_device_generation))
                    .or_default()
                    .push(operation.clone());
            }
        }
    }
    let reduced = if store_admitted {
        reduce_store_admitted_account_sources_with_rotation(
            world.account_id,
            &world.governance,
            &chains,
            &chains,
            &world.manifests,
            &catalog,
            &rotations,
            anchor,
        )
    } else {
        reduce_verified_account_sources_with_rotation(
            world.account_id,
            &world.governance,
            &chains,
            &world.manifests,
            &catalog,
            &rotations,
            anchor,
        )
    };
    let diagnostics = reduced.rotation_diagnostics().to_vec();
    let (applied_checkpoint, reductions) = reduced.into_parts();
    let sources: Vec<_> = reductions
        .into_values()
        .map(|reduction| reduction.unwrap())
        .collect();
    let input = AccountReducerInput {
        account_id: world.account_id,
        governance: &world.governance,
        sources: &sources,
        documents: &catalog,
    };
    let reduction = match applied_checkpoint
        .as_ref()
        .filter(|applied| applied.core_generation() >= 2)
    {
        Some(applied) => reduce_account_with_rotation(input, applied).unwrap(),
        None => reduce_account(input).unwrap(),
    };
    View {
        applied: applied_checkpoint,
        sources,
        reduction,
        diagnostics,
    }
}

impl Device {
    fn new(index: usize) -> Self {
        Self {
            index,
            documents: BTreeMap::from([(1, BTreeMap::new())]),
            head: None,
            history: BTreeMap::new(),
            anchor: std::cell::Cell::new(1),
        }
    }

    fn view(&self, world: &World) -> View {
        let view = fold(world, &self.documents, self.anchor.get());
        if let Some(applied) = view.rotating() {
            self.anchor
                .set(self.anchor.get().max(applied.core_generation()));
        }
        view
    }

    /// The account-core generation this device's view writes to.
    fn target(&self, world: &World) -> u32 {
        self.view(world)
            .rotating()
            .map_or(1, AppliedAccountCheckpoint::core_generation)
    }

    fn store(&mut self, generation: u32, operation: SignedOp) {
        self.history
            .insert(operation.unsigned.operation_id, operation.clone());
        self.documents
            .entry(generation)
            .or_default()
            .insert(operation.unsigned.operation_id, operation);
    }

    /// Authors one operation into the account core this device's view targets.
    fn author(
        &mut self,
        world: &World,
        kind: AccountOperationKind,
        causal_parents: &[OperationId],
        body: Vec<u8>,
    ) -> SignedOp {
        let generation = self
            .view(world)
            .rotating()
            .map_or(1, AppliedAccountCheckpoint::core_generation);
        self.author_into(world, generation, kind, causal_parents, body)
    }

    fn author_into(
        &mut self,
        world: &World,
        generation: u32,
        kind: AccountOperationKind,
        causal_parents: &[OperationId],
        body: Vec<u8>,
    ) -> SignedOp {
        let source_seq = self.head.map_or(1, |(seq, _)| seq + 1);
        let operation = world.sign(
            self.index,
            source_seq,
            self.head.map(|(_, id)| id),
            kind,
            causal_parents,
            body,
            generation,
        );
        self.head = Some((source_seq, operation.unsigned.operation_id));
        self.store(generation, operation.clone());
        operation
    }

    /// Authors one operation with raw account-operation payload bytes into `generation`.
    fn author_payload_into(
        &mut self,
        world: &World,
        generation: u32,
        payload: Vec<u8>,
    ) -> SignedOp {
        let source_seq = self.head.map_or(1, |(seq, _)| seq + 1);
        let operation = world.sign_payload(
            self.index,
            source_seq,
            self.head.map(|(_, id)| id),
            payload,
            generation,
        );
        self.head = Some((source_seq, operation.unsigned.operation_id));
        self.store(generation, operation.clone());
        operation
    }

    fn edit_profile(&mut self, world: &World, name: &str) -> SignedOp {
        let view = self.view(world);
        let profile = view.reduction.profile();
        let revision = profile
            .accepted
            .iter()
            .map(|accepted| accepted.revision)
            .max()
            .unwrap_or(0)
            + 1;
        let parents = profile.heads.clone();
        let body = ProfileSet {
            version: WireVersion::new(),
            revision,
            profile_parents: OperationCausalParents::new(parents.clone()).unwrap(),
            display_name: BoundedString::new(name.to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        };
        self.author(
            world,
            AccountOperationKind::PROFILE_SET,
            &parents,
            encode_canonical_body(&body).unwrap(),
        )
    }

    /// A record that carries state but no profile: the end of an incarnation `marker` names,
    /// which no device joined.
    fn leave_unjoined(&mut self, world: &World, marker: AccountId) -> SignedOp {
        let bytes = *marker.as_bytes();
        self.leave(
            world,
            (
                RoomId::from_bytes(bytes),
                RoomOperationId::from_bytes(bytes),
            ),
        )
    }

    fn join(&mut self, world: &World, incarnation: (RoomId, RoomOperationId)) -> SignedOp {
        self.author(
            world,
            AccountOperationKind::SPACE_DIRECTORY_JOINED,
            &[],
            encode_canonical_body(&SpaceDirectoryJoined {
                version: WireVersion::new(),
                room_id: incarnation.0,
                membership_operation_id: incarnation.1,
                bootstrap: BoundedVec::new(Vec::new()).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        )
    }

    fn leave(&mut self, world: &World, incarnation: (RoomId, RoomOperationId)) -> SignedOp {
        self.author(
            world,
            AccountOperationKind::SPACE_DIRECTORY_LEFT,
            &[],
            encode_canonical_body(&SpaceDirectoryLeft {
                version: WireVersion::new(),
                room_id: incarnation.0,
                membership_operation_id: incarnation.1,
                reason: SpaceDirectoryLeftReason::LEFT,
                ext: Default::default(),
            })
            .unwrap(),
        )
    }

    /// H22: re-signs every still-current record of a revoked writer under this device, as the
    /// hub-app rotation does before it retires the writer. Returns how many it wrote.
    fn adopt(&mut self, world: &World) -> usize {
        self.adopt_first(world, usize::MAX)
    }

    /// [`Self::adopt`] that stops after `limit` copies, as an interrupted pass would.
    fn adopt_first(&mut self, world: &World, limit: usize) -> usize {
        let view = self.view(world);
        let adoptions = retirement_adoptions(
            &view.sources,
            &view.reduction.profile().heads,
            view.applied
                .as_ref()
                .map(AppliedAccountCheckpoint::operation_id),
            &revoked_selectors(&world.governance),
        );
        let generation = view
            .rotating()
            .map_or(1, AppliedAccountCheckpoint::core_generation);
        let adoptions: Vec<_> = adoptions.into_iter().take(limit).collect();
        for adoption in &adoptions {
            let source_seq = self.head.map_or(1, |(seq, _)| seq + 1);
            let operation = world.sign_payload_at(
                self.index,
                source_seq,
                self.head.map(|(_, id)| id),
                adoption.payload_after(self.head.map(|(_, id)| id)).unwrap(),
                generation,
                adoption.created_at_ms,
            );
            self.head = Some((source_seq, operation.unsigned.operation_id));
            self.store(generation, operation);
        }
        adoptions.len()
    }

    /// Opens the next account-core generation: the checkpoint, then the current operations.
    /// Revoked writers' current records are adopted first, so the rotation can retire them.
    fn rotate(&mut self, world: &World) -> SignedOp {
        self.adopt(world);
        let revoked = revoked_selectors(&world.governance);
        let view = self.view(world);
        let applied = view.applied.as_ref();
        let heads = &view.reduction.profile().heads;
        let (checkpoint, head_ids) =
            prepare_rotating_account_checkpoint(applied, &view.sources, heads, &revoked).unwrap();
        let current = rotating_current_set(
            &view.sources,
            heads,
            applied.map(AppliedAccountCheckpoint::operation_id),
            &revoked,
        );
        let anchor = self.anchor.get();
        let mut generation =
            anchor.max(applied.map_or(1, AppliedAccountCheckpoint::core_generation)) + 1;
        while self.documents.contains_key(&generation) {
            generation += 1;
        }
        assert!(
            generation <= anchor.saturating_add(hub_core::limits::CORE_GENERATION_WINDOW),
            "an honest rotation stays inside the anchor window"
        );
        let operation = self.author_into(
            world,
            generation,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            &[],
            encode_canonical_body(&checkpoint).unwrap(),
        );
        let accepted: BTreeMap<_, _> = view
            .sources
            .iter()
            .flat_map(SourceReduction::accepted)
            .map(|accepted| {
                (
                    accepted.operation().unsigned.operation_id,
                    accepted.operation(),
                )
            })
            .collect();
        for id in current.iter().chain(head_ids.iter()) {
            if let Some(carried) = accepted.get(id) {
                self.store(generation, (*carried).clone());
            } else if let Some(applied) = applied
                && let Some(carried) = self
                    .documents
                    .get(&applied.core_generation())
                    .and_then(|operations| operations.get(id))
            {
                self.store(generation, carried.clone());
            }
        }
        operation
    }

    /// The hub-app maintenance steps that follow a rotation: re-apply this device's newest lost
    /// profile edit once, then carry and detach generations two below the applied one. Returns
    /// whether it changed anything.
    fn maintain(&mut self, world: &World) -> bool {
        let mut changed = false;
        let view = self.view(world);
        if view.rotating().is_some() {
            let key = &world.keys[self.index];
            let late: BTreeSet<_> = view
                .reduction
                .profile()
                .rejected
                .iter()
                .filter(|rejected| rejected.reason == ProfileRejectionReason::LateAfterRotation)
                .map(|rejected| rejected.operation_id)
                .collect();
            let own: Vec<_> = view
                .reduction
                .domain()
                .decoded
                .iter()
                .filter_map(|operation| {
                    let unsigned = &operation.operation().unsigned;
                    match operation.body() {
                        DecodedDomainBody::ProfileSet(set)
                            if unsigned.id_body.author_device_id == key.device_id() =>
                        {
                            Some((
                                unsigned.id_body.source_seq,
                                unsigned.operation_id,
                                set.display_name.as_str().to_owned(),
                            ))
                        }
                        _ => None,
                    }
                })
                .collect();
            if let Some((lost_seq, _, name)) = own
                .iter()
                .filter(|(_, id, _)| late.contains(id))
                .max()
                .cloned()
                && !own
                    .iter()
                    .any(|(seq, id, _)| *seq > lost_seq && !late.contains(id))
                && view.profile_name() != name
            {
                self.edit_profile(world, &name);
                changed = true;
            }
        }
        let view = self.view(world);
        if let Some(applied) = view.rotating() {
            let bodies = document_bodies(world, &self.documents);
            let catalog = DocumentCatalog::new(world.account_id, &bodies).unwrap();
            let key = &world.keys[self.index];
            let retention = rotation_retention(
                applied,
                &view.sources,
                &catalog,
                (key.device_id(), key.generation()),
            );
            let fallback = retention
                .fallback
                .as_ref()
                .filter(|fallback| fallback.core_generation >= 2);
            let held: BTreeSet<_> = view
                .sources
                .iter()
                .flat_map(|source| {
                    source
                        .accepted()
                        .iter()
                        .map(|accepted| accepted.operation().unsigned.operation_id)
                        .chain(
                            source
                                .buffered()
                                .iter()
                                .map(|buffered| buffered.operation_id),
                        )
                })
                .collect();
            let old: Vec<u32> = self
                .documents
                .keys()
                .copied()
                .filter(|generation| *generation < retention.detach_below)
                .collect();
            for generation in old {
                let mut to_target = Vec::new();
                let mut to_fallback = Vec::new();
                for operation in self.documents[&generation].values() {
                    if !held.contains(&operation.unsigned.operation_id) {
                        continue;
                    }
                    if !covers(applied.checkpoint(), operation) {
                        to_target.push(operation.clone());
                    } else if fallback
                        .is_some_and(|fallback| !covers(&fallback.checkpoint, operation))
                    {
                        to_fallback.push(operation.clone());
                    }
                }
                if let Some(fallback) = fallback
                    && !to_fallback.is_empty()
                    && !self.documents.contains_key(&fallback.core_generation)
                {
                    continue;
                }
                self.documents.remove(&generation);
                for operation in to_target {
                    self.store(applied.core_generation(), operation);
                }
                if let Some(fallback) = fallback {
                    for operation in to_fallback {
                        self.store(fallback.core_generation, operation);
                    }
                }
                changed = true;
            }
        }
        changed
    }
}

/// Whether `checkpoint` covers `operation`: it lies at or below its selector's covered head.
fn covers(checkpoint: &AccountCheckpoint, operation: &SignedOp) -> bool {
    let body = &operation.unsigned.id_body;
    checkpoint
        .covered_head(body.author_device_id, body.author_device_generation)
        .is_some_and(|head| body.source_seq <= head.source_seq)
}

/// Merges the account-core generations device sync moves between two devices. A device offers
/// its newest two generations and the one it writes to; a device fetches, of what the other
/// offers, the newest two of both catalogs, the one it writes to, and any it holds itself.
fn sync(world: &World, devices: &mut [Device], left: usize, right: usize) -> bool {
    let newest_two = |device: &Device| -> BTreeSet<u32> {
        device.documents.keys().rev().take(2).copied().collect()
    };
    let mut union: BTreeSet<u32> = devices[left].documents.keys().copied().collect();
    union.extend(devices[right].documents.keys().copied());
    let union_newest: BTreeSet<u32> = union.iter().rev().take(2).copied().collect();
    let targets = [devices[left].target(world), devices[right].target(world)];
    let offers = [
        newest_two(&devices[left])
            .into_iter()
            .chain([targets[0]])
            .filter(|generation| devices[left].documents.contains_key(generation))
            .collect::<BTreeSet<_>>(),
        newest_two(&devices[right])
            .into_iter()
            .chain([targets[1]])
            .filter(|generation| devices[right].documents.contains_key(generation))
            .collect::<BTreeSet<_>>(),
    ];
    let mut changed = false;
    for (side, (to, from)) in [(left, right), (right, left)].into_iter().enumerate() {
        for generation in &offers[1 - side] {
            if !union_newest.contains(generation)
                && *generation != targets[side]
                && !devices[to].documents.contains_key(generation)
            {
                continue;
            }
            let operations = devices[from].documents[generation].clone();
            let before = devices[to]
                .documents
                .get(generation)
                .map_or(0, BTreeMap::len);
            for operation in operations.into_values() {
                devices[to].store(*generation, operation);
            }
            changed |= devices[to]
                .documents
                .get(generation)
                .map_or(0, BTreeMap::len)
                != before;
        }
    }
    changed
}

/// Syncs every pair in `order` and runs maintenance until nothing changes, then checks that every
/// device folds to one snapshot, which a store keeping every operation it ever held agrees with.
fn settle(world: &World, devices: &mut [Device], order: &[(usize, usize)]) -> View {
    for _ in 0..16 {
        let mut changed = false;
        for (left, right) in order {
            changed |= sync(world, devices, *left, *right);
        }
        for device in devices.iter_mut() {
            changed |= device.maintain(world);
        }
        if !changed {
            let views: Vec<_> = devices.iter().map(|device| device.view(world)).collect();
            for view in &views[1..] {
                assert_eq!(view.reduction.snapshot(), views[0].reduction.snapshot());
            }
            // Verdicts are the same with and without the superseded operations: a store that
            // never detached anything holds every generation each device ever stored.
            let mut everything = BTreeMap::<u32, BTreeMap<OperationId, SignedOp>>::new();
            for device in devices.iter() {
                for operation in device.history.values() {
                    let generation = (1..=64)
                        .find(|generation| {
                            world.core(*generation).document_id
                                == operation.unsigned.id_body.document_id
                        })
                        .unwrap();
                    everything
                        .entry(generation)
                        .or_default()
                        .insert(operation.unsigned.operation_id, operation.clone());
                }
                for (generation, operations) in &device.documents {
                    everything
                        .entry(*generation)
                        .or_default()
                        .extend(operations.clone());
                }
            }
            let full = fold(world, &everything, 1);
            assert_eq!(full.reduction.snapshot(), views[0].reduction.snapshot());
            return views.into_iter().next().unwrap();
        }
    }
    panic!("devices never settled");
}

fn device_key(byte: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[byte; 32], [byte + 50; 32], [byte + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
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

fn pairs(devices: usize) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for left in 0..devices {
        for right in left + 1..devices {
            pairs.push((left, right));
        }
    }
    pairs
}

/// How many profile edits naming `name` the device ever authored.
fn authored_profile_edits(world: &World, device: &Device, name: &str) -> usize {
    device
        .history
        .values()
        .filter(|operation| {
            let body = &operation.unsigned.id_body;
            body.author_device_id == world.keys[device.index].device_id()
                && decode_canonical_body::<AccountOperationPayload>(body.payload.as_slice())
                    .ok()
                    .filter(|payload| payload.operation_kind == AccountOperationKind::PROFILE_SET)
                    .and_then(|payload| {
                        decode_canonical_body::<ProfileSet>(payload.operation_body.as_slice()).ok()
                    })
                    .is_some_and(|set| set.display_name.as_str() == name)
        })
        .count()
}

/// Rule H (AP-5): a covered head is proven by the container's carried operation. A checkpoint
/// naming a source sequence with an operation nobody signed is refused, and the sibling's later
/// operations still apply.
#[test]
fn a_checkpoint_naming_a_head_nobody_signed_is_refused() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    let alice = devices[0].edit_profile(&world, "alice");
    let bob = devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let view = devices[0].view(&world);
    let heads = view.reduction.profile().heads.clone();
    let (honest, _) = prepare_rotating_account_checkpoint(
        None,
        &view.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    let invented = OperationId::from_bytes([0x77; 32]);
    let mut covered: Vec<_> = honest.covered.as_slice().to_vec();
    for head in &mut covered {
        if (head.device_id, head.device_generation)
            == (world.keys[1].device_id(), world.keys[1].generation())
        {
            head.source_seq = 777;
            head.operation_id = invented;
        }
    }
    let mut forged = honest;
    forged.covered = BoundedVec::new(covered).unwrap();
    devices[0].author_into(
        &world,
        2,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&forged).unwrap(),
    );
    for operation in [alice, bob] {
        devices[0].store(2, operation);
    }
    let refused = devices[0].view(&world);
    assert!(
        refused.applied.is_none(),
        "the invented covered head must not apply"
    );
    assert!(
        refused
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnprovenCoveredHead { .. }))
    );
    let later = devices[1].edit_profile(&world, "bob later");
    sync(&world, &mut devices, 0, 1);
    let accepted = devices[0].view(&world);
    assert!(
        accepted
            .reduction
            .accepts_source_operation(later.unsigned.operation_id),
        "the sibling's later operation is still accepted"
    );
    assert_eq!(accepted.profile_name(), "bob later");
    let settled = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(settled.profile_name(), "bob later");
}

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

/// Forward compatibility: a checkpoint carrying a critical extension field this build does not
/// know is reported, not silently skipped, and the checkpoint below it stays applied with the same
/// reductions. Once its author leaves the current manifest, the same checkpoint is a silent skip
/// and no longer blocks a sibling's rotation.
#[test]
fn a_checkpoint_this_build_cannot_read_is_reported_not_skipped() {
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    settle(&world, &mut devices, &[(0, 1)]);
    let lower = devices[0].rotate(&world);
    let before = devices[0].view(&world);
    assert_eq!(
        before.applied.as_ref().unwrap().operation_id(),
        lower.unsigned.operation_id
    );

    let heads = before.reduction.profile().heads.clone();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        before.applied.as_ref(),
        &before.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    // Region: one zero-length critical field 5, which this build does not know.
    body.extend([0x02, 0x05, 0x00]);
    let unreadable = devices[0].author_payload_into(&world, 3, checkpoint_payload(body));

    let after = devices[0].view(&world);
    assert_eq!(
        after
            .applied
            .as_ref()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id),
        "the readable checkpoint below stays applied"
    );
    assert!(after.diagnostics.iter().any(|diagnostic| matches!(
        diagnostic,
        RotationDiagnostic::UnknownToThisBuild { checkpoint }
            if *checkpoint == unreadable.unsigned.operation_id
    )));
    assert_eq!(after.profile_name(), before.profile_name());
    assert_eq!(
        after.reduction.profile().heads,
        before.reduction.profile().heads
    );

    // The sibling holds the same containers. Once the unreadable checkpoint's author is removed
    // from the current manifest, the diagnostic is gone and the sibling rotates past it.
    sync(&world, &mut devices, 0, 1);
    world.revoke(0, &unreadable);
    let removed = devices[1].view(&world);
    assert_eq!(
        removed
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id),
        "the readable checkpoint below still applies"
    );
    assert!(
        !removed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "a removed author's unreadable checkpoint is a silent skip"
    );
    let next = devices[1].rotate(&world);
    let rotated = devices[1].view(&world);
    assert_eq!(
        rotated
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(next.unsigned.operation_id),
        "the next rotation is written and applies"
    );
    assert!(
        !rotated
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. }))
    );
}

/// Forward compatibility: a device holding only the rotation containers still reports an active
/// sibling's unreadable checkpoint. Its copy of the author's chain does not start at sequence one,
/// so only the checkpoint that applies can vouch for the gap; the lower checkpoint stays applied.
#[test]
fn a_device_holding_only_the_rotation_containers_reports_an_unreadable_checkpoint() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    devices[1].edit_profile(&world, "draft");
    devices[1].edit_profile(&world, "bob one");
    devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let lower = devices[0].rotate(&world);
    sync(&world, &mut devices, 0, 1);

    let before = devices[1].view(&world);
    assert_eq!(
        before
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id)
    );
    let heads = before.reduction.profile().heads.clone();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        before.applied.as_ref(),
        &before.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    let unreadable = devices[1].author_payload_into(&world, 3, checkpoint_payload(body));

    // Only the containers: generation two's covered head at source sequence three, and the
    // unreadable checkpoint above it. The author's first two operations are not held.
    let mut fresh = Device::new(2);
    fresh.documents.clear();
    fresh.anchor.set(2);
    fresh.documents.insert(2, devices[0].documents[&2].clone());
    fresh.documents.insert(
        3,
        BTreeMap::from([(unreadable.unsigned.operation_id, unreadable.clone())]),
    );
    let view = fresh.view(&world);
    assert_eq!(
        view.rotating().map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id),
        "the lower checkpoint stays applied"
    );
    assert!(
        view.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic,
            RotationDiagnostic::UnknownToThisBuild { checkpoint }
                if *checkpoint == unreadable.unsigned.operation_id
        )),
        "the active sibling's unreadable checkpoint is reported from the containers alone"
    );
}

/// Forward compatibility: the acceptance half on its own. An unreadable checkpoint whose author
/// stays active but whose final source does not accept the operation is a silent skip.
#[test]
fn an_active_authors_unaccepted_unreadable_checkpoint_is_silent() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    devices[1].edit_profile(&world, "draft");
    devices[1].edit_profile(&world, "bob one");
    devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let lower = devices[0].rotate(&world);
    sync(&world, &mut devices, 0, 1);

    let before = devices[1].view(&world);
    let heads = before.reduction.profile().heads.clone();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        before.applied.as_ref(),
        &before.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    // A gap above the lower checkpoint's covered head: no checkpoint vouches for the missing
    // predecessor, so the author's final source buffers the operation.
    let unreadable = world.sign_payload(
        1,
        9,
        Some(OperationId::from_bytes([0x99; 32])),
        checkpoint_payload(body),
        3,
    );
    devices[1].store(3, unreadable.clone());

    let mut fresh = Device::new(2);
    fresh.documents.clear();
    fresh.anchor.set(2);
    fresh.documents.insert(2, devices[0].documents[&2].clone());
    fresh.documents.insert(
        3,
        BTreeMap::from([(unreadable.unsigned.operation_id, unreadable.clone())]),
    );
    let view = fresh.view(&world);
    assert_eq!(
        view.rotating().map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id),
        "the lower checkpoint stays applied"
    );
    assert!(
        !view
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "an operation the author's final source does not accept is a silent skip"
    );
    assert!(
        world
            .governance
            .reduction()
            .manifest
            .as_ref()
            .unwrap()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == world.keys[1].device_id()
                && entry.device_generation == world.keys[1].generation()),
        "the fixture keeps the author active"
    );
}

/// AP-5 coverage lifetime: a checkpoint whose author is frozen out by revocation is a silent skip
/// even when this build cannot read it, so one compromised device cannot block its siblings.
#[test]
fn a_frozen_out_authors_unreadable_checkpoint_does_not_block_rotation() {
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    let bob = devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let lower = devices[0].rotate(&world);
    sync(&world, &mut devices, 0, 1);

    let before = devices[0].view(&world);
    let heads = before.reduction.profile().heads.clone();
    let (mut unreadable, _) = prepare_rotating_account_checkpoint(
        before.applied.as_ref(),
        &before.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    unreadable.ext = Default::default();
    let mut body = encode_canonical_body(&unreadable).unwrap();
    body.extend([0x02, 0x05, 0x00]);
    devices[1].author_payload_into(&world, 3, checkpoint_payload(body));
    sync(&world, &mut devices, 0, 1);

    // While its author is active, the unreadable checkpoint is loud and the lower one applies.
    let active = devices[0].view(&world);
    assert!(
        active
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. }))
    );
    assert_eq!(
        active
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id)
    );

    // Revoking the author below its unreadable checkpoint freezes that checkpoint out. The
    // diagnostic is gone and the sibling writes the next rotation.
    world.revoke(1, &bob);
    let frozen = devices[0].view(&world);
    assert_eq!(
        frozen
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id)
    );
    assert!(
        !frozen
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "a frozen-out author's unreadable checkpoint is a silent skip"
    );
    let next = devices[0].rotate(&world);
    let rotated = devices[0].view(&world);
    assert_eq!(
        rotated
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(next.unsigned.operation_id),
        "the next rotation is written and applies"
    );
}

/// AP-5 coverage lifetime: only an unknown critical field is loud. A truncated checkpoint body and
/// a non-canonical encoding stay silent skips and do not stop the next rotation.
#[test]
fn a_malformed_checkpoint_body_is_not_reported_and_does_not_block_rotation() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    let alice = devices[0].edit_profile(&world, "alice");
    devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let lower = devices[0].rotate(&world);
    sync(&world, &mut devices, 0, 1);

    let before = devices[0].view(&world);
    let heads = before.reduction.profile().heads.clone();
    let (checkpoint, _) = prepare_rotating_account_checkpoint(
        before.applied.as_ref(),
        &before.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    let mut truncated = encode_canonical_body(&checkpoint).unwrap();
    truncated.pop();
    devices[1].author_payload_into(&world, 3, checkpoint_payload(truncated));

    let minimal = AccountCheckpoint {
        version: WireVersion::new(),
        previous: None,
        covered: BoundedVec::new(vec![AccountCheckpointCoveredHead {
            device_id: world.keys[0].device_id(),
            device_generation: world.keys[0].generation(),
            source_seq: 1,
            operation_id: alice.unsigned.operation_id,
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
        Err(CanonicalWireError::NonCanonical)
    ));
    devices[1].author_payload_into(&world, 3, checkpoint_payload(noncanonical));
    sync(&world, &mut devices, 0, 1);

    let after = devices[0].view(&world);
    assert_eq!(
        after.rotating().map(AppliedAccountCheckpoint::operation_id),
        Some(lower.unsigned.operation_id),
        "the lower checkpoint stays applied"
    );
    assert!(
        !after
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })),
        "a malformed checkpoint body is not an unreadable checkpoint"
    );

    let next = devices[0].rotate(&world);
    let rotated = devices[0].view(&world);
    assert_eq!(
        rotated
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(next.unsigned.operation_id),
        "the malformed checkpoint does not stop the next rotation"
    );
}

/// Rule H (AP-5): a superseded profile edit at a selector's head is carried as proof only, is not
/// a current operation and is not folded; the profile equals the full-history fold.
#[test]
fn proof_only_head_operations_are_not_folded() {
    use hub_viewbase::checkpoint::RotationOperationClass;

    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    let bob = devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0].edit_profile(&world, "alice wins");
    settle(&world, &mut devices, &[(0, 1)]);
    let view = devices[0].view(&world);
    let heads = view.reduction.profile().heads.clone();
    let (checkpoint, _) = prepare_rotating_account_checkpoint(
        view.applied.as_ref(),
        &view.sources,
        &heads,
        &revoked_selectors(&world.governance),
    )
    .unwrap();
    let proof_only = checkpoint
        .ext
        .proof_only
        .as_ref()
        .expect("the superseded sibling head is proof only");
    let proof_indexes = proof_only
        .indexes(checkpoint.covered.as_slice().len())
        .collect::<Vec<_>>();
    assert_eq!(proof_indexes.len(), 1);
    assert_eq!(
        checkpoint.covered.as_slice()[proof_indexes[0]].operation_id,
        bob.unsigned.operation_id
    );
    assert_eq!(
        checkpoint.current_count, 1,
        "only the surviving profile head is current"
    );

    devices[0].rotate(&world);
    let rotated = devices[0].view(&world);
    assert_eq!(rotated.profile_name(), "alice wins");
    let applied = rotated.rotating().unwrap();
    assert!(
        !applied
            .rotating_current_ids()
            .contains(&bob.unsigned.operation_id)
    );
    let bodies = document_bodies(&world, &devices[0].documents);
    let catalog = DocumentCatalog::new(world.account_id, &bodies).unwrap();
    assert_eq!(
        applied.classify(&bob, &catalog),
        Some(RotationOperationClass::CoveredSuperseded)
    );
}

/// Rule H (AP-5): a head operation its author's later revocation froze out still proves the head:
/// the checkpoint stays applied (D6), and only the frozen operation leaves the fold.
#[test]
fn a_frozen_head_operation_still_proves_its_head() {
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    let bob = devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let bob_later = devices[1].edit_profile(&world, "bob later");
    settle(&world, &mut devices, &[(0, 1)]);
    let checkpoint = devices[0].rotate(&world);
    let rotated = devices[0].view(&world);
    assert_eq!(
        rotated.rotating().unwrap().operation_id(),
        checkpoint.unsigned.operation_id
    );
    world.revoke(1, &bob);
    let frozen = devices[0].view(&world);
    assert_eq!(
        frozen
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(checkpoint.unsigned.operation_id),
        "the frozen head still proves its checkpoint"
    );
    assert!(
        !frozen
            .reduction
            .accepts_source_operation(bob_later.unsigned.operation_id)
    );
    // The frozen edit was the only current profile operation; the older original stays covered
    // and superseded, so the fold has no profile rather than a resurrected one.
    assert_eq!(frozen.profile_name(), "");
}

/// A hand-built checkpoint covering `covered`, pinning `pinned` and carrying exactly those head
/// operations, for the negative rule tests.
fn hand_checkpoint(
    previous: Option<OperationId>,
    covered: Vec<AccountCheckpointCoveredHead>,
    pinned: &BTreeSet<OperationId>,
) -> AccountCheckpoint {
    AccountCheckpoint {
        version: WireVersion::new(),
        previous,
        covered: BoundedVec::new(covered.clone()).unwrap(),
        current_count: u64::try_from(pinned.len()).unwrap(),
        current_digest: derive_account_checkpoint_current_digest(pinned),
        ext: Default::default(),
    }
}

/// Rule M (AP-5): a higher candidate that omits a covered selector, and one that lowers a
/// covered head, are both refused while the valid checkpoint below them applies.
#[test]
fn a_checkpoint_that_lowers_a_covered_head_is_refused() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice one");
    let bob_one = devices[1].edit_profile(&world, "bob one");
    settle(&world, &mut devices, &[(0, 1)]);
    let alice_two = devices[0].edit_profile(&world, "alice two");
    devices[1].edit_profile(&world, "bob two");
    settle(&world, &mut devices, &[(0, 1)]);
    let checkpoint = devices[0].rotate(&world);
    let applied = devices[0].view(&world);
    let gen_two = applied.rotating().unwrap();
    let alice_head = *gen_two
        .checkpoint()
        .covered_head(world.keys[0].device_id(), world.keys[0].generation())
        .unwrap();
    let bob_head = *gen_two
        .checkpoint()
        .covered_head(world.keys[1].device_id(), world.keys[1].generation())
        .unwrap();
    assert!(bob_head.source_seq >= 2);

    // Generation three omits the sibling selector; generation four lowers its covered head.
    let omitted = hand_checkpoint(
        Some(checkpoint.unsigned.operation_id),
        vec![alice_head],
        &BTreeSet::from([alice_head.operation_id]),
    );
    devices[0].author_into(
        &world,
        3,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&omitted).unwrap(),
    );
    devices[0].store(3, alice_two.clone());

    let lowered_bob = AccountCheckpointCoveredHead {
        source_seq: 1,
        operation_id: bob_one.unsigned.operation_id,
        ..bob_head
    };
    let lowered = hand_checkpoint(
        Some(checkpoint.unsigned.operation_id),
        vec![alice_head, lowered_bob],
        &BTreeSet::from([alice_head.operation_id, lowered_bob.operation_id]),
    );
    devices[0].author_into(
        &world,
        4,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&lowered).unwrap(),
    );
    devices[0].store(4, alice_two);
    devices[0].store(4, bob_one);

    let refused = devices[0].view(&world);
    assert_eq!(
        refused
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(checkpoint.unsigned.operation_id),
        "the valid checkpoint below stays applied"
    );
    assert_eq!(
        refused
            .diagnostics
            .iter()
            .filter(|diagnostic| matches!(diagnostic, RotationDiagnostic::NotMonotone { .. }))
            .count(),
        2
    );
}

/// Rule M (AP-5): a restart with real but lower heads does not displace an applicable checkpoint.
#[test]
fn a_restart_does_not_displace_an_applicable_checkpoint() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    let alice_one = devices[0].edit_profile(&world, "alice one");
    devices[1].edit_profile(&world, "bob one");
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0].edit_profile(&world, "alice two");
    settle(&world, &mut devices, &[(0, 1)]);
    let checkpoint = devices[0].rotate(&world);
    let applied = devices[0].view(&world);
    let alice_head = *applied
        .rotating()
        .unwrap()
        .checkpoint()
        .covered_head(world.keys[0].device_id(), world.keys[0].generation())
        .unwrap();
    assert!(alice_head.source_seq >= 2);
    let restart = hand_checkpoint(
        None,
        vec![AccountCheckpointCoveredHead {
            source_seq: 1,
            operation_id: alice_one.unsigned.operation_id,
            ..alice_head
        }],
        &BTreeSet::from([alice_one.unsigned.operation_id]),
    );
    devices[0].author_into(
        &world,
        3,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&restart).unwrap(),
    );
    devices[0].store(3, alice_one);
    let refused = devices[0].view(&world);
    assert_eq!(
        refused
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(checkpoint.unsigned.operation_id),
        "the honest checkpoint stays applied"
    );
    assert!(
        refused
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::NotMonotone { .. }))
    );
}

/// Rule G (AP-5): a fresh device seeded at the applied generation and holding only that
/// container applies the same checkpoint as a device with full history.
#[test]
fn a_device_holding_only_the_newest_container_applies_it() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "alice");
    devices[1].edit_profile(&world, "bob");
    settle(&world, &mut devices, &[(0, 1)]);
    let checkpoint = devices[0].rotate(&world);
    settle(&world, &mut devices, &[(0, 1)]);
    let full = devices[0].view(&world);
    let mut fresh = Device::new(2);
    fresh.documents.clear();
    fresh.anchor.set(full.rotating().unwrap().core_generation());
    fresh.documents.insert(2, devices[0].documents[&2].clone());
    let view = fresh.view(&world);
    assert_eq!(
        view.rotating().map(AppliedAccountCheckpoint::operation_id),
        Some(checkpoint.unsigned.operation_id)
    );
    assert_eq!(view.reduction.snapshot(), full.reduction.snapshot());
}

/// Rule G (AP-5): a device anchored at generation three catches up from containers seven and
/// eight alone, and applies the same view as its siblings.
#[test]
fn a_device_three_rotations_behind_catches_up_from_the_newest_two_containers() {
    let world = World::new(1);
    let mut device = Device::new(0);
    device.edit_profile(&world, "start");
    for name in 0..7 {
        device.edit_profile(&world, &format!("edit {name}"));
        device.rotate(&world);
    }
    let full = device.view(&world);
    assert_eq!(full.rotating().unwrap().core_generation(), 8);
    let mut fresh = Device::new(0);
    fresh.documents.clear();
    fresh.anchor.set(3);
    for generation in [7, 8] {
        fresh
            .documents
            .insert(generation, device.documents[&generation].clone());
    }
    let caught_up = fresh.view(&world);
    assert_eq!(caught_up.rotating().unwrap().core_generation(), 8);
    assert_eq!(caught_up.reduction.snapshot(), full.reduction.snapshot());
}

/// Rule G (AP-5): three containers delivered in every order, with a rebuild after each delivery,
/// end on the same applied checkpoint.
#[test]
fn containers_arriving_in_any_order_end_in_one_applied_checkpoint() {
    let world = World::new(1);
    let mut device = Device::new(0);
    device.edit_profile(&world, "start");
    for name in 0..3 {
        device.edit_profile(&world, &format!("edit {name}"));
        device.rotate(&world);
    }
    let containers: BTreeMap<u32, _> = [2, 3, 4]
        .into_iter()
        .map(|generation| (generation, device.documents[&generation].clone()))
        .collect();
    let orders = [
        [2, 3, 4],
        [2, 4, 3],
        [3, 2, 4],
        [3, 4, 2],
        [4, 2, 3],
        [4, 3, 2],
    ];
    let mut applied = None;
    for order in orders {
        let mut fresh = Device::new(0);
        fresh.documents.clear();
        for generation in order {
            fresh
                .documents
                .insert(generation, containers[&generation].clone());
            let view = fresh.view(&world);
            applied = view.rotating().map(|applied| applied.operation_id());
        }
        assert!(applied.is_some(), "every order applies a checkpoint");
        if let Some(expected) = applied {
            assert_eq!(
                expected,
                device.view(&world).rotating().unwrap().operation_id(),
                "the last rebuild of every order applies the same checkpoint"
            );
        }
    }
}

/// Rule G (AP-5) out-of-order arrival: a container missing one carried operation waits, and
/// applies once it arrives.
#[test]
fn a_partly_synced_container_waits_and_then_applies() {
    let world = World::new(1);
    let mut device = Device::new(0);
    device.edit_profile(&world, "start");
    device.rotate(&world);
    let full = device.view(&world);
    let head = full.rotating().unwrap().checkpoint().covered.as_slice()[0].operation_id;
    let mut fresh = Device::new(0);
    fresh.documents.clear();
    fresh.anchor.set(2);
    let mut partial = device.documents[&2].clone();
    let carried = partial.remove(&head).expect("the head is carried");
    fresh.documents.insert(2, partial);
    let waiting = fresh.view(&world);
    assert!(waiting.applied.is_none());
    assert!(
        waiting
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, RotationDiagnostic::MissingCarriedSet { .. }))
    );
    fresh.documents.get_mut(&2).unwrap().insert(head, carried);
    let complete = fresh.view(&world);
    assert_eq!(
        complete
            .rotating()
            .map(AppliedAccountCheckpoint::operation_id),
        Some(full.rotating().unwrap().operation_id())
    );
}

/// Rule G (AP-5): an attacker's empty container at generation 49,999 and its checkpoint at
/// 50,000 give no lineage; the honest next rotation opens the next free generation above its
/// anchor, not 50,001.
#[test]
fn a_junk_previous_gives_no_lineage() {
    let world = World::new(1);
    let mut device = Device::new(0);
    let head = device.edit_profile(&world, "honest");
    device.rotate(&world);
    let key = &world.keys[0];
    let junk_head = AccountCheckpointCoveredHead {
        device_id: key.device_id(),
        device_generation: key.generation(),
        source_seq: head.unsigned.id_body.source_seq,
        operation_id: head.unsigned.operation_id,
    };
    let junk = hand_checkpoint(
        None,
        vec![junk_head],
        &BTreeSet::from([head.unsigned.operation_id]),
    );
    let junk_op = device.author_into(
        &world,
        49_999,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&junk).unwrap(),
    );
    device.store(49_999, head.clone());
    let later = hand_checkpoint(
        Some(junk_op.unsigned.operation_id),
        vec![junk_head],
        &BTreeSet::from([head.unsigned.operation_id]),
    );
    device.author_into(
        &world,
        50_000,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&later).unwrap(),
    );
    device.store(50_000, junk_op);
    let refused = device.view(&world);
    assert!(
        refused
            .rotating()
            .is_some_and(|applied| applied.core_generation() == 2),
        "the honest rotation stays applied"
    );
    assert_eq!(
        refused
            .diagnostics
            .iter()
            .filter(|diagnostic| matches!(
                diagnostic,
                RotationDiagnostic::GenerationBeyondAnchorWindow { .. }
            ))
            .count(),
        2
    );
    let next = device.rotate(&world);
    assert_eq!(
        next.unsigned.id_body.document_id,
        world.core(3).document_id,
        "the next free generation above the anchor is three"
    );
}

/// B2: a profile edit concurrent with a rotation loses on every device, and its device writes
/// it again on top exactly once, whichever device hears of which first.
#[test]
fn two_devices_converge_after_a_rotation_with_a_concurrent_profile_edit_in_every_order() {
    for order in [vec![(0, 1)], vec![(1, 0)]] {
        for maintain_first in [false, true] {
            let world = World::new(2);
            let mut devices = vec![Device::new(0), Device::new(1)];
            devices[0].edit_profile(&world, "first");
            devices[1].edit_profile(&world, "second");
            settle(&world, &mut devices, &order);
            // Concurrently: B rotates while A, not hearing of it, edits again.
            devices[1].rotate(&world);
            let late = devices[0].edit_profile(&world, "late edit");
            if maintain_first {
                assert!(
                    !devices[0].maintain(&world),
                    "nothing lost before the rotation arrives"
                );
            }
            sync(&world, &mut devices, order[0].0, order[0].1);
            let losing = devices[0].view(&world);
            assert!(losing.reduction.profile().rejected.iter().any(
                |rejected| rejected.operation_id == late.unsigned.operation_id
                    && rejected.reason == ProfileRejectionReason::LateAfterRotation
            ));
            let settled = settle(&world, &mut devices, &order);
            assert_eq!(settled.profile_name(), "late edit");
            assert_eq!(
                authored_profile_edits(&world, &devices[0], "late edit"),
                2,
                "the losing edit and exactly one re-apply"
            );
            assert_eq!(settled.rotating().unwrap().core_generation(), 2);
        }
    }
}

/// Three devices edit the profile, block, join and leave Spaces around two rotations, synced in
/// every pair order. They converge on the full-history verdicts: the late block applies, a late
/// Joined of an incarnation whose Left was covered stays ended (B2 incarnation tombstone), the
/// losing profile edit is re-applied once, and the oldest generation leaves every store.
#[test]
fn three_devices_converge_with_late_events_across_two_rotations_in_every_sync_order() {
    let room = RoomId::from_bytes([40; 32]);
    let ended = (room, RoomOperationId::from_bytes([41; 32]));
    let rejoined = (room, RoomOperationId::from_bytes([42; 32]));
    let peer = AccountId::from_bytes([43; 32]);
    let base = pairs(3);
    let mut orders = Vec::new();
    for rotation in 0..base.len() {
        let mut order = base.clone();
        order.rotate_left(rotation);
        orders.push(order.clone());
        order.reverse();
        orders.push(order);
    }
    for order in orders {
        let world = World::new(3);
        let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
        devices[0].join(&world, ended);
        devices[0].leave(&world, ended);
        devices[1].edit_profile(&world, "base");
        settle(&world, &mut devices, &order);

        // B rotates, covering A's Left; meanwhile C, unaware, joins the ended incarnation again
        // and ends one it never joined, and A edits the profile.
        devices[1].rotate(&world);
        let late_join = devices[2].join(&world, ended);
        let late_block = devices[2].leave_unjoined(&world, peer);
        devices[0].edit_profile(&world, "late profile");
        let first = settle(&world, &mut devices, &order);
        assert_eq!(first.rotating().unwrap().core_generation(), 2);
        assert!(first.reduction.space_directory().has_left(ended.0, ended.1));
        assert!(first.reduction.space_directory().entries().is_empty());
        assert!(
            first
                .reduction
                .accepts_source_operation(late_join.unsigned.operation_id),
            "the late Joined is accepted and folds into nothing"
        );
        assert!(
            first
                .reduction
                .accepts_source_operation(late_block.unsigned.operation_id)
        );
        assert_eq!(first.profile_name(), "late profile");
        assert_eq!(
            authored_profile_edits(&world, &devices[0], "late profile"),
            2
        );

        // A real rejoin, then a second rotation by C: generation one leaves every store, and
        // the Left still ends the old incarnation.
        devices[1].join(&world, rejoined);
        settle(&world, &mut devices, &order);
        devices[2].rotate(&world);
        let second = settle(&world, &mut devices, &order);
        assert_eq!(second.rotating().unwrap().core_generation(), 3);
        for device in &devices {
            assert!(
                !device.documents.contains_key(&1),
                "generation one detached"
            );
        }
        assert!(
            second
                .reduction
                .space_directory()
                .has_left(ended.0, ended.1)
        );
        let entries = second.reduction.space_directory().entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            (entries[0].room_id, entries[0].membership_operation_id),
            rejoined
        );
        assert_eq!(second.profile_name(), "late profile");
        assert_eq!(
            authored_profile_edits(&world, &devices[0], "late profile"),
            2
        );
        assert!(
            second
                .reduction
                .accepts_source_operation(late_block.unsigned.operation_id)
        );
        // A device paired now syncs only the two newest generations and folds the same.
        let mut fresh = Device::new(2);
        fresh.documents.clear();
        for generation in [2, 3] {
            fresh
                .documents
                .insert(generation, devices[0].documents[&generation].clone());
        }
        assert_eq!(
            fresh.view(&world).reduction.snapshot(),
            second.reduction.snapshot()
        );
    }
}

/// Two devices rotate at once: their containers merge into one generation. Every device judges
/// the merged container alike, each checkpoint against exactly what it pinned, and the next
/// rotation supersedes the merged generation.
#[test]
fn concurrent_rotations_merge_and_the_next_rotation_supersedes_them() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "one");
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0].edit_profile(&world, "two");
    devices[1].edit_profile(&world, "three");
    devices[0].rotate(&world);
    devices[1].rotate(&world);
    sync(&world, &mut devices, 0, 1);
    let merged: Vec<_> = devices.iter().map(|device| device.view(&world)).collect();
    assert_eq!(
        merged[0].reduction.snapshot(),
        merged[1].reduction.snapshot()
    );
    devices[1].rotate(&world);
    let settled = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(settled.rotating().unwrap().core_generation(), 3);
}

/// The sole author of the applied rotation is revoked. A freeze at or above its checkpoint keeps
/// the rotation on every device, dropping only that device's later operations; a freeze below it
/// falls back to the full fold of what the stores hold. Both converge, and a remaining device
/// rotates again.
#[test]
fn revoked_sole_checkpoint_author_keeps_every_device_converged() {
    for freeze_below_checkpoint in [false, true] {
        let mut world = World::new(3);
        let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
        let before = devices[0].edit_profile(&world, "before");
        settle(&world, &mut devices, &pairs(3));
        devices[1].edit_profile(&world, "sibling");
        settle(&world, &mut devices, &pairs(3));
        let checkpoint = devices[0].rotate(&world);
        let after = devices[0].edit_profile(&world, "after the checkpoint");
        settle(&world, &mut devices, &pairs(3));
        let frozen = if freeze_below_checkpoint {
            before.clone()
        } else {
            checkpoint.clone()
        };
        world.revoke(0, &frozen);
        let remaining = &mut devices[1..];
        let view = settle(&world, remaining, &[(0, 1)]);
        assert!(
            !view
                .reduction
                .accepts_source_operation(after.unsigned.operation_id)
        );
        assert_eq!(view.profile_name(), "sibling");
        if freeze_below_checkpoint {
            assert!(view.rotating().is_none());
        } else {
            assert_eq!(
                view.rotating().unwrap().operation_id(),
                checkpoint.unsigned.operation_id,
                "the revoked author's checkpoint stays authoritative"
            );
        }
        remaining[0].edit_profile(&world, "continued");
        remaining[0].rotate(&world);
        let continued = settle(&world, remaining, &[(0, 1)]);
        assert_eq!(continued.profile_name(), "continued");
        assert!(continued.rotating().is_some());
    }
}

/// F1: one device writes two rotations while the revoking device is away; the revocation freezes
/// it below both. A sibling under someone else's rotations keeps every generation, so it falls
/// back to the full fold with a non-empty view, its own writes into the newest generation stand,
/// and it and the revoking device converge on what a store keeping everything folds.
#[test]
fn a_stale_revocation_of_the_author_of_two_rotations_keeps_every_device_converged() {
    let peer = AccountId::from_bytes([44; 32]);
    let later_peer = AccountId::from_bytes([45; 32]);
    let room = (
        RoomId::from_bytes([46; 32]),
        RoomOperationId::from_bytes([47; 32]),
    );
    let mut world = World::new(3);
    let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
    // The sibling's first edit is superseded and never carried, so dropping generation one
    // would leave a gap in its chain.
    devices[1].edit_profile(&world, "draft");
    devices[1].edit_profile(&world, "sibling");
    let first_block = devices[0].leave_unjoined(&world, peer);
    let frozen = devices[0].join(&world, room);
    settle(&world, &mut devices, &pairs(3));

    // The revoking device is away for both rotations.
    devices[0].rotate(&world);
    settle(&world, &mut devices[..2], &[(0, 1)]);
    devices[0].rotate(&world);
    settle(&world, &mut devices[..2], &[(0, 1)]);
    let newest = devices[1].view(&world);
    assert_eq!(newest.rotating().unwrap().core_generation(), 3);
    assert!(
        devices[1].documents.contains_key(&1),
        "both rotations have one author: the sibling keeps generation one"
    );
    assert!(
        !devices[0].documents.contains_key(&1),
        "the author detaches behind its own rotations"
    );
    let written = devices[1].edit_profile(&world, "written into three");
    let blocked = devices[1].leave_unjoined(&world, later_peer);
    assert_eq!(
        world.core(3).document_id,
        written.unsigned.id_body.document_id
    );
    settle(&world, &mut devices[..2], &[(0, 1)]);

    world.revoke(0, &frozen);
    let remaining = &mut devices[1..];
    let view = settle(&world, remaining, &[(0, 1)]);
    assert!(view.rotating().is_none(), "both rotations are frozen out");
    assert_eq!(view.profile_name(), "written into three");
    for operation in [&first_block, &blocked] {
        assert!(
            view.reduction
                .accepts_source_operation(operation.unsigned.operation_id)
        );
    }
    assert_eq!(view.reduction.space_directory().entries().len(), 1);

    // The sibling rotates past the frozen rotations; both devices follow.
    remaining[0].edit_profile(&world, "continued");
    remaining[0].rotate(&world);
    let continued = settle(&world, remaining, &[(0, 1)]);
    assert_eq!(continued.profile_name(), "continued");
    assert_eq!(continued.rotating().unwrap().core_generation(), 4);
    assert_eq!(continued.reduction.space_directory().entries().len(), 1);
}

/// AP-5: a compromised own device can sign a checkpoint into a huge account-core generation
/// with arbitrary covered heads. The generation bound refuses it before any of its heads count.
#[test]
fn a_compromised_checkpoint_with_a_huge_generation_is_refused() {
    let world = World::new(1);
    let mut device = Device::new(0);
    device.edit_profile(&world, "honest");
    // A legitimate first rotation leaves a held container of generation two.
    device.rotate(&world);
    let key = &world.keys[0];
    let checkpoint = AccountCheckpoint {
        version: WireVersion::new(),
        previous: None,
        covered: BoundedVec::new(vec![AccountCheckpointCoveredHead {
            device_id: key.device_id(),
            device_generation: key.generation(),
            source_seq: 777,
            operation_id: OperationId::from_bytes([77; 32]),
        }])
        .unwrap(),
        current_count: 0,
        current_digest: [0; 32],
        ext: Default::default(),
    };
    let forged = device.author_into(
        &world,
        50_000,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        &[],
        encode_canonical_body(&checkpoint).unwrap(),
    );
    let bodies = document_bodies(&world, &device.documents);
    let catalog = DocumentCatalog::new(world.account_id, &bodies).unwrap();
    let mut chains = BTreeMap::<_, Vec<SignedOp>>::new();
    let mut rotations = BTreeMap::new();
    for (generation, operations) in &device.documents {
        let extracted = ExtractedDocument {
            origin_descriptors: bodies
                .iter()
                .filter(|body| body.generation < *generation)
                .cloned()
                .collect(),
            operations: operations.values().cloned().collect(),
            rejected: Vec::new(),
            change_count: 0,
            operation_count: 0,
            canonical_bytes: 0,
        };
        if let Some(container) =
            RotatingCheckpointDocument::from_extracted(&world.core(*generation), &extracted)
        {
            rotations.insert(*generation, container);
        }
        for operation in operations.values() {
            let body = &operation.unsigned.id_body;
            chains
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .push(operation.clone());
        }
    }
    let reduced = reduce_verified_account_sources_with_rotation(
        world.account_id,
        &world.governance,
        &chains,
        &world.manifests,
        &catalog,
        &rotations,
        device.anchor.get(),
    );
    assert!(
        reduced
            .checkpoint()
            .is_none_or(|applied| applied.operation_id() != forged.unsigned.operation_id),
        "a generation 50,000 checkpoint is refused"
    );
    assert!(reduced.rotation_diagnostics().iter().any(|diagnostic| {
        matches!(
            diagnostic,
            RotationDiagnostic::GenerationBeyondAnchorWindow { checkpoint }
                if *checkpoint == forged.unsigned.operation_id
        )
    }));
}

/// D9 cadence: one device does every threshold rotation; the other rotates whenever it trails
/// them. In every sync order the two converge, the trailing device rotates every other round,
/// and no store holds more than three core generations.
#[test]
fn a_trailing_device_rotates_and_every_store_keeps_a_few_generations() {
    for order in [vec![(0, 1)], vec![(1, 0)]] {
        let world = World::new(2);
        let mut devices = vec![Device::new(0), Device::new(1)];
        devices[1].edit_profile(&world, "start");
        settle(&world, &mut devices, &order);
        let mut trailing_rotations = 0;
        for round in 0..6 {
            devices[0].edit_profile(&world, &format!("leader {round}"));
            devices[0].rotate(&world);
            settle(&world, &mut devices, &order);
            devices[1].edit_profile(&world, &format!("draft {round}"));
            devices[1].edit_profile(&world, &format!("trailer {round}"));
            let view = devices[1].view(&world);
            let bodies = document_bodies(&world, &devices[1].documents);
            let catalog = DocumentCatalog::new(world.account_id, &bodies).unwrap();
            let key = &world.keys[1];
            if rotation_trails(
                view.rotating().unwrap(),
                &view.sources,
                &catalog,
                (key.device_id(), key.generation()),
            ) {
                devices[1].rotate(&world);
                trailing_rotations += 1;
            }
            let settled = settle(&world, &mut devices, &order);
            assert_eq!(settled.profile_name(), format!("trailer {round}"));
            for device in &devices {
                assert!(
                    device.documents.len() <= 3,
                    "round {round}: {:?}",
                    device.documents.keys().collect::<Vec<_>>()
                );
            }
        }
        assert_eq!(trailing_rotations, 3);
    }
}

/// H22: a revoked writer whose history is folded leaves the covered set for good. The sibling's
/// rotations retire it, the next drops it from the retired list too, and its old operation, which
/// a store keeping everything still holds, is never accepted again.
#[test]
fn a_revoked_writer_is_retired_and_never_returns() {
    let mut world = World::new(3);
    let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
    let revoked_edit = devices[2].edit_profile(&world, "from the old phone");
    settle(&world, &mut devices, &pairs(3));
    devices[0].edit_profile(&world, "current");
    settle(&world, &mut devices, &pairs(3));
    world.revoke(2, &revoked_edit);
    let revoked = (world.keys[2].device_id(), world.keys[2].generation());
    // The revoked device writes on after its removal; a sibling receives it.
    let later = devices[2].edit_profile(&world, "after the removal");
    devices[0].store(1, later.clone());
    let remaining = &mut devices[..2];
    settle(&world, remaining, &[(0, 1)]);
    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[(0, 1)]);
        assert_eq!(view.profile_name(), "current");
        let applied = view.rotating().unwrap();
        let checkpoint = applied.checkpoint();
        assert!(
            checkpoint.covered_head(revoked.0, revoked.1).is_none(),
            "a folded revoked writer is never covered again"
        );
        if checkpoint.retired_head(revoked.0, revoked.1).is_some() {
            assert!(
                applied.prunes(&revoked_edit),
                "a retired writer's rows may be pruned"
            );
        }
        assert!(
            !view
                .reduction
                .accepts_source_operation(revoked_edit.unsigned.operation_id),
            "a retired writer's operation is never accepted again"
        );
        assert!(
            !view
                .reduction
                .accepts_source_operation(later.unsigned.operation_id),
            "a retired writer's later operation is refused"
        );
    }
}

/// H22: a checkpoint that retires a writer governance has not revoked is refused by every reader,
/// through both source admissions, and the writer's operations stay. The same retirement of the
/// revoked writer applies.
#[test]
fn a_checkpoint_retiring_a_live_writer_is_refused_and_its_operations_stay() {
    for revoke in [false, true] {
        let mut world = World::new(2);
        let mut devices = vec![Device::new(0), Device::new(1)];
        let bob = devices[1].edit_profile(&world, "bob");
        settle(&world, &mut devices, &[(0, 1)]);
        devices[0].edit_profile(&world, "alice");
        settle(&world, &mut devices, &[(0, 1)]);
        let below = devices[0].rotate(&world);
        settle(&world, &mut devices, &[(0, 1)]);
        if revoke {
            world.revoke(1, &bob);
        }
        let view = devices[0].view(&world);
        // The honest next checkpoint without revocation evidence covers both writers.
        let (honest, _) = prepare_rotating_account_checkpoint(
            view.applied.as_ref(),
            &view.sources,
            &view.reduction.profile().heads,
            &Default::default(),
        )
        .unwrap();
        let bob_head = *honest
            .covered_head(world.keys[1].device_id(), world.keys[1].generation())
            .unwrap();
        let alice_head = *honest
            .covered_head(world.keys[0].device_id(), world.keys[0].generation())
            .unwrap();
        // The honest pins with alice's head and the previous checkpoint; bob is retired instead
        // of covered.
        let current = rotating_current_set(
            &view.sources,
            &view.reduction.profile().heads,
            Some(below.unsigned.operation_id),
            &revoked_selectors(&world.governance),
        );
        let mut forged = hand_checkpoint(
            Some(below.unsigned.operation_id),
            vec![alice_head],
            &current,
        );
        forged.ext.retired = Some(BoundedVec::new(vec![bob_head]).unwrap());
        let accepted: BTreeMap<_, _> = view
            .sources
            .iter()
            .flat_map(SourceReduction::accepted)
            .map(|accepted| {
                (
                    accepted.operation().unsigned.operation_id,
                    accepted.operation().clone(),
                )
            })
            .collect();
        let forged_operation = devices[0].author_into(
            &world,
            3,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            &[],
            encode_canonical_body(&forged).unwrap(),
        );
        for id in current.iter().chain([&alice_head.operation_id]) {
            devices[0].store(3, accepted[id].clone());
        }
        for store_admitted in [false, true] {
            let judged = fold_through(&world, &devices[0].documents, 1, store_admitted);
            let applied = judged
                .rotating()
                .map(AppliedAccountCheckpoint::operation_id);
            if revoke {
                assert_eq!(applied, Some(forged_operation.unsigned.operation_id));
                assert!(
                    !judged
                        .reduction
                        .accepts_source_operation(bob.unsigned.operation_id)
                );
            } else {
                assert_eq!(
                    applied,
                    Some(below.unsigned.operation_id),
                    "the valid checkpoint below stays"
                );
                assert!(judged.diagnostics.iter().any(|diagnostic| matches!(
                    diagnostic,
                    RotationDiagnostic::InvalidRetirement { checkpoint }
                        if *checkpoint == forged_operation.unsigned.operation_id
                )));
                assert!(
                    judged
                        .reduction
                        .accepts_source_operation(bob.unsigned.operation_id)
                );
                assert_eq!(judged.profile_name(), "alice");
            }
        }
    }
}

/// H22: a revoked writer's still-current records -- the first Joined of a live Space, a Left --
/// are re-signed by the rotating sibling under its own selector with the same payload and signed
/// time. Its profile edit is not (later edits name it by id): the writer stays covered until a
/// sibling's edit supersedes it, then the next rotation retires it, and every device folds the same
/// directory as before, whichever order the containers reach them in.
#[test]
fn a_revoked_writers_current_records_are_adopted_and_it_retires() {
    let room = (
        RoomId::from_bytes([61; 32]),
        RoomOperationId::from_bytes([62; 32]),
    );
    let gone = AccountId::from_bytes([63; 32]);
    let mut world = World::new(3);
    let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
    devices[2].join(&world, room);
    devices[2].leave_unjoined(&world, gone);
    let frozen = devices[2].edit_profile(&world, "named on the old phone");
    settle(&world, &mut devices, &pairs(3));
    let before = devices[0].view(&world);
    world.revoke(2, &frozen);
    let revoked = (world.keys[2].device_id(), world.keys[2].generation());
    let remaining = &mut devices[..2];
    settle(&world, remaining, &[(0, 1)]);

    remaining[0].rotate(&world);
    let first = settle(&world, remaining, &[(0, 1)]);
    assert_eq!(first.profile_name(), "named on the old phone");
    assert!(
        first
            .rotating()
            .unwrap()
            .checkpoint()
            .covered_head(revoked.0, revoked.1)
            .is_some(),
        "its profile head keeps the writer covered"
    );
    remaining[1].edit_profile(&world, "renamed");
    settle(&world, remaining, &[(0, 1)]);
    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[(0, 1)]);
        assert_eq!(view.profile_name(), "renamed");
        assert_eq!(
            view.reduction.space_directory().entries(),
            before.reduction.space_directory().entries()
        );
        assert!(
            view.rotating()
                .unwrap()
                .checkpoint()
                .covered_head(revoked.0, revoked.1)
                .is_none()
        );
    }
    // Siblings receiving the same containers in any order reach the same state.
    let reference = remaining[0].view(&world).reduction.snapshot().clone();
    let generations: Vec<u32> = remaining[0].documents.keys().copied().collect();
    for order in [
        generations.clone(),
        generations.iter().rev().copied().collect(),
    ] {
        let mut sibling = Device::new(1);
        sibling.documents.clear();
        for generation in order {
            for operation in remaining[0].documents[&generation].values() {
                sibling.store(generation, operation.clone());
            }
            sibling.view(&world);
        }
        assert_eq!(sibling.view(&world).reduction.snapshot(), &reference);
    }
}

/// H22: a revoked writer's Left record that a sibling's Joined record relists by id is re-signed
/// as a pair: the Left copy, and a copy of the relisting Joined record naming it. A device holding
/// both pairs folds the same directory, and so does one holding only the copies once the writer is
/// retired.
#[test]
fn a_relisted_left_is_adopted_as_a_pair_and_its_writer_retires() {
    let room = (
        RoomId::from_bytes([71; 32]),
        RoomOperationId::from_bytes([72; 32]),
    );
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[1].join(&world, room);
    let left = devices[1].leave(&world, room);
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0].edit_profile(&world, "zero");
    let mut rejoin = SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: room.0,
        membership_operation_id: room.1,
        bootstrap: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    rejoin.ext.relists_left = Some(left.unsigned.operation_id);
    devices[0].author(
        &world,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        &[],
        encode_canonical_body(&rejoin).unwrap(),
    );
    let listed = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(listed.reduction.space_directory().entries().len(), 1);
    assert!(!listed.reduction.space_directory().has_left(room.0, room.1));
    world.revoke(1, &left);
    let revoked = (world.keys[1].device_id(), world.keys[1].generation());
    let remaining = &mut devices[..1];

    // Both pairs held: the same directory.
    assert_eq!(
        remaining[0].adopt(&world),
        3,
        "the Joined record and the Left pair"
    );
    let both = remaining[0].view(&world);
    assert_eq!(
        both.reduction.space_directory().entries(),
        listed.reduction.space_directory().entries()
    );
    assert!(!both.reduction.space_directory().has_left(room.0, room.1));
    assert_eq!(
        remaining[0].adopt(&world),
        0,
        "nothing of the writer is current any more"
    );

    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[]);
        assert_eq!(
            view.reduction.space_directory().entries(),
            listed.reduction.space_directory().entries()
        );
        assert!(!view.reduction.space_directory().has_left(room.0, room.1));
        assert!(
            view.rotating()
                .unwrap()
                .checkpoint()
                .covered_head(revoked.0, revoked.1)
                .is_none()
        );
        assert!(
            !view
                .reduction
                .accepts_source_operation(left.unsigned.operation_id)
        );
    }
}

/// H22: a revoked writer's record whose copy would tie with another current record of its
/// incarnation at the same signed time is not re-signed (the fold breaks such ties by operation
/// id): the writer stays covered.
#[test]
fn a_record_tied_at_its_signed_time_keeps_its_writer_covered() {
    let room = (
        RoomId::from_bytes([73; 32]),
        RoomOperationId::from_bytes([74; 32]),
    );
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    // Both first operations, so the same signed time; different bodies (the reasons differ), so
    // neither is a copy of the other.
    let left = devices[1].leave(&world, room);
    devices[0].author(
        &world,
        AccountOperationKind::SPACE_DIRECTORY_LEFT,
        &[],
        encode_canonical_body(&SpaceDirectoryLeft {
            version: WireVersion::new(),
            room_id: room.0,
            membership_operation_id: room.1,
            reason: SpaceDirectoryLeftReason::REMOVED,
            ext: Default::default(),
        })
        .unwrap(),
    );
    settle(&world, &mut devices, &[(0, 1)]);
    world.revoke(1, &left);
    let remaining = &mut devices[..1];
    assert_eq!(remaining[0].adopt(&world), 0);
    for _ in 0..2 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[]);
        assert!(view.reduction.space_directory().has_left(room.0, room.1));
        assert!(
            view.rotating()
                .unwrap()
                .checkpoint()
                .covered_head(world.keys[1].device_id(), world.keys[1].generation())
                .is_some()
        );
    }
}

/// H22 B1: a revoked writer's profile edit is never re-signed, so a sibling that was offline
/// while the others rotated still writes an edit naming the original, and that edit stands.
#[test]
fn an_offline_siblings_edit_naming_a_revoked_writers_profile_stands() {
    let mut world = World::new(3);
    let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
    let original = devices[2].edit_profile(&world, "from the old phone");
    settle(&world, &mut devices, &pairs(3));
    world.revoke(2, &original);
    let revoked = (world.keys[2].device_id(), world.keys[2].generation());
    // Device one is away while device zero rotates. The profile edit is not re-signed, so the
    // revoked writer stays covered and its edit stays the head.
    devices[0].rotate(&world);
    assert!(
        devices[0]
            .view(&world)
            .rotating()
            .unwrap()
            .checkpoint()
            .covered_head(revoked.0, revoked.1)
            .is_some()
    );
    assert_eq!(
        devices[1].view(&world).reduction.profile().heads,
        vec![original.unsigned.operation_id]
    );
    let edit = devices[1].edit_profile(&world, "written offline");
    let remaining = &mut devices[..2];
    let view = settle(&world, remaining, &[(0, 1)]);
    assert_eq!(view.profile_name(), "written offline");
    assert!(
        view.reduction
            .accepts_source_operation(edit.unsigned.operation_id),
        "the offline edit naming the original stands"
    );
    // Once superseded, the revoked writer retires.
    remaining[0].rotate(&world);
    let view = settle(&world, remaining, &[(0, 1)]);
    assert!(
        view.rotating()
            .unwrap()
            .checkpoint()
            .covered_head(revoked.0, revoked.1)
            .is_none()
    );
}

/// A rotation keeps a Space a Joined record relisted over its Left record listed: the relisting
/// record stays current with the incarnation's first and last Joined.
#[test]
fn a_rotation_keeps_a_relisted_space_listed() {
    let room = (
        RoomId::from_bytes([71; 32]),
        RoomOperationId::from_bytes([72; 32]),
    );
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[1].join(&world, room);
    let left = devices[1].leave(&world, room);
    settle(&world, &mut devices, &[(0, 1)]);
    let mut rejoin = SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: room.0,
        membership_operation_id: room.1,
        bootstrap: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    rejoin.ext.relists_left = Some(left.unsigned.operation_id);
    devices[0].author(
        &world,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        &[],
        encode_canonical_body(&rejoin).unwrap(),
    );
    let listed = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(listed.reduction.space_directory().entries().len(), 1);
    devices[0].rotate(&world);
    let view = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(
        view.reduction.space_directory().entries().len(),
        1,
        "the relisting Joined record stays current"
    );
}

/// The read-receipt setting the account holds, chosen as every device chooses it (A8,
/// [`hub_core::read_receipts::choose`]).
fn read_receipts_setting(view: &View) -> Option<bool> {
    let choices: Vec<_> = view
        .reduction
        .domain()
        .decoded
        .iter()
        .filter_map(|operation| match operation.body() {
            DecodedDomainBody::ReadReceipts(receipts) => Some(hub_core::read_receipts::Choice {
                revision: receipts.revision(),
                created_at_ms: operation.operation().unsigned.id_body.created_at_ms,
                operation_id: operation.operation().unsigned.operation_id,
                supersedes: receipts
                    .ext
                    .supersedes
                    .as_ref()
                    .map(|replaced| replaced.as_slice().to_vec())
                    .unwrap_or_default(),
                adopts: receipts.ext.adopts,
                enabled: receipts.enabled,
            }),
            _ => None,
        })
        .collect();
    hub_core::read_receipts::choose(&choices)
        .0
        .map(|choice| choice.enabled)
}

/// H22: a revoked device's own feature declaration never pins it, and its read-receipt setting,
/// the account's newest, is re-signed by the sibling before the writer retires, at the original's
/// time and naming the original it adopts: the account keeps the setting.
#[test]
fn a_revoked_devices_declaration_is_dropped_and_its_newest_setting_kept() {
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    let receipts = |enabled| {
        encode_canonical_body(&hub_core::read_receipts::ReadReceipts {
            version: WireVersion::new(),
            enabled,
            ext: Default::default(),
        })
        .unwrap()
    };
    devices[0].author(
        &world,
        AccountOperationKind::READ_RECEIPTS,
        &[],
        receipts(true),
    );
    devices[1].author(
        &world,
        AccountOperationKind::DEVICE_FEATURES,
        &[],
        encode_canonical_body(&hub_core::domain::DeviceFeatures {
            version: WireVersion::new(),
            features: 1,
            ext: Default::default(),
        })
        .unwrap(),
    );
    devices[1].author(
        &world,
        AccountOperationKind::READ_RECEIPTS,
        &[],
        receipts(false),
    );
    let frozen = devices[1].author(
        &world,
        AccountOperationKind::READ_RECEIPTS,
        &[],
        receipts(false),
    );
    let before = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(read_receipts_setting(&before), Some(false));
    world.revoke(1, &frozen);
    let remaining = &mut devices[..1];
    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[]);
        assert_eq!(read_receipts_setting(&view), Some(false));
        assert!(
            view.reduction
                .domain()
                .decoded
                .iter()
                .any(|operation| matches!(
                    operation.body(),
                    DecodedDomainBody::ReadReceipts(receipts)
                        if receipts.ext.adopts == Some(frozen.unsigned.operation_id)
                            && operation.operation().unsigned.id_body.created_at_ms
                                == frozen.unsigned.id_body.created_at_ms
                )),
            "the copy names its original and keeps its time"
        );
        let checkpoint = view.rotating().unwrap().checkpoint();
        assert!(
            checkpoint
                .covered_head(world.keys[1].device_id(), world.keys[1].generation())
                .is_none()
        );
        assert!(
            !view
                .reduction
                .device_features()
                .contains_key(&(world.keys[1].device_id(), world.keys[1].generation()))
        );
    }
}

/// H22 after A8: the setting the retirement keeps is the one the account chose by revision, not
/// the newest by signed time: a revoked device's choice of a higher revision outranks a sibling's
/// older-revision record signed later, and stays the account's setting through rotations.
#[test]
fn a_retired_writers_setting_is_kept_by_the_accounts_choice_not_its_time() {
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    let receipts = |enabled, revision| {
        encode_canonical_body(&hub_core::read_receipts::ReadReceipts {
            version: WireVersion::new(),
            enabled,
            ext: hub_core::read_receipts::ReadReceiptsExt {
                revision: Some(revision),
                ..Default::default()
            },
        })
        .unwrap()
    };
    let frozen = devices[1].author(
        &world,
        AccountOperationKind::READ_RECEIPTS,
        &[],
        receipts(false, 2),
    );
    // Signed later, but of an older revision: the account's choice stays the revoked one's.
    devices[0].edit_profile(&world, "start");
    devices[0].author(
        &world,
        AccountOperationKind::READ_RECEIPTS,
        &[],
        receipts(true, 1),
    );
    let before = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(read_receipts_setting(&before), Some(false));
    world.revoke(1, &frozen);
    let remaining = &mut devices[..1];
    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[]);
        assert_eq!(
            read_receipts_setting(&view),
            Some(false),
            "the account's choice survives the retirement"
        );
        assert!(
            view.rotating()
                .unwrap()
                .checkpoint()
                .covered_head(world.keys[1].device_id(), world.keys[1].generation())
                .is_none()
        );
    }
}

/// The SPACE_DIRECTORY_JOINED body of `room` relisting `left`.
fn relisting_body(room: (RoomId, RoomOperationId), left: &SignedOp) -> Vec<u8> {
    let mut rejoin = SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: room.0,
        membership_operation_id: room.1,
        bootstrap: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    rejoin.ext.relists_left = Some(left.unsigned.operation_id);
    encode_canonical_body(&rejoin).unwrap()
}

/// H22: a pass interrupted after the Left copy: a device holding the original Left record, its
/// copy and the relisting Joined record still lists the Space, the revoked Left record stays
/// current so its writer stays covered, the next pass plans only the Joined copy naming the held
/// Left copy, and then the writer retires with the Space still listed.
#[test]
fn an_interrupted_relisted_left_pair_is_completed_on_the_next_pass() {
    let room = (
        RoomId::from_bytes([75; 32]),
        RoomOperationId::from_bytes([76; 32]),
    );
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[1].join(&world, room);
    let left = devices[1].leave(&world, room);
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0].edit_profile(&world, "zero");
    devices[0].author(
        &world,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        &[],
        relisting_body(room, &left),
    );
    let listed = settle(&world, &mut devices, &[(0, 1)]);
    world.revoke(1, &left);
    let revoked = (world.keys[1].device_id(), world.keys[1].generation());
    let revoked_set = revoked_selectors(&world.governance);
    let remaining = &mut devices[..1];

    // The Joined record copy is first, the Left copy second: stop right after the Left copy.
    assert_eq!(remaining[0].adopt_first(&world, 2), 2);
    let interrupted = remaining[0].view(&world);
    assert_eq!(
        interrupted.reduction.space_directory().entries(),
        listed.reduction.space_directory().entries(),
        "a device holding the Left record, its copy and the relisting record lists the Space"
    );
    assert!(
        !interrupted
            .reduction
            .space_directory()
            .has_left(room.0, room.1)
    );
    let current = rotating_current_set(
        &interrupted.sources,
        &interrupted.reduction.profile().heads,
        None,
        &revoked_set,
    );
    assert!(
        current.contains(&left.unsigned.operation_id),
        "the revoked Left record stays current while no Joined record relists its copy"
    );
    let next = retirement_adoptions(
        &interrupted.sources,
        &interrupted.reduction.profile().heads,
        None,
        &revoked_set,
    );
    assert_eq!(next.len(), 1, "only the Joined copy is planned again");
    assert!(matches!(
        next[0].relists,
        hub_viewbase::checkpoint::AdoptionRelists::Copy(_)
    ));

    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[]);
        assert_eq!(
            view.reduction.space_directory().entries(),
            listed.reduction.space_directory().entries()
        );
        assert!(
            view.rotating()
                .unwrap()
                .checkpoint()
                .covered_head(revoked.0, revoked.1)
                .is_none()
        );
    }
}

/// H22: the revoked writer left and rejoined a Space itself, relisting its own Left record. The
/// pair re-signs both (the relisting record's copy names the Left copy); no verbatim copy of the
/// relisting record is made; the writer retires and the Space stays listed.
#[test]
fn a_revoked_writers_own_relisting_record_is_adopted_with_its_left_record() {
    let room = (
        RoomId::from_bytes([77; 32]),
        RoomOperationId::from_bytes([78; 32]),
    );
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[1].join(&world, room);
    let left = devices[1].leave(&world, room);
    let rejoin = devices[1].author(
        &world,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        &[],
        relisting_body(room, &left),
    );
    devices[0].edit_profile(&world, "zero");
    let listed = settle(&world, &mut devices, &[(0, 1)]);
    assert_eq!(listed.reduction.space_directory().entries().len(), 1);
    world.revoke(1, &rejoin);
    let revoked = (world.keys[1].device_id(), world.keys[1].generation());
    let remaining = &mut devices[..1];
    assert_eq!(
        remaining[0].adopt(&world),
        3,
        "the first Joined record, then the Left and relisting pair"
    );
    assert_eq!(remaining[0].adopt(&world), 0);
    for _ in 0..3 {
        remaining[0].rotate(&world);
        let view = settle(&world, remaining, &[]);
        assert_eq!(
            view.reduction.space_directory().entries(),
            listed.reduction.space_directory().entries()
        );
        assert!(
            view.rotating()
                .unwrap()
                .checkpoint()
                .covered_head(revoked.0, revoked.1)
                .is_none()
        );
    }
}

/// H22: a revoked device's records that reached one sibling but not the rotating one are kept.
/// S joins a Space; only B receives it; S is revoked; A rotates without ever holding S's record,
/// so its checkpoint neither covers nor lists S. Every device applying that checkpoint, B too,
/// keeps S's join, and B's own rotation then folds it and retires S with the Space still listed.
#[test]
fn a_revoked_writers_record_the_rotating_sibling_never_held_is_kept() {
    let room = (
        RoomId::from_bytes([79; 32]),
        RoomOperationId::from_bytes([80; 32]),
    );
    let mut world = World::new(3);
    let mut devices = vec![Device::new(0), Device::new(1), Device::new(2)];
    devices[0].edit_profile(&world, "zero");
    settle(&world, &mut devices, &pairs(3));
    let joined = devices[2].join(&world, room);
    sync(&world, &mut devices, 1, 2);
    world.revoke(2, &joined);
    let revoked = (world.keys[2].device_id(), world.keys[2].generation());
    devices[0].rotate(&world);
    assert!(
        devices[0]
            .view(&world)
            .rotating()
            .unwrap()
            .checkpoint()
            .covered_head(revoked.0, revoked.1)
            .is_none(),
        "the rotating sibling never held the record"
    );
    let remaining = &mut devices[..2];
    sync(&world, remaining, 0, 1);
    let after = remaining[1].view(&world);
    assert_eq!(
        after.reduction.space_directory().entries().len(),
        1,
        "the join stands under a checkpoint that never saw it"
    );
    assert!(
        after
            .reduction
            .accepts_source_operation(joined.unsigned.operation_id)
    );
    let view = settle(&world, remaining, &[(0, 1)]);
    assert_eq!(view.reduction.space_directory().entries().len(), 1);
    for _ in 0..3 {
        remaining[1].rotate(&world);
        let view = settle(&world, remaining, &[(0, 1)]);
        assert_eq!(view.reduction.space_directory().entries().len(), 1);
    }
    let view = remaining[0].view(&world);
    assert!(
        view.rotating()
            .unwrap()
            .checkpoint()
            .covered_head(revoked.0, revoked.1)
            .is_none()
    );
}

/// H22: once the retired entry is gone, a device that was offline the whole time re-injects the
/// revoked writer's original records -- its Left and relisting Joined pair (already re-signed) and
/// a superseded profile edit. They are admitted again as uncovered records but decide nothing: the
/// profile and the directory are unchanged, and the next rotation retires the writer again.
#[test]
fn a_retired_writers_reinjected_records_decide_nothing_and_it_retires_again() {
    let room = (
        RoomId::from_bytes([81; 32]),
        RoomOperationId::from_bytes([82; 32]),
    );
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[1].join(&world, room);
    let left = devices[1].leave(&world, room);
    devices[1].author(
        &world,
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        &[],
        relisting_body(room, &left),
    );
    let old_edit = devices[1].edit_profile(&world, "old");
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0].edit_profile(&world, "new");
    settle(&world, &mut devices, &[(0, 1)]);
    let originals: Vec<SignedOp> = devices[1]
        .history
        .values()
        .filter(|op| op.unsigned.id_body.author_device_id == world.keys[1].device_id())
        .cloned()
        .collect();
    world.revoke(1, &old_edit);
    let revoked = (world.keys[1].device_id(), world.keys[1].generation());
    let remaining = &mut devices[..1];
    for _ in 0..3 {
        remaining[0].rotate(&world);
        settle(&world, remaining, &[]);
    }
    // The fourth rotation is past the refusal window: from here a store that kept every operation
    // (the settle oracle) holds the writer's old records as uncovered ones while this device
    // pruned them, so the two differ in source heads until the records reach both. The projection
    // is compared directly instead.
    remaining[0].rotate(&world);
    remaining[0].maintain(&world);
    let before = remaining[0].view(&world);
    let checkpoint = before.rotating().unwrap().checkpoint();
    assert!(checkpoint.covered_head(revoked.0, revoked.1).is_none());
    assert!(
        checkpoint.retired_head(revoked.0, revoked.1).is_none(),
        "the entry is gone"
    );
    assert!(
        !before
            .reduction
            .accepts_source_operation(left.unsigned.operation_id)
    );

    // The offline device's copies arrive into the current generation.
    let target = remaining[0].target(&world);
    for operation in &originals {
        remaining[0].store(target, operation.clone());
    }
    let readmitted = remaining[0].view(&world);
    assert!(
        readmitted
            .reduction
            .accepts_source_operation(left.unsigned.operation_id),
        "the old records are admitted again as uncovered ones"
    );
    assert_eq!(readmitted.profile_name(), before.profile_name());
    assert_eq!(
        readmitted.reduction.space_directory().entries(),
        before.reduction.space_directory().entries()
    );
    assert!(
        !readmitted
            .reduction
            .space_directory()
            .has_left(room.0, room.1)
    );

    remaining[0].rotate(&world);
    remaining[0].maintain(&world);
    let again = remaining[0].view(&world);
    let checkpoint = again.rotating().unwrap().checkpoint();
    assert!(checkpoint.covered_head(revoked.0, revoked.1).is_none());
    assert!(
        checkpoint.retired_head(revoked.0, revoked.1).is_some(),
        "the next rotation retires the writer again"
    );
    assert!(
        !again
            .reduction
            .accepts_source_operation(left.unsigned.operation_id)
    );
    assert_eq!(again.profile_name(), "new");
    assert_eq!(
        again.reduction.space_directory().entries(),
        before.reduction.space_directory().entries()
    );
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// L17: a device offline while its siblings rotated past its anchor window used to ignore every
/// newer checkpoint until it was paired again. Its reduction anchor now grows with the days since
/// it last raised its anchor, so the newest container applies, and the view matches the active
/// sibling's, without a re-pair. The same container under the bare anchor stays refused.
#[test]
fn a_device_offline_past_the_anchor_window_catches_up_without_pairing_again() {
    let world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    devices[0].edit_profile(&world, "start");
    settle(&world, &mut devices, &[(0, 1)]);
    // The sibling's thousands of rotations while device 1 slept, as one generation jump.
    devices[0]
        .anchor
        .set(3 * hub_core::limits::CORE_GENERATION_WINDOW);
    devices[0].edit_profile(&world, "while away");
    devices[0].rotate(&world);
    let current = devices[0].view(&world);
    let generation = current.rotating().unwrap().core_generation();
    let stale_anchor = devices[1].anchor.get();
    assert!(generation > stale_anchor + hub_core::limits::CORE_GENERATION_WINDOW);
    let container = devices[0].documents[&generation].clone();
    devices[1].documents.insert(generation, container);

    let refused = fold(&world, &devices[1].documents, stale_anchor);
    assert!(
        refused
            .rotating()
            .is_none_or(|applied| applied.core_generation() != generation),
        "the bare anchor still refuses it"
    );
    let anchor = reduction_anchor(stale_anchor, Some(1_000), 1_000 + DAY_MS);
    let caught_up = fold(&world, &devices[1].documents, anchor);
    assert_eq!(
        caught_up.rotating().unwrap().core_generation(),
        generation,
        "a day later the sibling's checkpoint applies"
    );
    assert_eq!(caught_up.profile_name(), current.profile_name());
    assert_eq!(caught_up.profile_name(), "while away");
}

/// L17: the catch-up only widens Rule G. A checkpoint past the window that a revoked device
/// wrote after its freeze point still never applies, however long the device slept.
#[test]
fn a_revoked_siblings_checkpoint_past_the_window_never_applies() {
    let mut world = World::new(2);
    let mut devices = vec![Device::new(0), Device::new(1)];
    let before = devices[0].edit_profile(&world, "start");
    settle(&world, &mut devices, &[(0, 1)]);
    devices[0]
        .anchor
        .set(3 * hub_core::limits::CORE_GENERATION_WINDOW);
    devices[0].edit_profile(&world, "after the freeze");
    let checkpoint = devices[0].rotate(&world);
    let generation = *devices[0].documents.keys().max().unwrap();
    world.revoke(0, &before);
    let container = devices[0].documents[&generation].clone();
    devices[1].documents.insert(generation, container);
    let anchor = reduction_anchor(devices[1].anchor.get(), Some(0), 365 * DAY_MS);
    let view = fold(&world, &devices[1].documents, anchor);
    assert!(
        view.rotating()
            .is_none_or(|applied| applied.operation_id() != checkpoint.unsigned.operation_id),
        "a revoked author's checkpoint never applies"
    );
    assert_eq!(view.profile_name(), "start");
}

/// L17: the reduction anchor grows by whole days only, never without a known raise instant, and
/// never within two windows of the generation ceiling.
#[test]
fn the_reduction_anchor_grows_by_whole_days_and_stays_below_the_ceiling() {
    let per_day = hub_core::limits::CORE_GENERATION_CATCH_UP_PER_DAY;
    assert_eq!(reduction_anchor(7, None, u64::MAX), 7);
    assert_eq!(reduction_anchor(7, Some(1_000), 1_000 + DAY_MS - 1), 7);
    assert_eq!(
        reduction_anchor(7, Some(1_000), 1_000 + DAY_MS),
        7 + per_day
    );
    assert_eq!(
        reduction_anchor(7, Some(5), 0),
        7,
        "a clock step back raises nothing"
    );
    let ceiling = u32::MAX - 2 * hub_core::limits::CORE_GENERATION_WINDOW;
    assert_eq!(reduction_anchor(7, Some(0), u64::MAX), ceiling);
    assert_eq!(reduction_anchor(u32::MAX, Some(0), u64::MAX), u32::MAX);
}
