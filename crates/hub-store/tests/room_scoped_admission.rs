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
    room_scoped_operation::*,
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    channel_object::{MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES, encrypt_channel_object},
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{
    RoomScopedAdmissionBatch, RoomScopedAdmissionError, RoomScopedAdmissionItem,
    RoomScopedAdmissionObject, RoomScopedDurableStoreError, Store,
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
    assert!(store.room_scoped_object_exists(object_id).unwrap());
    let never_admitted = channel_object(&account, 41, 41);
    let never_admitted_id =
        derive_channel_object_commitment_digest(&never_admitted.commitment).unwrap();
    assert!(!store.room_scoped_object_exists(never_admitted_id).unwrap());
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
/// `previous` chains it after the author's operation before it there.
fn operation_in_scope(
    account: &Account,
    room_id: RoomId,
    scope: RoomScopeIdBody,
    seq: u64,
    previous: Option<RoomOperationId>,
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
        previous_operation_id: previous,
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
    let channel_op = operation_in_scope(&account, ROOM, channel_scope, 1, None, 101);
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

// ADR 0055 plan slice P2: the admission log and
// `Store::room_scoped_admitted_since`.

/// `ROOM`'s `CHANNEL_AUTHORITY` scope for `CHANNEL`.
fn room_channel_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id: ROOM,
        channel_id: Some(CHANNEL),
        subject_account_id: None,
        authority_grant_id: None,
    }
}

/// The ids of `operations`, in order.
fn ids(operations: &[SignedRoomScopedOperation]) -> Vec<RoomOperationId> {
    operations
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect()
}

/// What `store` reads as admitted into `scopes` after `after_revision`, by
/// id, with the revision the read saw.
fn admitted_since(
    store: &Store,
    scopes: &[RoomScopeIdBody],
    after_revision: u64,
) -> (u64, Vec<RoomOperationId>) {
    let scope_ids: Vec<RoomScopeId> = scopes
        .iter()
        .map(|scope| derive_room_scope_id(scope).unwrap())
        .collect();
    let since = store
        .room_scoped_admitted_since(ROOM, &scope_ids, after_revision, 64)
        .unwrap();
    (since.revision, ids(&since.operations.unwrap()))
}

/// Every commit logs exactly the operations it inserted, under their scopes
/// and the revision it reached: a read after a revision returns what each
/// scope asked about gained since, scope by scope in the order asked, then
/// by revision; a replayed batch logs nothing more; and a read at the
/// current revision, or of a scope that gained nothing, is empty.
#[test]
fn admitted_since_reads_what_each_scope_gained_after_a_revision() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 12, 12);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let space = scope_log_scope(ROOM);
    let channel = room_channel_scope();
    let writer = writer_scope(ROOM, account.root.account_id());

    let space_1 = account.message(ROOM, 1, None, Vec::new(), 120);
    let channel_1 = operation_in_scope(&account, ROOM, channel, 1, None, 121);
    let first = batch(
        ROOM,
        vec![space_1.clone(), channel_1.clone()],
        Vec::new(),
        Vec::new(),
    );
    store
        .commit_room_scoped_admission(&first, &authorities, 64)
        .unwrap();
    let space_2 = account.message(
        ROOM,
        2,
        Some(space_1.unsigned.operation_id),
        Vec::new(),
        122,
    );
    store
        .commit_room_scoped_admission(
            &batch(ROOM, vec![space_2.clone()], Vec::new(), Vec::new()),
            &authorities,
            64,
        )
        .unwrap();
    let replay = store
        .commit_room_scoped_admission(&first, &authorities, 64)
        .unwrap();
    assert_eq!(replay.revision, 2, "a replay changes nothing");
    let channel_2 = operation_in_scope(
        &account,
        ROOM,
        channel,
        2,
        Some(channel_1.unsigned.operation_id),
        123,
    );
    store
        .commit_room_scoped_admission(
            &batch(ROOM, vec![channel_2.clone()], Vec::new(), Vec::new()),
            &authorities,
            64,
        )
        .unwrap();

    assert_eq!(
        admitted_since(&store, &[space, channel], 0),
        (
            3,
            ids(&[space_1, space_2.clone(), channel_1, channel_2.clone()])
        )
    );
    assert_eq!(
        admitted_since(&store, &[channel, space], 1),
        (3, ids(&[channel_2.clone(), space_2]))
    );
    assert_eq!(
        admitted_since(&store, &[space, channel], 2),
        (3, ids(&[channel_2]))
    );
    assert_eq!(
        admitted_since(&store, &[space, channel], 3),
        (3, Vec::new())
    );
    assert_eq!(admitted_since(&store, &[writer], 0), (3, Vec::new()));
}

/// More operations than the bound read as `None`, the revision still read;
/// exactly the bound reads them all.
#[test]
fn admitted_since_reads_none_past_its_bound() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let account = Account::new(FIRST_MNEMONIC, 13, 13);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let mut previous = None;
    for seq in 1..=3_u64 {
        let operation = account.message(ROOM, seq, previous, Vec::new(), 130 + seq as u8);
        previous = Some(operation.unsigned.operation_id);
        store
            .commit_room_scoped_admission(
                &batch(ROOM, vec![operation], Vec::new(), Vec::new()),
                &authorities,
                64,
            )
            .unwrap();
    }
    let scope_ids = [derive_room_scope_id(&scope_log_scope(ROOM)).unwrap()];

    let over = store
        .room_scoped_admitted_since(ROOM, &scope_ids, 0, 2)
        .unwrap();
    assert_eq!(over.revision, 3);
    assert_eq!(over.operations, None);
    let within = store
        .room_scoped_admitted_since(ROOM, &scope_ids, 0, 3)
        .unwrap();
    assert_eq!(within.operations.as_ref().map(Vec::len), Some(3));
    let delta = store
        .room_scoped_admitted_since(ROOM, &scope_ids, 2, 1)
        .unwrap();
    assert_eq!(delta.operations.as_ref().map(Vec::len), Some(1));
}

/// A relayed commit, whose durability is deferred, is logged and read at
/// once like any other; after the store reopens, every commit's log reads
/// back as before and later commits continue it.
#[test]
fn admitted_since_reads_relayed_commits_and_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::new(FIRST_MNEMONIC, 14, 14);
    let authorities =
        BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
    let space = scope_log_scope(ROOM);
    let first = account.message(ROOM, 1, None, Vec::new(), 140);
    let second = account.message(ROOM, 2, Some(first.unsigned.operation_id), Vec::new(), 141);
    let third = account.message(ROOM, 3, Some(second.unsigned.operation_id), Vec::new(), 142);

    {
        let store = Store::open(Some(dir.path())).unwrap();
        store
            .commit_room_scoped_admission(
                &batch(ROOM, vec![first.clone()], Vec::new(), Vec::new()),
                &authorities,
                64,
            )
            .unwrap();
        store
            .commit_room_scoped_relayed_admission(
                &batch(ROOM, vec![second.clone()], Vec::new(), Vec::new()),
                &authorities,
                64,
            )
            .unwrap();
        assert_eq!(
            admitted_since(&store, &[space], 0),
            (2, ids(&[first.clone(), second.clone()]))
        );
        assert_eq!(
            admitted_since(&store, &[space], 1),
            (2, ids(&[second.clone()]))
        );
    }

    let reopened = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        admitted_since(&reopened, &[space], 0),
        (2, ids(&[first, second.clone()]))
    );
    reopened
        .commit_room_scoped_relayed_admission(
            &batch(ROOM, vec![third.clone()], Vec::new(), Vec::new()),
            &authorities,
            64,
        )
        .unwrap();
    assert_eq!(
        admitted_since(&reopened, &[space], 1),
        (3, ids(&[second, third]))
    );
}
