//! Backlog item 7h: proof of work on first contact, as it travels.
//!
//! A sender that reaches a stranger -- a friend request to an account that published a
//! difficulty, or a first-contact delivery a mailbox asked work of -- attaches a [`RequestWork`]:
//! the nonce of an Argon2id evaluation bound to what it sends (`hub_crypto::work`). The
//! difficulty, in leading zero bits, travels as a published value: in a short-code ticket's
//! extension region ([`ShortTicketExt`]) for friend requests, in a mailbox answer for
//! submissions. These carriers check shape only; the work itself is checked by whoever asked
//! for it.

use serde::{Deserialize, Serialize};

use crate::codec::{ExtensionRegion, extensions};
use crate::limits::MAX_EXTENSION_ENTRIES;

/// The length of a work nonce.
pub const REQUEST_WORK_NONCE_BYTES: usize = 16;
/// The most leading zero bits any published difficulty may ask: past it, a sender would work
/// for hours.
///
/// bound: stranger -- proof-of-work or rate defence against floods; nothing is stored.
pub const MAX_REQUEST_WORK_BITS: u8 = 20;
/// A short-code ticket's extension region cap, its length prefix included.
pub const SHORT_TICKET_EXTENSION_BYTES: usize = 32;

/// The proof of work a sender attaches: the nonce that, with what it is bound to, makes
/// enough leading zero bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestWork {
    pub nonce: [u8; REQUEST_WORK_NONCE_BYTES],
}

/// Whether `bits` may be a published difficulty: 1 to [`MAX_REQUEST_WORK_BITS`]; none is
/// published as absent.
#[must_use]
pub const fn is_published_work_bits(bits: u8) -> bool {
    bits != 0 && bits <= MAX_REQUEST_WORK_BITS
}

extensions! {
    /// A short-code ticket's extension region (7h): field 2 ignorable, field 5 critical.
    pub struct ShortTicketExt {
        /// For a friend ticket: the work, in leading zero bits, its owner asks of a friend
        /// request from a stranger; absent while it asks none.
        2 => friend_request_work_bits: u8,
        /// For a Space short code that outlives its ticket (`hub_crypto::seal_space_short_ticket`):
        /// when the code itself stops working, Unix ms, `0` for a code that lives until it is
        /// revoked. The code is bound to this value rather than to the ticket's expiry. Critical:
        /// a build that does not know it cannot check the code's binding.
        5 => space_code_ends_at_ms: u64,
    }
}

impl ShortTicketExt {
    /// The region's bytes as a ticket carries them: its length, then its entries; a single
    /// zero byte when it is empty.
    pub fn encode(&self) -> Result<Vec<u8>, ShortTicketExtError> {
        self.validate()?;
        postcard::to_allocvec(self).map_err(|_| ShortTicketExtError)
    }

    /// Reads the region at the start of `bytes`, returning it and the bytes after it. Refused
    /// when it is not [`Self::encode`]'s exact form, is over its caps, holds a critical field
    /// this build does not know, or a difficulty out of range.
    pub fn decode(bytes: &[u8]) -> Result<(Self, &[u8]), ShortTicketExtError> {
        let (region, rest) =
            postcard::take_from_bytes::<Self>(bytes).map_err(|_| ShortTicketExtError)?;
        let consumed = &bytes[..bytes.len() - rest.len()];
        if region.encode()? != consumed || region.unknown_critical().is_some() {
            return Err(ShortTicketExtError);
        }
        Ok((region, rest))
    }

    fn validate(&self) -> Result<(), ShortTicketExtError> {
        if self.entries() > MAX_EXTENSION_ENTRIES
            || self.encoded_len() > SHORT_TICKET_EXTENSION_BYTES
            || self
                .friend_request_work_bits
                .is_some_and(|bits| !is_published_work_bits(bits))
        {
            return Err(ShortTicketExtError);
        }
        Ok(())
    }
}

/// A short-code ticket's extension region is malformed, over its caps or holds a critical
/// field this build does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("short-code ticket extension region is invalid")]
pub struct ShortTicketExtError;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_region_is_one_zero_byte_and_a_difficulty_round_trips() {
        let empty = ShortTicketExt::default();
        assert_eq!(empty.encode().unwrap(), vec![0]);
        assert_eq!(
            ShortTicketExt::decode(&[0, 7, 7]).unwrap(),
            (empty, [7, 7].as_slice())
        );

        let region = ShortTicketExt {
            friend_request_work_bits: Some(12),
            ..ShortTicketExt::default()
        };
        let mut bytes = region.encode().unwrap();
        bytes.push(9);
        assert_eq!(
            ShortTicketExt::decode(&bytes).unwrap(),
            (region, [9].as_slice())
        );
    }

    #[test]
    fn a_difficulty_out_of_range_or_an_unknown_critical_field_is_refused() {
        for bits in [0, MAX_REQUEST_WORK_BITS + 1] {
            let region = ShortTicketExt {
                friend_request_work_bits: Some(bits),
                ..ShortTicketExt::default()
            };
            assert_eq!(region.encode(), Err(ShortTicketExtError));
        }
        // Field 2 holding 0: the canonical form never carries it.
        assert_eq!(
            ShortTicketExt::decode(&[3, 2, 1, 0]),
            Err(ShortTicketExtError)
        );
        // Field 3 is critical and unknown here; field 4 is ignorable and kept.
        assert_eq!(
            ShortTicketExt::decode(&[3, 3, 1, 0]),
            Err(ShortTicketExtError)
        );
        let (ignorable, rest) = ShortTicketExt::decode(&[3, 4, 1, 0]).unwrap();
        assert!(rest.is_empty());
        assert_eq!(ignorable.unknown.len(), 1);
    }

    #[test]
    fn a_space_code_end_round_trips_never_included() {
        for ends in [0, 1_700_000_000_000] {
            let region = ShortTicketExt {
                space_code_ends_at_ms: Some(ends),
                ..ShortTicketExt::default()
            };
            let bytes = region.encode().unwrap();
            assert_eq!(ShortTicketExt::decode(&bytes).unwrap(), (region, &[][..]));
        }
    }
}
