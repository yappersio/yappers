//! The lifecycle of the lookup codes this device shares (see the parent
//! module doc and `hub_crypto::short_code`, "Replay, retirement and who may
//! write a code's records"):
//! - a code that leaves the book -- a rotated permanent friend code, a revoked
//!   or forgotten Space code, one the republisher prunes -- waits here for its
//!   retirement, a ticket only this device can sign, to be written over its
//!   record 0 ([`ShortCodes::retire_pending`]); one whose write fails waits for
//!   the next republish pass. The queue is in memory: after a restart a
//!   forgotten code's last ticket simply expires, within
//!   [`LOOKUP_TICKET_LIFETIME_MS`];
//! - the forgotten Space codes are logged, so a create whose publish raced a
//!   revoke does not keep the code it was told to drop;
//! - a lookup ticket is resealed only once less than [`LOOKUP_RENEW_LEFT_MS`]
//!   of it is left; until then a pass reads the code back and reseals it only
//!   when the registry no longer answers it with this device's ticket.

use std::collections::{HashMap, VecDeque};

use hub_crypto::seal_retirement;
use hub_net::short_code_registry::{ShortCodeLookupError, ShortCodeRegistryError};

use super::*;

/// A lookup ticket is resealed once less than this is left of it.
pub(super) const LOOKUP_RENEW_LEFT_MS: u64 = 5 * 24 * 60 * 60 * 1_000;
/// How long after a publish the permanent friend code stands as held: until
/// [`LOOKUP_RENEW_LEFT_MS`] is left of its ticket.
pub(super) const PERMANENT_HELD_FOR_MS: u64 = LOOKUP_TICKET_LIFETIME_MS - LOOKUP_RENEW_LEFT_MS;
/// How many forgotten Space codes the log keeps for creates in flight.
const FORGET_LOG_LEN: usize = 256;

/// A code that left the book, its retirement still to be written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Retirement {
    pub(super) code: PermanentCode,
    pub(super) secret: ShortCodeSecret,
}

impl std::fmt::Debug for Retirement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Retirement").finish_non_exhaustive()
    }
}

impl Retirement {
    pub(super) const fn of_space(kept: &KeptSpaceCode) -> Self {
        Self {
            code: kept.code,
            secret: kept.secret,
        }
    }
}

/// See the module doc.
#[derive(Default)]
pub(super) struct Lifecycle {
    retirements: Mutex<Vec<Retirement>>,
    forgets: Mutex<ForgetLog>,
    /// The expiry of the ticket last sealed for each Space code.
    space_tickets: Mutex<HashMap<PermanentCode, u64>>,
}

#[derive(Default)]
struct ForgetLog {
    seq: u64,
    entries: VecDeque<(u64, RoomId, RoomOperationId)>,
}

impl Lifecycle {
    pub(super) fn retire(&self, retirements: impl IntoIterator<Item = Retirement>) {
        let mut pending = self
            .retirements
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for retirement in retirements {
            if !pending.contains(&retirement) {
                pending.push(retirement);
            }
        }
    }

    fn take_retirements(&self) -> Vec<Retirement> {
        std::mem::take(
            &mut *self
                .retirements
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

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
}

/// When a Space code's ticket sealed as of `ticket_now` expires: with the
/// code, and at most [`LOOKUP_TICKET_LIFETIME_MS`] on.
pub(super) fn space_ticket_expiry(kept: &KeptSpaceCode, ticket_now: u64) -> u64 {
    let window = ticket_now.saturating_add(LOOKUP_TICKET_LIFETIME_MS);
    kept.expires_at_ms
        .map_or(window, |expiry| expiry.min(window))
}

/// Writes `retirement`, signed by `publisher` as of `ticket_now`, over its
/// code's record 0.
async fn publish_retirement(
    registry: &dyn ShortCodeRegistry,
    publisher: &ShortCodePublisher,
    retirement: &Retirement,
    ticket_now: u64,
) -> Result<(), ShortCodeUseError> {
    let chunks = seal_retirement(
        &retirement.code,
        &retirement.secret,
        publisher,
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
    pub(super) fn ticket_now(&self, now_ms: u64) -> u64 {
        self.app.message_clock().now_ms(now_ms)
    }

    /// Writes the retirement of every code that left the book and waits for
    /// one, as of `now_ms` (see the module doc); returns how many were
    /// written. One whose write fails waits for the next call.
    pub async fn retire_pending(
        &self,
        registry: &dyn ShortCodeRegistry,
        now_ms: u64,
    ) -> Result<usize, ShortCodeUseError> {
        let lifecycle = &self.app.short_code_state().lifecycle;
        let pending = lifecycle.take_retirements();
        if pending.is_empty() {
            return Ok(0);
        }
        let publisher = self
            .book()?
            .as_ref()
            .and_then(|book| book.publisher.clone());
        let Some(publisher) = publisher else {
            return Ok(0);
        };
        let ticket_now = self.ticket_now(now_ms);
        let mut written = 0;
        let mut failed = Vec::new();
        for retirement in pending {
            match publish_retirement(registry, &publisher, &retirement, ticket_now).await {
                Ok(()) => written += 1,
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "short codes: a retired code's record was not written"
                    );
                    failed.push(retirement);
                }
            }
        }
        lifecycle.retire(failed);
        Ok(written)
    }

    /// Whether the registry still answers `code` with a ticket of `kind`:
    /// what a held code is read back by. An unreachable registry counts as
    /// answering, so a pass without the network rewrites nothing.
    pub(super) async fn reads_back(
        &self,
        registry: &dyn ShortCodeRegistry,
        code: &PermanentCode,
        kind: ShortTicketKind,
        now_ms: u64,
    ) -> bool {
        match registry
            .resolve_ticket(ShortCodeLookup::Permanent(code), self.ticket_now(now_ms))
            .await
        {
            Ok(opened) => opened.kind == kind,
            Err(ShortCodeLookupError::Registry(ShortCodeRegistryError::Unreachable)) => true,
            Err(_) => false,
        }
    }

    /// Publishes the Space code `kept` as of `now_ms`, unless `may_skip` and
    /// its last ticket still has more than [`LOOKUP_RENEW_LEFT_MS`] left (or
    /// is as long as the code lets it be) and reads back; `true` when it was
    /// published.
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
        let target = space_ticket_expiry(kept, ticket_now);
        if may_skip
            && lifecycle.sealed(&kept.code).is_some_and(|sealed| {
                sealed > ticket_now
                    && (sealed >= target || sealed - ticket_now > LOOKUP_RENEW_LEFT_MS)
            })
            && self
                .reads_back(registry, &kept.code, kept.kind, now_ms)
                .await
        {
            return Ok(false);
        }
        publish_space(registry, publisher, kept, ticket_now).await?;
        lifecycle.note_sealed(kept.code, target);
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
