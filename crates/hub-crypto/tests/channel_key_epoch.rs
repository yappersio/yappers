use std::io::Cursor;

use hub_core::{
    channel_epoch_key_grant::CompactKeyGrantAad,
    channel_object::{ChannelObjectIdentity, ChannelObjectKind, derive_channel_object_id},
    content::CONTENT_CHUNK_PLAINTEXT_BYTES,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    wire::WireVersion,
};
use hub_crypto::{
    ChannelEpochKey, ChannelObjectCryptoError, CryptoError, DeviceKeyBundle, EntropyError,
    EntropySource, channel_attachment_plaintext_hash, derive_channel_epoch_key_commitment,
    derive_channel_message_key, encrypt_channel_attachment_stream_with_epoch,
    encrypt_channel_attachment_with_epoch, encrypt_channel_object_with_epoch,
    open_channel_attachment_with_epoch, open_channel_object, open_channel_object_with_epoch,
    open_compact_key_grant, seal_compact_key_grant,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn identity(object_nonce: u8) -> ChannelObjectIdentity {
    ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::CHANNEL_AUTHORITY,
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: Some(RoomChannelId::from_bytes([2; 32])),
            subject_account_id: None,
            authority_grant_id: None,
        },
        kind: ChannelObjectKind::CHANNEL_METADATA,
        author_account_id: AccountId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        object_nonce: [object_nonce; 32],
        message: None,
    }
}

/// A writer-lane ATTACHMENT identity (ADR 0055 plan slice S23, owner
/// decision 21), the shape [`encrypt_channel_attachment_with_epoch`]/
/// [`open_channel_attachment_with_epoch`] are actually used with -- unlike
/// [`identity`] above, whose `CHANNEL_AUTHORITY` scope only the in-memory,
/// message-shaped pair in this file's existing tests needs.
fn attachment_identity(object_nonce: u8) -> ChannelObjectIdentity {
    ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::WRITER_LANE,
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: Some(RoomChannelId::from_bytes([2; 32])),
            subject_account_id: Some(AccountId::from_bytes([3; 32])),
            authority_grant_id: Some(RoomOperationId::from_bytes([5; 32])),
        },
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: AccountId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        object_nonce: [object_nonce; 32],
        message: None,
    }
}

fn epoch_aad(grantor: &DeviceKeyBundle, target: &DeviceKeyBundle) -> CompactKeyGrantAad {
    CompactKeyGrantAad {
        version: WireVersion::new(),
        epoch_id: ChannelKeyEpochId::from_bytes([1; 32]),
        grantor_account_id: AccountId::from_bytes([2; 32]),
        grantor_device_id: grantor.device_id(),
        grantor_device_generation: grantor.generation(),
        grantor_manifest_id: ManifestId::from_bytes([3; 32]),
        target_account_id: AccountId::from_bytes([4; 32]),
        target_device_id: target.device_id(),
        target_device_generation: target.generation(),
        target_manifest_id: ManifestId::from_bytes([5; 32]),
        target_encryption_key_id: target.encryption_key().key_id(),
        recipient_membership_operation_id: RoomOperationId::from_bytes([6; 32]),
    }
}

#[test]
fn epoch_grant_round_trips_for_exact_device() {
    let grantor = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(2)).unwrap();
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(3)).unwrap();
    let aad = epoch_aad(&grantor, &target);

    let grant = seal_compact_key_grant(
        target.encryption_key().public_key(),
        &aad,
        &epoch_key,
        None,
        &mut PatternEntropy(4),
    )
    .unwrap();

    let (opened_key, history_key) = open_compact_key_grant(&target, &aad, &grant).unwrap();
    assert!(history_key.is_none());

    // `ChannelEpochKey` exposes no raw bytes outside the crate, so prove the
    // grant recovered the exact same key behaviorally: an object sealed with
    // the original key must open under the key recovered from the grant.
    let object_identity = identity(9);
    let plaintext = b"granted epoch key opens this";
    let encrypted = encrypt_channel_object_with_epoch(
        &epoch_key,
        &object_identity,
        plaintext,
        &mut PatternEntropy(5),
    )
    .unwrap();
    let opened_plaintext =
        open_channel_object_with_epoch(&opened_key, &encrypted.commitment, &encrypted.ciphertext)
            .unwrap();
    assert_eq!(opened_plaintext, plaintext);
}

#[test]
fn epoch_grant_rejects_other_device() {
    let grantor = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let outsider = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(40)).unwrap();
    let aad = epoch_aad(&grantor, &target);

    // Sealing to a public key that does not match the AAD's own target
    // encryption-key selector is rejected before any HPKE work happens.
    assert!(matches!(
        seal_compact_key_grant(
            outsider.encryption_key().public_key(),
            &aad,
            &epoch_key,
            None,
            &mut PatternEntropy(50),
        ),
        Err(CryptoError::SelectorMismatch)
    ));

    let grant = seal_compact_key_grant(
        target.encryption_key().public_key(),
        &aad,
        &epoch_key,
        None,
        &mut PatternEntropy(60),
    )
    .unwrap();

    // The outsider is not the named target device.
    assert!(matches!(
        open_compact_key_grant(&outsider, &aad, &grant),
        Err(CryptoError::SelectorMismatch)
    ));
}

#[test]
fn message_key_is_derived_deterministically_from_identity() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let object_identity = identity(7);
    let plaintext = b"same identity, same key";
    let encrypted = encrypt_channel_object_with_epoch(
        &epoch_key,
        &object_identity,
        plaintext,
        &mut PatternEntropy(2),
    )
    .unwrap();

    // Independently re-deriving the message key from the same epoch key and
    // identity must recover the exact key used to encrypt.
    let recomputed = derive_channel_message_key(&epoch_key, &object_identity).unwrap();
    assert_eq!(
        open_channel_object(&encrypted.commitment, &encrypted.ciphertext, &recomputed).unwrap(),
        plaintext
    );
}

#[test]
fn two_messages_in_one_epoch_have_distinct_keys() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let identity_a = identity(11);
    let identity_b = identity(12);
    let encrypted_a = encrypt_channel_object_with_epoch(
        &epoch_key,
        &identity_a,
        b"message a",
        &mut PatternEntropy(2),
    )
    .unwrap();
    let encrypted_b = encrypt_channel_object_with_epoch(
        &epoch_key,
        &identity_b,
        b"message b",
        &mut PatternEntropy(3),
    )
    .unwrap();

    let key_a = derive_channel_message_key(&epoch_key, &identity_a).unwrap();
    let key_b = derive_channel_message_key(&epoch_key, &identity_b).unwrap();

    assert_eq!(
        open_channel_object(&encrypted_a.commitment, &encrypted_a.ciphertext, &key_a).unwrap(),
        b"message a"
    );
    assert_eq!(
        open_channel_object(&encrypted_b.commitment, &encrypted_b.ciphertext, &key_b).unwrap(),
        b"message b"
    );

    // A message's own derived key never opens a different message from the
    // same epoch.
    assert!(open_channel_object(&encrypted_a.commitment, &encrypted_a.ciphertext, &key_b).is_err());
    assert!(open_channel_object(&encrypted_b.commitment, &encrypted_b.ciphertext, &key_a).is_err());
}

#[test]
fn epoch_message_round_trips_and_validates_commitment() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let object_identity = identity(21);
    let plaintext = b"epoch-keyed channel object";
    let encrypted = encrypt_channel_object_with_epoch(
        &epoch_key,
        &object_identity,
        plaintext,
        &mut PatternEntropy(2),
    )
    .unwrap();

    encrypted.commitment.validate_shape().unwrap();
    assert_eq!(
        encrypted.commitment.binding.content_id,
        derive_channel_object_id(&object_identity).unwrap()
    );

    let opened =
        open_channel_object_with_epoch(&epoch_key, &encrypted.commitment, &encrypted.ciphertext)
            .unwrap();
    assert_eq!(opened, plaintext);
}

#[test]
fn wrong_epoch_key_cannot_open() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let wrong_epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(2)).unwrap();
    let object_identity = identity(31);
    let encrypted = encrypt_channel_object_with_epoch(
        &epoch_key,
        &object_identity,
        b"only the right epoch key opens this",
        &mut PatternEntropy(3),
    )
    .unwrap();

    let result = open_channel_object_with_epoch(
        &wrong_epoch_key,
        &encrypted.commitment,
        &encrypted.ciphertext,
    );
    assert!(matches!(result, Err(ChannelObjectCryptoError::Content(_))));
}

/// ADR 0055 plan slice S23, owner decision 21: the streaming attachment pair
/// round-trips a file spanning more than one content-container chunk
/// (`CONTENT_CHUNK_PLAINTEXT_BYTES`, 1 MiB), proving the chunk boundary
/// itself is handled correctly end to end -- not just a single-chunk file
/// small enough to have passed even with a broken chunking implementation.
#[test]
fn attachment_round_trips_a_multi_chunk_file() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let object_identity = attachment_identity(61);
    let file_bytes: Vec<u8> = (0..(CONTENT_CHUNK_PLAINTEXT_BYTES + 500_000))
        .map(|index| (index % 251) as u8)
        .collect();

    let mut source = Cursor::new(file_bytes.clone());
    let mut staged = Cursor::new(Vec::new());
    let commitment = encrypt_channel_attachment_with_epoch(
        &epoch_key,
        &object_identity,
        file_bytes.len() as u64,
        &mut source,
        &mut staged,
        &mut PatternEntropy(2),
    )
    .unwrap();
    commitment.validate_shape().unwrap();
    assert_eq!(
        commitment.binding.content_id,
        derive_channel_object_id(&object_identity).unwrap()
    );
    // The commitment's own wire-level byte counts include the canonical
    // identity prefix; only the caller-tracked `file_bytes` (and, on open,
    // `VerifiedChannelAttachment::file_bytes`) is the plain file size.
    assert!(commitment.binding.ciphertext_bytes > file_bytes.len() as u64);

    let ciphertext = staged.into_inner();
    assert_eq!(ciphertext.len() as u64, commitment.binding.ciphertext_bytes);

    let mut ciphertext_reader = Cursor::new(ciphertext);
    let mut destination = Vec::new();
    let verified = open_channel_attachment_with_epoch(
        &epoch_key,
        &commitment,
        &mut ciphertext_reader,
        &mut destination,
    )
    .unwrap();
    assert_eq!(verified.file_bytes(), file_bytes.len() as u64);
    assert_eq!(destination, file_bytes);
}

#[test]
fn attachment_open_rejects_wrong_epoch_key() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let wrong_epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(2)).unwrap();
    let object_identity = attachment_identity(62);
    let file_bytes = b"a small attachment, wrong key must not open it".to_vec();

    let mut source = Cursor::new(file_bytes.clone());
    let mut staged = Cursor::new(Vec::new());
    let commitment = encrypt_channel_attachment_with_epoch(
        &epoch_key,
        &object_identity,
        file_bytes.len() as u64,
        &mut source,
        &mut staged,
        &mut PatternEntropy(3),
    )
    .unwrap();

    let mut ciphertext_reader = Cursor::new(staged.into_inner());
    let mut destination = Vec::new();
    let result = open_channel_attachment_with_epoch(
        &wrong_epoch_key,
        &commitment,
        &mut ciphertext_reader,
        &mut destination,
    );
    assert!(matches!(result, Err(ChannelObjectCryptoError::Content(_))));
}

#[test]
fn attachment_open_rejects_tampered_ciphertext() {
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(1)).unwrap();
    let object_identity = attachment_identity(63);
    let file_bytes = b"tamper with even a single byte of this attachment".to_vec();

    let mut source = Cursor::new(file_bytes.clone());
    let mut staged = Cursor::new(Vec::new());
    let commitment = encrypt_channel_attachment_with_epoch(
        &epoch_key,
        &object_identity,
        file_bytes.len() as u64,
        &mut source,
        &mut staged,
        &mut PatternEntropy(2),
    )
    .unwrap();

    let mut ciphertext = staged.into_inner();
    let last = ciphertext.len() - 1;
    ciphertext[last] ^= 0xFF;

    let mut ciphertext_reader = Cursor::new(ciphertext);
    let mut destination = Vec::new();
    let result = open_channel_attachment_with_epoch(
        &epoch_key,
        &commitment,
        &mut ciphertext_reader,
        &mut destination,
    );
    assert!(matches!(result, Err(ChannelObjectCryptoError::Content(_))));
}

/// ADR 0055 plan slice S46a: the key commitment matches an independently
/// computed vector (blake3-py 1.0.9, `derive_key_context`
/// "hub.channel-epoch-key-commitment.v1" over epoch id `[7; 32]` then key
/// `[9; 32]`), and binds both the epoch and the key.
#[test]
fn epoch_key_commitment_matches_its_vector_and_binds_epoch_and_key() {
    let epoch_id = ChannelKeyEpochId::from_bytes([7; 32]);
    let key = ChannelEpochKey::try_from_bytes([9; 32]).unwrap();
    let commitment = derive_channel_epoch_key_commitment(epoch_id, &key);
    let hex: String = commitment
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hex,
        "969d2bfc284434b4f0b37c47ebc8849241f6a4e5d1f44c9be5981436e7df0a8d"
    );
    let other_key = ChannelEpochKey::try_from_bytes([10; 32]).unwrap();
    assert_ne!(
        derive_channel_epoch_key_commitment(epoch_id, &other_key),
        commitment
    );
    let other_epoch = ChannelKeyEpochId::from_bytes([8; 32]);
    assert_ne!(
        derive_channel_epoch_key_commitment(other_epoch, &key),
        commitment
    );
}

fn audience_fixture() -> (
    hub_crypto::audience_key::AudienceRootKey,
    hub_crypto::audience_key::AudienceHistoryRootKey,
    hub_core::audience_key::AudienceRootContext,
    hub_core::channel_key_epoch::ChannelKeyEpochIdBody,
) {
    use hub_core::audience_key::*;
    use hub_crypto::audience_key::*;
    let key = AudienceRootKey::generate(&mut PatternEntropy(31)).unwrap();
    let history = AudienceHistoryRootKey::generate(&mut PatternEntropy(32)).unwrap();
    let epoch = AudienceRootEpochIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        audience_id: [7; 32],
        epoch: 1,
        issuer_account_id: AccountId::from_bytes([3; 32]),
        issuer_device_id: DeviceId::from_bytes([4; 32]),
        issuer_device_generation: 1,
        nonce: [8; 32],
    };
    let root_id = derive_audience_root_epoch_id(&epoch).unwrap();
    let root = AudienceRootContext {
        epoch,
        root_id,
        key_commitment: key.commitment(&root_id),
        history_commitment: history.commitment(&root_id),
        anchor: hub_core::room_scoped_operation::RoomScopedAnchor {
            space: hub_core::bounded::BoundedVec::new(vec![RoomOperationId::from_bytes([9; 32])])
                .unwrap(),
            channel: hub_core::bounded::BoundedVec::new(vec![]).unwrap(),
        },
        previous_root_id: None,
        ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
    };
    let channel = hub_core::channel_key_epoch::ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: epoch.room_id,
        channel_id: RoomChannelId::from_bytes([2; 32]),
        epoch: 1,
        issuer_account_id: epoch.issuer_account_id,
        issuer_device_id: epoch.issuer_device_id,
        issuer_device_generation: 1,
        nonce: [10; 32],
    };
    (key, history, root, channel)
}

#[test]
fn audience_history_divergence_grants_a_channel_key_without_disclosing_the_other_channel() {
    let (root_key, _, root, a) = audience_fixture();
    let mut b = a;
    b.channel_id = RoomChannelId::from_bytes([11; 32]);
    let key_a = root_key.channel_key(&root, &a).unwrap();
    let key_b = root_key.channel_key(&root, &b).unwrap();
    let object_a = identity(12);
    let mut object_b = identity(13);
    object_b.scope.channel_id = Some(b.channel_id);
    let sealed_a = encrypt_channel_object_with_epoch(
        &key_a,
        &object_a,
        b"A retained",
        &mut PatternEntropy(14),
    )
    .unwrap();
    let sealed_b = encrypt_channel_object_with_epoch(
        &key_b,
        &object_b,
        b"B private history",
        &mut PatternEntropy(15),
    )
    .unwrap();
    // N receives only A's historical subkey after B leaves the audience.
    assert_eq!(
        open_channel_object_with_epoch(&key_a, &sealed_a.commitment, &sealed_a.ciphertext).unwrap(),
        b"A retained"
    );
    assert!(
        open_channel_object_with_epoch(&key_a, &sealed_b.commitment, &sealed_b.ciphertext).is_err()
    );
    assert_eq!(
        open_channel_object_with_epoch(&key_b, &sealed_b.commitment, &sealed_b.ciphertext).unwrap(),
        b"B private history"
    );
    // Negative control: the rejected raw shared-key shortcut really decrypts B.
    let shared = ChannelEpochKey::generate(&mut PatternEntropy(16)).unwrap();
    let naive_b =
        encrypt_channel_object_with_epoch(&shared, &object_b, b"leaked B", &mut PatternEntropy(17))
            .unwrap();
    assert_eq!(
        open_channel_object_with_epoch(&shared, &naive_b.commitment, &naive_b.ciphertext).unwrap(),
        b"leaked B"
    );
}

#[test]
fn audience_root_grants_bind_context_kind_and_exact_recipient_and_separate_history() {
    use hub_crypto::audience_key::*;
    let (key, history, root, channel) = audience_fixture();
    let author = DeviceKeyBundle::generate(1, &mut PatternEntropy(21)).unwrap();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(22)).unwrap();
    let aad = epoch_aad(&author, &target);
    for full_history in [false, true] {
        let grant = seal_audience_root_grant(
            target.encryption_key().public_key(),
            &aad,
            &root,
            &key,
            full_history.then_some(&history),
            &mut PatternEntropy(23),
        )
        .unwrap();
        let (opened, opened_history) =
            open_audience_root_grant(&target, &aad, &root, &grant).unwrap();
        assert_eq!(opened.commitment(&root.root_id), root.key_commitment);
        assert_eq!(opened_history.is_some(), full_history);
        assert!(open_compact_key_grant(&target, &aad, &grant).is_err());
        let mut changed = root.clone();
        changed.key_commitment[0] ^= 1;
        assert!(open_audience_root_grant(&target, &aad, &changed, &grant).is_err());
        let mut changed = root.clone();
        changed.anchor.space =
            hub_core::bounded::BoundedVec::new(vec![RoomOperationId::from_bytes([24; 32])])
                .unwrap();
        assert!(open_audience_root_grant(&target, &aad, &changed, &grant).is_err());
        let mut wrong_aad = aad;
        wrong_aad.recipient_membership_operation_id = RoomOperationId::from_bytes([25; 32]);
        assert!(open_audience_root_grant(&target, &wrong_aad, &root, &grant).is_err());
        assert!(open_audience_root_grant(&author, &aad, &root, &grant).is_err());
    }
    let channel_key = key.channel_key(&root, &channel).unwrap();
    let derived = seal_compact_key_grant(
        target.encryption_key().public_key(),
        &aad,
        &channel_key,
        None,
        &mut PatternEntropy(26),
    )
    .unwrap();
    assert!(open_audience_root_grant(&target, &aad, &root, &derived).is_err());
    assert_eq!(format!("{key:?}"), "AudienceRootKey([REDACTED])");
    assert_eq!(format!("{history:?}"), "AudienceHistoryRootKey([REDACTED])");
    assert!(AudienceRootKey::generate(&mut PatternEntropy(0)).is_err());
    assert!(AudienceHistoryRootKey::generate(&mut PatternEntropy(0)).is_err());
}

#[test]
fn audience_channel_history_links_never_disclose_another_channels_history() {
    use hub_crypto::{open_channel_history_link, seal_channel_history_link};
    let (r, h, old, a) = audience_fixture();
    let mut b = a;
    b.channel_id = RoomChannelId::from_bytes([41; 32]);
    let ka = r.channel_key(&old, &a).unwrap();
    let kb = r.channel_key(&old, &b).unwrap();
    let ha = h.channel_key(&old, &a).unwrap();
    let hb = h.channel_key(&old, &b).unwrap();
    let mut next = old.clone();
    next.epoch.epoch += 1;
    next.epoch.nonce[0] ^= 1;
    next.previous_root_id = Some(old.root_id);
    next.root_id = hub_core::audience_key::derive_audience_root_epoch_id(&next.epoch).unwrap();
    next.key_commitment = r.commitment(&next.root_id);
    next.history_commitment = h.commitment(&next.root_id);
    let mut next_a = a;
    next_a.epoch += 1;
    next_a.nonce[0] ^= 1;
    let mut next_b = b;
    next_b.epoch += 1;
    next_b.nonce[0] ^= 1;
    let ea = hub_core::channel_key_epoch::derive_channel_key_epoch_id(&next_a).unwrap();
    let eb = hub_core::channel_key_epoch::derive_channel_key_epoch_id(&next_b).unwrap();
    let next_ha = h.channel_key(&next, &next_a).unwrap();
    let next_hb = h.channel_key(&next, &next_b).unwrap();
    let link_a =
        seal_channel_history_link(ea, &next_ha, &ka, Some(&ha), &mut PatternEntropy(42)).unwrap();
    let link_b =
        seal_channel_history_link(eb, &next_hb, &kb, Some(&hb), &mut PatternEntropy(43)).unwrap();
    let (recovered_a, recovered_ha) = open_channel_history_link(ea, &next_ha, &link_a).unwrap();
    assert_eq!(recovered_a, ka);
    assert_eq!(recovered_ha.unwrap(), ha);
    assert!(open_channel_history_link(eb, &next_ha, &link_b).is_err());
    assert!(open_channel_history_link(ea, &next_ha, &link_b).is_err());
    let mut object_b = identity(44);
    object_b.scope.channel_id = Some(b.channel_id);
    let encrypted_b =
        encrypt_channel_object_with_epoch(&kb, &object_b, b"B retained", &mut PatternEntropy(45))
            .unwrap();
    assert!(
        open_channel_object_with_epoch(
            &recovered_a,
            &encrypted_b.commitment,
            &encrypted_b.ciphertext
        )
        .is_err()
    );
    assert_ne!(r.channel_key(&next, &next_a).unwrap(), ka);
    let mut wrong_room = a;
    wrong_room.room_id = RoomId::from_bytes([46; 32]);
    assert!(r.channel_key(&old, &wrong_room).is_err());
}

/// P7 5.6: a streamed encrypt with the manifest known ahead writes the same
/// container as the seekable path, and the ciphertext hash the import would
/// return is exactly the one the reader verifies.
#[test]
fn a_streamed_attachment_needs_only_the_import_hash() {
    let key = ChannelEpochKey::try_from_bytes([0x61; 32]).unwrap();
    let identity = attachment_identity(0x61);
    let plaintext = vec![0x62_u8; CONTENT_CHUNK_PLAINTEXT_BYTES as usize * 3 + 17];

    let mut seekable = Cursor::new(Vec::new());
    let expected = encrypt_channel_attachment_with_epoch(
        &key,
        &identity,
        plaintext.len() as u64,
        &mut Cursor::new(&plaintext[..]),
        &mut seekable,
        &mut PatternEntropy(0x63),
    )
    .unwrap();

    let hash = channel_attachment_plaintext_hash(
        &identity,
        &mut Cursor::new(&plaintext[..]),
        plaintext.len() as u64,
    )
    .unwrap();
    let mut ciphertext = Vec::new();
    let streamed = encrypt_channel_attachment_stream_with_epoch(
        &key,
        &identity,
        plaintext.len() as u64,
        hash,
        &mut Cursor::new(&plaintext[..]),
        &mut ciphertext,
        &mut PatternEntropy(0x63),
    )
    .unwrap();

    assert_eq!(streamed.content_id, expected.binding.content_id);
    assert_eq!(streamed.ciphertext_bytes, ciphertext.len() as u64);
    assert_eq!(
        *blake3::hash(&ciphertext).as_bytes(),
        *expected.binding.ciphertext_blob_hash.as_bytes()
    );

    // The commitment built from the import's hash opens to the same file.
    let commitment = streamed
        .commitment(
            &identity,
            hub_core::ids::CiphertextBlobHash::from_bytes(*blake3::hash(&ciphertext).as_bytes()),
        )
        .unwrap();
    assert_eq!(commitment, expected);
    let mut opened = Vec::new();
    open_channel_attachment_with_epoch(
        &key,
        &commitment,
        &mut Cursor::new(&ciphertext[..]),
        &mut opened,
    )
    .unwrap();
    assert_eq!(opened, plaintext);
}

#[test]
fn audience_secret_types_implement_zeroization_on_drop() {
    fn zeroizing<T: zeroize::Zeroize + zeroize::ZeroizeOnDrop>() {}
    zeroizing::<hub_crypto::audience_key::AudienceRootKey>();
    zeroizing::<hub_crypto::audience_key::AudienceHistoryRootKey>();
}
