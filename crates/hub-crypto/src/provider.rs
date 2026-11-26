//! Private bindings to selected cryptographic implementations.

use std::{convert::Infallible, fmt};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey, ed25519::Signature};
use hpke::{
    Deserializable, Kem, OpModeR, OpModeS, PskBundle, Serializable,
    aead::ChaCha20Poly1305 as HpkeChaCha20Poly1305, kdf::HkdfSha256, kem::X25519HkdfSha256,
};
use hub_core::wire::{Ed25519PublicKey, Ed25519Signature, X25519PublicKey};
use rand_core::{CryptoRng, TryCryptoRng, TryRng};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{CryptoError, EntropySource};

const HPKE_KEY_SLOT_INFO: &[u8] = b"hub.hpke-key-slot.v1";

pub(crate) struct SigningSecret(SigningKey);

// ed25519-dalek's "zeroize" feature gives SigningKey a zeroizing Drop.
impl ZeroizeOnDrop for SigningSecret {}

// The real field type: if ed25519-dalek's zeroize feature went away, this would not compile.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<SigningKey>();
};

impl SigningSecret {
    pub(crate) fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningKey::from_bytes(&seed))
    }

    pub(crate) fn public_key(&self) -> Ed25519PublicKey {
        Ed25519PublicKey::from_bytes(self.0.verifying_key().to_bytes())
    }

    pub(crate) fn sign(&self, message: &[u8]) -> Ed25519Signature {
        Ed25519Signature::from_bytes(self.0.sign(message).to_bytes())
    }

    pub(crate) fn seed_bytes(&self) -> Zeroizing<[u8; 32]> {
        let mut output = Zeroizing::new([0_u8; 32]);
        output.copy_from_slice(self.0.as_bytes());
        output
    }
}

impl fmt::Debug for SigningSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SigningSecret([REDACTED])")
    }
}

pub(crate) fn verify_strict(
    public_key: Ed25519PublicKey,
    message: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    let verifying_key = VerifyingKey::from_bytes(public_key.as_bytes())
        .map_err(|_| CryptoError::InvalidPublicKey)?;
    let signature = Signature::from_bytes(signature.as_bytes());
    verifying_key
        .verify_strict(message, &signature)
        .map_err(|_| CryptoError::InvalidSignature)
}

pub(crate) struct HpkeRecipientSecret {
    secret_key: Zeroizing<[u8; 32]>,
    public_key: X25519PublicKey,
}

// The secret is a Zeroizing buffer; the public key is not secret.
impl ZeroizeOnDrop for HpkeRecipientSecret {}

// The real secret field type; the public key is not claimed.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<Zeroizing<[u8; 32]>>();
};

impl HpkeRecipientSecret {
    pub(crate) fn from_ikm(ikm: Zeroizing<[u8; 32]>) -> Self {
        let (secret_key, public_key) = X25519HkdfSha256::derive_keypair(&ikm[..]);

        let mut secret_bytes = Zeroizing::new([0_u8; 32]);
        secret_key.write_exact(&mut secret_bytes[..]);

        let mut public_bytes = [0_u8; 32];
        public_key.write_exact(&mut public_bytes);

        Self {
            secret_key: secret_bytes,
            public_key: X25519PublicKey::from_bytes(public_bytes),
        }
    }

    pub(crate) fn public_key(&self) -> X25519PublicKey {
        self.public_key
    }

    pub(crate) fn from_secret_bytes(secret_key: Zeroizing<[u8; 32]>) -> Result<Self, CryptoError> {
        let secret = <X25519HkdfSha256 as Kem>::PrivateKey::from_bytes(&secret_key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?;
        let public = X25519HkdfSha256::sk_to_pk(&secret);
        let mut public_bytes = [0_u8; 32];
        public.write_exact(&mut public_bytes);
        Ok(Self {
            secret_key,
            public_key: X25519PublicKey::from_bytes(public_bytes),
        })
    }

    pub(crate) fn secret_bytes(&self) -> Zeroizing<[u8; 32]> {
        let mut output = Zeroizing::new([0_u8; 32]);
        output.copy_from_slice(&self.secret_key[..]);
        output
    }

    pub(crate) fn validate_keypair(&self) -> Result<(), CryptoError> {
        let secret_key = self.secret_key()?;
        let public_key = X25519HkdfSha256::sk_to_pk(&secret_key);
        let mut public_bytes = [0_u8; 32];
        public_key.write_exact(&mut public_bytes);
        if public_bytes == *self.public_key.as_bytes() {
            Ok(())
        } else {
            Err(CryptoError::EncryptionKeyConstructionFailed)
        }
    }

    pub(crate) fn secret_key(&self) -> Result<<X25519HkdfSha256 as Kem>::PrivateKey, CryptoError> {
        <X25519HkdfSha256 as Kem>::PrivateKey::from_bytes(&self.secret_key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)
    }
}

impl fmt::Debug for HpkeRecipientSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HpkeRecipientSecret([REDACTED])")
    }
}

pub(crate) fn wrap_content_key(
    recipient_public_key: X25519PublicKey,
    content_key: &[u8; 32],
    aad: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], [u8; 48]), CryptoError> {
    wrap_key_with_info(
        recipient_public_key,
        content_key,
        HPKE_KEY_SLOT_INFO,
        aad,
        entropy,
    )
}

pub(crate) fn wrap_key_with_info(
    recipient_public_key: X25519PublicKey,
    key: &[u8; 32],
    info: &[u8],
    aad: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], [u8; 48]), CryptoError> {
    let mut rng_seed = Zeroizing::new([0_u8; 32]);
    entropy.fill(&mut rng_seed[..])?;
    let mut rng = PreseededHpkeRng::new(rng_seed);
    let result = hpke_seal_with_rng(recipient_public_key, info, key, aad, &mut rng);
    if !rng.used_exactly() {
        return Err(CryptoError::KeyWrapFailed);
    }
    let (encapsulated_key, ciphertext) = result?;
    let ciphertext = ciphertext
        .try_into()
        .map_err(|_| CryptoError::KeyWrapFailed)?;
    Ok((encapsulated_key, ciphertext))
}

/// Hands HPKE exactly its 32 bytes of ephemeral key input. A request past them gets zeros and
/// marks the RNG overrun, so the caller refuses the result instead of the process panicking.
struct PreseededHpkeRng {
    bytes: Zeroizing<[u8; 32]>,
    cursor: usize,
    overrun: bool,
}

impl PreseededHpkeRng {
    fn new(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self {
            bytes,
            cursor: 0,
            overrun: false,
        }
    }

    /// Whether HPKE took exactly the seeded bytes, no fewer and no more.
    fn used_exactly(&self) -> bool {
        !self.overrun && self.cursor == self.bytes.len()
    }
}

impl TryRng for PreseededHpkeRng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = [0_u8; 4];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = [0_u8; 8];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
        let end = self.cursor.saturating_add(destination.len());
        if end > self.bytes.len() {
            self.overrun = true;
            destination.fill(0);
            return Ok(());
        }
        destination.copy_from_slice(&self.bytes[self.cursor..end]);
        self.bytes[self.cursor..end].zeroize();
        self.cursor = end;
        Ok(())
    }
}

impl TryCryptoRng for PreseededHpkeRng {}

pub(crate) fn unwrap_content_key(
    recipient_secret: &HpkeRecipientSecret,
    encapsulated_key: &[u8; 32],
    wrapped_key: &[u8; 48],
    aad: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    unwrap_key_with_info(
        recipient_secret,
        encapsulated_key,
        wrapped_key,
        HPKE_KEY_SLOT_INFO,
        aad,
    )
}

/// P-KEY-BUNDLE: wraps `first` and, when given, `second` to one recipient in
/// one HPKE context: `first` as its first message (sequence 0), `second` as
/// its second (sequence 1), both under `aad`, so the second key costs no
/// second encapsulation.
#[expect(
    clippy::type_complexity,
    reason = "The two ciphertexts share one encapsulation; the second key is optional."
)]
pub(crate) fn wrap_two_keys_with_info(
    recipient_public_key: X25519PublicKey,
    first: &[u8; 32],
    second: Option<&[u8; 32]>,
    info: &[u8],
    aad: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], [u8; 48], Option<[u8; 48]>), CryptoError> {
    let public_key =
        <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(recipient_public_key.as_bytes())
            .map_err(|_| CryptoError::KeyWrapFailed)?;
    let mut rng_seed = Zeroizing::new([0_u8; 32]);
    entropy.fill(&mut rng_seed[..])?;
    let mut rng = PreseededHpkeRng::new(rng_seed);
    let (encapsulated_key, mut sender) = hpke::setup_sender_with_rng::<
        HpkeChaCha20Poly1305,
        HkdfSha256,
        X25519HkdfSha256,
    >(&OpModeS::Base, &public_key, info, &mut rng)
    .map_err(|_| CryptoError::KeyWrapFailed)?;
    if !rng.used_exactly() {
        return Err(CryptoError::KeyWrapFailed);
    }
    let mut seal = |key: &[u8; 32]| -> Result<[u8; 48], CryptoError> {
        sender
            .seal(key, aad)
            .map_err(|_| CryptoError::KeyWrapFailed)?
            .try_into()
            .map_err(|_| CryptoError::KeyWrapFailed)
    };
    let wrapped_first = seal(first)?;
    let wrapped_second = second.map(&mut seal).transpose()?;
    let mut encapsulated_bytes = [0_u8; 32];
    encapsulated_key.write_exact(&mut encapsulated_bytes);
    Ok((encapsulated_bytes, wrapped_first, wrapped_second))
}

/// Opens what [`wrap_two_keys_with_info`] wrapped: the first key, and the
/// second when `wrapped_second` is given.
#[expect(
    clippy::type_complexity,
    reason = "The optional second key shares the first key's authenticated HPKE context."
)]
pub(crate) fn unwrap_two_keys_with_info(
    recipient_secret: &HpkeRecipientSecret,
    encapsulated_key: &[u8; 32],
    wrapped_first: &[u8; 48],
    wrapped_second: Option<&[u8; 48]>,
    info: &[u8],
    aad: &[u8],
) -> Result<(Zeroizing<[u8; 32]>, Option<Zeroizing<[u8; 32]>>), CryptoError> {
    let secret_key = recipient_secret.secret_key()?;
    let encapsulated_key = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(encapsulated_key)
        .map_err(|_| CryptoError::KeyUnwrapFailed)?;
    let mut receiver = hpke::setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
        &OpModeR::Base,
        &secret_key,
        &encapsulated_key,
        info,
    )
    .map_err(|_| CryptoError::KeyUnwrapFailed)?;
    let mut open = |wrapped: &[u8; 48]| -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        let plaintext = Zeroizing::new(
            receiver
                .open(wrapped, aad)
                .map_err(|_| CryptoError::KeyUnwrapFailed)?,
        );
        let mut key = Zeroizing::new([0_u8; 32]);
        if plaintext.len() != key.len() {
            return Err(CryptoError::KeyUnwrapFailed);
        }
        key.copy_from_slice(&plaintext);
        Ok(key)
    };
    let first = open(wrapped_first)?;
    let second = wrapped_second.map(&mut open).transpose()?;
    Ok((first, second))
}

pub(crate) fn unwrap_key_with_info(
    recipient_secret: &HpkeRecipientSecret,
    encapsulated_key: &[u8; 32],
    wrapped_key: &[u8; 48],
    info: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let secret_key = recipient_secret.secret_key()?;
    let encapsulated_key = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(encapsulated_key)
        .map_err(|_| CryptoError::KeyUnwrapFailed)?;
    let plaintext = Zeroizing::new(
        hpke::single_shot_open::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            &secret_key,
            &encapsulated_key,
            info,
            wrapped_key,
            aad,
        )
        .map_err(|_| CryptoError::KeyUnwrapFailed)?,
    );
    if plaintext.len() != 32 {
        return Err(CryptoError::KeyUnwrapFailed);
    }
    let mut content_key = [0_u8; 32];
    content_key.copy_from_slice(&plaintext);
    Ok(Zeroizing::new(content_key))
}

pub(crate) fn validate_hpke_public_key(public_key: X25519PublicKey) -> Result<(), CryptoError> {
    let encapsulated_key =
        <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(public_key.as_bytes())
            .map_err(|_| CryptoError::InvalidPublicKey)?;
    let (validation_secret, _) = X25519HkdfSha256::derive_keypair(&[0x42_u8; 32]);
    X25519HkdfSha256::decap(&validation_secret, None, &encapsulated_key)
        .map(|_| ())
        .map_err(|_| CryptoError::InvalidPublicKey)
}

fn hpke_seal_with_rng(
    recipient_public_key: X25519PublicKey,
    info: &[u8],
    plaintext: &[u8],
    aad: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<([u8; 32], Vec<u8>), CryptoError> {
    let public_key =
        <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(recipient_public_key.as_bytes())
            .map_err(|_| CryptoError::KeyWrapFailed)?;
    let (encapsulated_key, ciphertext) = hpke::single_shot_seal_with_rng::<
        HpkeChaCha20Poly1305,
        HkdfSha256,
        X25519HkdfSha256,
    >(
        &OpModeS::Base, &public_key, info, plaintext, aad, rng
    )
    .map_err(|_| CryptoError::KeyWrapFailed)?;

    let mut encapsulated_bytes = [0_u8; 32];
    encapsulated_key.write_exact(&mut encapsulated_bytes);
    Ok((encapsulated_bytes, ciphertext))
}

pub(crate) fn seal_pairing_recovery_payload(
    recipient_public_key: X25519PublicKey,
    info: &[u8],
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
    aad_for_encapsulation: impl FnOnce(&[u8; 32]) -> Result<Vec<u8>, CryptoError>,
) -> Result<([u8; 32], Vec<u8>), CryptoError> {
    let public_key =
        <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(recipient_public_key.as_bytes())
            .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let mut rng_seed = Zeroizing::new([0_u8; 32]);
    entropy.fill(&mut rng_seed[..])?;
    let mut rng = PreseededHpkeRng::new(rng_seed);
    let (encapsulated_key, mut sender) = hpke::setup_sender_with_rng::<
        HpkeChaCha20Poly1305,
        HkdfSha256,
        X25519HkdfSha256,
    >(&OpModeS::Base, &public_key, info, &mut rng)
    .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    if !rng.used_exactly() {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    let mut encapsulated_bytes = [0_u8; 32];
    encapsulated_key.write_exact(&mut encapsulated_bytes);
    let aad = aad_for_encapsulation(&encapsulated_bytes)?;
    let ciphertext = sender
        .seal(plaintext, &aad)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    Ok((encapsulated_bytes, ciphertext))
}

pub(crate) fn open_pairing_recovery_payload(
    recipient_secret: &HpkeRecipientSecret,
    info: &[u8],
    encapsulated_key: &[u8; 32],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    let secret_key = recipient_secret
        .secret_key()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let encapsulated_key = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(encapsulated_key)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    hpke::single_shot_open::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
        &OpModeR::Base,
        &secret_key,
        &encapsulated_key,
        info,
        ciphertext,
        aad,
    )
    .map(Zeroizing::new)
    .map_err(|_| CryptoError::PairingRecoveryFailed)
}

pub(crate) fn seal_pairing_psk_confirmation(
    recipient_public_key: X25519PublicKey,
    psk: &[u8; 32],
    psk_id: &[u8; 16],
    info: &[u8],
    plaintext: &[u8; 32],
    aad: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], [u8; 48]), CryptoError> {
    let (encapsulated_key, ciphertext) = seal_pairing_psk_payload(
        recipient_public_key,
        psk,
        psk_id,
        info,
        plaintext,
        aad,
        entropy,
    )?;
    let ciphertext = ciphertext
        .try_into()
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    Ok((encapsulated_key, ciphertext))
}

pub(crate) fn seal_pairing_psk_payload(
    recipient_public_key: X25519PublicKey,
    psk: &[u8; 32],
    psk_id: &[u8; 16],
    info: &[u8],
    plaintext: &[u8],
    aad: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], Vec<u8>), CryptoError> {
    validate_pairing_psk_info(info, psk_id)?;
    let public_key =
        <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(recipient_public_key.as_bytes())
            .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let psk_bundle =
        PskBundle::new(psk, psk_id).map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let mut rng_seed = Zeroizing::new([0_u8; 32]);
    entropy.fill(&mut rng_seed[..])?;
    let mut rng = PreseededHpkeRng::new(rng_seed);
    let (encapsulated_key, mut sender) = hpke::setup_sender_with_rng::<
        HpkeChaCha20Poly1305,
        HkdfSha256,
        X25519HkdfSha256,
    >(
        &OpModeS::Psk(psk_bundle), &public_key, info, &mut rng
    )
    .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    if !rng.used_exactly() {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    let ciphertext = sender
        .seal(plaintext, aad)
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let mut encapsulated_bytes = [0_u8; 32];
    encapsulated_key.write_exact(&mut encapsulated_bytes);
    Ok((encapsulated_bytes, ciphertext))
}

pub(crate) fn open_pairing_psk_confirmation(
    recipient_secret: &HpkeRecipientSecret,
    psk: &[u8; 32],
    psk_id: &[u8; 16],
    info: &[u8],
    encapsulated_key: &[u8; 32],
    ciphertext: &[u8; 48],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    open_pairing_psk_payload(
        recipient_secret,
        psk,
        psk_id,
        info,
        encapsulated_key,
        ciphertext,
        aad,
    )
}

pub(crate) fn open_pairing_psk_payload(
    recipient_secret: &HpkeRecipientSecret,
    psk: &[u8; 32],
    psk_id: &[u8; 16],
    info: &[u8],
    encapsulated_key: &[u8; 32],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    validate_pairing_psk_info(info, psk_id)?;
    let secret_key = recipient_secret.secret_key()?;
    let encapsulated_key = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(encapsulated_key)
        .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let psk_bundle =
        PskBundle::new(psk, psk_id).map_err(|_| CryptoError::PairingConfirmationFailed)?;
    let mut receiver = hpke::setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
        &OpModeR::Psk(psk_bundle),
        &secret_key,
        &encapsulated_key,
        info,
    )
    .map_err(|_| CryptoError::PairingConfirmationFailed)?;
    receiver
        .open(ciphertext, aad)
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::PairingConfirmationFailed)
}

fn validate_pairing_psk_info(info: &[u8], psk_id: &[u8; 16]) -> Result<(), CryptoError> {
    let schedule_input = info
        .len()
        .checked_add(psk_id.len())
        .and_then(|length| length.checked_add(5))
        .ok_or(CryptoError::PairingConfirmationFailed)?;
    if schedule_input >= usize::from(u16::MAX) {
        return Err(CryptoError::PairingConfirmationFailed);
    }
    Ok(())
}

pub(crate) fn seal_payload(
    content_key: &[u8; 32],
    nonce: &[u8; 24],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new_from_slice(content_key)
        .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
    cipher
        .encrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::PayloadEncryptionFailed)
}

pub(crate) fn open_payload(
    content_key: &[u8; 32],
    nonce: &[u8; 24],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new_from_slice(content_key)
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    cipher
        .decrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::PayloadDecryptionFailed)
}

/// Yapps host key: an X25519 key pair from `ikm`, the KEM's own derivation. Returns the public
/// key and the secret.
pub(crate) fn x25519_keypair_from_ikm(ikm: &[u8; 32]) -> ([u8; 32], Zeroizing<[u8; 32]>) {
    let (secret_key, public_key) = X25519HkdfSha256::derive_keypair(&ikm[..]);
    let mut secret = Zeroizing::new([0_u8; 32]);
    secret_key.write_exact(&mut secret[..]);
    let mut public = [0_u8; 32];
    public_key.write_exact(&mut public);
    (public, secret)
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::{
        HkdfSha256, HpkeChaCha20Poly1305, HpkeRecipientSecret, SigningSecret, X25519HkdfSha256,
        open_payload, seal_payload, unwrap_content_key, verify_strict, wrap_content_key,
    };
    use hpke::{
        Kem, OpModeR, OpModeS, PskBundle, Serializable, setup_receiver, setup_sender_with_rng,
    };
    use hub_core::wire::{Ed25519PublicKey, Ed25519Signature};
    use rand_core::{TryCryptoRng, TryRng};
    use zeroize::Zeroizing;

    use crate::{EntropyError, EntropySource};

    const HPKE_VECTOR: &str =
        include_str!("../../../testdata/crypto-v1/rfc9180-base-x25519-sha256-chacha.txt");
    const HPKE_PSK_VECTOR: &str =
        include_str!("../../../testdata/crypto-v1/rfc9180-psk-x25519-sha256-chacha.txt");
    const ED25519_VECTOR: &str =
        include_str!("../../../testdata/crypto-v1/rfc8032-ed25519-test-1.txt");

    #[test]
    fn rfc8032_test_one_and_strict_tamper_rejection() {
        let seed = Zeroizing::new(decode_hex_in(ED25519_VECTOR, "seed").try_into().unwrap());
        let expected_public = Ed25519PublicKey::from_bytes(
            decode_hex_in(ED25519_VECTOR, "public_key")
                .try_into()
                .unwrap(),
        );
        let expected_signature = Ed25519Signature::from_bytes(
            decode_hex_in(ED25519_VECTOR, "signature")
                .try_into()
                .unwrap(),
        );
        let message = decode_hex_in(ED25519_VECTOR, "message");

        let signing_key = SigningSecret::from_seed(seed);
        assert_eq!(signing_key.public_key(), expected_public);
        assert_eq!(signing_key.sign(&message), expected_signature);
        verify_strict(expected_public, &message, expected_signature).unwrap();

        let mut tampered = expected_signature.into_bytes();
        tampered[63] ^= 1;
        assert!(
            verify_strict(
                expected_public,
                &message,
                Ed25519Signature::from_bytes(tampered)
            )
            .is_err()
        );

        let weak_public = Ed25519PublicKey::from_bytes([
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0,
        ]);
        assert!(verify_strict(weak_public, &message, expected_signature).is_err());

        let mut non_canonical = expected_signature.into_bytes();
        non_canonical[32..].fill(0xff);
        assert!(
            verify_strict(
                expected_public,
                &message,
                Ed25519Signature::from_bytes(non_canonical)
            )
            .is_err()
        );
    }

    #[test]
    fn rfc9180_base_mode_vector_matches_setup_seal_open_and_export() {
        let ikm_r = decode_hex_field("ikm_r");
        let ikm_e = decode_hex_field("ikm_e");
        let info = decode_hex_field("info");
        let aad = decode_hex_field("aad");
        let plaintext = decode_hex_field("plaintext");
        let (secret_key, public_key) = X25519HkdfSha256::derive_keypair(&ikm_r);
        assert_eq!(public_key.to_bytes().as_slice(), decode_hex_field("pk_r"));

        let mut rng = ExactRng::new(ikm_e);
        let (encapsulated_key, mut sender) = setup_sender_with_rng::<
            HpkeChaCha20Poly1305,
            HkdfSha256,
            X25519HkdfSha256,
        >(&OpModeS::Base, &public_key, &info, &mut rng)
        .unwrap();
        assert_eq!(
            encapsulated_key.to_bytes().as_slice(),
            decode_hex_field("enc")
        );

        let ciphertext = sender.seal(&plaintext, &aad).unwrap();
        assert_eq!(ciphertext, decode_hex_field("ciphertext"));
        let mut sender_export = [0_u8; 32];
        sender.export(&[], &mut sender_export).unwrap();
        assert_eq!(sender_export.as_slice(), decode_hex_field("exported_value"));

        let mut receiver = setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            &secret_key,
            &encapsulated_key,
            &info,
        )
        .unwrap();
        assert_eq!(receiver.open(&ciphertext, &aad).unwrap(), plaintext);
        let mut receiver_export = [0_u8; 32];
        receiver.export(&[], &mut receiver_export).unwrap();
        assert_eq!(receiver_export, sender_export);

        let mut wrong_info_receiver =
            setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
                &OpModeR::Base,
                &secret_key,
                &encapsulated_key,
                b"wrong info",
            )
            .unwrap();
        assert!(wrong_info_receiver.open(&ciphertext, &aad).is_err());
        assert_eq!(rng.remaining(), 0);
    }

    #[test]
    fn rfc9180_psk_mode_vector_matches_setup_seal_open_and_export() {
        let ikm_r = decode_hex_in(HPKE_PSK_VECTOR, "ikm_r");
        let ikm_e = decode_hex_in(HPKE_PSK_VECTOR, "ikm_e");
        let psk = decode_hex_in(HPKE_PSK_VECTOR, "psk");
        let psk_id = decode_hex_in(HPKE_PSK_VECTOR, "psk_id");
        let info = decode_hex_in(HPKE_PSK_VECTOR, "info");
        let aad = decode_hex_in(HPKE_PSK_VECTOR, "aad");
        let plaintext = decode_hex_in(HPKE_PSK_VECTOR, "plaintext");
        let (secret_key, public_key) = X25519HkdfSha256::derive_keypair(&ikm_r);
        assert_eq!(
            public_key.to_bytes().as_slice(),
            decode_hex_in(HPKE_PSK_VECTOR, "pk_r")
        );

        let mut rng = ExactRng::new(ikm_e);
        let sender_bundle = PskBundle::new(&psk, &psk_id).unwrap();
        let (encapsulated_key, mut sender) =
            setup_sender_with_rng::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
                &OpModeS::Psk(sender_bundle),
                &public_key,
                &info,
                &mut rng,
            )
            .unwrap();
        assert_eq!(
            encapsulated_key.to_bytes().as_slice(),
            decode_hex_in(HPKE_PSK_VECTOR, "enc")
        );
        let ciphertext = sender.seal(&plaintext, &aad).unwrap();
        assert_eq!(ciphertext, decode_hex_in(HPKE_PSK_VECTOR, "ciphertext"));
        let mut sender_export = [0_u8; 32];
        sender.export(&[], &mut sender_export).unwrap();
        assert_eq!(
            sender_export.as_slice(),
            decode_hex_in(HPKE_PSK_VECTOR, "exported_value")
        );

        let receiver_bundle = PskBundle::new(&psk, &psk_id).unwrap();
        let mut receiver = setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Psk(receiver_bundle),
            &secret_key,
            &encapsulated_key,
            &info,
        )
        .unwrap();
        assert_eq!(receiver.open(&ciphertext, &aad).unwrap(), plaintext);
        let mut receiver_export = [0_u8; 32];
        receiver.export(&[], &mut receiver_export).unwrap();
        assert_eq!(receiver_export, sender_export);

        let wrong_psk = [0x55_u8; 32];
        let wrong_bundle = PskBundle::new(&wrong_psk, &psk_id).unwrap();
        let mut wrong_receiver =
            setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
                &OpModeR::Psk(wrong_bundle),
                &secret_key,
                &encapsulated_key,
                &info,
            )
            .unwrap();
        assert!(wrong_receiver.open(&ciphertext, &aad).is_err());
        assert_eq!(rng.remaining(), 0);
    }

    #[test]
    fn hub_hpke_and_xchacha_boundaries_reject_wrong_keys_aad_and_tamper() {
        let recipient = HpkeRecipientSecret::from_ikm(Zeroizing::new([1_u8; 32]));
        let other = HpkeRecipientSecret::from_ikm(Zeroizing::new([2_u8; 32]));
        let content_key = [3_u8; 32];
        let mut entropy = FillEntropy(4);
        let (encapsulated_key, wrapped_key) = wrap_content_key(
            recipient.public_key(),
            &content_key,
            b"slot aad",
            &mut entropy,
        )
        .unwrap();
        assert_eq!(
            &*unwrap_content_key(&recipient, &encapsulated_key, &wrapped_key, b"slot aad").unwrap(),
            &content_key
        );
        assert!(
            unwrap_content_key(&recipient, &encapsulated_key, &wrapped_key, b"wrong aad").is_err()
        );
        assert!(unwrap_content_key(&other, &encapsulated_key, &wrapped_key, b"slot aad").is_err());

        let nonce = [5_u8; 24];
        let ciphertext = seal_payload(&content_key, &nonce, b"payload", b"payload aad").unwrap();
        assert_eq!(
            open_payload(&content_key, &nonce, &ciphertext, b"payload aad").unwrap(),
            b"payload"
        );
        assert!(open_payload(&content_key, &nonce, &ciphertext, b"wrong aad").is_err());
        let mut tampered = ciphertext;
        tampered[0] ^= 1;
        assert!(open_payload(&content_key, &nonce, &tampered, b"payload aad").is_err());
    }

    struct ExactRng {
        bytes: Vec<u8>,
        cursor: usize,
    }

    impl ExactRng {
        fn new(bytes: Vec<u8>) -> Self {
            Self { bytes, cursor: 0 }
        }

        fn remaining(&self) -> usize {
            self.bytes.len() - self.cursor
        }
    }

    impl TryRng for ExactRng {
        type Error = Infallible;

        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            let mut bytes = [0_u8; 4];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }

        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            let mut bytes = [0_u8; 8];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u64::from_le_bytes(bytes))
        }

        fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
            let end = self.cursor + destination.len();
            assert!(end <= self.bytes.len());
            destination.copy_from_slice(&self.bytes[self.cursor..end]);
            self.cursor = end;
            Ok(())
        }
    }

    impl TryCryptoRng for ExactRng {}

    struct FillEntropy(u8);

    impl EntropySource for FillEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn field_in<'a>(document: &'a str, name: &str) -> &'a str {
        document
            .lines()
            .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
            .map(|(_, value)| value)
            .unwrap()
    }

    fn decode_hex_field(name: &str) -> Vec<u8> {
        decode_hex_in(HPKE_VECTOR, name)
    }

    fn decode_hex_in(document: &str, name: &str) -> Vec<u8> {
        data_encoding::HEXLOWER
            .decode(field_in(document, name).as_bytes())
            .unwrap()
    }
}
