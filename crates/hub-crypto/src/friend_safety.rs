//! The optional "is this really my friend?" safety words.
//!
//! Each account has its own words, from its account id alone. The id is the account's root public
//! key, and device keys are certified by the root, so a middle person would have to show a key
//! whose words match on each side. The screen shows the local account's row and the friend's row;
//! both people compare both rows. Nothing is stored, sent, or signed; a matched pair is only a
//! local mark on the device that compared it.

use hub_core::ids::AccountId;

use crate::pairing::comparison_words_from_bytes;

/// How many words one account's row holds.
pub const FRIEND_SAFETY_WORDS: usize = 6;
/// The bits one word of the shared 2048-word list names.
pub const FRIEND_SAFETY_WORD_BITS: usize = 11;
/// The bits one account's six words name: 66. A middle person needs a second preimage of this
/// size for each displayed row, about 2^66 candidate keys per side and 2^67 for both sides, plus
/// the stretching cost below; there is no birthday shortcut because every row's target is fixed.
pub const FRIEND_SAFETY_ENTROPY_BITS: usize = FRIEND_SAFETY_WORDS * FRIEND_SAFETY_WORD_BITS;
/// The domain-separated label one account's id is hashed under.
pub const FRIEND_SAFETY_WORDS_LABEL: &str = "hub.friend-safety-words.v1.account";
/// Sequential BLAKE3 rounds after the account id's first derive. Each candidate a grinder tries
/// pays this many extra hashes. Chosen to stay under 50 ms on a phone: the lane's Windows desktop
/// measured about 16 ms per derivation in a debug test build, and the two rows of one dialog cost
/// two derivations.
pub const FRIEND_SAFETY_STRETCH_ROUNDS: u32 = 100_000;

/// The words of one account, from its account id alone. Deterministic for the same id.
#[must_use]
pub fn friend_safety_account_words(account_id: AccountId) -> [&'static str; FRIEND_SAFETY_WORDS] {
    comparison_words_from_bytes(&stretched_account_key(account_id))
}

/// The two rows one person compares: their own account's words and the friend's account's words.
/// The friend sees the same two rows with the opposite side's label.
#[must_use]
pub fn friend_safety_rows(
    account_id: AccountId,
    peer_account_id: AccountId,
) -> (
    [&'static str; FRIEND_SAFETY_WORDS],
    [&'static str; FRIEND_SAFETY_WORDS],
) {
    (
        friend_safety_account_words(account_id),
        friend_safety_account_words(peer_account_id),
    )
}

fn stretched_account_key(account_id: AccountId) -> [u8; 32] {
    let mut state = blake3::derive_key(FRIEND_SAFETY_WORDS_LABEL, account_id.as_bytes());
    for round in 0..FRIEND_SAFETY_STRETCH_ROUNDS {
        let mut hasher = blake3::Hasher::new_derive_key(FRIEND_SAFETY_WORDS_LABEL);
        hasher.update(&state);
        hasher.update(&round.to_le_bytes());
        state = *hasher.finalize().as_bytes();
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(last: u8) -> AccountId {
        AccountId::from_bytes([last; 32])
    }

    /// The local row is exactly the row the other side sees for that same account.
    #[test]
    fn own_row_matches_what_the_friend_sees_as_that_person() {
        let a = account(1);
        let b = account(2);
        let (a_own, a_peer) = friend_safety_rows(a, b);
        let (b_own, b_peer) = friend_safety_rows(b, a);
        assert_eq!(a_own, b_peer);
        assert_eq!(a_peer, b_own);
    }

    /// Changing one account changes only that account's row.
    #[test]
    fn changing_one_account_changes_only_its_row() {
        let a = account(1);
        let b = account(2);
        let (own, peer) = friend_safety_rows(a, b);
        let (same_own, changed_peer) = friend_safety_rows(a, account(3));
        assert_eq!(own, same_own);
        assert_ne!(peer, changed_peer);

        let (changed_own, same_peer) = friend_safety_rows(account(3), b);
        assert_ne!(own, changed_own);
        assert_eq!(peer, same_peer);
    }

    /// The same account id always gives the same row.
    #[test]
    fn derivation_is_deterministic() {
        let a = account(1);
        assert_eq!(
            friend_safety_account_words(a),
            friend_safety_account_words(a)
        );
        assert_eq!(
            friend_safety_rows(a, account(2)),
            friend_safety_rows(a, account(2))
        );
    }

    /// The rows a fixed account names are frozen, so every build shows the same check.
    #[test]
    fn words_vectors_are_frozen() {
        assert_eq!(
            friend_safety_account_words(account(1)),
            ["genius", "ethics", "govern", "alone", "cluster", "practice"]
        );
        assert_eq!(
            friend_safety_account_words(account(2)),
            ["program", "buddy", "ice", "pledge", "repeat", "eight"]
        );
    }

    /// Six words carry 66 bits per side: the shared list has 2048 words and each names 11 bits.
    #[test]
    fn words_carry_sixty_six_bits_per_side() {
        assert_eq!(FRIEND_SAFETY_WORDS, 6);
        assert_eq!(FRIEND_SAFETY_WORD_BITS, 11);
        assert_eq!(FRIEND_SAFETY_ENTROPY_BITS, 66);
        assert_eq!(
            crate::pairing::pairing_comparison_word_list().len(),
            1 << 11
        );
    }
}
