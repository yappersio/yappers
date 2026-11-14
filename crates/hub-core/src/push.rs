//! The content-free wake push (R5): what a device leaves with its mailbox so
//! the mailbox can have it woken while it is offline, and what a mailbox asks
//! of the push gateway that holds the Apple and Google credentials.
//!
//! A device seals its push tokens to the gateway's key, pinned in the app
//! build ([`SealedPushRegistration`]), bound to the one mailbox it gives them
//! to: the mailbox stores and forwards an opaque blob of constant length, and
//! only the gateway reads the tokens. A wake names no sender and carries no
//! content, only its [`PushWakeClass`]. Push is an accelerator: without a
//! gateway, a mailbox serves exactly as it does without these bodies.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, extensions, private},
    ids::IrohEndpointId,
    limits::{MAX_EXTENSION_ENTRIES, SMALL_EXTENSION_BYTES},
    wire::{Ed25519Signature, WireVersion},
};

/// Bytes of a gateway key id: the head of a keyed hash of its public key.
pub const PUSH_GATEWAY_KEY_ID_BYTES: usize = 8;
/// A registration's plaintext is padded to exactly this many bytes before it
/// is sealed, so its ciphertext hides the platform and the token lengths.
pub const PUSH_REGISTRATION_PADDED_BYTES: usize = 1_024;
/// The largest registration plaintext: what the padding's two-byte length
/// prefix leaves of the padded size.
pub const MAX_PUSH_REGISTRATION_PLAIN_BYTES: usize = PUSH_REGISTRATION_PADDED_BYTES - 2;
/// A sealed registration's ciphertext: the padded plaintext and its tag.
pub const SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES: usize = PUSH_REGISTRATION_PADDED_BYTES + 16;
/// The largest sealed registration body: version, key id, HPKE encapsulation,
/// the ciphertext's length prefix and bytes, and the region's prefix and bytes.
pub const SEALED_PUSH_REGISTRATION_BODY_BYTES: usize = 1
    + PUSH_GATEWAY_KEY_ID_BYTES
    + 32
    + 2
    + SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES
    + 2
    + SMALL_EXTENSION_BYTES;
/// The largest push-register intent body: version, the optional registration
/// and its presence byte, and the intent's own region.
pub const MAILBOX_PUSH_REGISTER_BODY_BYTES: usize =
    1 + 1 + SEALED_PUSH_REGISTRATION_BODY_BYTES + 2 + SMALL_EXTENSION_BYTES;
/// The longest push token a registration carries (an FCM token is about 163
/// bytes, an APNs device token 32; Google gives no hard upper bound).
pub const MAX_PUSH_TOKEN_BYTES: usize = 512;
/// The longest PushKit VoIP token.
pub const MAX_PUSH_VOIP_TOKEN_BYTES: usize = 128;

const _: () = assert!(
    3 + 3
        + MAX_PUSH_TOKEN_BYTES
        + 2
        + MAX_PUSH_VOIP_TOKEN_BYTES
        + 10
        + crate::limits::SMALL_EXTENSION_BYTES
        <= MAX_PUSH_REGISTRATION_PLAIN_BYTES,
    "a maximal push registration must fit its padded plaintext"
);
/// Wakes in one batch a mailbox sends its gateway.
pub const MAX_PUSH_WAKES_PER_BATCH: usize = 64;
/// The largest signed wake batch body: version, mailbox, time and nonce, the
/// wake list with each maximal sealed registration, and the region.
pub const MAX_PUSH_WAKE_BATCH_BODY_BYTES: usize = 1
    + 32
    + 8
    + 16
    + 2
    + MAX_PUSH_WAKES_PER_BATCH * (1 + SEALED_PUSH_REGISTRATION_BODY_BYTES)
    + 2
    + SMALL_EXTENSION_BYTES;

/// Which gateway key a registration is sealed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PushGatewayKeyId(pub [u8; PUSH_GATEWAY_KEY_ID_BYTES]);

macro_rules! open_u8_code {
    ($(#[$meta:meta])* $name:ident { $($(#[$item_meta:meta])* $item:ident = $code:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u8);

        impl $name {
            $($(#[$item_meta])* pub const $item: Self = Self($code);)*
        }
    };
}

open_u8_code!(
    /// What a wake is for. Any code decodes (an ignorable field must never
    /// break its body); a code this build does not know counts as
    /// [`Self::MESSAGE`].
    PushWakeClass {
        /// New mail: an alert push on iOS, a high-priority data message on Android.
        MESSAGE = 1,
        /// An incoming call: a VoIP push on iOS, which the app reports to CallKit.
        CALL = 2,
        /// Nothing that should wake the device: a receipt, a sync item.
        NONE = 3,
    }
);
open_u8_code!(
    /// The push service a registration's tokens belong to.
    PushPlatform {
        /// Apple Push Notification service: an alert token, and a PushKit VoIP token.
        APNS = 1,
        /// Firebase Cloud Messaging.
        FCM = 2,
    }
);
open_u8_code!(
    /// The push environment a token was issued for.
    PushEnvironment {
        PRODUCTION = 1,
        /// APNs' sandbox, for development builds.
        SANDBOX = 2,
    }
);
open_u8_code!(
    /// What the gateway did with one wake of a batch.
    PushWakeResult {
        /// Handed to Apple or Google.
        SENT = 1,
        /// The token is gone or its key is unknown: the mailbox forgets the registration.
        GONE = 2,
        /// Past a rate: dropped.
        RATE_LIMITED = 3,
        /// A transient failure: the mailbox may retry later.
        RETRY = 4,
        /// The registration does not open for this mailbox: forgotten.
        REJECTED = 5,
    }
);

extensions! {
    /// A sealed registration's extension region. Every field is ignorable.
    pub struct SealedPushRegistrationExt {}
}

/// A device's push tokens, sealed to the gateway: what the mailbox stores and
/// forwards, never able to read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedPushRegistration {
    pub version: WireVersion,
    pub gateway_key_id: PushGatewayKeyId,
    pub hpke_enc: [u8; 32],
    pub ciphertext: BoundedBytes<SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES>,
    pub ext: SealedPushRegistrationExt,
}

impl SealedPushRegistration {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.ciphertext.len() != SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES
            || !small_region(&self.ext)
        {
            return Err(CanonicalShapeError::new(
                "invalid sealed-push-registration-v1",
            ));
        }
        Ok(())
    }
}

extensions! {
    /// A registration plaintext's extension region. Every field is ignorable.
    pub struct PushRegistrationPlainExt {
        /// An opaque tag the gateway copies into the wake it sends, so the device can tell
        /// which of its registrations was woken. Random, never derived from a key or an id.
        2 => route: [u8; 8],
    }
}

/// What only the gateway reads: the tokens to push to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushRegistrationPlain {
    pub version: WireVersion,
    pub platform: PushPlatform,
    pub environment: PushEnvironment,
    /// The APNs alert token or the FCM registration token.
    pub token: BoundedBytes<MAX_PUSH_TOKEN_BYTES>,
    /// The PushKit VoIP token, on iOS.
    pub voip_token: Option<BoundedBytes<MAX_PUSH_VOIP_TOKEN_BYTES>>,
    pub created_at_ms: u64,
    pub ext: PushRegistrationPlainExt,
}

impl PushRegistrationPlain {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.token.is_empty()
            || self
                .voip_token
                .as_ref()
                .is_some_and(|token| token.is_empty())
            || !small_region(&self.ext)
        {
            return Err(CanonicalShapeError::new(
                "invalid push-registration-plain-v1",
            ));
        }
        Ok(())
    }
}

extensions! {
    /// A push registration intent's extension region. Every field is ignorable.
    pub struct MailboxPushRegisterIntentExt {}
}

/// `PUSH_REGISTER`'s intent, inside a device-signed mailbox command: leave a
/// registration with the mailbox, or with `None` take the device's away.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxPushRegisterIntent {
    pub version: WireVersion,
    pub registration: Option<SealedPushRegistration>,
    pub ext: MailboxPushRegisterIntentExt,
}

impl std::fmt::Debug for MailboxPushRegisterIntent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MailboxPushRegisterIntent([REDACTED])")
    }
}

impl MailboxPushRegisterIntent {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if let Some(registration) = &self.registration {
            registration.validate_shape()?;
        }
        if !small_region(&self.ext) {
            return Err(CanonicalShapeError::new("invalid mailbox-push-register-v1"));
        }
        Ok(())
    }
}

extensions! {
    pub struct MailboxWakeSiblingIntentExt {}
}

/// Inbox-owner-only, content-free wake of another registered device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxWakeSiblingIntent {
    pub version: WireVersion,
    pub device_id: crate::ids::DeviceId,
    pub device_generation: u32,
    pub ext: MailboxWakeSiblingIntentExt,
}

impl MailboxWakeSiblingIntent {
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.device_generation == 0
            || self.device_id.as_bytes() == &[0; 32]
            || !small_region(&self.ext)
        {
            return Err(CanonicalShapeError::new("invalid mailbox-wake-sibling-v1"));
        }
        Ok(())
    }
}

/// One wake a mailbox asks of its gateway.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushWake {
    pub class: PushWakeClass,
    pub registration: SealedPushRegistration,
}

extensions! {
    /// A wake batch's extension region. Every field is ignorable.
    pub struct PushWakeBatchBodyExt {}
}

/// The wakes a mailbox sends its gateway at once, signed by the mailbox's
/// endpoint key ([`SignedPushWakeBatch`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushWakeBatchBody {
    pub version: WireVersion,
    /// The signer, and the mailbox each registration must be bound to.
    pub mailbox_endpoint_id: IrohEndpointId,
    pub issued_at_ms: u64,
    /// Unique per batch: the gateway refuses a replay.
    pub nonce: [u8; 16],
    pub wakes: BoundedVec<PushWake, MAX_PUSH_WAKES_PER_BATCH>,
    pub ext: PushWakeBatchBodyExt,
}

impl PushWakeBatchBody {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.wakes.is_empty() || !small_region(&self.ext) {
            return Err(CanonicalShapeError::new("invalid push-wake-batch-v1"));
        }
        for wake in self.wakes.as_slice() {
            wake.registration.validate_shape()?;
        }
        Ok(())
    }
}

/// A wake batch body and the mailbox's signature over it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPushWakeBatch {
    pub version: WireVersion,
    /// The canonical [`PushWakeBatchBody`].
    pub body: BoundedBytes<MAX_PUSH_WAKE_BATCH_BODY_BYTES>,
    pub signature: Ed25519Signature,
}

extensions! {
    /// A wake batch response's extension region. Every field is ignorable.
    pub struct PushWakeBatchResponseExt {}
}

/// What the gateway did with each wake of a batch, in the batch's order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushWakeBatchResponse {
    pub version: WireVersion,
    pub results: BoundedVec<PushWakeResult, MAX_PUSH_WAKES_PER_BATCH>,
    pub ext: PushWakeBatchResponseExt,
}

impl PushWakeBatchResponse {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !small_region(&self.ext) {
            return Err(CanonicalShapeError::new(
                "invalid push-wake-batch-response-v1",
            ));
        }
        Ok(())
    }
}

fn small_region(region: &dyn ExtensionRegion) -> bool {
    region.entries() <= MAX_EXTENSION_ENTRIES && region.encoded_len() <= SMALL_EXTENSION_BYTES
}

macro_rules! canonical_push {
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
            const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

            fn extensions(&self) -> Option<&dyn ExtensionRegion> {
                Some(&self.ext)
            }

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self)
            }
        }
    };
}

canonical_push!(
    MailboxWakeSiblingIntent,
    "mailbox-wake-sibling-v1",
    1_024,
    MailboxWakeSiblingIntent::validate_shape
);
canonical_push!(
    SealedPushRegistration,
    "sealed-push-registration-v1",
    SEALED_PUSH_REGISTRATION_BODY_BYTES,
    SealedPushRegistration::validate_shape
);
canonical_push!(
    PushRegistrationPlain,
    "push-registration-plain-v1",
    MAX_PUSH_REGISTRATION_PLAIN_BYTES,
    PushRegistrationPlain::validate_shape
);
canonical_push!(
    MailboxPushRegisterIntent,
    "mailbox-push-register-v1",
    MAILBOX_PUSH_REGISTER_BODY_BYTES,
    MailboxPushRegisterIntent::validate_shape
);
canonical_push!(
    PushWakeBatchBody,
    "push-wake-batch-v1",
    MAX_PUSH_WAKE_BATCH_BODY_BYTES,
    PushWakeBatchBody::validate_shape
);
canonical_push!(
    PushWakeBatchResponse,
    "push-wake-batch-response-v1",
    1_024,
    PushWakeBatchResponse::validate_shape
);

impl private::Sealed for SignedPushWakeBatch {}
impl CanonicalBody for SignedPushWakeBatch {
    const BODY_NAME: &'static str = "signed-push-wake-batch-v1";
    const MAX_BODY_BYTES: usize = MAX_PUSH_WAKE_BATCH_BODY_BYTES + 128;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn sealed() -> SealedPushRegistration {
        SealedPushRegistration {
            version: WireVersion::new(),
            gateway_key_id: PushGatewayKeyId([3; 8]),
            hpke_enc: [4; 32],
            ciphertext: BoundedBytes::new(vec![5; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES])
                .unwrap(),
            ext: SealedPushRegistrationExt::default(),
        }
    }

    #[test]
    fn push_bodies_round_trip_canonically() {
        let intent = MailboxPushRegisterIntent {
            version: WireVersion::new(),
            registration: Some(sealed()),
            ext: MailboxPushRegisterIntentExt::default(),
        };
        let bytes = encode_canonical_body(&intent).unwrap();
        assert_eq!(
            decode_canonical_body::<MailboxPushRegisterIntent>(&bytes).unwrap(),
            intent
        );
        let remove = MailboxPushRegisterIntent {
            registration: None,
            ..intent
        };
        let bytes = encode_canonical_body(&remove).unwrap();
        assert_eq!(
            decode_canonical_body::<MailboxPushRegisterIntent>(&bytes).unwrap(),
            remove
        );

        let batch = PushWakeBatchBody {
            version: WireVersion::new(),
            mailbox_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            issued_at_ms: 1_700_000_000_000,
            nonce: [7; 16],
            wakes: BoundedVec::new(vec![
                PushWake {
                    class: PushWakeClass::MESSAGE,
                    registration: sealed(),
                };
                MAX_PUSH_WAKES_PER_BATCH
            ])
            .unwrap(),
            ext: PushWakeBatchBodyExt::default(),
        };
        let bytes = encode_canonical_body(&batch).unwrap();
        assert!(bytes.len() <= MAX_PUSH_WAKE_BATCH_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<PushWakeBatchBody>(&bytes).unwrap(),
            batch
        );
    }

    #[test]
    fn a_sealed_registration_has_one_ciphertext_length() {
        let mut short = sealed();
        short.ciphertext = BoundedBytes::new(vec![5; 100]).unwrap();
        assert!(encode_canonical_body(&short).is_err());
    }

    #[test]
    fn an_unknown_wake_class_still_decodes() {
        let bytes = postcard::to_allocvec(&PushWakeClass(9)).unwrap();
        assert_eq!(
            postcard::from_bytes::<PushWakeClass>(&bytes).unwrap(),
            PushWakeClass(9)
        );
    }

    fn plain(token_bytes: usize, voip: bool) -> PushRegistrationPlain {
        PushRegistrationPlain {
            version: WireVersion::new(),
            platform: if voip {
                PushPlatform::APNS
            } else {
                PushPlatform::FCM
            },
            environment: PushEnvironment::PRODUCTION,
            token: BoundedBytes::new(vec![0x41; token_bytes]).unwrap(),
            voip_token: voip
                .then(|| BoundedBytes::new(vec![0x42; MAX_PUSH_VOIP_TOKEN_BYTES]).unwrap()),
            created_at_ms: 1_700_000_000_000,
            ext: PushRegistrationPlainExt::default(),
        }
    }

    /// P12: the largest valid registration -- the longest token, the longest
    /// VoIP token and the route tag together -- still fits the plaintext the
    /// padded registration has room for.
    #[test]
    fn a_route_tag_still_fits_the_plaintext_bound() {
        for voip in [false, true] {
            let mut tagged = plain(MAX_PUSH_TOKEN_BYTES, voip);
            tagged.ext.route = Some([0xab; 8]);
            tagged.validate_shape().unwrap();
            let encoded = encode_canonical_body(&tagged).unwrap();
            assert!(
                encoded.len() <= MAX_PUSH_REGISTRATION_PLAIN_BYTES,
                "voip={voip}: {} > {}",
                encoded.len(),
                MAX_PUSH_REGISTRATION_PLAIN_BYTES
            );
        }
    }

    /// P12: the route is an even (ignorable) field; a build that does not
    /// know it re-encodes the body byte for byte.
    #[test]
    fn a_route_tag_is_an_ignorable_even_extension() {
        let without = plain(163, false);
        let without_bytes = encode_canonical_body(&without).unwrap();
        assert_eq!(
            decode_canonical_body::<PushRegistrationPlain>(&without_bytes)
                .unwrap()
                .ext
                .route,
            None
        );

        let mut tagged = without.clone();
        tagged.ext.route = Some([0x12; 8]);
        let tagged_bytes = encode_canonical_body(&tagged).unwrap();
        let decoded = decode_canonical_body::<PushRegistrationPlain>(&tagged_bytes).unwrap();
        assert_eq!(decoded.ext.route, Some([0x12; 8]));
        assert_eq!(decoded, tagged);

        let mut with_unknown = tagged;
        with_unknown
            .ext
            .unknown
            .push(4, postcard::to_allocvec(&7_u16).unwrap());
        let unknown_bytes = encode_canonical_body(&with_unknown).unwrap();
        let decoded = decode_canonical_body::<PushRegistrationPlain>(&unknown_bytes).unwrap();
        assert_eq!(decoded.ext.route, Some([0x12; 8]));
        assert_eq!(decoded.ext.unknown.len(), 1);
        assert_eq!(encode_canonical_body(&decoded).unwrap(), unknown_bytes);
    }

    /// The fixed padding is what hides whether a registration carries a tag.
    #[test]
    fn a_sealed_registration_has_one_length_with_or_without_a_route() {
        assert_eq!(
            SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES,
            PUSH_REGISTRATION_PADDED_BYTES + 16
        );
    }
}
