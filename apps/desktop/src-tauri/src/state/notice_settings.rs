//! The account's own notice policy and language, saved for its light runtime.
//!
//! An inactive account keeps a light runtime that raises system notices on this machine, so it
//! must follow that account's settings, not the one the page has open. The page writes the
//! policy and the notice language here whenever it saves them; the light runtime reads the same
//! per-slot file before it starts its watchers. A missing file is the default: direct-message
//! notices are on, content shows, and the system language applies. A file that exists but cannot
//! be read (damaged, or written by a newer app) may have turned content off, so it reads as the
//! default with content hidden until the page saves again. A light runtime only serves
//! direct messages and calls, so "direct" is the only open policy it can use.

use std::{collections::BTreeMap, io, path::Path, sync::Mutex};

use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

use super::settings_file::{read_settings_file_with_limit, write_settings_file};

/// The per-slot settings file: `notice-settings.json` in the slot's data directory.
pub(crate) const NOTICE_SETTINGS_FILE: &str = "notice-settings.json";
/// The bound on one read; a policy is a few booleans and a bounded mute list.
const MAX_BYTES: u64 = 256 * 1_024;
/// The most muted chats a policy may carry; 1024 keys of the 200-byte bound stay under
/// [`MAX_BYTES`], and the webview stores at most 512.
const MAX_MUTED_CHATS: usize = 1_024;
const MAX_CHAT_KEY: usize = 200;

/// Which notices an account allows. The light runtime serves direct messages and calls only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NoticePolicy {
    /// No system notices; unread counts still move.
    None,
    /// Direct messages and calls only, the light runtime's whole scope.
    #[default]
    Direct,
}

/// The language the account's notices use. Only the shipped catalogs exist here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NoticeLanguage {
    En,
    Tr,
    De,
    Es,
    Fr,
    #[serde(rename = "pt-BR")]
    PtBr,
}

impl NoticeLanguage {
    #[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
    pub(crate) const fn incoming_call(self) -> &'static str {
        match self {
            Self::En => "Incoming call",
            Self::Tr => "Gelen arama",
            Self::De => "Eingehender Anruf",
            Self::Es => "Llamada entrante",
            Self::Fr => "Appel entrant",
            Self::PtBr => "Chamada recebida",
        }
    }

    #[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
    pub(crate) const fn incoming_video_call(self) -> &'static str {
        match self {
            Self::En => "Incoming video call",
            Self::Tr => "Görüntülü arama",
            Self::De => "Eingehender Videoanruf",
            Self::Es => "Videollamada entrante",
            Self::Fr => "Appel vidéo entrant",
            Self::PtBr => "Chamada de vídeo recebida",
        }
    }

    #[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
    /// A notice whose content is off says only that there is a new message.
    pub(crate) const fn new_message(self) -> &'static str {
        match self {
            Self::En => "New message",
            Self::Tr => "Yeni mesaj",
            Self::De => "Neue Nachricht",
            Self::Es => "Nuevo mensaje",
            Self::Fr => "Nouveau message",
            Self::PtBr => "Nova mensagem",
        }
    }
}

/// One account's notice settings, as the page saves them and its light runtime reads them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AccountNoticeSettings {
    pub(crate) policy: NoticePolicy,
    pub(crate) show_content: bool,
    /// Timed chat mutes by chat key (`dm:<peer>` or `group:<id>`), ending at Unix milliseconds.
    #[serde(default)]
    pub(crate) muted_until: BTreeMap<String, u64>,
    /// `None` follows the system language.
    #[serde(default)]
    pub(crate) language: Option<NoticeLanguage>,
}

impl Default for AccountNoticeSettings {
    fn default() -> Self {
        Self {
            policy: NoticePolicy::Direct,
            show_content: true,
            muted_until: BTreeMap::new(),
            language: None,
        }
    }
}

impl AccountNoticeSettings {
    #[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
    /// Whether this policy raises notices at all.
    pub(crate) fn notifies(&self) -> bool {
        self.policy == NoticePolicy::Direct
    }

    #[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
    /// Whether `chat` (`dm:<peer>` or `group:<id>`) is muted at `now_ms`.
    pub(crate) fn chat_muted(&self, chat: &str, now_ms: u64) -> bool {
        self.muted_until
            .get(chat)
            .is_some_and(|until| *until > now_ms)
    }

    #[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
    /// The account's own language, else the system's.
    pub(crate) fn language(&self) -> NoticeLanguage {
        self.language.unwrap_or_else(system_language)
    }

    /// Keeps a page-supplied document within the file's bounds and in one canonical order.
    fn bounded(mut self) -> Self {
        self.muted_until
            .retain(|key, _| !key.is_empty() && key.len() <= MAX_CHAT_KEY);
        while self.muted_until.len() > MAX_MUTED_CHATS {
            let Some(last) = self.muted_until.keys().next_back().cloned() else {
                break;
            };
            self.muted_until.remove(&last);
        }
        self
    }
}

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Reads the slot's notice settings; a missing file is the default, and an unreadable one is
/// logged and hides content.
pub(crate) fn read(data_dir: &Path) -> AccountNoticeSettings {
    match read_settings_file_with_limit::<AccountNoticeSettings>(
        &data_dir.join(NOTICE_SETTINGS_FILE),
        MAX_BYTES,
    ) {
        Ok(Some(settings)) => settings.bounded(),
        Ok(None) => AccountNoticeSettings::default(),
        Err(error) => {
            tracing::warn!(%error, "notice settings could not be read; notices show no content");
            AccountNoticeSettings {
                show_content: false,
                ..AccountNoticeSettings::default()
            }
        }
    }
}

/// Changes the slot's notice settings under one lock, then writes the file durably.
pub(crate) fn update(
    data_dir: &Path,
    edit: impl FnOnce(&mut AccountNoticeSettings),
) -> io::Result<()> {
    let _guard = WRITE_LOCK.lock_unpoisoned();
    let mut settings = read(data_dir);
    edit(&mut settings);
    write_settings_file(&data_dir.join(NOTICE_SETTINGS_FILE), &settings.bounded())
}

#[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
/// The system's UI language, resolved to a shipped catalog.
pub(crate) fn system_language() -> NoticeLanguage {
    platform_language().unwrap_or(NoticeLanguage::En)
}

#[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
fn language_from_name(name: &str) -> NoticeLanguage {
    let language = name
        .split(['-', '_'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    match language.as_str() {
        "tr" => NoticeLanguage::Tr,
        "de" => NoticeLanguage::De,
        "es" => NoticeLanguage::Es,
        "fr" => NoticeLanguage::Fr,
        "pt" => NoticeLanguage::PtBr,
        _ => NoticeLanguage::En,
    }
}

/// The OS UI language, when the platform exposes it without a prompt.
#[cfg(target_os = "windows")]
fn platform_language() -> Option<NoticeLanguage> {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;

    // LOCALE_NAME_MAX_LENGTH in the Win32 documentation.
    let mut name = [0u16; 85];
    // SAFETY: `name` is a writable buffer of the documented maximum length.
    let written = unsafe { GetUserDefaultLocaleName(&mut name) };
    let written = usize::try_from(written)
        .ok()
        .filter(|written| *written > 1)?;
    let name = String::from_utf16_lossy(&name[..written - 1]);
    Some(language_from_name(&name))
}

#[cfg(all(
    not(target_os = "windows"),
    any(not(any(target_os = "android", target_os = "ios")), test)
))]
fn platform_language() -> Option<NoticeLanguage> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok())
        .map(|name| language_from_name(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_the_direct_message_default() {
        let directory = tempfile::tempdir().unwrap();
        let settings = read(directory.path());
        assert_eq!(settings.policy, NoticePolicy::Direct);
        assert!(settings.show_content);
        assert!(settings.muted_until.is_empty());
        assert_eq!(settings.language, None);
        assert!(settings.notifies());
    }

    #[test]
    fn a_saved_policy_and_language_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        update(directory.path(), |settings| {
            settings.policy = NoticePolicy::None;
            settings.show_content = false;
            settings.muted_until.insert("dm:bb".to_owned(), 2_000);
            settings.language = Some(NoticeLanguage::Tr);
        })
        .unwrap();
        let settings = read(directory.path());
        assert_eq!(settings.policy, NoticePolicy::None);
        assert!(!settings.show_content);
        assert_eq!(settings.muted_until.get("dm:bb"), Some(&2_000));
        assert!(settings.chat_muted("dm:bb", 1_999));
        assert!(!settings.chat_muted("dm:bb", 2_000));
        assert!(!settings.chat_muted("dm:cc", 1_000));
        assert_eq!(settings.language, Some(NoticeLanguage::Tr));
        assert!(!settings.notifies());
        assert_eq!(settings.language(), NoticeLanguage::Tr);
    }

    #[test]
    fn a_policy_change_keeps_the_saved_language() {
        let directory = tempfile::tempdir().unwrap();
        update(directory.path(), |settings| {
            settings.language = Some(NoticeLanguage::Tr);
        })
        .unwrap();
        update(directory.path(), |settings| {
            settings.policy = NoticePolicy::None;
        })
        .unwrap();
        let settings = read(directory.path());
        assert_eq!(settings.language, Some(NoticeLanguage::Tr));
        assert_eq!(settings.policy, NoticePolicy::None);
    }

    /// M20: a file that exists but cannot be read (damaged, or written by a newer app) may hold
    /// "content off": its light runtime still notifies of direct messages, but with no content.
    #[test]
    fn an_unreadable_file_notifies_without_content() {
        for bytes in [
            &b"{\"version\":1,\"value\":{\"policy\":\"bogus\"}}"[..],
            &b"not json"[..],
            &b"{\"version\":999,\"value\":{}}"[..],
        ] {
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(directory.path().join(NOTICE_SETTINGS_FILE), bytes).unwrap();
            let settings = read(directory.path());
            assert!(!settings.show_content, "{}", String::from_utf8_lossy(bytes));
            assert!(settings.notifies());
        }
    }

    /// The page's next save replaces what the unreadable file left.
    #[test]
    fn a_save_over_an_unreadable_file_takes_the_page_policy() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(NOTICE_SETTINGS_FILE), b"not json").unwrap();
        update(directory.path(), |settings| {
            settings.policy = NoticePolicy::Direct;
            settings.show_content = true;
        })
        .unwrap();
        assert!(read(directory.path()).show_content);
    }

    #[test]
    fn a_language_name_resolves_to_a_shipped_catalog() {
        assert_eq!(language_from_name("tr-TR"), NoticeLanguage::Tr);
        assert_eq!(language_from_name("tr"), NoticeLanguage::Tr);
        assert_eq!(language_from_name("en-US"), NoticeLanguage::En);
        assert_eq!(language_from_name("de-AT"), NoticeLanguage::De);
        assert_eq!(language_from_name("es-419"), NoticeLanguage::Es);
        assert_eq!(language_from_name("fr-CA"), NoticeLanguage::Fr);
        assert_eq!(language_from_name("pt_BR"), NoticeLanguage::PtBr);
        assert_eq!(language_from_name("pt"), NoticeLanguage::PtBr);
        assert_eq!(language_from_name("ja-JP"), NoticeLanguage::En);
    }

    #[test]
    fn the_notice_words_follow_the_language() {
        assert_eq!(NoticeLanguage::En.incoming_call(), "Incoming call");
        assert_eq!(NoticeLanguage::Tr.incoming_call(), "Gelen arama");
        assert_eq!(NoticeLanguage::De.incoming_call(), "Eingehender Anruf");
        assert_eq!(NoticeLanguage::Es.incoming_call(), "Llamada entrante");
        assert_eq!(NoticeLanguage::Fr.incoming_call(), "Appel entrant");
        assert_eq!(NoticeLanguage::PtBr.incoming_call(), "Chamada recebida");
        assert_eq!(
            NoticeLanguage::En.incoming_video_call(),
            "Incoming video call"
        );
        assert_eq!(NoticeLanguage::Tr.incoming_video_call(), "Görüntülü arama");
        assert_eq!(
            NoticeLanguage::De.incoming_video_call(),
            "Eingehender Videoanruf"
        );
        assert_eq!(
            NoticeLanguage::Es.incoming_video_call(),
            "Videollamada entrante"
        );
        assert_eq!(
            NoticeLanguage::Fr.incoming_video_call(),
            "Appel vidéo entrant"
        );
        assert_eq!(
            NoticeLanguage::PtBr.incoming_video_call(),
            "Chamada de vídeo recebida"
        );
        assert_eq!(NoticeLanguage::En.new_message(), "New message");
        assert_eq!(NoticeLanguage::Tr.new_message(), "Yeni mesaj");
        assert_eq!(NoticeLanguage::De.new_message(), "Neue Nachricht");
        assert_eq!(NoticeLanguage::Es.new_message(), "Nuevo mensaje");
        assert_eq!(NoticeLanguage::Fr.new_message(), "Nouveau message");
        assert_eq!(NoticeLanguage::PtBr.new_message(), "Nova mensagem");
    }
}
