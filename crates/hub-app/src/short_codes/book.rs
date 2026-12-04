//! The kept codes' book file: its encoding, decoding and atomic replacement.

use super::*;

/// The book's purpose name, bound into its sealing (ADR 0067).
pub(super) const BOOK_PURPOSE: &str = "short-codes";

/// The book at `path`, sealed under `files` (the short-code key). A read that fails now (an I/O
/// error) is a storage error and changes nothing. A damaged book never stops short codes for
/// good (never-brick NET-5): one whose seal opens keeps its publisher seed and every entry read
/// before the damage, and is written back at once; one whose seal does not open names nothing
/// and starts empty. Either way the damaged file is kept beside it as `<name>.damaged`.
pub(super) fn read_book(
    path: &std::path::Path,
    files: &SealedFiles,
) -> Result<ShortCodeBook, ShortCodeUseError> {
    let bytes = match files.read(path, BOOK_PURPOSE) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(ShortCodeBook::default()),
        // `InvalidData` is the seal not opening under this data folder's own short-code key:
        // the bytes are damaged. It is never a key mismatch that could heal: the key lives with
        // the folder (a lost key fails the whole store open first, which is Start fresh), no
        // flow re-keys it in place, and salvage does not copy this file into another folder.
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            tracing::warn!(%error, "short codes: the kept-codes book does not open; it starts empty");
            if let Err(error) = std::fs::rename(path, damaged_path(path)) {
                tracing::warn!(%error, "short codes: the damaged book was not kept aside");
                return Err(ShortCodeUseError::Storage);
            }
            return Ok(ShortCodeBook::default());
        }
        Err(_) => return Err(ShortCodeUseError::Storage),
    };
    if let Some(book) = decode_book(&bytes) {
        return Ok(book);
    }
    tracing::warn!("short codes: the kept-codes book is damaged; what it still names is kept");
    let salvaged = salvage_book(&bytes);
    if let Err(error) = std::fs::copy(path, damaged_path(path)) {
        tracing::warn!(%error, "short codes: the damaged book was not copied aside");
    }
    write_book(path, files, &salvaged)?;
    Ok(salvaged)
}

/// Where a damaged book is kept: beside it, `<name>.damaged` (the last one only).
fn damaged_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".damaged");
    path.with_file_name(name)
}

/// Seals `book` under `files` and replaces `path` with it atomically.
pub(super) fn write_book(
    path: &std::path::Path,
    files: &SealedFiles,
    book: &ShortCodeBook,
) -> Result<(), ShortCodeUseError> {
    files
        .write(path, BOOK_PURPOSE, &Zeroizing::new(encode_book(book)))
        .map_err(|_| ShortCodeUseError::Storage)
}

pub(super) const fn kind_code(kind: ShortTicketKind) -> u8 {
    match kind {
        ShortTicketKind::FriendInvite => 1,
        ShortTicketKind::SpaceInvite => 2,
        ShortTicketKind::SpaceJoin => 3,
        ShortTicketKind::Retired => 4,
        ShortTicketKind::Pairing => 5,
        ShortTicketKind::BotAdd => 6,
    }
}

pub(super) fn encode_short(bytes: &mut Vec<u8>, short: &KeptShort) {
    bytes.extend_from_slice(short.code.as_str().as_bytes());
    bytes.extend_from_slice(&short.secret);
    bytes.extend_from_slice(&short.expires_at_ms.to_be_bytes());
}

pub(super) fn encode_ticket(bytes: &mut Vec<u8>, ticket: &[u8]) {
    bytes.extend_from_slice(&u16::try_from(ticket.len()).unwrap_or(0).to_be_bytes());
    bytes.extend_from_slice(ticket);
}

/// The kept-codes file: the magic; the publisher's seed, if any; the friend
/// entry, if any -- its ticket, label, permanent secret and short code; the
/// Space entries, each its kind, code secret, expiry, Space, invite or join
/// link, ticket and short code, if any (its lifetime, text, secret and end);
/// the retirements waiting, each its code (a lookup code, or a short code's
/// text and end), subject, secret and the time past which it is no longer
/// needed; and, on a bot that showed them, its add codes' ticket, permanent
/// secret and short code.
pub(super) fn encode_book(book: &ShortCodeBook) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(BOOK_MAGIC.to_vec());
    match &book.publisher {
        Some(publisher) => {
            bytes.push(1);
            bytes.extend_from_slice(&publisher.seed()[..]);
        }
        None => bytes.push(0),
    }
    match &book.friend {
        Some(friend) => {
            bytes.push(1);
            encode_ticket(&mut bytes, &friend.ticket);
            let label = friend.label.as_deref().unwrap_or_default();
            bytes.push(u8::try_from(label.len()).unwrap_or(0));
            bytes.extend_from_slice(label.as_bytes());
            match &friend.permanent {
                Some(secret) => {
                    bytes.push(1);
                    bytes.extend_from_slice(secret);
                }
                None => bytes.push(0),
            }
            match &friend.member {
                Some(member) => {
                    bytes.push(1);
                    bytes.extend_from_slice(&member.secret);
                    bytes.extend_from_slice(&member.sealed_at_ms.to_be_bytes());
                }
                None => bytes.push(0),
            }
            match &friend.short {
                Some(short) => {
                    bytes.push(1);
                    encode_short(&mut bytes, short);
                }
                None => bytes.push(0),
            }
        }
        None => bytes.push(0),
    }
    bytes.push(u8::try_from(book.space.len()).unwrap_or(u8::MAX));
    for kept in &book.space {
        bytes.push(kind_code(kept.kind));
        bytes.extend_from_slice(&kept.secret);
        match kept.expires_at_ms {
            Some(expiry) => {
                bytes.push(1);
                bytes.extend_from_slice(&expiry.to_be_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend_from_slice(kept.room_id.as_bytes());
        bytes.extend_from_slice(kept.operation_id.as_bytes());
        encode_ticket(&mut bytes, &kept.ticket);
        match &kept.short {
            Some(short) => {
                bytes.push(1);
                bytes.push(short.lifetime.code());
                bytes.extend_from_slice(&short.chars());
                bytes.extend_from_slice(&short.secret);
                encode_end(&mut bytes, short.ends_at_ms);
            }
            None => bytes.push(0),
        }
    }
    bytes.extend_from_slice(
        &u16::try_from(book.retirements.len())
            .unwrap_or(0)
            .to_be_bytes(),
    );
    for retirement in &book.retirements {
        match retirement.code {
            RetiredCode::Lookup(_) => bytes.push(RETIRED_LOOKUP),
            RetiredCode::Short { chars, ends_at_ms } => {
                bytes.push(RETIRED_SHORT);
                bytes.extend_from_slice(&chars);
                encode_end(&mut bytes, ends_at_ms);
            }
        }
        bytes.extend_from_slice(&retirement.subject.to_bytes());
        bytes.extend_from_slice(&retirement.secret);
        bytes.extend_from_slice(&retirement.until_ms.to_be_bytes());
    }
    // The bot add codes close the book, only on a bot that showed them: a
    // person's book has no such section at all.
    if let Some(bot_add) = &book.bot_add {
        encode_ticket(&mut bytes, &bot_add.ticket);
        match &bot_add.permanent {
            Some(secret) => {
                bytes.push(1);
                bytes.extend_from_slice(secret);
            }
            None => bytes.push(0),
        }
        match &bot_add.short {
            Some(short) => {
                bytes.push(1);
                encode_short(&mut bytes, short);
            }
            None => bytes.push(0),
        }
    }
    bytes
}

/// The characters a short code's normalized text is made of (Crockford base32, as
/// `hub_crypto::short_code` writes it).
const SHORT_CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A retirement's form byte: a lookup code's, or a Space short code's.
const RETIRED_LOOKUP: u8 = 2;
const RETIRED_SHORT: u8 = 1;

/// An end that may be never: a flag, then the time.
fn encode_end(bytes: &mut Vec<u8>, ends_at_ms: Option<u64>) {
    match ends_at_ms {
        Some(ends) => {
            bytes.push(1);
            bytes.extend_from_slice(&ends.to_be_bytes());
        }
        None => bytes.push(0),
    }
}

pub(super) fn decode_book(bytes: &[u8]) -> Option<ShortCodeBook> {
    if bytes.len() > MAX_BOOK_BYTES {
        return None;
    }
    let mut book = ShortCodeBook::default();
    decode_into(bytes, &mut book)?;
    Some(book)
}

/// What a damaged book still names: its publisher seed (the permanent codes' key) and every
/// entry read before the damage. Without a seed nothing in it can be used, so it is empty.
///
/// Edges: (1) damage inside the seed itself leaves nothing, and the permanent codes change.
/// (2) damage inside the friend section drops the friend entry, so its permanent secret is
/// lost and the permanent friend code changes even though the seed is kept; Space codes and
/// retirements after the damage are lost too (their lookup tickets expire on their own).
pub(super) fn salvage_book(bytes: &[u8]) -> ShortCodeBook {
    let mut book = ShortCodeBook::default();
    let _complete = decode_into(&bytes[..bytes.len().min(MAX_BOOK_BYTES)], &mut book);
    if book.publisher.is_none() {
        return ShortCodeBook::default();
    }
    book
}

/// Reads `bytes` into `book` section by section; `None` at the first damage, with what was read
/// before it left in `book`.
fn decode_into(bytes: &[u8], book: &mut ShortCodeBook) -> Option<()> {
    let mut reader = Reader(bytes.strip_prefix(BOOK_MAGIC.as_slice())?);
    if reader.flag()? {
        let seed = Zeroizing::new(reader.array::<32>()?);
        book.publisher = Some(ShortCodePublisher::from_seed(seed));
    }
    if reader.flag()? {
        let ticket = reader.ticket()?;
        let label_len = usize::from(reader.byte()?);
        if label_len > SHORT_CODE_LABEL_BYTES {
            return None;
        }
        let label = std::str::from_utf8(reader.take(label_len)?).ok()?;
        let permanent = if reader.flag()? {
            Some(reader.array::<SHORT_CODE_SECRET_BYTES>()?)
        } else {
            None
        };
        let member = if reader.flag()? {
            Some(MemberCode {
                secret: reader.array::<SHORT_CODE_SECRET_BYTES>()?,
                sealed_at_ms: u64::from_be_bytes(reader.array::<8>()?),
            })
        } else {
            None
        };
        let short = if reader.flag()? {
            Some(reader.short()?)
        } else {
            None
        };
        book.friend = Some(FriendCodes {
            ticket,
            label: Some(label.to_owned()).filter(|label| !label.is_empty()),
            permanent,
            member,
            short,
        });
    }
    // At most `u8::MAX` by the encoding; the creation path keeps the live ones at
    // `MAX_SPACE_CODES`, and a book holding more still reads (never-brick NET-5).
    let count = usize::from(reader.byte()?);
    for _ in 0..count {
        let kind = match reader.byte()? {
            2 => ShortTicketKind::SpaceInvite,
            3 => ShortTicketKind::SpaceJoin,
            _ => return None,
        };
        let secret = reader.array::<SHORT_CODE_SECRET_BYTES>()?;
        let expires_at_ms = if reader.flag()? {
            Some(u64::from_be_bytes(reader.array::<8>()?))
        } else {
            None
        };
        let room_id = RoomId::from_bytes(reader.array::<32>()?);
        let operation_id = RoomOperationId::from_bytes(reader.array::<32>()?);
        let ticket = reader.ticket()?;
        let short = if reader.flag()? {
            let lifetime = SpaceShortCodeLifetime::from_code(reader.byte()?)?;
            // Checked as code text only: its memory-hard record root waits for a publish,
            // off the async workers, never this read under the book's lock.
            let chars = reader.array::<SHORT_CODE_CHARS>()?;
            if !chars.iter().all(|byte| SHORT_CODE_ALPHABET.contains(byte)) {
                return None;
            }
            Some(KeptSpaceShort {
                chars,
                secret: reader.array::<SHORT_CODE_SECRET_BYTES>()?,
                lifetime,
                ends_at_ms: reader.end()?,
            })
        } else {
            None
        };
        let publisher = book.publisher.as_ref()?.public_key();
        book.space.push(KeptSpaceCode {
            code: PermanentCode::bind(&publisher, &secret, CodeSubject::Room(room_id)),
            secret,
            expires_at_ms,
            kind,
            ticket,
            room_id,
            operation_id,
            short,
        });
    }
    let count = usize::from(u16::from_be_bytes(reader.array::<2>()?));
    if count > MAX_PENDING_RETIREMENTS {
        return None;
    }
    for _ in 0..count {
        let short = match reader.byte()? {
            RETIRED_LOOKUP => None,
            RETIRED_SHORT => Some((reader.array::<SHORT_CODE_CHARS>()?, reader.end()?)),
            _ => return None,
        };
        let subject = CodeSubject::from_bytes(reader.take(CodeSubject::BYTES)?)?;
        let secret = reader.array::<SHORT_CODE_SECRET_BYTES>()?;
        let until_ms = u64::from_be_bytes(reader.array::<8>()?);
        let publisher = book.publisher.as_ref()?.public_key();
        let code = match short {
            None => RetiredCode::Lookup(PermanentCode::bind(&publisher, &secret, subject)),
            Some((chars, ends_at_ms)) => {
                // Only a Space short code is retired by its text.
                if !matches!(subject, CodeSubject::Room(_))
                    || !ShortCode::is_code_text(std::str::from_utf8(&chars).ok()?)
                {
                    return None;
                }
                RetiredCode::Short { chars, ends_at_ms }
            }
        };
        book.retirements.push(Retirement {
            code,
            secret,
            subject,
            until_ms,
        });
    }
    if !reader.0.is_empty() {
        let ticket = reader.ticket()?;
        let permanent = if reader.flag()? {
            Some(reader.array::<SHORT_CODE_SECRET_BYTES>()?)
        } else {
            None
        };
        let short = if reader.flag()? {
            Some(reader.short()?)
        } else {
            None
        };
        book.bot_add = Some(BotAddCodes {
            ticket,
            permanent,
            short,
        });
    }
    let has_codes = book.friend.is_some()
        || book.bot_add.is_some()
        || !book.space.is_empty()
        || !book.retirements.is_empty();
    (reader.0.is_empty() && (book.publisher.is_some() || !has_codes)).then_some(())
}

/// A cursor over a kept-codes file.
pub(super) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.0.len() < len {
            return None;
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|taken| taken[0])
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    /// A presence flag: `0` or `1`.
    fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// An end that may be never, as [`encode_end`] wrote it.
    fn end(&mut self) -> Option<Option<u64>> {
        Some(if self.flag()? {
            Some(u64::from_be_bytes(self.array::<8>()?))
        } else {
            None
        })
    }

    fn short(&mut self) -> Option<KeptShort> {
        let code =
            ShortCode::parse(std::str::from_utf8(self.take(SHORT_CODE_CHARS)?).ok()?).ok()?;
        let secret = self.array::<SHORT_CODE_SECRET_BYTES>()?;
        let expires_at_ms = u64::from_be_bytes(self.array::<8>()?);
        Some(KeptShort {
            code,
            secret,
            expires_at_ms,
        })
    }

    fn ticket(&mut self) -> Option<Vec<u8>> {
        let len = usize::from(u16::from_be_bytes(self.array::<2>()?));
        if len == 0 || len > SHORT_CODE_MAX_TICKET_BYTES {
            return None;
        }
        Some(self.take(len)?.to_vec())
    }
}
