use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::*,
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scoped_operation::*,
    room_scoped_support::RoomScopedSupportOperation,
    wire::*,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_room::{
    AcceptedRoomAccountAuthority, ScopedSupportSignatureError, verify_scoped_support_signature,
    verify_signed_before_device_removal,
};
use hub_viewbase::validate_complete_governance;
struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}
fn device(seed: u8, generation: u32) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut Entropy(seed)).unwrap()
}
const ROOM: RoomId = RoomId::from_bytes([90; 32]);
struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    operations: Vec<GovernanceEnvelope>,
    historical: DeviceManifest,
    current: DeviceManifest,
    removal: GovernanceOpId,
}
impl Fixture {
    fn new() -> Self {
        Self::removed_at(1)
    }
    /// The account's second device removes the first at `revoked_at_ms` (ADR 0062).
    fn removed_at(revoked_at_ms: u64) -> Self {
        let root=AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap();
        let first = device(5, 1);
        let second = device(6, 1);
        let a = root
            .authorize_device(
                &first,
                IrohEndpointId::from_bytes([1; 32]),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let historical = validate_complete_governance(root.account_id(), std::slice::from_ref(&a))
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let b = root
            .authorize_device(
                &second,
                IrohEndpointId::from_bytes([2; 32]),
                GovernanceRefs::new(vec![a.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let empty = hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[]).unwrap();
        let revoke = root
            .revoke_device_with_lanes(
                first.device_id(),
                1,
                0,
                None,
                empty.root(),
                None,
                GovernanceRefs::new(vec![b.unsigned.governance_op_id]).unwrap(),
                2,
                revoked_at_ms,
            )
            .unwrap();
        let removal = revoke.unsigned.governance_op_id;
        let mut operations = vec![a, b, revoke];
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let current = validate_complete_governance(root.account_id(), &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        Self {
            root,
            first,
            operations,
            historical,
            current,
            removal,
        }
    }
    fn authority(&self, room: RoomId, historical: bool) -> AcceptedRoomAccountAuthority {
        AcceptedRoomAccountAuthority::new(
            room,
            self.root.account_id(),
            ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &self.current,
                &self.operations,
            )
            .unwrap(),
            self.operations.clone(),
            if historical {
                vec![self.historical.clone()]
            } else {
                vec![]
            },
        )
        .unwrap()
    }
    fn operation(&self, key: &DeviceKeyBundle, manifest: ManifestId) -> SignedRoomScopedOperation {
        self.signed(key, manifest, vec![1], 1000)
    }
    /// `key`'s Space-scope operation under `manifest`, signed at `created_at_ms`.
    fn operation_at(
        &self,
        key: &DeviceKeyBundle,
        manifest: ManifestId,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        self.signed(key, manifest, vec![1], created_at_ms)
    }
    fn signed(
        &self,
        key: &DeviceKeyBundle,
        manifest: ManifestId,
        body: Vec<u8>,
        created_at_ms: u64,
    ) -> SignedRoomScopedOperation {
        let scope = RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: ROOM,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        };
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope,
            author_account_id: self.root.account_id(),
            author_device_id: key.device_id(),
            author_device_generation: key.generation(),
            author_manifest_id: manifest,
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(vec![]).unwrap(),
            authority: RoomScopedOperationAuthority {
                space_scope: scope,
                channel_scope: None,
                authorizing_grant: RoomScopedGrantReference {
                    kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                    operation_id: None,
                },
            },
            created_at_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(body).unwrap(),
        };
        key.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
    }
}
fn record(op: &SignedRoomScopedOperation) -> RoomScopedSupportOperation {
    RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: op.unsigned.id_body.scope,
        operation_id: op.unsigned.operation_id,
    }
}

#[test]
fn historical_signature_provenance_survives_revoke_without_current_permission() {
    let f = Fixture::new();
    let authority = f.authority(ROOM, true);
    assert!(
        !authority
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|d| d.device_id == f.first.device_id())
    );
    let historical = f.operation(&f.first, f.historical.manifest_id);
    let proof =
        verify_scoped_support_signature(&record(&historical), &historical, &authority).unwrap();
    assert_eq!(proof.operation(), &historical);
    assert_eq!(proof.account_authority_commitment(), authority.commitment());
    let current = f.operation(&device(6, 1), f.current.manifest_id);
    verify_scoped_support_signature(&record(&current), &current, &authority).unwrap();
}

/// ADR 0062: a removed device's past stays and its future is refused, by the removal's instant
/// in the account's own signed governance; an active device is never refused.
#[test]
fn a_removed_device_signs_its_past_but_never_its_future() {
    let f = Fixture::removed_at(5_000);
    let authority = f.authority(ROOM, true);
    assert_eq!(
        authority.device_removed_at(f.first.device_id(), 1),
        Some(5_000)
    );
    let past = f.operation_at(&f.first, f.historical.manifest_id, 4_999);
    verify_scoped_support_signature(&record(&past), &past, &authority).unwrap();
    verify_signed_before_device_removal(&past, &authority).unwrap();
    for at in [5_000, 9_000] {
        let future = f.operation_at(&f.first, f.historical.manifest_id, at);
        verify_scoped_support_signature(&record(&future), &future, &authority).unwrap();
        assert_eq!(
            verify_signed_before_device_removal(&future, &authority),
            Err(ScopedSupportSignatureError::SignedAfterDeviceRemoval)
        );
    }
    let active = f.operation_at(&device(6, 1), f.current.manifest_id, 9_000);
    verify_signed_before_device_removal(&active, &authority).unwrap();
}

#[test]
fn missing_historical_support_and_absent_generation_are_distinct() {
    let f = Fixture::new();
    let op = f.operation(&f.first, f.historical.manifest_id);
    let missing = f.authority(ROOM, false);
    assert!(
        matches!(verify_scoped_support_signature(&record(&op),&op,&missing),Err(ScopedSupportSignatureError::MissingManifest{manifest_id}) if manifest_id==f.historical.manifest_id)
    );
    let authority = f.authority(ROOM, true);
    for op in [
        f.operation(&device(5, 2), f.historical.manifest_id),
        f.operation(&f.first, f.current.manifest_id),
    ] {
        assert!(matches!(
            verify_scoped_support_signature(&record(&op), &op, &authority),
            Err(ScopedSupportSignatureError::DeviceNotInManifest)
        ));
    }
}

#[test]
fn record_authority_and_signature_substitutions_fail_closed() {
    let f = Fixture::new();
    let authority = f.authority(ROOM, true);
    let op = f.operation(&f.first, f.historical.manifest_id);
    let mut wrong = record(&op);
    wrong.operation_id = RoomOperationId::from_bytes([9; 32]);
    assert!(matches!(
        verify_scoped_support_signature(&wrong, &op, &authority),
        Err(ScopedSupportSignatureError::RecordMismatch)
    ));
    wrong = record(&op);
    wrong.scope.room_id = RoomId::from_bytes([9; 32]);
    assert!(matches!(
        verify_scoped_support_signature(&wrong, &op, &authority),
        Err(ScopedSupportSignatureError::RecordMismatch)
    ));
    let otherroom = f.authority(RoomId::from_bytes([9; 32]), true);
    assert!(matches!(
        verify_scoped_support_signature(&record(&op), &op, &otherroom),
        Err(ScopedSupportSignatureError::AccountAuthorityMismatch)
    ));
    let mut account = op.clone();
    account.unsigned.id_body.author_account_id = AccountId::from_bytes([9; 32]);
    account.unsigned.operation_id =
        derive_room_scoped_operation_id(&account.unsigned.id_body).unwrap();
    let account = f
        .first
        .sign_room_scoped_operation(account.unsigned)
        .unwrap();
    assert!(matches!(
        verify_scoped_support_signature(&record(&account), &account, &authority),
        Err(ScopedSupportSignatureError::AccountAuthorityMismatch)
    ));
    let mut tampered = op;
    tampered.device_signature = Ed25519Signature::from_bytes([9; 64]);
    assert!(matches!(
        verify_scoped_support_signature(&record(&tampered), &tampered, &authority),
        Err(ScopedSupportSignatureError::InvalidSignature)
    ));
}

#[test]
fn forged_historical_manifest_cannot_enter_accepted_authority() {
    let f = Fixture::new();
    let mut forged = f.historical.clone();
    forged.manifest_id = ManifestId::from_bytes([9; 32]);
    assert!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            f.root.account_id(),
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&f.current, &f.operations)
                .unwrap(),
            f.operations.clone(),
            vec![forged]
        )
        .is_err()
    );
}

/// A fix of `fixed`'s past signed by `key` under `manifest`, a governance record with an empty
/// header.
fn device_past_fix(
    f: &Fixture,
    key: &DeviceKeyBundle,
    manifest: ManifestId,
    fixed: &DeviceKeyBundle,
) -> SignedRoomScopedOperation {
    use hub_core::{
        codec::encode_canonical_body,
        room_scoped_control::{RoomDevicePastFixedAction, RoomScopedControlAction},
        room_scoped_governance::{GovernanceHeader, GovernanceRecord},
    };
    let action = RoomDevicePastFixedAction {
        version: WireVersion::new(),
        subject_account_id: f.root.account_id(),
        device_id: fixed.device_id(),
        device_generation: fixed.generation(),
        tops: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    };
    let record = GovernanceRecord {
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        },
        action: RoomScopedControlAction::device_past_fixed(&action).unwrap(),
    };
    f.signed(
        key,
        manifest,
        encode_canonical_body(&record).unwrap(),
        1_000,
    )
}

/// ADR 0062 H1: a fix of a removed device's past passes provenance only when its own author
/// device is not removed, so a removed device never covers another.
#[test]
fn a_removed_device_never_fixes_a_past() {
    let f = Fixture::removed_at(5_000);
    let authority = f.authority(ROOM, true);
    let sibling = device(6, 1);
    let honest = device_past_fix(&f, &sibling, f.current.manifest_id, &f.first);
    hub_room::verify_device_past_fix_provenance(&honest, &authority).unwrap();
    let cover = device_past_fix(&f, &f.first, f.historical.manifest_id, &f.first);
    assert_eq!(
        hub_room::verify_device_past_fix_provenance(&cover, &authority),
        Err(ScopedSupportSignatureError::DevicePastFixByRemovedDevice)
    );
    let active = device_past_fix(&f, &f.first, f.historical.manifest_id, &sibling);
    assert_eq!(
        hub_room::verify_device_past_fix_provenance(&active, &authority),
        Err(ScopedSupportSignatureError::DevicePastFixOfActiveDevice)
    );
}

/// The authority a member held before the account added its second device: the first alone.
fn first_device_authority(f: &Fixture, room: RoomId) -> AcceptedRoomAccountAuthority {
    let first: Vec<GovernanceEnvelope> = f
        .operations
        .iter()
        .filter(|op| op.unsigned.id_body.parents.as_slice().is_empty())
        .cloned()
        .collect();
    AcceptedRoomAccountAuthority::new(
        room,
        f.root.account_id(),
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&f.historical, &first).unwrap(),
        first,
        vec![],
    )
    .unwrap()
}

fn judged(
    op: &SignedRoomScopedOperation,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(), ScopedSupportSignatureError> {
    verify_scoped_support_signature(&record(op), op, authority)?;
    verify_signed_before_device_removal(op, authority)
}

/// #210: a member holding the account's authority from before it added a device and removed
/// the first adopts the relayed current one as an extension: the new device's operations
/// verify, the removed device's past stays valid, its future is refused, and a device never in
/// the chain is refused.
#[test]
fn a_held_authority_adopts_the_accounts_new_device_and_keeps_the_removed_devices_past() {
    let f = Fixture::removed_at(5_000);
    let held = first_device_authority(&f, ROOM);
    let relayed = f.authority(ROOM, false);
    let new_device = f.operation_at(&device(6, 1), f.current.manifest_id, 9_000);
    assert!(matches!(
        judged(&new_device, &held),
        Err(ScopedSupportSignatureError::MissingManifest { .. })
    ));

    let adopted = held.extended_by(&relayed).unwrap();
    assert!(adopted.extends(&held) && adopted.extends(&relayed));
    assert!(relayed.extends(&held) && !held.extends(&relayed));
    assert_eq!(adopted.current_manifest(), &f.current);
    judged(&new_device, &adopted).unwrap();
    let past = f.operation_at(&f.first, f.historical.manifest_id, 4_999);
    judged(&past, &adopted).unwrap();
    let future = f.operation_at(&f.first, f.historical.manifest_id, 5_000);
    assert_eq!(
        judged(&future, &adopted),
        Err(ScopedSupportSignatureError::SignedAfterDeviceRemoval)
    );
    let stranger = f.operation_at(&device(7, 1), f.current.manifest_id, 9_000);
    assert_eq!(
        judged(&stranger, &adopted),
        Err(ScopedSupportSignatureError::DeviceNotInManifest)
    );
}

/// #210: a relayed authority older than the held one -- before the removal -- changes nothing:
/// the removal stays and the removed device's future is still refused.
#[test]
fn an_older_relayed_authority_never_downgrades_the_held_one() {
    let f = Fixture::removed_at(5_000);
    let held = f.authority(ROOM, true);
    let older = first_device_authority(&f, ROOM);
    assert!(!older.extends(&held));
    let kept = held.extended_by(&older).unwrap();
    assert!(kept.extends(&held));
    assert_eq!(kept.device_removed_at(f.first.device_id(), 1), Some(5_000));
    let future = f.operation_at(&f.first, f.historical.manifest_id, 5_000);
    assert_eq!(
        judged(&future, &kept),
        Err(ScopedSupportSignatureError::SignedAfterDeviceRemoval)
    );
}

/// #210: no authority of another account root, or of another room, is ever adopted, and a
/// closure of another root never passes as the account's.
#[test]
fn an_authority_of_another_root_is_never_adopted() {
    let f = Fixture::removed_at(5_000);
    let held = first_device_authority(&f, ROOM);
    let other_root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let genesis = other_root
        .authorize_device(
            &device(6, 1),
            IrohEndpointId::from_bytes([2; 32]),
            GovernanceRefs::new(vec![]).unwrap(),
            0,
        )
        .unwrap();
    let operations = vec![genesis];
    let manifest = validate_complete_governance(other_root.account_id(), &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let commitment =
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &operations).unwrap();
    let other = AcceptedRoomAccountAuthority::new(
        ROOM,
        other_root.account_id(),
        commitment.clone(),
        operations.clone(),
        vec![],
    )
    .unwrap();
    assert!(!other.extends(&held));
    assert_eq!(
        held.extended_by(&other).unwrap_err(),
        hub_room::RoomAccountAuthorityError::AccountMismatch
    );
    assert!(
        AcceptedRoomAccountAuthority::new(
            ROOM,
            f.root.account_id(),
            commitment,
            operations,
            vec![]
        )
        .is_err()
    );
    let elsewhere = f.authority(RoomId::from_bytes([9; 32]), false);
    assert!(!elsewhere.extends(&held));
    assert_eq!(
        held.extended_by(&elsewhere).unwrap_err(),
        hub_room::RoomAccountAuthorityError::AccountMismatch
    );
}

/// Blocker 2, option C: a Space operation naming a manifest below the base checkpoint gets the
/// same verdict from a member that holds only the checkpoint (no such manifest) and from one
/// that still holds the whole history and the manifest: both check the author against the
/// checkpoint's generation table, and the removal instant the checkpoint restates still bounds it.
#[test]
fn a_checkpoint_only_and_a_full_history_holder_agree_on_an_old_space_operation() {
    let f = Fixture::removed_at(5_000);
    let account = f.root.account_id();
    let complete = validate_complete_governance(account, &f.operations).unwrap();
    let parts = hub_viewbase::sign_governance_checkpoint(&f.root, &complete).unwrap();
    let authority = |operations: Vec<GovernanceEnvelope>, historical: Vec<DeviceManifest>| {
        let mut operations = operations;
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let current = validate_complete_governance(account, &operations)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        AcceptedRoomAccountAuthority::new(
            ROOM,
            account,
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&current, &operations)
                .unwrap(),
            operations,
            historical,
        )
        .unwrap()
    };
    let mut full_history = f.operations.clone();
    full_history.extend(parts.iter().cloned());
    let full = authority(full_history, vec![f.historical.clone()]);
    let pruned = authority(parts, vec![]);

    let verdict = |op: &SignedRoomScopedOperation, authority: &AcceptedRoomAccountAuthority| {
        verify_scoped_support_signature(&record(op), op, authority)
            .map(|_| ())
            .and_then(|()| verify_signed_before_device_removal(op, authority))
    };
    let past = f.operation_at(&f.first, f.historical.manifest_id, 4_999);
    let future = f.operation_at(&f.first, f.historical.manifest_id, 6_000);
    let mut forged = past.clone();
    let mut bytes = forged.device_signature.into_bytes();
    bytes[0] ^= 1;
    forged.device_signature = Ed25519Signature::from_bytes(bytes);
    let stranger = f.operation_at(&device(9, 1), f.historical.manifest_id, 4_999);
    assert_eq!(verdict(&past, &full), Ok(()));
    assert_eq!(
        verdict(&future, &full),
        Err(ScopedSupportSignatureError::SignedAfterDeviceRemoval)
    );
    assert_eq!(
        verdict(&forged, &full),
        Err(ScopedSupportSignatureError::InvalidSignature)
    );
    assert_eq!(
        verdict(&stranger, &full),
        Err(ScopedSupportSignatureError::DeviceNotInManifest)
    );
    for op in [&past, &future, &forged] {
        assert_eq!(verdict(op, &pruned), verdict(op, &full));
    }
    // The checkpoint-only holder does not hold that manifest: an author its table lacks may be
    // a device paired after its last refresh, so it waits for the manifest (B1) where the
    // full-history holder, which holds it below the base, refuses the device.
    assert_eq!(
        verdict(&stranger, &pruned),
        Err(ScopedSupportSignatureError::MissingManifest {
            manifest_id: f.historical.manifest_id
        })
    );
    // B1: a device authorized after the reader's base, under a manifest the reader has not
    // refreshed to yet, waits for that manifest instead of being refused for good.
    let newer = ManifestId::from_bytes([7; 32]);
    let paired_later = f.operation_at(&device(12, 1), newer, 4_999);
    for holder in [&full, &pruned] {
        assert_eq!(
            verdict(&paired_later, holder),
            Err(ScopedSupportSignatureError::MissingManifest { manifest_id: newer })
        );
    }
    // MAJOR 5: the removal instants read from the reduction are pinned alike on both holders,
    // the checkpoint restating the covered removal.
    let first = f.first.device_id();
    assert_eq!(full.device_removed_at(first, 1), Some(5_000));
    assert_eq!(pruned.device_removed_at(first, 1), Some(5_000));
    assert_eq!(pruned.device_removed_at(device(6, 1).device_id(), 1), None);
}

/// GOV-03: a second removal of an already removed device, dated before its records, restates
/// the first and never moves the removal's instant back: the records the first left valid stay
/// valid, on a holder that adopts the newer authority and on one that starts from it.
#[test]
fn a_second_removal_dated_earlier_never_reaches_back_over_the_first() {
    let f = Fixture::removed_at(5_000);
    let held = f.authority(ROOM, true);
    let first_removal = f.removal;
    let empty = hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[]).unwrap();
    let again = f
        .root
        .revoke_device_with_lanes(
            f.first.device_id(),
            1,
            0,
            None,
            empty.root(),
            None,
            GovernanceRefs::new(vec![first_removal]).unwrap(),
            3,
            1,
        )
        .unwrap();
    let mut operations = f.operations.clone();
    operations.push(again);
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let current = validate_complete_governance(f.root.account_id(), &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let newer = AcceptedRoomAccountAuthority::new(
        ROOM,
        f.root.account_id(),
        ManifestAuthorityCommitment::from_manifest_and_envelopes(&current, &operations).unwrap(),
        operations,
        vec![f.historical.clone()],
    )
    .unwrap();
    assert_eq!(newer.device_removed_at(f.first.device_id(), 1), Some(5_000));
    let adopted = held.extended_by(&newer).unwrap();
    assert_eq!(
        adopted.device_removed_at(f.first.device_id(), 1),
        Some(5_000)
    );
    let past = f.operation_at(&f.first, f.historical.manifest_id, 4_999);
    judged(&past, &newer).unwrap();
    judged(&past, &adopted).unwrap();
}
