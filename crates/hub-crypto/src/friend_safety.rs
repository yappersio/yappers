//! The optional "is this really my friend?" safety words.
//!
//! Both people derive the same words from the two account ids alone: the ids are the accounts'
//! root public keys, and device keys are certified by the root, so a person in the middle would
//! have to swap an account id to change them. Nothing is stored, sent, or signed; a matched pair
//! is only a local mark on the device that compared it.

use hub_core::ids::AccountId;

use crate::pairing::comparison_words_from_bytes;

/// How many words both people compare.
pub const FRIEND_SAFETY_WORDS: usize = 6;
/// The bits one word of the shared 2048-word list names.
pub const FRIEND_SAFETY_WORD_BITS: usize = 11;
/// The bits six words name: 66, and the work a person in the middle must do to match a pair.
pub const FRIEND_SAFETY_ENTROPY_BITS: usize = FRIEND_SAFETY_WORDS * FRIEND_SAFETY_WORD_BITS;
/// The domain-separated label the two sorted account ids are hashed under.
pub const FRIEND_SAFETY_WORDS_LABEL: &str = "hub.friend-safety-words.v1";

/// The safety words two accounts see, in the same order on both sides.
///
/// The ids are sorted before hashing, so `(a, b)` and `(b, a)` are the same input.
#[must_use]
pub fn friend_safety_words(
    left: AccountId,
    right: AccountId,
) -> [&'static str; FRIEND_SAFETY_WORDS] {
    let (first, second) = if left.as_bytes() <= right.as_bytes() {
        (left, right)
    } else {
        (right, left)
    };
    let mut material = [0_u8; AccountId::BYTE_LEN * 2];
    material[..AccountId::BYTE_LEN].copy_from_slice(first.as_bytes());
    material[AccountId::BYTE_LEN..].copy_from_slice(second.as_bytes());
    let digest = blake3::derive_key(FRIEND_SAFETY_WORDS_LABEL, &material);
    comparison_words_from_bytes(&digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(last: u8) -> AccountId {
        AccountId::from_bytes([last; 32])
    }

    /// Both sides derive the same words whatever order they pass the ids in.
    #[test]
    fn words_are_symmetric_for_either_order() {
        let a = account(1);
        let b = account(2);
        assert_eq!(friend_safety_words(a, b), friend_safety_words(b, a));
    }

    /// Changing either account id changes the words.
    #[test]
    fn words_change_with_either_id() {
        let a = account(1);
        let b = account(2);
        let base = friend_safety_words(a, b);
        assert_ne!(base, friend_safety_words(account(3), b));
        assert_ne!(base, friend_safety_words(a, account(3)));
    }

    /// The words a fixed pair names are frozen, so every build shows the same check.
    #[test]
    fn words_vector_is_frozen() {
        assert_eq!(
            friend_safety_words(account(1), account(2)),
            ["nerve", "plug", "elephant", "nurse", "insect", "display"]
        );
    }

    /// Six words carry 66 bits: the shared list has 2048 words and each names 11 bits.
    #[test]
    fn words_carry_sixty_six_bits() {
        assert_eq!(FRIEND_SAFETY_WORDS, 6);
        assert_eq!(FRIEND_SAFETY_WORD_BITS, 11);
        assert_eq!(FRIEND_SAFETY_ENTROPY_BITS, 66);
        assert_eq!(
            crate::pairing::pairing_comparison_word_list().len(),
            1 << 11
        );
    }
}
