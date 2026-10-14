//! Short human codes, and long permanent codes, that stand for long tickets
//! (plan slice FF1, ADR 0009 and ADR 0055 amendments of 2026-09-28; P-CR01,
//! accepted 2026-10-06 with the owner's hybrid option, R-FRIEND-1).
//!
//! A friend ticket (`hubfriend2:`) or a Space link (`yapinvite1:`,
//! `yapjoin1:`) runs to hundreds of characters. A code stands for one: the
//! ticket is sealed under a key derived from the code and published as
//! pkarr records under public keys that are also derived from the code
//! (`hub_net::short_code_registry`). Anyone holding the code derives the
//! same keys, fetches the records, and opens the ticket. The registry only
//! ever sees ciphertext under keys it cannot link to anything.
//!
//! ## The publisher
//!
//! Every ticket is signed by its publisher: an Ed25519 key
//! ([`ShortCodePublisher`]) only the device that shares the code holds,
//! never derived from any code. A code is bound to that key, so whoever
//! learns a code can read its ticket -- which is what sharing it is for --
//! but cannot replace it: a record signed by any other key does not open
//! as the code's ticket ([`ShortCodeError::Unbound`]).
//!
//! ## The short code
//!
//! Crockford base32: `0-9` and `A-Z` without `I`, `L`, `O` and `U`, 10
//! characters (50 bits), shown `XXXXX-XXXXX`. Parsing uppercases, drops
//! dashes and spaces, and reads `I` and `L` as `1` and `O` as `0`.
//!
//! A short code is not chosen: it is the publisher key's fingerprint
//! ([`ShortCode::bind`]), the first 50 bits of Argon2id (8 MiB, two passes)
//! over the publisher's public key and a random 16-byte code secret, salted
//! with the day the ticket expires on. The sealed ticket carries the key,
//! the secret and the expiry, so a resolver recomputes the fingerprint and
//! refuses a record whose key does not make the code it typed. A short code
//! always expires, at most [`SHORT_CODE_MAX_LIFETIME_MS`] after it is
//! resolved (with the allowed clock skew).
//!
//! Replacing a code's ticket thus takes a key of the same 50-bit
//! fingerprint: about 2^50 Argon2id evaluations of 8 MiB each for the one
//! code, within its lifetime. The expiry-day salt and the lifetime bound
//! keep an attacker from computing fingerprints ahead of time for every
//! future code: a table built for one day serves only the codes that expire
//! on it, and only in the week before.
//!
//! ## The permanent code
//!
//! [`PermanentCode`]: the publisher's full public key and a random 16-byte
//! code secret, with a 4-byte checksum, as `yapcode1:` and 70 base64url
//! characters. It is shared by QR, link or copy, never typed, and lives
//! until its publisher rotates it. A resolver checks the ticket against the
//! very key the code names.
//!
//! ## Derivation
//!
//! Every key comes from BLAKE3 `derive_key`. A short code's record `i`'s
//! Ed25519 signing seed is under `"hub.short-code.v2.sign"` over the code's
//! ASCII text followed by the byte `i`, its XChaCha20-Poly1305 key under
//! `"hub.short-code.v2.seal"` over the text. A permanent code's are under
//! `"hub.permanent-code.v1.sign"` and `"hub.permanent-code.v1.seal"` over
//! the public key and the secret (and `i`).
//!
//! ## The sealed ticket
//!
//! The plaintext is a version byte, the ticket kind ([`ShortTicketKind`]),
//! the expiry in Unix ms (big endian, `0` for none), the publisher's public
//! key, the code secret, the publisher's signature, the label's length and
//! UTF-8 (the publisher's display name for a friend ticket, at most
//! [`SHORT_CODE_LABEL_BYTES`]), the extension region
//! ([`hub_core::request_work::ShortTicketExt`], one zero byte when empty: a
//! friend ticket's proof-of-work difficulty, backlog item 7h), then the
//! ticket's binary form. The signature covers `"hub.short-code.v2.ticket"`,
//! the code form (short or permanent), and every other field. The ciphertext is sealed once, as nonce ||
//! ciphertext || tag, with `"hub.short-code.v2"`, the code form and the
//! chunk count as associated data. It is then split into at most
//! [`SHORT_CODE_MAX_CHUNKS`] chunks of at most [`SHORT_CODE_CHUNK_BYTES`]
//! bytes, each led by the chunk count. One pkarr packet carries at most
//! 1,000 bytes of DNS, so a chunk is sized to fit one packet, base64
//! included. Changing, dropping or reordering any chunk fails the tag.
//!
//! ## Threat model
//!
//! Guessing a short code means searching 2^50 codes, each guess a lookup at
//! a rate-limited pkarr relay. A code is a bearer secret for reading: anyone
//! who learns it can read the ticket. Whoever holds a code can also derive
//! its record keys and overwrite the records, which withholds the ticket
//! until the publisher republishes it, but never puts another ticket in its
//! place. The relay learns neither the ticket nor the code, only that some
//! record exists, its size class and when it is republished.

use argon2::{Algorithm, Argon2, Block, Params, Version};
use data_encoding::BASE64URL_NOPAD;
use hub_core::{
    limits::{ALLOWED_CLOCK_SKEW_MS, DISPLAY_NAME_BYTES},
    request_work::{SHORT_TICKET_EXTENSION_BYTES, ShortTicketExt, is_published_work_bits},
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use zeroize::Zeroizing;

use crate::{
    EntropySource,
    provider::{SigningSecret, open_payload, seal_payload, verify_strict},
};

/// A short code's length: 50 bits.
pub const SHORT_CODE_CHARS: usize = 10;
/// The length of a code secret, which a publisher draws for each code.
pub const SHORT_CODE_SECRET_BYTES: usize = 16;
/// The most bytes of one chunk, its leading count byte included: base64url
/// makes it 854 characters, which fits one pkarr packet's 1,000 DNS bytes
/// with its record headers.
pub const SHORT_CODE_CHUNK_BYTES: usize = 640;
/// The most chunks, so the most pkarr records, one ticket takes.
pub const SHORT_CODE_MAX_CHUNKS: usize = 8;
/// The longest label a ticket carries: a display name.
pub const SHORT_CODE_LABEL_BYTES: usize = DISPLAY_NAME_BYTES;
/// The longest ticket a code can stand for, with the longest label and the
/// fullest extension region.
pub const SHORT_CODE_MAX_TICKET_BYTES: usize = SHORT_CODE_MAX_CHUNKS * (SHORT_CODE_CHUNK_BYTES - 1)
    - SEAL_OVERHEAD
    - HEADER_BYTES
    - SHORT_CODE_LABEL_BYTES
    - SHORT_TICKET_EXTENSION_BYTES;
/// The longest text [`ShortCode::parse`] looks at.
pub const SHORT_CODE_MAX_INPUT_CHARS: usize = 32;
/// The longest a short code may live: as long as a Space invite.
pub const SHORT_CODE_MAX_LIFETIME_MS: u64 = 7 * DAY_MS;
/// What a permanent code's text starts with.
pub const PERMANENT_CODE_PREFIX: &str = "yapcode1:";

/// A code secret: drawn at random for each code (see the module doc).
pub type ShortCodeSecret = [u8; SHORT_CODE_SECRET_BYTES];

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const SHORT_SIGN_CONTEXT: &str = "hub.short-code.v2.sign";
const SHORT_SEAL_CONTEXT: &str = "hub.short-code.v2.seal";
const PERMANENT_SIGN_CONTEXT: &str = "hub.permanent-code.v1.sign";
const PERMANENT_SEAL_CONTEXT: &str = "hub.permanent-code.v1.seal";
const PERMANENT_CHECKSUM_CONTEXT: &str = "hub.permanent-code.v1.checksum";
const AAD_PREFIX: &[u8] = b"hub.short-code.v2";
const SIGNATURE_PREFIX: &[u8] = b"hub.short-code.v2.ticket";
/// The binding salt: this prefix, then the expiry day (big endian).
const BINDING_SALT_PREFIX: &[u8; 8] = b"hubsc2.d";
const BINDING_MEMORY_KIB: u32 = 8 * 1024;
const BINDING_PASSES: u32 = 2;
const BODY_VERSION: u8 = 3;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const SEAL_OVERHEAD: usize = NONCE_BYTES + TAG_BYTES;
const PUBLIC_KEY_BYTES: usize = 32;
const SIGNATURE_BYTES: usize = 64;
/// Version, kind, expiry, publisher key, code secret, signature and the
/// label's length.
const HEADER_BYTES: usize =
    1 + 1 + 8 + PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES + SIGNATURE_BYTES + 1;
const PERMANENT_CHECKSUM_BYTES: usize = 4;
const PERMANENT_BINARY_BYTES: usize =
    PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES + PERMANENT_CHECKSUM_BYTES;

/// What a sealed ticket is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortTicketKind {
    /// A `hubfriend2:` friend invite's binary form.
    FriendInvite,
    /// A `yapinvite1:` Space invite link's binary form.
    SpaceInvite,
    /// A `yapjoin1:` Space join link's binary form.
    SpaceJoin,
}

impl ShortTicketKind {
    const fn code(self) -> u8 {
        match self {
            Self::FriendInvite => 1,
            Self::SpaceInvite => 2,
            Self::SpaceJoin => 3,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::FriendInvite),
            2 => Some(Self::SpaceInvite),
            3 => Some(Self::SpaceJoin),
            _ => None,
        }
    }
}

/// The two forms of code, each its own namespace of keys and signatures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodeForm {
    Short,
    Permanent,
}

impl CodeForm {
    const fn code(self) -> u8 {
        match self {
            Self::Short => 1,
            Self::Permanent => 2,
        }
    }
}

/// The key a device signs the tickets of its codes with (see the module
/// doc). Its `Debug` shows only the public key.
pub struct ShortCodePublisher(SigningSecret);

impl ShortCodePublisher {
    /// A fresh random publisher key.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, ShortCodeError> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        entropy
            .fill(&mut seed[..])
            .map_err(|_| ShortCodeError::EntropyUnavailable)?;
        Ok(Self::from_seed(seed))
    }

    /// The publisher key `seed` makes, as [`Self::seed`] returned it.
    #[must_use]
    pub fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningSecret::from_seed(seed))
    }

    /// The seed to keep the key by.
    #[must_use]
    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        self.0.seed_bytes()
    }

    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }
}

impl Clone for ShortCodePublisher {
    fn clone(&self) -> Self {
        Self::from_seed(self.seed())
    }
}

impl PartialEq for ShortCodePublisher {
    fn eq(&self, other: &Self) -> bool {
        self.public_key() == other.public_key()
    }
}

impl Eq for ShortCodePublisher {}

impl std::fmt::Debug for ShortCodePublisher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ShortCodePublisher")
            .field("public_key", &self.public_key())
            .finish_non_exhaustive()
    }
}

/// A fresh random code secret.
pub fn generate_code_secret(
    entropy: &mut impl EntropySource,
) -> Result<ShortCodeSecret, ShortCodeError> {
    let mut secret = [0_u8; SHORT_CODE_SECRET_BYTES];
    entropy
        .fill(&mut secret)
        .map_err(|_| ShortCodeError::EntropyUnavailable)?;
    Ok(secret)
}

/// A normalized short code (see the module doc). Its `Debug` hides it: a
/// code is a bearer secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortCode {
    chars: [u8; SHORT_CODE_CHARS],
}

impl ShortCode {
    /// The code `publisher` makes with `secret` for a ticket expiring at
    /// `expires_at_ms`: the fingerprint the module doc describes.
    pub fn bind(
        publisher: &Ed25519PublicKey,
        secret: &ShortCodeSecret,
        expires_at_ms: u64,
    ) -> Result<Self, ShortCodeError> {
        let tag = binding_tag(publisher, secret, expires_at_ms)?;
        let mut leading = [0_u8; 8];
        leading.copy_from_slice(&tag[..8]);
        let value = u64::from_be_bytes(leading);
        let mut chars = [0_u8; SHORT_CODE_CHARS];
        for (index, slot) in chars.iter_mut().enumerate() {
            *slot = ALPHABET[((value >> (59 - 5 * index)) & 0x1f) as usize];
        }
        Ok(Self { chars })
    }

    /// Parses a code as a person typed it (see the module doc); refused
    /// [`ShortCodeError::Malformed`] unless it normalizes to 10 characters
    /// of the alphabet.
    pub fn parse(input: &str) -> Result<Self, ShortCodeError> {
        if input.len() > SHORT_CODE_MAX_INPUT_CHARS {
            return Err(ShortCodeError::Malformed);
        }
        let mut chars = [0_u8; SHORT_CODE_CHARS];
        let mut len = 0;
        for byte in input.bytes() {
            let normalized = match byte.to_ascii_uppercase() {
                b'-' | b' ' => continue,
                b'I' | b'L' => b'1',
                b'O' => b'0',
                other => other,
            };
            if !ALPHABET.contains(&normalized) || len == SHORT_CODE_CHARS {
                return Err(ShortCodeError::Malformed);
            }
            chars[len] = normalized;
            len += 1;
        }
        if len != SHORT_CODE_CHARS {
            return Err(ShortCodeError::Malformed);
        }
        Ok(Self { chars })
    }

    /// The normalized characters, without dashes.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.chars).expect("a short code is ASCII")
    }

    /// The code as shown: `XXXXX-XXXXX`.
    #[must_use]
    pub fn display(&self) -> String {
        let text = self.as_str();
        let half = text.len() / 2;
        format!("{}-{}", &text[..half], &text[half..])
    }

    /// Record `index`'s Ed25519 signing seed: its public key is where the
    /// record lives.
    #[must_use]
    pub fn record_seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        let mut input = Zeroizing::new(Vec::with_capacity(SHORT_CODE_CHARS + 1));
        input.extend_from_slice(&self.chars);
        input.push(index);
        Zeroizing::new(blake3::derive_key(SHORT_SIGN_CONTEXT, &input))
    }

    fn seal_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(SHORT_SEAL_CONTEXT, &self.chars))
    }
}

impl std::fmt::Debug for ShortCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ShortCode").finish_non_exhaustive()
    }
}

/// A permanent code (see the module doc). Its `Debug` hides its secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PermanentCode {
    publisher: Ed25519PublicKey,
    secret: ShortCodeSecret,
}

impl PermanentCode {
    #[must_use]
    pub const fn new(publisher: Ed25519PublicKey, secret: ShortCodeSecret) -> Self {
        Self { publisher, secret }
    }

    /// The publisher key every ticket under this code must be signed by.
    #[must_use]
    pub const fn publisher(&self) -> Ed25519PublicKey {
        self.publisher
    }

    /// The code's text: [`PERMANENT_CODE_PREFIX`] and the base64url of the
    /// public key, the secret and the checksum.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut binary = [0_u8; PERMANENT_BINARY_BYTES];
        binary[..PUBLIC_KEY_BYTES].copy_from_slice(self.publisher.as_bytes());
        binary[PUBLIC_KEY_BYTES..PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES]
            .copy_from_slice(&self.secret);
        binary[PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES..]
            .copy_from_slice(&permanent_checksum(self.publisher.as_bytes(), &self.secret));
        format!("{PERMANENT_CODE_PREFIX}{}", BASE64URL_NOPAD.encode(&binary))
    }

    /// Parses a permanent code's text, around which whitespace is ignored;
    /// refused [`ShortCodeError::Malformed`] unless it is [`Self::encode`]'s
    /// exact form with a matching checksum.
    pub fn parse(input: &str) -> Result<Self, ShortCodeError> {
        let body = input
            .trim()
            .strip_prefix(PERMANENT_CODE_PREFIX)
            .ok_or(ShortCodeError::Malformed)?;
        if body.len() != (PERMANENT_BINARY_BYTES * 4).div_ceil(3) {
            return Err(ShortCodeError::Malformed);
        }
        let binary = BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| ShortCodeError::Malformed)?;
        if binary.len() != PERMANENT_BINARY_BYTES {
            return Err(ShortCodeError::Malformed);
        }
        let mut publisher = [0_u8; PUBLIC_KEY_BYTES];
        publisher.copy_from_slice(&binary[..PUBLIC_KEY_BYTES]);
        let mut secret = [0_u8; SHORT_CODE_SECRET_BYTES];
        secret
            .copy_from_slice(&binary[PUBLIC_KEY_BYTES..PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES]);
        if binary[PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES..]
            != permanent_checksum(&publisher, &secret)
        {
            return Err(ShortCodeError::Malformed);
        }
        Ok(Self::new(Ed25519PublicKey::from_bytes(publisher), secret))
    }

    /// Record `index`'s Ed25519 signing seed: its public key is where the
    /// record lives.
    #[must_use]
    pub fn record_seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        let mut input = self.key_input();
        input.push(index);
        Zeroizing::new(blake3::derive_key(PERMANENT_SIGN_CONTEXT, &input))
    }

    fn seal_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(
            PERMANENT_SEAL_CONTEXT,
            &self.key_input(),
        ))
    }

    fn key_input(&self) -> Zeroizing<Vec<u8>> {
        let mut input = Zeroizing::new(Vec::with_capacity(
            PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES + 1,
        ));
        input.extend_from_slice(self.publisher.as_bytes());
        input.extend_from_slice(&self.secret);
        input
    }
}

impl std::fmt::Debug for PermanentCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PermanentCode")
            .field("publisher", &self.publisher)
            .finish_non_exhaustive()
    }
}

/// What a publisher seals under a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortTicket<'a> {
    pub kind: ShortTicketKind,
    /// The ticket's binary form.
    pub ticket: &'a [u8],
    /// The publisher's display name, for a friend ticket.
    pub label: Option<&'a str>,
    /// When the code stops standing for the ticket; a short code's always
    /// does.
    pub expires_at_ms: Option<u64>,
    /// For a friend ticket, the work in leading zero bits its owner asks of
    /// a friend request from a stranger (backlog item 7h); `0` for none.
    pub friend_request_work_bits: u8,
}

/// A ticket opened from its chunks and checked against its code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedShortTicket {
    pub kind: ShortTicketKind,
    pub ticket: Vec<u8>,
    /// The publisher's display name, as it signed it.
    pub label: Option<String>,
    /// When the code stops standing for the ticket, if ever.
    pub expires_at_ms: Option<u64>,
    /// The work its owner asks of a friend request from a stranger, as it
    /// signed it; `0` for none.
    pub friend_request_work_bits: u8,
}

/// Seals `ticket` under the short code `code`, which [`ShortCode::bind`]
/// made of `publisher`'s key, `secret` and the ticket's expiry, and splits
/// it into its chunks, record 0's first. Refused
/// [`ShortCodeError::Malformed`] for a ticket without an expiry, an empty
/// ticket or a label past [`SHORT_CODE_LABEL_BYTES`] or with control
/// characters, and [`ShortCodeError::TooLarge`] past
/// [`SHORT_CODE_MAX_TICKET_BYTES`].
pub fn seal_short_ticket(
    code: &ShortCode,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    ticket: &ShortTicket<'_>,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    if ticket.expires_at_ms.is_none() {
        return Err(ShortCodeError::Malformed);
    }
    seal(
        CodeForm::Short,
        &code.seal_key(),
        secret,
        publisher,
        ticket,
        entropy,
    )
}

/// Seals `ticket` under the permanent code `code` of `publisher`, and splits
/// it into its chunks, record 0's first. Refused [`ShortCodeError::Unbound`]
/// when `code` names another publisher, else as [`seal_short_ticket`],
/// except that a permanent code's ticket need not expire.
pub fn seal_permanent_ticket(
    code: &PermanentCode,
    publisher: &ShortCodePublisher,
    ticket: &ShortTicket<'_>,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    if publisher.public_key() != code.publisher {
        return Err(ShortCodeError::Unbound);
    }
    seal(
        CodeForm::Permanent,
        &code.seal_key(),
        &code.secret,
        publisher,
        ticket,
        entropy,
    )
}

fn seal(
    form: CodeForm,
    seal_key: &[u8; 32],
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    ticket: &ShortTicket<'_>,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    let label = ticket.label.unwrap_or_default();
    let work_bits = ticket.friend_request_work_bits;
    if ticket.ticket.is_empty()
        || ticket.expires_at_ms == Some(0)
        || !label_is_valid(label)
        || (work_bits != 0 && !is_published_work_bits(work_bits))
    {
        return Err(ShortCodeError::Malformed);
    }
    if ticket.ticket.len() > SHORT_CODE_MAX_TICKET_BYTES {
        return Err(ShortCodeError::TooLarge);
    }
    let ext = ShortTicketExt {
        friend_request_work_bits: Some(work_bits).filter(|bits| *bits != 0),
        ..ShortTicketExt::default()
    }
    .encode()
    .map_err(|_| ShortCodeError::Malformed)?;
    let body = SignedBody {
        kind: ticket.kind,
        expires_at_ms: ticket.expires_at_ms,
        publisher: publisher.public_key(),
        secret: *secret,
        label,
        ext: &ext,
        ticket: ticket.ticket,
    };
    let signature = publisher.0.sign(&body.signed_message(form));

    let sealed_len = SEAL_OVERHEAD + HEADER_BYTES + label.len() + ext.len() + ticket.ticket.len();
    let per_chunk = SHORT_CODE_CHUNK_BYTES - 1;
    let total = sealed_len.div_ceil(per_chunk);
    let total_byte = u8::try_from(total).map_err(|_| ShortCodeError::TooLarge)?;

    let mut plaintext = Zeroizing::new(Vec::with_capacity(sealed_len - SEAL_OVERHEAD));
    plaintext.push(BODY_VERSION);
    plaintext.push(body.kind.code());
    plaintext.extend_from_slice(&body.expires_at_ms.unwrap_or(0).to_be_bytes());
    plaintext.extend_from_slice(body.publisher.as_bytes());
    plaintext.extend_from_slice(&body.secret);
    plaintext.extend_from_slice(signature.as_bytes());
    plaintext.push(u8::try_from(label.len()).map_err(|_| ShortCodeError::Malformed)?);
    plaintext.extend_from_slice(label.as_bytes());
    plaintext.extend_from_slice(body.ext);
    plaintext.extend_from_slice(body.ticket);
    let mut nonce = [0_u8; NONCE_BYTES];
    entropy
        .fill(&mut nonce)
        .map_err(|_| ShortCodeError::EntropyUnavailable)?;
    let ciphertext = seal_payload(seal_key, &nonce, &plaintext, &aad(form, total_byte))
        .map_err(|_| ShortCodeError::Unreadable)?;

    let mut sealed = Vec::with_capacity(sealed_len);
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed
        .chunks(per_chunk)
        .map(|slice| {
            let mut chunk = Vec::with_capacity(slice.len() + 1);
            chunk.push(total_byte);
            chunk.extend_from_slice(slice);
            chunk
        })
        .collect())
}

/// How many chunks the ticket record 0 leads takes, as record 0 says.
pub fn short_ticket_chunk_count(first_chunk: &[u8]) -> Result<usize, ShortCodeError> {
    match first_chunk.first() {
        Some(&total) if (1..=SHORT_CODE_MAX_CHUNKS).contains(&usize::from(total)) => {
            Ok(usize::from(total))
        }
        _ => Err(ShortCodeError::Unreadable),
    }
}

/// Opens the ticket `chunks`, in record order, carry under the short code
/// `code`, as of `now_ms`. Refused [`ShortCodeError::Unreadable`] when the
/// chunks do not fit together or were not sealed under `code` -- a wrong
/// code and a tampered chunk look alike -- [`ShortCodeError::Unbound`] when
/// the ticket's signature does not verify, when its publisher, secret and
/// expiry do not make `code`, or when it would outlive
/// [`SHORT_CODE_MAX_LIFETIME_MS`], and [`ShortCodeError::Expired`] once its
/// expiry has passed.
pub fn open_short_ticket(
    code: &ShortCode,
    chunks: &[Vec<u8>],
    now_ms: u64,
) -> Result<OpenedShortTicket, ShortCodeError> {
    let opened = open(CodeForm::Short, &code.seal_key(), chunks)?;
    let expires_at_ms = opened.ticket.expires_at_ms.ok_or(ShortCodeError::Unbound)?;
    let latest = now_ms
        .saturating_add(SHORT_CODE_MAX_LIFETIME_MS)
        .saturating_add(ALLOWED_CLOCK_SKEW_MS);
    if expires_at_ms > latest
        || ShortCode::bind(&opened.publisher, &opened.secret, expires_at_ms)? != *code
    {
        return Err(ShortCodeError::Unbound);
    }
    if now_ms >= expires_at_ms {
        return Err(ShortCodeError::Expired);
    }
    Ok(opened.ticket)
}

/// Opens the ticket `chunks`, in record order, carry under the permanent
/// code `code`, as of `now_ms`; refused as [`open_short_ticket`] is, and
/// [`ShortCodeError::Unbound`] unless the ticket is signed by the code's own
/// publisher under its own secret.
pub fn open_permanent_ticket(
    code: &PermanentCode,
    chunks: &[Vec<u8>],
    now_ms: u64,
) -> Result<OpenedShortTicket, ShortCodeError> {
    let opened = open(CodeForm::Permanent, &code.seal_key(), chunks)?;
    if opened.publisher != code.publisher || opened.secret != code.secret {
        return Err(ShortCodeError::Unbound);
    }
    if opened
        .ticket
        .expires_at_ms
        .is_some_and(|expiry| now_ms >= expiry)
    {
        return Err(ShortCodeError::Expired);
    }
    Ok(opened.ticket)
}

/// What the signature covers, beside the code form.
struct SignedBody<'a> {
    kind: ShortTicketKind,
    expires_at_ms: Option<u64>,
    publisher: Ed25519PublicKey,
    secret: ShortCodeSecret,
    label: &'a str,
    /// The extension region's encoding.
    ext: &'a [u8],
    ticket: &'a [u8],
}

impl SignedBody<'_> {
    fn signed_message(&self, form: CodeForm) -> Vec<u8> {
        let mut message = Vec::with_capacity(
            SIGNATURE_PREFIX.len()
                + HEADER_BYTES
                + self.label.len()
                + self.ext.len()
                + self.ticket.len(),
        );
        message.extend_from_slice(SIGNATURE_PREFIX);
        message.push(form.code());
        message.push(self.kind.code());
        message.extend_from_slice(&self.expires_at_ms.unwrap_or(0).to_be_bytes());
        message.extend_from_slice(self.publisher.as_bytes());
        message.extend_from_slice(&self.secret);
        // A valid label is at most `SHORT_CODE_LABEL_BYTES`, so its length
        // fits one byte; the region leads with its own length, so the ticket
        // after them is unambiguous.
        message.push(u8::try_from(self.label.len()).unwrap_or(u8::MAX));
        message.extend_from_slice(self.label.as_bytes());
        message.extend_from_slice(self.ext);
        message.extend_from_slice(self.ticket);
        message
    }
}

/// A ticket opened and its signature checked, before its binding is.
struct OpenedBody {
    ticket: OpenedShortTicket,
    publisher: Ed25519PublicKey,
    secret: ShortCodeSecret,
}

fn open(
    form: CodeForm,
    seal_key: &[u8; 32],
    chunks: &[Vec<u8>],
) -> Result<OpenedBody, ShortCodeError> {
    let total = short_ticket_chunk_count(chunks.first().ok_or(ShortCodeError::Unreadable)?)?;
    if chunks.len() != total
        || chunks.iter().any(|chunk| {
            chunk.len() < 2
                || chunk.len() > SHORT_CODE_CHUNK_BYTES
                || usize::from(chunk[0]) != total
        })
    {
        return Err(ShortCodeError::Unreadable);
    }
    let sealed: Vec<u8> = chunks
        .iter()
        .flat_map(|chunk| chunk[1..].iter().copied())
        .collect();
    // The region is at least its zero length byte, the ticket at least one.
    if sealed.len() < SEAL_OVERHEAD + HEADER_BYTES + 2 {
        return Err(ShortCodeError::Unreadable);
    }
    let mut nonce = [0_u8; NONCE_BYTES];
    nonce.copy_from_slice(&sealed[..NONCE_BYTES]);
    let plaintext = Zeroizing::new(
        open_payload(
            seal_key,
            &nonce,
            &sealed[NONCE_BYTES..],
            &aad(form, chunks[0][0]),
        )
        .map_err(|_| ShortCodeError::Unreadable)?,
    );
    if plaintext.len() < HEADER_BYTES + 2 || plaintext[0] != BODY_VERSION {
        return Err(ShortCodeError::Unreadable);
    }
    let kind = ShortTicketKind::from_code(plaintext[1]).ok_or(ShortCodeError::Unreadable)?;
    let mut offset = 2;
    let mut expiry = [0_u8; 8];
    expiry.copy_from_slice(&plaintext[offset..offset + 8]);
    offset += 8;
    let mut publisher = [0_u8; PUBLIC_KEY_BYTES];
    publisher.copy_from_slice(&plaintext[offset..offset + PUBLIC_KEY_BYTES]);
    offset += PUBLIC_KEY_BYTES;
    let mut secret = [0_u8; SHORT_CODE_SECRET_BYTES];
    secret.copy_from_slice(&plaintext[offset..offset + SHORT_CODE_SECRET_BYTES]);
    offset += SHORT_CODE_SECRET_BYTES;
    let mut signature = [0_u8; SIGNATURE_BYTES];
    signature.copy_from_slice(&plaintext[offset..offset + SIGNATURE_BYTES]);
    offset += SIGNATURE_BYTES;
    let label_len = usize::from(plaintext[offset]);
    offset += 1;
    let rest = &plaintext[offset..];
    if label_len > SHORT_CODE_LABEL_BYTES || rest.len() <= label_len {
        return Err(ShortCodeError::Unreadable);
    }
    let label = std::str::from_utf8(&rest[..label_len]).map_err(|_| ShortCodeError::Unreadable)?;
    if !label_is_valid(label) {
        return Err(ShortCodeError::Unreadable);
    }
    let after_label = &rest[label_len..];
    let (ext, ticket) =
        ShortTicketExt::decode(after_label).map_err(|_| ShortCodeError::Unreadable)?;
    if ticket.is_empty() {
        return Err(ShortCodeError::Unreadable);
    }
    let body = SignedBody {
        kind,
        expires_at_ms: Some(u64::from_be_bytes(expiry)).filter(|expiry| *expiry != 0),
        publisher: Ed25519PublicKey::from_bytes(publisher),
        secret,
        label,
        ext: &after_label[..after_label.len() - ticket.len()],
        ticket,
    };
    verify_strict(
        body.publisher,
        &body.signed_message(form),
        Ed25519Signature::from_bytes(signature),
    )
    .map_err(|_| ShortCodeError::Unbound)?;
    Ok(OpenedBody {
        ticket: OpenedShortTicket {
            kind,
            ticket: body.ticket.to_vec(),
            label: Some(label.to_owned()).filter(|label| !label.is_empty()),
            expires_at_ms: body.expires_at_ms,
            friend_request_work_bits: ext.friend_request_work_bits.unwrap_or(0),
        },
        publisher: body.publisher,
        secret,
    })
}

/// Whether `label` may be a ticket's label: short enough, without control
/// characters.
fn label_is_valid(label: &str) -> bool {
    label.len() <= SHORT_CODE_LABEL_BYTES && !label.chars().any(char::is_control)
}

/// The binding of a short code (see the module doc): Argon2id over the
/// publisher key and the secret, salted with the expiry day.
fn binding_tag(
    publisher: &Ed25519PublicKey,
    secret: &ShortCodeSecret,
    expires_at_ms: u64,
) -> Result<[u8; 32], ShortCodeError> {
    let params = Params::new(BINDING_MEMORY_KIB, BINDING_PASSES, 1, Some(32))
        .map_err(|_| ShortCodeError::BindingUnavailable)?;
    let block_count = params.block_count();
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut blocks = Vec::new();
    blocks
        .try_reserve_exact(block_count)
        .map_err(|_| ShortCodeError::BindingUnavailable)?;
    blocks.resize(block_count, Block::default());
    let mut password = Zeroizing::new([0_u8; PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES]);
    password[..PUBLIC_KEY_BYTES].copy_from_slice(publisher.as_bytes());
    password[PUBLIC_KEY_BYTES..].copy_from_slice(secret);
    let mut salt = [0_u8; 16];
    salt[..8].copy_from_slice(BINDING_SALT_PREFIX);
    salt[8..].copy_from_slice(&(expires_at_ms / DAY_MS).to_be_bytes());
    let mut output = [0_u8; 32];
    argon
        .hash_password_into_with_memory(&password[..], &salt, &mut output, blocks.as_mut_slice())
        .map_err(|_| ShortCodeError::BindingUnavailable)?;
    Ok(output)
}

fn permanent_checksum(
    publisher: &[u8; PUBLIC_KEY_BYTES],
    secret: &ShortCodeSecret,
) -> [u8; PERMANENT_CHECKSUM_BYTES] {
    let mut input = [0_u8; PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES];
    input[..PUBLIC_KEY_BYTES].copy_from_slice(publisher);
    input[PUBLIC_KEY_BYTES..].copy_from_slice(secret);
    let digest = blake3::derive_key(PERMANENT_CHECKSUM_CONTEXT, &input);
    let mut checksum = [0_u8; PERMANENT_CHECKSUM_BYTES];
    checksum.copy_from_slice(&digest[..PERMANENT_CHECKSUM_BYTES]);
    checksum
}

fn aad(form: CodeForm, total: u8) -> Vec<u8> {
    let mut aad = Vec::with_capacity(AAD_PREFIX.len() + 2);
    aad.extend_from_slice(AAD_PREFIX);
    aad.push(form.code());
    aad.push(total);
    aad
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeError {
    #[error("the code is neither 10 characters of the code alphabet nor a permanent code")]
    Malformed,
    #[error("the ticket is too large for a short code")]
    TooLarge,
    #[error("the records were not sealed under this code, or were altered")]
    Unreadable,
    #[error("the records were not published by the code's owner")]
    Unbound,
    #[error("the code has expired")]
    Expired,
    #[error("entropy is unavailable")]
    EntropyUnavailable,
    #[error("the code's binding could not be computed")]
    BindingUnavailable,
}

#[cfg(test)]
#[path = "short_code_tests.rs"]
mod tests;
