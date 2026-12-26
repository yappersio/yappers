//! Short codes on this device (plan slice FF1, ADR 0009 and ADR 0055
//! amendments of 2026-09-28; P-CR01, R-FRIEND-1): the personal friend
//! codes and the Space codes this device shares, published through a
//! [`ShortCodeRegistry`] and republished while they live; and resolving a
//! code someone typed or pasted into what it stands for. The code formats,
//! the publisher binding and the sealing live in `hub_crypto::short_code`,
//! the records in `hub_net::short_code_registry`.
//!
//! ## What a code stands for
//!
//! Friend lookup tickets carry exact canonical FriendDiscovery, also shared
//! as `hubfriend1:`. Space lookup tickets retain the binary body of their
//! `yapinvite1:` or `yapjoin1:` link. The existing signed lookup envelope keeps
//! its publisher binding, display name and friend-request work metadata.
//!
//! ## The publisher
//!
//! This device signs every ticket it shares with one publisher key
//! ([`ShortCodePublisher`]), made with its first code and kept with the
//! codes. Every code is bound to it, so nobody who learns a code can make it
//! stand for anything else.
//!
//! ## Friend codes
//!
//! The owner's hybrid choice (R-FRIEND-1, 2026-10-06):
//! - the short friend code, `XXXXX-XXXXX`, lives [`FRIEND_CODE_LIFETIME_MS`]
//!   and is made anew once less than [`FRIEND_CODE_RENEW_BEFORE_MS`] of it
//!   is left, whether asked for or by the republisher; Space member cards
//!   carry no code, and a member asks the device for the invite instead
//!   (`crate::AccountShortCodeClient::member_friend_invite`);
//! - the permanent friend code, `YAPPERS:` and 26 characters
//!   (`hub_crypto::PermanentCode`), is shared by QR, link or copy and lives
//!   until it is rotated.
//!
//! Both stand for current root/service-verifiable discovery. Each pass obtains
//! the current control image and publishes changed discovery/name bytes under
//! the retained publisher and lookup keys. A device-route renewal does not
//! change discovery; missing setup remains pending without inventing authority.
//!
//! ## Showing a friend code soon
//!
//! The operator's pkarr relay takes two writes from one address at once,
//! then one every four seconds, and a code is two records or more. So a
//! code asked for is published alone, the other one following in the
//! background (`crate::AccountShortCodeClient`); a code the registry took
//! as it stands within [`FRIEND_CODE_HELD_FOR_MS`] is not published again
//! when asked for, which the device notes in `short-codes-held.v1` so it
//! holds across restarts; one publish of each code runs at a time, so an
//! ask during the republisher's publish waits for it rather than writing
//! again; and on a public network the republisher's first pass makes and
//! publishes the short code before anyone asks, which Home would ask for at
//! once anyway.
//!
//! ## The work asked of strangers
//!
//! Backlog item 7h: a friend code's ticket carries, in its extension
//! region, the proof of work the account asks of a friend request from a
//! stranger (`crate::friend_request_policy`), as the pending window makes it
//! when the ticket is sealed. The republisher compares it with the one
//! published whenever a request arrives and, while it asks for work, whenever
//! the account's projection changes (an answered request frees the window),
//! and publishes the friend codes at once when it changed; each publish tells the app the level it published,
//! which is the one requests are held to. A resolver hands it on
//! ([`ResolvedShortCode::FriendInvite`]) for the sender to solve.
//!
//! ## Kept codes
//!
//! This device keeps what it shares in `short-codes.v1` in the data
//! directory, replaced whole and synced on every change: the publisher key,
//! the friend invite with its codes, and at most [`MAX_SPACE_CODES`] Space
//! codes with their ticket and expiry. A Space code is a lookup code
//! (`YAPPERS:`, the friend code's format): one per invite or join link, living
//! as long as what it stands for -- the invite's expiry, the join link's own
//! expiry, or until revoked for a link without one. The republisher
//! ([`spawn_short_code_republisher`]) publishes every kept code again every
//! [`SHORT_CODE_REPUBLISH_EVERY`], a friend code only when the registry did
//! not take it within that time, and forgets a Space code once it expires,
//! or once this device's state shows the account left or was removed from
//! its Space, or the account's directory hides it here
//! (`crate::scoped_room::departed_here`), or, for a join link, once the
//! Space's state shows the link no longer admits (revoked, expired or used
//! up).
//!
//! A Space code also has a short code, `XXXXX-XXXXX`, while it lives: a day,
//! a week (the default), a month or until revoked, as the person sharing it
//! chose ([`SpaceShortCodeLifetime`]). It stands for the same ticket, is bound
//! to its own end (`hub_crypto::ShortCode::bind_space`), and is republished
//! on the same passes and the same reseal window as its lookup code, so a
//! code that lives until revoked costs no more writes per week than one that
//! lives a week. Every short code's ticket is written once per record day it
//! may be looked up on (REL-19: the record root is salted with the day, so a
//! dictionary of roots serves one day only): today's at once, so the code
//! resolves when it is handed out, and the other days owed to the republisher
//! (`publish_short_days`, `OwedShortDays`). If today's records are absent,
//! [`resolve_short_ticket`] also tries yesterday's keys so an issuer that went
//! offline before republishing can still be found across midnight.
//! Rotating it ([`ShortCodes::rotate_space_short_code`]) retires
//! the old one and makes a new one of the same lifetime; revoking or
//! forgetting the Space code retires both.
//! Failed passes retry after one second, backing off to one minute. A code
//! nobody republishes lapses at the relay. Rotating a friend code keeps only
//! the new one, and revoking a Space code, or cancelling the invite or
//! revoking the join link it stands for, stops its republishing. A lookup code
//! that leaves the book this way is also retired at once: a ticket only this
//! device can sign, written over its record 0, which resolvers read as no
//! record (`lifecycle`). A lookup ticket expires
//! `hub_crypto::LOOKUP_TICKET_LIFETIME_MS` after it is sealed and is resealed
//! once less than five days of it are left; meanwhile each pass reads the code
//! back and rewrites it if the registry no longer answers it with this
//! device's ticket. Every change to the book is made whole under its lock, and
//! the friend codes are published and changed under one friend lock, so a
//! rotation and a concurrent ask or pass never undo one another. The short
//! friend code has a lock of its own, so whoever waits for it on Home does not
//! wait for the records of the others, which go out one per relay turn.
//!
//! ## Threat model
//!
//! See `hub_crypto::short_code`: a short code holds 50 bits, each guess a
//! lookup at a rate-limited relay; a lookup code holds 128. Every record is
//! ciphertext under a key only the code gives, signed by this device's
//! publisher key, which the code itself binds. Anyone holding a code can write
//! its records: a holder can withhold a code until this device rewrites them,
//! and against a relay that keeps the packet with the newest timestamp, until
//! the code is rotated or revoked.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hub_core::{
    bot_add::{BotAddPolicy, BotAddTicket},
    codec::{decode_canonical_body, encode_canonical_body},
    friend_invite::FriendInvite,
    ids::{AccountId, RoomId, RoomOperationId},
    room_member_profile_card::MemberInvite,
    scoped_link::SCOPED_INVITE_LINK_PREFIX,
};
use hub_crypto::data_at_rest::SealedFiles;
use hub_crypto::{
    CodeSubject, DeviceKeyBundle, LOOKUP_TICKET_LIFETIME_MS, OsEntropy, PermanentCode,
    SHORT_CODE_CHARS, SHORT_CODE_LABEL_BYTES, SHORT_CODE_MAX_CHUNKS, SHORT_CODE_MAX_TICKET_BYTES,
    SHORT_CODE_SECRET_BYTES, ShortCode, ShortCodeError, ShortCodePublisher, ShortCodeRecords,
    ShortCodeSecret, ShortTicket, ShortTicketKind, generate_code_secret, seal_permanent_ticket,
    seal_short_ticket, short_code_publish_days, short_code_record_day,
};
use hub_net::short_code_registry::{
    ShortCodeLookup, ShortCodeLookupError, ShortCodeRegistry, awaited, publish_all,
};
use tokio::time::Instant;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    AccountShortCodeError, HubApp, scoped_invite_link::ScopedInviteLink,
    scoped_join_link::ScopedJoinLink,
};

mod book;
mod error;
mod lifecycle;
pub use error::ShortCodeUseError;
use lifecycle::{
    Lifecycle, MAX_PENDING_RETIREMENTS, PERMANENT_HELD_FOR_MS, RetiredCode, Retirement,
    parse_short, publish_retirement, publish_space_short, queue_retirements, space_retirements,
    space_ticket_expiry,
};
mod payload;
use payload::{discovery_invite, invite_body_error, ticket_binary, ticket_text};
mod republisher;
use book::*;
pub use republisher::spawn_short_code_republisher;
#[cfg(test)]
use republisher::{republish_now_ms, republish_pass};

/// The most Space codes this device keeps at once.
///
/// bound: live -- Space codes kept now; freed when a code is removed; checked again under the book
/// lock, and a damaged book is repaired (NET-5).
pub const MAX_SPACE_CODES: usize = 64;
/// How often every kept code is published again: inside the renewal window
/// ([`FRIEND_CODE_RENEW_BEFORE_MS`]), so a pass always comes to make a short
/// friend code anew before it expires, and seldom enough that many devices
/// behind one IP address stay under the pkarr relay's limit on writes from
/// it (`hub_net::short_code_registry::RELAY_IP_WRITE_REFILL`). The relay keeps a
/// record for days; a changed code is published at once, not at the next
/// pass.
pub const SHORT_CODE_REPUBLISH_EVERY: Duration = Duration::from_secs(45 * 60);
/// How long a short friend code lives.
pub const FRIEND_CODE_LIFETIME_MS: u64 = 24 * 60 * 60 * 1_000;
/// How much of a short friend code's life must be left for it to be handed
/// out, or kept by the republisher; with less, a new one is made.
pub const FRIEND_CODE_RENEW_BEFORE_MS: u64 = 60 * 60 * 1_000;
const _: () = assert!(
    SHORT_CODE_REPUBLISH_EVERY.as_millis() < FRIEND_CODE_RENEW_BEFORE_MS as u128,
    "a republish pass must come inside every renewal window"
);
const SHORT_CODE_RETRY_INITIAL: Duration = Duration::from_secs(1);
const SHORT_CODE_RETRY_MAX: Duration = Duration::from_secs(60);
/// #10: the fast retries a failed pass gets; past them the codes wait for the next periodic
/// pass, which gets the same again.
const SHORT_CODE_RETRIES: u32 = 10;
/// The file the kept codes live in, in the data directory.
const BOOK_FILE: &str = "short-codes.v1";
/// How long a friend code's records, once published, are taken as held by
/// the registry when the code is asked for: the operator's pkarr relay keeps
/// a record for days, so a code published within the last day is handed out
/// at once instead of being published again.
const FRIEND_CODE_HELD_FOR_MS: u64 = 24 * 60 * 60 * 1_000;
/// The file the held friend codes are noted in, in the data directory.
const HELD_FILE: &str = "short-codes-held.v1";
const HELD_MAGIC: &[u8; 6] = b"hubsh1";
/// How long a bot add short code lives: 24 hours, as a friend code does.
pub const BOT_ADD_CODE_LIFETIME_MS: u64 = 24 * 60 * 60 * 1_000;
const _: () = assert!(hub_core::bot_add::BOT_ADD_TICKET_BYTES <= SHORT_CODE_MAX_TICKET_BYTES);
/// The held-codes file's purpose name, bound into its sealing (ADR 0067).
const HELD_PURPOSE: &str = "short-codes-held";
/// The held-codes file: the magic, then for each friend code -- short,
/// permanent and member -- a flag, the fingerprint and when it was published.
const HELD_BYTES: usize = HELD_MAGIC.len() + 3 * (1 + 32 + 8);
const BOOK_MAGIC: &[u8; 6] = b"hubsc1";
/// A kept short code's bytes: the code, its secret and its expiry.
const KEPT_SHORT_BYTES: usize = SHORT_CODE_CHARS + SHORT_CODE_SECRET_BYTES + 8;
/// The largest kept-codes file: the magic, the publisher, the friend entry
/// and every Space entry at their bounds.
///
/// bound: object -- the size of one item; nothing accumulates.
const MAX_BOOK_BYTES: usize = BOOK_MAGIC.len()
    + 1
    + 32
    + (1 + 2 + SHORT_CODE_MAX_TICKET_BYTES + 1 + SHORT_CODE_LABEL_BYTES)
    + (1 + SHORT_CODE_SECRET_BYTES)
    + (1 + SHORT_CODE_SECRET_BYTES + 8)
    + (1 + KEPT_SHORT_BYTES)
    + (2 + hub_core::bot_add::BOT_ADD_TICKET_BYTES
        + 1
        + SHORT_CODE_SECRET_BYTES
        + 1
        + KEPT_SHORT_BYTES)
    + 1
    + MAX_SPACE_CODES
        * (1 + SHORT_CODE_SECRET_BYTES
            + 1
            + 8
            + 32
            + 32
            + 2
            + SHORT_CODE_MAX_TICKET_BYTES
            + (1 + 1 + SHORT_CODE_CHARS + SHORT_CODE_SECRET_BYTES + 1 + 8))
    + 2
    + MAX_PENDING_RETIREMENTS
        * (1 + SHORT_CODE_CHARS + 1 + 8 + CodeSubject::BYTES + SHORT_CODE_SECRET_BYTES + 8);

/// One short code this device shares: the code, the secret it was bound
/// with, and when it expires. Its `Debug` hides the code and the secret.
#[derive(Clone, PartialEq, Eq)]
struct KeptShort {
    code: ShortCode,
    secret: ShortCodeSecret,
    expires_at_ms: u64,
}

impl KeptShort {
    /// A new code of `publisher` for `subject`, expiring at `expires_at_ms`.
    fn new(
        publisher: &ShortCodePublisher,
        subject: CodeSubject,
        expires_at_ms: u64,
    ) -> Result<Self, ShortCodeUseError> {
        let secret = generate_code_secret(&mut OsEntropy)?;
        Ok(Self {
            code: ShortCode::bind(&publisher.public_key(), &secret, expires_at_ms, subject)?,
            secret,
            expires_at_ms,
        })
    }

    const fn is_live(&self, now_ms: u64) -> bool {
        now_ms < self.expires_at_ms
    }

    /// Whether a friend code is too close to its end to be handed out.
    const fn is_due(&self, now_ms: u64) -> bool {
        now_ms.saturating_add(FRIEND_CODE_RENEW_BEFORE_MS) >= self.expires_at_ms
    }
}

/// The friend invite this device shares and the codes standing for it. Its
/// `Debug` hides the codes and their secrets.
#[derive(Clone, PartialEq, Eq)]
struct FriendCodes {
    /// The invite's binary form.
    ticket: Vec<u8>,
    /// The owner's display name, as the codes' resolvers see it.
    label: Option<String>,
    /// The permanent friend code's secret, if one is shared.
    permanent: Option<ShortCodeSecret>,
    /// #150: the member code's secret and its last seal, if one is shared.
    member: Option<MemberCode>,
    /// The short friend code, if one is shared.
    short: Option<KeptShort>,
}

/// #150: the member code's secret and when its ticket was last sealed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MemberCode {
    secret: ShortCodeSecret,
    sealed_at_ms: u64,
}

/// The bot add codes this bot shares: the ticket both stand for, and the
/// permanent and short code secrets. Its `Debug` hides the secrets.
#[derive(Clone, PartialEq, Eq)]
struct BotAddCodes {
    /// The canonical `BotAddTicket` both codes stand for.
    ticket: Vec<u8>,
    permanent: Option<ShortCodeSecret>,
    short: Option<KeptShort>,
}

/// The bot add codes as the CLI and the bot print them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotAddCode {
    pub permanent: PermanentCode,
    pub short: ShortCode,
    pub short_expires_at_ms: u64,
    pub policy: BotAddPolicy,
}

impl std::fmt::Debug for BotAddCodes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BotAddCodes")
            .field("ticket_bytes", &self.ticket.len())
            .field("permanent", &self.permanent.is_some())
            .field("short", &self.short)
            .finish_non_exhaustive()
    }
}

/// One Space code this device shares: a lookup code of this device's
/// publisher and `secret`. Its `Debug` hides the secret.
#[derive(Clone, PartialEq, Eq)]
struct KeptSpaceCode {
    code: PermanentCode,
    secret: ShortCodeSecret,
    /// When it stops standing for its ticket; `None`: when revoked.
    expires_at_ms: Option<u64>,
    kind: ShortTicketKind,
    /// The ticket's binary form.
    ticket: Vec<u8>,
    room_id: RoomId,
    /// The invite, or the join link, it stands for.
    operation_id: RoomOperationId,
    /// Its short code, while one is shared.
    short: Option<KeptSpaceShort>,
}

impl KeptSpaceCode {
    fn is_live(&self, now_ms: u64) -> bool {
        self.expires_at_ms.is_none_or(|expiry| now_ms < expiry)
    }
}

/// How long a Space short code lives, as the person sharing it chose: the
/// owner's choice of 2026-12-04, a week by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpaceShortCodeLifetime {
    Day,
    #[default]
    Week,
    Month,
    /// Until it is rotated or revoked, or the Space code ends.
    Never,
}

impl SpaceShortCodeLifetime {
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

    /// When a code of this lifetime made at `now_ms` ends; `None`: never.
    #[must_use]
    pub const fn ends_at(self, now_ms: u64) -> Option<u64> {
        match self {
            Self::Day => Some(now_ms.saturating_add(Self::DAY_MS)),
            Self::Week => Some(now_ms.saturating_add(7 * Self::DAY_MS)),
            Self::Month => Some(now_ms.saturating_add(30 * Self::DAY_MS)),
            Self::Never => None,
        }
    }

    /// The name the desktop's commands use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Never => "never",
        }
    }

    /// The lifetime [`Self::name`] names.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Day, Self::Week, Self::Month, Self::Never]
            .into_iter()
            .find(|lifetime| lifetime.name() == name)
    }

    /// Its byte in the kept-codes file.
    const fn code(self) -> u8 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Never => 0,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Day),
            7 => Some(Self::Week),
            30 => Some(Self::Month),
            0 => Some(Self::Never),
            _ => None,
        }
    }
}

/// A Space code's short code: its normalized text, the secret it was bound
/// with, the lifetime chosen and its end. The text is parsed into a
/// [`ShortCode`] (a memory-hard record root) only off the async workers, when
/// the code is published or retired ([`Self::code`]), never as the book is
/// read. Its `Debug` hides the code and the secret.
#[derive(Clone, PartialEq, Eq)]
struct KeptSpaceShort {
    chars: [u8; SHORT_CODE_CHARS],
    secret: ShortCodeSecret,
    lifetime: SpaceShortCodeLifetime,
    /// `None`: it lives until rotated or revoked.
    ends_at_ms: Option<u64>,
}

impl KeptSpaceShort {
    /// A new short code of `publisher` for `room_id`, living `lifetime` from
    /// `now_ms`; its memory-hard binding runs off the async workers.
    async fn new(
        publisher: &ShortCodePublisher,
        room_id: RoomId,
        lifetime: SpaceShortCodeLifetime,
        now_ms: u64,
    ) -> Result<Self, ShortCodeUseError> {
        let secret = generate_code_secret(&mut OsEntropy)?;
        let ends_at_ms = lifetime.ends_at(now_ms);
        let public_key = publisher.public_key();
        let code = tokio::task::spawn_blocking(move || {
            ShortCode::bind_space(&public_key, &secret, ends_at_ms, room_id)
        })
        .await
        .map_err(|_| ShortCodeUseError::BindingUnavailable)??;
        let mut chars = [0_u8; SHORT_CODE_CHARS];
        chars.copy_from_slice(code.as_str().as_bytes());
        Ok(Self {
            chars,
            secret,
            lifetime,
            ends_at_ms,
        })
    }

    /// The code itself.
    fn code(&self) -> Result<ShortCode, ShortCodeUseError> {
        parse_short(self.chars)
    }

    fn is_live(&self, now_ms: u64) -> bool {
        self.ends_at_ms.is_none_or(|ends| now_ms < ends)
    }

    /// The code's normalized text, as the kept-codes file holds it.
    const fn chars(&self) -> [u8; SHORT_CODE_CHARS] {
        self.chars
    }

    /// The code as shown, `XXXXX-XXXXX`, without its record root.
    fn display(&self) -> String {
        let text = String::from_utf8_lossy(&self.chars);
        let half = SHORT_CODE_CHARS / 2;
        format!("{}-{}", &text[..half], &text[half..])
    }

    fn shared(&self) -> SharedSpaceShort {
        SharedSpaceShort {
            code: self.display(),
            lifetime: self.lifetime,
            ends_at_ms: self.ends_at_ms,
        }
    }
}

impl std::fmt::Debug for KeptSpaceShort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeptSpaceShort")
            .field("lifetime", &self.lifetime)
            .field("ends_at_ms", &self.ends_at_ms)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for KeptShort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeptShort")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for FriendCodes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendCodes")
            .field("ticket_bytes", &self.ticket.len())
            .field("permanent", &self.permanent.is_some())
            .field("short", &self.short)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for KeptSpaceCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeptSpaceCode")
            .field("code", &self.code)
            .field("kind", &self.kind)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("short", &self.short)
            .finish_non_exhaustive()
    }
}

/// Every code this device shares (see the module doc).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ShortCodeBook {
    publisher: Option<ShortCodePublisher>,
    friend: Option<FriendCodes>,
    /// The bot add codes, on a bot account that showed them.
    bot_add: Option<BotAddCodes>,
    space: Vec<KeptSpaceCode>,
    /// Codes that left the book, their retirement still to be written
    /// (`lifecycle`).
    retirements: Vec<Retirement>,
}

/// One of the two friend codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FriendCodeForm {
    /// The short friend code, `XXXXX-XXXXX`.
    Short,
    /// The permanent friend code, `YAPPERS:...`.
    Permanent,
    /// #150: the member code on this account's Space member cards.
    Member,
}

impl FriendCodeForm {
    const BOTH: [Self; 3] = [Self::Short, Self::Permanent, Self::Member];

    /// The lock one publish of this code holds (see [`ShortCodeState`]).
    const fn lock(self, state: &ShortCodeState) -> &tokio::sync::Mutex<()> {
        match self {
            Self::Short => &state.friend_short,
            Self::Permanent | Self::Member => &state.friend,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Short => 0,
            Self::Permanent => 1,
            Self::Member => 2,
        }
    }
}

/// A friend code's records the registry took: what they carried
/// ([`friend_fingerprint`]) and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeldRecords {
    fingerprint: [u8; 32],
    published_at_ms: u64,
}

/// A kept code the republisher can retry on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeptKey {
    /// The friend invite's codes.
    Friend,
    /// The bot add codes.
    BotAdd,
    /// One Space code.
    Space(PermanentCode),
}

/// This app's kept codes, read from disk once (see the module doc), and the
/// registry chosen in place of the pkarr relays, if any.
#[derive(Default)]
pub(crate) struct ShortCodeState {
    book: Mutex<Option<ShortCodeBook>>,
    registry: Mutex<Option<Arc<dyn ShortCodeRegistry>>>,
    /// What the registry holds of each friend code, read from disk once.
    held: Mutex<Option<[Option<HeldRecords>; 3]>>,
    /// Held from reading the permanent and member friend codes through
    /// publishing them to keeping what changed: one ask, rotation or pass at
    /// a time, so none writes back a copy another changed meanwhile; a second
    /// publish of the same code waits for the first and then finds it held.
    friend: tokio::sync::Mutex<()>,
    /// The same for the short friend code, the one Home shows, on its own:
    /// the other codes' records go out one per relay turn, and whoever waits
    /// for the short code must not wait for those too. Never taken together
    /// with `friend`; each side keeps only what it changed
    /// ([`ShortCodes::share_friend_locked`]).
    friend_short: tokio::sync::Mutex<()>,
    /// #150: the Spaces whose departure already rotated the member code, so
    /// one departure rotates it once while the Space stays known here.
    departed: Mutex<std::collections::BTreeSet<RoomId>>,
    /// Retirements, forgotten Space codes and sealed tickets (`lifecycle`).
    lifecycle: Lifecycle,
    /// The short codes' record days still to be written after today's.
    pub(crate) owed: OwedShortDays,
}

/// What a code stands for, as [`ShortCodes::resolve`] opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
// Keep the opened invite carrier inline; resolution adds no heap indirection to the public result.
#[allow(clippy::large_enum_variant)]
pub enum ResolvedShortCode {
    /// A friend code: the account's friend invite, and the display name and
    /// the work asked of a stranger's request (backlog item 7h, `0` for
    /// none) its owner signed with it.
    FriendInvite {
        invite: FriendInvite,
        display_name: Option<String>,
        request_work_bits: u8,
    },
    /// A Space code for an invite: the `yapinvite1:` link text.
    SpaceInvite { link_text: String },
    /// A Space code for a join link: the `yapjoin1:` link text.
    SpaceJoin { link_text: String },
    /// A bot add code: the bot's friend invite and the add policy it stood for.
    BotAdd {
        invite: FriendInvite,
        policy: BotAddPolicy,
    },
}

/// A Space code this device shares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceShortCode {
    pub code: PermanentCode,
    pub room_id: RoomId,
    /// The invite it stands for; `None` for a join link.
    pub invite_operation_id: Option<RoomOperationId>,
    /// The join link it stands for; `None` for an invite.
    pub join_link_operation_id: Option<RoomOperationId>,
    /// `None`: it lives until revoked.
    pub expires_at_ms: Option<u64>,
    /// Its short code, while one lives.
    pub short: Option<SharedSpaceShort>,
    /// The lifetime its short code was made with, even once that ended: the
    /// one a new short code takes.
    pub short_lifetime: Option<SpaceShortCodeLifetime>,
}

/// A Space code's short code, as it is shared. Its `Debug` hides the code.
#[derive(Clone, PartialEq, Eq)]
pub struct SharedSpaceShort {
    /// As shown: `XXXXX-XXXXX`.
    pub code: String,
    pub lifetime: SpaceShortCodeLifetime,
    /// `None`: it lives until rotated or revoked.
    pub ends_at_ms: Option<u64>,
}

impl std::fmt::Debug for SharedSpaceShort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedSpaceShort")
            .field("lifetime", &self.lifetime)
            .field("ends_at_ms", &self.ends_at_ms)
            .finish_non_exhaustive()
    }
}

/// What one republishing pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortCodeRepublishReport {
    pub published: usize,
    pub failed: usize,
    /// Space codes forgotten: expired, or of a Space the account departed
    /// here.
    pub expired: usize,
    /// Whether the short friend code was made anew.
    pub renewed_friend_code: bool,
}

/// Short-code use cases (see the module doc).
pub struct ShortCodes<'app> {
    app: &'app HubApp,
}

impl<'app> ShortCodes<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// The short friend code, with `invite` published under it as of
    /// `now_ms`: the kept code while enough of it is left, else a new one.
    /// Only the short code is published here; the permanent one, if any,
    /// follows through [`Self::publish_friend_code`].
    pub async fn friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<ShortCode, ShortCodeUseError> {
        let (friend, _) = self
            .share_friend(
                registry,
                invite,
                now_ms,
                FriendCodeForm::Short,
                |friend, publisher| {
                    if friend
                        .short
                        .as_ref()
                        .is_none_or(|short| short.is_due(now_ms))
                    {
                        friend.short = Some(new_friend_short(
                            publisher,
                            friend_subject(friend).ok_or(ShortCodeUseError::Storage)?,
                            now_ms,
                        )?);
                    }
                    Ok(())
                },
            )
            .await?;
        friend
            .short
            .map(|short| short.code)
            .ok_or(ShortCodeUseError::Storage)
    }

    /// A new short friend code, with `invite` published under it; the old
    /// one is no longer republished and lapses at the relay.
    pub async fn rotate_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<ShortCode, ShortCodeUseError> {
        let (friend, _) = self
            .share_friend(
                registry,
                invite,
                now_ms,
                FriendCodeForm::Short,
                |friend, publisher| {
                    friend.short = Some(new_friend_short(
                        publisher,
                        friend_subject(friend).ok_or(ShortCodeUseError::Storage)?,
                        now_ms,
                    )?);
                    Ok(())
                },
            )
            .await?;
        friend
            .short
            .map(|short| short.code)
            .ok_or(ShortCodeUseError::Storage)
    }

    /// The permanent friend code, with `invite` published under it: the
    /// kept code, else a new one. Only the permanent code is published here;
    /// the short one, if any, follows through [`Self::publish_friend_code`].
    pub async fn permanent_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<PermanentCode, ShortCodeUseError> {
        let (friend, publisher) = self
            .share_friend(
                registry,
                invite,
                now_ms,
                FriendCodeForm::Permanent,
                |friend, _| {
                    if friend.permanent.is_none() {
                        friend.permanent = Some(generate_code_secret(&mut OsEntropy)?);
                    }
                    Ok(())
                },
            )
            .await?;
        permanent_code(&publisher, &friend).ok_or(ShortCodeUseError::Storage)
    }

    /// A new permanent friend code, with `invite` published under it. The
    /// old one is no longer republished and is retired at once: its record 0
    /// is overwritten with a retirement signed by this device, which
    /// resolvers read as no record; a ticket of it somebody replays expires
    /// within [`LOOKUP_TICKET_LIFETIME_MS`] anyway. The whole rotation holds
    /// the friend lock, so no concurrent ask or pass publishes the old code
    /// again or writes it back.
    pub async fn rotate_permanent_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        now_ms: u64,
    ) -> Result<PermanentCode, ShortCodeUseError> {
        let _friend = self.app.short_code_state().friend.lock().await;
        let ticket_now = self.ticket_now(now_ms);
        let (retired, retired_member) = {
            let book = self.book()?;
            book.as_ref().map_or((None, None), |book| {
                let permanent = book.friend.as_ref().and_then(|friend| {
                    Some(Retirement::new(
                        book.publisher.as_ref()?,
                        friend.permanent?,
                        friend_subject(friend)?,
                        space_ticket_expiry(ticket_now),
                    ))
                });
                let member = book.friend.as_ref().and_then(|friend| {
                    let member = friend.member?;
                    let last_expiry = member
                        .sealed_at_ms
                        .saturating_add(LOOKUP_TICKET_LIFETIME_MS);
                    Some(Retirement::new(
                        book.publisher.as_ref()?,
                        member.secret,
                        friend_subject(friend)?,
                        last_expiry.max(space_ticket_expiry(ticket_now)),
                    ))
                });
                (permanent, member)
            })
        };
        let new_member = generate_code_secret(&mut OsEntropy)?;
        let (friend, publisher) = self
            .share_friend_locked(
                registry,
                invite,
                now_ms,
                FriendCodeForm::Permanent,
                |friend, _| {
                    friend.permanent = Some(generate_code_secret(&mut OsEntropy)?);
                    if friend.member.is_some() {
                        friend.member = Some(MemberCode {
                            secret: new_member,
                            sealed_at_ms: 0,
                        });
                    }
                    Ok(())
                },
            )
            .await?;
        let rotated = permanent_code(&publisher, &friend).ok_or(ShortCodeUseError::Storage)?;
        // The old codes leave the book before the new member code publishes: a failed member
        // publish must not leave a rotated code resolvable with no queued retirement.
        for retired in retired
            .filter(|retired| retired.code != RetiredCode::Lookup(rotated))
            .into_iter()
            .chain(retired_member)
        {
            if let Err(error) = publish_retirement(
                registry,
                &self.app.short_code_state().owed,
                &publisher,
                &retired,
                ticket_now,
            )
            .await
            {
                tracing::warn!(?error, "short codes: a rotated code was not retired yet");
                self.update(|book| queue_retirements(book, [retired]))?;
            }
        }
        // The new member code is published in the same action, so no card
        // ever names a code the registry does not answer.
        if friend.member.is_some() {
            let work_bits = friend_account(&friend).map_or(0, |account| {
                self.app.friend_request_work_to_publish(account)
            });
            self.publish_friend_form(
                registry,
                FriendCodeForm::Member,
                &publisher,
                &friend,
                work_bits,
                now_ms,
                FRIEND_CODE_HELD_FOR_MS,
                false,
            )
            .await?;
        }
        Ok(rotated)
    }

    /// The bot add codes standing for `invite` under `policy`, as of
    /// `now_ms`: the kept permanent code (made when there is none) and the
    /// kept short code while a day of it is left, else a new one. Both are
    /// published under the distinct bot-add subject and ticket kind, so one
    /// never opens as a friend code.
    pub async fn bot_add_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        policy: BotAddPolicy,
        now_ms: u64,
    ) -> Result<BotAddCode, ShortCodeUseError> {
        let _friend = self.app.short_code_state().friend.lock().await;
        let account = invite.discovery().map_err(invite_body_error)?.account_id;
        let subject = CodeSubject::BotAdd(account);
        let ticket = encode_canonical_body(&BotAddTicket {
            version: hub_core::wire::WireVersion::new(),
            bot: account,
            policy,
            invite: hub_core::bounded::BoundedString::new(invite.encode())
                .map_err(|_| ShortCodeUseError::TooLarge)?,
            ext: hub_core::codec::OpaqueExtensions::default(),
        })
        .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let publisher = self.publisher()?;
        let kept = self.book()?.as_ref().and_then(|book| book.bot_add.clone());
        let mut bot_add = kept.unwrap_or(BotAddCodes {
            ticket: ticket.clone(),
            permanent: None,
            short: None,
        });
        bot_add.ticket = ticket;
        if bot_add.permanent.is_none() {
            bot_add.permanent = Some(generate_code_secret(&mut OsEntropy)?);
        }
        if bot_add
            .short
            .as_ref()
            .is_none_or(|short| short.is_due(now_ms))
        {
            bot_add.short = Some(KeptShort::new(
                &publisher,
                subject,
                now_ms.saturating_add(BOT_ADD_CODE_LIFETIME_MS),
            )?);
        }
        publish_bot_add(self.app, registry, &publisher, &bot_add, now_ms).await?;
        let kept = bot_add.clone();
        self.update(|book| book.bot_add = Some(kept))?;
        let permanent = PermanentCode::bind(
            &publisher.public_key(),
            &bot_add.permanent.ok_or(ShortCodeUseError::Storage)?,
            subject,
        );
        let short = bot_add.short.ok_or(ShortCodeUseError::Storage)?;
        Ok(BotAddCode {
            permanent,
            short_expires_at_ms: short.expires_at_ms,
            short: short.code,
            policy,
        })
    }

    /// Whether `text` is a live bot add code of this account's book, either
    /// its permanent lookup code or its current short code.
    pub fn bot_add_code_lives(&self, text: &str, now_ms: u64) -> Result<bool, ShortCodeUseError> {
        let text = text.trim();
        let book = self.book()?;
        let Some(book) = book.as_ref() else {
            return Ok(false);
        };
        let (Some(publisher), Some(bot_add)) = (book.publisher.as_ref(), book.bot_add.as_ref())
        else {
            return Ok(false);
        };
        let ticket =
            decode_canonical_body::<BotAddTicket>(&bot_add.ticket).map_err(invite_body_error)?;
        let subject = CodeSubject::BotAdd(ticket.bot);
        if PermanentCode::is_code_text(text) {
            let code = PermanentCode::parse(text)?;
            return Ok(bot_add.permanent.is_some_and(|secret| {
                code == PermanentCode::bind(&publisher.public_key(), &secret, subject)
            }));
        }
        let code = ShortCode::parse(text)?;
        Ok(bot_add
            .short
            .as_ref()
            .is_some_and(|short| short.is_live(now_ms) && short.code == code))
    }

    /// The kept short friend code, if any is live at `now_ms`.
    pub fn current_friend_code(&self, now_ms: u64) -> Result<Option<ShortCode>, ShortCodeUseError> {
        let book = self.book()?;
        Ok(book
            .as_ref()
            .and_then(|book| book.friend.as_ref())
            .and_then(|friend| friend.short.as_ref())
            .filter(|short| short.is_live(now_ms))
            .map(|short| short.code.clone()))
    }

    /// The kept permanent friend code, if any.
    pub fn current_permanent_friend_code(
        &self,
    ) -> Result<Option<PermanentCode>, ShortCodeUseError> {
        let book = self.book()?;
        Ok(book
            .as_ref()
            .and_then(|book| permanent_code(book.publisher.as_ref()?, book.friend.as_ref()?)))
    }

    /// #150: the member invite this device would put on its cards, if it has
    /// a member code sealed at least once. A synchronous book read.
    pub fn current_member_invite(&self) -> Result<Option<MemberInvite>, ShortCodeUseError> {
        let book = self.book()?;
        let Some(book) = book.as_ref() else {
            return Ok(None);
        };
        let (Some(publisher), Some(friend)) = (book.publisher.as_ref(), book.friend.as_ref())
        else {
            return Ok(None);
        };
        let Some(member) = friend.member else {
            return Ok(None);
        };
        if member.sealed_at_ms == 0 {
            return Ok(None);
        }
        let Some(code) = member_code(publisher, friend) else {
            return Ok(None);
        };
        Ok(Some(MemberInvite {
            sealed_at_ms: member.sealed_at_ms,
            code: *code.fingerprint(),
        }))
    }

    /// #150: makes the member code when the account has a mailbox discovery
    /// confirmed and is a member of at least one Space or group chat, and
    /// keeps it unpublished for the pass to seal. `false` when one exists or
    /// the account is not ready.
    pub(crate) fn make_member_code(&self, _now_ms: u64) -> Result<bool, ShortCodeUseError> {
        let Some(identity) = self
            .app
            .store()
            .local_identity()
            .map_err(|_| ShortCodeUseError::Storage)?
        else {
            return Ok(false);
        };
        let confirmed = self
            .app
            .store()
            .mailbox()
            .discovery_publication_confirmed(identity.account_id())
            .unwrap_or(false);
        if !confirmed
            || self
                .app
                .store()
                .room_scoped_known_rooms()
                .map_err(|_| ShortCodeUseError::Storage)?
                .is_empty()
        {
            return Ok(false);
        }
        let secret = generate_code_secret(&mut OsEntropy)?;
        let mut made = false;
        self.update(|book| {
            if book.publisher.is_some()
                && let Some(friend) = book.friend.as_mut()
                && friend.member.is_none()
            {
                friend.member = Some(MemberCode {
                    secret,
                    sealed_at_ms: 0,
                });
                made = true;
            }
        })?;
        Ok(made)
    }

    /// Makes `invite` and the owner's display name what the friend codes
    /// stand for, has `change` change the codes, publishes the `form` code
    /// as of `now_ms` unless the registry already holds it as it stands, and
    /// keeps the codes once it is published. An invite that differs from
    /// the kept one in its card's device route alone leaves the kept one in
    /// place: that route lives minutes and is renewed every few, a friend
    /// request falls back to the mailbox the card names, and publishing it
    /// each time would spend the relay's limit on writes for nothing.
    async fn share_friend(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        now_ms: u64,
        form: FriendCodeForm,
        change: impl FnOnce(&mut FriendCodes, &ShortCodePublisher) -> Result<(), ShortCodeUseError>,
    ) -> Result<(FriendCodes, ShortCodePublisher), ShortCodeUseError> {
        let _friend = form.lock(self.app.short_code_state()).lock().await;
        self.share_friend_locked(registry, invite, now_ms, form, change)
            .await
    }

    /// [`Self::share_friend`] with `form`'s lock held: the codes are read
    /// under it, and only what this call changed is kept, merged into the
    /// book as it stands then.
    async fn share_friend_locked(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
        now_ms: u64,
        form: FriendCodeForm,
        change: impl FnOnce(&mut FriendCodes, &ShortCodePublisher) -> Result<(), ShortCodeUseError>,
    ) -> Result<(FriendCodes, ShortCodePublisher), ShortCodeUseError> {
        let text = invite.encode();
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        let account = invite.discovery().map_err(invite_body_error)?.account_id;
        let label = self.local_label(account);
        let publisher = self.publisher()?;
        let kept = self.book()?.as_ref().and_then(|book| book.friend.clone());
        let mut friend = kept.unwrap_or(FriendCodes {
            ticket: Vec::new(),
            label: None,
            permanent: None,
            member: None,
            short: None,
        });
        let before = friend.clone();
        if friend.ticket != ticket {
            friend.ticket = ticket;
        }
        friend.label = label;
        change(&mut friend, &publisher)?;
        let work_bits = self.app.friend_request_work_to_publish(account);
        let published = self
            .publish_friend_form(
                registry,
                form,
                &publisher,
                &friend,
                work_bits,
                now_ms,
                FRIEND_CODE_HELD_FOR_MS,
                false,
            )
            .await?;
        if published {
            self.app
                .note_friend_request_work_published(work_bits, now_ms);
        }
        let kept = friend.clone();
        self.update(|book| match &mut book.friend {
            Some(current) => {
                if kept.ticket != before.ticket {
                    current.ticket = kept.ticket;
                }
                if kept.label != before.label {
                    current.label = kept.label;
                }
                if kept.permanent != before.permanent {
                    current.permanent = kept.permanent;
                }
                if kept.member != before.member {
                    current.member = kept.member;
                }
                if kept.short != before.short {
                    current.short = kept.short;
                }
            }
            None => book.friend = Some(kept),
        })?;
        Ok((friend, publisher))
    }

    /// Publishes the kept `form` friend code as of `now_ms` unless the
    /// registry already holds it as it stands; `false` when there was
    /// nothing to publish. What follows the code asked for -- the other
    /// code, after a request -- comes through here.
    pub(crate) async fn publish_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        form: FriendCodeForm,
        now_ms: u64,
    ) -> Result<bool, ShortCodeUseError> {
        let _friend = form.lock(self.app.short_code_state()).lock().await;
        let (publisher, friend) = {
            let book = self.book()?;
            let Some(book) = book.as_ref() else {
                return Ok(false);
            };
            match (book.publisher.clone(), book.friend.clone()) {
                (Some(publisher), Some(friend)) => (publisher, friend),
                _ => return Ok(false),
            }
        };
        let work_bits = friend_account(&friend).map_or(0, |account| {
            self.app.friend_request_work_to_publish(account)
        });
        let published = self
            .publish_friend_form(
                registry,
                form,
                &publisher,
                &friend,
                work_bits,
                now_ms,
                FRIEND_CODE_HELD_FOR_MS,
                false,
            )
            .await?;
        if published {
            self.app
                .note_friend_request_work_published(work_bits, now_ms);
        }
        Ok(published)
    }

    /// Without kept friend codes, makes a short one as of `now_ms`, standing
    /// for the invite of the account's current HubCard, signed by `device`,
    /// and keeps it unpublished; `true` when it made one. Home shows the
    /// short code at every start, so publishing it before anyone asks
    /// publishes nothing that showing it would not.
    pub(crate) fn make_friend_code(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<bool, AccountShortCodeError> {
        if self.has_friend_codes()? {
            return Ok(false);
        }
        let Some(identity) = self
            .app
            .store()
            .local_identity()
            .map_err(hub_store::mailbox::MailboxError::from)
            .map_err(crate::mailbox::codes::CodeError::from)?
        else {
            return Ok(false);
        };
        let label = self.local_label(identity.account_id());
        let text = self
            .app
            .current_friend_invite(device, label.as_deref().unwrap_or(""))?
            .encode();
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        let publisher = self.publisher()?;
        let short = new_friend_short(
            &publisher,
            CodeSubject::Account(identity.account_id()),
            now_ms,
        )?;
        let mut made = false;
        self.update(|book| {
            if book.friend.is_none() {
                book.friend = Some(FriendCodes {
                    ticket,
                    label,
                    permanent: None,
                    member: None,
                    short: Some(short),
                });
                made = true;
            }
        })?;
        Ok(made)
    }

    /// Publishes the `form` code of `friend`, sealed by `publisher` with
    /// `work_bits` asked of a stranger's request, unless the registry took
    /// the same records within the last `held_for_ms` (`0`: always; the
    /// permanent code stands held until five days of its ticket are left);
    /// `false` when there was nothing to publish. With `read_back`, a held
    /// permanent code is read back and published again when the registry no
    /// longer answers it with this device's ticket. The caller holds
    /// `form`'s lock.
    #[allow(clippy::too_many_arguments)]
    async fn publish_friend_form(
        &self,
        registry: &dyn ShortCodeRegistry,
        form: FriendCodeForm,
        publisher: &ShortCodePublisher,
        friend: &FriendCodes,
        work_bits: u8,
        now_ms: u64,
        held_for_ms: u64,
        read_back: bool,
    ) -> Result<bool, ShortCodeUseError> {
        let Some(fingerprint) = friend_fingerprint(form, publisher, friend, work_bits) else {
            return Ok(false);
        };
        let subject = friend_subject(friend).ok_or(ShortCodeUseError::Storage)?;
        let held_for_ms = match form {
            FriendCodeForm::Permanent | FriendCodeForm::Member if held_for_ms != 0 => {
                held_for_ms.max(PERMANENT_HELD_FOR_MS)
            }
            _ => held_for_ms,
        };
        let held = self.held()[form.index()].is_some_and(|held| {
            held.fingerprint == fingerprint
                && held.published_at_ms <= now_ms
                && now_ms - held.published_at_ms < held_for_ms
        });
        if held {
            // The very ticket sealed last must answer: its signed expiry and
            // its content; one this run did not seal is sealed anew.
            let overwritten = read_back
                && match form {
                    FriendCodeForm::Permanent => match permanent_code(publisher, friend) {
                        Some(code) => {
                            match self.app.short_code_state().lifecycle.friend_sealed(&code) {
                                Some(sealed) => {
                                    !self
                                        .reads_back(
                                            registry,
                                            ShortCodeLookup::Permanent(&code),
                                            now_ms,
                                            |opened| {
                                                opened.kind == ShortTicketKind::FriendInvite
                                                    && opened.expires_at_ms == Some(sealed)
                                                    && opened.ticket == friend.ticket
                                                    && opened.label == friend.label
                                                    && opened.friend_request_work_bits == work_bits
                                            },
                                        )
                                        .await
                                }
                                None => true,
                            }
                        }
                        None => false,
                    },
                    FriendCodeForm::Member => match member_code(publisher, friend) {
                        Some(code) => {
                            let sealed = friend.member.map(|member| member.sealed_at_ms);
                            match sealed.filter(|sealed| *sealed != 0) {
                                Some(sealed) => {
                                    let expiry = sealed.saturating_add(LOOKUP_TICKET_LIFETIME_MS);
                                    !self
                                        .reads_back(
                                            registry,
                                            ShortCodeLookup::Permanent(&code),
                                            now_ms,
                                            |opened| {
                                                opened.kind == ShortTicketKind::FriendInvite
                                                    && opened.expires_at_ms == Some(expiry)
                                                    && opened.ticket == friend.ticket
                                                    && opened.label == friend.label
                                                    && opened.friend_request_work_bits == work_bits
                                            },
                                        )
                                        .await
                                }
                                None => true,
                            }
                        }
                        None => false,
                    },
                    FriendCodeForm::Short => false,
                };
            if !overwritten {
                return Ok(false);
            }
        }
        let ticket = ShortTicket {
            kind: ShortTicketKind::FriendInvite,
            ticket: &friend.ticket,
            label: friend.label.as_deref(),
            expires_at_ms: None,
            friend_request_work_bits: work_bits,
        };
        match form {
            FriendCodeForm::Short => {
                let Some(short) = friend.short.as_ref().filter(|short| short.is_live(now_ms))
                else {
                    return Ok(false);
                };
                let sealed = OwnedShortTicket::of(&ShortTicket {
                    expires_at_ms: Some(short.expires_at_ms),
                    ..ticket
                });
                let (secret, publisher) = (short.secret, publisher.clone());
                publish_short_days(
                    registry,
                    &self.app.short_code_state().owed,
                    &short.code,
                    self.ticket_now(now_ms),
                    short.expires_at_ms,
                    move |records| {
                        seal_short_ticket(
                            records,
                            &secret,
                            &publisher,
                            subject,
                            &sealed.ticket(),
                            &mut OsEntropy,
                        )
                    },
                )
                .await?;
            }
            FriendCodeForm::Permanent => {
                let (Some(code), Some(secret)) =
                    (permanent_code(publisher, friend), friend.permanent)
                else {
                    return Ok(false);
                };
                let ticket_now = self.ticket_now(now_ms);
                let expiry = ticket_now.saturating_add(LOOKUP_TICKET_LIFETIME_MS);
                let ticket = ShortTicket {
                    expires_at_ms: Some(expiry),
                    ..ticket
                };
                let chunks = seal_permanent_ticket(
                    &code,
                    &secret,
                    publisher,
                    subject,
                    &ticket,
                    ticket_now,
                    &mut OsEntropy,
                )?;
                publish_chunks(registry, |index| code.record_seed(index), &chunks).await?;
                self.app
                    .short_code_state()
                    .lifecycle
                    .note_friend_sealed(code, expiry);
            }
            FriendCodeForm::Member => {
                let (Some(code), Some(member)) = (member_code(publisher, friend), friend.member)
                else {
                    return Ok(false);
                };
                let ticket_now = self.ticket_now(now_ms);
                let expiry = ticket_now.saturating_add(LOOKUP_TICKET_LIFETIME_MS);
                let ticket = ShortTicket {
                    expires_at_ms: Some(expiry),
                    ..ticket
                };
                let chunks = seal_permanent_ticket(
                    &code,
                    &member.secret,
                    publisher,
                    subject,
                    &ticket,
                    ticket_now,
                    &mut OsEntropy,
                )?;
                publish_chunks(registry, |index| code.record_seed(index), &chunks).await?;
                self.update(|book| {
                    if let Some(current) = book.friend.as_mut()
                        && let Some(current) = current.member.as_mut()
                        && current.secret == member.secret
                    {
                        current.sealed_at_ms = ticket_now;
                    }
                })?;
            }
        }
        self.note_held(
            form,
            HeldRecords {
                fingerprint,
                published_at_ms: now_ms,
            },
        );
        Ok(true)
    }

    /// What the registry holds of each friend code, as last noted.
    fn held(&self) -> [Option<HeldRecords>; 3] {
        let mut held = self
            .app
            .short_code_state()
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *held.get_or_insert_with(|| {
            read_held(&self.app.data_dir().join(HELD_FILE), &self.sealed_files())
        })
    }

    /// Notes that the registry took `form`'s `records`, on disk too; a
    /// failed write only costs a publish after the next start.
    fn note_held(&self, form: FriendCodeForm, records: HeldRecords) {
        let mut held = self
            .app
            .short_code_state()
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entries = held.get_or_insert_with(|| {
            read_held(&self.app.data_dir().join(HELD_FILE), &self.sealed_files())
        });
        entries[form.index()] = Some(records);
        if write_held(
            &self.app.data_dir().join(HELD_FILE),
            &self.sealed_files(),
            entries,
        )
        .is_err()
        {
            tracing::warn!("short codes: the held friend codes could not be noted on disk");
        }
    }

    /// This device's publisher key: the kept one, else a new one, kept.
    fn publisher(&self) -> Result<ShortCodePublisher, ShortCodeUseError> {
        let kept = self
            .book()?
            .as_ref()
            .and_then(|book| book.publisher.clone());
        if let Some(publisher) = kept {
            return Ok(publisher);
        }
        let fresh = ShortCodePublisher::generate(&mut OsEntropy)?;
        let mut publisher = None;
        self.update(|book| publisher = Some(book.publisher.get_or_insert(fresh).clone()))?;
        publisher.ok_or(ShortCodeUseError::Storage)
    }

    /// The display name of the local account `account_id`'s profile, as a
    /// friend code's ticket carries it.
    pub(crate) fn local_label(&self, account_id: AccountId) -> Option<String> {
        let profile = self.app.current_view(account_id).ok()?.profile().cloned()?;
        let name = profile.display_name.as_str();
        (!name.is_empty()
            && name.len() <= SHORT_CODE_LABEL_BYTES
            && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
    }

    /// The Space code standing for `link_text`, a `yapinvite1:` invite link
    /// or a `yapjoin1:` join link, published and kept until `expires_at_ms`
    /// (`None`: until revoked): the kept code of the same invite or join link
    /// when there is one, standing for `link_text` from now on, else a new
    /// one. Refused [`ShortCodeUseError::TooManyCodes`] once
    /// [`MAX_SPACE_CODES`] live codes are kept, and
    /// [`ShortCodeUseError::Revoked`] when the invite's or the link's codes
    /// were revoked while it was published: the code is then retired, not
    /// kept.
    ///
    /// Its short code is the kept one while that lives; else (none yet, or
    /// the kept one ended) a new one living `short_lifetime` from now, else
    /// the ended one's lifetime, else a week. A new lifetime for a live short
    /// code is a rotation ([`Self::rotate_space_short_code`]).
    pub async fn create_space_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        link_text: &str,
        expires_at_ms: Option<u64>,
        short_lifetime: Option<SpaceShortCodeLifetime>,
        now_ms: u64,
    ) -> Result<SpaceShortCode, ShortCodeUseError> {
        if expires_at_ms.is_some_and(|expiry| expiry <= now_ms) {
            return Err(ShortCodeUseError::Expired);
        }
        let is_invite = link_text.starts_with(SCOPED_INVITE_LINK_PREFIX);
        let (kind, room_id, operation_id) = if is_invite {
            let ticket = ScopedInviteLink::parse(link_text)
                .map_err(|_| ShortCodeUseError::TicketMalformed)?
                .into_ticket();
            (
                ShortTicketKind::SpaceInvite,
                ticket.room_id,
                ticket.invite_operation.unsigned.operation_id,
            )
        } else {
            let link =
                ScopedJoinLink::parse(link_text).map_err(|_| ShortCodeUseError::TicketMalformed)?;
            (
                ShortTicketKind::SpaceJoin,
                link.room_id(),
                link.link_operation_id(),
            )
        };
        let ticket = ticket_binary(kind, link_text)?;
        let publisher = self.publisher()?;
        let same = |kept: &KeptSpaceCode| {
            kept.kind == kind && kept.room_id == room_id && kept.operation_id == operation_id
        };
        let lifecycle = &self.app.short_code_state().lifecycle;
        // The forget log is read under the same book lock as the kept code,
        // so no forget slips between the two.
        let (existing, live, forget_seq) = {
            let book = self.book()?;
            let forget_seq = lifecycle.forget_seq();
            let space = book.as_ref().map_or(&[][..], |book| &book.space[..]);
            (
                space
                    .iter()
                    .find(|kept| same(kept) && kept.is_live(now_ms))
                    .cloned(),
                space.iter().filter(|kept| kept.is_live(now_ms)).count(),
                forget_seq,
            )
        };
        let existing_kept = existing.is_some();
        let mut kept = match existing {
            Some(kept) => KeptSpaceCode {
                ticket,
                expires_at_ms,
                ..kept
            },
            None => {
                if live >= MAX_SPACE_CODES {
                    return Err(ShortCodeUseError::TooManyCodes);
                }
                let secret = generate_code_secret(&mut OsEntropy)?;
                KeptSpaceCode {
                    code: PermanentCode::bind(
                        &publisher.public_key(),
                        &secret,
                        CodeSubject::Room(room_id),
                    ),
                    secret,
                    expires_at_ms,
                    kind,
                    ticket,
                    room_id,
                    operation_id,
                    short: None,
                }
            }
        };
        // The kept short code stays while it lives (a new lifetime is a rotation); one that ended,
        // or none yet, is made anew, of the lifetime asked for, else the ended one's.
        let read_short = kept.short.clone();
        let made_short = match kept.short.as_ref().filter(|short| short.is_live(now_ms)) {
            Some(_) => false,
            None => {
                let lifetime = short_lifetime
                    .or_else(|| kept.short.as_ref().map(|short| short.lifetime))
                    .unwrap_or_default();
                kept.short =
                    Some(KeptSpaceShort::new(&publisher, room_id, lifetime, now_ms).await?);
                true
            }
        };
        let ticket_now = self.ticket_now(now_ms);
        // A kept code whose fresh tickets the relays still answer as sealed is not written again
        // (a dialog asks for it each time it opens); a new code, a new ticket or a new short code
        // is published.
        self.refresh_space(registry, &publisher, &kept, now_ms, existing_kept)
            .await?;
        let mut revoked = false;
        let mut full = false;
        let mut superseded = None;
        let mut keep = kept.clone();
        self.update(|book| {
            if lifecycle.forgotten_since(forget_seq, room_id, operation_id) {
                revoked = true;
                queue_retirements(book, space_retirements(lifecycle, &keep, ticket_now));
                return;
            }
            // A rotation that ran meanwhile kept a newer short code: it stands, and the one this
            // create made, if any, is retired.
            if let Some(held) = book.space.iter().find(|held| held.code == keep.code)
                && let Some(held_short) = &held.short
                && read_short.as_ref() != Some(held_short)
            {
                let ours = keep.short.replace(held_short.clone());
                if made_short {
                    superseded = ours;
                }
            }
            let mut dropped = Vec::new();
            book.space.retain(|held| {
                let live = held.is_live(now_ms) && held.code != keep.code;
                if !live && held.code != keep.code {
                    dropped.push(held.clone());
                }
                live
            });
            // The live count read before the publish may be stale: another create could have
            // kept a code meanwhile. Checked again here, under the book lock, so the book never
            // holds more than `MAX_SPACE_CODES` live codes (never-brick NET-5); the code just
            // published is retired instead.
            let fresh = !existing_kept;
            if fresh && book.space.len() >= MAX_SPACE_CODES {
                full = true;
                queue_retirements(book, space_retirements(lifecycle, &keep, ticket_now));
            } else {
                book.space.push(keep.clone());
            }
            queue_retirements(
                book,
                superseded.iter().filter_map(|short| {
                    Retirement::of_space_short(
                        short,
                        room_id,
                        lifecycle
                            .short_sealed(&short.chars())
                            .unwrap_or_else(|| space_ticket_expiry(ticket_now)),
                        ticket_now,
                    )
                }),
            );
            // An expired code's lookup ticket can still resolve until its own expiry: queue
            // its retirement now, as the republish pass does, or it can never be revoked.
            queue_retirements(
                book,
                dropped
                    .iter()
                    .flat_map(|held| space_retirements(lifecycle, held, ticket_now)),
            );
        })?;
        if let Some(short) = &superseded {
            lifecycle.drop_short_sealed(&short.chars());
            if let Err(error) = self.retire_pending(registry, now_ms).await {
                tracing::warn!(
                    ?error,
                    "short codes: a superseded short code was not retired yet"
                );
            }
        }
        if revoked || full {
            lifecycle.drop_space_sealed(&kept);
            if let Err(error) = self.retire_pending(registry, now_ms).await {
                tracing::warn!(?error, "short codes: a refused code was not retired yet");
            }
            return Err(if revoked {
                ShortCodeUseError::Revoked
            } else {
                ShortCodeUseError::TooManyCodes
            });
        }
        Ok(space_short_code(&keep, now_ms))
    }

    /// The live Space codes this device shares for `room_id`.
    pub fn space_codes(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<SpaceShortCode>, ShortCodeUseError> {
        let book = self.book()?;
        Ok(book
            .as_ref()
            .map(|book| {
                book.space
                    .iter()
                    .filter(|kept| kept.room_id == room_id && kept.is_live(now_ms))
                    .map(|kept| space_short_code(kept, now_ms))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The live Space code `code` this device shares, with the invite or join
    /// link it stands for; `None` once it is forgotten or expired.
    pub fn space_code(
        &self,
        code: &PermanentCode,
        now_ms: u64,
    ) -> Result<Option<SpaceShortCode>, ShortCodeUseError> {
        let book = self.book()?;
        Ok(book.as_ref().and_then(|book| {
            book.space
                .iter()
                .find(|kept| kept.code == *code && kept.is_live(now_ms))
                .map(|kept| space_short_code(kept, now_ms))
        }))
    }

    /// Rotates the short code of the Space code `code`: a new one living
    /// `lifetime` from now (`None`: the old one's lifetime, a week for a code
    /// without one) is published, and the old one is retired, so it no longer
    /// resolves once its retirement is written (started here). Choosing a new
    /// lifetime is such a rotation, as the lifetime is bound into the code.
    /// The lookup code and the full link stand as they were. Refused [`ShortCodeUseError::NotFound`] for a code this
    /// device does not share, and [`ShortCodeUseError::Revoked`] when the code
    /// was revoked meanwhile (the new short code is then retired too).
    pub async fn rotate_space_short_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        code: &PermanentCode,
        lifetime: Option<SpaceShortCodeLifetime>,
        now_ms: u64,
    ) -> Result<SpaceShortCode, ShortCodeUseError> {
        let publisher = self.publisher()?;
        let kept = self
            .book()?
            .as_ref()
            .and_then(|book| {
                book.space
                    .iter()
                    .find(|kept| kept.code == *code && kept.is_live(now_ms))
                    .cloned()
            })
            .ok_or(ShortCodeUseError::NotFound)?;
        let lifetime = lifetime
            .or_else(|| kept.short.as_ref().map(|short| short.lifetime))
            .unwrap_or_default();
        let short = KeptSpaceShort::new(&publisher, kept.room_id, lifetime, now_ms).await?;
        let ticket_now = self.ticket_now(now_ms);
        let lifecycle = &self.app.short_code_state().lifecycle;
        let expiry = publish_space_short(
            registry,
            &self.app.short_code_state().owed,
            &publisher,
            &kept,
            &short,
            ticket_now,
        )
        .await?;
        lifecycle.note_short_sealed(short.chars(), expiry);
        let mut rotated = None;
        let mut old = None;
        self.update(|book| {
            let retirement = |short: &KeptSpaceShort| {
                Retirement::of_space_short(
                    short,
                    kept.room_id,
                    lifecycle
                        .short_sealed(&short.chars())
                        .unwrap_or_else(|| space_ticket_expiry(ticket_now)),
                    ticket_now,
                )
            };
            let retired = match book.space.iter_mut().find(|held| held.code == *code) {
                Some(held) => {
                    old = held.short.replace(short.clone());
                    rotated = Some(held.clone());
                    old.as_ref().and_then(retirement)
                }
                None => retirement(&short),
            };
            queue_retirements(book, retired);
        })?;
        match &old {
            Some(old) => lifecycle.drop_short_sealed(&old.chars()),
            None if rotated.is_none() => lifecycle.drop_short_sealed(&short.chars()),
            None => {}
        }
        if let Err(error) = self.retire_pending(registry, now_ms).await {
            tracing::warn!(
                ?error,
                "short codes: a rotated short code was not retired yet"
            );
        }
        rotated
            .map(|kept| space_short_code(&kept, now_ms))
            .ok_or(ShortCodeUseError::Revoked)
    }

    /// Stops sharing the Space code `code`; returns whether it was kept. Its
    /// retirement waits for [`Self::retire_pending`], which the republisher
    /// also runs each pass.
    pub fn revoke_space_code(&self, code: &PermanentCode) -> Result<bool, ShortCodeUseError> {
        self.forget_space_codes(|kept| kept.code == *code, None)
    }

    /// Stops sharing every Space code standing for the invite or the join
    /// link `operation_id` of `room_id`, as cancelling the invite or revoking
    /// the link asks; returns whether one was kept. As
    /// [`Self::revoke_space_code`], the codes wait for their retirement.
    pub fn forget_invite(
        &self,
        room_id: RoomId,
        operation_id: RoomOperationId,
    ) -> Result<bool, ShortCodeUseError> {
        self.forget_space_codes(
            |kept| kept.room_id == room_id && kept.operation_id == operation_id,
            Some((room_id, operation_id)),
        )
    }

    /// Drops the Space codes `matches` picks, logs them forgotten (and
    /// `also`, so a create in flight for it keeps nothing) under the book's
    /// lock, and queues their retirement.
    fn forget_space_codes(
        &self,
        matches: impl Fn(&KeptSpaceCode) -> bool,
        also: Option<(RoomId, RoomOperationId)>,
    ) -> Result<bool, ShortCodeUseError> {
        let lifecycle = &self.app.short_code_state().lifecycle;
        let ticket_now = self.ticket_now(hub_core::time::unix_now_ms_saturating());
        let mut gone = Vec::new();
        self.update(|book| {
            book.space.retain(|kept| {
                let forget = matches(kept);
                if forget {
                    gone.push(kept.clone());
                }
                !forget
            });
            for kept in &gone {
                lifecycle.note_forgotten(kept.room_id, kept.operation_id);
            }
            if let Some((room_id, operation_id)) = also {
                lifecycle.note_forgotten(room_id, operation_id);
            }
            queue_retirements(
                book,
                gone.iter()
                    .flat_map(|kept| space_retirements(lifecycle, kept, ticket_now)),
            );
        })?;
        for kept in &gone {
            lifecycle.drop_space_sealed(kept);
        }
        Ok(!gone.is_empty())
    }

    /// Whether this device keeps any code to republish.
    pub fn has_codes(&self) -> Result<bool, ShortCodeUseError> {
        Ok(self.book()?.as_ref().is_some_and(|book| {
            book.friend.is_some() || !book.space.is_empty() || !book.retirements.is_empty()
        }))
    }

    /// Backlog item 7h: whether the work the friend codes ask of strangers
    /// is no longer the level last published, so they are to be published
    /// again.
    fn friend_work_changed(&self) -> Result<bool, ShortCodeUseError> {
        let book = self.book()?;
        let Some(account) = book
            .as_ref()
            .and_then(|book| book.friend.as_ref())
            .and_then(friend_account)
        else {
            return Ok(false);
        };
        drop(book);
        Ok(self
            .app
            .friend_request_work_target(account)
            .is_some_and(|target| target != self.app.published_friend_request_work_bits()))
    }

    fn has_friend_codes(&self) -> Result<bool, ShortCodeUseError> {
        Ok(self
            .book()?
            .as_ref()
            .is_some_and(|book| book.friend.is_some()))
    }

    /// Has the account network take `registry` for short codes in place of
    /// the pkarr relays: a host's own registry, or a test's in-memory one,
    /// so that no network start of this app publishes to the public relays.
    /// A running account network keeps the registry it already took; the
    /// next one started takes this one.
    pub fn use_registry(&self, registry: Arc<dyn ShortCodeRegistry>) {
        *self.chosen() = Some(registry);
    }

    /// The registry [`Self::use_registry`] chose, if any.
    pub(crate) fn chosen_registry(&self) -> Option<Arc<dyn ShortCodeRegistry>> {
        self.chosen().clone()
    }

    fn chosen(&self) -> MutexGuard<'_, Option<Arc<dyn ShortCodeRegistry>>> {
        self.app
            .short_code_state()
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Test round 1, T33: keeps the friend codes standing for the invite of
    /// the account's current HubCard as of `now_ms`, made with `device`, the
    /// card's signer, and for the owner's current display name (see the
    /// module doc); returns whether what they stand for changed, which is
    /// then to be published. Nothing changes without kept friend codes or a
    /// current card, when `device` did not sign the card, or when the codes
    /// stand for another account's invite.
    pub(crate) fn follow_current_card(
        &self,
        device: &DeviceKeyBundle,
        _now_ms: u64,
    ) -> Result<bool, AccountShortCodeError> {
        let Some(kept) = self.book()?.as_ref().and_then(|book| book.friend.clone()) else {
            return Ok(false);
        };
        let Some(identity) = self
            .app
            .store()
            .local_identity()
            .map_err(hub_store::mailbox::MailboxError::from)
            .map_err(crate::mailbox::codes::CodeError::from)?
        else {
            return Ok(false);
        };
        let kept_account = discovery_invite(&kept.ticket)
            .ok()
            .and_then(|invite| invite.discovery().ok())
            .map(|discovery| discovery.account_id);
        if kept_account != Some(identity.account_id()) {
            return Ok(false);
        }
        let label = self.local_label(identity.account_id());
        let text = self
            .app
            .current_friend_invite(device, label.as_deref().unwrap_or(""))?
            .encode();
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        if kept.ticket == ticket && kept.label == label {
            return Ok(false);
        }
        let mut changed = false;
        self.update(|book| {
            if let Some(friend) = book.friend.as_mut()
                && friend.ticket == kept.ticket
                && friend.label == kept.label
            {
                friend.ticket = ticket;
                friend.label = label;
                changed = true;
            }
        })?;
        Ok(changed)
    }

    /// Resolves the code `input` names -- a short code as typed, or a
    /// permanent code -- into what it stands for, as of `now_ms`: the
    /// records it names fetched from `registry`, opened and checked against
    /// the code's publisher.
    pub async fn resolve(
        &self,
        registry: &dyn ShortCodeRegistry,
        input: &str,
        now_ms: u64,
    ) -> Result<ResolvedShortCode, ShortCodeUseError> {
        let input = input.trim();
        let now_ms = self.ticket_now(now_ms);
        let opened = if PermanentCode::is_code_text(input) {
            let code = PermanentCode::parse(input)?;
            registry
                .resolve_ticket(ShortCodeLookup::Permanent(&code), now_ms)
                .await?
        } else {
            resolve_short_ticket(registry, ShortCode::parse(input)?, now_ms).await?
        };
        match opened.kind {
            ShortTicketKind::FriendInvite => {
                let invite = discovery_invite(&opened.ticket)?;
                let account = invite
                    .discovery()
                    .map_err(|_| ShortCodeUseError::TicketMalformed)?
                    .account_id;
                if opened.subject != CodeSubject::Account(account) {
                    return Err(ShortCodeUseError::Unbound);
                }
                Ok(ResolvedShortCode::FriendInvite {
                    invite,
                    display_name: opened.label,
                    request_work_bits: opened.friend_request_work_bits,
                })
            }
            ShortTicketKind::SpaceInvite => {
                let text = ticket_text(opened.kind, &opened.ticket)?;
                let link = ScopedInviteLink::parse(&text)
                    .map_err(|_| ShortCodeUseError::TicketMalformed)?;
                if opened.subject != CodeSubject::Room(link.room_id()) {
                    return Err(ShortCodeUseError::Unbound);
                }
                Ok(ResolvedShortCode::SpaceInvite { link_text: text })
            }
            ShortTicketKind::SpaceJoin => {
                let text = ticket_text(opened.kind, &opened.ticket)?;
                let link =
                    ScopedJoinLink::parse(&text).map_err(|_| ShortCodeUseError::TicketMalformed)?;
                if opened.subject != CodeSubject::Room(link.room_id()) {
                    return Err(ShortCodeUseError::Unbound);
                }
                Ok(ResolvedShortCode::SpaceJoin { link_text: text })
            }
            ShortTicketKind::BotAdd => {
                let ticket = decode_canonical_body::<BotAddTicket>(&opened.ticket)
                    .map_err(invite_body_error)?;
                if opened.subject != CodeSubject::BotAdd(ticket.bot) {
                    return Err(ShortCodeUseError::Unbound);
                }
                let invite = FriendInvite::parse(ticket.invite.as_str())
                    .map_err(|_| ShortCodeUseError::TicketMalformed)?;
                if invite
                    .discovery()
                    .map_err(|_| ShortCodeUseError::TicketMalformed)?
                    .account_id
                    != ticket.bot
                {
                    return Err(ShortCodeUseError::Unbound);
                }
                Ok(ResolvedShortCode::BotAdd {
                    invite,
                    policy: ticket.policy,
                })
            }
            // The lookup reads a retirement as no record already. A pairing code is redeemed
            // only where a device is paired (`crate::pairing_short_code`), never here.
            ShortTicketKind::Retired | ShortTicketKind::Pairing => Err(ShortCodeUseError::NotFound),
        }
    }

    /// Publishes every kept code again as of `now_ms`, forgetting the Space
    /// codes that expired by then and making the short friend code anew
    /// when it is due (see the module doc).
    pub async fn republish(
        &self,
        registry: &dyn ShortCodeRegistry,
        now_ms: u64,
    ) -> Result<ShortCodeRepublishReport, ShortCodeUseError> {
        self.republish_selected(registry, now_ms, None, 0)
            .await
            .map(|(report, _)| report)
    }

    /// [`Self::republish`] of the codes in `only` (all without), leaving
    /// out a friend code the registry took as it stands within the last
    /// `held_for_ms`.
    async fn republish_selected(
        &self,
        registry: &dyn ShortCodeRegistry,
        now_ms: u64,
        only: Option<&[KeptKey]>,
        held_for_ms: u64,
    ) -> Result<(ShortCodeRepublishReport, Vec<KeptKey>), ShortCodeUseError> {
        let selected = |key: KeptKey| only.is_none_or(|keys| keys.contains(&key));
        let mut report = ShortCodeRepublishReport::default();
        let mut failed_keys = Vec::new();
        let mut rooms: Vec<RoomId> = self.book()?.as_ref().map_or_else(Vec::new, |book| {
            book.space.iter().map(|kept| kept.room_id).collect()
        });
        rooms.extend(
            self.app
                .store()
                .room_scoped_known_rooms()
                .map_err(|_| ShortCodeUseError::Storage)?,
        );
        rooms.sort_unstable();
        rooms.dedup();
        let current_departed: std::collections::BTreeSet<RoomId> = rooms
            .into_iter()
            .filter(|room_id| crate::scoped_room::departed_here(self.app, *room_id))
            .collect();
        let previous_departed = self
            .app
            .short_code_state()
            .departed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let newly_departed: Vec<RoomId> = current_departed
            .difference(&previous_departed)
            .copied()
            .collect();
        let closed_links = self.closed_join_links(now_ms)?;
        let lifecycle = &self.app.short_code_state().lifecycle;
        let ticket_now = self.ticket_now(now_ms);
        // #150: leaving a Space or group chat rotates the member code, as everyone there held
        // it. Only a room that just became departed rotates it; the set also prunes every room
        // that is still departed, and is replaced by this pass's set once the rotation is saved.
        if !newly_departed.is_empty() {
            let publisher = self
                .book()?
                .as_ref()
                .and_then(|book| book.publisher.clone());
            if let Some(publisher) = publisher {
                let rotating = self
                    .book()?
                    .as_ref()
                    .and_then(|book| book.friend.as_ref()?.member);
                if let Some(old) = rotating {
                    let secret = generate_code_secret(&mut OsEntropy)?;
                    self.update(|book| {
                        if let Some(friend) = book.friend.as_mut()
                            && friend
                                .member
                                .is_some_and(|member| member.secret == old.secret)
                        {
                            let Some(subject) = friend_subject(friend) else {
                                return;
                            };
                            friend.member = Some(MemberCode {
                                secret,
                                sealed_at_ms: 0,
                            });
                            queue_retirements(
                                book,
                                [Retirement::new(
                                    &publisher,
                                    old.secret,
                                    subject,
                                    old.sealed_at_ms
                                        .saturating_add(LOOKUP_TICKET_LIFETIME_MS)
                                        .max(space_ticket_expiry(ticket_now)),
                                )],
                            );
                        }
                    })?;
                }
            }
        }
        *self
            .app
            .short_code_state()
            .departed
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = current_departed.clone();
        let mut pruned = Vec::new();
        self.update(|book| {
            book.space.retain(|kept| {
                let keep = kept.is_live(now_ms)
                    && !current_departed.contains(&kept.room_id)
                    && !closed_links.contains(&(kept.room_id, kept.operation_id));
                if !keep {
                    pruned.push(kept.clone());
                }
                keep
            });
            for kept in &pruned {
                lifecycle.note_forgotten(kept.room_id, kept.operation_id);
            }
            queue_retirements(
                book,
                pruned
                    .iter()
                    .flat_map(|kept| space_retirements(lifecycle, kept, ticket_now)),
            );
        })?;
        report.expired = pruned.len();
        for kept in &pruned {
            lifecycle.drop_space_sealed(kept);
        }
        if let Err(error) = self.retire_pending(registry, now_ms).await {
            tracing::warn!(?error, "short codes: retiring codes failed");
        }
        let may_skip = held_for_ms != 0;
        if selected(KeptKey::Friend) {
            let mut failed = false;
            let mut last_work_bits = None;
            // The short code first: it is the one Home shows. Each code goes out under its own
            // lock, from the book as it stands then.
            for form in FriendCodeForm::BOTH {
                let _friend = form.lock(self.app.short_code_state()).lock().await;
                if form == FriendCodeForm::Short {
                    report.renewed_friend_code = self.renew_due_friend_short(now_ms)?;
                }
                let (publisher, friend) = {
                    let book = self.book()?;
                    let book = book.as_ref();
                    (
                        book.and_then(|book| book.publisher.clone()),
                        book.and_then(|book| book.friend.clone()),
                    )
                };
                let (Some(publisher), Some(friend)) = (publisher, friend) else {
                    continue;
                };
                let work_bits = friend_account(&friend).map_or(0, |account| {
                    self.app.friend_request_work_to_publish(account)
                });
                last_work_bits = Some(work_bits);
                let publishing = self.publish_friend_form(
                    registry,
                    form,
                    &publisher,
                    &friend,
                    work_bits,
                    now_ms,
                    held_for_ms,
                    may_skip,
                );
                // Home waits for the short code at every start.
                let published = if form == FriendCodeForm::Short {
                    awaited(publishing).await
                } else {
                    publishing.await
                };
                match published {
                    Ok(published) => report.published += usize::from(published),
                    Err(error) => {
                        tracing::warn!(
                            ?error,
                            ?form,
                            "short codes: a friend code republish failed"
                        );
                        failed = true;
                    }
                }
            }
            if failed {
                report.failed += 1;
                failed_keys.push(KeptKey::Friend);
            } else if let Some(work_bits) = last_work_bits {
                self.app
                    .note_friend_request_work_published(work_bits, now_ms);
            }
        }
        if selected(KeptKey::BotAdd) {
            let _friend = self.app.short_code_state().friend.lock().await;
            let mut renewal = Ok(());
            self.update(|book| {
                if let (Some(publisher), Some(bot_add)) = (&book.publisher, &mut book.bot_add)
                    && bot_add
                        .short
                        .as_ref()
                        .is_some_and(|short| short.is_due(now_ms))
                {
                    let Some(ticket) = decode_canonical_body::<BotAddTicket>(&bot_add.ticket).ok()
                    else {
                        renewal = Err(ShortCodeUseError::Storage);
                        return;
                    };
                    match KeptShort::new(
                        publisher,
                        CodeSubject::BotAdd(ticket.bot),
                        now_ms.saturating_add(BOT_ADD_CODE_LIFETIME_MS),
                    ) {
                        Ok(short) => bot_add.short = Some(short),
                        Err(error) => renewal = Err(error),
                    }
                }
            })?;
            renewal?;
            let (publisher, bot_add) = {
                let book = self.book()?;
                let book = book.as_ref();
                (
                    book.and_then(|book| book.publisher.clone()),
                    book.and_then(|book| book.bot_add.clone()),
                )
            };
            if let (Some(publisher), Some(bot_add)) = (publisher, bot_add) {
                match publish_bot_add(self.app, registry, &publisher, &bot_add, now_ms).await {
                    Ok(()) => report.published += 1,
                    Err(error) => {
                        tracing::warn!(?error, "short codes: a bot add code republish failed");
                        report.failed += 1;
                        failed_keys.push(KeptKey::BotAdd);
                    }
                }
            }
        }
        let (publisher, space) = {
            let book = self.book()?;
            let Some(book) = book.as_ref() else {
                return Ok((report, failed_keys));
            };
            let Some(publisher) = book.publisher.clone() else {
                return Ok((report, failed_keys));
            };
            let space: Vec<KeptSpaceCode> = book
                .space
                .iter()
                .filter(|kept| selected(KeptKey::Space(kept.code)))
                .cloned()
                .collect();
            (publisher, space)
        };
        for kept in &space {
            // A code revoked since the list was read is not published again.
            if !self.keeps_space_code(&kept.code)? {
                continue;
            }
            match self
                .refresh_space(registry, &publisher, kept, now_ms, may_skip)
                .await
            {
                Ok(published) => report.published += usize::from(published),
                Err(error) => {
                    tracing::warn!(kind = ?kept.kind, ?error, "short codes: a republish failed");
                    report.failed += 1;
                    failed_keys.push(KeptKey::Space(kept.code));
                }
            }
        }
        Ok((report, failed_keys))
    }

    /// Makes the short friend code anew when too little of it is left as of
    /// `now_ms`; whether it did. The caller holds the short code's lock.
    fn renew_due_friend_short(&self, now_ms: u64) -> Result<bool, ShortCodeUseError> {
        let mut renewed = Ok(false);
        self.update(|book| {
            if let (Some(publisher), Some(friend)) = (&book.publisher, &mut book.friend)
                && friend
                    .short
                    .as_ref()
                    .is_some_and(|short| short.is_due(now_ms))
            {
                renewed = friend_subject(friend)
                    .ok_or(ShortCodeUseError::Storage)
                    .and_then(|subject| new_friend_short(publisher, subject, now_ms))
                    .map(|short| {
                        friend.short = Some(short);
                        true
                    });
            }
        })?;
        renewed
    }

    /// The kept join-link codes whose link the Space's state shows no
    /// longer admits: revoked, expired or used up
    /// (`crate::scoped_room::join_link_closed`).
    fn closed_join_links(
        &self,
        now_ms: u64,
    ) -> Result<Vec<(RoomId, RoomOperationId)>, ShortCodeUseError> {
        // The book's lock is let go before the Spaces' state is read.
        let kept: Vec<(RoomId, RoomOperationId)> =
            self.book()?.as_ref().map_or_else(Vec::new, |book| {
                book.space
                    .iter()
                    .filter(|kept| kept.kind == ShortTicketKind::SpaceJoin)
                    .map(|kept| (kept.room_id, kept.operation_id))
                    .collect()
            });
        Ok(kept
            .into_iter()
            .filter(|(room_id, operation_id)| {
                crate::scoped_room::join_link_closed(self.app, *room_id, *operation_id, now_ms)
            })
            .collect())
    }

    fn book(&self) -> Result<MutexGuard<'_, Option<ShortCodeBook>>, ShortCodeUseError> {
        let mut book = self
            .app
            .short_code_state()
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if book.is_none() {
            *book = Some(read_book(&self.book_path(), &self.sealed_files())?);
        }
        Ok(book)
    }

    /// Applies `change` to the kept codes and writes them back, keeping the
    /// file and memory equal: a failed write changes neither.
    fn update(&self, change: impl FnOnce(&mut ShortCodeBook)) -> Result<(), ShortCodeUseError> {
        let mut book = self.book()?;
        let mut changed = book.clone().unwrap_or_default();
        change(&mut changed);
        write_book(&self.book_path(), &self.sealed_files(), &changed)?;
        *book = Some(changed);
        Ok(())
    }

    fn book_path(&self) -> PathBuf {
        self.app.data_dir().join(BOOK_FILE)
    }

    /// The sealer of the book and the held-codes file: the data folder's short-code key.
    fn sealed_files(&self) -> SealedFiles {
        self.app
            .store()
            .data_key()
            .sealed_files(hub_crypto::DataPurpose::ShortCodes)
    }
}

/// Publishes both bot add codes of `bot_add`: the short one living its own
/// 24 hours, the permanent one resealed under the lookup ticket lifetime.
async fn publish_bot_add(
    app: &HubApp,
    registry: &dyn ShortCodeRegistry,
    publisher: &ShortCodePublisher,
    bot_add: &BotAddCodes,
    now_ms: u64,
) -> Result<(), ShortCodeUseError> {
    let ticket =
        decode_canonical_body::<BotAddTicket>(&bot_add.ticket).map_err(invite_body_error)?;
    let subject = CodeSubject::BotAdd(ticket.bot);
    let label = ShortCodes::new(app).local_label(ticket.bot);
    let ticket = ShortTicket {
        kind: ShortTicketKind::BotAdd,
        ticket: &bot_add.ticket,
        label: label.as_deref(),
        expires_at_ms: None,
        friend_request_work_bits: 0,
    };
    if let Some(short) = bot_add.short.as_ref().filter(|short| short.is_live(now_ms)) {
        let sealed = OwnedShortTicket::of(&ShortTicket {
            expires_at_ms: Some(short.expires_at_ms),
            ..ticket
        });
        let (secret, publisher) = (short.secret, publisher.clone());
        publish_short_days(
            registry,
            &app.short_code_state().owed,
            &short.code,
            now_ms,
            short.expires_at_ms,
            move |records| {
                seal_short_ticket(
                    records,
                    &secret,
                    &publisher,
                    subject,
                    &sealed.ticket(),
                    &mut OsEntropy,
                )
            },
        )
        .await?;
    }
    if let Some(secret) = bot_add.permanent {
        let code = PermanentCode::bind(&publisher.public_key(), &secret, subject);
        let expiry = now_ms.saturating_add(LOOKUP_TICKET_LIFETIME_MS);
        let ticket = ShortTicket {
            expires_at_ms: Some(expiry),
            ..ticket
        };
        let chunks = seal_permanent_ticket(
            &code,
            &secret,
            publisher,
            subject,
            &ticket,
            now_ms,
            &mut OsEntropy,
        )?;
        publish_chunks(registry, |index| code.record_seed(index), &chunks).await?;
    }
    Ok(())
}

/// A new short friend code of `publisher` for `subject`, living
/// [`FRIEND_CODE_LIFETIME_MS`] from `now_ms`.
fn new_friend_short(
    publisher: &ShortCodePublisher,
    subject: CodeSubject,
    now_ms: u64,
) -> Result<KeptShort, ShortCodeUseError> {
    KeptShort::new(
        publisher,
        subject,
        now_ms.saturating_add(FRIEND_CODE_LIFETIME_MS),
    )
}

fn permanent_code(publisher: &ShortCodePublisher, friend: &FriendCodes) -> Option<PermanentCode> {
    Some(PermanentCode::bind(
        &publisher.public_key(),
        &friend.permanent?,
        friend_subject(friend)?,
    ))
}

/// #150: the member code `friend`'s secret names under `publisher`.
fn member_code(publisher: &ShortCodePublisher, friend: &FriendCodes) -> Option<PermanentCode> {
    Some(PermanentCode::bind(
        &publisher.public_key(),
        &friend.member?.secret,
        friend_subject(friend)?,
    ))
}

/// The account a friend code's kept invite names.
fn friend_subject(friend: &FriendCodes) -> Option<CodeSubject> {
    discovery_invite(&friend.ticket)
        .ok()
        .and_then(|invite| invite.discovery().ok())
        .map(|discovery| CodeSubject::Account(discovery.account_id))
}

/// Publishes `chunks` as the records `seed_of` names, side by side: at most
/// [`SHORT_CODE_MAX_CHUNKS`], so a silent relay's timeout is not paid once per chunk
/// (review R3-A-01). The first failure ends the publish, as before.
/// REL-19: publishes a short code's ticket under today's record root, so whoever asked gets
/// a code that resolves at once, and owes `owed` the other record days of a ticket sealed as of
/// `now_ms` that expires at `expires_at_ms` (`hub_crypto::short_code_publish_days`), which the
/// republisher writes without keeping the caller waiting. `seal` seals the ticket under one
/// day's keys; each day's memory-hard root and the seal run off the async workers.
pub(crate) async fn publish_short_days(
    registry: &dyn ShortCodeRegistry,
    owed: &OwedShortDays,
    code: &ShortCode,
    now_ms: u64,
    expires_at_ms: u64,
    seal: impl Fn(&ShortCodeRecords) -> Result<Vec<Vec<u8>>, ShortCodeError> + Send + Sync + 'static,
) -> Result<(), ShortCodeUseError> {
    let seal: Arc<SealDay> = Arc::new(seal);
    let today = short_code_record_day(now_ms);
    publish_short_day(registry, code, today, &seal).await?;
    owed.owe(OwedDays {
        code: code.clone(),
        days: short_code_publish_days(now_ms, expires_at_ms)
            .filter(|day| *day != today)
            .collect(),
        seal,
    });
    Ok(())
}

/// Seals a short code's ticket under one record day's keys.
type SealDay =
    dyn Fn(&ShortCodeRecords) -> Result<Vec<Vec<u8>>, ShortCodeError> + Send + Sync + 'static;

/// Writes `code`'s ticket, as `seal` seals it, under record day `day`'s keys.
async fn publish_short_day(
    registry: &dyn ShortCodeRegistry,
    code: &ShortCode,
    day: u32,
    seal: &Arc<SealDay>,
) -> Result<(), ShortCodeUseError> {
    let (code, seal) = (code.clone(), Arc::clone(seal));
    let (records, chunks) = tokio::task::spawn_blocking(move || {
        let records = code.records(day)?;
        let chunks = seal(&records)?;
        Ok::<_, ShortCodeError>((records, chunks))
    })
    .await
    .map_err(|_| ShortCodeUseError::BindingUnavailable)??;
    publish_chunks(registry, |index| records.record_seed(index), &chunks).await
}

/// One short code's record days still to be written, and how its ticket is sealed.
struct OwedDays {
    code: ShortCode,
    days: Vec<u32>,
    seal: Arc<SealDay>,
}

/// REL-19: the record days [`publish_short_days`] owes after today's, kept in memory until
/// [`Self::publish`] writes them (the republisher does as soon as some are owed, and at the end
/// of each pass). A day lost to a restart is written again by the next pass that republishes
/// its code.
#[derive(Default)]
pub(crate) struct OwedShortDays {
    jobs: Mutex<Vec<OwedDays>>,
    ready: tokio::sync::Notify,
}

impl OwedShortDays {
    fn owe(&self, job: OwedDays) {
        if job.days.is_empty() {
            return;
        }
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(job);
        self.ready.notify_one();
    }

    /// Waits until some record days are owed.
    pub(crate) async fn ready(&self) {
        self.ready.notified().await;
    }

    /// Writes every owed record day through `registry`; a code whose write fails keeps the days
    /// it still owes. Returns whether all were written.
    pub(crate) async fn publish(&self, registry: &dyn ShortCodeRegistry) -> bool {
        let jobs = std::mem::take(&mut *self.jobs.lock().unwrap_or_else(PoisonError::into_inner));
        let mut all = true;
        for mut job in jobs {
            while let Some(&day) = job.days.first() {
                match publish_short_day(registry, &job.code, day, &job.seal).await {
                    Ok(()) => {
                        job.days.remove(0);
                    }
                    Err(error) => {
                        tracing::warn!(?error, "short codes: an owed record day was not written");
                        all = false;
                        break;
                    }
                }
            }
            if !job.days.is_empty() {
                self.jobs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(job);
            }
        }
        all
    }
}

/// `code`'s record keys for the day of `now_ms`, what a lookup and a read-back use; the
/// memory-hard root runs off the async workers.
pub(crate) async fn short_records_today(
    code: ShortCode,
    now_ms: u64,
) -> Result<ShortCodeRecords, ShortCodeUseError> {
    short_records_for_day(code, short_code_record_day(now_ms)).await
}

/// `code`'s record keys for record day `day`, off the async workers.
async fn short_records_for_day(
    code: ShortCode,
    day: u32,
) -> Result<ShortCodeRecords, ShortCodeUseError> {
    tokio::task::spawn_blocking(move || code.records(day))
        .await
        .map_err(|_| ShortCodeUseError::BindingUnavailable)?
        .map_err(ShortCodeUseError::from)
}

/// Try today's record day first. Only a missing record warrants the second
/// root, for yesterday. Its ticket can still be live if the publisher went
/// offline before writing the other days. Validate both against the same
/// current clock, so an expired ticket stays expired.
async fn resolve_short_ticket(
    registry: &dyn ShortCodeRegistry,
    code: ShortCode,
    now_ms: u64,
) -> Result<hub_crypto::OpenedShortTicket, ShortCodeUseError> {
    resolve_ticket_for_days(registry, code, now_ms, |records| {
        ShortCodeLookup::Short(records)
    })
    .await
}

pub(crate) async fn resolve_ticket_for_days(
    registry: &dyn ShortCodeRegistry,
    code: ShortCode,
    now_ms: u64,
    lookup: impl Fn(&ShortCodeRecords) -> ShortCodeLookup<'_>,
) -> Result<hub_crypto::OpenedShortTicket, ShortCodeUseError> {
    let today = short_code_record_day(now_ms);
    let records = short_records_for_day(code.clone(), today).await?;
    let first = registry.resolve_ticket(lookup(&records), now_ms).await;
    if !matches!(first, Err(ShortCodeLookupError::NotFound)) || today == 0 {
        return first.map_err(ShortCodeUseError::from);
    }
    let yesterday = short_records_for_day(code, today - 1).await?;
    registry
        .resolve_ticket(lookup(&yesterday), now_ms)
        .await
        .map_err(ShortCodeUseError::from)
}

/// A [`ShortTicket`] held by value, so a seal that runs once per record day off the async
/// workers can own it.
#[derive(Clone)]
pub(crate) struct OwnedShortTicket {
    kind: ShortTicketKind,
    ticket: Vec<u8>,
    label: Option<String>,
    expires_at_ms: Option<u64>,
    friend_request_work_bits: u8,
}

impl OwnedShortTicket {
    pub(crate) fn of(ticket: &ShortTicket<'_>) -> Self {
        Self {
            kind: ticket.kind,
            ticket: ticket.ticket.to_vec(),
            label: ticket.label.map(str::to_owned),
            expires_at_ms: ticket.expires_at_ms,
            friend_request_work_bits: ticket.friend_request_work_bits,
        }
    }

    pub(crate) fn ticket(&self) -> ShortTicket<'_> {
        ShortTicket {
            kind: self.kind,
            ticket: &self.ticket,
            label: self.label.as_deref(),
            expires_at_ms: self.expires_at_ms,
            friend_request_work_bits: self.friend_request_work_bits,
        }
    }
}

pub(crate) async fn publish_chunks(
    registry: &dyn ShortCodeRegistry,
    seed_of: impl Fn(u8) -> Zeroizing<[u8; 32]>,
    chunks: &[Vec<u8>],
) -> Result<(), ShortCodeUseError> {
    if chunks.len() > SHORT_CODE_MAX_CHUNKS {
        return Err(ShortCodeUseError::TooLarge);
    }
    let seeds = (0..chunks.len())
        .map(|index| u8::try_from(index).map(&seed_of))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ShortCodeUseError::TooLarge)?;
    let records: Vec<(&[u8; 32], &[u8])> = seeds
        .iter()
        .zip(chunks)
        .map(|(seed, chunk)| (&**seed, chunk.as_slice()))
        .collect();
    for published in publish_all(registry, &records).await? {
        if !published.failed_relays.is_empty() {
            tracing::warn!(
                relays = ?published.failed_relays,
                "short codes: a relay did not take a record"
            );
        }
    }
    // What a code costs the relay's write budget, per publish.
    tracing::debug!(records = chunks.len(), "short codes: a code published");
    Ok(())
}

/// The account whose friend invite `friend` stands for.
fn friend_account(friend: &FriendCodes) -> Option<AccountId> {
    discovery_invite(&friend.ticket)
        .ok()
        .and_then(|invite| invite.discovery().ok())
        .map(|discovery| discovery.account_id)
}

/// What `form`'s records carry for `friend`, sealed by `publisher` with
/// `work_bits`: the code and what it stands for, hashed; `None` without that
/// code. The records themselves differ at every seal (a fresh nonce), so
/// this is what tells whether the registry holds the code as it stands.
fn friend_fingerprint(
    form: FriendCodeForm,
    publisher: &ShortCodePublisher,
    friend: &FriendCodes,
    work_bits: u8,
) -> Option<[u8; 32]> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.short-codes.held.v1");
    match form {
        FriendCodeForm::Short => {
            let short = friend.short.as_ref()?;
            hasher.update(b"short");
            hasher.update(short.code.as_str().as_bytes());
            hasher.update(&short.expires_at_ms.to_be_bytes());
        }
        FriendCodeForm::Permanent => {
            hasher.update(b"permanent");
            hasher.update(permanent_code(publisher, friend)?.encode().as_bytes());
        }
        FriendCodeForm::Member => {
            hasher.update(b"member");
            hasher.update(member_code(publisher, friend)?.encode().as_bytes());
        }
    }
    hasher.update(
        &u64::try_from(friend.ticket.len())
            .unwrap_or(u64::MAX)
            .to_be_bytes(),
    );
    hasher.update(&friend.ticket);
    match &friend.label {
        Some(label) => {
            hasher.update(&[1]);
            hasher.update(&u64::try_from(label.len()).unwrap_or(u64::MAX).to_be_bytes());
            hasher.update(label.as_bytes());
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&[work_bits]);
    Some(*hasher.finalize().as_bytes())
}

/// The held friend codes noted at `path`; none when it is missing or
/// unreadable, which only costs a publish.
fn read_held(path: &std::path::Path, files: &SealedFiles) -> [Option<HeldRecords>; 3] {
    let Ok(Some(bytes)) = files.read(path, HELD_PURPOSE) else {
        return [None, None, None];
    };
    if bytes.len() != HELD_BYTES || !bytes.starts_with(HELD_MAGIC) {
        return [None, None, None];
    }
    let mut held = [None, None, None];
    for (slot, entry) in held
        .iter_mut()
        .zip(bytes[HELD_MAGIC.len()..].chunks_exact(1 + 32 + 8))
    {
        if entry[0] == 1 {
            let mut fingerprint = [0; 32];
            fingerprint.copy_from_slice(&entry[1..33]);
            let mut at = [0; 8];
            at.copy_from_slice(&entry[33..]);
            *slot = Some(HeldRecords {
                fingerprint,
                published_at_ms: u64::from_be_bytes(at),
            });
        }
    }
    held
}

fn write_held(
    path: &std::path::Path,
    files: &SealedFiles,
    held: &[Option<HeldRecords>; 3],
) -> Result<(), ShortCodeUseError> {
    let mut bytes = HELD_MAGIC.to_vec();
    for entry in held {
        match entry {
            Some(records) => {
                bytes.push(1);
                bytes.extend_from_slice(&records.fingerprint);
                bytes.extend_from_slice(&records.published_at_ms.to_be_bytes());
            }
            None => bytes.extend_from_slice(&[0; 1 + 32 + 8]),
        }
    }
    files
        .write(path, HELD_PURPOSE, &bytes)
        .map_err(|_| ShortCodeUseError::Storage)
}

/// Publishes the Space code `kept`, sealed afresh by `publisher` as of the
/// network-adjusted `ticket_now`: its ticket expires
/// [`LOOKUP_TICKET_LIFETIME_MS`] from now (see `hub_crypto::short_code`); a
/// code that expires earlier ends by its retirement (`lifecycle`).
async fn publish_space(
    registry: &dyn ShortCodeRegistry,
    publisher: &ShortCodePublisher,
    kept: &KeptSpaceCode,
    ticket_now: u64,
) -> Result<(), ShortCodeUseError> {
    let ticket = ShortTicket {
        kind: kept.kind,
        ticket: &kept.ticket,
        label: None,
        expires_at_ms: Some(space_ticket_expiry(ticket_now)),
        friend_request_work_bits: 0,
    };
    let chunks = seal_permanent_ticket(
        &kept.code,
        &kept.secret,
        publisher,
        CodeSubject::Room(kept.room_id),
        &ticket,
        ticket_now,
        &mut OsEntropy,
    )?;
    publish_chunks(registry, |index| kept.code.record_seed(index), &chunks).await
}

/// The Space code `kept` as it is shared as of `now_ms`: its short code
/// only while that lives.
fn space_short_code(kept: &KeptSpaceCode, now_ms: u64) -> SpaceShortCode {
    SpaceShortCode {
        code: kept.code,
        room_id: kept.room_id,
        invite_operation_id: match kept.kind {
            ShortTicketKind::SpaceInvite => Some(kept.operation_id),
            ShortTicketKind::FriendInvite
            | ShortTicketKind::SpaceJoin
            | ShortTicketKind::Retired
            | ShortTicketKind::Pairing
            | ShortTicketKind::BotAdd => None,
        },
        join_link_operation_id: match kept.kind {
            ShortTicketKind::SpaceJoin => Some(kept.operation_id),
            ShortTicketKind::FriendInvite
            | ShortTicketKind::SpaceInvite
            | ShortTicketKind::Retired
            | ShortTicketKind::Pairing
            | ShortTicketKind::BotAdd => None,
        },
        expires_at_ms: kept.expires_at_ms,
        short: kept
            .short
            .as_ref()
            .filter(|short| short.is_live(now_ms))
            .map(KeptSpaceShort::shared),
        short_lifetime: kept.short.as_ref().map(|short| short.lifetime),
    }
}

impl HubApp {
    /// Short-code use cases (plan slice FF1).
    #[must_use]
    pub const fn short_codes(&self) -> ShortCodes<'_> {
        ShortCodes::new(self)
    }

    const fn short_code_state(&self) -> &ShortCodeState {
        &self.short_codes
    }
}

#[cfg(test)]
#[path = "short_codes_tests.rs"]
mod tests;
