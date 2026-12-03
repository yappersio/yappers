//! Message time (#37): the stamp a new message is signed with, and the clock offset that
//! corrects it.
//!
//! A message is stamped with [`author_stamp`]: this device's (corrected) time, but never
//! earlier than one past the newest message it already shows in that conversation, so a reply
//! always sorts after what it answers whatever the two clocks say (a hybrid logical clock).
//! That floor reaches at most [`FLOOR_AHEAD_MS`] past now, so one message stamped far ahead
//! (a peer's clock or once our own) never drags every later stamp into the future.
//!
//! The offset is this device's clock against our servers': the mailbox's millisecond time
//! answer ([`mailbox_offset`], the median of several samples, each corrected by half its
//! round trip), accepted only when the relay's HTTPS `Date` header agrees within
//! [`CLOCK_AGREEMENT_MS`] ([`agreed_offset`]). Without agreement the local clock stands.
//! The offset is not authority: a receiver still holds anything dated past its own clock
//! plus `ALLOWED_CLOCK_SKEW_MS`, so a wrong offset can misplace only this device's stamps.

use crate::limits::ALLOWED_CLOCK_SKEW_MS;

/// How far past now the causal floor may reach: half the receive-side skew bound, so a
/// stamp that sits on the floor is not held by a peer whose clock is a little behind ours.
pub const FLOOR_AHEAD_MS: u64 = ALLOWED_CLOCK_SKEW_MS / 2;
/// Mailbox time samples taken per estimate, and how many must be usable.
pub const CLOCK_SAMPLES: usize = 5;
pub const CLOCK_QUORUM: usize = 3;
/// A sample whose round trip took longer says too little about when the server read its clock.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const CLOCK_MAX_RTT_MS: u64 = 2_000;
/// How close the mailbox and relay estimates must be: the relay's `Date` has whole seconds.
pub const CLOCK_AGREEMENT_MS: i64 = 1_500;
/// From this offset on, the device's clock is worth telling its user about.
pub const CLOCK_NOTICE_MS: i64 = 10_000;

/// The time a new message is signed with: `now_ms`, or one past `greatest_seen` (the newest
/// stamp the conversation shows here) when that is later, capped at [`FLOOR_AHEAD_MS`] past
/// `now_ms`.
#[must_use]
pub fn author_stamp(now_ms: u64, greatest_seen: Option<u64>) -> u64 {
    let ceiling = now_ms.saturating_add(FLOOR_AHEAD_MS);
    greatest_seen.map_or(now_ms, |seen| {
        now_ms.max(seen.saturating_add(1).min(ceiling))
    })
}

/// One answer of the mailbox's time request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxTimeSample {
    /// The server's clock when it answered.
    pub server_ms: u64,
    /// This device's clock when the answer arrived.
    pub local_end_ms: u64,
    /// The request's round trip, measured on the monotonic clock.
    pub rtt_ms: u64,
}

/// The offset (server minus local, ms) the samples agree on: the median of those with a usable
/// round trip, when at least [`CLOCK_QUORUM`] of them are.
#[must_use]
pub fn mailbox_offset(samples: &[MailboxTimeSample]) -> Option<i64> {
    let mut offsets = samples
        .iter()
        .filter(|sample| sample.rtt_ms <= CLOCK_MAX_RTT_MS)
        .map(|sample| {
            i128::from(sample.server_ms) + i128::from(sample.rtt_ms / 2)
                - i128::from(sample.local_end_ms)
        })
        .filter_map(|offset| i64::try_from(offset).ok())
        .collect::<Vec<_>>();
    if offsets.len() < CLOCK_QUORUM {
        return None;
    }
    offsets.sort_unstable();
    Some(offsets[offsets.len() / 2])
}

/// The offset an HTTP `Date` of `date_ms` (whole seconds) suggests for a response that arrived
/// at `local_end_ms` after `rtt_ms`: the middle of the second it names.
#[must_use]
pub fn date_offset(date_ms: u64, local_end_ms: u64, rtt_ms: u64) -> i64 {
    let offset = i128::from(date_ms) + 500 + i128::from(rtt_ms / 2) - i128::from(local_end_ms);
    i64::try_from(offset).unwrap_or(if offset < 0 { i64::MIN } else { i64::MAX })
}

/// The mailbox's offset when the relay's agrees with it, else `None`.
#[must_use]
pub fn agreed_offset(mailbox: Option<i64>, relay: Option<i64>) -> Option<i64> {
    let (mailbox, relay) = (mailbox?, relay?);
    (mailbox.abs_diff(relay) <= CLOCK_AGREEMENT_MS.unsigned_abs()).then_some(mailbox)
}

/// `raw_ms` moved by `offset_ms`, saturating; the raw clock where that leaves no valid time.
#[must_use]
pub fn corrected(raw_ms: u64, offset_ms: i64) -> u64 {
    raw_ms
        .checked_add_signed(offset_ms)
        .filter(|ms| *ms != 0)
        .unwrap_or(raw_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_760_000_000_000;

    #[test]
    fn stamp_follows_the_newest_seen_message_within_the_floor_cap() {
        assert_eq!(author_stamp(NOW, None), NOW);
        assert_eq!(author_stamp(NOW, Some(NOW - 5_000)), NOW);
        // A slow clock answering a message it saw still sorts after it.
        assert_eq!(author_stamp(NOW, Some(NOW + 3_400)), NOW + 3_401);
        // A message stamped two hours ahead lifts the floor only to the cap.
        assert_eq!(
            author_stamp(NOW, Some(NOW + 7_200_000)),
            NOW + FLOOR_AHEAD_MS
        );
        assert_eq!(author_stamp(u64::MAX, Some(u64::MAX)), u64::MAX);
    }

    #[test]
    fn offset_needs_a_quorum_of_quick_samples_and_the_relay_s_agreement() {
        let sample = |offset: i64, rtt_ms: u64| MailboxTimeSample {
            server_ms: NOW.checked_add_signed(offset).unwrap() - rtt_ms / 2,
            local_end_ms: NOW,
            rtt_ms,
        };
        let slow = sample(60_000, CLOCK_MAX_RTT_MS + 1);
        assert_eq!(
            mailbox_offset(&[sample(60_000, 80), sample(60_000, 120), slow, slow, slow]),
            None
        );
        let median = mailbox_offset(&[
            sample(-3_400, 80),
            sample(-3_300, 100),
            sample(90_000, 60),
            sample(-3_500, 40),
            slow,
        ]);
        assert_eq!(median, Some(-3_300));
        // The relay's second-resolution Date agrees within 1.5 s, or the local clock stands.
        let date = (NOW - 3_300) / 1_000 * 1_000;
        let relay = date_offset(date, NOW, 100);
        assert_eq!(agreed_offset(median, Some(relay)), median);
        assert_eq!(agreed_offset(median, Some(relay + 2_000)), None);
        assert_eq!(agreed_offset(None, Some(relay)), None);
        assert_eq!(agreed_offset(median, None), None);
        assert_eq!(corrected(NOW, -3_300), NOW - 3_300);
        assert_eq!(corrected(5, -10), 5);
    }
}
