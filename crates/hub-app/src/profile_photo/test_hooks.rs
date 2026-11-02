//! Test-only hooks and counters around photo sends.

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
