//! Friend safety words use cases: the six words two accounts derive from their ids, and the
//! device-local "verified" mark for one friend. Nothing here is authored, signed, sent or synced.

use hub_core::ids::AccountId;
use hub_crypto::friend_safety::{FRIEND_SAFETY_WORDS, friend_safety_words};
use hub_store::StoreError;

use crate::HubApp;

/// What a friend's safety words dialog shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendSafetyStatus {
    /// The words both sides derive, in the same order.
    pub words: [&'static str; FRIEND_SAFETY_WORDS],
    /// Whether this device marked the friend verified.
    pub verified: bool,
}

impl HubApp {
    /// The safety words for `peer_account_id` and this account, with this device's mark.
    pub fn friend_safety_status(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<FriendSafetyStatus, StoreError> {
        Ok(FriendSafetyStatus {
            words: friend_safety_words(account_id, peer_account_id),
            verified: self
                .store()
                .friend_safety()
                .try_verified_at(account_id, peer_account_id)?
                .is_some(),
        })
    }

    /// Marks the friend verified (at `verified_at_ms`) or removes the mark, and answers with the
    /// status as stored.
    pub fn set_friend_safety_verified(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        verified: bool,
        verified_at_ms: u64,
    ) -> Result<FriendSafetyStatus, StoreError> {
        if verified {
            self.store().friend_safety().mark_verified(
                account_id,
                peer_account_id,
                verified_at_ms,
            )?;
        } else {
            self.store()
                .friend_safety()
                .clear_verified(account_id, peer_account_id)?;
        }
        self.friend_safety_status(account_id, peer_account_id)
    }
}
