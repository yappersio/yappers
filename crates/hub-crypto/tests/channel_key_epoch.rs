use std::io::Cursor;

use hub_core::{
    channel_epoch_key_grant::ChannelEpochKeyGrantAad,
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
    EntropySource, derive_channel_epoch_key_commitment, derive_channel_message_key,
    encrypt_channel_attachment_with_epoch, encrypt_channel_object_with_epoch,
    open_channel_attachment_with_epoch, open_channel_epoch_key_grant, open_channel_object,
    open_channel_object_with_epoch, seal_channel_epoch_key_grant,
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

fn epoch_aad(grantor: &DeviceKeyBundle, target: &DeviceKeyBundle) -> ChannelEpochKeyGrantAad {
    ChannelEpochKeyGrantAad {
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
        grant_sequence: 1,
    }
}

#[test]
fn epoch_grant_round_trips_for_exact_device() {
    let grantor = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(2)).unwrap();
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(3)).unwrap();
    let aad = epoch_aad(&grantor, &target);

    let grant = seal_channel_epoch_key_grant(
        &grantor,
        target.encryption_key().public_key(),
        aad,
        &epoch_key,
        &mut PatternEntropy(4),
    )
    .unwrap();

    let opened_key =
        open_channel_epoch_key_grant(&target, grantor.signing_key().public_key(), &grant).unwrap();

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
        seal_channel_epoch_key_grant(
            &grantor,
            outsider.encryption_key().public_key(),
            aad,
            &epoch_key,
            &mut PatternEntropy(50),
        ),
        Err(CryptoError::SelectorMismatch)
    ));

    let grant = seal_channel_epoch_key_grant(
        &grantor,
        target.encryption_key().public_key(),
        aad,
        &epoch_key,
        &mut PatternEntropy(60),
    )
    .unwrap();

    // The outsider is not the named target device.
    assert!(matches!(
        open_channel_epoch_key_grant(&outsider, grantor.signing_key().public_key(), &grant),
        Err(CryptoError::SelectorMismatch)
    ));

    // The signature is bound to the exact grantor; another device's key
    // cannot stand in for it.
    assert!(matches!(
        open_channel_epoch_key_grant(&target, outsider.signing_key().public_key(), &grant),
        Err(CryptoError::InvalidSignature)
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
