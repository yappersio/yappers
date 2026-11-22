//! R5 push: a device seals its push tokens to the gateway's key, bound to the
//! one mailbox it leaves them with; the gateway opens them, and checks that a
//! wake batch is signed by that mailbox.
//!
//! The registration is HPKE (X25519-HKDF-SHA256, HKDF-SHA256,
//! ChaCha20Poly1305, the suite of the packet key slots) over the canonical
//! plaintext padded to [`PUSH_REGISTRATION_PADDED_BYTES`], with the gateway key
//! id and the mailbox's endpoint id as associated data: a blob that reaches the
//! gateway through any other mailbox does not open.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::IrohEndpointId,
    push::{
        PUSH_GATEWAY_KEY_ID_BYTES, PUSH_REGISTRATION_PADDED_BYTES, PushGatewayKeyId,
        PushRegistrationPlain, PushWakeBatchBody, SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES,
        SealedPushRegistration, SealedPushRegistrationExt, SignedPushWakeBatch,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion, X25519PublicKey},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, EntropySource,
    provider::{
        HpkeRecipientSecret, open_pairing_recovery_payload, seal_pairing_recovery_payload,
        verify_strict,
    },
};

const REGISTRATION_INFO: &[u8] = b"hub.push-registration.v1";
const GATEWAY_KEY_ID_CONTEXT: &str = "hub.push-gateway-key-id.v1";

/// The id a gateway key is named by in registrations.
#[must_use]
pub fn push_gateway_key_id(public_key: X25519PublicKey) -> PushGatewayKeyId {
    let hash = blake3::derive_key(GATEWAY_KEY_ID_CONTEXT, public_key.as_bytes());
    let mut id = [0_u8; PUSH_GATEWAY_KEY_ID_BYTES];
    id.copy_from_slice(&hash[..PUSH_GATEWAY_KEY_ID_BYTES]);
    PushGatewayKeyId(id)
}

/// The gateway's registration key. Only the gateway holds it.
#[derive(Debug)]
pub struct PushGatewaySecret(HpkeRecipientSecret);

impl PushGatewaySecret {
    /// A fresh key from `entropy`.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut ikm = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut ikm[..])?;
        Ok(Self(HpkeRecipientSecret::from_ikm(ikm)))
    }

    /// The key whose secret bytes are `secret`, as [`Self::secret_bytes`] gave them.
    pub fn from_secret_bytes(secret: Zeroizing<[u8; 32]>) -> Result<Self, CryptoError> {
        HpkeRecipientSecret::from_secret_bytes(secret).map(Self)
    }

    #[must_use]
    pub fn secret_bytes(&self) -> Zeroizing<[u8; 32]> {
        self.0.secret_bytes()
    }

    #[must_use]
    pub fn public_key(&self) -> X25519PublicKey {
        self.0.public_key()
    }

    #[must_use]
    pub fn key_id(&self) -> PushGatewayKeyId {
        push_gateway_key_id(self.public_key())
    }
}

fn registration_aad(key_id: PushGatewayKeyId, mailbox: IrohEndpointId) -> Vec<u8> {
    [REGISTRATION_INFO, &key_id.0, mailbox.as_bytes()].concat()
}

/// `plain` sealed to the gateway key `gateway`, for the mailbox `mailbox` only.
pub fn seal_push_registration(
    gateway: X25519PublicKey,
    mailbox: IrohEndpointId,
    plain: &PushRegistrationPlain,
    entropy: &mut impl EntropySource,
) -> Result<SealedPushRegistration, CryptoError> {
    let body = encode_canonical_body(plain).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let length = u16::try_from(body.len()).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut padded = Zeroizing::new(vec![0_u8; PUSH_REGISTRATION_PADDED_BYTES]);
    let end = 2 + body.len();
    if end > PUSH_REGISTRATION_PADDED_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    padded[..2].copy_from_slice(&length.to_be_bytes());
    padded[2..end].copy_from_slice(&body);
    let key_id = push_gateway_key_id(gateway);
    let aad = registration_aad(key_id, mailbox);
    let (hpke_enc, ciphertext) =
        seal_pairing_recovery_payload(gateway, REGISTRATION_INFO, &padded, entropy, |_| Ok(aad))
            .map_err(|_| CryptoError::KeyWrapFailed)?;
    if ciphertext.len() != SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES {
        return Err(CryptoError::KeyWrapFailed);
    }
    Ok(SealedPushRegistration {
        version: WireVersion::new(),
        gateway_key_id: key_id,
        hpke_enc,
        ciphertext: hub_core::bounded::BoundedBytes::new(ciphertext)
            .map_err(|_| CryptoError::KeyWrapFailed)?,
        ext: SealedPushRegistrationExt::default(),
    })
}

/// `sealed`, opened by the gateway key `secret` for the mailbox `mailbox`: a
/// registration sealed to another key, or left with another mailbox, does not
/// open.
pub fn open_push_registration(
    secret: &PushGatewaySecret,
    mailbox: IrohEndpointId,
    sealed: &SealedPushRegistration,
) -> Result<PushRegistrationPlain, CryptoError> {
    if sealed.gateway_key_id != secret.key_id() {
        return Err(CryptoError::SelectorMismatch);
    }
    let padded = open_pairing_recovery_payload(
        &secret.0,
        REGISTRATION_INFO,
        &sealed.hpke_enc,
        sealed.ciphertext.as_slice(),
        &registration_aad(sealed.gateway_key_id, mailbox),
    )
    .map_err(|_| CryptoError::KeyUnwrapFailed)?;
    if padded.len() != PUSH_REGISTRATION_PADDED_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let length = usize::from(u16::from_be_bytes([padded[0], padded[1]]));
    let body = padded
        .get(2..2 + length)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    if padded[2 + length..].iter().any(|byte| *byte != 0) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    decode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)
}

/// The message a mailbox signs for a wake batch whose canonical body is `body`.
#[must_use]
pub fn push_wake_batch_signing_message(body: &[u8]) -> Vec<u8> {
    signature_preimage(SignatureDomain::PushWakeBatch, body)
        .expect("a bounded wake batch fits its signature transcript")
}

/// `signed`'s body, once its signature by the mailbox it names checks out.
pub fn verify_push_wake_batch(
    signed: &SignedPushWakeBatch,
) -> Result<PushWakeBatchBody, CryptoError> {
    let body: PushWakeBatchBody = decode_canonical_body(signed.body.as_slice())
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_strict(
        Ed25519PublicKey::from_bytes(*body.mailbox_endpoint_id.as_bytes()),
        &push_wake_batch_signing_message(signed.body.as_slice()),
        signed.signature,
    )?;
    Ok(body)
}

/// The context every push introduction signature starts with. No canonical
/// transcript starts with it, so an endpoint signature over one can never be
/// taken for another kind.
const PUSH_INTRODUCTION_CONTEXT: &[u8] = b"hub.push-introduction.v1\0";
/// Endpoint id, issue time, nonce and signature before the description.
const PUSH_INTRODUCTION_HEADER_BYTES: usize = 32 + 8 + 16 + 64;

/// A mailbox store's introduction to its push gateway: its signed service
/// description, wrapped in an envelope its endpoint key signs, so only the
/// endpoint's holder can introduce it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushIntroduction<'a> {
    pub endpoint: IrohEndpointId,
    pub issued_at_ms: u64,
    pub nonce: [u8; 16],
    /// The canonical Describe answer.
    pub description: &'a [u8],
}

/// The message `endpoint` signs to introduce its store with `description`.
#[must_use]
pub fn push_introduction_signing_message(
    endpoint: IrohEndpointId,
    issued_at_ms: u64,
    nonce: [u8; 16],
    description: &[u8],
) -> Vec<u8> {
    let mut message = Vec::with_capacity(PUSH_INTRODUCTION_CONTEXT.len() + 32 + 8 + 16 + 32);
    message.extend_from_slice(PUSH_INTRODUCTION_CONTEXT);
    message.extend_from_slice(endpoint.as_bytes());
    message.extend_from_slice(&issued_at_ms.to_be_bytes());
    message.extend_from_slice(&nonce);
    message.extend_from_slice(blake3::hash(description).as_bytes());
    message
}

/// The request body of an introduction: endpoint id, issue time, nonce, the
/// endpoint's signature, then the description.
#[must_use]
pub fn encode_push_introduction(
    introduction: PushIntroduction<'_>,
    signature: Ed25519Signature,
) -> Vec<u8> {
    let mut body =
        Vec::with_capacity(PUSH_INTRODUCTION_HEADER_BYTES + introduction.description.len());
    body.extend_from_slice(introduction.endpoint.as_bytes());
    body.extend_from_slice(&introduction.issued_at_ms.to_be_bytes());
    body.extend_from_slice(&introduction.nonce);
    body.extend_from_slice(signature.as_bytes());
    body.extend_from_slice(introduction.description);
    body
}

/// `body`'s introduction, once its endpoint's signature checks out. Its
/// freshness and its description are the caller's to check.
pub fn verify_push_introduction(body: &[u8]) -> Result<PushIntroduction<'_>, CryptoError> {
    if body.len() <= PUSH_INTRODUCTION_HEADER_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let (header, description) = body.split_at(PUSH_INTRODUCTION_HEADER_BYTES);
    let endpoint: [u8; 32] = header[..32].try_into().expect("32 bytes");
    let issued_at: [u8; 8] = header[32..40].try_into().expect("8 bytes");
    let nonce: [u8; 16] = header[40..56].try_into().expect("16 bytes");
    let signature: [u8; 64] = header[56..].try_into().expect("64 bytes");
    let introduction = PushIntroduction {
        endpoint: IrohEndpointId::from_bytes(endpoint),
        issued_at_ms: u64::from_be_bytes(issued_at),
        nonce,
        description,
    };
    verify_strict(
        Ed25519PublicKey::from_bytes(endpoint),
        &push_introduction_signing_message(
            introduction.endpoint,
            introduction.issued_at_ms,
            nonce,
            description,
        ),
        Ed25519Signature::from_bytes(signature),
    )?;
    Ok(introduction)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        push::{
            PushEnvironment, PushPlatform, PushRegistrationPlainExt, PushWake,
            PushWakeBatchBodyExt, PushWakeClass,
        },
        wire::Ed25519Signature,
    };

    use super::*;

    /// Deterministic entropy for the tests.
    struct Counter(u8);

    impl EntropySource for Counter {
        fn fill(&mut self, output: &mut [u8]) -> Result<(), crate::EntropyError> {
            for byte in output {
                self.0 = self.0.wrapping_add(1);
                *byte = self.0;
            }
            Ok(())
        }
    }

    fn plain(token_len: usize, voip: bool) -> PushRegistrationPlain {
        tagged_plain(token_len, voip, None)
    }

    fn tagged_plain(
        token_len: usize,
        voip: bool,
        route_key: Option<[u8; hub_core::push::PUSH_ROUTE_KEY_BYTES]>,
    ) -> PushRegistrationPlain {
        PushRegistrationPlain {
            version: WireVersion::new(),
            platform: if voip {
                PushPlatform::APNS
            } else {
                PushPlatform::FCM
            },
            environment: PushEnvironment::PRODUCTION,
            token: BoundedBytes::new(vec![0x41; token_len]).unwrap(),
            voip_token: voip.then(|| BoundedBytes::new(vec![0x42; 32]).unwrap()),
            created_at_ms: 1_700_000_000_000,
            ext: PushRegistrationPlainExt {
                route_key,
                ..Default::default()
            },
        }
    }

    /// FC-09: these strings cross the app/gateway process and version boundary.
    #[test]
    fn push_context_strings_are_exact() {
        assert_eq!(REGISTRATION_INFO, b"hub.push-registration.v1");
        assert_eq!(GATEWAY_KEY_ID_CONTEXT, "hub.push-gateway-key-id.v1");
    }

    #[test]
    fn a_registration_opens_only_at_its_gateway_for_its_mailbox() {
        let gateway = PushGatewaySecret::generate(&mut Counter(1)).unwrap();
        let other = PushGatewaySecret::generate(&mut Counter(90)).unwrap();
        let mailbox = IrohEndpointId::from_bytes([7; 32]);
        let fcm = plain(163, false);
        let sealed =
            seal_push_registration(gateway.public_key(), mailbox, &fcm, &mut Counter(3)).unwrap();
        assert_eq!(sealed.gateway_key_id, gateway.key_id());
        assert_eq!(
            open_push_registration(&gateway, mailbox, &sealed).unwrap(),
            fcm
        );
        assert!(
            open_push_registration(&gateway, IrohEndpointId::from_bytes([8; 32]), &sealed).is_err(),
            "another mailbox cannot use it"
        );
        assert!(open_push_registration(&other, mailbox, &sealed).is_err());

        let restored = PushGatewaySecret::from_secret_bytes(gateway.secret_bytes()).unwrap();
        assert_eq!(restored.key_id(), gateway.key_id());
        assert_eq!(
            open_push_registration(&restored, mailbox, &sealed).unwrap(),
            fcm
        );
    }

    #[test]
    fn maximal_tokens_fit_the_padded_registration() {
        use hub_core::push::{MAX_PUSH_TOKEN_BYTES, MAX_PUSH_VOIP_TOKEN_BYTES};
        let gateway = PushGatewaySecret::generate(&mut Counter(1)).unwrap();
        let mailbox = IrohEndpointId::from_bytes([7; 32]);
        let plain = PushRegistrationPlain {
            version: WireVersion::new(),
            platform: PushPlatform::APNS,
            environment: PushEnvironment::PRODUCTION,
            token: BoundedBytes::new(vec![0x51; MAX_PUSH_TOKEN_BYTES]).unwrap(),
            voip_token: Some(BoundedBytes::new(vec![0x52; MAX_PUSH_VOIP_TOKEN_BYTES]).unwrap()),
            created_at_ms: 1_700_000_000_000,
            ext: PushRegistrationPlainExt::default(),
        };
        let sealed =
            seal_push_registration(gateway.public_key(), mailbox, &plain, &mut Counter(3)).unwrap();
        assert_eq!(
            sealed.ciphertext.len(),
            SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES
        );
        assert_eq!(
            open_push_registration(&gateway, mailbox, &sealed).unwrap(),
            plain
        );
    }

    #[test]
    fn every_registration_seals_to_one_length() {
        let gateway = PushGatewaySecret::generate(&mut Counter(1)).unwrap();
        let mailbox = IrohEndpointId::from_bytes([7; 32]);
        let apns = seal_push_registration(
            gateway.public_key(),
            mailbox,
            &plain(32, true),
            &mut Counter(5),
        )
        .unwrap();
        let fcm = seal_push_registration(
            gateway.public_key(),
            mailbox,
            &plain(163, false),
            &mut Counter(6),
        )
        .unwrap();
        assert_eq!(apns.ciphertext.len(), fcm.ciphertext.len());
        assert!(
            seal_push_registration(
                gateway.public_key(),
                mailbox,
                &plain(200, true),
                &mut Counter(7)
            )
            .is_ok()
        );
    }

    /// P12: the route key is inside the plaintext, so the padded ciphertext
    /// keeps one length and the opened registration carries the key back.
    #[test]
    fn a_route_key_keeps_the_sealed_length_and_opens() {
        let gateway = PushGatewaySecret::generate(&mut Counter(1)).unwrap();
        let mailbox = IrohEndpointId::from_bytes([7; 32]);
        let route_key = [0x12; hub_core::push::PUSH_ROUTE_KEY_BYTES];
        let without = seal_push_registration(
            gateway.public_key(),
            mailbox,
            &plain(200, false),
            &mut Counter(8),
        )
        .unwrap();
        let tagged = seal_push_registration(
            gateway.public_key(),
            mailbox,
            &tagged_plain(200, false, Some(route_key)),
            &mut Counter(9),
        )
        .unwrap();
        assert_eq!(without.ciphertext.len(), tagged.ciphertext.len());
        assert_eq!(
            open_push_registration(&gateway, mailbox, &tagged)
                .unwrap()
                .ext
                .route_key,
            Some(route_key)
        );
    }

    #[test]
    fn a_wake_batch_verifies_only_with_its_mailboxes_signature() {
        let signer = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let gateway = PushGatewaySecret::generate(&mut Counter(1)).unwrap();
        let mailbox = IrohEndpointId::from_bytes(signer.verifying_key().to_bytes());
        let registration = seal_push_registration(
            gateway.public_key(),
            mailbox,
            &plain(32, true),
            &mut Counter(2),
        )
        .unwrap();
        let body = PushWakeBatchBody {
            version: WireVersion::new(),
            mailbox_endpoint_id: mailbox,
            issued_at_ms: 1_700_000_000_000,
            nonce: [1; 16],
            wakes: BoundedVec::new(vec![PushWake {
                class: PushWakeClass::CALL,
                registration,
            }])
            .unwrap(),
            ext: PushWakeBatchBodyExt::default(),
        };
        let bytes = encode_canonical_body(&body).unwrap();
        let signature =
            ed25519_dalek::Signer::sign(&signer, &push_wake_batch_signing_message(&bytes));
        let signed = SignedPushWakeBatch {
            version: WireVersion::new(),
            body: BoundedBytes::new(bytes).unwrap(),
            signature: Ed25519Signature::from_bytes(signature.to_bytes()),
        };
        assert_eq!(verify_push_wake_batch(&signed).unwrap(), body);
        let mut forged = signed;
        forged.signature = Ed25519Signature::from_bytes([3; 64]);
        assert!(verify_push_wake_batch(&forged).is_err());
    }
}
