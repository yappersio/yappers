//! Test round 0.0.1 #3: when each friend last answered this device over a live
//! direct link. Space presence is the only signed online evidence, so a friend
//! who shares no Space with this account showed offline while chatting live.
//! An authenticated packet the friend sent directly, or the friend's receipt
//! for a direct send, proves the friend's app ran at that moment; the contact
//! read counts it as online for [`DIRECT_CONTACT_ONLINE_MS`] after it. Memory
//! only, never stored or sent; a mailbox copy never counts.
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

use hub_core::{ids::AccountId, limits::PRESENCE_RENEWAL_MIN_MS};

use crate::HubApp;

/// How long a direct answer shows its friend online: as long as a Space
/// presence state of the shortest renewal lives.
pub(crate) const DIRECT_CONTACT_ONLINE_MS: u64 = PRESENCE_RENEWAL_MIN_MS * 5 / 2;

/// The last direct answer of each friend, by local account and friend.
#[derive(Default)]
pub(crate) struct DirectContacts {
    seen: Mutex<BTreeMap<(AccountId, AccountId), u64>>,
}

impl DirectContacts {
    /// `peer` answered `local` directly at `now_ms`. Answers past the window
    /// go, so the book holds only friends that answered within it.
    pub(crate) fn record(&self, local: AccountId, peer: AccountId, now_ms: u64) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|_, at| now_ms.saturating_sub(*at) < DIRECT_CONTACT_ONLINE_MS);
        let at = seen.entry((local, peer)).or_insert(now_ms);
        *at = (*at).max(now_ms);
    }

    /// Until when `peer`'s last direct answer to `local` shows it online,
    /// when that is after `now_ms`.
    pub(crate) fn online_until(
        &self,
        local: AccountId,
        peer: AccountId,
        now_ms: u64,
    ) -> Option<u64> {
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.get(&(local, peer))
            .map(|at| at.saturating_add(DIRECT_CONTACT_ONLINE_MS))
            .filter(|until| now_ms < *until)
    }
}

impl HubApp {
    /// Until when `peer` counts as online to `local` from its last direct
    /// answer (see [`DirectContacts`]), when that is after `now_ms`.
    #[must_use]
    pub fn direct_contact_online_until(
        &self,
        local: AccountId,
        peer: AccountId,
        now_ms: u64,
    ) -> Option<u64> {
        self.direct_contacts.online_until(local, peer, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    #[test]
    fn a_direct_answer_shows_its_friend_online_for_the_window_only() {
        let book = DirectContacts::default();
        let (local, peer) = (account(1), account(2));
        assert_eq!(book.online_until(local, peer, 1_000), None);
        book.record(local, peer, 1_000);
        let until = 1_000 + DIRECT_CONTACT_ONLINE_MS;
        assert_eq!(book.online_until(local, peer, 1_000), Some(until));
        assert_eq!(book.online_until(local, peer, until - 1), Some(until));
        assert_eq!(book.online_until(local, peer, until), None);
        // Another local account never borrows the answer.
        assert_eq!(book.online_until(account(3), peer, 1_000), None);
        // An older answer arriving late never moves the window back.
        book.record(local, peer, 5_000);
        book.record(local, peer, 2_000);
        let until = 5_000 + DIRECT_CONTACT_ONLINE_MS;
        assert_eq!(book.online_until(local, peer, 5_000), Some(until));
    }

    #[test]
    fn answers_past_the_window_leave_the_book() {
        let book = DirectContacts::default();
        let local = account(1);
        book.record(local, account(2), 1_000);
        book.record(local, account(3), 1_000 + DIRECT_CONTACT_ONLINE_MS);
        let seen = book.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen.contains_key(&(local, account(3))));
    }
}
