use hub_core::{
    channel_object::{
        ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_commitment_digest, derive_channel_object_id,
    },
    channel_object_grant::ChannelObjectKeyGrantAad,
    content::CONTENT_CONTAINER_PREFIX_BYTES,
    ids::{
        AccountId, CiphertextBlobHash, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    wire::WireVersion,
};
use hub_crypto::{
    ChannelObjectCryptoError, ContentKey, DeviceKeyBundle, EntropyError, EntropySource,
    MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES, encrypt_channel_object, open_channel_object,
    open_channel_object_key_grant, seal_channel_object_key_grant,
};
use zeroize::Zeroizing;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn message(nonce: u8) -> RoomScopedMessageIdBody {
    RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        author_account_id: AccountId::from_bytes([3; 32]),
        nonce: [nonce; 32],
    }
}

fn identity(object_nonce: u8, message_nonce: u8) -> ChannelObjectIdentity {
    let message_body = message(message_nonce);
    ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::WRITER_LANE,
            room_id: message_body.room_id,
            channel_id: Some(message_body.channel_id),
            subject_account_id: Some(message_body.author_account_id),
            authority_grant_id: Some(RoomOperationId::from_bytes([4; 32])),
        },
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: message_body.author_account_id,
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        object_nonce: [object_nonce; 32],
        message: Some(message_body),
    }
}

#[test]
fn channel_object_round_trips_with_derived_content_id() {
    let object_identity = identity(6, 7);
    let plaintext = b"hello scoped channel";
    let encrypted =
        encrypt_channel_object(&object_identity, plaintext, &mut PatternEntropy(1)).unwrap();

    assert_eq!(
        encrypted.commitment.binding.content_id,
        derive_channel_object_id(&object_identity).unwrap()
    );

    let opened = open_channel_object(
        &encrypted.commitment,
        &encrypted.ciphertext,
        encrypted.content_key(),
    )
    .unwrap();
    assert_eq!(opened, plaintext);
}

#[test]
fn channel_object_commitment_validates_in_hub_core() {
    let object_identity = identity(8, 9);
    let encrypted = encrypt_channel_object(
        &object_identity,
        b"validated by hub-core",
        &mut PatternEntropy(2),
    )
    .unwrap();

    encrypted.commitment.validate_shape().unwrap();
    assert_eq!(
        encrypted.commitment.binding.content_id,
        derive_channel_object_id(&encrypted.commitment.identity).unwrap()
    );
}

#[test]
fn channel_object_open_rejects_identity_prefix_mismatch() {
    // Two objects with equal-length identities and payloads, so a forged
    // commitment can match the wrong ciphertext's length and blob hash while
    // still carrying the *other* object's identity and derived content ID.
    let identity_a = identity(10, 11);
    let identity_b = identity(12, 13);
    let encrypted_a =
        encrypt_channel_object(&identity_a, b"object a", &mut PatternEntropy(20)).unwrap();
    let encrypted_b =
        encrypt_channel_object(&identity_b, b"object b", &mut PatternEntropy(30)).unwrap();

    let mut forged_commitment = encrypted_b.commitment.clone();
    forged_commitment.binding.ciphertext_blob_hash =
        CiphertextBlobHash::from_bytes(*blake3::hash(&encrypted_a.ciphertext).as_bytes());
    forged_commitment.binding.ciphertext_bytes = encrypted_a.ciphertext.len() as u64;
    // The forged commitment is still internally self-consistent (its content
    // ID still equals its own identity's derived ID), so only the identity/
    // content-ID cross-check against the substituted ciphertext can catch it.
    forged_commitment.validate_shape().unwrap();

    let result = open_channel_object(
        &forged_commitment,
        &encrypted_a.ciphertext,
        encrypted_a.content_key(),
    );
    assert!(matches!(
        result,
        Err(ChannelObjectCryptoError::ContentIdMismatch)
    ));
}

#[test]
fn channel_object_open_rejects_tampered_ciphertext() {
    let object_identity = identity(14, 15);
    let encrypted = encrypt_channel_object(
        &object_identity,
        b"authenticated payload",
        &mut PatternEntropy(40),
    )
    .unwrap();

    let mut tampered_ciphertext = encrypted.ciphertext.clone();
    tampered_ciphertext[CONTENT_CONTAINER_PREFIX_BYTES] ^= 1;

    let mut tampered_commitment = encrypted.commitment.clone();
    tampered_commitment.binding.ciphertext_blob_hash =
        CiphertextBlobHash::from_bytes(*blake3::hash(&tampered_ciphertext).as_bytes());

    let result = open_channel_object(
        &tampered_commitment,
        &tampered_ciphertext,
        encrypted.content_key(),
    );
    assert!(matches!(result, Err(ChannelObjectCryptoError::Content(_))));
}

#[test]
fn channel_object_open_rejects_wrong_key() {
    let object_identity = identity(16, 17);
    let encrypted = encrypt_channel_object(
        &object_identity,
        b"only the right key opens this",
        &mut PatternEntropy(50),
    )
    .unwrap();

    let wrong_key = ContentKey::from_secret_bytes(Zeroizing::new([9; 32]));
    let result = open_channel_object(&encrypted.commitment, &encrypted.ciphertext, &wrong_key);
    assert!(matches!(result, Err(ChannelObjectCryptoError::Content(_))));
}

#[test]
fn channel_object_rejects_oversized_plaintext() {
    let object_identity = identity(18, 19);
    let oversized = vec![0_u8; MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES + 1];

    let result = encrypt_channel_object(&object_identity, &oversized, &mut PatternEntropy(60));
    assert!(matches!(
        result,
        Err(ChannelObjectCryptoError::PlaintextTooLarge)
    ));
}

#[test]
fn channel_object_opens_after_detached_key_grant_round_trip() {
    let object_identity = identity(21, 22);
    let plaintext = b"granted to exactly one recipient device";
    let encrypted =
        encrypt_channel_object(&object_identity, plaintext, &mut PatternEntropy(70)).unwrap();

    let grantor = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();

    let aad = ChannelObjectKeyGrantAad {
        version: WireVersion::new(),
        object_commitment_digest: derive_channel_object_commitment_digest(&encrypted.commitment)
            .unwrap(),
        origin_publication_operation_id: RoomOperationId::from_bytes([31; 32]),
        reference_publication_operation_id: RoomOperationId::from_bytes([32; 32]),
        grantor_account_id: AccountId::from_bytes([33; 32]),
        grantor_device_id: grantor.device_id(),
        grantor_device_generation: grantor.generation(),
        grantor_manifest_id: ManifestId::from_bytes([34; 32]),
        target_account_id: AccountId::from_bytes([35; 32]),
        target_device_id: target.device_id(),
        target_device_generation: target.generation(),
        target_manifest_id: ManifestId::from_bytes([36; 32]),
        target_encryption_key_id: target.encryption_key().key_id(),
        recipient_access_grant_operation_id: RoomOperationId::from_bytes([37; 32]),
        grant_sequence: 1,
    };

    let grant = seal_channel_object_key_grant(
        &grantor,
        target.encryption_key().public_key(),
        aad,
        encrypted.content_key(),
        &mut PatternEntropy(100),
    )
    .unwrap();

    let opened_key =
        open_channel_object_key_grant(&target, grantor.signing_key().public_key(), &grant).unwrap();

    let opened =
        open_channel_object(&encrypted.commitment, &encrypted.ciphertext, &opened_key).unwrap();
    assert_eq!(opened, plaintext);
}
