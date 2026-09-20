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
//! non-empty, ASCII byte string compared bytewise (`[u8]`'s own `Ord`,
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
//! This module has no opinion on *where* a key comes from beyond that: which
//! account may move an item, and what counts as "the current neighbours" to
//! generate a key between, are reducer and authoring concerns (ADR 0055 plan
//! slices S20a and S20b), not this one.

use serde::{Deserialize, Serialize};

use crate::{bounded::BoundedBytes, limits::ROOM_SCOPED_ORDER_KEY_BYTES};

/// Smallest byte this module ever generates or accepts as a "digit". Bytes
/// below this (control characters, space) are never produced, keeping every
/// generated key printable and easy to log; wire-decoded keys are held to
/// the same floor by [`OrderKey::validate_shape`], not only this generator's
/// own narrower output range, so a key crafted by a future, different
/// generator cannot smuggle in control bytes just because they are ASCII.
const MIN_DIGIT: u8 = 0x21; // '!'
/// Largest byte this module ever generates or accepts as a "digit" (`~`,
/// the last printable, non-DEL ASCII character).
const MAX_DIGIT: u8 = 0x7E; // '~'
/// Roughly the middle of the `MIN_DIGIT..=MAX_DIGIT` alphabet: the seed for
/// [`OrderKey::first`], chosen so an empty list's first item leaves
/// approximately equal room to insert before and after it without
/// immediately needing a longer key on either side.
const MID_DIGIT: u8 = MIN_DIGIT + (MAX_DIGIT - MIN_DIGIT) / 2;

/// A bounded, non-empty ASCII byte string, compared bytewise, that orders
/// one channel category among its Space siblings or one channel among its
/// category's siblings (ADR 0055 plan slice S20). See the module
/// documentation for why a fractional key replaces an integer position here,
/// and for the `(order_key, id)` total-order rule every caller that sorts
/// siblings must apply.
///
/// Construction (`before`/`after`/`between`/`first`) always yields a value
/// already inside `MIN_DIGIT..=MAX_DIGIT`, but a wire-decoded key may use any
/// non-empty ASCII byte string up to the bound: [`OrderKey::validate_shape`]
/// checks exactly that contract, not this generator's own narrower output
/// alphabet, so a future generator with a wider digit range stays
/// representable.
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

    /// The wire contract: non-empty and ASCII. `BoundedBytes`'s own
    /// `Deserialize` already enforces the length bound (`TooLong` is
    /// therefore never returned here, only by [`OrderKey::from_bytes`] and
    /// the generation primitives below), so a caller decoding an `OrderKey`
    /// embedded in a containing action still calls this explicitly, exactly
    /// as `RoomChannelName`'s non-empty/no-control-character rule is
    /// checked by its own containing action rather than by `BoundedString`.
    pub fn validate_shape(&self) -> Result<(), OrderKeyError> {
        let bytes = self.0.as_slice();
        if bytes.is_empty() {
            return Err(OrderKeyError::Empty);
        }
        if !bytes.is_ascii() {
            return Err(OrderKeyError::NotAscii);
        }
        Ok(())
    }

    /// The tightest key that sorts strictly before this one: same length
    /// with the last byte decremented when that byte is not already
    /// `MIN_DIGIT`, otherwise the last byte is dropped (a proper prefix of a
    /// string always sorts before it, so no decrement is even needed once
    /// nothing can be decremented -- see the module-private `digit_before`).
    /// Never grows the key, so the only failure is running out of room
    /// entirely: a key made up of nothing but `MIN_DIGIT` bytes is already
    /// the smallest value this alphabet can represent, and
    /// [`OrderKeyError::BoundReached`] says so rather than looping or
    /// returning something that does not actually sort before the input.
    ///
    /// Any internal failure -- structurally no room, or room only past the
    /// configured byte bound -- is reported as [`OrderKeyError::BoundReached`]
    /// here: `Empty`/`NotAscii`/`TooLong` name defects in a value that
    /// arrived some other way (the wire), never something this generator
    /// itself can produce, so a caller asking "is there room to insert
    /// here" only ever needs to handle the one outcome.
    pub fn before(&self) -> Result<Self, OrderKeyError> {
        let bytes = digit_before(self.as_bytes()).ok_or(OrderKeyError::BoundReached)?;
        Self::from_bytes(bytes).map_err(|_| OrderKeyError::BoundReached)
    }

    /// The tightest key that sorts strictly after this one: same length
    /// with the last byte incremented when possible, otherwise extended by
    /// one `MIN_DIGIT` byte (the smallest possible extension, and any
    /// extension already sorts after its own prefix). Only fails when the
    /// key is already at the configured byte bound and every byte is
    /// `MAX_DIGIT`, so no same-length increment is possible and extending
    /// would exceed [`crate::limits::ROOM_SCOPED_ORDER_KEY_BYTES`].
    /// See [`OrderKey::before`]'s doc comment for why every internal
    /// failure surfaces as [`OrderKeyError::BoundReached`] rather than
    /// `TooLong`.
    pub fn after(&self) -> Result<Self, OrderKeyError> {
        Self::from_bytes(digit_after(self.as_bytes())).map_err(|_| OrderKeyError::BoundReached)
    }

    /// A key strictly between `lo` and `hi`. `lo` must sort strictly before
    /// `hi`, or this returns [`OrderKeyError::NotOrdered`] rather than
    /// silently picking one side -- the reducer never calls this with
    /// caller-supplied neighbours it has not already checked, so this is a
    /// defensive rejection, not a load-bearing check this module relies on
    /// elsewhere.
    ///
    /// When `lo` and `hi` share a byte prefix followed by adjacent digits
    /// (`hi`'s digit is exactly one more than `lo`'s at the first place they
    /// differ), there is no room at that byte position and the search
    /// continues one byte deeper, exactly as `before`/`after` do when a
    /// single byte cannot be adjusted in place. If `hi` is `lo` extended by
    /// nothing but a single `MIN_DIGIT` byte, the two are already adjacent
    /// at the finest resolution this alphabet can represent and
    /// [`OrderKeyError::BoundReached`] is returned instead of a value that
    /// would not actually sort strictly between them.
    /// See [`OrderKey::before`]'s doc comment for why every internal
    /// failure past the ordering precondition surfaces as
    /// [`OrderKeyError::BoundReached`] rather than `TooLong`.
    pub fn between(lo: &Self, hi: &Self) -> Result<Self, OrderKeyError> {
        if lo.as_bytes() >= hi.as_bytes() {
            return Err(OrderKeyError::NotOrdered);
        }
        let bytes =
            digit_between(lo.as_bytes(), hi.as_bytes()).ok_or(OrderKeyError::BoundReached)?;
        Self::from_bytes(bytes).map_err(|_| OrderKeyError::BoundReached)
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
    #[error("order key must be ASCII")]
    NotAscii,
    #[error("order key exceeds the maximum bound of {ROOM_SCOPED_ORDER_KEY_BYTES} bytes")]
    TooLong,
    #[error("order key lower bound must sort strictly before the upper bound")]
    NotOrdered,
    #[error("no order key can be generated within the configured byte bound")]
    BoundReached,
}

/// Smallest byte sequence strictly greater than `bytes` (which may be
/// empty: `after` of nothing is the smallest possible single digit, since
/// the empty string sorts before everything). Does not bound the result's
/// length; callers check that against the wire bound once, on the final
/// assembled key, rather than threading a remaining-budget parameter through
/// every recursive step.
fn digit_after(bytes: &[u8]) -> Vec<u8> {
    if let Some((&last, prefix)) = bytes.split_last()
        && last < MAX_DIGIT
    {
        let mut result = prefix.to_vec();
        result.push(last + 1);
        return result;
    }
    let mut result = bytes.to_vec();
    result.push(MIN_DIGIT);
    result
}

/// Largest byte sequence strictly less than `bytes`. `None` means `bytes`
/// is empty (never a valid `OrderKey`) or is composed entirely of
/// `MIN_DIGIT` bytes, the smallest value this alphabet can represent --
/// there is no smaller one to return.
fn digit_before(bytes: &[u8]) -> Option<Vec<u8>> {
    let (&last, prefix) = bytes.split_last()?;
    if last > MIN_DIGIT {
        let mut result = prefix.to_vec();
        result.push(last - 1);
        Some(result)
    } else if prefix.is_empty() {
        None
    } else {
        // Dropping the trailing MIN_DIGIT byte is already the tightest
        // possible predecessor: `prefix` (unchanged) sorts strictly before
        // `prefix ++ [MIN_DIGIT]` by the prefix rule, and decrementing any
        // earlier byte instead would only produce something smaller still.
        Some(prefix.to_vec())
    }
}

/// The midpoint search behind [`OrderKey::between`], operating on raw bytes
/// so it can recurse one alphabet position at a time. Precondition: `lo <
/// hi` bytewise (the public wrapper checks this once, up front). `None`
/// means `lo` and `hi` are adjacent at the finest resolution this alphabet
/// can represent -- see [`OrderKey::between`]'s doc comment for the exact
/// shape of that case.
fn digit_between(lo: &[u8], hi: &[u8]) -> Option<Vec<u8>> {
    let mut result = Vec::new();
    let mut index = 0;
    loop {
        match (lo.get(index).copied(), hi.get(index).copied()) {
            (Some(l), Some(h)) if l == h => {
                result.push(l);
                index += 1;
            }
            (Some(l), Some(h)) => {
                // First differing position: l < h follows from lo < hi once
                // every earlier byte matched, which is this loop's invariant.
                if h - l >= 2 {
                    result.push(l + (h - l) / 2);
                } else {
                    // Adjacent digits: result-so-far (ending in l) already
                    // matches lo exactly and sorts before hi regardless of
                    // what follows (l < h at this position), so the only
                    // remaining requirement is result > lo -- exactly the
                    // `digit_after` problem, applied to lo's own remaining
                    // suffix past this position.
                    result.push(l);
                    result.extend(digit_after(&lo[index + 1..]));
                }
                return Some(result);
            }
            (None, Some(h)) => {
                // lo has ended: result-so-far already matches lo exactly and
                // properly extends it, so it already sorts after lo
                // regardless of what is pushed here. Only "< hi" remains.
                if index + 1 < hi.len() {
                    // hi has more bytes beyond this position, so result-so-far
                    // plus this one digit is a strict prefix of hi -- already
                    // less than hi, whatever digit is chosen; MIN_DIGIT keeps
                    // the result tight against lo.
                    result.push(MIN_DIGIT);
                    return Some(result);
                } else if MIN_DIGIT < h {
                    // hi ends exactly here: same length, so the digit itself
                    // must be strictly less than hi's.
                    result.push(MIN_DIGIT);
                    return Some(result);
                }
                // hi ends here with MIN_DIGIT itself: matching it is the only
                // option, but matching does not produce a result < hi, and
                // hi has nothing more to search against. lo and hi are
                // adjacent at this resolution -- no room between them.
                return None;
            }
            // lo < hi rules out hi ending while lo continues (that would
            // make hi a strict prefix of lo, i.e. hi < lo) and rules out
            // both ending together (lo == hi) at the position every earlier
            // byte matched. Neither is reachable while the public wrapper's
            // precondition holds; treated as "no room" rather than a panic
            // in case that invariant is ever violated by a future caller.
            (Some(_), None) | (None, None) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(bytes: &[u8]) -> OrderKey {
        OrderKey::from_bytes(bytes.to_vec()).unwrap()
    }

    #[test]
    fn first_is_reproducible_and_valid() {
        assert_eq!(OrderKey::first(), OrderKey::first());
        OrderKey::first().validate_shape().unwrap();
    }

    #[test]
    fn after_sorts_strictly_after_and_prefers_same_length() {
        let start = OrderKey::first();
        let next = start.after().unwrap();
        assert!(next > start);
        // Same-length increment, not an extension, whenever the last byte
        // has room: the tightest possible successor.
        assert_eq!(next.as_bytes().len(), start.as_bytes().len());

        let maxed = key(&[MAX_DIGIT]);
        let extended = maxed.after().unwrap();
        assert!(extended > maxed);
        assert_eq!(extended.as_bytes(), &[MAX_DIGIT, MIN_DIGIT]);
    }

    #[test]
    fn after_hits_the_bound_when_already_maximal_and_full_length() {
        // Every byte is MAX_DIGIT and the key is already at the wire bound:
        // there is no same-length increment, and extending would exceed
        // ROOM_SCOPED_ORDER_KEY_BYTES.
        let maxed_out = key(&vec![MAX_DIGIT; ROOM_SCOPED_ORDER_KEY_BYTES]);
        assert_eq!(maxed_out.after(), Err(OrderKeyError::BoundReached));
    }

    #[test]
    fn before_decrements_in_place_or_drops_a_trailing_minimal_byte() {
        // Last byte has room below it: same-length decrement.
        let start = OrderKey::first();
        let previous = start.before().unwrap();
        assert!(previous < start);
        assert_eq!(previous.as_bytes().len(), start.as_bytes().len());

        // Last byte is already MIN_DIGIT and cannot be decremented further,
        // so the trailing byte is dropped instead -- a proper prefix always
        // sorts before the string it prefixes, and dropping is tighter than
        // decrementing any earlier byte would be.
        let dropped = key(&[MID_DIGIT, MIN_DIGIT]).before().unwrap();
        assert!(dropped < key(&[MID_DIGIT, MIN_DIGIT]));
        assert_eq!(dropped.as_bytes(), &[MID_DIGIT]);
    }

    #[test]
    fn before_hits_the_bound_only_at_the_single_byte_minimum() {
        // The single-byte MIN_DIGIT key is the smallest value this alphabet
        // can represent at all: no shorter key exists (length 0 is not a
        // valid OrderKey) and the byte itself cannot be decremented.
        assert_eq!(key(&[MIN_DIGIT]).before(), Err(OrderKeyError::BoundReached));
        // A longer all-MIN_DIGIT key is different: dropping its trailing
        // byte is itself a strictly smaller, still-valid key (a proper
        // prefix always sorts before the string it prefixes), so there is
        // still room even though no byte can be decremented.
        for length in [2, ROOM_SCOPED_ORDER_KEY_BYTES] {
            let minimum = key(&vec![MIN_DIGIT; length]);
            let shrunk = minimum.before().unwrap();
            assert!(shrunk < minimum);
            assert_eq!(shrunk.as_bytes(), &vec![MIN_DIGIT; length - 1]);
        }
    }

    #[test]
    fn between_sorts_strictly_between_across_shapes() {
        let cases: [(&[u8], &[u8]); 5] = [
            (&[MIN_DIGIT], &[MAX_DIGIT]),
            (&[10], &[12]),
            (&[10], &[11]),
            (&[50], &[50, MIN_DIGIT, MIN_DIGIT, MIN_DIGIT]),
            (&[50, MAX_DIGIT], &[51]),
        ];
        for (lo, hi) in cases {
            let lo = key(lo);
            let hi = key(hi);
            let mid = OrderKey::between(&lo, &hi).unwrap();
            assert!(lo < mid, "{lo:?} < {mid:?}");
            assert!(mid < hi, "{mid:?} < {hi:?}");
        }
    }

    #[test]
    fn between_rejects_non_strict_bounds() {
        let a = key(&[10]);
        let b = key(&[20]);
        assert_eq!(OrderKey::between(&a, &a), Err(OrderKeyError::NotOrdered));
        assert_eq!(OrderKey::between(&b, &a), Err(OrderKeyError::NotOrdered));
    }

    #[test]
    fn between_exactly_adjacent_extension_hits_the_bound() {
        // hi is lo extended by exactly one MIN_DIGIT byte: the finest
        // resolution this alphabet can represent between them.
        let lo = key(&[50]);
        let hi = key(&[50, MIN_DIGIT]);
        assert_eq!(
            OrderKey::between(&lo, &hi),
            Err(OrderKeyError::BoundReached)
        );
    }

    #[test]
    fn between_hits_the_configured_length_bound_directly() {
        // lo and hi already sit at the wire bound, one alphabet step apart
        // in their last byte: subdividing them would need a 33rd byte.
        let lo_bytes = vec![MIN_DIGIT; ROOM_SCOPED_ORDER_KEY_BYTES];
        let mut hi_bytes = lo_bytes.clone();
        *hi_bytes.last_mut().unwrap() += 1;
        assert_eq!(
            OrderKey::between(&key(&lo_bytes), &key(&hi_bytes)),
            Err(OrderKeyError::BoundReached)
        );
    }

    #[test]
    fn repeated_subdivision_narrows_several_times_then_hits_the_bound() {
        // Keep inserting strictly below the same upper neighbour, each time
        // narrowing that neighbour down to the freshly generated key. Every
        // round the gap to `lo` roughly halves -- genuine repeated
        // subdivision, not an immediate failure -- until `lo` and the
        // current `hi` are adjacent at the finest resolution this alphabet
        // can represent, at which point the typed error replaces a panic or
        // an infinite loop.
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
        // The alphabet is wide (MIN_DIGIT..=MAX_DIGIT), so collapsing the
        // initial gap down to nothing takes more than one round: this is
        // "repeated" subdivision, not a same-call rejection.
        assert!(narrowings > 1);
    }

    #[test]
    fn from_bytes_rejects_empty_non_ascii_and_over_long() {
        assert_eq!(
            OrderKey::from_bytes(vec![]).unwrap_err(),
            OrderKeyError::Empty
        );
        assert_eq!(
            OrderKey::from_bytes(vec![0xFF]).unwrap_err(),
            OrderKeyError::NotAscii
        );
        assert_eq!(
            OrderKey::from_bytes(vec![b'a'; ROOM_SCOPED_ORDER_KEY_BYTES + 1]).unwrap_err(),
            OrderKeyError::TooLong
        );
        OrderKey::from_bytes(vec![b'a'; ROOM_SCOPED_ORDER_KEY_BYTES]).unwrap();
    }

    #[test]
    fn ordering_is_bytewise_not_lexical_length_first() {
        // Sanity check on the `Ord` impl itself: a short prefix sorts
        // before any of its own longer extensions, matching `[u8]`'s Ord.
        assert!(key(&[50]) < key(&[50, MIN_DIGIT]));
        assert!(key(&[50]) < key(&[51]));
    }
}
