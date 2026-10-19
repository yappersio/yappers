//! Test-only hooks and counters around photo sends.

use super::*;

pub(super) type BeforePhotoSendHook = Box<dyn FnOnce() + Send>;
pub(super) fn before_send_hooks()
-> &'static std::sync::Mutex<std::collections::BTreeMap<usize, BeforePhotoSendHook>> {
    // Independent fixtures can deliberately use the same recovery words.
    // Bind hooks to their exact App, not that shared account identity. Each
    // hook owns an Arc to its App, preventing pointer reuse while registered.
    static HOOKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<usize, BeforePhotoSendHook>>,
    > = std::sync::OnceLock::new();
    HOOKS.get_or_init(Default::default)
}

/// The photo providers each App dialed, by the App's address, as the
/// before-send hooks are bound: a test reads whom an App asked for a photo.
pub(super) fn photo_dial_counts()
-> &'static std::sync::Mutex<std::collections::BTreeMap<usize, u64>> {
    static DIALS: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<usize, u64>>> =
        std::sync::OnceLock::new();
    DIALS.get_or_init(Default::default)
}

pub(super) fn note_photo_dial(app: &Arc<HubApp>) {
    *photo_dial_counts()
        .lock()
        .unwrap()
        .entry(Arc::as_ptr(app) as usize)
        .or_default() += 1;
}

/// How many photo providers `app` dialed.
pub(super) fn photo_dials(app: &Arc<HubApp>) -> u64 {
    photo_dial_counts()
        .lock()
        .unwrap()
        .get(&(Arc::as_ptr(app) as usize))
        .copied()
        .unwrap_or(0)
}
