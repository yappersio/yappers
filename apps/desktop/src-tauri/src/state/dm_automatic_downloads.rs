//! Which files of direct messages may be fetched again without anyone asking
//! (`hub_app::DmAutomaticDownload`).
//!
//! The reader's photo choice (Settings, Downloads) and the phone's transport are the webview's to
//! know: it reports what they come to, [`DmPhotoDownloads`], when it starts and whenever one of
//! them changes. It is held for this run of the app only, and until the webview has spoken
//! nothing is fetched automatically. The host adds what it knows itself: a locked chat, whose
//! files the webview could not ask for either, and whether the other account is a friend.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use hub_app::{DmAutomaticDownload, HubApp};
use hub_core::ids::AccountId;
use serde::Deserialize;

use super::{DesktopState, chat_lock::DesktopChatLock};

/// What the photo choice and the transport come to now.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DmPhotoDownloads {
    /// Every photo waits for a tap.
    Off,
    /// The choice allows them, this transport does not (a phone off Wi-Fi, or offline).
    Paused,
    /// Photos of friends.
    Friends,
    Everyone,
}

/// The last report, [`DmPhotoDownloads::Paused`] until the first.
pub(super) struct DmPhotoChoice(AtomicU8);

impl Default for DmPhotoChoice {
    fn default() -> Self {
        Self(AtomicU8::new(DmPhotoDownloads::Paused as u8))
    }
}

impl DmPhotoChoice {
    fn set(&self, choice: DmPhotoDownloads) -> bool {
        self.0.swap(choice as u8, Ordering::AcqRel) != choice as u8
    }

    fn get(&self) -> DmPhotoDownloads {
        [
            DmPhotoDownloads::Off,
            DmPhotoDownloads::Paused,
            DmPhotoDownloads::Friends,
            DmPhotoDownloads::Everyone,
        ][usize::from(self.0.load(Ordering::Acquire))]
    }
}

/// The rule itself: whether a photo of the conversation with `peer` may be fetched now.
/// `friend` is `None` while this account's own view is being rebuilt.
fn automatic_download(
    choice: DmPhotoDownloads,
    chat_locked: bool,
    friend: Option<bool>,
) -> DmAutomaticDownload {
    match (choice, friend) {
        (DmPhotoDownloads::Off, _) | (DmPhotoDownloads::Friends, Some(false)) => {
            DmAutomaticDownload::Never
        }
        (DmPhotoDownloads::Paused, _) | (DmPhotoDownloads::Friends, None) => {
            DmAutomaticDownload::NotNow
        }
        _ if chat_locked => DmAutomaticDownload::NotNow,
        (DmPhotoDownloads::Friends | DmPhotoDownloads::Everyone, _) => DmAutomaticDownload::Allowed,
    }
}

fn is_friend(app: &HubApp, peer: AccountId) -> Option<bool> {
    let local = app.store().local_identity().ok()??.account_id();
    app.store()
        .account_views()
        .accepted_contact_status(local, peer)
        .ok()?
}

impl DesktopState {
    /// Installs the rule in the app: every automatic retry of a direct message's file asks it.
    pub(super) fn install_dm_automatic_download_rule(&self) {
        // Weak: the app holds the rule.
        let app = Arc::downgrade(&self.app);
        let choice = Arc::clone(&self.dm_photo_choice);
        let chat_lock: Arc<DesktopChatLock> = Arc::clone(&self.chat_lock);
        self.app.set_dm_automatic_download_rule(move |peer| {
            app.upgrade().map_or(DmAutomaticDownload::NotNow, |app| {
                automatic_download(
                    choice.get(),
                    chat_lock.blocks(&app, hub_store::ChatLockTarget::dm(peer)),
                    is_friend(&app, peer),
                )
            })
        });
    }

    /// The webview's report of the reader's photo choice and the transport. A changed one is
    /// asked at once by every file that waits.
    pub fn set_dm_photo_downloads(&self, choice: DmPhotoDownloads) {
        if self.dm_photo_choice.set(choice) {
            self.app.dm_automatic_download_rule_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_fetched_before_the_webview_has_spoken() {
        assert_eq!(DmPhotoChoice::default().get(), DmPhotoDownloads::Paused);
        let choice = DmPhotoChoice::default();
        for reported in [
            DmPhotoDownloads::Off,
            DmPhotoDownloads::Friends,
            DmPhotoDownloads::Everyone,
            DmPhotoDownloads::Paused,
        ] {
            assert!(choice.set(reported));
            assert!(!choice.set(reported), "the same report changes nothing");
            assert_eq!(choice.get(), reported);
        }
    }

    #[test]
    fn the_rule_follows_the_choice_the_friendship_and_the_chat_lock() {
        use DmAutomaticDownload::{Allowed, Never, NotNow};
        use DmPhotoDownloads::{Everyone, Friends, Off, Paused};
        for (choice, locked, friend, rule) in [
            (Off, false, Some(true), Never),
            (Paused, false, Some(true), NotNow),
            (Friends, false, Some(true), Allowed),
            (Friends, false, Some(false), Never),
            (Friends, false, None, NotNow),
            (Friends, true, Some(true), NotNow),
            (Everyone, false, Some(false), Allowed),
            (Everyone, true, Some(true), NotNow),
        ] {
            assert_eq!(
                automatic_download(choice, locked, friend),
                rule,
                "{choice:?}, locked {locked}, friend {friend:?}"
            );
        }
    }
}
