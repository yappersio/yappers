//! Test-only hooks run just before an account-view rebuild publishes.

use super::*;

pub(super) type RebuiltViewPrePublishHook = Box<dyn FnOnce(&HubApp) + Send + 'static>;

pub(super) static REBUILT_VIEW_PRE_PUBLISH_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<BTreeMap<AccountId, RebuiltViewPrePublishHook>>,
> = std::sync::OnceLock::new();

#[cfg(windows)]
pub(crate) fn set_rebuilt_view_pre_publish_hook(
    account_id: AccountId,
    hook: RebuiltViewPrePublishHook,
) {
    REBUILT_VIEW_PRE_PUBLISH_HOOKS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .expect("rebuilt view test hook lock")
        .insert(account_id, hook);
}

/// Test-only: hooks keyed by the app they run in, for tests whose fixed test account other tests
/// running at the same time share.
pub(super) static REBUILT_VIEW_PRE_PUBLISH_APP_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<BTreeMap<usize, RebuiltViewPrePublishHook>>,
> = std::sync::OnceLock::new();

/// Test-only: runs `hook` in the next account-view rebuild `app` publishes, just before it
/// publishes.
pub(crate) fn set_rebuilt_view_pre_publish_hook_for_app(
    app: &HubApp,
    hook: RebuiltViewPrePublishHook,
) {
    REBUILT_VIEW_PRE_PUBLISH_APP_HOOKS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .expect("rebuilt view test hook lock")
        .insert(std::ptr::from_ref(app) as usize, hook);
}

pub(super) fn run_rebuilt_view_pre_publish_hook(app: &HubApp, account_id: AccountId) {
    let hook = REBUILT_VIEW_PRE_PUBLISH_APP_HOOKS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .expect("rebuilt view test hook lock")
        .remove(&(std::ptr::from_ref(app) as usize));
    if let Some(hook) = hook {
        hook(app);
    }
    let hook = REBUILT_VIEW_PRE_PUBLISH_HOOKS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .expect("rebuilt view test hook lock")
        .remove(&account_id);
    if let Some(hook) = hook {
        hook(app);
    }
}
