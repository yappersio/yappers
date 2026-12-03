//! Fractional-index order keys (ADR 0055 plan slice S20).
//!
//! Channel categories and a channel's placement within a category both need
//! a user-orderable position that converges the same way from any device,
//! without renumbering every sibling whenever one item moves. An integer
//! position (as the legacy, pre-scoped category system in
//! `crates::room_category` uses) cannot do that: moving one item between
//! two neighbours would either collide with a neighbour's existing number or
//! require rewriting every sibling from that point on, and here that
//! rewrite would not even be atomic -- a category's channels each carry
//! their own placement in their own channel-authority scope (ADR 0055 plan
//! slice S20's design), so a single Space-wide renumbering would be a
//! multi-scope write with no atomicity at all.
//!
//! A fractional index sidesteps both problems: [`OrderKey`] is a bounded,
//! non-empty, printable-ASCII byte string compared bytewise (`[u8]`'s own `Ord`,
//! shorter-is-less whenever one key is a prefix of the other), and moving an
//! item writes exactly one operation carrying a fresh key that sorts
//! strictly between its new neighbours. [`OrderKey::before`],
//! [`OrderKey::after`] and [`OrderKey::between`] generate that fresh key;
//! [`OrderKey::first`] seeds the very first item in an empty list.
//!
//! Total order over a list of siblings is **`(order_key, id)`**, never the
//! key alone: two devices can concurrently insert an item between the same
//! pair of neighbours, independently computing the identical (or merely
//! overlapping) key, since neither saw the other's write. The key alone
//! cannot then distinguish them, so every caller that orders categories or
//! a category's channels must tie-break equal keys by the sibling's own id
//! (`RoomCategoryId`/`RoomChannelId`), which is exactly as deterministic
//! across replicas as the key itself and never collides.
//!
//! **Digit view.** Each byte is a digit `byte - MIN_DIGIT` in base 94, and a
//! key reads as the fraction `0.d1 d2 d3 ...`. For keys whose last byte is
//! not `MIN_DIGIT` (digit zero), bytewise order is exactly numeric order, and
//! between any two different such values there is always a third, so the
//! generators only ever write keys without a trailing zero and pick them by
//! value: [`OrderKey::between`] takes roughly the middle of the gap, and
//! [`OrderKey::before`]/[`OrderKey::after`] step one digit at a time from
//! the shortest prefix that allows it, so a run of moves to the top or the
//! bottom grows a key by one byte only every 92 or 93 moves. A key that does
//! end in `MIN_DIGIT` (an older generator wrote `[x]` then `[x, MIN_DIGIT]`)
//! still sorts bytewise exactly as before; it simply has the same value as
//! its shorter spelling, so nothing fits between those two and
//! [`OrderKey::between`] says so.
//!
//! Keys are bounded, so any one spot runs out after enough inserts. Callers
//! that must still place an item there respace a run of its neighbours with
//! [`OrderKey::spread`], which always fits when the run is the whole list:
//! ordering can never get stuck for good.
//!
//! This module has no opinion on *where* a key comes from beyond that: which
//! account may move an item, and what counts as "the current neighbours" to
//! generate a key between, are reducer and authoring concerns (ADR 0055 plan
//! slices S20a and S20b), not this one.

use serde::{Deserialize, Serialize};

use crate::{bounded::BoundedBytes, limits::ROOM_SCOPED_ORDER_KEY_BYTES};

/// Smallest byte this module ever generates or accepts as a "digit". Bytes
/// below this (control characters, space) are never produced, keeping every
/// generated key printable and easy to log, and wire-decoded keys are held
/// to the same floor by [`OrderKey::validate_shape`].
const MIN_DIGIT: u8 = 0x21; // '!'
/// Largest byte this module ever generates or accepts as a "digit" (`~`,
/// the last printable, non-DEL ASCII character).
///
/// bound: object -- a value range of one field, not a count.
const MAX_DIGIT: u8 = 0x7E; // '~'
/// Roughly the middle of the `MIN_DIGIT..=MAX_DIGIT` alphabet: the seed for
/// [`OrderKey::first`], chosen so an empty list's first item leaves
/// approximately equal room to insert before and after it without
/// immediately needing a longer key on either side.
const MID_DIGIT: u8 = MIN_DIGIT + (MAX_DIGIT - MIN_DIGIT) / 2;
/// How many digits the alphabet holds.
const BASE: u8 = MAX_DIGIT - MIN_DIGIT + 1;
/// Longest key [`OrderKey::spread`] writes: half the wire bound, so a
/// respaced run always leaves at least as many bytes for later moves as it
/// uses.
///
/// bound: object -- the size of one item; nothing accumulates.
const SPREAD_MAX_BYTES: usize = ROOM_SCOPED_ORDER_KEY_BYTES / 2;

/// A bounded, non-empty ASCII byte string, compared bytewise, that orders
/// one channel category among its Space siblings or one channel among its
/// category's siblings (ADR 0055 plan slice S20). See the module
/// documentation for why a fractional key replaces an integer position here,
/// and for the `(order_key, id)` total-order rule every caller that sorts
/// siblings must apply.
///
/// Every key, generated or wire-decoded, is a non-empty string of bytes in
/// `MIN_DIGIT..=MAX_DIGIT` up to the bound ([`OrderKey::validate_shape`]):
/// the generators can only promise a key strictly between two neighbours
/// when both neighbours use the same alphabet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderKey(BoundedBytes<ROOM_SCOPED_ORDER_KEY_BYTES>);

impl OrderKey {
    /// Seeds the first item in an empty list. Not one of the three
    /// generation primitives the reducer/authoring layer builds moves from,
    /// but without it nothing could ever call `before`/`after`/`between` in
    /// the first place -- there would be no existing key to generate
    /// relative to.
    #[must_use]
    pub fn first() -> Self {
        Self::from_bytes(vec![MID_DIGIT]).expect("single mid-alphabet byte is always in bound")
    }

    /// Borrows the exact bytes this key compares by.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }

    /// Wraps an already-generated or wire-decoded byte string. Checks the
    /// same [`OrderKey::validate_shape`] contract eagerly so every live
    /// `OrderKey` value is already valid ("parse, don't validate"); a
    /// wire-decoded value that fails this must be rejected by its
    /// containing action's own shape validation instead of reaching here as
    /// a live value.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, OrderKeyError> {
        let key = Self(BoundedBytes::new(bytes).map_err(|_| OrderKeyError::TooLong)?);
        key.validate_shape()?;
        Ok(key)
    }

    /// The wire contract: non-empty, and every byte a digit of the
    /// `MIN_DIGIT..=MAX_DIGIT` alphabet the generators themselves use.
    /// `BoundedBytes`'s own `Deserialize` already enforces the length bound
    /// (`TooLong` is therefore never returned here, only by
    /// [`OrderKey::from_bytes`] and the generation primitives below), so a
    /// caller decoding an `OrderKey` embedded in a containing action still
    /// calls this explicitly, exactly as `RoomChannelName`'s
    /// non-empty/no-control-character rule is checked by its own containing
    /// action rather than by `BoundedString`.
    ///
    /// Holding peers to the generators' alphabet is what keeps every
    /// generated key strictly between its neighbours: a byte below
    /// `MIN_DIGIT` sorts before every digit, so a neighbour such as `"a\0"`
    /// leaves no digit that could follow `"a"` and still sort before it.
    pub fn validate_shape(&self) -> Result<(), OrderKeyError> {
        let bytes = self.0.as_slice();
        if bytes.is_empty() {
            return Err(OrderKeyError::Empty);
        }
        if !bytes
            .iter()
            .all(|byte| (MIN_DIGIT..=MAX_DIGIT).contains(byte))
        {
            return Err(OrderKeyError::OutsideAlphabet);
        }
        Ok(())
    }

    /// A short key that sorts strictly before this one, for "move to the
    /// top": the first non-zero digit (see the module documentation for the
    /// digit view) decremented and everything after it dropped, or, when
    /// that digit is the smallest non-zero one and nothing follows it, that
    /// digit's place filled with the largest digit one position deeper.
    /// Repeated calls walk down one digit at a time, so a long run of moves
    /// to the top adds a byte only every 92 moves.
    ///
    /// A key whose digits are all zero (only `MIN_DIGIT` bytes) is already
    /// the smallest value this alphabet represents. Every internal failure
    /// -- no room at all, or room only past the configured byte bound -- is
    /// reported as [`OrderKeyError::BoundReached`]: `Empty`,
    /// `OutsideAlphabet` and `TooLong` name defects in a value that arrived
    /// some other way (the wire), never something this generator itself can
    /// produce, so a caller asking "is there room to insert here" only ever
    /// needs to handle the one outcome.
    pub fn before(&self) -> Result<Self, OrderKeyError> {
        let mut digits = significant_digits(self.as_bytes());
        let first = digits
            .iter()
            .position(|digit| *digit > 0)
            .ok_or(OrderKeyError::BoundReached)?;
        if digits[first] >= 2 {
            digits.truncate(first + 1);
            digits[first] -= 1;
        } else if first + 1 < digits.len() {
            digits.truncate(first + 1);
        } else {
            digits[first] = 0;
            digits.push(BASE - 1);
        }
        checked(from_digits(&digits)?, None, Some(self))
    }

    /// A short key that sorts strictly after this one, for "move to the
    /// bottom" and appending: the first digit below the largest one
    /// incremented and everything after it dropped, or, when every digit is
    /// already the largest, the smallest non-zero digit appended. Repeated
    /// calls walk up one digit at a time, so a long run of appends adds a
    /// byte only every 93 calls. See [`OrderKey::before`] for why every
    /// internal failure surfaces as [`OrderKeyError::BoundReached`].
    pub fn after(&self) -> Result<Self, OrderKeyError> {
        let mut digits = significant_digits(self.as_bytes());
        match digits.iter().position(|digit| *digit < BASE - 1) {
            Some(index) => {
                digits.truncate(index + 1);
                digits[index] += 1;
            }
            None => digits.push(1),
        }
        checked(from_digits(&digits)?, Some(self), None)
    }

    /// A key strictly between `lo` and `hi`, near the middle of the gap so
    /// later inserts on either side both keep finding room. `lo` must sort
    /// strictly before `hi`, or this returns [`OrderKeyError::NotOrdered`]
    /// rather than silently picking one side.
    ///
    /// [`OrderKeyError::BoundReached`] when no key fits: either `hi` is
    /// `lo` extended by nothing but `MIN_DIGIT` bytes (equal as numbers, see
    /// the module documentation, so nothing sorts between them), or the
    /// middle would need more than the configured byte bound. A caller that
    /// must still place something there respaces the neighbours with
    /// [`OrderKey::spread`].
    pub fn between(lo: &Self, hi: &Self) -> Result<Self, OrderKeyError> {
        if lo.as_bytes() >= hi.as_bytes() {
            return Err(OrderKeyError::NotOrdered);
        }
        let digits = digits_between(
            &significant_digits(lo.as_bytes()),
            &significant_digits(hi.as_bytes()),
        )
        .ok_or(OrderKeyError::BoundReached)?;
        checked(from_digits(&digits)?, Some(lo), Some(hi))
    }

    /// `count` ascending keys strictly between `lo` and `hi` (`None` is an
    /// open end), evenly spaced with at least one whole digit of room on
    /// each side of every key, none longer than `SPREAD_MAX_BYTES`: what a
    /// caller writes over a run of siblings when no single key fits where
    /// an item must go. Between two open ends this succeeds for any `count`
    /// a `usize` can hold, so respacing a whole list never runs out of
    /// room; with bounds it fails with [`OrderKeyError::BoundReached`] when
    /// the gap is too narrow, and the caller widens the run.
    pub fn spread(
        lo: Option<&Self>,
        hi: Option<&Self>,
        count: usize,
    ) -> Result<Vec<Self>, OrderKeyError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let base = u128::from(BASE);
        let gaps = u128::try_from(count)
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or(OrderKeyError::BoundReached)?;
        let mut scale = 1_u128;
        for length in 1..=SPREAD_MAX_BYTES {
            scale *= base;
            let low = lo.map_or(0, |lo| truncated_value(lo.as_bytes(), length));
            let high = hi.map_or(scale, |hi| {
                let rest = hi.as_bytes().iter().skip(length);
                let rest_non_zero = rest.copied().any(|byte| digit(byte) > 0);
                truncated_value(hi.as_bytes(), length) + u128::from(rest_non_zero)
            });
            let step = high.saturating_sub(low) / gaps;
            if step < base {
                continue;
            }
            let mut keys: Vec<Self> = Vec::with_capacity(count);
            let mut value = low;
            for _ in 0..count {
                value += step;
                let key = checked(from_value(value, length)?, keys.last().or(lo), hi)?;
                keys.push(key);
            }
            return Ok(keys);
        }
        Err(OrderKeyError::BoundReached)
    }
}

impl PartialOrd for OrderKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Bytewise, exactly as the module documentation promises: delegates to
/// `[u8]`'s own `Ord` (lexicographic, with a shorter string sorting before
/// any of its own proper extensions).
impl Ord for OrderKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OrderKeyError {
    #[error("order key must not be empty")]
    Empty,
    #[error("order key bytes must be printable, non-space ASCII")]
    OutsideAlphabet,
    #[error("order key exceeds the maximum bound of {ROOM_SCOPED_ORDER_KEY_BYTES} bytes")]
    TooLong,
    #[error("order key lower bound must sort strictly before the upper bound")]
    NotOrdered,
    #[error("no order key can be generated within the configured byte bound")]
    BoundReached,
}

/// One byte's digit value, `0..BASE`. Every live key holds only alphabet
/// bytes ([`OrderKey::validate_shape`]); the clamp only keeps this total.
fn digit(byte: u8) -> u8 {
    byte.clamp(MIN_DIGIT, MAX_DIGIT) - MIN_DIGIT
}

/// `bytes` as digits with trailing zero digits dropped: the key's value as
/// a base-`BASE` fraction, in the one spelling without a trailing zero.
/// Among such spellings bytewise order is numeric order; see the module
/// documentation for keys that do carry trailing `MIN_DIGIT` bytes.
fn significant_digits(bytes: &[u8]) -> Vec<u8> {
    let mut digits: Vec<u8> = bytes.iter().map(|byte| digit(*byte)).collect();
    while digits.last() == Some(&0) {
        digits.pop();
    }
    digits
}

/// The key spelled by `digits`; `BoundReached` when it is empty or past the
/// byte bound.
fn from_digits(digits: &[u8]) -> Result<OrderKey, OrderKeyError> {
    OrderKey::from_bytes(digits.iter().map(|digit| digit + MIN_DIGIT).collect())
        .map_err(|_| OrderKeyError::BoundReached)
}

/// The key whose value is `value / BASE^length`, without trailing zeros.
fn from_value(mut value: u128, length: usize) -> Result<OrderKey, OrderKeyError> {
    let base = u128::from(BASE);
    let mut digits = vec![0; length];
    for slot in digits.iter_mut().rev() {
        *slot = u8::try_from(value % base).map_err(|_| OrderKeyError::BoundReached)?;
        value /= base;
    }
    while digits.last() == Some(&0) {
        digits.pop();
    }
    from_digits(&digits)
}

/// `bytes`' first `length` digits as one integer, a short key padded with
/// zero digits: `floor(value * BASE^length)`.
fn truncated_value(bytes: &[u8], length: usize) -> u128 {
    let base = u128::from(BASE);
    (0..length).fold(0, |value, index| {
        value * base + u128::from(bytes.get(index).map_or(0, |byte| digit(*byte)))
    })
}

/// Every generator's last step: `key` sorts strictly inside the open
/// interval, or `BoundReached`. The digit arithmetic already guarantees
/// this; the check keeps "a generated key is always strictly between its
/// neighbours" true even if that reasoning were ever wrong.
fn checked(
    key: OrderKey,
    lo: Option<&OrderKey>,
    hi: Option<&OrderKey>,
) -> Result<OrderKey, OrderKeyError> {
    if lo.is_some_and(|lo| key <= *lo) || hi.is_some_and(|hi| key >= *hi) {
        return Err(OrderKeyError::BoundReached);
    }
    Ok(key)
}

/// Digits whose value lies strictly between `lo`'s and `hi`'s, with no
/// trailing zero. Both inputs are [`significant_digits`] spellings, so their
/// bytewise order is their numeric order; `None` when `lo` is not below
/// `hi`, i.e. the two keys were equal as numbers and nothing fits between
/// them.
fn digits_between(lo: &[u8], hi: &[u8]) -> Option<Vec<u8>> {
    if lo >= hi {
        return None;
    }
    let mut result = Vec::new();
    let mut index = 0;
    loop {
        let low = lo.get(index).copied().unwrap_or(0);
        // `hi` never runs out while every earlier digit matched: that would
        // make `lo >= hi`.
        let high = *hi.get(index)?;
        if low == high {
            result.push(low);
            index += 1;
            continue;
        }
        if high - low >= 2 {
            result.push(low + (high - low) / 2);
            return Some(result);
        }
        if index + 1 < hi.len() {
            // `high` itself, cut short, is below `hi` (whose last digit is
            // non-zero) and above everything that starts with `low`.
            result.push(high);
            return Some(result);
        }
        // `hi` ends at `high = low + 1`: keep `low`, then go above `lo`'s
        // remaining digits and below the next unit.
        result.push(low);
        index += 1;
        break;
    }
    loop {
        let low = lo.get(index).copied().unwrap_or(0);
        if low + 2 <= BASE {
            result.push(low.midpoint(BASE));
            return Some(result);
        }
        result.push(low);
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(bytes: &[u8]) -> OrderKey {
        OrderKey::from_bytes(bytes.to_vec()).unwrap()
    }

    /// Small deterministic generator, so the randomised tests replay.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
        }

        /// Any valid key, trailing `MIN_DIGIT` bytes included, mostly short
        /// and drawn from few digits so that neighbours often share
        /// prefixes or differ by one.
        fn key(&mut self) -> OrderKey {
            let longest = if self.below(4) == 0 { 32 } else { 4 };
            let length = 1 + self.below(longest);
            let digits: &[u8] = if self.below(2) == 0 {
                &[
                    MIN_DIGIT,
                    MIN_DIGIT + 1,
                    MID_DIGIT,
                    MID_DIGIT + 1,
                    MAX_DIGIT,
                ]
            } else {
                &[MIN_DIGIT, MAX_DIGIT]
            };
            key(&(0..length)
                .map(|_| digits[self.below(digits.len())])
                .collect::<Vec<_>>())
        }
    }

    #[test]
    fn first_is_reproducible_and_valid() {
        assert_eq!(OrderKey::first(), OrderKey::first());
        OrderKey::first().validate_shape().unwrap();
    }

    #[test]
    fn after_steps_up_one_digit_from_the_shortest_prefix() {
        let start = OrderKey::first();
        let next = start.after().unwrap();
        assert!(next > start);
        assert_eq!(next.as_bytes(), &[MID_DIGIT + 1]);

        // Everything after the first digit with room is dropped.
        assert_eq!(
            key(&[MID_DIGIT, 50, MAX_DIGIT]).after().unwrap(),
            key(&[MID_DIGIT + 1])
        );
        // All digits already the largest: one smallest non-zero digit more,
        // never a trailing MIN_DIGIT.
        assert_eq!(
            key(&[MAX_DIGIT]).after().unwrap(),
            key(&[MAX_DIGIT, MIN_DIGIT + 1])
        );
        // A legacy key with a trailing MIN_DIGIT still gets a successor.
        let legacy = key(&[MAX_DIGIT, MIN_DIGIT]);
        assert!(legacy.after().unwrap() > legacy);
    }

    #[test]
    fn after_hits_the_bound_when_already_maximal_and_full_length() {
        let maxed_out = key(&[MAX_DIGIT; ROOM_SCOPED_ORDER_KEY_BYTES]);
        assert_eq!(maxed_out.after(), Err(OrderKeyError::BoundReached));
    }

    #[test]
    fn before_steps_down_one_digit_from_the_shortest_prefix() {
        let start = OrderKey::first();
        let previous = start.before().unwrap();
        assert!(previous < start);
        assert_eq!(previous.as_bytes(), &[MID_DIGIT - 1]);

        assert_eq!(
            key(&[MID_DIGIT, 50]).before().unwrap(),
            key(&[MID_DIGIT - 1])
        );
        // The smallest non-zero digit followed by more: the prefix itself.
        assert_eq!(
            key(&[MIN_DIGIT + 1, 50]).before().unwrap(),
            key(&[MIN_DIGIT + 1])
        );
        // The smallest non-zero digit alone: the largest digit one deeper.
        assert_eq!(
            key(&[MIN_DIGIT + 1]).before().unwrap(),
            key(&[MIN_DIGIT, MAX_DIGIT])
        );
        // A legacy key with a trailing MIN_DIGIT sorts after its shorter
        // spelling's predecessor, too.
        let legacy = key(&[MID_DIGIT, MIN_DIGIT]);
        assert_eq!(legacy.before().unwrap(), key(&[MID_DIGIT - 1]));
    }

    #[test]
    fn before_hits_the_bound_only_at_a_zero_value() {
        for length in [1, 2, ROOM_SCOPED_ORDER_KEY_BYTES] {
            assert_eq!(
                key(&vec![MIN_DIGIT; length]).before(),
                Err(OrderKeyError::BoundReached)
            );
        }
    }

    #[test]
    fn between_sorts_strictly_between_across_shapes() {
        let cases: [(&[u8], &[u8]); 7] = [
            (&[MIN_DIGIT], &[MAX_DIGIT]),
            (&[60], &[62]),
            (&[60], &[61]),
            (&[80], &[80, MIN_DIGIT, MIN_DIGIT, MIN_DIGIT + 1]),
            (&[80, MAX_DIGIT], &[81]),
            (&[80], &[81, MIN_DIGIT]),
            (&[80, MIN_DIGIT], &[80, MIN_DIGIT + 1]),
        ];
        for (lo, hi) in cases {
            let lo = key(lo);
            let hi = key(hi);
            let mid = OrderKey::between(&lo, &hi).unwrap();
            assert!(lo < mid, "{lo:?} < {mid:?}");
            assert!(mid < hi, "{mid:?} < {hi:?}");
            assert_ne!(mid.as_bytes().last(), Some(&MIN_DIGIT));
        }
    }

    #[test]
    fn between_rejects_non_strict_bounds() {
        let a = key(&[60]);
        let b = key(&[70]);
        assert_eq!(OrderKey::between(&a, &a), Err(OrderKeyError::NotOrdered));
        assert_eq!(OrderKey::between(&b, &a), Err(OrderKeyError::NotOrdered));
    }

    #[test]
    fn between_a_key_and_its_trailing_zero_spelling_hits_the_bound() {
        // Only a legacy generator wrote such a pair: equal as numbers, and
        // bytewise nothing sorts between them either.
        let lo = key(&[50]);
        for hi in [key(&[50, MIN_DIGIT]), key(&[50, MIN_DIGIT, MIN_DIGIT])] {
            assert_eq!(
                OrderKey::between(&lo, &hi),
                Err(OrderKeyError::BoundReached)
            );
        }
    }

    #[test]
    fn between_hits_the_configured_length_bound_directly() {
        let lo_bytes = vec![MIN_DIGIT; ROOM_SCOPED_ORDER_KEY_BYTES];
        let mut hi_bytes = lo_bytes.clone();
        *hi_bytes.last_mut().unwrap() += 1;
        assert_eq!(
            OrderKey::between(&key(&lo_bytes), &key(&hi_bytes)),
            Err(OrderKeyError::BoundReached)
        );
    }

    #[test]
    fn repeated_subdivision_narrows_many_times_then_hits_the_bound() {
        let lo = OrderKey::first();
        let mut hi = key(&[MAX_DIGIT]);
        let mut narrowings = 0;
        let outcome = loop {
            match OrderKey::between(&lo, &hi) {
                Ok(mid) => {
                    assert!(lo < mid);
                    assert!(mid < hi);
                    hi = mid;
                    narrowings += 1;
                    assert!(narrowings <= 1_000, "subdivision did not converge");
                }
                Err(error) => break error,
            }
        };
        assert_eq!(outcome, OrderKeyError::BoundReached);
        // Midpoints halve the gap: about six and a half inserts per byte.
        assert!(narrowings > 150, "{narrowings}");
    }

    /// External findings round 4, #1: `between(a, after(a))` used to append
    /// `MIN_DIGIT`, leaving nothing between `a` and the result.
    #[test]
    fn between_toward_lo_after_a_between_has_room() {
        let a = OrderKey::first();
        let b = a.after().unwrap();
        let c = OrderKey::between(&a, &b).unwrap();
        let d = OrderKey::between(&a, &c).unwrap();
        assert!(a < d && d < c && c < b);
    }

    /// External findings round 4, #1: `before` used to decrement the one
    /// byte of `first()` and fail after 46 moves to the top.
    #[test]
    fn many_moves_to_either_end_keep_finding_room() {
        let mut top = OrderKey::first();
        let mut bottom = OrderKey::first();
        for _ in 0..2_500 {
            let next = top.before().unwrap();
            assert!(next < top);
            top = next;
            let next = bottom.after().unwrap();
            assert!(next > bottom);
            bottom = next;
        }
    }

    /// External findings round 4, #2: a byte outside the alphabet used to
    /// pass `validate_shape`, and `between("a", "a\0\x01")` returned a key
    /// past its upper bound.
    #[test]
    fn bytes_outside_the_alphabet_are_refused() {
        for bad in [
            vec![b'a', 0x00, 0x01],
            vec![0x20],
            vec![0x7F],
            vec![b'a', b' '],
            vec![0xFF],
        ] {
            assert_eq!(
                OrderKey::from_bytes(bad.clone()),
                Err(OrderKeyError::OutsideAlphabet),
                "{bad:?}"
            );
        }
    }

    /// Every generator either returns a key strictly inside its bounds or
    /// says there is no room, and says so only when there truly is none
    /// within the byte bound.
    #[test]
    fn generators_stay_strictly_inside_their_bounds_on_random_keys() {
        let mut random = Xorshift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..20_000 {
            let (x, y) = (random.key(), random.key());
            let (lo, hi) = if x < y { (x, y) } else { (y, x) };
            match OrderKey::between(&lo, &hi) {
                Ok(mid) => assert!(lo < mid && mid < hi, "{lo:?} {mid:?} {hi:?}"),
                Err(OrderKeyError::NotOrdered) => assert_eq!(lo, hi),
                Err(error) => {
                    assert_eq!(error, OrderKeyError::BoundReached);
                    let (lo_digits, hi_digits) = (
                        significant_digits(lo.as_bytes()),
                        significant_digits(hi.as_bytes()),
                    );
                    let longest = lo_digits.len().max(hi_digits.len());
                    assert!(
                        lo_digits == hi_digits || longest + 1 > ROOM_SCOPED_ORDER_KEY_BYTES,
                        "{lo:?} {hi:?}"
                    );
                }
            }
            match lo.before() {
                Ok(below) => assert!(below < lo),
                Err(error) => {
                    assert_eq!(error, OrderKeyError::BoundReached);
                    let digits = significant_digits(lo.as_bytes());
                    assert!(
                        digits.is_empty() || digits.len() == ROOM_SCOPED_ORDER_KEY_BYTES,
                        "{lo:?}"
                    );
                }
            }
            match hi.after() {
                Ok(above) => assert!(above > hi),
                Err(error) => {
                    assert_eq!(error, OrderKeyError::BoundReached);
                    assert!(hi.as_bytes().len() == ROOM_SCOPED_ORDER_KEY_BYTES, "{hi:?}");
                }
            }
        }
    }

    #[test]
    fn spread_between_open_ends_always_fits() {
        for count in [1, 2, 93, 94, 1_000, 10_000] {
            let keys = OrderKey::spread(None, None, count).unwrap();
            assert_eq!(keys.len(), count);
            assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(
                keys.iter()
                    .all(|key| key.as_bytes().len() <= SPREAD_MAX_BYTES)
            );
            // Room left on both sides of, and between, every key.
            OrderKey::between(&keys[0].before().unwrap(), &keys[0]).unwrap();
            for pair in keys.windows(2) {
                OrderKey::between(&pair[0], &pair[1]).unwrap();
            }
            keys.last().unwrap().after().unwrap();
        }
    }

    #[test]
    fn spread_stays_inside_its_bounds_or_reports_no_room() {
        let mut random = Xorshift(0xD1B5_4A32_D192_ED03);
        for _ in 0..5_000 {
            let (x, y) = (random.key(), random.key());
            let (lo, hi) = if x < y { (x, y) } else { (y, x) };
            let count = 1 + random.below(20);
            let lo_bound = (random.below(4) != 0).then_some(&lo);
            let hi_bound = (random.below(4) != 0).then_some(&hi);
            if let Ok(keys) = OrderKey::spread(lo_bound, hi_bound, count) {
                assert_eq!(keys.len(), count);
                assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
                assert!(lo_bound.is_none_or(|lo| *lo < keys[0]));
                assert!(hi_bound.is_none_or(|hi| *keys.last().unwrap() < *hi));
            }
        }
        // Equal as numbers: no room at all, however few keys.
        assert_eq!(
            OrderKey::spread(Some(&key(&[50])), Some(&key(&[50, MIN_DIGIT])), 1),
            Err(OrderKeyError::BoundReached)
        );
    }

    #[test]
    fn from_bytes_rejects_empty_outside_alphabet_and_over_long() {
        assert_eq!(
            OrderKey::from_bytes(vec![]).unwrap_err(),
            OrderKeyError::Empty
        );
        assert_eq!(
            OrderKey::from_bytes(vec![0xFF]).unwrap_err(),
            OrderKeyError::OutsideAlphabet
        );
        assert_eq!(
            OrderKey::from_bytes(vec![b'a'; ROOM_SCOPED_ORDER_KEY_BYTES + 1]).unwrap_err(),
            OrderKeyError::TooLong
        );
        OrderKey::from_bytes(vec![b'a'; ROOM_SCOPED_ORDER_KEY_BYTES]).unwrap();
    }

    #[test]
    fn ordering_is_bytewise_not_lexical_length_first() {
        assert!(key(&[50]) < key(&[50, MIN_DIGIT]));
        assert!(key(&[50]) < key(&[51]));
    }
}
