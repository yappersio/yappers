//! Short human codes that stand for long tickets (plan slice FF1, ADR 0009
//! and ADR 0055 amendments of 2026-09-28).
//!
//! A friend ticket (`hubfriend2:`) or a Space link (`hubinvite1:`,
//! `hubjoin1:`) runs to hundreds of characters. A [`ShortCode`] such as
//! `7K2P-9QXM` stands for one: the ticket is sealed under a key derived
//! from the code and published as pkarr records under public keys that are
//! also derived from the code (`hub_net::short_code_registry`). Anyone
//! holding the code derives the same keys, fetches the records, and opens
//! the ticket. The registry only ever sees ciphertext under keys it cannot
//! link to anything.
//!
//! ## The code
//!
//! Crockford base32: `0-9` and `A-Z` without `I`, `L`, `O` and `U`. Parsing
//! uppercases, drops dashes and spaces, and reads `I` and `L` as `1` and `O`
//! as `0`. A Space code is 8 characters (40 bits), shown `XXXX-XXXX`. A
//! personal friend code is 10 characters (50 bits), shown `XXXXX-XXXXX`.
//!
//! ## Derivation
//!
//! Every key comes from the normalized code's ASCII text through BLAKE3
//! `derive_key`: record `i`'s Ed25519 signing seed under
//! `"hub.short-code.v1.sign"` over the code followed by the byte `i`, and
//! the XChaCha20-Poly1305 key under `"hub.short-code.v1.seal"` over the
//! code.
//!
//! ## The sealed ticket
//!
//! The plaintext is a version byte, the ticket kind
//! ([`ShortTicketKind`]), the expiry in Unix ms (big endian, `0` for none),
//! then the ticket's binary form. The ciphertext is sealed once, as
//! nonce || ciphertext || tag, with `"hub.short-code.v1"` and the chunk count
//! as associated data. It is then split into at most
//! [`SHORT_CODE_MAX_CHUNKS`] chunks of at most [`SHORT_CODE_CHUNK_BYTES`]
//! bytes, each led by the chunk count. One pkarr packet carries at most
//! 1,000 bytes of DNS, so a chunk is sized to fit one packet, base64
//! included. Changing, dropping or reordering any chunk fails the tag.
//!
//! ## Threat model
//!
//! Guessing a Space code means searching 2^40 codes, and a friend code
//! 2^50, each guess a lookup at a rate-limited pkarr relay. That is enough
//! for invites that expire within days and for friend codes that can be
//! rotated. A code is a bearer secret: anyone who learns it can read the
//! ticket, which is exactly what sharing it is for. The relay learns neither
//! the ticket nor the code, only that some record exists, its size class
//! and when it is republished.

use zeroize::Zeroizing;

use crate::{
    EntropySource,
    provider::{open_payload, seal_payload},
};

/// A Space code's length: 40 bits.
pub const SHORT_CODE_SPACE_CHARS: usize = 8;
/// A personal friend code's length: 50 bits.
pub const SHORT_CODE_FRIEND_CHARS: usize = 10;
/// The most bytes of one chunk, its leading count byte included: base64url
/// makes it 854 characters, which fits one pkarr packet's 1,000 DNS bytes
/// with its record headers.
pub const SHORT_CODE_CHUNK_BYTES: usize = 640;
/// The most chunks, so the most pkarr records, one ticket takes.
pub const SHORT_CODE_MAX_CHUNKS: usize = 8;
/// The longest ticket a code can stand for.
pub const SHORT_CODE_MAX_TICKET_BYTES: usize =
    SHORT_CODE_MAX_CHUNKS * (SHORT_CODE_CHUNK_BYTES - 1) - SEAL_OVERHEAD - HEADER_BYTES;
/// The longest text [`ShortCode::parse`] looks at.
pub const SHORT_CODE_MAX_INPUT_CHARS: usize = 32;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const SIGN_CONTEXT: &str = "hub.short-code.v1.sign";
const SEAL_CONTEXT: &str = "hub.short-code.v1.seal";
const AAD_PREFIX: &[u8] = b"hub.short-code.v1";
const BODY_VERSION: u8 = 1;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const SEAL_OVERHEAD: usize = NONCE_BYTES + TAG_BYTES;
/// Version, kind and expiry.
const HEADER_BYTES: usize = 1 + 1 + 8;

/// How long a code is, which says what it may stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortCodeKind {
    /// 8 characters: a Space invite or join link, expiring.
    Space,
    /// 10 characters: a personal friend ticket, kept until rotated.
    Friend,
}

impl ShortCodeKind {
    const fn chars(self) -> usize {
        match self {
            Self::Space => SHORT_CODE_SPACE_CHARS,
            Self::Friend => SHORT_CODE_FRIEND_CHARS,
        }
    }
}

/// What a sealed ticket is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortTicketKind {
    /// A `hubfriend2:` friend invite's binary form.
    FriendInvite,
    /// A `hubinvite1:` Space invite link's binary form.
    SpaceInvite,
    /// A `hubjoin1:` Space join link's binary form.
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

    /// The code length that may stand for this kind.
    #[must_use]
    pub const fn code_kind(self) -> ShortCodeKind {
        match self {
            Self::FriendInvite => ShortCodeKind::Friend,
            Self::SpaceInvite | Self::SpaceJoin => ShortCodeKind::Space,
        }
    }
}

/// A normalized short code (see the module doc). Its `Debug` hides it: a
/// code is a bearer secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortCode {
    chars: [u8; SHORT_CODE_FRIEND_CHARS],
    len: u8,
}

impl ShortCode {
    /// A fresh random code of `kind`'s length.
    pub fn generate(
        kind: ShortCodeKind,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, ShortCodeError> {
        let mut random = Zeroizing::new([0_u8; 8]);
        entropy
            .fill(&mut random[..])
            .map_err(|_| ShortCodeError::EntropyUnavailable)?;
        let mut value = u64::from_be_bytes(*random);
        let mut chars = [0_u8; SHORT_CODE_FRIEND_CHARS];
        for slot in chars.iter_mut().take(kind.chars()) {
            *slot = ALPHABET[(value & 0x1f) as usize];
            value >>= 5;
        }
        Ok(Self {
            chars,
            len: kind.chars() as u8,
        })
    }

    /// Parses a code as a person typed it (see the module doc); refused
    /// [`ShortCodeError::Malformed`] unless it normalizes to 8 or 10
    /// characters of the alphabet.
    pub fn parse(input: &str) -> Result<Self, ShortCodeError> {
        if input.len() > SHORT_CODE_MAX_INPUT_CHARS {
            return Err(ShortCodeError::Malformed);
        }
        let mut chars = [0_u8; SHORT_CODE_FRIEND_CHARS];
        let mut len = 0;
        for byte in input.bytes() {
            let normalized = match byte.to_ascii_uppercase() {
                b'-' | b' ' => continue,
                b'I' | b'L' => b'1',
                b'O' => b'0',
                other => other,
            };
            if !ALPHABET.contains(&normalized) || len == SHORT_CODE_FRIEND_CHARS {
                return Err(ShortCodeError::Malformed);
            }
            chars[len] = normalized;
            len += 1;
        }
        if len != SHORT_CODE_SPACE_CHARS && len != SHORT_CODE_FRIEND_CHARS {
            return Err(ShortCodeError::Malformed);
        }
        Ok(Self {
            chars,
            len: len as u8,
        })
    }

    #[must_use]
    pub fn kind(&self) -> ShortCodeKind {
        if usize::from(self.len) == SHORT_CODE_SPACE_CHARS {
            ShortCodeKind::Space
        } else {
            ShortCodeKind::Friend
        }
    }

    /// The normalized characters, without dashes.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.chars[..usize::from(self.len)]).expect("a short code is ASCII")
    }

    /// The code as shown: `XXXX-XXXX` or `XXXXX-XXXXX`.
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
        let mut input = Zeroizing::new(Vec::with_capacity(usize::from(self.len) + 1));
        input.extend_from_slice(self.as_str().as_bytes());
        input.push(index);
        Zeroizing::new(blake3::derive_key(SIGN_CONTEXT, &input))
    }

    fn seal_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(SEAL_CONTEXT, self.as_str().as_bytes()))
    }
}

impl std::fmt::Debug for ShortCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ShortCode")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

/// A ticket opened from its chunks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedShortTicket {
    pub kind: ShortTicketKind,
    pub ticket: Vec<u8>,
    /// When the code stops standing for the ticket, if ever.
    pub expires_at_ms: Option<u64>,
}

/// Seals `ticket`, of `kind`, under `code`, expiring at `expires_at_ms` if
/// given, and splits it into its chunks, record 0's first. Refused
/// [`ShortCodeError::KindMismatch`] when `code` is not of the length `kind`
/// takes, and [`ShortCodeError::TooLarge`] past
/// [`SHORT_CODE_MAX_TICKET_BYTES`].
pub fn seal_short_ticket(
    code: &ShortCode,
    kind: ShortTicketKind,
    ticket: &[u8],
    expires_at_ms: Option<u64>,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, ShortCodeError> {
    if code.kind() != kind.code_kind() {
        return Err(ShortCodeError::KindMismatch);
    }
    if ticket.is_empty() || expires_at_ms == Some(0) {
        return Err(ShortCodeError::Malformed);
    }
    if ticket.len() > SHORT_CODE_MAX_TICKET_BYTES {
        return Err(ShortCodeError::TooLarge);
    }
    let sealed_len = SEAL_OVERHEAD + HEADER_BYTES + ticket.len();
    let per_chunk = SHORT_CODE_CHUNK_BYTES - 1;
    let total = sealed_len.div_ceil(per_chunk);
    let total_byte = u8::try_from(total).map_err(|_| ShortCodeError::TooLarge)?;

    let mut plaintext = Zeroizing::new(Vec::with_capacity(HEADER_BYTES + ticket.len()));
    plaintext.push(BODY_VERSION);
    plaintext.push(kind.code());
    plaintext.extend_from_slice(&expires_at_ms.unwrap_or(0).to_be_bytes());
    plaintext.extend_from_slice(ticket);
    let mut nonce = [0_u8; NONCE_BYTES];
    entropy
        .fill(&mut nonce)
        .map_err(|_| ShortCodeError::EntropyUnavailable)?;
    let ciphertext = seal_payload(&code.seal_key(), &nonce, &plaintext, &aad(total_byte))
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

/// Opens the ticket `chunks`, in record order, carry under `code`, as of
/// `now_ms`. Refused [`ShortCodeError::Unreadable`] when the chunks do not
/// fit together or were not sealed under `code` -- a wrong code and a
/// tampered chunk look alike -- and [`ShortCodeError::Expired`] once the
/// ticket's expiry has passed.
pub fn open_short_ticket(
    code: &ShortCode,
    chunks: &[Vec<u8>],
    now_ms: u64,
) -> Result<OpenedShortTicket, ShortCodeError> {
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
    if sealed.len() < SEAL_OVERHEAD + HEADER_BYTES + 1 {
        return Err(ShortCodeError::Unreadable);
    }
    let mut nonce = [0_u8; NONCE_BYTES];
    nonce.copy_from_slice(&sealed[..NONCE_BYTES]);
    let plaintext = Zeroizing::new(
        open_payload(
            &code.seal_key(),
            &nonce,
            &sealed[NONCE_BYTES..],
            &aad(chunks[0][0]),
        )
        .map_err(|_| ShortCodeError::Unreadable)?,
    );
    let kind = ShortTicketKind::from_code(plaintext[1]).ok_or(ShortCodeError::Unreadable)?;
    if plaintext[0] != BODY_VERSION || kind.code_kind() != code.kind() {
        return Err(ShortCodeError::Unreadable);
    }
    let mut expiry = [0_u8; 8];
    expiry.copy_from_slice(&plaintext[2..HEADER_BYTES]);
    let expires_at_ms = Some(u64::from_be_bytes(expiry)).filter(|expiry| *expiry != 0);
    if expires_at_ms.is_some_and(|expiry| now_ms >= expiry) {
        return Err(ShortCodeError::Expired);
    }
    Ok(OpenedShortTicket {
        kind,
        ticket: plaintext[HEADER_BYTES..].to_vec(),
        expires_at_ms,
    })
}

fn aad(total: u8) -> Vec<u8> {
    let mut aad = Vec::with_capacity(AAD_PREFIX.len() + 1);
    aad.extend_from_slice(AAD_PREFIX);
    aad.push(total);
    aad
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeError {
    #[error("the code is not 8 or 10 characters of the code alphabet")]
    Malformed,
    #[error("the code's length does not fit what it stands for")]
    KindMismatch,
    #[error("the ticket is too large for a short code")]
    TooLarge,
    #[error("the records were not sealed under this code, or were altered")]
    Unreadable,
    #[error("the code has expired")]
    Expired,
    #[error("entropy is unavailable")]
    EntropyUnavailable,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntropyError;

    struct Fixed(u8);

    impl EntropySource for Fixed {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            Ok(())
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn parsing_normalizes_as_crockford_reads() {
        let code = ShortCode::parse("7k2p-9qxm").unwrap();
        assert_eq!(code.as_str(), "7K2P9QXM");
        assert_eq!(code.display(), "7K2P-9QXM");
        assert_eq!(code.kind(), ShortCodeKind::Space);
        assert_eq!(ShortCode::parse(" 7K2P 9QXM ").unwrap(), code);
        assert_eq!(ShortCode::parse("il0o-abcd").unwrap().as_str(), "1100ABCD");
        let friend = ShortCode::parse("4xh2k-9mq7r").unwrap();
        assert_eq!(friend.kind(), ShortCodeKind::Friend);
        assert_eq!(friend.display(), "4XH2K-9MQ7R");
        for bad in [
            "",
            "7K2P9QX",
            "7K2P9QXMA",
            "7K2P9QXU",
            "7K2P_9QXM",
            "7K2P9QXM7K2P9",
        ] {
            assert_eq!(
                ShortCode::parse(bad),
                Err(ShortCodeError::Malformed),
                "{bad}"
            );
        }
        assert_eq!(
            ShortCode::parse(&"-".repeat(SHORT_CODE_MAX_INPUT_CHARS + 1)),
            Err(ShortCodeError::Malformed)
        );
    }

    #[test]
    fn generated_codes_parse_back() {
        for kind in [ShortCodeKind::Space, ShortCodeKind::Friend] {
            let code = ShortCode::generate(kind, &mut Fixed(0xa5)).unwrap();
            assert_eq!(code.kind(), kind);
            assert_eq!(ShortCode::parse(&code.display()).unwrap(), code);
        }
        assert_eq!(
            ShortCode::generate(ShortCodeKind::Space, &mut Fixed(0))
                .unwrap()
                .as_str(),
            "00000000"
        );
    }

    #[test]
    fn derivation_matches_its_vectors() {
        let code = ShortCode::parse("7K2P-9QXM").unwrap();
        assert_eq!(
            hex(&*code.record_seed(0)),
            "203d023638ec032b5e795b97e0acfa3c2ed28d097d42c34cd15692107b49b68c"
        );
        assert_eq!(
            hex(&*code.record_seed(1)),
            "ca5985a1aac824fe2ef5f3fe8f69bce410cc74af86e930b1df19351b5f5a0331"
        );
        assert_eq!(
            hex(&*code.seal_key()),
            "b740176feeadf0822d5a87d10f0f1bffd977d55aa792fafc2f1eebf198b18890"
        );
        let friend = ShortCode::parse("4XH2K-9MQ7R").unwrap();
        assert_eq!(
            hex(&*friend.record_seed(0)),
            "b5aaaef3d93f531e47c4ad6d8d958bf046219ed88207ab9b0dde10b64b4c83c0"
        );
        assert_eq!(
            hex(&*friend.seal_key()),
            "ce971d1ce37c5b754b67c1c11487e06492fcc0e4a66ec6bc2f951ffcd4f95de8"
        );
    }

    #[test]
    fn a_sealed_ticket_matches_its_vector_and_opens() {
        let code = ShortCode::parse("7K2P9QXM").unwrap();
        let ticket = b"hubjoin-test-ticket";
        let chunks = seal_short_ticket(
            &code,
            ShortTicketKind::SpaceJoin,
            ticket,
            Some(1_700_000_000_000),
            &mut Fixed(7),
        )
        .unwrap();
        assert_eq!(chunks.len(), 1);
        assert_eq!(
            hex(&chunks[0]),
            "01070707070707070707070707070707070707070707070707\
             75debb9726dc02f9642e21f9e8ce49e3bdccc2dc44da208f1d1f1f820eab887a284ca2\
             e82510db082055c584e3",
        );
        let opened = open_short_ticket(&code, &chunks, 1_600_000_000_000).unwrap();
        assert_eq!(
            opened,
            OpenedShortTicket {
                kind: ShortTicketKind::SpaceJoin,
                ticket: ticket.to_vec(),
                expires_at_ms: Some(1_700_000_000_000),
            }
        );
    }

    #[test]
    fn a_long_ticket_spans_chunks_that_must_all_fit_together() {
        let code = ShortCode::parse("4XH2K9MQ7R").unwrap();
        let ticket: Vec<u8> = (0..2_000_u32).map(|index| index as u8).collect();
        let chunks = seal_short_ticket(
            &code,
            ShortTicketKind::FriendInvite,
            &ticket,
            None,
            &mut Fixed(3),
        )
        .unwrap();
        assert_eq!(chunks.len(), 4);
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.len() <= SHORT_CODE_CHUNK_BYTES)
        );
        assert_eq!(short_ticket_chunk_count(&chunks[0]), Ok(4));
        let opened = open_short_ticket(&code, &chunks, u64::MAX).unwrap();
        assert_eq!(opened.ticket, ticket);
        assert_eq!(opened.expires_at_ms, None);

        let mut swapped = chunks.clone();
        swapped.swap(1, 2);
        assert_eq!(
            open_short_ticket(&code, &swapped, 0),
            Err(ShortCodeError::Unreadable)
        );
        assert_eq!(
            open_short_ticket(&code, &chunks[..3], 0),
            Err(ShortCodeError::Unreadable)
        );
        let mut tampered = chunks.clone();
        tampered[2][100] ^= 1;
        assert_eq!(
            open_short_ticket(&code, &tampered, 0),
            Err(ShortCodeError::Unreadable)
        );
    }

    #[test]
    fn a_wrong_code_an_expired_ticket_and_an_oversize_one_are_refused() {
        let code = ShortCode::parse("7K2P9QXM").unwrap();
        let chunks = seal_short_ticket(
            &code,
            ShortTicketKind::SpaceInvite,
            b"invite",
            Some(5_000),
            &mut Fixed(1),
        )
        .unwrap();
        let other = ShortCode::parse("7K2P9QXN").unwrap();
        assert_eq!(
            open_short_ticket(&other, &chunks, 0),
            Err(ShortCodeError::Unreadable)
        );
        assert_eq!(
            open_short_ticket(&code, &chunks, 5_000),
            Err(ShortCodeError::Expired)
        );
        assert!(open_short_ticket(&code, &chunks, 4_999).is_ok());

        let oversize = vec![0_u8; SHORT_CODE_MAX_TICKET_BYTES + 1];
        assert_eq!(
            seal_short_ticket(
                &code,
                ShortTicketKind::SpaceJoin,
                &oversize,
                None,
                &mut Fixed(1)
            ),
            Err(ShortCodeError::TooLarge)
        );
        let largest = vec![0_u8; SHORT_CODE_MAX_TICKET_BYTES];
        let chunks = seal_short_ticket(
            &code,
            ShortTicketKind::SpaceJoin,
            &largest,
            None,
            &mut Fixed(1),
        )
        .unwrap();
        assert_eq!(chunks.len(), SHORT_CODE_MAX_CHUNKS);
        assert_eq!(
            seal_short_ticket(
                &code,
                ShortTicketKind::FriendInvite,
                b"x",
                None,
                &mut Fixed(1)
            ),
            Err(ShortCodeError::KindMismatch)
        );
        assert_eq!(
            short_ticket_chunk_count(&[0]),
            Err(ShortCodeError::Unreadable)
        );
        assert_eq!(
            short_ticket_chunk_count(&[9]),
            Err(ShortCodeError::Unreadable)
        );
    }
}
