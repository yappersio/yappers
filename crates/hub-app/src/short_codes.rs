//! Short codes on this device (plan slice FF1, ADR 0009 and ADR 0055
//! amendments of 2026-09-28): the personal friend code and the Space codes
//! it shares, published through a [`ShortCodeRegistry`] and republished
//! while they live; and resolving a code someone typed into what it stands
//! for. The code format, derivation and sealing live in
//! `hub_crypto::short_code`, the records in
//! `hub_net::short_code_registry`.
//!
//! ## What a code stands for
//!
//! The ticket a long code would carry, in its binary form (the text without
//! its prefix, base64url-decoded): a `hubfriend2:` friend invite for the
//! personal friend code, a `hubinvite1:` invite link or a `hubjoin1:` join
//! link for a Space code. [`ShortCodes::resolve`] turns it back into that
//! text, so the existing flows take it from there; the long forms keep
//! working everywhere.
//!
//! ## Kept codes
//!
//! This device keeps what it shares in `short-codes.v1` in the data
//! directory, replaced whole and synced on every change: the personal
//! friend code with the invite it last published, and at most
//! [`MAX_SPACE_CODES`] Space codes with their ticket and expiry. The
//! republisher ([`spawn_short_code_republisher`]) publishes every kept code
//! again every [`SHORT_CODE_REPUBLISH_EVERY`] and forgets a Space code once it
//! expires. Failed passes retry after one second, backing off to one minute.
//! A code nobody republishes lapses at the relay. Rotating the
//! friend code keeps only the new one, and revoking a Space code, or
//! cancelling the invite it stands for, stops its republishing.
//!
//! The friend code follows the account's HubCard (test round 1, T33): before
//! each pass, and whenever the network starts again, the republisher makes
//! the invite of the current card and keeps the code standing for it,
//! publishing it at once when it changed. A new mailbox, device or manifest
//! reaches senders without the owner opening their code again, and an old
//! mailbox is not left to its grace.
//!
//! ## Threat model
//!
//! See `hub_crypto::short_code`: a Space code holds 40 bits and a friend
//! code 50, each guess a lookup at a rate-limited relay, and every record is
//! ciphertext under a key only the code gives.

use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use data_encoding::BASE64URL_NOPAD;
use hub_core::{
    friend_invite::{FRIEND_INVITE_PREFIX, FriendInvite},
    ids::{RoomId, RoomOperationId},
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy, SHORT_CODE_MAX_TICKET_BYTES, ShortCode, ShortCodeError,
    ShortCodeKind, ShortTicketKind, open_short_ticket, seal_short_ticket, short_ticket_chunk_count,
};
use hub_net::short_code_registry::{ShortCodeRegistry, ShortCodeRegistryError};
use tokio::time::Instant;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

use crate::{
    AccountFriendControlError, AccountShortCodeError, HubApp,
    account_friendship::friend_invite_of_card,
    scoped_invite_link::{SCOPED_INVITE_LINK_PREFIX, ScopedInviteLink},
    scoped_join_link::{SCOPED_JOIN_LINK_PREFIX, ScopedJoinLink},
};

/// The most Space codes this device keeps at once.
pub const MAX_SPACE_CODES: usize = 64;
/// How often every kept code is published again.
pub const SHORT_CODE_REPUBLISH_EVERY: Duration = Duration::from_secs(10 * 60);
const SHORT_CODE_RETRY_INITIAL: Duration = Duration::from_secs(1);
const SHORT_CODE_RETRY_MAX: Duration = Duration::from_secs(60);
/// The file the kept codes live in, in the data directory.
const BOOK_FILE: &str = "short-codes.v1";
const BOOK_MAGIC: &[u8; 6] = b"hubsc1";
/// The largest kept-codes file: the magic, the count, and every entry --
/// kind, code, expiry, both ids and the ticket -- at its bounds, rounded up.
const MAX_BOOK_BYTES: usize =
    BOOK_MAGIC.len() + 1 + (MAX_SPACE_CODES + 1) * (64 + 10 + 64 + SHORT_CODE_MAX_TICKET_BYTES);

/// One code this device shares.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeptCode {
    code: ShortCode,
    kind: ShortTicketKind,
    /// The ticket's binary form.
    ticket: Vec<u8>,
    expires_at_ms: Option<u64>,
    /// The Space a Space code joins, and the invite it stands for, if any.
    room_id: Option<RoomId>,
    invite_operation_id: Option<RoomOperationId>,
}

/// Every code this device shares (see the module doc).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ShortCodeBook {
    friend: Option<KeptCode>,
    space: Vec<KeptCode>,
}

/// This app's kept codes, read from disk once (see the module doc), and the
/// registry chosen in place of the pkarr relays, if any.
#[derive(Default)]
pub(crate) struct ShortCodeState {
    book: Mutex<Option<ShortCodeBook>>,
    registry: Mutex<Option<Arc<dyn ShortCodeRegistry>>>,
}

/// What a code stands for, as [`ShortCodes::resolve`] opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
// Keep the opened invite carrier inline; resolution adds no heap indirection to the public result.
#[allow(clippy::large_enum_variant)]
pub enum ResolvedShortCode {
    /// A personal friend code: the account's friend invite.
    FriendInvite(FriendInvite),
    /// A Space code for an invite: the `hubinvite1:` link text.
    SpaceInvite { link_text: String },
    /// A Space code for a join link: the `hubjoin1:` link text.
    SpaceJoin { link_text: String },
}

/// A Space code this device shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceShortCode {
    pub code: ShortCode,
    pub room_id: RoomId,
    /// The invite it stands for; `None` for a join link.
    pub invite_operation_id: Option<RoomOperationId>,
    pub expires_at_ms: u64,
}

/// What one republishing pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortCodeRepublishReport {
    pub published: usize,
    pub failed: usize,
    pub expired: usize,
}

/// Short-code use cases (see the module doc).
pub struct ShortCodes<'app> {
    app: &'app HubApp,
}

impl<'app> ShortCodes<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// The personal friend code, with `invite` published under it: the kept
    /// code, else a new one.
    pub async fn friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
    ) -> Result<ShortCode, ShortCodeUseError> {
        let code = match self.current_friend_code()? {
            Some(code) => code,
            None => ShortCode::generate(ShortCodeKind::Friend, &mut OsEntropy)?,
        };
        self.publish_friend_code(registry, code, invite).await
    }

    /// A new personal friend code, with `invite` published under it; the old
    /// one is no longer republished and lapses at the relay.
    pub async fn rotate_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        invite: &FriendInvite,
    ) -> Result<ShortCode, ShortCodeUseError> {
        let current = self.current_friend_code()?;
        let code = loop {
            let code = ShortCode::generate(ShortCodeKind::Friend, &mut OsEntropy)?;
            if Some(code) != current {
                break code;
            }
        };
        self.publish_friend_code(registry, code, invite).await
    }

    /// The kept personal friend code, if any.
    pub fn current_friend_code(&self) -> Result<Option<ShortCode>, ShortCodeUseError> {
        let book = self.book()?;
        Ok(book
            .as_ref()
            .and_then(|book| book.friend.as_ref())
            .map(|kept| kept.code))
    }

    async fn publish_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        code: ShortCode,
        invite: &FriendInvite,
    ) -> Result<ShortCode, ShortCodeUseError> {
        let text = invite
            .encode()
            .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let kept = KeptCode {
            code,
            kind: ShortTicketKind::FriendInvite,
            ticket: ticket_binary(ShortTicketKind::FriendInvite, &text)?,
            expires_at_ms: None,
            room_id: None,
            invite_operation_id: None,
        };
        publish(registry, &kept).await?;
        self.update(|book| book.friend = Some(kept))?;
        Ok(code)
    }

    /// A new Space code standing for `link_text`, a `hubinvite1:` invite
    /// link or a `hubjoin1:` join link, published and kept until
    /// `expires_at_ms`. Refused [`ShortCodeUseError::TooManyCodes`] once
    /// [`MAX_SPACE_CODES`] live codes are kept.
    pub async fn create_space_code(
        &self,
        registry: &dyn ShortCodeRegistry,
        link_text: &str,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<SpaceShortCode, ShortCodeUseError> {
        if expires_at_ms <= now_ms {
            return Err(ShortCodeUseError::Expired);
        }
        let is_invite = link_text.starts_with(SCOPED_INVITE_LINK_PREFIX);
        let (kind, room_id, invite_operation_id) = if is_invite {
            let ticket = ScopedInviteLink::parse(link_text)
                .map_err(|_| ShortCodeUseError::TicketMalformed)?
                .into_ticket();
            (
                ShortTicketKind::SpaceInvite,
                ticket.room_id,
                Some(ticket.invite_operation.unsigned.operation_id),
            )
        } else {
            let link =
                ScopedJoinLink::parse(link_text).map_err(|_| ShortCodeUseError::TicketMalformed)?;
            (ShortTicketKind::SpaceJoin, link.room_id(), None)
        };
        let live = self.book()?.as_ref().map_or(0, |book| {
            book.space
                .iter()
                .filter(|kept| is_live(kept, now_ms))
                .count()
        });
        if live >= MAX_SPACE_CODES {
            return Err(ShortCodeUseError::TooManyCodes);
        }
        let kept = KeptCode {
            code: ShortCode::generate(ShortCodeKind::Space, &mut OsEntropy)?,
            kind,
            ticket: ticket_binary(kind, link_text)?,
            expires_at_ms: Some(expires_at_ms),
            room_id: Some(room_id),
            invite_operation_id,
        };
        publish(registry, &kept).await?;
        let code = kept.code;
        self.update(|book| {
            book.space.retain(|held| is_live(held, now_ms));
            book.space.push(kept);
        })?;
        Ok(SpaceShortCode {
            code,
            room_id,
            invite_operation_id,
            expires_at_ms,
        })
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
                    .filter(|kept| kept.room_id == Some(room_id) && is_live(kept, now_ms))
                    .filter_map(space_short_code)
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Stops republishing the Space code `code`; returns whether it was
    /// kept. It lapses at the relay.
    pub fn revoke_space_code(&self, code: &ShortCode) -> Result<bool, ShortCodeUseError> {
        self.forget_space_codes(|kept| kept.code == *code)
    }

    /// Stops republishing every Space code standing for the invite
    /// `invite_operation_id` of `room_id`, as cancelling the invite asks;
    /// returns whether one was kept.
    pub fn forget_invite(
        &self,
        room_id: RoomId,
        invite_operation_id: RoomOperationId,
    ) -> Result<bool, ShortCodeUseError> {
        self.forget_space_codes(|kept| {
            kept.room_id == Some(room_id) && kept.invite_operation_id == Some(invite_operation_id)
        })
    }

    fn forget_space_codes(
        &self,
        matches: impl Fn(&KeptCode) -> bool,
    ) -> Result<bool, ShortCodeUseError> {
        let mut forgot = false;
        self.update(|book| {
            let before = book.space.len();
            book.space.retain(|kept| !matches(kept));
            forgot = book.space.len() != before;
        })?;
        Ok(forgot)
    }

    /// Whether this device keeps any code to republish.
    pub fn has_codes(&self) -> Result<bool, ShortCodeUseError> {
        Ok(self
            .book()?
            .as_ref()
            .is_some_and(|book| book.friend.is_some() || !book.space.is_empty()))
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

    /// Test round 1, T33: keeps the personal friend code standing for the
    /// invite of the account's current HubCard as of `now_ms`, made with
    /// `device`, the card's signer (see the module doc); returns whether the
    /// invite it stands for changed, which is then to be published. Nothing
    /// changes without a kept code or a current card, when `device` did not
    /// sign the card, or when the code stands for another account's invite.
    pub(crate) fn follow_current_card(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<bool, AccountShortCodeError> {
        let Some(kept) = self.book()?.as_ref().and_then(|book| book.friend.clone()) else {
            return Ok(false);
        };
        let Some(prepared) = self
            .app
            .prepared_local_hub_card(now_ms)
            .map_err(AccountFriendControlError::from)?
        else {
            return Ok(false);
        };
        let card = prepared.card();
        let kept_account = FriendInvite::parse(&ticket_text(kept.kind, &kept.ticket))
            .ok()
            .map(|invite| invite.card().unsigned.account_id);
        if kept_account != Some(card.unsigned.account_id)
            || card.unsigned.signer_device_id != device.device_id()
            || card.unsigned.signer_device_generation != device.generation()
            || card.unsigned.signer_public_key != device.signing_key().public_key()
        {
            return Ok(false);
        }
        let text = friend_invite_of_card(card, device)?
            .encode()
            .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        if kept.ticket == ticket {
            return Ok(false);
        }
        let mut changed = false;
        self.update(|book| {
            if let Some(friend) = book.friend.as_mut()
                && friend.code == kept.code
                && friend.ticket != ticket
            {
                friend.ticket = ticket;
                changed = true;
            }
        })?;
        Ok(changed)
    }

    /// Publishes the kept personal friend code again, if any.
    async fn republish_friend_code(
        &self,
        registry: &dyn ShortCodeRegistry,
    ) -> Result<(), ShortCodeUseError> {
        let kept = self.book()?.as_ref().and_then(|book| book.friend.clone());
        match kept {
            Some(kept) => publish(registry, &kept).await,
            None => Ok(()),
        }
    }

    /// Resolves the code `input` names into what it stands for, as of
    /// `now_ms`: the records it names fetched from `registry` and opened.
    pub async fn resolve(
        &self,
        registry: &dyn ShortCodeRegistry,
        input: &str,
        now_ms: u64,
    ) -> Result<ResolvedShortCode, ShortCodeUseError> {
        let code = ShortCode::parse(input)?;
        let first = registry
            .resolve(&code.record_seed(0))
            .await?
            .ok_or(ShortCodeUseError::NotFound)?;
        let total = short_ticket_chunk_count(&first)?;
        let mut chunks = Vec::with_capacity(total);
        chunks.push(first);
        for index in 1..total {
            let index = u8::try_from(index).map_err(|_| ShortCodeUseError::Unreadable)?;
            let chunk = registry
                .resolve(&code.record_seed(index))
                .await?
                .ok_or(ShortCodeUseError::NotFound)?;
            chunks.push(chunk);
        }
        let opened = open_short_ticket(&code, &chunks, now_ms)?;
        let text = ticket_text(opened.kind, &opened.ticket);
        match opened.kind {
            ShortTicketKind::FriendInvite => FriendInvite::parse(&text)
                .map(ResolvedShortCode::FriendInvite)
                .map_err(|_| ShortCodeUseError::TicketMalformed),
            ShortTicketKind::SpaceInvite => {
                ScopedInviteLink::parse(&text).map_err(|_| ShortCodeUseError::TicketMalformed)?;
                Ok(ResolvedShortCode::SpaceInvite { link_text: text })
            }
            ShortTicketKind::SpaceJoin => {
                ScopedJoinLink::parse(&text).map_err(|_| ShortCodeUseError::TicketMalformed)?;
                Ok(ResolvedShortCode::SpaceJoin { link_text: text })
            }
        }
    }

    /// Publishes every kept code again, forgetting the Space codes that
    /// expired by `now_ms` (see the module doc).
    pub async fn republish(
        &self,
        registry: &dyn ShortCodeRegistry,
        now_ms: u64,
    ) -> Result<ShortCodeRepublishReport, ShortCodeUseError> {
        self.republish_selected(registry, now_ms, None)
            .await
            .map(|(report, _)| report)
    }

    async fn republish_selected(
        &self,
        registry: &dyn ShortCodeRegistry,
        now_ms: u64,
        only_codes: Option<&[ShortCode]>,
    ) -> Result<(ShortCodeRepublishReport, Vec<ShortCode>), ShortCodeUseError> {
        let mut report = ShortCodeRepublishReport::default();
        let mut failed_codes = Vec::new();
        self.update(|book| {
            let before = book.space.len();
            book.space.retain(|kept| is_live(kept, now_ms));
            report.expired = before - book.space.len();
        })?;
        let kept: Vec<KeptCode> = self
            .book()?
            .iter()
            .flat_map(|book| book.friend.iter().chain(book.space.iter()))
            .filter(|kept| only_codes.is_none_or(|codes| codes.contains(&kept.code)))
            .cloned()
            .collect();
        for code in &kept {
            match publish(registry, code).await {
                Ok(()) => report.published += 1,
                Err(error) => {
                    tracing::warn!(kind = ?code.kind, ?error, "short codes: a republish failed");
                    report.failed += 1;
                    failed_codes.push(code.code);
                }
            }
        }
        Ok((report, failed_codes))
    }

    fn book(&self) -> Result<MutexGuard<'_, Option<ShortCodeBook>>, ShortCodeUseError> {
        let mut book = self
            .app
            .short_code_state()
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if book.is_none() {
            *book = Some(read_book(&self.book_path())?);
        }
        Ok(book)
    }

    /// Applies `change` to the kept codes and writes them back, keeping the
    /// file and memory equal: a failed write changes neither.
    fn update(&self, change: impl FnOnce(&mut ShortCodeBook)) -> Result<(), ShortCodeUseError> {
        let mut book = self.book()?;
        let mut changed = book.clone().unwrap_or_default();
        change(&mut changed);
        write_book(&self.book_path(), &changed)?;
        *book = Some(changed);
        Ok(())
    }

    fn book_path(&self) -> PathBuf {
        self.app.data_dir().join(BOOK_FILE)
    }
}

/// Publishes `kept`, sealed afresh, as its records.
async fn publish(
    registry: &dyn ShortCodeRegistry,
    kept: &KeptCode,
) -> Result<(), ShortCodeUseError> {
    let chunks = seal_short_ticket(
        &kept.code,
        kept.kind,
        &kept.ticket,
        kept.expires_at_ms,
        &mut OsEntropy,
    )?;
    for (index, chunk) in chunks.iter().enumerate() {
        let index = u8::try_from(index).map_err(|_| ShortCodeUseError::TooLarge)?;
        let published = registry
            .publish(&kept.code.record_seed(index), chunk)
            .await?;
        if !published.failed_relays.is_empty() {
            tracing::warn!(
                relays = ?published.failed_relays,
                "short codes: a relay did not take a record"
            );
        }
    }
    Ok(())
}

fn is_live(kept: &KeptCode, now_ms: u64) -> bool {
    kept.expires_at_ms
        .is_none_or(|expires_at_ms| now_ms < expires_at_ms)
}

fn space_short_code(kept: &KeptCode) -> Option<SpaceShortCode> {
    Some(SpaceShortCode {
        code: kept.code,
        room_id: kept.room_id?,
        invite_operation_id: kept.invite_operation_id,
        expires_at_ms: kept.expires_at_ms?,
    })
}

const fn ticket_prefix(kind: ShortTicketKind) -> &'static str {
    match kind {
        ShortTicketKind::FriendInvite => FRIEND_INVITE_PREFIX,
        ShortTicketKind::SpaceInvite => SCOPED_INVITE_LINK_PREFIX,
        ShortTicketKind::SpaceJoin => SCOPED_JOIN_LINK_PREFIX,
    }
}

/// `text`'s binary form: its body, after `kind`'s prefix, base64url-decoded.
fn ticket_binary(kind: ShortTicketKind, text: &str) -> Result<Vec<u8>, ShortCodeUseError> {
    let body = text
        .strip_prefix(ticket_prefix(kind))
        .ok_or(ShortCodeUseError::TicketMalformed)?;
    let binary = BASE64URL_NOPAD
        .decode(body.as_bytes())
        .map_err(|_| ShortCodeUseError::TicketMalformed)?;
    if binary.is_empty() || binary.len() > SHORT_CODE_MAX_TICKET_BYTES {
        return Err(ShortCodeUseError::TooLarge);
    }
    Ok(binary)
}

/// The text form of `binary`, of `kind`.
fn ticket_text(kind: ShortTicketKind, binary: &[u8]) -> String {
    format!("{}{}", ticket_prefix(kind), BASE64URL_NOPAD.encode(binary))
}

fn read_book(path: &std::path::Path) -> Result<ShortCodeBook, ShortCodeUseError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ShortCodeBook::default());
        }
        Err(_) => return Err(ShortCodeUseError::Storage),
    };
    decode_book(&bytes).ok_or(ShortCodeUseError::Storage)
}

fn write_book(path: &std::path::Path, book: &ShortCodeBook) -> Result<(), ShortCodeUseError> {
    let directory = path.parent().ok_or(ShortCodeUseError::Storage)?;
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| ShortCodeUseError::Storage)?;
    file.write_all(&encode_book(book))
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| ShortCodeUseError::Storage)?;
    file.persist(path).map_err(|_| ShortCodeUseError::Storage)?;
    Ok(())
}

fn encode_book(book: &ShortCodeBook) -> Vec<u8> {
    let mut bytes = BOOK_MAGIC.to_vec();
    let entries: Vec<&KeptCode> = book.friend.iter().chain(book.space.iter()).collect();
    bytes.push(u8::try_from(entries.len()).unwrap_or(u8::MAX));
    for kept in entries {
        bytes.push(match kept.kind {
            ShortTicketKind::FriendInvite => 1,
            ShortTicketKind::SpaceInvite => 2,
            ShortTicketKind::SpaceJoin => 3,
        });
        let code = kept.code.as_str().as_bytes();
        bytes.push(u8::try_from(code.len()).unwrap_or(u8::MAX));
        bytes.extend_from_slice(code);
        bytes.extend_from_slice(&kept.expires_at_ms.unwrap_or(0).to_be_bytes());
        match kept.room_id {
            Some(room_id) => {
                bytes.push(1);
                bytes.extend_from_slice(room_id.as_bytes());
            }
            None => bytes.push(0),
        }
        match kept.invite_operation_id {
            Some(operation_id) => {
                bytes.push(1);
                bytes.extend_from_slice(operation_id.as_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend_from_slice(&u16::try_from(kept.ticket.len()).unwrap_or(0).to_be_bytes());
        bytes.extend_from_slice(&kept.ticket);
    }
    bytes
}

fn decode_book(bytes: &[u8]) -> Option<ShortCodeBook> {
    if bytes.len() > MAX_BOOK_BYTES {
        return None;
    }
    let mut reader = Reader(bytes.strip_prefix(BOOK_MAGIC.as_slice())?);
    let count = reader.byte()?;
    let mut book = ShortCodeBook::default();
    for _ in 0..count {
        let kind = match reader.byte()? {
            1 => ShortTicketKind::FriendInvite,
            2 => ShortTicketKind::SpaceInvite,
            3 => ShortTicketKind::SpaceJoin,
            _ => return None,
        };
        let code_len = usize::from(reader.byte()?);
        let code = ShortCode::parse(std::str::from_utf8(reader.take(code_len)?).ok()?).ok()?;
        let expires_at_ms = u64::from_be_bytes(reader.take(8)?.try_into().ok()?);
        let room_id = reader.optional_id()?.map(RoomId::from_bytes);
        let invite_operation_id = reader.optional_id()?.map(RoomOperationId::from_bytes);
        let ticket_len = usize::from(u16::from_be_bytes(reader.take(2)?.try_into().ok()?));
        let ticket = reader.take(ticket_len)?.to_vec();
        if code.kind() != kind.code_kind() || ticket.is_empty() {
            return None;
        }
        let kept = KeptCode {
            code,
            kind,
            ticket,
            expires_at_ms: Some(expires_at_ms).filter(|expiry| *expiry != 0),
            room_id,
            invite_operation_id,
        };
        if kind == ShortTicketKind::FriendInvite {
            if book.friend.replace(kept).is_some() {
                return None;
            }
        } else {
            if book.space.len() == MAX_SPACE_CODES {
                return None;
            }
            book.space.push(kept);
        }
    }
    reader.0.is_empty().then_some(book)
}

/// A cursor over a kept-codes file.
struct Reader<'a>(&'a [u8]);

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

    /// A presence flag and, when set, a 32-byte id.
    fn optional_id(&mut self) -> Option<Option<[u8; 32]>> {
        match self.byte()? {
            0 => Some(None),
            1 => Some(Some(self.take(32)?.try_into().ok()?)),
            _ => None,
        }
    }
}

/// Republishes every kept code of `app` through `registry` every
/// [`SHORT_CODE_REPUBLISH_EVERY`], at once first, until `cancel` fires, the
/// friend code following the account's HubCard (see the module doc): each
/// pass makes the current card's invite with the signing device `device`
/// holds, and a device sent there -- the network started again -- runs a
/// pass for the friend code alone at once, which publishes it only when its
/// invite changed.
pub fn spawn_short_code_republisher(
    app: Arc<HubApp>,
    registry: Arc<dyn ShortCodeRegistry>,
    mut device: watch::Receiver<Arc<DeviceKeyBundle>>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut every_code = true;
        let mut device_open = true;
        let mut next_periodic_pass = Instant::now();
        let mut retry_at: Option<Instant> = None;
        let mut retry_codes = Vec::new();
        let mut retry_all = false;
        let mut retry_delay = SHORT_CODE_RETRY_INITIAL;
        loop {
            let periodic = every_code && Instant::now() >= next_periodic_pass;
            if periodic {
                next_periodic_pass = Instant::now() + SHORT_CODE_REPUBLISH_EVERY;
            }
            let only_codes = if every_code && !periodic && !retry_all {
                Some(retry_codes.as_slice())
            } else {
                None
            };
            let pass = if let Some(now_ms) = republish_now_ms() {
                let signer = Arc::clone(&device.borrow_and_update());
                tokio::select! {
                    () = cancel.cancelled() => return,
                    pass = republish_pass(&app, registry.as_ref(), &signer, every_code, only_codes, now_ms) => pass,
                }
            } else {
                tracing::warn!("short codes: the republisher clock is unavailable");
                RepublishPass {
                    retry_all: true,
                    failed_codes: Vec::new(),
                }
            };
            let failed = pass.retry_all || !pass.failed_codes.is_empty();
            if every_code {
                retry_all = pass.retry_all;
                retry_codes = pass.failed_codes;
            } else {
                retry_all |= pass.retry_all;
                for code in pass.failed_codes {
                    if code.kind() == ShortCodeKind::Friend {
                        retry_codes.retain(|pending| pending.kind() != ShortCodeKind::Friend);
                    }
                    if !retry_codes.contains(&code) {
                        retry_codes.push(code);
                    }
                }
            }
            if failed {
                let due = Instant::now() + retry_delay;
                retry_at = Some(if every_code {
                    due
                } else {
                    retry_at.map_or(due, |prior| prior.min(due))
                });
                // Device notifications cannot age another code's backoff.
                // Advance it only after actually retrying the pending codes.
                if every_code {
                    retry_delay = (retry_delay * 2).min(SHORT_CODE_RETRY_MAX);
                }
            } else if every_code {
                retry_at = None;
                retry_delay = SHORT_CODE_RETRY_INITIAL;
            }
            let next_pass =
                retry_at.map_or(next_periodic_pass, |retry| retry.min(next_periodic_pass));
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = tokio::time::sleep_until(next_pass) => every_code = true,
                changed = device.changed(), if device_open => {
                    device_open = changed.is_ok();
                    every_code = false;
                }
            }
        }
    })
}

struct RepublishPass {
    failed_codes: Vec<ShortCode>,
    retry_all: bool,
}

/// One pass of [`spawn_short_code_republisher`]: the friend code follows the
/// current card, made with `device`; then every kept code is published again
/// when `every_code`, else the friend code alone when its invite changed.
async fn republish_pass(
    app: &HubApp,
    registry: &dyn ShortCodeRegistry,
    device: &DeviceKeyBundle,
    every_code: bool,
    only_codes: Option<&[ShortCode]>,
    now_ms: u64,
) -> RepublishPass {
    let codes = app.short_codes();
    let mut pass = RepublishPass {
        failed_codes: Vec::new(),
        retry_all: false,
    };
    let followed = match codes.follow_current_card(device, now_ms) {
        Ok(changed) => changed,
        Err(error) => {
            tracing::warn!(
                ?error,
                "short codes: the friend code did not follow the card"
            );
            match codes.current_friend_code() {
                Ok(Some(code)) => pass.failed_codes.push(code),
                _ => pass.retry_all = true,
            }
            false
        }
    };
    let republished = if every_code {
        codes
            .republish_selected(registry, now_ms, only_codes)
            .await
            .map(|(_, failed_codes)| {
                for code in failed_codes {
                    if !pass.failed_codes.contains(&code) {
                        pass.failed_codes.push(code);
                    }
                }
            })
    } else if followed {
        codes.republish_friend_code(registry).await
    } else {
        Ok(())
    };
    if let Err(error) = republished {
        tracing::warn!(?error, "short codes: republishing failed");
        if every_code {
            pass.retry_all = true;
        } else if let Ok(Some(code)) = codes.current_friend_code() {
            pass.failed_codes.push(code);
        } else {
            pass.retry_all = true;
        }
    }
    pass
}

fn republish_now_ms() -> Option<u64> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    u64::try_from(elapsed.as_millis()).ok()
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeUseError {
    #[error("the code is not 8 or 10 characters of the code alphabet")]
    Malformed,
    #[error("no record stands under this code")]
    NotFound,
    #[error("the code has expired")]
    Expired,
    #[error("the records under this code do not open with it")]
    Unreadable,
    #[error("the ticket is not a valid link or invite")]
    TicketMalformed,
    #[error("the ticket is too large for a short code")]
    TooLarge,
    #[error("this device already shares as many Space codes as it may")]
    TooManyCodes,
    #[error("the short-code registry is unreachable")]
    Unreachable,
    #[error("the kept short codes could not be read or written")]
    Storage,
    #[error("entropy is unavailable")]
    EntropyUnavailable,
}

impl From<ShortCodeError> for ShortCodeUseError {
    fn from(error: ShortCodeError) -> Self {
        match error {
            ShortCodeError::Malformed | ShortCodeError::KindMismatch => Self::Malformed,
            ShortCodeError::TooLarge => Self::TooLarge,
            ShortCodeError::Unreadable => Self::Unreadable,
            ShortCodeError::Expired => Self::Expired,
            ShortCodeError::EntropyUnavailable => Self::EntropyUnavailable,
        }
    }
}

impl From<ShortCodeRegistryError> for ShortCodeUseError {
    fn from(error: ShortCodeRegistryError) -> Self {
        match error {
            ShortCodeRegistryError::TooLarge => Self::TooLarge,
            ShortCodeRegistryError::Corrupt => Self::Unreadable,
            ShortCodeRegistryError::Unreachable => Self::Unreachable,
            ShortCodeRegistryError::Expired => Self::Expired,
        }
    }
}

#[cfg(test)]
#[path = "short_codes_tests.rs"]
mod tests;
