//! Proof of work on first contact (backlog item 7h).
//!
//! A challenge names what the work is bound to: BLAKE3 `derive_key` under the use's context
//! over its parts, each led by its length. One evaluation is Argon2id ([`WorkParams`]) with
//! the challenge as the password and a 16-byte nonce as the salt, 32 bytes out; its work is
//! the number of the output's leading zero bits. A solver tries nonces counting up from a
//! random start until one makes the difficulty, about `2^bits` evaluations; a verifier runs
//! one.
//!
//! Each use has its own context:
//! - a friend request to a stranger, bound to the sender and the recipient account, the
//!   request's id and the UTC day it was made ([`friend_request_work_challenge`]), at the
//!   difficulty the recipient published: work done for one request is never reused for
//!   another (L-05). The day bounds when work counts, not when it is made: a sender that picks
//!   its own request ids can still solve work for a future day ahead of time (F2, accepted as
//!   low: it buys nothing a sender could not get by solving the same work on that day);
//! - mailbox admission, bound to its store and exact signed offer
//!   ([`mailbox_work_challenge`]), which includes the purpose, writer and frozen body hash;
//! - a join through a Space's join link (6e E2), bound to the seed the link device handed
//!   out, the room, the link and the requester's account ([`join_link_work_challenge`]), at
//!   the difficulty the link device asked.

use std::sync::atomic::{AtomicBool, Ordering};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    request_work::{MAX_REQUEST_WORK_BITS, REQUEST_WORK_NONCE_BYTES, RequestWork},
    room_join_link::RoomJoinLinkWorkSeed,
};

use crate::EntropySource;

const FRIEND_REQUEST_CONTEXT: &str = "hub.friend-request-work.v1";
/// A friend request's work names the UTC day, in these, its request was made on.
const WORK_DAY_MS: u64 = 86_400_000;
const MAILBOX_WORK_CONTEXT: &str = "hub.mailbox.work-challenge.v1";
const JOIN_LINK_CONTEXT: &str = "hub.join-link-work.v1";
/// How many attempts a solver makes for each one the difficulty takes on average: missing a
/// solution in `64 * 2^bits` tries happens with odds of about `e^-64`.
const ATTEMPTS_PER_EXPECTED: u64 = 64;

/// What one evaluation costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkParams {
    memory_kib: u32,
    passes: u32,
}

impl WorkParams {
    /// Every use's evaluation: 1 MiB, one pass, about 2 ms on a desktop core. Calm, nothing is
    /// asked; 9 bits take about a second and 14 about half a minute.
    pub const STANDARD: Self = Self {
        memory_kib: 1024,
        passes: 1,
    };

    /// An evaluation of `memory_kib` (at least 8) and `passes`: tests use the smallest.
    #[must_use]
    pub const fn new(memory_kib: u32, passes: u32) -> Self {
        Self { memory_kib, passes }
    }
}

/// What the work is bound to (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkChallenge([u8; 32]);

/// The challenge of the friend request `request_id` from `sender` to `recipient`, made at
/// `created_at_ms` (Unix ms): its UTC day is what the work names.
#[must_use]
pub fn friend_request_work_challenge(
    sender: AccountId,
    recipient: AccountId,
    request_id: &[u8; 16],
    created_at_ms: u64,
) -> WorkChallenge {
    day_challenge(sender, recipient, request_id, created_at_ms / WORK_DAY_MS)
}

fn day_challenge(
    sender: AccountId,
    recipient: AccountId,
    request_id: &[u8; 16],
    day: u64,
) -> WorkChallenge {
    challenge(
        FRIEND_REQUEST_CONTEXT,
        &[
            sender.as_bytes(),
            recipient.as_bytes(),
            request_id,
            &day.to_be_bytes(),
        ],
    )
}

/// Whether `work` makes `bits` for the friend request `request_id` from `sender` to
/// `recipient` made at `created_at_ms`, its work naming that UTC day or one either side of it:
/// a sender solves before it signs the request, and a request may be made around midnight.
pub fn verify_friend_request_work(
    params: WorkParams,
    sender: AccountId,
    recipient: AccountId,
    request_id: &[u8; 16],
    created_at_ms: u64,
    work: &RequestWork,
    bits: u8,
) -> Result<bool, WorkError> {
    let day = created_at_ms / WORK_DAY_MS;
    let mut evaluator = WorkEvaluator::new(params)?;
    for candidate in [Some(day), day.checked_sub(1), day.checked_add(1)]
        .into_iter()
        .flatten()
    {
        let challenge = day_challenge(sender, recipient, request_id, candidate);
        if evaluator.work_bits(&challenge, work)? >= u32::from(bits) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Binds mailbox admission work to its store and exact signed canonical WorkOffer.
/// The typed mailbox verifier checks the offer and body before evaluating this challenge.
#[must_use]
pub fn mailbox_work_challenge(
    store: hub_core::mailbox::ids::StoreId,
    canonical_offer: &[u8],
) -> WorkChallenge {
    challenge(MAILBOX_WORK_CONTEXT, &[store.as_bytes(), canonical_offer])
}

/// The challenge of a join of `requester` to `room_id` through the link `link_operation_id`,
/// under the `seed` its link device asked it with.
#[must_use]
pub fn join_link_work_challenge(
    seed: &RoomJoinLinkWorkSeed,
    room_id: RoomId,
    link_operation_id: RoomOperationId,
    requester: AccountId,
) -> WorkChallenge {
    challenge(
        JOIN_LINK_CONTEXT,
        &[
            seed,
            room_id.as_bytes(),
            link_operation_id.as_bytes(),
            requester.as_bytes(),
        ],
    )
}

fn challenge(context: &str, parts: &[&[u8]]) -> WorkChallenge {
    let mut hasher = blake3::Hasher::new_derive_key(context);
    for part in parts {
        hasher.update(&(part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    WorkChallenge(*hasher.finalize().as_bytes())
}

/// Runs evaluations of one [`WorkParams`], reusing its memory.
pub struct WorkEvaluator {
    argon: Argon2<'static>,
    blocks: Vec<Block>,
}

impl WorkEvaluator {
    pub fn new(params: WorkParams) -> Result<Self, WorkError> {
        let params = Params::new(params.memory_kib, params.passes, 1, Some(32))
            .map_err(|_| WorkError::Unavailable)?;
        let block_count = params.block_count();
        let mut blocks = Vec::new();
        blocks
            .try_reserve_exact(block_count)
            .map_err(|_| WorkError::Unavailable)?;
        blocks.resize(block_count, Block::default());
        Ok(Self {
            argon: Argon2::new(Algorithm::Argon2id, Version::V0x13, params),
            blocks,
        })
    }

    /// The leading zero bits `work` makes with `challenge`.
    pub fn work_bits(
        &mut self,
        challenge: &WorkChallenge,
        work: &RequestWork,
    ) -> Result<u32, WorkError> {
        let mut output = [0_u8; 32];
        self.argon
            .hash_password_into_with_memory(
                &challenge.0,
                &work.nonce,
                &mut output,
                self.blocks.as_mut_slice(),
            )
            .map_err(|_| WorkError::Unavailable)?;
        Ok(leading_zero_bits(&output))
    }
}

/// Whether `work` makes at least `difficulty_bits` with `challenge`: one evaluation.
pub fn verify_work(
    params: WorkParams,
    challenge: &WorkChallenge,
    work: &RequestWork,
    difficulty_bits: u8,
) -> Result<bool, WorkError> {
    Ok(WorkEvaluator::new(params)?.work_bits(challenge, work)? >= u32::from(difficulty_bits))
}

/// Finds work of at least `difficulty_bits` (at most [`MAX_REQUEST_WORK_BITS`]) for
/// `challenge`, counting nonces up from a random start; `None` once `cancel` is set, or in
/// the vanishing case that every attempt the difficulty allows misses.
pub fn solve_work(
    params: WorkParams,
    challenge: &WorkChallenge,
    difficulty_bits: u8,
    entropy: &mut impl EntropySource,
    cancel: &AtomicBool,
) -> Result<Option<RequestWork>, WorkError> {
    if difficulty_bits > MAX_REQUEST_WORK_BITS {
        return Err(WorkError::TooHard);
    }
    let mut start = [0_u8; REQUEST_WORK_NONCE_BYTES];
    entropy
        .fill(&mut start)
        .map_err(|_| WorkError::EntropyUnavailable)?;
    let start = u128::from_le_bytes(start);
    let mut evaluator = WorkEvaluator::new(params)?;
    let attempts = ATTEMPTS_PER_EXPECTED << difficulty_bits;
    for attempt in 0..attempts {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let work = RequestWork {
            nonce: start.wrapping_add(u128::from(attempt)).to_le_bytes(),
        };
        if evaluator.work_bits(challenge, &work)? >= u32::from(difficulty_bits) {
            return Ok(Some(work));
        }
    }
    Ok(None)
}

fn leading_zero_bits(bytes: &[u8]) -> u32 {
    let mut bits = 0;
    for byte in bytes {
        bits += byte.leading_zeros();
        if *byte != 0 {
            break;
        }
    }
    bits
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorkError {
    #[error("the proof-of-work evaluation is unavailable")]
    Unavailable,
    #[error("the difficulty is past the most a sender is asked")]
    TooHard,
    #[error("entropy is unavailable")]
    EntropyUnavailable,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntropyError;

    /// The smallest evaluation Argon2id allows, so the tests stay fast.
    const TINY: WorkParams = WorkParams::new(8, 1);
    const REQUEST: [u8; 16] = [7; 16];
    /// 2026-11-12 12:00 UTC.
    const AT: u64 = 1_794_484_800_000;

    struct Fixed(u8);

    impl EntropySource for Fixed {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            Ok(())
        }
    }

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn solved(challenge: &WorkChallenge, bits: u8) -> RequestWork {
        solve_work(
            TINY,
            challenge,
            bits,
            &mut Fixed(3),
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn solved_work_verifies_at_its_difficulty_and_not_far_above() {
        let challenge = friend_request_work_challenge(account(1), account(2), &REQUEST, AT);
        let work = solved(&challenge, 6);
        assert!(verify_work(TINY, &challenge, &work, 6).unwrap());
        assert!(verify_work(TINY, &challenge, &work, 0).unwrap());
        let made = WorkEvaluator::new(TINY)
            .unwrap()
            .work_bits(&challenge, &work)
            .unwrap();
        assert!(made >= 6);
        let past = u8::try_from(made + 1).unwrap();
        assert!(!verify_work(TINY, &challenge, &work, past).unwrap());
    }

    #[test]
    fn work_bound_to_another_recipient_or_sender_is_refused() {
        let challenge = friend_request_work_challenge(account(1), account(2), &REQUEST, AT);
        let work = solved(&challenge, 8);
        let elsewhere = [
            friend_request_work_challenge(account(1), account(3), &REQUEST, AT),
            friend_request_work_challenge(account(4), account(2), &REQUEST, AT),
            friend_request_work_challenge(account(2), account(1), &REQUEST, AT),
        ];
        // One in 256 nonces makes 8 bits by chance; these fixed ones do not.
        for other in elsewhere {
            assert!(!verify_work(TINY, &other, &work, 8).unwrap());
        }
    }

    /// L-05: a friend request's work names its request id and the UTC day it was made; work
    /// for another request id, or for a day two away, is refused, while a day either side of
    /// the request's own is let in.
    #[test]
    fn a_pow_for_another_request_id_or_day_is_refused() {
        const DAY: u64 = 86_400_000;
        let challenge = friend_request_work_challenge(account(1), account(2), &REQUEST, AT);
        let work = solved(&challenge, 8);
        let verify = |request_id: &[u8; 16], created_at_ms: u64| {
            verify_friend_request_work(
                TINY,
                account(1),
                account(2),
                request_id,
                created_at_ms,
                &work,
                8,
            )
            .unwrap()
        };
        assert!(verify(&REQUEST, AT));
        assert!(
            verify(&REQUEST, AT + DAY),
            "solved the day before it was signed"
        );
        assert!(verify(&REQUEST, AT - DAY));
        // One in 256 nonces makes 8 bits by chance per day tried; these fixed ones do not.
        assert!(!verify(&[8; 16], AT), "another request's work");
        assert!(!verify(&REQUEST, AT + 2 * DAY), "work made two days off");
        assert!(!verify(&REQUEST, AT - 2 * DAY));
    }

    #[test]
    fn friend_request_challenge_matches_its_golden_vector() {
        let value = friend_request_work_challenge(account(1), account(2), &REQUEST, AT);
        assert_eq!(
            data_encoding::HEXLOWER.encode(&value.0),
            "7fcbcdc18a12b2e6f8929cfa3dc94f32e80304bb3508071d97fd7f3ef283aee6"
        );
        assert_eq!(
            value,
            friend_request_work_challenge(account(1), account(2), &REQUEST, AT + 1_000),
            "the same UTC day"
        );
    }

    #[test]
    fn a_join_link_challenge_binds_seed_room_link_and_requester() {
        let room = RoomId::from_bytes([5; 32]);
        let link = RoomOperationId::from_bytes([6; 32]);
        let challenge = join_link_work_challenge(&[7; 32], room, link, account(1));
        let work = solved(&challenge, 8);
        assert!(verify_work(TINY, &challenge, &work, 8).unwrap());
        let elsewhere = [
            join_link_work_challenge(&[8; 32], room, link, account(1)),
            join_link_work_challenge(&[7; 32], RoomId::from_bytes([9; 32]), link, account(1)),
            join_link_work_challenge(
                &[7; 32],
                room,
                RoomOperationId::from_bytes([9; 32]),
                account(1),
            ),
            join_link_work_challenge(&[7; 32], room, link, account(2)),
        ];
        // One in 256 nonces makes 8 bits by chance; these fixed ones do not.
        for other in elsewhere {
            assert!(!verify_work(TINY, &other, &work, 8).unwrap());
        }
    }

    #[test]
    fn a_cancelled_or_too_hard_solve_stops() {
        let challenge = friend_request_work_challenge(account(1), account(2), &REQUEST, AT);
        assert_eq!(
            solve_work(TINY, &challenge, 12, &mut Fixed(3), &AtomicBool::new(true)),
            Ok(None)
        );
        assert_eq!(
            solve_work(
                TINY,
                &challenge,
                MAX_REQUEST_WORK_BITS + 1,
                &mut Fixed(3),
                &AtomicBool::new(false)
            ),
            Err(WorkError::TooHard)
        );
    }

    #[test]
    fn leading_zero_bits_count_across_bytes() {
        assert_eq!(leading_zero_bits(&[0x80, 0]), 0);
        assert_eq!(leading_zero_bits(&[0x01, 0xff]), 7);
        assert_eq!(leading_zero_bits(&[0, 0x10]), 11);
        assert_eq!(leading_zero_bits(&[0, 0]), 16);
    }

    #[test]
    fn mailbox_offer_challenge_matches_independent_length_framing_vector() {
        let store = hub_core::mailbox::ids::StoreId::from_bytes([17; 16]);
        let value = mailbox_work_challenge(store, &[1, 2, 3]);
        assert_eq!(
            data_encoding::HEXLOWER.encode(&value.0),
            "2cdb443e24f9b76b0eec8818578075a7b7ebe7e742f27a949c018859208c9277"
        );
        assert_ne!(value, mailbox_work_challenge(store, &[1, 2, 4]));
        assert_ne!(
            value,
            mailbox_work_challenge(
                hub_core::mailbox::ids::StoreId::from_bytes([18; 16]),
                &[1, 2, 3]
            )
        );
    }
}
