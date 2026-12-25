//! Test round 0.0.1 #3: when each friend last answered this device over a live
//! direct link. Space presence is the only signed online evidence, so a friend
//! who shares no Space with this account showed offline while chatting live.
//! An authenticated packet the friend sent directly, or the friend's receipt
//! for a direct send, proves the friend's app ran at that moment; the contact
//! read counts it as online for [`DIRECT_CONTACT_ONLINE_MS`] after it. The
//! device that answered is kept beside it the same way: one answering after a
//! silence wakes the files that wait for it (`crate::dm_attachment_retries`).
//! Memory only, never stored or sent; a mailbox copy never counts.
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

use hub_core::{
    ids::{AccountId, DeviceId},
    limits::PRESENCE_RENEWAL_MIN_MS,
};

use crate::HubApp;

/// How long a direct answer shows its friend online: as long as a Space
/// presence state of the shortest renewal lives.
pub(crate) const DIRECT_CONTACT_ONLINE_MS: u64 = PRESENCE_RENEWAL_MIN_MS * 5 / 2;

/// The last direct answer of each friend, by local account and friend.
#[derive(Default)]
pub(crate) struct DirectContacts {
    seen: Mutex<BTreeMap<(AccountId, AccountId), u64>>,
    /// The last direct answer of each friend's device, by its generation.
    devices: Mutex<BTreeMap<(DeviceId, u32), u64>>,
}

impl DirectContacts {
    /// `peer` answered `local` directly at `now_ms`; whether it had not
    /// within the window before (it connected). Answers past the window go,
    /// so the book holds only friends that answered within it.
    pub(crate) fn record(&self, local: AccountId, peer: AccountId, now_ms: u64) -> bool {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|_, at| now_ms.saturating_sub(*at) < DIRECT_CONTACT_ONLINE_MS);
        let connected = !seen.contains_key(&(local, peer));
        let at = seen.entry((local, peer)).or_insert(now_ms);
        *at = (*at).max(now_ms);
        connected
    }

    /// A friend's `device` answered directly at `now_ms`; whether it had not within the window
    /// before. Answers past the window go.
    fn record_device(&self, device: (DeviceId, u32), now_ms: u64) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        devices.retain(|_, at| now_ms.saturating_sub(*at) < DIRECT_CONTACT_ONLINE_MS);
        let last = devices.insert(device, now_ms);
        last.is_none()
    }

    /// Whether a friend's `device` answered directly within the window before `now_ms`.
    pub(crate) fn device_answered(&self, device: (DeviceId, u32), now_ms: u64) -> bool {
        self.devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&device)
            .is_some_and(|at| now_ms.saturating_sub(*at) < DIRECT_CONTACT_ONLINE_MS)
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
    /// `peer`'s `device` answered `local` directly at `now_ms` (see [`DirectContacts`]).
    /// A friend that connects is asked for a missing profile card (#58), and a device that
    /// connects for the files waiting for it.
    pub(crate) fn note_direct_contact(
        &self,
        local: AccountId,
        peer: AccountId,
        device: (DeviceId, u32),
        now_ms: u64,
    ) {
        if self.direct_contacts.record(local, peer, now_ms) {
            self.ask_profile_card(local, peer, crate::profile_card_asks::AskReason::Connect);
        }
        if self.direct_contacts.record_device(device, now_ms) {
            crate::dm_attachment_retries::friend_connected(self, peer);
        }
    }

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

    /// #58: a friend connects on its first direct answer, and again on one after a silence as
    /// long as the window; answers within it are the same connection.
    #[test]
    fn a_friend_connects_on_its_first_answer_and_after_a_silence() {
        let book = DirectContacts::default();
        let (local, peer) = (account(1), account(2));
        assert!(book.record(local, peer, 1_000));
        assert!(!book.record(local, peer, 2_000));
        assert!(book.record(account(3), peer, 2_000));
        assert!(book.record(local, peer, 2_000 + DIRECT_CONTACT_ONLINE_MS));
    }

    /// A friend's second device connects on its own first answer, although the first one
    /// already shows the friend online.
    #[test]
    fn each_device_of_a_friend_connects_on_its_own_first_answer() {
        let book = DirectContacts::default();
        let device = |byte: u8| (DeviceId::from_bytes([byte; DeviceId::BYTE_LEN]), 1);
        assert!(book.record_device(device(1), 1_000));
        assert!(!book.record_device(device(1), 2_000));
        assert!(!book.device_answered(device(2), 2_000));
        assert!(book.record_device(device(2), 2_000));
        let silent = 2_000 + DIRECT_CONTACT_ONLINE_MS;
        assert!(book.device_answered(device(1), silent - 1));
        assert!(!book.device_answered(device(1), silent));
        assert!(book.record_device(device(1), silent));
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
