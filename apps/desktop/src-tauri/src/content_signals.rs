//! This device's metered-network and battery conditions (test round 1, T38),
//! read from the platform and handed to the content server, which pauses
//! serving copies of other people's files as the contribution settings ask
//! ("pause on metered networks or battery" by default).
//!
//! - **Windows**: the power status (`GetSystemPowerStatus`) and the cost of
//!   the internet connection profile (`Windows.Networking.Connectivity`): a
//!   fixed or variable (metered) plan, roaming, or a plan over its data limit
//!   is constrained.
//! - **macOS**: the providing power source (IOKit) and Network.framework's
//!   path monitor: an expensive path (cellular, a personal hotspot) or a
//!   constrained one (Low Data Mode) is constrained.
//! - **Linux and mobile**: nothing yet; both conditions stay unknown, which
//!   the default settings allow.
//!
//! The conditions are read off the async runtime, and only a change reaches the
//! content server. They are read again when the platform tells of a change: on
//! Windows the network status and power source notifications (code review P5 #7).
//! macOS uses power-source and Network.framework callbacks. Linux and mobile
//! read once: nothing there ever changes them.

use std::{sync::Arc, time::Duration};

use tokio::sync::Notify;

#[cfg(any(windows, target_os = "macos", test))]
use hub_app::ContentResourceCondition;
use hub_app::ContentResourceSignals;

#[cfg(windows)]
const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// When the conditions are read again.
#[allow(
    dead_code,
    reason = "each platform builds the variants it watches with"
)]
enum Watch {
    /// When the platform tells of a change.
    Events(Arc<Notify>),
    /// Every so often.
    Every(Duration),
    /// Never: they cannot change.
    Once,
}

#[cfg(feature = "gui")]
/// Keeps the content server's conditions current for the account's lifetime, and the host's
/// copy every seeder reads (multi-account Seeder).
pub(crate) fn spawn(
    app: &tauri::AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let watch = platform::watch();
    let state = std::sync::Arc::clone(runtime.state());
    let app = app.clone();
    runtime.spawn("content-signals", async move {
        let mut previously_connected = None;
        loop {
            if let Ok((signals, connected)) = tokio::task::spawn_blocking(|| {
                let signals = read();
                #[cfg(windows)]
                let connected = platform::connected();
                #[cfg(not(windows))]
                let connected = signals.network != hub_app::ContentResourceCondition::Unknown;
                (signals, connected)
            })
            .await
            {
                let restored = network_restored(&mut previously_connected, connected);
                state.set_content_resource_signals(signals);
                tauri::Manager::state::<crate::account_host::AccountHost>(&app)
                    .set_content_signals(signals);
                if restored {
                    let generation = state.network_change_generation();
                    state.notify_network_change(generation).await;
                }
            }
            match &watch {
                // A change while the read ran left a permit: it is never missed.
                Watch::Events(changed) => changed.notified().await,
                Watch::Every(interval) => tokio::time::sleep(*interval).await,
                Watch::Once => return,
            }
        }
    });
}

/// The first observation seeds state; only a later disconnected-to-connected edge wakes peers.
fn network_restored(previous: &mut Option<bool>, connected: bool) -> bool {
    let restored = *previous == Some(false) && connected;
    *previous = Some(connected);
    restored
}

fn read() -> ContentResourceSignals {
    ContentResourceSignals {
        network: platform::network(),
        battery: platform::battery(),
    }
}

/// A Windows `SYSTEM_POWER_STATUS`: mains power, or no system battery at all,
/// is allowed; running on the battery is constrained.
#[cfg(any(windows, test))]
fn windows_power_condition(ac_line_status: u8, battery_flag: u8) -> ContentResourceCondition {
    const NO_SYSTEM_BATTERY: u8 = 128;
    const UNKNOWN_BATTERY: u8 = 255;
    if battery_flag != UNKNOWN_BATTERY && battery_flag & NO_SYSTEM_BATTERY != 0 {
        return ContentResourceCondition::Allowed;
    }
    match ac_line_status {
        1 => ContentResourceCondition::Allowed,
        0 => ContentResourceCondition::Constrained,
        _ => ContentResourceCondition::Unknown,
    }
}

/// A Windows `ConnectionCost` (`NetworkCostType` as its raw code): an
/// unrestricted connection is allowed unless roaming or over its data limit;
/// a fixed or variable (metered) one is constrained.
#[cfg(any(windows, test))]
fn windows_cost_condition(
    network_cost_type: i32,
    roaming: bool,
    over_data_limit: bool,
) -> ContentResourceCondition {
    const UNRESTRICTED: i32 = 1;
    const FIXED: i32 = 2;
    const VARIABLE: i32 = 3;
    match network_cost_type {
        UNRESTRICTED if !roaming && !over_data_limit => ContentResourceCondition::Allowed,
        UNRESTRICTED | FIXED | VARIABLE => ContentResourceCondition::Constrained,
        _ => ContentResourceCondition::Unknown,
    }
}

/// The macOS providing power source type (IOKit's `kIOPMACPowerKey` and
/// `kIOPMBatteryPowerKey`).
#[cfg(any(target_os = "macos", test))]
fn macos_power_condition(source: &str) -> ContentResourceCondition {
    match source {
        "AC Power" => ContentResourceCondition::Allowed,
        "Battery Power" => ContentResourceCondition::Constrained,
        _ => ContentResourceCondition::Unknown,
    }
}

/// A macOS network path: without a usable path nothing is known; an
/// expensive or constrained (Low Data Mode) one is constrained.
#[cfg(any(target_os = "macos", test))]
fn macos_path_condition(
    satisfied: bool,
    expensive: bool,
    constrained: bool,
) -> ContentResourceCondition {
    if !satisfied {
        ContentResourceCondition::Unknown
    } else if expensive || constrained {
        ContentResourceCondition::Constrained
    } else {
        ContentResourceCondition::Allowed
    }
}

#[cfg(windows)]
mod platform {
    use std::{ffi::c_void, sync::Arc};

    use hub_app::ContentResourceCondition;
    use tokio::sync::Notify;
    use windows::{
        Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler},
        Win32::{
            Foundation::HANDLE,
            System::{
                Power::{
                    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, GetSystemPowerStatus, SYSTEM_POWER_STATUS,
                },
                SystemServices::GUID_ACDC_POWER_SOURCE,
            },
        },
        core::GUID,
    };

    /// `DEVICE_NOTIFY_CALLBACK`: the recipient is a `DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS`.
    const DEVICE_NOTIFY_CALLBACK: u32 = 2;

    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn PowerSettingRegisterNotification(
            setting: *const GUID,
            flags: u32,
            recipient: HANDLE,
            registration: *mut *mut c_void,
        ) -> u32;
    }

    /// Reads again on every network status change and power source change, for the app's
    /// lifetime; every so often instead when either cannot be followed.
    pub(super) fn watch() -> super::Watch {
        let changed = Arc::new(Notify::new());
        let network = {
            let changed = Arc::clone(&changed);
            NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(
                move |_| {
                    changed.notify_one();
                    Ok(())
                },
            ))
        };
        if network.is_ok() && follow_power_source(&changed) {
            super::Watch::Events(changed)
        } else {
            super::Watch::Every(super::POLL_INTERVAL)
        }
    }

    unsafe extern "system" fn power_source_changed(
        context: *const c_void,
        _kind: u32,
        _setting: *const c_void,
    ) -> u32 {
        // SAFETY: `context` is the `Notify` `follow_power_source` leaked for the process.
        unsafe { &*context.cast::<Notify>() }.notify_one();
        0
    }

    /// Registers for power source (AC/DC) changes; the registration, its parameters and its
    /// `Notify` live as long as the process.
    fn follow_power_source(changed: &Arc<Notify>) -> bool {
        let parameters = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_source_changed),
            Context: Arc::into_raw(Arc::clone(changed)).cast_mut().cast(),
        }));
        let mut registration = std::ptr::null_mut();
        // SAFETY: the GUID and the leaked parameters outlive the registration, which is never
        // unregistered; `registration` is a writable out pointer.
        let status = unsafe {
            PowerSettingRegisterNotification(
                &GUID_ACDC_POWER_SOURCE,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE(std::ptr::from_mut(parameters).cast()),
                &mut registration,
            )
        };
        status == 0
    }

    pub(super) fn battery() -> ContentResourceCondition {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: `status` is a live, writable `SYSTEM_POWER_STATUS` for the
        // duration of the call.
        match unsafe { GetSystemPowerStatus(&mut status) } {
            Ok(()) => super::windows_power_condition(status.ACLineStatus, status.BatteryFlag),
            Err(_) => ContentResourceCondition::Unknown,
        }
    }

    pub(super) fn connected() -> bool {
        NetworkInformation::GetInternetConnectionProfile()
            .and_then(|profile| profile.GetNetworkConnectivityLevel())
            .is_ok_and(|level| {
                level == windows::Networking::Connectivity::NetworkConnectivityLevel::InternetAccess
            })
    }

    /// No internet connection profile (offline) reads as unknown.
    pub(super) fn network() -> ContentResourceCondition {
        let Ok(cost) = NetworkInformation::GetInternetConnectionProfile()
            .and_then(|profile| profile.GetConnectionCost())
        else {
            return ContentResourceCondition::Unknown;
        };
        match (cost.NetworkCostType(), cost.Roaming(), cost.OverDataLimit()) {
            (Ok(cost_type), Ok(roaming), Ok(over_data_limit)) => {
                super::windows_cost_condition(cost_type.0, roaming, over_data_limit)
            }
            _ => ContentResourceCondition::Unknown,
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        ffi::{CStr, c_char, c_void},
        sync::{
            Arc, Once, OnceLock,
            atomic::{AtomicU8, Ordering},
        },
    };

    use block2::{DynBlock, RcBlock};
    use hub_app::ContentResourceCondition;
    use tokio::sync::Notify;

    type CfTypeRef = *const c_void;
    type NwObject = *mut c_void;

    const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    /// `BLOCK_IS_GLOBAL`: the handler block lives for the process and is
    /// never copied or freed.
    const BLOCK_IS_GLOBAL: i32 = 1 << 28;
    /// `nw_path_status_satisfied`.
    const NW_PATH_STATUS_SATISFIED: i32 = 1;

    /// The Objective-C class object of a global block; only its address is
    /// used.
    #[repr(C)]
    struct BlockClass {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct BlockDescriptor {
        _reserved: usize,
        _size: usize,
    }

    /// A block literal taking one `nw_path_t`, laid out as the Blocks ABI
    /// defines it.
    #[repr(C)]
    struct PathHandler {
        _isa: *const BlockClass,
        _flags: i32,
        _reserved: i32,
        _invoke: unsafe extern "C" fn(*const PathHandler, NwObject),
        _descriptor: *const BlockDescriptor,
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CfTypeRef;
        fn IOPSGetProvidingPowerSourceType(snapshot: CfTypeRef) -> CfTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: CfTypeRef);
        fn CFStringGetCString(
            string: CfTypeRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
    }

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> NwObject;
        fn nw_path_monitor_set_queue(monitor: NwObject, queue: *mut c_void);
        fn nw_path_monitor_set_update_handler(monitor: NwObject, handler: *const PathHandler);
        fn nw_path_monitor_start(monitor: NwObject);
        fn nw_path_get_status(path: NwObject) -> i32;
        fn nw_path_is_expensive(path: NwObject) -> bool;
        fn nw_path_is_constrained(path: NwObject) -> bool;
    }

    // libSystem: the Blocks runtime and libdispatch.
    unsafe extern "C" {
        static _NSConcreteGlobalBlock: BlockClass;
        fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
        fn notify_register_dispatch(
            name: *const c_char,
            token: *mut i32,
            queue: *mut c_void,
            handler: *mut DynBlock<dyn Fn(i32)>,
        ) -> u32;
    }

    static DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        _reserved: 0,
        _size: std::mem::size_of::<PathHandler>(),
    };

    /// The last path the monitor reported: 0 unknown, 1 allowed, 2
    /// constrained.
    static PATH_CONDITION: AtomicU8 = AtomicU8::new(0);
    static START_PATH_MONITOR: Once = Once::new();
    static START_POWER_WATCH: Once = Once::new();
    static CHANGED: OnceLock<Arc<Notify>> = OnceLock::new();

    /// Registrations live as long as the content server, for the process lifetime.
    pub(super) fn watch() -> super::Watch {
        let changed = CHANGED.get_or_init(|| Arc::new(Notify::new()));
        START_POWER_WATCH.call_once(|| {
            let changed = Arc::clone(changed);
            let handler = RcBlock::new(move |_: i32| changed.notify_one());
            let mut token = 0;
            // libnotify copies the block and owns it until cancellation. This
            // process-lifetime registration intentionally has no early teardown.
            let status = unsafe {
                let queue = dispatch_queue_create(c"hub.power-signals".as_ptr(), std::ptr::null());
                if queue.is_null() {
                    return;
                }
                notify_register_dispatch(
                    c"com.apple.system.powersources.source".as_ptr(),
                    &mut token,
                    queue,
                    RcBlock::as_ptr(&handler),
                )
            };
            if status != 0 {
                tracing::warn!(status, "power notification registration failed");
            }
        });
        super::Watch::Events(Arc::clone(changed))
    }

    pub(super) fn battery() -> ContentResourceCondition {
        // SAFETY: the snapshot is a CoreFoundation object this call owns and
        // releases; the source type it returns is owned by the snapshot and
        // copied out before the release.
        unsafe {
            let snapshot = IOPSCopyPowerSourcesInfo();
            if snapshot.is_null() {
                return ContentResourceCondition::Unknown;
            }
            let source = IOPSGetProvidingPowerSourceType(snapshot);
            let mut buffer = [0 as c_char; 64];
            let copied = !source.is_null()
                && CFStringGetCString(
                    source,
                    buffer.as_mut_ptr(),
                    buffer.len() as isize,
                    CF_STRING_ENCODING_UTF8,
                ) != 0;
            let condition = if copied {
                super::macos_power_condition(&CStr::from_ptr(buffer.as_ptr()).to_string_lossy())
            } else {
                ContentResourceCondition::Unknown
            };
            CFRelease(snapshot);
            condition
        }
    }

    /// Starts the path monitor on first use; until it reports, the network
    /// reads as unknown.
    pub(super) fn network() -> ContentResourceCondition {
        START_PATH_MONITOR.call_once(start_path_monitor);
        match PATH_CONDITION.load(Ordering::Acquire) {
            1 => ContentResourceCondition::Allowed,
            2 => ContentResourceCondition::Constrained,
            _ => ContentResourceCondition::Unknown,
        }
    }

    fn start_path_monitor() {
        // SAFETY: the handler is a global block leaked for the process
        // lifetime, as the monitor keeps it; the queue and monitor are
        // created here and live as long, and are only handed to
        // Network.framework.
        unsafe {
            let handler: &'static PathHandler = Box::leak(Box::new(PathHandler {
                _isa: &raw const _NSConcreteGlobalBlock,
                _flags: BLOCK_IS_GLOBAL,
                _reserved: 0,
                _invoke: path_updated,
                _descriptor: &DESCRIPTOR,
            }));
            let queue = dispatch_queue_create(c"hub.content-signals".as_ptr(), std::ptr::null());
            let monitor = nw_path_monitor_create();
            if queue.is_null() || monitor.is_null() {
                return;
            }
            nw_path_monitor_set_queue(monitor, queue);
            nw_path_monitor_set_update_handler(monitor, handler);
            nw_path_monitor_start(monitor);
        }
    }

    unsafe extern "C" fn path_updated(_handler: *const PathHandler, path: NwObject) {
        // SAFETY: Network.framework calls the handler with the live path it
        // reports.
        let condition = unsafe {
            super::macos_path_condition(
                nw_path_get_status(path) == NW_PATH_STATUS_SATISFIED,
                nw_path_is_expensive(path),
                nw_path_is_constrained(path),
            )
        };
        let code = match condition {
            ContentResourceCondition::Unknown => 0,
            ContentResourceCondition::Allowed => 1,
            ContentResourceCondition::Constrained => 2,
        };
        PATH_CONDITION.store(code, Ordering::Release);
        if let Some(changed) = CHANGED.get() {
            changed.notify_one();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use hub_app::ContentResourceCondition;

    /// Read once: nothing here ever changes them.
    pub(super) fn watch() -> super::Watch {
        super::Watch::Once
    }

    pub(super) fn battery() -> ContentResourceCondition {
        ContentResourceCondition::Unknown
    }

    pub(super) fn network() -> ContentResourceCondition {
        ContentResourceCondition::Unknown
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn initial_online_sample_is_not_a_recovery() {
        let mut previous = None;
        assert!(!super::network_restored(&mut previous, true));
        assert!(!super::network_restored(&mut previous, true));
        assert!(!super::network_restored(&mut previous, false));
        assert!(super::network_restored(&mut previous, true));
        assert!(!super::network_restored(&mut previous, true));
    }

    use hub_app::ContentResourceCondition::{Allowed, Constrained, Unknown};

    use super::*;

    #[test]
    fn windows_power_status_maps_mains_battery_and_no_battery() {
        assert_eq!(windows_power_condition(1, 8), Allowed);
        assert_eq!(windows_power_condition(0, 1), Constrained);
        assert_eq!(windows_power_condition(255, 255), Unknown);
        assert_eq!(windows_power_condition(255, 128), Allowed, "a desktop PC");
    }

    #[test]
    fn windows_connection_cost_maps_metered_roaming_and_unrestricted() {
        assert_eq!(windows_cost_condition(1, false, false), Allowed);
        assert_eq!(windows_cost_condition(1, true, false), Constrained);
        assert_eq!(windows_cost_condition(1, false, true), Constrained);
        assert_eq!(windows_cost_condition(2, false, false), Constrained);
        assert_eq!(windows_cost_condition(3, false, false), Constrained);
        assert_eq!(windows_cost_condition(0, false, false), Unknown);
    }

    #[test]
    fn macos_power_source_maps_mains_and_battery() {
        assert_eq!(macos_power_condition("AC Power"), Allowed);
        assert_eq!(macos_power_condition("Battery Power"), Constrained);
        assert_eq!(macos_power_condition("Off Line"), Unknown);
    }

    #[test]
    fn macos_path_maps_expensive_and_low_data_mode() {
        assert_eq!(macos_path_condition(true, false, false), Allowed);
        assert_eq!(macos_path_condition(true, true, false), Constrained);
        assert_eq!(macos_path_condition(true, false, true), Constrained);
        assert_eq!(macos_path_condition(false, false, false), Unknown);
    }
}
