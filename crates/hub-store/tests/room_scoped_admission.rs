//! Durable scoped admission batch (ADR 0055, plan slice S4):
//! `Store::commit_room_scoped_admission` and its read APIs
//! (`room_scoped_heads`, `room_scoped_revision`, `room_scoped_object`,
//! `room_scoped_key_grant`, `room_scoped_admission_operations`).
//!
//! Fixture helpers below are copied, minimally and independently, from
//! `room_scoped_durable_store.rs` (the authorized-account and scoped
//! operation machinery): integration test binaries cannot share modules
//! unless the existing file exposes a common one, and none of these do.

use std::collections::BTreeMap;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned,
    },
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    channel_object::*,
    channel_object_grant::{
        ChannelObjectKeyGrant, ChannelObjectKeyGrantAad, ChannelObjectKeyGrantUnsigned,
    },
    codec::encode_canonical_body,
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
        CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind,
    },
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::*,
    limits::CHANNEL_OBJECT_IDENTITY_BYTES,
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room_operation::RoomOperationKind,
    room_scope::*,
    room_scope_frontier::*,
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, RoomScopedControlAction,
    },
    room_scoped_operation::*,
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    channel_object::{MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES, encrypt_channel_object},
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{
    MAX_ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS, RoomScopedAdmissionBatch, RoomScopedAdmissionError,
    RoomScopedAdmissionItem, RoomScopedAdmissionObject, RoomScopedDurableStoreError, Store,
};
use redb::TableDefinition;

const ROOM: RoomId = RoomId::from_bytes([230; 32]);
const CHANNEL: RoomChannelId = RoomChannelId::from_bytes([231; 32]);
const GRANT: RoomOperationId = RoomOperationId::from_bytes([232; 32]);
const FIRST_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SECOND_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const OPERATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_durable_operations");

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}

fn scope_log_scope(room_id: RoomId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

fn scoped_operation_authority(room_id: RoomId) -> RoomScopedOperationAuthority {
    let scope = scope_log_scope(room_id);
    RoomScopedOperationAuthority {
        space_proof: RoomScopeProofReference {
            scope,
            generation: RoomScopeGenerationIdBody {
                version: WireVersion::new(),
                scope_id: derive_room_scope_id(&scope).unwrap(),
                frontier_commitment: [7; 32],
            },
        },
        channel_proof: None,
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    }
}

fn writer_scope(room_id: RoomId, account_id: AccountId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::WRITER_LANE,
        room_id,
        channel_id: Some(CHANNEL),
        subject_account_id: Some(account_id),
        authority_grant_id: Some(GRANT),
    }
}

fn empty_room_scope_frontier(
    scope_id: RoomScopeId,
) -> (RoomScopeFrontierManifest, Vec<RoomScopeFrontierPage>) {
    build_room_scope_frontier(scope_id, &[]).unwrap()
}

fn genesis_generation_id(scope_id: RoomScopeId) -> RoomScopeGenerationId {
    let (frontier, _) = empty_room_scope_frontier(scope_id);
    derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id: frontier.scope_id,
        frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
    })
    .unwrap()
}

/// One authorized account/device, reused for every scoped operation and
/// channel-object identity this file needs.
struct Account {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    governance: Vec<RootGovernanceEnvelope>,
    manifest: DeviceManifest,
}

impl Account {
    fn new(phrase: &str, device_seed: u8, endpoint_marker: u8) -> Self {
        let root = AccountMnemonic::import(phrase)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = device(device_seed);
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([endpoint_marker; 32]),
                MailboxInboxId::from_bytes([endpoint_marker; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance = vec![authorize];
        let manifest = hub_viewbase::validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        Self {
            root,
            device,
            governance,
            manifest,
        }
    }

    fn authority(&self, room_id: RoomId) -> AcceptedRoomAccountAuthority {
        AcceptedRoomAccountAuthority::new(
            room_id,
            self.root.account_id(),
            ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &self.manifest,
                &self.governance,
            )
            .unwrap(),
            self.governance.clone(),
            Vec::new(),
        )
        .unwrap()
    }

    fn message(
        &self,
        room_id: RoomId,
        seq: u64,
        previous: Option<RoomOperationId>,
        causal_parents: Vec<RoomOperationId>,
        marker: u8,
    ) -> SignedRoomScopedOperation {
        let body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: scope_log_scope(room_id),
            author_account_id: self.root.account_id(),
            author_device_id: self.device.device_id(),
            author_device_generation: self.device.generation(),
            author_manifest_id: self.manifest.manifest_id,
            author_seq: seq,
            previous_operation_id: previous,
            causal_parents: BoundedVec::new(causal_parents).unwrap(),
            authority: scoped_operation_authority(room_id),
            created_at_ms: seq * 10 + u64::from(marker) + 1,
            operation_kind: RoomOperationKind::MESSAGE,
            operation_body: BoundedBytes::new(vec![marker; 8]).unwrap(),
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

/// A real, self-committing channel object (an ATTACHMENT-kind object on
/// `account`'s own writer lane), built through `hub-crypto`'s own encryption
/// path so its commitment's ciphertext hash/length are genuinely correct.
fn channel_object(
    account: &Account,
    nonce: u8,
    seed: u8,
) -> hub_crypto::channel_object::EncryptedChannelObject {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(ROOM, account.root.account_id()),
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: account.root.account_id(),
        author_device_id: account.device.device_id(),
        author_device_generation: account.device.generation(),
        object_nonce: [nonce; 32],
        message: None,
    };
    encrypt_channel_object(&identity, b"hello scoped world", &mut Entropy(seed)).unwrap()
}

/// A structurally valid, shape-only detached key grant (no HPKE sealing or
/// signature is performed): this store's admission batch checks shape and
/// referential integrity, never cryptographic authenticity (M05/M10).
fn key_grant(
    commitment: &ChannelObjectCommitment,
    account: &Account,
    sequence: u64,
    marker: u8,
) -> ChannelObjectKeyGrant {
    let aad = ChannelObjectKeyGrantAad {
        version: WireVersion::new(),
        object_commitment_digest: derive_channel_object_commitment_digest(commitment).unwrap(),
        origin_publication_operation_id: RoomOperationId::from_bytes([marker; 32]),
        reference_publication_operation_id: RoomOperationId::from_bytes([marker; 32]),
        grantor_account_id: account.root.account_id(),
        grantor_device_id: account.device.device_id(),
        grantor_device_generation: account.device.generation(),
        grantor_manifest_id: account.manifest.manifest_id,
        target_account_id: account.root.account_id(),
        target_device_id: account.device.device_id(),
        target_device_generation: account.device.generation(),
        target_manifest_id: account.manifest.manifest_id,
        target_encryption_key_id: EncryptionKeyId::from_bytes([marker; 32]),
        recipient_access_grant_operation_id: RoomOperationId::from_bytes([marker; 32]),
        grant_sequence: sequence,
    };
    ChannelObjectKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelObjectKeyGrantUnsigned {
            version: WireVersion::new(),
            aad,
            hpke_enc: HpkeEncapsulation::from_bytes([marker; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([marker; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    }
}

fn batch(
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedAdmissionObject>,
    key_grants: Vec<ChannelObjectKeyGrant>,
) -> RoomScopedAdmissionBatch {
    RoomScopedAdmissionBatch {
        room_id,
        operations: BoundedVec::new(operations).unwrap(),
        objects: BoundedVec::new(objects).unwrap(),
        key_grants: BoundedVec::new(key_grants).unwrap(),
    }
}

/// A `CHANNEL_AUTHORITY` scope for `channel_id`, the shape
/// [`channel_operation_authority`]'s own `channel_proof` binds against.
fn channel_authority_scope(room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id,
        channel_id: Some(channel_id),
        subject_account_id: None,
        authority_grant_id: None,
    }
}

/// Authority for one operation in `channel_id`'s `CHANNEL_AUTHORITY` scope:
/// a `channel_proof` naming that exact scope, required for
/// `decode_room_scoped_control_action` to accept a `CHANNEL_KEY_EPOCH`
/// announcement there (it otherwise rejects the action as out of scope).
fn channel_operation_authority(
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> RoomScopedOperationAuthority {
    let channel_scope = channel_authority_scope(room_id, channel_id);
    RoomScopedOperationAuthority {
        space_proof: scoped_operation_authority(room_id).space_proof,
        channel_proof: Some(RoomScopeProofReference {
            scope: channel_scope,
            generation: RoomScopeGenerationIdBody {
                version: WireVersion::new(),
                scope_id: derive_room_scope_id(&channel_scope).unwrap(),
                frontier_commitment: [7; 32],
            },
        }),
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    }
}

/// A shape-valid `ChannelKeyEpochIdBody` naming `account` as issuer.
fn channel_key_epoch_body(
    account: &Account,
    room_id: RoomId,
    channel_id: RoomChannelId,
    epoch: u32,
    nonce_marker: u8,
) -> ChannelKeyEpochIdBody {
    ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id,
        channel_id,
        epoch,
        issuer_account_id: account.root.account_id(),
        issuer_device_id: account.device.device_id(),
        issuer_device_generation: account.device.generation(),
        nonce: [nonce_marker; 32],
    }
}

/// A real, signed `GOVERNANCE`-kind `CHANNEL_KEY_EPOCH` announcement
/// operation in `channel_id`'s `CHANNEL_AUTHORITY` scope, `reason: INITIAL`
/// (no previous epoch named) -- the only reason/previous pairing this file's
/// tests need; hub-store's admission never itself interprets `reason` or
/// walks a channel's epoch history, so a real rotation chain is `hub_room`
/// reducer territory, not this store layer's.
fn channel_key_epoch_operation(
    account: &Account,
    room_id: RoomId,
    channel_id: RoomChannelId,
    epoch_body: ChannelKeyEpochIdBody,
    seq: u64,
    previous: Option<RoomOperationId>,
    marker: u8,
) -> SignedRoomScopedOperation {
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: epoch_body,
        reason: ChannelKeyEpochReasonKind::INITIAL,
        previous_epoch_id: None,
    };
    let wrapper = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
    let body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope: channel_authority_scope(room_id, channel_id),
        author_account_id: account.root.account_id(),
        author_device_id: account.device.device_id(),
        author_device_generation: account.device.generation(),
        author_manifest_id: account.manifest.manifest_id,
        author_seq: seq,
        previous_operation_id: previous,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        authority: channel_operation_authority(room_id, channel_id),
        created_at_ms: seq * 10 + u64::from(marker) + 1,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(encode_canonical_body(&wrapper).unwrap()).unwrap(),
    };
    account
        .device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
}

/// A structurally valid, shape-only detached epoch key grant (no HPKE
/// sealing or signature is performed, exactly like [`key_grant`] above):
/// this store's admission checks shape and referential integrity, never
/// cryptographic authenticity.
fn epoch_key_grant(
    epoch_id: ChannelKeyEpochId,
    grantor: &Account,
    target_device_id: DeviceId,
    sequence: u64,
    marker: u8,
) -> ChannelEpochKeyGrant {
    let aad = ChannelEpochKeyGrantAad {
        version: WireVersion::new(),
        epoch_id,
        grantor_account_id: grantor.root.account_id(),
        grantor_device_id: grantor.device.device_id(),
        grantor_device_generation: grantor.device.generation(),
        grantor_manifest_id: grantor.manifest.manifest_id,
        target_account_id: AccountId::from_bytes([marker; 32]),
        target_device_id,
        target_device_generation: 1,
        target_manifest_id: ManifestId::from_bytes([marker; 32]),
        target_encryption_key_id: EncryptionKeyId::from_bytes([marker; 32]),
        recipient_access_grant_operation_id: RoomOperationId::from_bytes([marker; 32]),
        grant_sequence: sequence,
    };
    ChannelEpochKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelEpochKeyGrantUnsigned {
            version: WireVersion::new(),
            aad,
            hpke_enc: HpkeEncapsulation::from_bytes([marker; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([marker; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    }
}

/// Like [`batch`], but for
/// `Store::commit_room_scoped_admission_with_epoch_key_grants`: that method
/// takes the epoch key grant list as a separate parameter rather than a
/// batch field (see `room_scoped_admission`'s module doc comment for why),
/// so this is a second, additive fixture rather than a change to `batch`'s
/// own signature.
fn batch_with_epoch_grants(
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
) -> RoomScopedAdmissionBatch {
    batch(room_id, operations, Vec::new(), Vec::new())
}

/// Bounds `items` for
/// `Store::commit_room_scoped_admission_with_epoch_key_grants`'s own
/// epoch-key-grant parameter, named explicitly rather than inferred at each
/// call site.
fn epoch_grants(
    items: Vec<ChannelEpochKeyGrant>,
) -> BoundedVec<ChannelEpochKeyGrant, MAX_ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS> {
    BoundedVec::new(items).unwrap()
}

fn poke_operation_row(
    dir: &std::path::Path,
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
    bytes: &[u8],
) {
    let mut key = Vec::with_capacity(64);
    key.extend_from_slice(scope_id.as_bytes());
    key.extend_from_slice(operation_id.as_bytes());
    let database = redb::Database::open(dir.join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(OPERATIONS)
        .unwrap()
        .insert(key.as_slice(), bytes)
        .unwrap();
    write.commit().unwrap();
}

#[test]
fn admission_commits_operations_heads_objects_grants_and_revision_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 1, 1);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);

    let op1 = account.message(ROOM, 1, None, Vec::new(), 10);
    let op2 = account.message(ROOM, 2, Some(op1.unsigned.operation_id), Vec::new(), 11);

    let encrypted = channel_object(&account, 40, 40);
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment.clone(),
        ciphertext: encrypted.ciphertext.clone(),
    };
    let grant = key_grant(&encrypted.commitment, &account, 1, 50);

    let b = batch(
        ROOM,
        vec![op1.clone(), op2.clone()],
        vec![object.clone()],
        vec![grant.clone()],
    );
    let outcome = store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();

    assert_eq!(outcome.revision, 1);
    assert_eq!(
        outcome.operations,
        vec![
            RoomScopedAdmissionItem::Inserted,
            RoomScopedAdmissionItem::Inserted
        ]
    );
    assert_eq!(outcome.objects, vec![RoomScopedAdmissionItem::Inserted]);
    assert_eq!(outcome.key_grants, vec![RoomScopedAdmissionItem::Inserted]);

    let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
    assert_eq!(outcome.heads.len(), 1);
    assert_eq!(outcome.heads[0].scope_id, scope_id);
    assert_eq!(outcome.heads[0].heads, vec![op2.unsigned.operation_id]);

    let generation_id = outcome.heads[0].generation_id;
    assert_eq!(
        store.room_scoped_heads(scope_id, generation_id).unwrap(),
        vec![op2.unsigned.operation_id]
    );
    assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 1);

    let object_id = derive_channel_object_commitment_digest(&encrypted.commitment).unwrap();
    assert_eq!(store.room_scoped_object(object_id).unwrap(), Some(object));
    assert_eq!(
        store
            .room_scoped_key_grant(object_id, account.device.device_id())
            .unwrap(),
        Some(grant)
    );

    let mut expected_ops = vec![op1, op2];
    expected_ops.sort_by_key(|operation| operation.unsigned.operation_id);
    assert_eq!(
        store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap(),
        expected_ops
    );
}

#[test]
fn admission_is_idempotent_for_identical_batch() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 2, 2);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let operation = account.message(ROOM, 1, None, Vec::new(), 20);
    let b = batch(ROOM, vec![operation], Vec::new(), Vec::new());

    let first = store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.operations, vec![RoomScopedAdmissionItem::Inserted]);

    let second = store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();
    assert_eq!(
        second.revision, 1,
        "nothing changed on the replay, so the revision must not bump again"
    );
    assert_eq!(
        second.operations,
        vec![RoomScopedAdmissionItem::AlreadyPresent]
    );
    assert_eq!(second.heads, first.heads);
}

#[test]
fn admission_rejects_conflicting_operation_copy() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::new(FIRST_MNEMONIC, 3, 3);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let operation = account.message(ROOM, 1, None, Vec::new(), 30);
    let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();

    let store = Store::open(Some(dir.path())).unwrap();
    let b = batch(ROOM, vec![operation.clone()], Vec::new(), Vec::new());
    store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();
    drop(store);

    let mut tampered = operation.clone();
    tampered.device_signature = Ed25519Signature::from_bytes([9; 64]);
    let tampered_bytes = encode_canonical_body(&tampered).unwrap();
    poke_operation_row(
        dir.path(),
        scope_id,
        operation.unsigned.operation_id,
        &tampered_bytes,
    );

    let store = Store::open(Some(dir.path())).unwrap();
    let result = store.commit_room_scoped_admission(&b, &authorities, 64);
    assert!(matches!(
        result,
        Err(RoomScopedAdmissionError::Durable(
            RoomScopedDurableStoreError::OperationConflict { .. }
        ))
    ));
    // Nothing was overwritten by the rejected batch: the tampered (but
    // still canonical) row is still exactly what reads back.
    assert_eq!(
        store
            .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
            .unwrap(),
        Some(tampered)
    );
}

#[test]
fn admission_rolls_back_on_mid_batch_failure() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::new(FIRST_MNEMONIC, 4, 4);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let op1 = account.message(ROOM, 1, None, Vec::new(), 40);
    let op2 = account.message(ROOM, 2, Some(op1.unsigned.operation_id), Vec::new(), 41);
    let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();

    // Open once so schema initialization runs, then close before poking the
    // raw file directly (redb does not support two live handles on one
    // file).
    drop(Store::open(Some(dir.path())).unwrap());

    let mut tampered_op2 = op2.clone();
    tampered_op2.device_signature = Ed25519Signature::from_bytes([9; 64]);
    let tampered_bytes = encode_canonical_body(&tampered_op2).unwrap();
    poke_operation_row(
        dir.path(),
        scope_id,
        op2.unsigned.operation_id,
        &tampered_bytes,
    );

    let store = Store::open(Some(dir.path())).unwrap();
    let b = batch(ROOM, vec![op1.clone(), op2.clone()], Vec::new(), Vec::new());
    let result = store.commit_room_scoped_admission(&b, &authorities, 64);
    assert!(matches!(
        result,
        Err(RoomScopedAdmissionError::Durable(
            RoomScopedDurableStoreError::OperationConflict { .. }
        ))
    ));

    assert_eq!(
        store
            .room_scoped_durable_operation(scope_id, op1.unsigned.operation_id)
            .unwrap(),
        None,
        "op1's insert must roll back with the rest of the failed batch"
    );
    let generation_id = genesis_generation_id(scope_id);
    assert_eq!(
        store.room_scoped_heads(scope_id, generation_id).unwrap(),
        Vec::new()
    );
    assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 0);
}

#[test]
fn admission_heads_follow_causal_parents() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account_a = Account::new(FIRST_MNEMONIC, 5, 5);
    let account_b = Account::new(SECOND_MNEMONIC, 6, 6);
    let authorities = BTreeMap::from([
        (
            (ROOM, account_a.root.account_id()),
            account_a.authority(ROOM),
        ),
        (
            (ROOM, account_b.root.account_id()),
            account_b.authority(ROOM),
        ),
    ]);

    let op1 = account_a.message(ROOM, 1, None, Vec::new(), 50);
    let op2a = account_a.message(ROOM, 2, Some(op1.unsigned.operation_id), Vec::new(), 51);
    let op2b = account_b.message(ROOM, 1, None, vec![op1.unsigned.operation_id], 52);

    let b = batch(
        ROOM,
        vec![op1, op2a.clone(), op2b.clone()],
        Vec::new(),
        Vec::new(),
    );
    let outcome = store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();

    let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
    let mut expected_heads = vec![op2a.unsigned.operation_id, op2b.unsigned.operation_id];
    expected_heads.sort_unstable();

    assert_eq!(outcome.heads.len(), 1);
    assert_eq!(outcome.heads[0].scope_id, scope_id);
    assert_eq!(outcome.heads[0].heads, expected_heads);
    assert_eq!(
        store
            .room_scoped_heads(scope_id, outcome.heads[0].generation_id)
            .unwrap(),
        expected_heads
    );
}

#[test]
fn admission_rejects_key_grant_for_unknown_object() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 7, 7);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);

    let encrypted = channel_object(&account, 60, 60);
    let object_id = derive_channel_object_commitment_digest(&encrypted.commitment).unwrap();
    let grant = key_grant(&encrypted.commitment, &account, 1, 61);

    let b = batch(ROOM, Vec::new(), Vec::new(), vec![grant]);
    let result = store.commit_room_scoped_admission(&b, &authorities, 64);
    assert!(matches!(
        result,
        Err(RoomScopedAdmissionError::UnknownObject { object_id: actual }) if actual == object_id
    ));
    assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 0);
}

#[test]
fn admission_rejects_oversized_or_mismatched_object() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 8, 8);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let encrypted = channel_object(&account, 70, 70);

    // Length mismatch: the ciphertext no longer matches the commitment's
    // own recorded `ciphertext_bytes`.
    let mut short = encrypted.ciphertext.clone();
    short.pop();
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment.clone(),
        ciphertext: short,
    };
    let b = batch(ROOM, Vec::new(), vec![object], Vec::new());
    assert!(matches!(
        store.commit_room_scoped_admission(&b, &authorities, 64),
        Err(RoomScopedAdmissionError::ObjectCiphertextLengthMismatch)
    ));

    // Hash mismatch: same length, one flipped byte.
    let mut wrong = encrypted.ciphertext.clone();
    let last = wrong.len() - 1;
    wrong[last] ^= 0xFF;
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment.clone(),
        ciphertext: wrong,
    };
    let b = batch(ROOM, Vec::new(), vec![object], Vec::new());
    assert!(matches!(
        store.commit_room_scoped_admission(&b, &authorities, 64),
        Err(RoomScopedAdmissionError::ObjectCiphertextHashMismatch)
    ));

    // Oversized: a hand-built, internally consistent commitment/ciphertext
    // pair (shape-valid, hash and length both genuinely match) that still
    // exceeds this store's inline ciphertext cap -- larger than anything
    // `hub_crypto::channel_object::encrypt_channel_object` could ever
    // legitimately produce.
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(ROOM, account.root.account_id()),
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: account.root.account_id(),
        author_device_id: account.device.device_id(),
        author_device_generation: account.device.generation(),
        object_nonce: [80; 32],
        message: None,
    };
    let content_id = derive_channel_object_id(&identity).unwrap();
    let oversized_len = MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES
        + CHANNEL_OBJECT_IDENTITY_BYTES
        + CONTENT_CONTAINER_PREFIX_BYTES
        + CONTENT_AEAD_TAG_BYTES
        + 1;
    let oversized_ciphertext = vec![9_u8; oversized_len];
    let ciphertext_blob_hash =
        CiphertextBlobHash::from_bytes(*blake3::hash(&oversized_ciphertext).as_bytes());
    let commitment = ChannelObjectCommitment {
        version: WireVersion::new(),
        identity,
        binding: ContentDescriptorBinding {
            version: WireVersion::new(),
            content_id,
            content_kind: ContentKind::FILE,
            container_version: CONTENT_CONTAINER_VERSION,
            cipher_suite: CONTENT_CIPHER_SUITE,
            key_wrap_suite: KeyWrapSuite::new(),
            revision: 1,
            ciphertext_blob_hash,
            ciphertext_bytes: oversized_ciphertext.len() as u64,
            expires_at_ms: None,
        },
    };
    commitment.validate_shape().unwrap();
    let object = RoomScopedAdmissionObject {
        commitment,
        ciphertext: oversized_ciphertext,
    };
    let b = batch(ROOM, Vec::new(), vec![object], Vec::new());
    assert!(matches!(
        store.commit_room_scoped_admission(&b, &authorities, 64),
        Err(RoomScopedAdmissionError::Limit(_))
    ));
}

#[test]
fn key_grant_sequence_tracks_the_high_water_mark() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 10, 10);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);

    assert_eq!(
        store
            .room_scoped_key_grant_sequence(account.device.device_id(), account.device.device_id())
            .unwrap(),
        None,
        "no grant has ever been admitted for this grantor/target pair yet"
    );

    let encrypted = channel_object(&account, 95, 96);
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment.clone(),
        ciphertext: encrypted.ciphertext.clone(),
    };
    let grant = key_grant(&encrypted.commitment, &account, 5, 97);
    let b = batch(ROOM, Vec::new(), vec![object], vec![grant]);
    store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();

    assert_eq!(
        store
            .room_scoped_key_grant_sequence(account.device.device_id(), account.device.device_id())
            .unwrap(),
        Some(5)
    );
}

#[test]
fn admission_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::new(FIRST_MNEMONIC, 9, 9);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let operation = account.message(ROOM, 1, None, Vec::new(), 90);
    let encrypted = channel_object(&account, 91, 92);
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment.clone(),
        ciphertext: encrypted.ciphertext.clone(),
    };
    let grant = key_grant(&encrypted.commitment, &account, 1, 93);
    let object_id = derive_channel_object_commitment_digest(&encrypted.commitment).unwrap();
    let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();

    let outcome = {
        let store = Store::open(Some(dir.path())).unwrap();
        let b = batch(
            ROOM,
            vec![operation.clone()],
            vec![object.clone()],
            vec![grant.clone()],
        );
        store
            .commit_room_scoped_admission(&b, &authorities, 64)
            .unwrap()
    };

    let reopened = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        reopened.schema_version().unwrap(),
        hub_store::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        reopened
            .room_scoped_heads(scope_id, outcome.heads[0].generation_id)
            .unwrap(),
        vec![operation.unsigned.operation_id]
    );
    assert_eq!(
        reopened.room_scoped_revision(ROOM).unwrap(),
        outcome.revision
    );
    assert_eq!(
        reopened.room_scoped_object(object_id).unwrap(),
        Some(object)
    );
    assert_eq!(
        reopened
            .room_scoped_key_grant(object_id, account.device.device_id())
            .unwrap(),
        Some(grant)
    );
}

/// Builds one more `MESSAGE`-kind operation exactly like `Account::message`,
/// except in an explicit `scope` rather than always `scope_log_scope`: the
/// store's own admission commit verifies signature and historical-manifest
/// provenance only (`room_scoped_durable::verify_and_stage_operation_row`),
/// never that an operation's kind matches its scope's kind -- that pairing
/// is `hub_room`'s own S3 reducer concern, not this store layer's -- so this
/// is enough to register a `CHANNEL_AUTHORITY` scope for the known-scopes
/// test below without needing a real channel-authority action shape.
fn operation_in_scope(
    account: &Account,
    room_id: RoomId,
    scope: RoomScopeIdBody,
    seq: u64,
    marker: u8,
) -> SignedRoomScopedOperation {
    let body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope,
        author_account_id: account.root.account_id(),
        author_device_id: account.device.device_id(),
        author_device_generation: account.device.generation(),
        author_manifest_id: account.manifest.manifest_id,
        author_seq: seq,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        authority: scoped_operation_authority(room_id),
        created_at_ms: seq * 10 + u64::from(marker) + 1,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(vec![marker; 8]).unwrap(),
    };
    account
        .device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
}

#[test]
fn known_rooms_and_scopes_follow_admissions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 11, 11);
    let other_room = RoomId::from_bytes([233; 32]);

    assert_eq!(
        store.room_scoped_known_rooms().unwrap(),
        Vec::new(),
        "a fresh store knows no rooms yet"
    );
    assert_eq!(store.room_scoped_known_scopes(ROOM).unwrap(), Vec::new());

    let authorities = BTreeMap::from([
        ((ROOM, account.root.account_id()), account.authority(ROOM)),
        (
            (other_room, account.root.account_id()),
            account.authority(other_room),
        ),
    ]);

    let space_scope = scope_log_scope(ROOM);
    let channel_scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id: ROOM,
        channel_id: Some(CHANNEL),
        subject_account_id: None,
        authority_grant_id: None,
    };
    let space_op = account.message(ROOM, 1, None, Vec::new(), 100);
    let channel_op = operation_in_scope(&account, ROOM, channel_scope, 1, 101);
    let b = batch(ROOM, vec![space_op, channel_op], Vec::new(), Vec::new());
    store
        .commit_room_scoped_admission(&b, &authorities, 64)
        .unwrap();

    // A second room registers only its own space-governance scope.
    let other_space_op = account.message(other_room, 1, None, Vec::new(), 102);
    let other_batch = batch(other_room, vec![other_space_op], Vec::new(), Vec::new());
    store
        .commit_room_scoped_admission(&other_batch, &authorities, 64)
        .unwrap();

    let mut rooms = store.room_scoped_known_rooms().unwrap();
    rooms.sort_unstable();
    let mut expected_rooms = vec![ROOM, other_room];
    expected_rooms.sort_unstable();
    assert_eq!(rooms, expected_rooms);

    let mut scopes = store.room_scoped_known_scopes(ROOM).unwrap();
    scopes.sort_by_key(|scope| derive_room_scope_id(scope).unwrap());
    let mut expected_scopes = vec![space_scope, channel_scope];
    expected_scopes.sort_by_key(|scope| derive_room_scope_id(scope).unwrap());
    assert_eq!(scopes, expected_scopes);

    assert_eq!(
        store.room_scoped_known_scopes(other_room).unwrap(),
        vec![scope_log_scope(other_room)]
    );
}

#[test]
fn admission_commits_epoch_key_grants_with_their_announcement() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 20, 20);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);

    let epoch_body = channel_key_epoch_body(&account, ROOM, CHANNEL, 1, 150);
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
    let announcement =
        channel_key_epoch_operation(&account, ROOM, CHANNEL, epoch_body, 1, None, 151);
    let grant = epoch_key_grant(epoch_id, &account, account.device.device_id(), 1, 152);
    let b = batch_with_epoch_grants(ROOM, vec![announcement]);

    let outcome = store
        .commit_room_scoped_admission_with_epoch_key_grants(
            &b,
            &epoch_grants(vec![grant.clone()]),
            &authorities,
            64,
        )
        .unwrap();

    assert_eq!(outcome.operations, vec![RoomScopedAdmissionItem::Inserted]);
    assert_eq!(
        outcome.epoch_key_grants,
        vec![RoomScopedAdmissionItem::Inserted]
    );
    assert_eq!(outcome.revision, 1);
    assert_eq!(
        store
            .room_scoped_channel_epoch_grant(epoch_id, account.device.device_id())
            .unwrap(),
        Some(grant.clone())
    );

    // Idempotent replay of the exact same call inserts nothing new and does
    // not bump the revision again.
    let second = store
        .commit_room_scoped_admission_with_epoch_key_grants(
            &b,
            &epoch_grants(vec![grant]),
            &authorities,
            64,
        )
        .unwrap();
    assert_eq!(
        second.operations,
        vec![RoomScopedAdmissionItem::AlreadyPresent]
    );
    assert_eq!(
        second.epoch_key_grants,
        vec![RoomScopedAdmissionItem::AlreadyPresent]
    );
    assert_eq!(second.revision, 1);
}

#[test]
fn admission_rejects_epoch_grant_without_its_announcement() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 21, 21);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);

    let epoch_body = channel_key_epoch_body(&account, ROOM, CHANNEL, 1, 160);
    let epoch_id = derive_channel_key_epoch_id(&epoch_body).unwrap();
    let grant = epoch_key_grant(epoch_id, &account, account.device.device_id(), 1, 161);
    let b = batch_with_epoch_grants(ROOM, Vec::new());

    let result = store.commit_room_scoped_admission_with_epoch_key_grants(
        &b,
        &epoch_grants(vec![grant]),
        &authorities,
        64,
    );
    assert!(matches!(
        result,
        Err(RoomScopedAdmissionError::UnknownChannelKeyEpoch { epoch_id: actual })
            if actual == epoch_id
    ));
    assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 0);
    assert_eq!(
        store
            .room_scoped_channel_epoch_grant(epoch_id, account.device.device_id())
            .unwrap(),
        None
    );
}

#[test]
fn admission_rejects_non_increasing_epoch_grant_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 22, 22);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);

    let epoch1_body = channel_key_epoch_body(&account, ROOM, CHANNEL, 1, 170);
    let epoch1_id = derive_channel_key_epoch_id(&epoch1_body).unwrap();
    let announcement1 =
        channel_key_epoch_operation(&account, ROOM, CHANNEL, epoch1_body, 1, None, 171);
    let grant1 = epoch_key_grant(epoch1_id, &account, account.device.device_id(), 5, 172);

    let first_batch = batch_with_epoch_grants(ROOM, vec![announcement1.clone()]);
    store
        .commit_room_scoped_admission_with_epoch_key_grants(
            &first_batch,
            &epoch_grants(vec![grant1]),
            &authorities,
            64,
        )
        .unwrap();
    assert_eq!(
        store
            .room_scoped_key_grant_sequence(account.device.device_id(), account.device.device_id())
            .unwrap(),
        Some(5)
    );

    // A second, distinct epoch -- its own announcement admitted in this same
    // call -- whose grant's sequence does not exceed the shared high-water
    // mark this store already tracks for this exact (grantor, target)
    // device pair (reused as-is from the per-message key grant lane).
    let epoch2_body = channel_key_epoch_body(&account, ROOM, CHANNEL, 2, 173);
    let epoch2_id = derive_channel_key_epoch_id(&epoch2_body).unwrap();
    let announcement2 = channel_key_epoch_operation(
        &account,
        ROOM,
        CHANNEL,
        epoch2_body,
        2,
        Some(announcement1.unsigned.operation_id),
        174,
    );
    let announcement2_id = announcement2.unsigned.operation_id;
    let grant2 = epoch_key_grant(epoch2_id, &account, account.device.device_id(), 5, 175);
    let second_batch = batch_with_epoch_grants(ROOM, vec![announcement2]);

    let result = store.commit_room_scoped_admission_with_epoch_key_grants(
        &second_batch,
        &epoch_grants(vec![grant2]),
        &authorities,
        64,
    );
    assert!(matches!(
        result,
        Err(RoomScopedAdmissionError::NonMonotonicGrantSequence {
            sequence: 5,
            high_water: 5,
        })
    ));

    // The whole second batch rolled back: its announcement was not admitted
    // either, its epoch's grant is absent, and the high-water mark this
    // grantor/target pair shares is unchanged.
    let channel_scope_id = derive_room_scope_id(&channel_authority_scope(ROOM, CHANNEL)).unwrap();
    assert_eq!(
        store
            .room_scoped_durable_operation(channel_scope_id, announcement2_id)
            .unwrap(),
        None,
        "the second announcement must roll back with the rest of the failed batch"
    );
    assert_eq!(
        store
            .room_scoped_channel_epoch_grant(epoch2_id, account.device.device_id())
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .room_scoped_key_grant_sequence(account.device.device_id(), account.device.device_id())
            .unwrap(),
        Some(5)
    );
}

#[test]
fn epoch_key_round_trips_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let epoch_id = ChannelKeyEpochId::from_bytes([180; 32]);

    {
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.room_scoped_channel_epoch_key(epoch_id).unwrap(), None);

        store.put_channel_epoch_key(epoch_id, [42; 32]).unwrap();
        assert_eq!(
            store.room_scoped_channel_epoch_key(epoch_id).unwrap(),
            Some([42; 32])
        );

        // Idempotent for a byte-identical re-write.
        store.put_channel_epoch_key(epoch_id, [42; 32]).unwrap();
        assert_eq!(
            store.room_scoped_channel_epoch_key(epoch_id).unwrap(),
            Some([42; 32])
        );

        // A conflicting re-write for the same epoch is a typed error and
        // leaves the stored key untouched.
        assert!(matches!(
            store.put_channel_epoch_key(epoch_id, [43; 32]),
            Err(RoomScopedAdmissionError::ChannelEpochKeyConflict { epoch_id: actual })
                if actual == epoch_id
        ));
        assert_eq!(
            store.room_scoped_channel_epoch_key(epoch_id).unwrap(),
            Some([42; 32])
        );

        // The all-zero key is never valid epoch key material.
        let other_epoch_id = ChannelKeyEpochId::from_bytes([181; 32]);
        assert!(matches!(
            store.put_channel_epoch_key(other_epoch_id, [0; 32]),
            Err(RoomScopedAdmissionError::InvalidChannelEpochKeyMaterial)
        ));
        assert_eq!(
            store.room_scoped_channel_epoch_key(other_epoch_id).unwrap(),
            None
        );
    }

    let reopened = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        reopened.room_scoped_channel_epoch_key(epoch_id).unwrap(),
        Some([42; 32])
    );
}

#[test]
fn epoch_grants_for_target_are_bounded_and_sorted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let grantor = Account::new(FIRST_MNEMONIC, 23, 23);
    let authorities =
        BTreeMap::from([((ROOM, grantor.root.account_id()), grantor.authority(ROOM))]);
    let target_a = DeviceId::from_bytes([190; 32]);
    let target_b = DeviceId::from_bytes([191; 32]);
    let unused_target = DeviceId::from_bytes([192; 32]);

    let epoch1_body = channel_key_epoch_body(&grantor, ROOM, CHANNEL, 1, 200);
    let epoch1_id = derive_channel_key_epoch_id(&epoch1_body).unwrap();
    let announcement1 =
        channel_key_epoch_operation(&grantor, ROOM, CHANNEL, epoch1_body, 1, None, 201);

    let epoch2_body = channel_key_epoch_body(&grantor, ROOM, CHANNEL, 2, 202);
    let epoch2_id = derive_channel_key_epoch_id(&epoch2_body).unwrap();
    let announcement2 = channel_key_epoch_operation(
        &grantor,
        ROOM,
        CHANNEL,
        epoch2_body,
        2,
        Some(announcement1.unsigned.operation_id),
        203,
    );

    let epoch3_body = channel_key_epoch_body(&grantor, ROOM, CHANNEL, 3, 204);
    let epoch3_id = derive_channel_key_epoch_id(&epoch3_body).unwrap();
    let announcement3 = channel_key_epoch_operation(
        &grantor,
        ROOM,
        CHANNEL,
        epoch3_body,
        3,
        Some(announcement2.unsigned.operation_id),
        205,
    );

    let grant_a1 = epoch_key_grant(epoch1_id, &grantor, target_a, 1, 206);
    let grant_a2 = epoch_key_grant(epoch2_id, &grantor, target_a, 2, 207);
    let grant_a3 = epoch_key_grant(epoch3_id, &grantor, target_a, 3, 208);
    let grant_b1 = epoch_key_grant(epoch1_id, &grantor, target_b, 1, 209);

    let b = batch_with_epoch_grants(ROOM, vec![announcement1, announcement2, announcement3]);
    store
        .commit_room_scoped_admission_with_epoch_key_grants(
            &b,
            &epoch_grants(vec![
                grant_a1.clone(),
                grant_a2.clone(),
                grant_a3.clone(),
                grant_b1.clone(),
            ]),
            &authorities,
            64,
        )
        .unwrap();

    let mut expected_a = vec![grant_a1, grant_a2, grant_a3];
    expected_a.sort_by_key(|grant| grant.unsigned.aad.epoch_id);

    assert_eq!(
        store
            .room_scoped_channel_epoch_grants_for_target(target_a, 10)
            .unwrap(),
        expected_a
    );
    assert_eq!(
        store
            .room_scoped_channel_epoch_grants_for_target(target_a, 2)
            .unwrap(),
        expected_a[..2].to_vec()
    );
    assert_eq!(
        store
            .room_scoped_channel_epoch_grants_for_target(target_b, 10)
            .unwrap(),
        vec![grant_b1]
    );
    assert_eq!(
        store
            .room_scoped_channel_epoch_grants_for_target(unused_target, 10)
            .unwrap(),
        Vec::new()
    );
}
