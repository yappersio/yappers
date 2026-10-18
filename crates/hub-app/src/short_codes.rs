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
//! The ticket a long code would carry, in its binary form (the text without
//! its prefix, base64url-decoded): a `hubfriend2:` friend invite for a
//! personal friend code, a `yapinvite1:` invite link or a `yapjoin1:` join
//! link for a Space code. [`ShortCodes::resolve`] turns it back into that
//! text, so the existing flows take it from there; the long forms keep
//! working everywhere. A friend code's ticket also carries the owner's
//! display name, signed with it, which a resolver shows before anything is
//! sent.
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
//! - the permanent friend code, `yapcode1:...`, is shared by QR, link or
//!   copy and lives until it is rotated.
//!
//! Both stand for the same friend invite, which follows the account's
//! HubCard (test round 1, T33): before each pass, and whenever the network
//! starts again, the republisher makes the invite of the current card and
//! keeps the codes standing for it, publishing them at once when it, or the
//! display name, changed. A new mailbox, device or manifest reaches senders
//! without the owner opening their code again, and an old mailbox is not
//! left to its grace. The invite is the card without its device route
//! (`crate::account_friendship::code_invite_of_card`), so the route's
//! renewal every few minutes changes nothing a code stands for.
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
//! This device keeps what it shares in `short-codes.v2` in the data
//! directory, replaced whole and synced on every change: the publisher key,
//! the friend invite with its codes, and at most [`MAX_SPACE_CODES`] Space
//! codes with their ticket and expiry. A Space code lives at most
//! [`SHORT_CODE_MAX_LIFETIME_MS`]. The republisher
//! ([`spawn_short_code_republisher`]) publishes every kept code again every
//! [`SHORT_CODE_REPUBLISH_EVERY`], a friend code only when the registry did
//! not take it within that time, and forgets a Space code once it expires.
//! Failed passes retry after one second, backing off to one minute. A code
//! nobody republishes lapses at the relay. Rotating a friend code keeps only
//! the new one, and revoking a Space code, or cancelling the invite it
//! stands for, stops its republishing. The unbound codes of `short-codes.v1`
//! are not read: they no longer resolve anywhere.
//!
//! ## Threat model
//!
//! See `hub_crypto::short_code`: a short code holds 50 bits, each guess a
//! lookup at a rate-limited relay; every record is ciphertext under a key
//! only the code gives, signed by this device's publisher key, which the
//! code itself binds.

use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use data_encoding::BASE64URL_NOPAD;
use hub_core::{
    friend_invite::{FRIEND_INVITE_PREFIX, FriendInvite},
    ids::{AccountId, RoomId, RoomOperationId},
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy, PERMANENT_CODE_PREFIX, PermanentCode, SHORT_CODE_CHARS,
    SHORT_CODE_LABEL_BYTES, SHORT_CODE_MAX_LIFETIME_MS, SHORT_CODE_MAX_TICKET_BYTES,
    SHORT_CODE_SECRET_BYTES, ShortCode, ShortCodeError, ShortCodePublisher, ShortCodeSecret,
    ShortTicket, ShortTicketKind, generate_code_secret, open_permanent_ticket, open_short_ticket,
    seal_permanent_ticket, seal_short_ticket, short_ticket_chunk_count,
};
use hub_net::short_code_registry::{ShortCodeRegistry, ShortCodeRegistryError};
use tokio::time::Instant;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    AccountFriendControlError, AccountShortCodeError, HubApp,
    account_friendship::code_invite_of_card,
    scoped_invite_link::{SCOPED_INVITE_LINK_PREFIX, ScopedInviteLink},
    scoped_join_link::{SCOPED_JOIN_LINK_PREFIX, ScopedJoinLink},
};

/// The most Space codes this device keeps at once.
pub const MAX_SPACE_CODES: usize = 64;
/// How often every kept code is published again: inside the renewal window
/// ([`FRIEND_CODE_RENEW_BEFORE_MS`]), so a pass always comes to make a short
/// friend code anew before it expires, and seldom enough that many devices
/// behind one IP address stay under the pkarr relay's limit on writes from
/// it (`hub_net::short_code_registry::RELAY_WRITE_REFILL`). The relay keeps a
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
const BOOK_FILE: &str = "short-codes.v2";
/// How long a friend code's records, once published, are taken as held by
/// the registry when the code is asked for: the operator's pkarr relay keeps
/// a record for days, so a code published within the last day is handed out
/// at once instead of being published again.
const FRIEND_CODE_HELD_FOR_MS: u64 = 24 * 60 * 60 * 1_000;
/// The file the held friend codes are noted in, in the data directory.
const HELD_FILE: &str = "short-codes-held.v1";
const HELD_MAGIC: &[u8; 6] = b"hubsh1";
/// The held-codes file: the magic, then for each friend code a flag, the
/// fingerprint and when it was published.
const HELD_BYTES: usize = HELD_MAGIC.len() + 2 * (1 + 32 + 8);
const BOOK_MAGIC: &[u8; 6] = b"hubsc2";
/// A kept short code's bytes: the code, its secret and its expiry.
const KEPT_SHORT_BYTES: usize = SHORT_CODE_CHARS + SHORT_CODE_SECRET_BYTES + 8;
/// The largest kept-codes file: the magic, the publisher, the friend entry
/// and every Space entry at their bounds.
const MAX_BOOK_BYTES: usize = BOOK_MAGIC.len()
    + 1
    + 32
    + (1 + 2 + SHORT_CODE_MAX_TICKET_BYTES + 1 + SHORT_CODE_LABEL_BYTES)
    + (1 + SHORT_CODE_SECRET_BYTES)
    + (1 + KEPT_SHORT_BYTES)
    + 1
    + MAX_SPACE_CODES * (1 + KEPT_SHORT_BYTES + 32 + 1 + 32 + 2 + SHORT_CODE_MAX_TICKET_BYTES);

/// One short code this device shares: the code, the secret it was bound
/// with, and when it expires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeptShort {
    code: ShortCode,
    secret: ShortCodeSecret,
    expires_at_ms: u64,
}

impl KeptShort {
    /// A new code of `publisher`, expiring at `expires_at_ms`.
    fn new(publisher: &ShortCodePublisher, expires_at_ms: u64) -> Result<Self, ShortCodeUseError> {
        let secret = generate_code_secret(&mut OsEntropy)?;
        Ok(Self {
            code: ShortCode::bind(&publisher.public_key(), &secret, expires_at_ms)?,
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

/// The friend invite this device shares and the codes standing for it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FriendCodes {
    /// The invite's binary form.
    ticket: Vec<u8>,
    /// The owner's display name, as the codes' resolvers see it.
    label: Option<String>,
    /// The permanent friend code's secret, if one is shared.
    permanent: Option<ShortCodeSecret>,
    /// The short friend code, if one is shared.
    short: Option<KeptShort>,
}

/// One Space code this device shares.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeptSpaceCode {
    short: KeptShort,
    kind: ShortTicketKind,
    /// The ticket's binary form.
    ticket: Vec<u8>,
    room_id: RoomId,
    /// The invite it stands for; `None` for a join link.
    invite_operation_id: Option<RoomOperationId>,
}

/// Every code this device shares (see the module doc).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ShortCodeBook {
    publisher: Option<ShortCodePublisher>,
    friend: Option<FriendCodes>,
    space: Vec<KeptSpaceCode>,
}

/// One of the two friend codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FriendCodeForm {
    /// The short friend code, `XXXXX-XXXXX`.
    Short,
    /// The permanent friend code, `yapcode1:...`.
    Permanent,
}

impl FriendCodeForm {
    const BOTH: [Self; 2] = [Self::Short, Self::Permanent];

    const fn index(self) -> usize {
        match self {
            Self::Short => 0,
            Self::Permanent => 1,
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
    /// One Space code.
    Space(ShortCode),
}

/// This app's kept codes, read from disk once (see the module doc), and the
/// registry chosen in place of the pkarr relays, if any.
#[derive(Default)]
pub(crate) struct ShortCodeState {
    book: Mutex<Option<ShortCodeBook>>,
    registry: Mutex<Option<Arc<dyn ShortCodeRegistry>>>,
    /// What the registry holds of each friend code, read from disk once.
    held: Mutex<Option<[Option<HeldRecords>; 2]>>,
    /// One publish of each friend code at a time: a second publish of the
    /// same code waits for the first and then finds it held.
    lanes: [tokio::sync::Mutex<()>; 2],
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
                    if friend.short.is_none_or(|short| short.is_due(now_ms)) {
                        friend.short = Some(new_friend_short(publisher, now_ms)?);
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
                    friend.short = Some(new_friend_short(publisher, now_ms)?);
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

    /// A new permanent friend code, with `invite` published under it; the
    /// old one is no longer republished and lapses at the relay.
    pub async fn rotate_permanent_friend_code(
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
                    friend.permanent = Some(generate_code_secret(&mut OsEntropy)?);
                    Ok(())
                },
            )
            .await?;
        permanent_code(&publisher, &friend).ok_or(ShortCodeUseError::Storage)
    }

    /// The kept short friend code, if any is live at `now_ms`.
    pub fn current_friend_code(&self, now_ms: u64) -> Result<Option<ShortCode>, ShortCodeUseError> {
        let book = self.book()?;
        Ok(book
            .as_ref()
            .and_then(|book| book.friend.as_ref())
            .and_then(|friend| friend.short)
            .filter(|short| short.is_live(now_ms))
            .map(|short| short.code))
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
        let text = invite
            .encode()
            .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        let label = self.local_label(invite.card().unsigned.account_id);
        let publisher = self.publisher()?;
        let kept = self.book()?.as_ref().and_then(|book| book.friend.clone());
        let mut friend = kept.unwrap_or(FriendCodes {
            ticket: Vec::new(),
            label: None,
            permanent: None,
            short: None,
        });
        if !same_invite_but_route(&friend.ticket, &ticket) {
            friend.ticket = ticket;
        }
        friend.label = label;
        change(&mut friend, &publisher)?;
        let work_bits = self
            .app
            .friend_request_work_to_publish(invite.card().unsigned.account_id);
        let published = self
            .publish_friend_form(
                registry,
                form,
                &publisher,
                &friend,
                work_bits,
                now_ms,
                FRIEND_CODE_HELD_FOR_MS,
            )
            .await?;
        if published {
            self.app
                .note_friend_request_work_published(work_bits, now_ms);
        }
        let kept = friend.clone();
        self.update(|book| book.friend = Some(kept))?;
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
        let Some(prepared) = self
            .app
            .prepared_local_hub_card(now_ms)
            .map_err(AccountFriendControlError::from)?
        else {
            return Ok(false);
        };
        let card = prepared.card();
        if card.unsigned.signer_device_id != device.device_id()
            || card.unsigned.signer_device_generation != device.generation()
            || card.unsigned.signer_public_key != device.signing_key().public_key()
        {
            return Ok(false);
        }
        let text = code_invite_of_card(card, device)?
            .encode()
            .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        let label = self.local_label(card.unsigned.account_id);
        let publisher = self.publisher()?;
        let short = new_friend_short(&publisher, now_ms)?;
        let mut made = false;
        self.update(|book| {
            if book.friend.is_none() {
                book.friend = Some(FriendCodes {
                    ticket,
                    label,
                    permanent: None,
                    short: Some(short),
                });
                made = true;
            }
        })?;
        Ok(made)
    }

    /// Publishes the `form` code of `friend`, sealed by `publisher` with
    /// `work_bits` asked of a stranger's request, unless the registry took
    /// the same records within the last `held_for_ms` (`0`: always);
    /// `false` when there was nothing to publish. One publish of each code
    /// runs at a time, so one that waited for another finds it held.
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
    ) -> Result<bool, ShortCodeUseError> {
        let Some(fingerprint) = friend_fingerprint(form, publisher, friend, work_bits) else {
            return Ok(false);
        };
        let _lane = self.app.short_code_state().lanes[form.index()].lock().await;
        let held = self.held()[form.index()];
        if held.is_some_and(|held| {
            held.fingerprint == fingerprint
                && now_ms.saturating_sub(held.published_at_ms) < held_for_ms
        }) {
            return Ok(false);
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
                let Some(short) = friend.short.filter(|short| short.is_live(now_ms)) else {
                    return Ok(false);
                };
                let ticket = ShortTicket {
                    expires_at_ms: Some(short.expires_at_ms),
                    ..ticket
                };
                let chunks = seal_short_ticket(
                    &short.code,
                    &short.secret,
                    publisher,
                    &ticket,
                    &mut OsEntropy,
                )?;
                publish_chunks(registry, |index| short.code.record_seed(index), &chunks).await?;
            }
            FriendCodeForm::Permanent => {
                let Some(code) = permanent_code(publisher, friend) else {
                    return Ok(false);
                };
                let chunks = seal_permanent_ticket(&code, publisher, &ticket, &mut OsEntropy)?;
                publish_chunks(registry, |index| code.record_seed(index), &chunks).await?;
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
    fn held(&self) -> [Option<HeldRecords>; 2] {
        let mut held = self
            .app
            .short_code_state()
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *held.get_or_insert_with(|| read_held(&self.app.data_dir().join(HELD_FILE)))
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
        let entries = held.get_or_insert_with(|| read_held(&self.app.data_dir().join(HELD_FILE)));
        entries[form.index()] = Some(records);
        if write_held(&self.app.data_dir().join(HELD_FILE), entries).is_err() {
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
    fn local_label(&self, account_id: AccountId) -> Option<String> {
        let profile = self
            .app
            .current_account_view(account_id)
            .ok()?
            .snapshot
            .id_body
            .profile?;
        let name = profile.display_name.as_str();
        (!name.is_empty()
            && name.len() <= SHORT_CODE_LABEL_BYTES
            && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
    }

    /// A new Space code standing for `link_text`, a `yapinvite1:` invite
    /// link or a `yapjoin1:` join link, published and kept until
    /// `expires_at_ms`, or [`SHORT_CODE_MAX_LIFETIME_MS`] from `now_ms` if
    /// sooner. Refused [`ShortCodeUseError::TooManyCodes`] once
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
        let expires_at_ms = expires_at_ms.min(now_ms.saturating_add(SHORT_CODE_MAX_LIFETIME_MS));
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
                .filter(|kept| kept.short.is_live(now_ms))
                .count()
        });
        if live >= MAX_SPACE_CODES {
            return Err(ShortCodeUseError::TooManyCodes);
        }
        let ticket = ticket_binary(kind, link_text)?;
        let publisher = self.publisher()?;
        let kept = KeptSpaceCode {
            short: KeptShort::new(&publisher, expires_at_ms)?,
            kind,
            ticket,
            room_id,
            invite_operation_id,
        };
        publish_space(registry, &publisher, &kept).await?;
        let shared = space_short_code(&kept);
        self.update(|book| {
            book.space.retain(|held| held.short.is_live(now_ms));
            book.space.push(kept);
        })?;
        Ok(shared)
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
                    .filter(|kept| kept.room_id == room_id && kept.short.is_live(now_ms))
                    .map(space_short_code)
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Stops republishing the Space code `code`; returns whether it was
    /// kept. It lapses at the relay.
    pub fn revoke_space_code(&self, code: &ShortCode) -> Result<bool, ShortCodeUseError> {
        self.forget_space_codes(|kept| kept.short.code == *code)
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
            kept.room_id == room_id && kept.invite_operation_id == Some(invite_operation_id)
        })
    }

    fn forget_space_codes(
        &self,
        matches: impl Fn(&KeptSpaceCode) -> bool,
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
        let kept_text = ticket_text(ShortTicketKind::FriendInvite, &kept.ticket);
        let kept_account = FriendInvite::parse(&kept_text)
            .ok()
            .map(|invite| invite.card().unsigned.account_id);
        if kept_account != Some(card.unsigned.account_id)
            || card.unsigned.signer_device_id != device.device_id()
            || card.unsigned.signer_device_generation != device.generation()
            || card.unsigned.signer_public_key != device.signing_key().public_key()
        {
            return Ok(false);
        }
        let text = code_invite_of_card(card, device)?
            .encode()
            .map_err(|_| ShortCodeUseError::TicketMalformed)?;
        let ticket = ticket_binary(ShortTicketKind::FriendInvite, &text)?;
        let label = self.local_label(card.unsigned.account_id);
        let ticket = if same_invite_but_route(&kept.ticket, &ticket) {
            kept.ticket.clone()
        } else {
            ticket
        };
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
        let opened = if input.starts_with(PERMANENT_CODE_PREFIX) {
            let code = PermanentCode::parse(input)?;
            let chunks = fetch_chunks(registry, |index| code.record_seed(index)).await?;
            open_permanent_ticket(&code, &chunks, now_ms)?
        } else {
            let code = ShortCode::parse(input)?;
            let chunks = fetch_chunks(registry, |index| code.record_seed(index)).await?;
            open_short_ticket(&code, &chunks, now_ms)?
        };
        let text = ticket_text(opened.kind, &opened.ticket);
        match opened.kind {
            ShortTicketKind::FriendInvite => FriendInvite::parse(&text)
                .map(|invite| ResolvedShortCode::FriendInvite {
                    invite,
                    display_name: opened.label,
                    request_work_bits: opened.friend_request_work_bits,
                })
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
        let mut renewal = Ok(());
        self.update(|book| {
            let before = book.space.len();
            book.space.retain(|kept| kept.short.is_live(now_ms));
            report.expired = before - book.space.len();
            if !selected(KeptKey::Friend) {
                return;
            }
            if let (Some(publisher), Some(friend)) = (&book.publisher, &mut book.friend)
                && friend.short.is_some_and(|short| short.is_due(now_ms))
            {
                match new_friend_short(publisher, now_ms) {
                    Ok(short) => {
                        friend.short = Some(short);
                        report.renewed_friend_code = true;
                    }
                    Err(error) => renewal = Err(error),
                }
            }
        })?;
        renewal?;
        let (publisher, friend, space) = {
            let book = self.book()?;
            let Some(book) = book.as_ref() else {
                return Ok((report, failed_keys));
            };
            let Some(publisher) = book.publisher.clone() else {
                return Ok((report, failed_keys));
            };
            let friend = book.friend.clone().filter(|_| selected(KeptKey::Friend));
            let space: Vec<KeptSpaceCode> = book
                .space
                .iter()
                .filter(|kept| selected(KeptKey::Space(kept.short.code)))
                .cloned()
                .collect();
            (publisher, friend, space)
        };
        if let Some(friend) = &friend {
            let work_bits = friend_account(friend).map_or(0, |account| {
                self.app.friend_request_work_to_publish(account)
            });
            let mut failed = false;
            // The short code first: it is the one Home shows.
            for form in FriendCodeForm::BOTH {
                let published = self
                    .publish_friend_form(
                        registry,
                        form,
                        &publisher,
                        friend,
                        work_bits,
                        now_ms,
                        held_for_ms,
                    )
                    .await;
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
            } else {
                self.app
                    .note_friend_request_work_published(work_bits, now_ms);
            }
        }
        for kept in &space {
            match publish_space(registry, &publisher, kept).await {
                Ok(()) => report.published += 1,
                Err(error) => {
                    tracing::warn!(kind = ?kept.kind, ?error, "short codes: a republish failed");
                    report.failed += 1;
                    failed_keys.push(KeptKey::Space(kept.short.code));
                }
            }
        }
        Ok((report, failed_keys))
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

/// A new short friend code of `publisher`, living
/// [`FRIEND_CODE_LIFETIME_MS`] from `now_ms`.
fn new_friend_short(
    publisher: &ShortCodePublisher,
    now_ms: u64,
) -> Result<KeptShort, ShortCodeUseError> {
    KeptShort::new(publisher, now_ms.saturating_add(FRIEND_CODE_LIFETIME_MS))
}

fn permanent_code(publisher: &ShortCodePublisher, friend: &FriendCodes) -> Option<PermanentCode> {
    Some(PermanentCode::new(
        publisher.public_key(),
        friend.permanent?,
    ))
}

/// The chunks the records `seed_of` names carry, record 0's first.
async fn fetch_chunks(
    registry: &dyn ShortCodeRegistry,
    seed_of: impl Fn(u8) -> Zeroizing<[u8; 32]>,
) -> Result<Vec<Vec<u8>>, ShortCodeUseError> {
    let first = registry
        .resolve(&seed_of(0))
        .await?
        .ok_or(ShortCodeUseError::NotFound)?;
    let total = short_ticket_chunk_count(&first)?;
    let mut chunks = Vec::with_capacity(total);
    chunks.push(first);
    for index in 1..total {
        let index = u8::try_from(index).map_err(|_| ShortCodeUseError::Unreadable)?;
        let chunk = registry
            .resolve(&seed_of(index))
            .await?
            .ok_or(ShortCodeUseError::NotFound)?;
        chunks.push(chunk);
    }
    Ok(chunks)
}

/// Publishes `chunks` as the records `seed_of` names.
async fn publish_chunks(
    registry: &dyn ShortCodeRegistry,
    seed_of: impl Fn(u8) -> Zeroizing<[u8; 32]>,
    chunks: &[Vec<u8>],
) -> Result<(), ShortCodeUseError> {
    for (index, chunk) in chunks.iter().enumerate() {
        let index = u8::try_from(index).map_err(|_| ShortCodeUseError::TooLarge)?;
        let published = registry.publish(&seed_of(index), chunk).await?;
        if !published.failed_relays.is_empty() {
            tracing::warn!(
                relays = ?published.failed_relays,
                "short codes: a relay did not take a record"
            );
        }
    }
    Ok(())
}

/// The account whose friend invite `friend` stands for.
fn friend_account(friend: &FriendCodes) -> Option<AccountId> {
    FriendInvite::parse(&ticket_text(ShortTicketKind::FriendInvite, &friend.ticket))
        .ok()
        .map(|invite| invite.card().unsigned.account_id)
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
            let short = friend.short?;
            hasher.update(b"short");
            hasher.update(short.code.as_str().as_bytes());
            hasher.update(&short.expires_at_ms.to_be_bytes());
        }
        FriendCodeForm::Permanent => {
            hasher.update(b"permanent");
            hasher.update(permanent_code(publisher, friend)?.encode().as_bytes());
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

/// Whether the friend invites in the tickets `kept` and `fresh` differ in
/// their card's device route alone (see `ShortCodes::share_friend`).
fn same_invite_but_route(kept: &[u8], fresh: &[u8]) -> bool {
    let card = |ticket: &[u8]| {
        FriendInvite::parse(&ticket_text(ShortTicketKind::FriendInvite, ticket))
            .ok()
            .map(|invite| hub_core::hub_card::HubCardUnsigned {
                route: None,
                ..invite.card().unsigned.clone()
            })
    };
    match (card(kept), card(fresh)) {
        (Some(kept), Some(fresh)) => kept == fresh,
        _ => false,
    }
}

/// The held friend codes noted at `path`; none when it is missing or
/// unreadable, which only costs a publish.
fn read_held(path: &std::path::Path) -> [Option<HeldRecords>; 2] {
    let Ok(bytes) = std::fs::read(path) else {
        return [None, None];
    };
    if bytes.len() != HELD_BYTES || !bytes.starts_with(HELD_MAGIC) {
        return [None, None];
    }
    let mut held = [None, None];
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
    held: &[Option<HeldRecords>; 2],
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
    let directory = path.parent().ok_or(ShortCodeUseError::Storage)?;
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| ShortCodeUseError::Storage)?;
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| ShortCodeUseError::Storage)?;
    file.persist(path).map_err(|_| ShortCodeUseError::Storage)?;
    Ok(())
}

/// Publishes the Space code `kept`, sealed afresh by `publisher`.
async fn publish_space(
    registry: &dyn ShortCodeRegistry,
    publisher: &ShortCodePublisher,
    kept: &KeptSpaceCode,
) -> Result<(), ShortCodeUseError> {
    let short = kept.short;
    let ticket = ShortTicket {
        kind: kept.kind,
        ticket: &kept.ticket,
        label: None,
        expires_at_ms: Some(short.expires_at_ms),
        friend_request_work_bits: 0,
    };
    let chunks = seal_short_ticket(
        &short.code,
        &short.secret,
        publisher,
        &ticket,
        &mut OsEntropy,
    )?;
    publish_chunks(registry, |index| short.code.record_seed(index), &chunks).await
}

const fn space_short_code(kept: &KeptSpaceCode) -> SpaceShortCode {
    SpaceShortCode {
        code: kept.short.code,
        room_id: kept.room_id,
        invite_operation_id: kept.invite_operation_id,
        expires_at_ms: kept.short.expires_at_ms,
    }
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
        Ok(bytes) => Zeroizing::new(bytes),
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

const fn kind_code(kind: ShortTicketKind) -> u8 {
    match kind {
        ShortTicketKind::FriendInvite => 1,
        ShortTicketKind::SpaceInvite => 2,
        ShortTicketKind::SpaceJoin => 3,
    }
}

fn encode_short(bytes: &mut Vec<u8>, short: &KeptShort) {
    bytes.extend_from_slice(short.code.as_str().as_bytes());
    bytes.extend_from_slice(&short.secret);
    bytes.extend_from_slice(&short.expires_at_ms.to_be_bytes());
}

fn encode_ticket(bytes: &mut Vec<u8>, ticket: &[u8]) {
    bytes.extend_from_slice(&u16::try_from(ticket.len()).unwrap_or(0).to_be_bytes());
    bytes.extend_from_slice(ticket);
}

/// The kept-codes file: the magic; the publisher's seed, if any; the friend
/// entry, if any -- its ticket, label, permanent secret and short code; and
/// the Space entries, each its kind, short code, Space, invite and ticket.
fn encode_book(book: &ShortCodeBook) -> Zeroizing<Vec<u8>> {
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
        encode_short(&mut bytes, &kept.short);
        bytes.extend_from_slice(kept.room_id.as_bytes());
        match kept.invite_operation_id {
            Some(operation_id) => {
                bytes.push(1);
                bytes.extend_from_slice(operation_id.as_bytes());
            }
            None => bytes.push(0),
        }
        encode_ticket(&mut bytes, &kept.ticket);
    }
    bytes
}

fn decode_book(bytes: &[u8]) -> Option<ShortCodeBook> {
    if bytes.len() > MAX_BOOK_BYTES {
        return None;
    }
    let mut reader = Reader(bytes.strip_prefix(BOOK_MAGIC.as_slice())?);
    let mut book = ShortCodeBook::default();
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
        let short = if reader.flag()? {
            Some(reader.short()?)
        } else {
            None
        };
        book.friend = Some(FriendCodes {
            ticket,
            label: Some(label.to_owned()).filter(|label| !label.is_empty()),
            permanent,
            short,
        });
    }
    let count = usize::from(reader.byte()?);
    if count > MAX_SPACE_CODES {
        return None;
    }
    for _ in 0..count {
        let kind = match reader.byte()? {
            2 => ShortTicketKind::SpaceInvite,
            3 => ShortTicketKind::SpaceJoin,
            _ => return None,
        };
        let short = reader.short()?;
        let room_id = RoomId::from_bytes(reader.array::<32>()?);
        let invite_operation_id = if reader.flag()? {
            Some(RoomOperationId::from_bytes(reader.array::<32>()?))
        } else {
            None
        };
        let ticket = reader.ticket()?;
        book.space.push(KeptSpaceCode {
            short,
            kind,
            ticket,
            room_id,
            invite_operation_id,
        });
    }
    let has_codes = book.friend.is_some() || !book.space.is_empty();
    (reader.0.is_empty() && (book.publisher.is_some() || !has_codes)).then_some(book)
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

/// Republishes every kept code of `app` through `registry` every
/// [`SHORT_CODE_REPUBLISH_EVERY`], at once first, until `cancel` fires, the
/// friend codes following the account's HubCard (see the module doc): each
/// pass makes the current card's invite with the signing device `device`
/// holds, and a device sent there -- the network started again -- runs a
/// pass for the friend codes alone at once, which publishes them only when
/// their invite changed. So does a check of the work asked of strangers, as
/// requests arrive and, while work is asked, as the account's projection
/// changes, which publishes them only when the level changed.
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
        let mut retry_keys = Vec::new();
        let mut retry_all = false;
        let mut retry_delay = SHORT_CODE_RETRY_INITIAL;
        let mut retries = 0_u32;
        let mut invalidations = app.subscribe_state_invalidations();
        let mut invalidations_open = true;
        loop {
            let periodic = every_code && Instant::now() >= next_periodic_pass;
            if periodic {
                next_periodic_pass = Instant::now() + SHORT_CODE_REPUBLISH_EVERY;
                retries = 0;
                retry_delay = SHORT_CODE_RETRY_INITIAL;
            }
            let only = if every_code && !periodic && !retry_all {
                Some(retry_keys.as_slice())
            } else {
                None
            };
            let pass = if let Some(now_ms) = republish_now_ms() {
                let signer = Arc::clone(&device.borrow_and_update());
                tokio::select! {
                    () = cancel.cancelled() => return,
                    pass = republish_pass(&app, registry.as_ref(), &signer, every_code, only, now_ms) => pass,
                }
            } else {
                tracing::warn!("short codes: the republisher clock is unavailable");
                RepublishPass {
                    retry_all: true,
                    failed_keys: Vec::new(),
                }
            };
            let failed = pass.retry_all || !pass.failed_keys.is_empty();
            if every_code {
                retry_all = pass.retry_all;
                retry_keys = pass.failed_keys;
            } else {
                retry_all |= pass.retry_all;
                for key in pass.failed_keys {
                    if !retry_keys.contains(&key) {
                        retry_keys.push(key);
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
                    retries += 1;
                    if retries > SHORT_CODE_RETRIES {
                        retry_at = None;
                    }
                }
            } else if every_code {
                retry_at = None;
                retry_delay = SHORT_CODE_RETRY_INITIAL;
                retries = 0;
            }
            let next_pass =
                retry_at.map_or(next_periodic_pass, |retry| retry.min(next_periodic_pass));
            every_code = loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return,
                    () = tokio::time::sleep_until(next_pass) => break true,
                    changed = device.changed(), if device_open => {
                        device_open = changed.is_ok();
                        break false;
                    }
                    () = app.friend_request_window_changed() => break false,
                    // #10: an answered request frees the window, so the level may fall; with no
                    // work asked, only a request (signalled above) can change it.
                    received = invalidations.recv(),
                    if invalidations_open && app.published_friend_request_work_bits() > 0 => {
                        match received {
                            Ok(invalidation)
                                if !invalidation
                                    .scopes
                                    .as_ref()
                                    .contains(&crate::StateInvalidationScope::AccountProjection) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                invalidations_open = false;
                            }
                            _ => break false,
                        }
                    }
                }
            };
        }
    })
}

struct RepublishPass {
    failed_keys: Vec<KeptKey>,
    retry_all: bool,
}

/// One pass of [`spawn_short_code_republisher`]: the friend codes follow the
/// current card, made with `device`; then every kept code (or those in
/// `only`) is published again when `every_code`, else the friend codes
/// alone when their invite or the work they ask changed.
async fn republish_pass(
    app: &Arc<HubApp>,
    registry: &dyn ShortCodeRegistry,
    device: &DeviceKeyBundle,
    every_code: bool,
    only: Option<&[KeptKey]>,
    now_ms: u64,
) -> RepublishPass {
    let codes = app.short_codes();
    let mut pass = RepublishPass {
        failed_keys: Vec::new(),
        retry_all: false,
    };
    // A pass of every code readies the short friend code before anyone asks
    // for it; the pass then publishes it first.
    if every_code && let Err(error) = codes.make_friend_code(device, now_ms) {
        tracing::warn!(?error, "short codes: no friend code could be made ahead");
    }
    let followed = match codes.follow_current_card(device, now_ms) {
        Ok(changed) => changed,
        Err(error) => {
            tracing::warn!(
                ?error,
                "short codes: the friend codes did not follow the card"
            );
            match codes.has_friend_codes() {
                Ok(true) => pass.failed_keys.push(KeptKey::Friend),
                _ => pass.retry_all = true,
            }
            false
        }
    };
    let work_changed = !every_code && matches!(codes.friend_work_changed(), Ok(true));
    let held_for_ms = u64::try_from(SHORT_CODE_REPUBLISH_EVERY.as_millis()).unwrap_or(u64::MAX);
    let republished = if every_code {
        codes
            .republish_selected(registry, now_ms, only, held_for_ms)
            .await
    } else if followed || work_changed {
        codes
            .republish_selected(
                registry,
                now_ms,
                Some([KeptKey::Friend].as_slice()),
                held_for_ms,
            )
            .await
    } else {
        Ok((ShortCodeRepublishReport::default(), Vec::new()))
    };
    match republished {
        Ok((_, failed_keys)) => {
            for key in failed_keys {
                if !pass.failed_keys.contains(&key) {
                    pass.failed_keys.push(key);
                }
            }
        }
        Err(error) => {
            tracing::warn!(?error, "short codes: republishing failed");
            if every_code || !matches!(codes.has_friend_codes(), Ok(true)) {
                pass.retry_all = true;
            } else if !pass.failed_keys.contains(&KeptKey::Friend) {
                pass.failed_keys.push(KeptKey::Friend);
            }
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
    #[error("the code is neither a short code nor a permanent code")]
    Malformed,
    #[error("no record stands under this code")]
    NotFound,
    #[error("the code has expired")]
    Expired,
    #[error("the records under this code do not open with it")]
    Unreadable,
    #[error("the records under this code were not published by its owner")]
    Unbound,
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
    #[error("a short code's binding could not be computed")]
    BindingUnavailable,
}

impl From<ShortCodeError> for ShortCodeUseError {
    fn from(error: ShortCodeError) -> Self {
        match error {
            ShortCodeError::Malformed => Self::Malformed,
            ShortCodeError::TooLarge => Self::TooLarge,
            ShortCodeError::Unreadable => Self::Unreadable,
            ShortCodeError::Unbound => Self::Unbound,
            ShortCodeError::Expired => Self::Expired,
            ShortCodeError::EntropyUnavailable => Self::EntropyUnavailable,
            ShortCodeError::BindingUnavailable => Self::BindingUnavailable,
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
