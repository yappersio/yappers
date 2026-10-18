//! Test-only hooks around the local device route operation.

pub(super) type AfterLocalDeviceRoutePrepareHook = Box<dyn FnOnce() + Send + 'static>;

pub(super) type BeforeLocalDeviceRouteOperationHook = Box<dyn FnOnce() + Send + 'static>;

pub(super) static BEFORE_LOCAL_DEVICE_ROUTE_OPERATION_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::BTreeMap<hub_core::ids::AccountId, BeforeLocalDeviceRouteOperationHook>,
    >,
> = std::sync::OnceLock::new();

pub(super) static AFTER_LOCAL_DEVICE_ROUTE_PREPARE_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::BTreeMap<hub_core::ids::AccountId, AfterLocalDeviceRoutePrepareHook>,
    >,
> = std::sync::OnceLock::new();

pub(super) fn set_before_local_device_route_operation_hook(
    account_id: hub_core::ids::AccountId,
    hook: BeforeLocalDeviceRouteOperationHook,
) {
    BEFORE_LOCAL_DEVICE_ROUTE_OPERATION_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route operation hook lock")
        .insert(account_id, hook);
}

pub(crate) fn run_before_local_device_route_operation_hook(account_id: hub_core::ids::AccountId) {
    let hook = BEFORE_LOCAL_DEVICE_ROUTE_OPERATION_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route operation hook lock")
        .remove(&account_id);
    if let Some(hook) = hook {
        hook();
    }
}

pub(super) fn set_after_local_device_route_prepare_hook(
    account_id: hub_core::ids::AccountId,
    hook: AfterLocalDeviceRoutePrepareHook,
) {
    AFTER_LOCAL_DEVICE_ROUTE_PREPARE_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route prepare hook lock")
        .insert(account_id, hook);
}

pub(super) fn run_after_local_device_route_prepare_hook(account_id: hub_core::ids::AccountId) {
    let hook = AFTER_LOCAL_DEVICE_ROUTE_PREPARE_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route prepare hook lock")
        .remove(&account_id);
    if let Some(hook) = hook {
        hook();
    }
}
