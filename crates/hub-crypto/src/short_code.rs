//! Short human codes, and one-line lookup codes, that stand for long tickets
//! (plan slice FF1, ADR 0009 and ADR 0055 amendments of 2026-09-28; P-CR01,
//! accepted 2026-10-06 with the owner's hybrid option, R-FRIEND-1).
//!
//! A friend discovery ticket (`hubfriend1:`) or a Space link (`yapinvite1:`,
//! `yapjoin1:`) runs to hundreds of characters. A code stands for one: the
//! ticket is sealed under a key derived from the code and published as
//! pkarr records under public keys that are also derived from the code
//! (`hub_net::short_code_registry`). Anyone holding the code derives the
//! same keys, fetches the records, and opens the ticket. The registry stores
//! ciphertext; captured-record confidentiality is limited as described below.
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
//! Every key a short code stands for also passes through one memory-hard
//! step ([`SHORT_CODE_RECORD_MEMORY_KIB`], [`SHORT_CODE_RECORD_PASSES`]):
//! the code's 32-byte record root for one UTC day ([`ShortCode::records`])
//! is Argon2id over the code text, salted with that day, and the record
//! signing seeds and the seal key are BLAKE3 derivations of that root. A
//! resolver computes today's root ([`short_code_record_day`]) and, if the
//! records are absent, yesterday's. Each uncached day costs one memory-hard
//! step, which every offline guess at a captured record also pays.
//!
//! ### Record days (REL-19, RT-10)
//!
//! The resolver knows only the ten characters, so the root cannot be salted
//! per publisher or per code; it is salted per day instead. The publisher
//! writes the same signed ticket under the root of every day from the day
//! before it publishes through the day the ticket expires
//! ([`short_code_publish_days`], at most [`SHORT_CODE_MAX_PUBLISH_DAYS`]), so
//! a resolver whose clock is up to a day behind, or any number of days ahead
//! while the ticket lives, still finds it with one root. What it buys: a
//! guess at a captured record pays the 2^50-candidate search for that record's
//! day only, so whoever holds many records (a relay, a DHT node) builds one
//! dictionary per day rather than one for every code ever published, and a
//! code that never ends leaves each day's table when its day passes. What it
//! costs: a publish pays the memory-hard step once per day (about nine for a
//! week-long ticket, off the async workers) and writes that many copies of
//! its records.
//!
//! Replacing a code's ticket thus takes a key of the same 50-bit
//! fingerprint: about 2^50 Argon2id evaluations of 8 MiB each for the one
//! code, within its lifetime. The expiry-day salt and the lifetime bound
//! keep an attacker from computing fingerprints ahead of time for every
//! future code: a table built for one day serves only the codes that expire
//! on it, and only in the week before.
//!
//! ### A Space short code that outlives its ticket
//!
//! A Space short code may live a day, a week, a month or until revoked, as
//! the person sharing it chose ([`seal_space_short_ticket`]). Its text then
//! cannot follow the ticket's expiry, so it is bound to the code's own end
//! instead ([`ShortCode::bind_space`]: the end's day salts the binding, day 0
//! for a code that never ends), and the ticket's signed extension region
//! carries that end (`space_code_ends_at_ms`, a critical field). The ticket
//! itself still expires at most [`LOOKUP_TICKET_LIFETIME_MS`] after it is
//! sealed, as a lookup code's does, and is resealed while the code lives, so
//! a replayed ticket of a rotated or revoked code stops opening within that
//! window; a retirement ([`seal_space_short_retirement`]) ends it at once. Only
//! a code bound to a Space may carry the field. The trade-off the person
//! accepts by choosing a long life: a table built against one Space's codes
//! of one end day (day 0 for every never-ending code of that Space) serves
//! as long as such codes are shared, and a holder can spread the code for as
//! long as it lives; rotating it ends both.
//!
//! ## The lookup code
//!
//! [`PermanentCode`]: `YAPPERS:` and 26 uppercase base32 characters (34 in
//! all), or the same 26 in the fragment of `https://yappers.io/#`. It stands
//! for a friend invite until its publisher rotates it, and for a Space join
//! link or invite while that lives. Its 16 bytes are a fingerprint
//! ([`PermanentCode::bind`]): the first 16 bytes of BLAKE3
//! `derive_key("yappers.code.v1.fingerprint", publisher key || secret)`, the
//! secret being 16 random bytes drawn for the code. The fingerprint is all the
//! text carries; the sealed ticket carries the publisher key, the secret and
//! the publisher's signature.
//!
//! Opening a ticket checks the signature with the embedded key, then
//! recomputes the fingerprint from the embedded key and secret and requires it
//! to equal the code (F01's binding). Whoever knows a code can derive its
//! record keys and overwrite its records, but a substituted ticket must be
//! signed by a key `k'` with a secret `r'` such that `fp(k', r')` equals the
//! code: a second preimage of a 128-bit BLAKE3 output, about 2^128 hashes (and
//! 2^128 / N against any one of N codes). Without the code the records are
//! unfindable and unreadable: their addresses and the seal key derive from the
//! fingerprint, so a captured record costs 2^128 guesses, the same bar the
//! 16-byte secret set before. No checksum: a mistyped code names records that
//! do not exist, and the fixed length catches a cut paste.
//!
//! ## Replay, retirement and who may write a code's records
//!
//! The record keys derive from the fingerprint, so anyone holding a code can
//! write its records: re-sign a captured ticket, write garbage, or date a
//! record in the future. What a holder cannot do is make a ticket that opens:
//! that takes the publisher's signing key. So:
//! - every lookup ticket carries a signed expiry at most
//!   [`LOOKUP_TICKET_LIFETIME_MS`] past the publisher's clock, which
//!   [`open_permanent_ticket`] enforces, allowing
//!   [`LOOKUP_TICKET_CLOCK_TOLERANCE_MS`] for a publisher whose clock runs
//!   ahead (a clock hours off is what the network-adjusted message clock
//!   exists for); the publisher reseals well inside that window, so a
//!   replayed ticket of a rotated or revoked code stops opening within it;
//! - a retired code gets a [`ShortTicketKind::Retired`] ticket over its record
//!   0 ([`seal_retirement`]): sealed and signed like any ticket, so only the
//!   publisher can retire a code. It carries the code's secret, as every
//!   ticket does: a holder already reads that secret in every ticket, and it
//!   lets nobody sign;
//! - a resolver takes, among the records the relays hold, a retirement that
//!   opens over any other ticket, else the ticket that opens and was signed
//!   last (the latest signed expiry), never a record that does not open, so a
//!   holder's garbage or replay never hides a valid ticket or a retirement.
//!   The packet time, which any holder (and any wrong clock) sets, only breaks
//!   a tie between two tickets that open with the same expiry.
//!
//! A holder who writes garbage to every relay can still withhold a code until
//! its publisher rewrites the records: the publisher reads its codes back each
//! republish pass and rewrites any it finds overwritten, but a relay that keeps
//! the packet with the newest timestamp may keep refusing it. A code whose
//! holders cannot be trusted not to do so is rotated (or revoked).
//!
//! ## Derivation
//!
//! Every key comes from BLAKE3 `derive_key`. A short code's 32-byte record
//! root for a day is Argon2id over the code's ASCII text, salted with
//! `"hub.short-code.v1.records"` followed by the UTC day number as a big-endian
//! `u32` (see "Record days"); its
//! record `i`'s Ed25519 signing seed is under `"hub.short-code.v1.sign"`
//! over the root followed by the byte `i`, and its XChaCha20-Poly1305 key
//! under `"hub.short-code.v1.seal"` over the root. A lookup code's keys are
//! under `"yappers.code.v1.sign"` over the fingerprint followed by `i`, and
//! `"yappers.code.v1.seal"` over the fingerprint: its 128 bits already make
//! an offline guess impractical.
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
//! ticket's binary form. The signature covers `"hub.short-code.v1.ticket"`,
//! the code form (short or lookup), and every other field. The ciphertext is sealed once, as nonce ||
//! ciphertext || tag, with `"hub.short-code.v1"`, the code form and the
//! chunk count as associated data. It is then split into at most
//! [`SHORT_CODE_MAX_CHUNKS`] chunks of at most [`SHORT_CODE_CHUNK_BYTES`]
//! bytes, each led by the chunk count. One pkarr packet carries at most
//! 1,000 bytes of DNS, so a chunk is sized to fit one packet, base64
//! included. Changing, dropping or reordering any chunk fails the tag.
//!
//! ## Threat model
//!
//! Online discovery guesses can be rate-limited by the pkarr relay. This is
//! separate from confidentiality after a record is captured: the ten-character
//! code has only 50 bits of entropy. A holder of its record public key or sealed
//! ciphertext can test code guesses offline, but every guess first pays the
//! same Argon2id step the code's owner paid (see "The short code"), then moves
//! on to a public-key comparison or AEAD tag check, without another lookup.
//! The full space is 2^50 candidates (about 2^49 on average for one random target);
//! no practical search time is claimed. The memory-hard step is salted with the
//! record's day, so a search pays for the records of one day at a time. Expiry and relay rate limits do not
//! prevent offline recovery of previously captured records, but the
//! memory-hard step keeps each guess far above the cost of a hash.
//!
//! A code is a bearer secret for reading: anyone who learns it can read the
//! ticket. Prefer the 128-bit lookup code shared by QR/link for sensitive
//! invitations. A code holder can also derive its record keys and overwrite the
//! records, withholding the ticket until its publisher rewrites them (and,
//! against a relay that keeps the packet with the newest timestamp, until the
//! code is rotated or revoked; see "Replay, retirement and who may write a
//! code's records"), but cannot substitute a different publisher's ticket. The relay sees ciphertext, record sizes and
//! timing; captured records permit offline code guessing as described above.

use argon2::{Algorithm, Argon2, Block, Params, Version};
use hub_core::{
    ids::{AccountId, RoomId},
    limits::{ALLOWED_CLOCK_SKEW_MS, DISPLAY_NAME_BYTES},
    request_work::{SHORT_TICKET_EXTENSION_BYTES, ShortTicketExt, is_published_work_bits},
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use zeroize::Zeroizing;

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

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
/// How long a lookup code's sealed ticket stands, from its publish: its
/// publisher republishes it well inside this window with a new expiry, so a
/// ticket somebody captured and replays stops opening at most this long after
/// its code was rotated or revoked.
pub const LOOKUP_TICKET_LIFETIME_MS: u64 = 7 * DAY_MS;
/// How far ahead of a resolver's clock a publisher's may run and its lookup
/// tickets still open: a day, the largest offset the message clock corrects.
pub const LOOKUP_TICKET_CLOCK_TOLERANCE_MS: u64 = DAY_MS;
/// What a retirement ticket ([`ShortTicketKind::Retired`]) carries.
const RETIRED_TICKET: &[u8] = b"retired";

/// What a lookup code's text starts with, and its link spelling's prefix.
pub use hub_core::friend_code::{PERMANENT_CODE_LINK_PREFIX, PERMANENT_CODE_PREFIX};
mod permanent;
pub use permanent::PermanentCode;

/// A code secret: drawn at random for each code (see the module doc).
pub type ShortCodeSecret = [u8; SHORT_CODE_SECRET_BYTES];

/// What a code stands for and is cryptographically bound to: a friend code names
/// an account, a Space code names a Space, and a pairing code names neither.
/// A publisher seed alone cannot rebind a live code to another subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeSubject {
    /// A pairing code, which stands for a one-off pairing transcript.
    None,
    /// A friend code: the account whose invite it stands for.
    Account(AccountId),
    /// A Space code: the Space whose invite or join link it stands for.
    Room(RoomId),
    /// A bot add code: the bot whose card and endpoint it stands for. A
    /// distinct tag keeps it from ever opening as a friend code.
    BotAdd(AccountId),
}

impl CodeSubject {
    /// The subject's exact byte width, its kind byte first.
    pub const BYTES: usize = 33;

    const fn tag(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Account(_) => 1,
            Self::Room(_) => 2,
            Self::BotAdd(_) => 3,
        }
    }

    /// The subject's exact byte form, its kind byte first.
    #[must_use]
    pub fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut bytes = [0_u8; Self::BYTES];
        bytes[0] = self.tag();
        let id = match self {
            Self::None => return bytes,
            Self::Account(account) | Self::BotAdd(account) => account.into_bytes(),
            Self::Room(room) => room.into_bytes(),
        };
        bytes[1..].copy_from_slice(&id);
        bytes
    }

    /// Reads a subject's exact byte form; `None` for another layout.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::BYTES {
            return None;
        }
        let mut id = [0_u8; 32];
        id.copy_from_slice(&bytes[1..]);
        match bytes[0] {
            0 if id == [0; 32] => Some(Self::None),
            1 => Some(Self::Account(AccountId::from_bytes(id))),
            2 => Some(Self::Room(RoomId::from_bytes(id))),
            3 => Some(Self::BotAdd(AccountId::from_bytes(id))),
            _ => None,
        }
    }
}

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// The end a never-ending Space short code is bound to and carries: day 0.
const SPACE_CODE_NEVER_ENDS: u64 = 0;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const SHORT_SIGN_CONTEXT: &str = "hub.short-code.v1.sign";
const SHORT_SEAL_CONTEXT: &str = "hub.short-code.v1.seal";
const PERMANENT_FINGERPRINT_CONTEXT: &str = "yappers.code.v1.fingerprint";
const PERMANENT_SIGN_CONTEXT: &str = "yappers.code.v1.sign";
const PERMANENT_SEAL_CONTEXT: &str = "yappers.code.v1.seal";
const AAD_PREFIX: &[u8] = b"hub.short-code.v1";
const SIGNATURE_PREFIX: &[u8] = b"hub.short-code.v1.ticket";
/// The binding salt: this prefix, then the expiry day (big endian).
const BINDING_SALT_PREFIX: &[u8; 8] = b"hubsc1.d";
const BINDING_MEMORY_KIB: u32 = 8 * 1024;
const BINDING_PASSES: u32 = 2;
/// The memory-hard step behind a short code's record keys: the same order as
/// a phone can pay once in about a quarter of a second, and every offline
/// guess pays it too.
pub const SHORT_CODE_RECORD_MEMORY_KIB: u32 = 32 * 1024;
/// See [`SHORT_CODE_RECORD_MEMORY_KIB`].
pub const SHORT_CODE_RECORD_PASSES: u32 = 3;
/// The record-root salt's prefix, followed by the record day (a big-endian
/// `u32`): the code text is the password, so the prefix separates this use
/// from every other Argon2id and the day makes a dictionary serve one day.
const RECORD_ROOT_SALT: &[u8] = b"hub.short-code.v1.records";
/// The most record days one ticket is published under: the day before its
/// publish through its expiry's day, a week-long ticket's lifetime and the
/// clock tolerance included.
///
/// bound: object -- bounds one publish; nothing accumulates.
pub const SHORT_CODE_MAX_PUBLISH_DAYS: u32 = 10;
const BODY_VERSION: u8 = 1;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const SEAL_OVERHEAD: usize = NONCE_BYTES + TAG_BYTES;
const PUBLIC_KEY_BYTES: usize = 32;
const SIGNATURE_BYTES: usize = 64;
/// Version, kind, expiry, subject, publisher key, code secret, signature and
/// the label's length.
const HEADER_BYTES: usize = 1
    + 1
    + 8
    + CodeSubject::BYTES
    + PUBLIC_KEY_BYTES
    + SHORT_CODE_SECRET_BYTES
    + SIGNATURE_BYTES
    + 1;

/// What a sealed ticket is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortTicketKind {
    /// A `hubfriend1:` friend invite's binary form.
    FriendInvite,
    /// A `yapinvite1:` Space invite link's binary form.
    SpaceInvite,
    /// A `yapjoin1:` Space join link's binary form.
    SpaceJoin,
    /// The code is retired: a resolver reads it as no record (see the
    /// module doc).
    Retired,
    /// UX-2: a device pairing code's text (`hubpair:` or `hubjoin:`). A guessed code only
    /// reads that code; joining still needs both people to compare the four words.
    Pairing,
    /// A bot add code's ticket (`hub_core::bot_add::BotAddTicket`). A
    /// distinct kind keeps it from ever opening as a friend code.
    BotAdd,
}

impl ShortTicketKind {
    const fn code(self) -> u8 {
        match self {
            Self::FriendInvite => 1,
            Self::SpaceInvite => 2,
            Self::SpaceJoin => 3,
            Self::Retired => 4,
            Self::Pairing => 5,
            Self::BotAdd => 6,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::FriendInvite),
            2 => Some(Self::SpaceInvite),
            3 => Some(Self::SpaceJoin),
            4 => Some(Self::Retired),
            5 => Some(Self::Pairing),
            6 => Some(Self::BotAdd),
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
/// code is a bearer secret. Its record keys are a day's
/// ([`ShortCode::records`]), whose memory-hard root is computed there.
#[derive(Clone)]
pub struct ShortCode {
    chars: [u8; SHORT_CODE_CHARS],
}

/// The UTC day `ms` falls on: what a short code's record root is salted with
/// (see the module doc's "Record days").
#[must_use]
pub fn short_code_record_day(ms: u64) -> u32 {
    u32::try_from(ms / DAY_MS).unwrap_or(u32::MAX)
}

/// The record days a ticket published as of `now_ms` and expiring at
/// `expires_at_ms` is written under: from the day before `now_ms` through the
/// expiry's day, at most [`SHORT_CODE_MAX_PUBLISH_DAYS`].
#[must_use]
pub fn short_code_publish_days(now_ms: u64, expires_at_ms: u64) -> std::ops::RangeInclusive<u32> {
    let first = short_code_record_day(now_ms).saturating_sub(1);
    let last = short_code_record_day(expires_at_ms)
        .max(first)
        .min(first.saturating_add(SHORT_CODE_MAX_PUBLISH_DAYS - 1));
    first..=last
}

/// A short code's record keys for one record day (see the module doc). Its
/// `Debug` hides the code and the root.
#[derive(Clone)]
pub struct ShortCodeRecords {
    code: ShortCode,
    day: u32,
    record_root: Zeroizing<[u8; 32]>,
}

impl ShortCode {
    /// The code `publisher` makes with `secret` for a ticket expiring at
    /// `expires_at_ms` and standing for `subject`: the fingerprint the module
    /// doc describes.
    pub fn bind(
        publisher: &Ed25519PublicKey,
        secret: &ShortCodeSecret,
        expires_at_ms: u64,
        subject: CodeSubject,
    ) -> Result<Self, ShortCodeError> {
        let tag = binding_tag(publisher, secret, expires_at_ms, subject)?;
        let mut leading = [0_u8; 8];
        leading.copy_from_slice(&tag[..8]);
        let value = u64::from_be_bytes(leading);
        let mut chars = [0_u8; SHORT_CODE_CHARS];
        for (index, slot) in chars.iter_mut().enumerate() {
            *slot = ALPHABET[((value >> (59 - 5 * index)) & 0x1f) as usize];
        }
        Ok(Self { chars })
    }

    /// The code `publisher` makes with `secret` for a Space short code of
    /// `room_id` that ends at `ends_at_ms` (`None`: when it is revoked), as
    /// the module doc's "A Space short code that outlives its ticket" binds it.
    pub fn bind_space(
        publisher: &Ed25519PublicKey,
        secret: &ShortCodeSecret,
        ends_at_ms: Option<u64>,
        room_id: RoomId,
    ) -> Result<Self, ShortCodeError> {
        Self::bind(
            publisher,
            secret,
            ends_at_ms.unwrap_or(SPACE_CODE_NEVER_ENDS),
            CodeSubject::Room(room_id),
        )
    }

    /// Whether `input` reads as a short code: the syntax check
    /// [`Self::parse`] makes.
    #[must_use]
    pub fn is_code_text(input: &str) -> bool {
        normalized_chars(input).is_some()
    }

    /// Parses a code as a person typed it (see the module doc); refused
    /// [`ShortCodeError::Malformed`] unless it normalizes to 10 characters
    /// of the alphabet.
    pub fn parse(input: &str) -> Result<Self, ShortCodeError> {
        let chars = normalized_chars(input).ok_or(ShortCodeError::Malformed)?;
        Ok(Self { chars })
    }

    /// The code's record keys for record day `day` ([`short_code_record_day`]):
    /// the memory-hard step, once per code and day while it stays in the small
    /// process cache. Run it off the async workers.
    pub fn records(&self, day: u32) -> Result<ShortCodeRecords, ShortCodeError> {
        Ok(ShortCodeRecords {
            code: self.clone(),
            day,
            record_root: cached_record_root(&self.chars, day)?,
        })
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
}

impl ShortCodeRecords {
    /// The code these are the record keys of.
    #[must_use]
    pub const fn code(&self) -> &ShortCode {
        &self.code
    }

    /// The record day these keys are salted with.
    #[must_use]
    pub const fn day(&self) -> u32 {
        self.day
    }

    /// Record `index`'s Ed25519 signing seed: its public key is where the
    /// record lives.
    #[must_use]
    pub fn record_seed(&self, index: u8) -> Zeroizing<[u8; 32]> {
        let mut input = Zeroizing::new(Vec::with_capacity(32 + 1));
        input.extend_from_slice(&self.record_root[..]);
        input.push(index);
        Zeroizing::new(blake3::derive_key(SHORT_SIGN_CONTEXT, &input))
    }

    fn seal_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(
            SHORT_SEAL_CONTEXT,
            &self.record_root[..],
        ))
    }
}

impl std::fmt::Debug for ShortCodeRecords {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ShortCodeRecords")
            .field("day", &self.day)
            .finish_non_exhaustive()
    }
}

impl PartialEq for ShortCode {
    fn eq(&self, other: &Self) -> bool {
        self.chars == other.chars
    }
}

impl Eq for ShortCode {}

impl std::hash::Hash for ShortCode {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.chars.hash(state);
    }
}

impl std::fmt::Debug for ShortCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ShortCode").finish_non_exhaustive()
    }
}

/// What a publisher seals under a code.
#[derive(Clone, Copy, PartialEq, Eq)]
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
#[derive(Clone, PartialEq, Eq)]
pub struct OpenedShortTicket {
    pub kind: ShortTicketKind,
    pub ticket: Vec<u8>,
    /// The account or Space the code for this ticket was bound to.
    pub subject: CodeSubject,
    /// The publisher's display name, as it signed it.
    pub label: Option<String>,
    /// When the code stops standing for the ticket, if ever.
    pub expires_at_ms: Option<u64>,
    /// The work its owner asks of a friend request from a stranger, as it
    /// signed it; `0` for none.
    pub friend_request_work_bits: u8,
}

impl std::fmt::Debug for ShortTicket<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ShortTicket")
            .field("kind", &self.kind)
            .field("ticket_bytes", &self.ticket.len())
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

impl std::fmt::Debug for OpenedShortTicket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenedShortTicket")
            .field("kind", &self.kind)
            .field("ticket_bytes", &self.ticket.len())
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Seals `ticket` under one record day's keys `records` of the short code
/// [`ShortCode::bind`] made of `publisher`'s key, `secret` and the ticket's
/// expiry, and splits it into its chunks, record 0's first. A publisher seals
/// it once per day of [`short_code_publish_days`]. Refused
/// [`ShortCodeError::Malformed`] for a ticket without an expiry, an empty
/// ticket or a label past [`SHORT_CODE_LABEL_BYTES`] or with control
/// characters, and [`ShortCodeError::TooLarge`] past
/// [`SHORT_CODE_MAX_TICKET_BYTES`].
pub fn seal_short_ticket(
    records: &ShortCodeRecords,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    subject: CodeSubject,
    ticket: &ShortTicket<'_>,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    let expires_at_ms = ticket.expires_at_ms.ok_or(ShortCodeError::Malformed)?;
    if ShortCode::bind(&publisher.public_key(), secret, expires_at_ms, subject)? != records.code {
        return Err(ShortCodeError::Unbound);
    }
    seal(
        CodeForm::Short,
        &records.seal_key(),
        secret,
        publisher,
        subject,
        ticket,
        None,
        entropy,
    )
}

/// Seals `ticket`, a Space invite or join link (or a retirement), under one
/// record day's keys `records` of the Space short code of `room_id` that
/// [`ShortCode::bind_space`] made
/// of `publisher`'s key, `secret` and `ends_at_ms` (`None`: the code lives
/// until revoked), and splits it into its chunks, record 0's first. The
/// ticket must expire after `now_ms` and at most [`LOOKUP_TICKET_LIFETIME_MS`]
/// after it, and not after the code's end. Refused [`ShortCodeError::Unbound`]
/// when `publisher`, `secret` and `ends_at_ms` do not make `code`,
/// [`ShortCodeError::Expired`] once the code has ended, else as
/// [`seal_short_ticket`].
#[allow(clippy::too_many_arguments)]
pub fn seal_space_short_ticket(
    records: &ShortCodeRecords,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    room_id: RoomId,
    ends_at_ms: Option<u64>,
    ticket: &ShortTicket<'_>,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    if !matches!(
        ticket.kind,
        ShortTicketKind::SpaceInvite | ShortTicketKind::SpaceJoin | ShortTicketKind::Retired
    ) || ends_at_ms == Some(SPACE_CODE_NEVER_ENDS)
    {
        return Err(ShortCodeError::Malformed);
    }
    if ShortCode::bind_space(&publisher.public_key(), secret, ends_at_ms, room_id)? != records.code
    {
        return Err(ShortCodeError::Unbound);
    }
    if ends_at_ms.is_some_and(|ends| ends <= now_ms) {
        return Err(ShortCodeError::Expired);
    }
    let latest = now_ms
        .saturating_add(LOOKUP_TICKET_LIFETIME_MS)
        .min(ends_at_ms.unwrap_or(u64::MAX));
    if ticket
        .expires_at_ms
        .is_none_or(|expiry| expiry <= now_ms || expiry > latest)
    {
        return Err(ShortCodeError::Malformed);
    }
    seal(
        CodeForm::Short,
        &records.seal_key(),
        secret,
        publisher,
        CodeSubject::Room(room_id),
        ticket,
        Some(ends_at_ms.unwrap_or(SPACE_CODE_NEVER_ENDS)),
        entropy,
    )
}

/// Seals the retirement of the Space short code `records` are one day's keys
/// of (see the module doc): a [`ShortTicketKind::Retired`] ticket `publisher`
/// signs as of `now_ms`, to write over that day's record 0. Refused as
/// [`seal_space_short_ticket`] is.
pub fn seal_space_short_retirement(
    records: &ShortCodeRecords,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    room_id: RoomId,
    ends_at_ms: Option<u64>,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    let expiry = now_ms
        .saturating_add(LOOKUP_TICKET_LIFETIME_MS)
        .min(ends_at_ms.unwrap_or(u64::MAX));
    seal_space_short_ticket(
        records,
        secret,
        publisher,
        room_id,
        ends_at_ms,
        &ShortTicket {
            kind: ShortTicketKind::Retired,
            ticket: RETIRED_TICKET,
            label: None,
            expires_at_ms: Some(expiry),
            friend_request_work_bits: 0,
        },
        now_ms,
        entropy,
    )
}

/// Seals `ticket` under the lookup code `code`, which
/// [`PermanentCode::bind`] made of `publisher`'s key and `secret`, and splits
/// it into its chunks, record 0's first. Refused [`ShortCodeError::Unbound`]
/// when `publisher` and `secret` do not make `code`, else as
/// [`seal_short_ticket`], except that a lookup code's ticket need not expire.
pub fn seal_permanent_ticket(
    code: &PermanentCode,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    subject: CodeSubject,
    ticket: &ShortTicket<'_>,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    if PermanentCode::bind(&publisher.public_key(), secret, subject) != *code {
        return Err(ShortCodeError::Unbound);
    }
    let latest = now_ms.saturating_add(LOOKUP_TICKET_LIFETIME_MS);
    if ticket
        .expires_at_ms
        .is_none_or(|expiry| expiry <= now_ms || expiry > latest)
    {
        return Err(ShortCodeError::Malformed);
    }
    seal(
        CodeForm::Permanent,
        &code.seal_key(),
        secret,
        publisher,
        subject,
        ticket,
        None,
        entropy,
    )
}

#[allow(clippy::too_many_arguments)]
fn seal(
    form: CodeForm,
    seal_key: &[u8; 32],
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    subject: CodeSubject,
    ticket: &ShortTicket<'_>,
    space_code_ends_at_ms: Option<u64>,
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
        space_code_ends_at_ms,
        ..ShortTicketExt::default()
    }
    .encode()
    .map_err(|_| ShortCodeError::Malformed)?;
    let body = SignedBody {
        kind: ticket.kind,
        expires_at_ms: ticket.expires_at_ms,
        subject,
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
    plaintext.extend_from_slice(&body.subject.to_bytes());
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

/// Opens the ticket `chunks`, in record order, carry under one record day's
/// keys `records` of a short code, as of `now_ms`. Refused [`ShortCodeError::Unreadable`] when the
/// chunks do not fit together or were not sealed under `code` -- a wrong
/// code and a tampered chunk look alike -- [`ShortCodeError::Unbound`] when
/// the ticket's signature does not verify, when its publisher, secret and
/// expiry do not make `code`, or when it would outlive
/// [`SHORT_CODE_MAX_LIFETIME_MS`], and [`ShortCodeError::Expired`] once its
/// expiry has passed.
pub fn open_short_ticket(
    records: &ShortCodeRecords,
    chunks: &[Vec<u8>],
    now_ms: u64,
) -> Result<OpenedShortTicket, ShortCodeError> {
    let opened = open(CodeForm::Short, &records.seal_key(), chunks)?;
    let expires_at_ms = opened.ticket.expires_at_ms.ok_or(ShortCodeError::Unbound)?;
    let latest = now_ms
        .saturating_add(SHORT_CODE_MAX_LIFETIME_MS)
        .saturating_add(ALLOWED_CLOCK_SKEW_MS);
    // A Space short code that outlives its ticket is bound to its own end, which
    // only a code bound to a Space may carry; any other is bound to the ticket's.
    let bound_to = match opened.space_code_ends_at_ms {
        Some(ends) if matches!(opened.ticket.subject, CodeSubject::Room(_)) => ends,
        Some(_) => return Err(ShortCodeError::Unbound),
        None => expires_at_ms,
    };
    if expires_at_ms > latest
        || ShortCode::bind(
            &opened.publisher,
            &opened.secret,
            bound_to,
            opened.ticket.subject,
        )? != records.code
    {
        return Err(ShortCodeError::Unbound);
    }
    let code_ended = opened
        .space_code_ends_at_ms
        .is_some_and(|ends| ends != SPACE_CODE_NEVER_ENDS && now_ms >= ends);
    if now_ms >= expires_at_ms || code_ended {
        return Err(ShortCodeError::Expired);
    }
    Ok(opened.ticket)
}

/// Opens the ticket `chunks`, in record order, carry under the lookup code
/// `code`, as of `now_ms`; refused as [`open_short_ticket`] is, and
/// [`ShortCodeError::Unbound`] unless the ticket's signature verifies under
/// the key it embeds and that key and the embedded secret make `code` (the
/// F01 binding, see the module doc).
pub fn open_permanent_ticket(
    code: &PermanentCode,
    chunks: &[Vec<u8>],
    now_ms: u64,
) -> Result<OpenedShortTicket, ShortCodeError> {
    let opened = open(CodeForm::Permanent, &code.seal_key(), chunks)?;
    if opened.space_code_ends_at_ms.is_some()
        || PermanentCode::bind(&opened.publisher, &opened.secret, opened.ticket.subject) != *code
    {
        return Err(ShortCodeError::Unbound);
    }
    let expiry = opened.ticket.expires_at_ms.ok_or(ShortCodeError::Unbound)?;
    let latest = now_ms
        .saturating_add(LOOKUP_TICKET_LIFETIME_MS)
        .saturating_add(LOOKUP_TICKET_CLOCK_TOLERANCE_MS);
    if expiry > latest {
        return Err(ShortCodeError::Unbound);
    }
    if now_ms >= expiry {
        return Err(ShortCodeError::Expired);
    }
    Ok(opened.ticket)
}

/// Seals the retirement of the lookup code `code` (see the module doc): a
/// [`ShortTicketKind::Retired`] ticket `publisher` signs as of `now_ms`, to
/// write over the code's record 0. Refused as [`seal_permanent_ticket`] is.
pub fn seal_retirement(
    code: &PermanentCode,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    subject: CodeSubject,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    seal_permanent_ticket(
        code,
        secret,
        publisher,
        subject,
        &ShortTicket {
            kind: ShortTicketKind::Retired,
            ticket: RETIRED_TICKET,
            label: None,
            expires_at_ms: Some(now_ms.saturating_add(LOOKUP_TICKET_LIFETIME_MS)),
            friend_request_work_bits: 0,
        },
        now_ms,
        entropy,
    )
}

/// What the signature covers, beside the code form.
struct SignedBody<'a> {
    kind: ShortTicketKind,
    expires_at_ms: Option<u64>,
    subject: CodeSubject,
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
        message.extend_from_slice(&self.subject.to_bytes());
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
    /// The end a Space short code is bound to, as the signed region carries it.
    space_code_ends_at_ms: Option<u64>,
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
    if plaintext.len() < HEADER_BYTES + 2 || plaintext[0] < BODY_VERSION {
        return Err(ShortCodeError::Unreadable);
    }
    // The records opened under the code, so they are its publisher's: a later body version or
    // ticket kind comes from a newer app, which this build cannot read but must not call broken.
    if plaintext[0] > BODY_VERSION {
        return Err(ShortCodeError::Unsupported);
    }
    let kind = ShortTicketKind::from_code(plaintext[1]).ok_or(ShortCodeError::Unsupported)?;
    let mut offset = 2;
    let mut expiry = [0_u8; 8];
    expiry.copy_from_slice(&plaintext[offset..offset + 8]);
    offset += 8;
    let subject = CodeSubject::from_bytes(
        plaintext
            .get(offset..offset + CodeSubject::BYTES)
            .ok_or(ShortCodeError::Unreadable)?,
    )
    .ok_or(ShortCodeError::Unreadable)?;
    offset += CodeSubject::BYTES;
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
    let (ext, ticket) = ShortTicketExt::decode(after_label).map_err(|_| ext_error(after_label))?;
    if ticket.is_empty() {
        return Err(ShortCodeError::Unreadable);
    }
    let body = SignedBody {
        kind,
        expires_at_ms: Some(u64::from_be_bytes(expiry)).filter(|expiry| *expiry != 0),
        subject,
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
            subject: body.subject,
            label: Some(label.to_owned()).filter(|label| !label.is_empty()),
            expires_at_ms: body.expires_at_ms,
            friend_request_work_bits: ext.friend_request_work_bits.unwrap_or(0),
        },
        publisher: body.publisher,
        secret,
        space_code_ends_at_ms: ext.space_code_ends_at_ms,
    })
}

/// Whether `label` may be a ticket's label: short enough, without control
/// characters.
fn label_is_valid(label: &str) -> bool {
    label.len() <= SHORT_CODE_LABEL_BYTES && !label.chars().any(char::is_control)
}

/// The normalized characters of a typed short code: uppercased, dashes and
/// spaces dropped, `I` and `L` read as `1` and `O` as `0`; `None` unless
/// exactly [`SHORT_CODE_CHARS`] of the alphabet remain.
fn normalized_chars(input: &str) -> Option<[u8; SHORT_CODE_CHARS]> {
    if input.len() > SHORT_CODE_MAX_INPUT_CHARS {
        return None;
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
            return None;
        }
        chars[len] = normalized;
        len += 1;
    }
    (len == SHORT_CODE_CHARS).then_some(chars)
}

/// The most derived record roots kept: a handful of codes typed around one
/// moment, not a catalogue.
const RECORD_ROOT_CACHE_ENTRIES: usize = 8;

/// One cached record root, under the normalized code and the day it was
/// derived from.
struct CachedRecordRoot {
    chars: Zeroizing<[u8; SHORT_CODE_CHARS]>,
    day: u32,
    root: Zeroizing<[u8; 32]>,
}

fn record_root_cache() -> MutexGuard<'static, VecDeque<CachedRecordRoot>> {
    static CACHE: OnceLock<Mutex<VecDeque<CachedRecordRoot>>> = OnceLock::new();
    CACHE
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Test-only count of record roots computed, per normalized code text, so a
/// test counts only its own codes while other tests parse theirs in parallel.
#[cfg(any(test, feature = "internal-test-hooks"))]
type RootCounts = Vec<([u8; SHORT_CODE_CHARS], u64)>;

#[cfg(any(test, feature = "internal-test-hooks"))]
fn record_roots_computed() -> MutexGuard<'static, RootCounts> {
    static COUNTS: OnceLock<Mutex<RootCounts>> = OnceLock::new();
    COUNTS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The record root of a typed code for `day`, computed once per normalized
/// text and day while it stays in the small process-local cache: a preview
/// then the resolve it asks for pay the memory-hard step once.
fn cached_record_root(
    chars: &[u8; SHORT_CODE_CHARS],
    day: u32,
) -> Result<Zeroizing<[u8; 32]>, ShortCodeError> {
    let same = |entry: &CachedRecordRoot| *entry.chars == *chars && entry.day == day;
    if let Some(root) = record_root_cache()
        .iter()
        .find(|entry| same(entry))
        .map(|entry| entry.root.clone())
    {
        return Ok(root);
    }
    let root = record_root(chars, day)?;
    let mut cache = record_root_cache();
    cache.retain(|entry| !same(entry));
    if cache.len() >= RECORD_ROOT_CACHE_ENTRIES {
        cache.pop_front();
    }
    cache.push_back(CachedRecordRoot {
        chars: Zeroizing::new(*chars),
        day,
        root: root.clone(),
    });
    Ok(root)
}

/// How many times the record root of `code` (as typed) was computed in this
/// process; 0 for text that is not a code.
#[cfg(any(test, feature = "internal-test-hooks"))]
#[doc(hidden)]
pub fn record_root_computations_for_test(code: &str) -> u64 {
    let Some(chars) = normalized_chars(code) else {
        return 0;
    };
    record_roots_computed()
        .iter()
        .find(|(counted, _)| *counted == chars)
        .map_or(0, |(_, count)| *count)
}

/// Drops `code`'s cached record roots only, so the next one asked of it is
/// computed again without disturbing the codes other tests cached.
#[cfg(any(test, feature = "internal-test-hooks"))]
#[doc(hidden)]
pub fn forget_record_root_for_test(code: &str) {
    if let Some(chars) = normalized_chars(code) {
        record_root_cache().retain(|entry| *entry.chars != chars);
    }
}

/// The short code's record root for `day` (see the module doc): Argon2id over
/// the normalized code text, salted with the domain prefix and the day.
fn record_root(
    chars: &[u8; SHORT_CODE_CHARS],
    day: u32,
) -> Result<Zeroizing<[u8; 32]>, ShortCodeError> {
    #[cfg(any(test, feature = "internal-test-hooks"))]
    {
        let mut counts = record_roots_computed();
        match counts.iter_mut().find(|(counted, _)| counted == chars) {
            Some((_, count)) => *count += 1,
            None => counts.push((*chars, 1)),
        }
    }
    let params = Params::new(
        SHORT_CODE_RECORD_MEMORY_KIB,
        SHORT_CODE_RECORD_PASSES,
        1,
        Some(32),
    )
    .map_err(|_| ShortCodeError::BindingUnavailable)?;
    let block_count = params.block_count();
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut blocks = Vec::new();
    blocks
        .try_reserve_exact(block_count)
        .map_err(|_| ShortCodeError::BindingUnavailable)?;
    blocks.resize(block_count, Block::default());
    let mut salt = Vec::with_capacity(RECORD_ROOT_SALT.len() + 4);
    salt.extend_from_slice(RECORD_ROOT_SALT);
    salt.extend_from_slice(&day.to_be_bytes());
    let mut output = Zeroizing::new([0_u8; 32]);
    argon
        .hash_password_into_with_memory(chars, &salt, &mut output[..], blocks.as_mut_slice())
        .map_err(|_| ShortCodeError::BindingUnavailable)?;
    Ok(output)
}

/// The binding of a short code (see the module doc): Argon2id over the
/// publisher key, the secret and the subject, salted with the expiry day.
fn binding_tag(
    publisher: &Ed25519PublicKey,
    secret: &ShortCodeSecret,
    expires_at_ms: u64,
    subject: CodeSubject,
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
    let mut password =
        Zeroizing::new([0_u8; PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES + CodeSubject::BYTES]);
    password[..PUBLIC_KEY_BYTES].copy_from_slice(publisher.as_bytes());
    password[PUBLIC_KEY_BYTES..PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES].copy_from_slice(secret);
    password[PUBLIC_KEY_BYTES + SHORT_CODE_SECRET_BYTES..].copy_from_slice(&subject.to_bytes());
    let mut salt = [0_u8; 16];
    salt[..8].copy_from_slice(BINDING_SALT_PREFIX);
    salt[8..].copy_from_slice(&(expires_at_ms / DAY_MS).to_be_bytes());
    let mut output = [0_u8; 32];
    argon
        .hash_password_into_with_memory(&password[..], &salt, &mut output, blocks.as_mut_slice())
        .map_err(|_| ShortCodeError::BindingUnavailable)?;
    Ok(output)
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
    #[error("the code was made by a newer version of the app")]
    Unsupported,
    #[error("the code is neither 10 characters of the code alphabet nor a lookup code")]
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

/// Why a ticket's extension region does not read: a critical field this build does not know is a
/// newer publisher's, [`ShortCodeError::Unsupported`]; anything else is unreadable.
fn ext_error(bytes: &[u8]) -> ShortCodeError {
    use hub_core::codec::ExtensionRegion as _;
    match postcard::take_from_bytes::<ShortTicketExt>(bytes) {
        Ok((region, _)) if region.unknown_critical().is_some() => ShortCodeError::Unsupported,
        _ => ShortCodeError::Unreadable,
    }
}

#[cfg(test)]
#[path = "short_code_tests.rs"]
mod tests;
