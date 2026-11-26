//! The lifecycle of the lookup codes this device shares (see the parent
//! module doc and `hub_crypto::short_code`, "Replay, retirement and who may
//! write a code's records"):
//! - a code that leaves the book -- a rotated permanent friend code, a revoked
//!   or forgotten Space code, one the republisher prunes -- is queued, in the
//!   book itself so the queue survives a restart, for its retirement: a ticket
//!   only this device can sign, written over its record 0
//!   ([`ShortCodes::retire_pending`]). One whose write fails waits for the next
//!   republish pass; once its code's last ticket must have expired
//!   ([`LOOKUP_TICKET_LIFETIME_MS`] and the clock tolerance after it was
//!   queued) it is dropped. A queue without a publisher yet waits for one;
//! - the forgotten Space codes are logged, so a create whose publish raced a
//!   revoke does not keep the code it was told to drop;
//! - a lookup ticket is resealed only once less than [`LOOKUP_RENEW_LEFT_MS`]
//!   of it is left; until then a pass reads the code back and reseals it only
//!   when the registry no longer answers it with the very ticket this device
//!   sealed last (its signed expiry and its content).
//!
//! Accepted residual risks (security review round 2):
//! - N5: a holder who keeps overwriting a code at a relay that keeps the
//!   newest packet makes each pass, and each of its fast retries, read the code
//!   back and write it again: about eleven writes per attacked code per
//!   republish period on this device's shared write line. It needs the code,
//!   and rotating or revoking it ends it.
//! - N8: a retirement tells code holders the publisher key and the secret
//!   (both in every ticket already) and when the code was retired; to anyone
//!   else the record only shrinks to one small chunk at the time the new code
//!   is first written.

use std::collections::{HashMap, VecDeque};

use hub_crypto::{LOOKUP_TICKET_CLOCK_TOLERANCE_MS, OpenedShortTicket, seal_retirement};
use hub_net::short_code_registry::{ShortCodeLookupError, ShortCodeRegistryError};

use super::*;

/// A lookup ticket is resealed once less than this is left of it.
pub(super) const LOOKUP_RENEW_LEFT_MS: u64 = 5 * 24 * 60 * 60 * 1_000;
/// How long after a publish the permanent friend code stands as held: until
/// [`LOOKUP_RENEW_LEFT_MS`] is left of its ticket.
pub(super) const PERMANENT_HELD_FOR_MS: u64 = LOOKUP_TICKET_LIFETIME_MS - LOOKUP_RENEW_LEFT_MS;
/// The most retirements the book keeps waiting; past it the oldest go, their
/// codes' last tickets expiring as they would.
pub(super) const MAX_PENDING_RETIREMENTS: usize = 1_024;
/// How many forgotten Space codes the log keeps for creates in flight.
const FORGET_LOG_LEN: usize = 256;

/// A code that left the book, its retirement still to be written until
/// `until_ms` (network-adjusted), past which its last ticket has expired.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Retirement {
    pub(super) code: PermanentCode,
    pub(super) secret: ShortCodeSecret,
    pub(super) subject: CodeSubject,
    pub(super) until_ms: u64,
}

impl std::fmt::Debug for Retirement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Retirement")
            .field("until_ms", &self.until_ms)
            .finish_non_exhaustive()
    }
}

impl Retirement {
    /// The retirement of the code `secret` makes with `publisher` for `subject`, whose
    /// last ticket expires by `last_expiry` (network-adjusted).
    pub(super) fn new(
        publisher: &ShortCodePublisher,
        secret: ShortCodeSecret,
        subject: CodeSubject,
        last_expiry: u64,
    ) -> Self {
        Self {
            code: PermanentCode::bind(&publisher.public_key(), &secret, subject),
            secret,
            subject,
            until_ms: last_expiry.saturating_add(LOOKUP_TICKET_CLOCK_TOLERANCE_MS),
        }
    }

    /// The retirement of the Space code `kept`, whose last ticket expires by
    /// `last_expiry`.
    pub(super) const fn of_space(kept: &KeptSpaceCode, last_expiry: u64) -> Self {
        Self {
            code: kept.code,
            secret: kept.secret,
            subject: CodeSubject::Room(kept.room_id),
            until_ms: last_expiry.saturating_add(LOOKUP_TICKET_CLOCK_TOLERANCE_MS),
        }
    }
}

/// Queues `retirements` in `book`, once each (see the module doc).
pub(super) fn queue_retirements(
    book: &mut ShortCodeBook,
    retirements: impl IntoIterator<Item = Retirement>,
) {
    for retirement in retirements {
        if !book
            .retirements
            .iter()
            .any(|held| held.code == retirement.code)
        {
            book.retirements.push(retirement);
        }
    }
    let excess = book
        .retirements
        .len()
        .saturating_sub(MAX_PENDING_RETIREMENTS);
    book.retirements.drain(..excess);
}

/// See the module doc.
#[derive(Default)]
pub(super) struct Lifecycle {
    forgets: Mutex<ForgetLog>,
    /// The expiry of the ticket last sealed for each Space code.
    space_tickets: Mutex<HashMap<PermanentCode, u64>>,
    /// The permanent friend code and the expiry of its ticket sealed last.
    friend_ticket: Mutex<Option<(PermanentCode, u64)>>,
}

#[derive(Default)]
struct ForgetLog {
    seq: u64,
    entries: VecDeque<(u64, RoomId, RoomOperationId)>,
}

impl Lifecycle {
    /// Where the forget log stands now: what a create compares with once it
    /// published.
    pub(super) fn forget_seq(&self) -> u64 {
        self.forgets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seq
    }

    /// Logs that the codes of the invite or join link `operation_id` of
    /// `room_id` were forgotten.
    pub(super) fn note_forgotten(&self, room_id: RoomId, operation_id: RoomOperationId) {
        let mut log = self.forgets.lock().unwrap_or_else(PoisonError::into_inner);
        log.seq += 1;
        let seq = log.seq;
        log.entries.push_back((seq, room_id, operation_id));
        while log.entries.len() > FORGET_LOG_LEN {
            log.entries.pop_front();
        }
    }

    /// Whether the codes of `operation_id` of `room_id` were forgotten after
    /// the log stood at `seq`.
    pub(super) fn forgotten_since(
        &self,
        seq: u64,
        room_id: RoomId,
        operation_id: RoomOperationId,
    ) -> bool {
        let log = self.forgets.lock().unwrap_or_else(PoisonError::into_inner);
        // A log that dropped entries past `seq` cannot tell: count it forgotten.
        log.entries
            .front()
            .is_some_and(|(first, _, _)| *first > seq + 1)
            || log.entries.iter().any(|(at, room, operation)| {
                *at > seq && *room == room_id && *operation == operation_id
            })
    }

    pub(super) fn sealed(&self, code: &PermanentCode) -> Option<u64> {
        self.space_tickets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(code)
            .copied()
    }

    pub(super) fn note_sealed(&self, code: PermanentCode, expires_at_ms: u64) {
        self.space_tickets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(code, expires_at_ms);
    }

    pub(super) fn drop_sealed(&self, code: &PermanentCode) {
        self.space_tickets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(code);
    }

    /// The expiry of the permanent friend code `code`'s ticket sealed last,
    /// if this run sealed one.
    pub(super) fn friend_sealed(&self, code: &PermanentCode) -> Option<u64> {
        self.friend_ticket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .filter(|(sealed, _)| sealed == code)
            .map(|(_, expiry)| expiry)
    }

    pub(super) fn note_friend_sealed(&self, code: PermanentCode, expires_at_ms: u64) {
        *self
            .friend_ticket
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((code, expires_at_ms));
    }
}

/// When a Space code's ticket sealed as of `ticket_now` expires. Not capped
/// at the code's own expiry: the Space's admission enforces the link's, and
/// the code ends by retirement when it expires (security review N3), so a
/// later seal always signs a later expiry.
pub(super) const fn space_ticket_expiry(ticket_now: u64) -> u64 {
    ticket_now.saturating_add(LOOKUP_TICKET_LIFETIME_MS)
}

/// Writes `retirement`, signed by `publisher` as of `ticket_now`, over its
/// code's record 0.
pub(super) async fn publish_retirement(
    registry: &dyn ShortCodeRegistry,
    publisher: &ShortCodePublisher,
    retirement: &Retirement,
    ticket_now: u64,
) -> Result<(), ShortCodeUseError> {
    let chunks = seal_retirement(
        &retirement.code,
        &retirement.secret,
        publisher,
        retirement.subject,
        ticket_now,
        &mut OsEntropy,
    )?;
    publish_chunks(
        registry,
        |index| retirement.code.record_seed(index),
        &chunks,
    )
    .await
}

impl ShortCodes<'_> {
    /// The network-adjusted time a lookup ticket is sealed and opened by.
    /// Takes the raw local time only: an already-adjusted time reads to the
    /// message clock as a wall-clock step, which voids its agreed offset.
    pub(super) fn ticket_now(&self, now_ms: u64) -> u64 {
        self.app.message_clock().now_ms(now_ms)
    }

    /// Writes the retirement of every code that left the book and waits for
    /// one, as of `now_ms` (see the module doc); returns how many were
    /// written. One whose write fails waits for the next call; without a
    /// publisher yet, all wait.
    pub async fn retire_pending(
        &self,
        registry: &dyn ShortCodeRegistry,
        now_ms: u64,
    ) -> Result<usize, ShortCodeUseError> {
        let ticket_now = self.ticket_now(now_ms);
        let (publisher, pending) = {
            let book = self.book()?;
            let Some(book) = book.as_ref() else {
                return Ok(0);
            };
            (book.publisher.clone(), book.retirements.clone())
        };
        let Some(publisher) = publisher else {
            return Ok(0);
        };
        let mut done = Vec::new();
        let mut written = 0;
        for retirement in pending {
            if retirement.until_ms <= ticket_now {
                done.push(retirement.code);
                continue;
            }
            match publish_retirement(registry, &publisher, &retirement, ticket_now).await {
                Ok(()) => {
                    written += 1;
                    done.push(retirement.code);
                }
                Err(error) => tracing::warn!(
                    ?error,
                    "short codes: a retired code's record was not written"
                ),
            }
        }
        if !done.is_empty() {
            self.update(|book| {
                book.retirements
                    .retain(|retirement| !done.contains(&retirement.code));
            })?;
        }
        Ok(written)
    }

    /// Whether the registry still answers `code` with the ticket this device
    /// sealed last, as `expected` tells it: what a held code is read back by.
    /// An unreachable registry counts as answering, so a pass without the
    /// network rewrites nothing.
    pub(super) async fn reads_back(
        &self,
        registry: &dyn ShortCodeRegistry,
        code: &PermanentCode,
        now_ms: u64,
        expected: impl Fn(&OpenedShortTicket) -> bool,
    ) -> bool {
        match registry
            .resolve_ticket(ShortCodeLookup::Permanent(code), self.ticket_now(now_ms))
            .await
        {
            Ok(opened) => expected(&opened),
            Err(ShortCodeLookupError::Registry(ShortCodeRegistryError::Unreachable)) => true,
            Err(_) => false,
        }
    }

    /// Publishes the Space code `kept` as of `now_ms`, unless `may_skip` and
    /// its last ticket still has more than [`LOOKUP_RENEW_LEFT_MS`] left and
    /// reads back as that very ticket; `true` when it was published.
    pub(super) async fn refresh_space(
        &self,
        registry: &dyn ShortCodeRegistry,
        publisher: &ShortCodePublisher,
        kept: &KeptSpaceCode,
        now_ms: u64,
        may_skip: bool,
    ) -> Result<bool, ShortCodeUseError> {
        let lifecycle = &self.app.short_code_state().lifecycle;
        let ticket_now = self.ticket_now(now_ms);
        let sealed = lifecycle
            .sealed(&kept.code)
            .filter(|sealed| sealed.saturating_sub(ticket_now) > LOOKUP_RENEW_LEFT_MS);
        if may_skip
            && let Some(sealed) = sealed
            && self
                .reads_back(registry, &kept.code, now_ms, |opened| {
                    opened.kind == kept.kind
                        && opened.expires_at_ms == Some(sealed)
                        && opened.ticket == kept.ticket
                })
                .await
        {
            return Ok(false);
        }
        publish_space(registry, publisher, kept, ticket_now).await?;
        lifecycle.note_sealed(kept.code, space_ticket_expiry(ticket_now));
        Ok(true)
    }

    /// Whether the book still keeps the Space code `code`: checked right
    /// before every republish, so a code revoked meanwhile is not published
    /// again.
    pub(super) fn keeps_space_code(&self, code: &PermanentCode) -> Result<bool, ShortCodeUseError> {
        Ok(self
            .book()?
            .as_ref()
            .is_some_and(|book| book.space.iter().any(|kept| kept.code == *code)))
    }
}
