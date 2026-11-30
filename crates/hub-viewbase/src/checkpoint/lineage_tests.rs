//! Rule G (AP-5): a rotating checkpoint's generation lineage and its anchor window.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    domain::{AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{DocumentId, ManifestId, ScopeId},
    limits::{ACCOUNT_CHECKPOINT_BODY_BYTES, ACCOUNT_CHECKPOINT_COVERED_HEADS},
    wire::{DeviceOperationKind, Ed25519Signature},
};

fn candidate(generation: u32, previous: Option<u8>) -> Candidate {
    Candidate {
        operation_id: OperationId::from_bytes([60; 32]),
        selector: (DeviceId::from_bytes([1; 32]), 1),
        source_seq: 1,
        checkpoint: AccountCheckpoint {
            version: WireVersion::new(),
            previous: previous.map(|marker| OperationId::from_bytes([marker; 32])),
            covered: BoundedVec::new(Vec::new()).unwrap(),
            current_count: 0,
            current_digest: [0; 32],
            ext: Default::default(),
        },
        core_generation: generation,
    }
}

#[test]
fn a_rotation_rests_on_a_held_previous_checkpoint_of_a_lower_generation() {
    let lineage = BTreeMap::from([(OperationId::from_bytes([50; 32]), 3)]);
    assert!(lineage_holds(&candidate(4, Some(50)), &lineage, 1));
    // A sibling that held newer containers it had not applied opens a later generation.
    assert!(lineage_holds(&candidate(6, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(3, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(2, Some(50)), &lineage, 1));
    assert!(!lineage_holds(&candidate(4, Some(77)), &lineage, 1));
    // A restart without a previous checkpoint is legal inside the window.
    assert!(lineage_holds(&candidate(2, None), &lineage, 1));
}

#[test]
fn the_anchor_window_admits_anchor_plus_1024_and_refuses_one_more() {
    assert!(lineage_holds(
        &candidate(3 + 1024, None),
        &BTreeMap::new(),
        3
    ));
    assert!(!lineage_holds(
        &candidate(3 + 1025, None),
        &BTreeMap::new(),
        3
    ));
    assert!(lineage_holds(
        &candidate(u32::MAX, None),
        &BTreeMap::new(),
        u32::MAX
    ));
    assert!(lineage_holds(
        &candidate(u32::MAX, None),
        &BTreeMap::new(),
        u32::MAX - 1
    ));
}

/// A profile operation `index` accepts in a test source: only its id and source sequence matter to
/// checkpoint preparation, and a profile head is never in the rotating current set.
fn profile_operation(account_id: AccountId, index: u16) -> SignedOp {
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: BoundedString::new(format!("device {index}")).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: BoundedBytes::new(encode_canonical_body(&profile).unwrap()).unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: ScopeId::from_bytes([1; 32]),
        document_id: DocumentId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: u64::from(index) + 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let operation_id = derive_operation_id(&id_body).unwrap();
    SignedOp {
        version: WireVersion::new(),
        unsigned: SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([5; 64]),
    }
}

/// Rule H (AP-5): 200 proof-only heads, more than the removed 120-index list cap, are all marked
/// in the bitmap and the rotation still prepares a checkpoint.
#[test]
fn a_checkpoint_with_two_hundred_proof_only_heads_rotates() {
    let account_id = AccountId::from_bytes([9; 32]);
    let manifest_id = ManifestId::from_bytes([8; 32]);
    let sources = (0..200_u16)
        .map(|index| {
            SourceReduction::from_test_evidence(
                account_id,
                DeviceId::from_bytes([u8::try_from(index).unwrap() + 1; 32]),
                manifest_id,
                vec![profile_operation(account_id, index)],
                0,
            )
        })
        .collect::<Vec<_>>();

    let (checkpoint, heads) =
        prepare_rotating_account_checkpoint(None, &sources, &[], &RevokedSelectors::new()).unwrap();
    assert_eq!(checkpoint.covered.as_slice().len(), 200);
    assert_eq!(heads.len(), 200);
    let proof_only = checkpoint
        .ext
        .proof_only
        .expect("every profile head is proof only");
    assert_eq!(
        proof_only
            .indexes(checkpoint.covered.as_slice().len())
            .count(),
        200
    );
    assert_eq!(checkpoint.current_count, 0);
    let bytes = encode_canonical_body(&checkpoint).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountCheckpoint>(&bytes).unwrap(),
        checkpoint
    );
}

/// A revocation frozen at `frozen_seq`, made `order`-th.
fn revocation(frozen_seq: u64, order: usize) -> Revocation {
    Revocation {
        frozen_seq,
        height: u64::try_from(order).unwrap(),
    }
}

/// A test selector's device: `index` in its first two bytes.
fn indexed_device(index: usize) -> DeviceId {
    let mut device = [0_u8; 32];
    device[..2].copy_from_slice(&u16::try_from(index).unwrap().to_be_bytes());
    DeviceId::from_bytes(device)
}

/// An operation `device` (generation one) signed at `source_seq`, carrying `kind` and `body`.
/// Only its author, position, id and payload matter to checkpoint preparation.
fn authored_operation(
    account_id: AccountId,
    device: DeviceId,
    source_seq: u64,
    kind: AccountOperationKind,
    body: Vec<u8>,
) -> SignedOp {
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: kind,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: BoundedBytes::new(body).unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: ScopeId::from_bytes([1; 32]),
        document_id: DocumentId::from_bytes([2; 32]),
        author_device_id: device,
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        source_seq,
        previous_operation_id: (source_seq > 1).then(|| OperationId::from_bytes([6; 32])),
        created_at_ms: source_seq,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let operation_id = derive_operation_id(&id_body).unwrap();
    SignedOp {
        version: WireVersion::new(),
        unsigned: SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([5; 64]),
    }
}

/// A superseded profile edit `device` signed at `source_seq`: never current.
fn profile_edit(account_id: AccountId, device: DeviceId, source_seq: u64) -> SignedOp {
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: source_seq,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: BoundedString::new("edit".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    authored_operation(
        account_id,
        device,
        source_seq,
        AccountOperationKind::PROFILE_SET,
        encode_canonical_body(&profile).unwrap(),
    )
}

fn source(account_id: AccountId, device: DeviceId, operations: Vec<SignedOp>) -> SourceReduction {
    SourceReduction::from_test_evidence(
        account_id,
        device,
        ManifestId::from_bytes([8; 32]),
        operations,
        0,
    )
}

/// An applied rotating checkpoint of generation `core_generation` with operation `operation`,
/// authored by `author`.
fn applied(
    account_id: AccountId,
    operation: &SignedOp,
    checkpoint: AccountCheckpoint,
    core_generation: u32,
) -> AppliedAccountCheckpoint {
    AppliedAccountCheckpoint {
        account_id,
        operation_id: operation.unsigned.operation_id,
        selector: author(operation),
        checkpoint,
        core_generation,
        current: BTreeSet::from([operation.unsigned.operation_id]),
    }
}

/// H22 reproduction: a lifetime of revoked writers must not exhaust the covered-head cap. A
/// checkpoint over 512 revoked selectors and one live writer still prepares; it covers only the
/// live writer and retires the rest.
#[test]
fn a_lifetime_of_revoked_writers_still_prepares_a_checkpoint() {
    let account_id = AccountId::from_bytes([9; 32]);
    let mut sources: Vec<_> = (0..ACCOUNT_CHECKPOINT_COVERED_HEADS)
        .map(|index| {
            let device = indexed_device(index);
            source(
                account_id,
                device,
                vec![profile_edit(account_id, device, 1)],
            )
        })
        .collect();
    let live = DeviceId::from_bytes([0xff; 32]);
    sources.push(source(
        account_id,
        live,
        vec![profile_edit(account_id, live, 1)],
    ));
    let revoked: RevokedSelectors = (0..ACCOUNT_CHECKPOINT_COVERED_HEADS)
        .map(|index| ((indexed_device(index), 1), revocation(1, index)))
        .collect();

    let (checkpoint, heads) = prepare_rotating_account_checkpoint(None, &sources, &[], &revoked)
        .expect("one live writer plus 512 revoked writers must still rotate");
    assert_eq!(
        checkpoint
            .covered
            .as_slice()
            .iter()
            .map(|head| head.device_id)
            .collect::<Vec<_>>(),
        vec![live]
    );
    assert_eq!(heads.len(), 1);
    assert_eq!(checkpoint.retired().len(), ACCOUNT_CHECKPOINT_COVERED_HEADS);
    assert!(encode_canonical_body(&checkpoint).unwrap().len() <= ACCOUNT_CHECKPOINT_BODY_BYTES);

    // Without the revocation evidence nothing may be retired, and 513 selectors do not fit.
    assert!(
        prepare_rotating_account_checkpoint(None, &sources, &[], &RevokedSelectors::new())
            .is_none()
    );
    // A revoked writer whose head is below the sequence a removal froze it at keeps its coverage.
    let mut short = revoked.clone();
    short.insert((indexed_device(0), 1), revocation(2, 0));
    let (partial, _) = prepare_rotating_account_checkpoint(None, &sources, &[], &short).unwrap();
    assert!(partial.covered_head(indexed_device(0), 1).is_some());
    assert!(partial.retired_head(indexed_device(0), 1).is_none());
}

/// H22: the same, under an applied checkpoint that covers 512 selectors, all since revoked. The
/// next checkpoint retires them (Rule M accepts the retirement), except the previous checkpoint's
/// author, whose checkpoint is current one more rotation.
#[test]
fn an_applied_checkpoint_of_512_revoked_writers_is_retired_by_the_next_rotation() {
    let account_id = AccountId::from_bytes([9; 32]);
    let devices: Vec<_> = (0..ACCOUNT_CHECKPOINT_COVERED_HEADS)
        .map(indexed_device)
        .collect();
    let below = AccountCheckpoint {
        version: WireVersion::new(),
        previous: None,
        covered: BoundedVec::new(
            devices
                .iter()
                .map(|device| AccountCheckpointCoveredHead {
                    device_id: *device,
                    device_generation: 1,
                    source_seq: 1,
                    operation_id: profile_edit(account_id, *device, 1).unsigned.operation_id,
                })
                .collect(),
        )
        .unwrap(),
        current_count: 0,
        current_digest: derive_account_checkpoint_current_digest(&BTreeSet::new()),
        ext: Default::default(),
    };
    let below_operation = authored_operation(
        account_id,
        devices[0],
        2,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        encode_canonical_body(&below).unwrap(),
    );
    let applied = applied(account_id, &below_operation, below, 2);
    let mut sources: Vec<_> = devices
        .iter()
        .map(|device| {
            let mut operations = vec![profile_edit(account_id, *device, 1)];
            if *device == devices[0] {
                operations.push(below_operation.clone());
            }
            source(account_id, *device, operations)
        })
        .collect();
    let live = DeviceId::from_bytes([0xff; 32]);
    sources.push(source(
        account_id,
        live,
        vec![profile_edit(account_id, live, 1)],
    ));
    let revoked: RevokedSelectors = devices
        .iter()
        .enumerate()
        .map(|(index, device)| ((*device, 1), revocation(1, index)))
        .collect();

    let (checkpoint, _) =
        prepare_rotating_account_checkpoint(Some(&applied), &sources, &[], &revoked).unwrap();
    assert_eq!(
        checkpoint.covered.as_slice().len(),
        2,
        "the live writer and the author"
    );
    assert!(checkpoint.covered_head(devices[0], 1).is_some());
    assert!(checkpoint.covered_head(live, 1).is_some());
    assert_eq!(
        checkpoint.retired().len(),
        ACCOUNT_CHECKPOINT_COVERED_HEADS - 1
    );
    assert!(covers_at_least(&checkpoint, applied.checkpoint()));
    // Leaving a covered head out without retiring it is still not monotone.
    let mut dropped = checkpoint.clone();
    let mut retired = dropped.retired().to_vec();
    retired.remove(0);
    dropped.ext.retired = Some(BoundedVec::new(retired).unwrap());
    assert!(!covers_at_least(&dropped, applied.checkpoint()));

    // A selector retired below is never covered again (N3).
    let mut covered_again = checkpoint.covered.as_slice().to_vec();
    covered_again.push(checkpoint.retired()[0]);
    covered_again.sort_by_key(|head| (head.device_id, head.device_generation));
    let mut resurrecting = checkpoint.clone();
    resurrecting.covered = BoundedVec::new(covered_again).unwrap();
    resurrecting.ext.retired = None;
    assert!(!covers_at_least(&resurrecting, &checkpoint));
}

/// H22: 2,000 lifetime device generations, each one writing, rotating and being revoked by its
/// successor. Rotation keeps working, the covered set holds only the live writer and the previous
/// checkpoint's author, a retired entry lives through two checkpoints only, and every checkpoint
/// stays within the existing body bound.
#[test]
fn two_thousand_lifetime_generations_keep_rotating_within_the_body_bound() {
    let account_id = AccountId::from_bytes([9; 32]);
    let mut revoked = RevokedSelectors::new();
    // The applied checkpoint, its operation, and the selectors it covers with their operations.
    let mut state: Option<(AppliedAccountCheckpoint, BTreeMap<DeviceId, Vec<SignedOp>>)> = None;
    let mut first_listed = BTreeMap::<DeviceId, usize>::new();
    for round in 0..2_000_usize {
        let live = indexed_device(round);
        let mut held = state
            .as_ref()
            .map(|(_, held)| held.clone())
            .unwrap_or_default();
        held.insert(live, vec![profile_edit(account_id, live, 1)]);
        let sources: Vec<_> = held
            .iter()
            .map(|(device, operations)| source(account_id, *device, operations.clone()))
            .collect();
        let applied_checkpoint = state.as_ref().map(|(applied, _)| applied);
        let (checkpoint, _) =
            prepare_rotating_account_checkpoint(applied_checkpoint, &sources, &[], &revoked)
                .unwrap_or_else(|| panic!("rotation {round} must prepare"));
        assert!(encode_canonical_body(&checkpoint).unwrap().len() <= ACCOUNT_CHECKPOINT_BODY_BYTES);
        assert!(checkpoint.covered.as_slice().len() <= 2, "round {round}");
        assert!(checkpoint.retired().len() <= 2, "round {round}");
        for head in checkpoint.retired() {
            let first = *first_listed.entry(head.device_id).or_insert(round);
            assert!(
                round - first <= 1,
                "a retired entry lives through two checkpoints"
            );
        }
        if let Some(applied) = applied_checkpoint {
            assert!(covers_at_least(&checkpoint, applied.checkpoint()));
        }
        let operation = authored_operation(
            account_id,
            live,
            2,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            encode_canonical_body(&checkpoint).unwrap(),
        );
        // What the next round holds under the new checkpoint: its covered selectors' operations;
        // a retired selector accepts nothing.
        let mut next_held: BTreeMap<_, _> = checkpoint
            .covered
            .as_slice()
            .iter()
            .map(|head| (head.device_id, held[&head.device_id].clone()))
            .collect();
        next_held
            .get_mut(&live)
            .expect("the live writer is covered")
            .push(operation.clone());
        // The successor revokes this generation, frozen at its checkpoint.
        revoked.insert((live, 1), revocation(2, round));
        state = Some((applied(account_id, &operation, checkpoint, 2), next_held));
    }
}

/// H22: a revocation burst past one checkpoint's body. The applied checkpoint covers 300
/// selectors, all since revoked, and 400 more revoked selectors it never covered wrote too.
/// Listing all 699 retirements does not fit the body bound, so the checkpoint lists the 299 Rule M
/// asks for and as many of the others as fit, never failing; the rest wait for a later rotation.
#[test]
fn a_revocation_burst_past_one_body_still_prepares_within_the_bound() {
    let account_id = AccountId::from_bytes([9; 32]);
    let covered: Vec<_> = (0..300).map(indexed_device).collect();
    let fresh: Vec<_> = (1_000..1_400).map(indexed_device).collect();
    let below = AccountCheckpoint {
        version: WireVersion::new(),
        previous: None,
        covered: BoundedVec::new(
            covered
                .iter()
                .map(|device| AccountCheckpointCoveredHead {
                    device_id: *device,
                    device_generation: 1,
                    source_seq: 1,
                    operation_id: profile_edit(account_id, *device, 1).unsigned.operation_id,
                })
                .collect(),
        )
        .unwrap(),
        current_count: 0,
        current_digest: derive_account_checkpoint_current_digest(&BTreeSet::new()),
        ext: Default::default(),
    };
    let below_operation = authored_operation(
        account_id,
        covered[0],
        2,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        encode_canonical_body(&below).unwrap(),
    );
    let applied = applied(account_id, &below_operation, below, 2);
    let mut sources: Vec<_> = covered
        .iter()
        .chain(&fresh)
        .map(|device| {
            let mut operations = vec![profile_edit(account_id, *device, 1)];
            if *device == covered[0] {
                operations.push(below_operation.clone());
            }
            source(account_id, *device, operations)
        })
        .collect();
    let live = DeviceId::from_bytes([0xff; 32]);
    sources.push(source(
        account_id,
        live,
        vec![profile_edit(account_id, live, 1)],
    ));
    let revoked: RevokedSelectors = covered
        .iter()
        .chain(&fresh)
        .enumerate()
        .map(|(index, device)| ((*device, 1), revocation(1, index)))
        .collect();

    let (checkpoint, _) =
        prepare_rotating_account_checkpoint(Some(&applied), &sources, &[], &revoked)
            .expect("a burst never stalls rotation");
    assert!(encode_canonical_body(&checkpoint).unwrap().len() <= ACCOUNT_CHECKPOINT_BODY_BYTES);
    assert!(covers_at_least(&checkpoint, applied.checkpoint()));
    for device in &covered[1..] {
        assert!(checkpoint.retired_head(*device, 1).is_some());
    }
    let listed_fresh = fresh
        .iter()
        .filter(|device| checkpoint.retired_head(**device, 1).is_some())
        .count();
    assert!(
        listed_fresh > 0 && listed_fresh < fresh.len(),
        "{listed_fresh}"
    );
    for device in &fresh {
        assert!(checkpoint.covered_head(*device, 1).is_none());
    }
    // Deterministic: the same sources give the same checkpoint.
    assert_eq!(
        prepare_rotating_account_checkpoint(Some(&applied), &sources, &[], &revoked)
            .unwrap()
            .0,
        checkpoint
    );
}

/// H22: retirements that wait for room are listed oldest revocation first, so none starves. 700
/// revocations do not fit one checkpoint; the next rotation brings 600 later revocations whose
/// selectors sort before the ones still waiting, and still every first-round one is listed by the
/// second checkpoint at the latest.
#[test]
fn waiting_retirements_are_listed_oldest_first_and_never_starve() {
    let account_id = AccountId::from_bytes([9; 32]);
    let live = DeviceId::from_bytes([0xff; 32]);
    let first: Vec<_> = (1_000..1_700).map(indexed_device).collect();
    let later: Vec<_> = (0..600).map(indexed_device).collect();
    // Revoked in reverse selector order, so the oldest are the highest selectors.
    let mut revoked: RevokedSelectors = first
        .iter()
        .rev()
        .enumerate()
        .map(|(order, device)| ((*device, 1), revocation(1, order)))
        .collect();
    let edits = |devices: &[DeviceId]| -> Vec<SourceReduction> {
        devices
            .iter()
            .map(|device| {
                source(
                    account_id,
                    *device,
                    vec![profile_edit(account_id, *device, 1)],
                )
            })
            .collect()
    };
    let mut sources = edits(&first);
    sources.push(source(
        account_id,
        live,
        vec![profile_edit(account_id, live, 1)],
    ));
    let (one, _) = prepare_rotating_account_checkpoint(None, &sources, &[], &revoked).unwrap();
    let waiting: Vec<_> = first
        .iter()
        .filter(|device| one.retired_head(**device, 1).is_none())
        .copied()
        .collect();
    assert!(
        !waiting.is_empty(),
        "700 retirements do not fit one checkpoint"
    );

    // Round two: the listed ones accept nothing any more; the waiting ones and 600 later
    // revocations (lower selectors) compete for room.
    let one_operation = authored_operation(
        account_id,
        live,
        2,
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        encode_canonical_body(&one).unwrap(),
    );
    let applied = applied(account_id, &one_operation, one, 2);
    for (order, device) in later.iter().enumerate() {
        revoked.insert((*device, 1), revocation(1, first.len() + order));
    }
    let mut sources = edits(&waiting);
    sources.extend(edits(&later));
    sources.push(source(
        account_id,
        live,
        vec![profile_edit(account_id, live, 1), one_operation.clone()],
    ));
    let (two, _) =
        prepare_rotating_account_checkpoint(Some(&applied), &sources, &[], &revoked).unwrap();
    assert!(encode_canonical_body(&two).unwrap().len() <= ACCOUNT_CHECKPOINT_BODY_BYTES);
    for device in &waiting {
        assert!(
            two.retired_head(*device, 1).is_some(),
            "a waiting retirement is listed before later ones"
        );
    }
    assert!(
        later
            .iter()
            .any(|device| two.retired_head(*device, 1).is_none()),
        "the later revocations wait in turn"
    );
}
