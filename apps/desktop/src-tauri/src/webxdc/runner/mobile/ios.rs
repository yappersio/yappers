//! iOS's native side of the mini app view: `IOSWebxdcRunner.swift` builds and
//! drives the `WKWebView` through the `hub_ios_webxdc_*` functions it exports,
//! and calls the `hub_ios_webxdc_*` functions below for every request, bridge
//! message, navigation and refusal. The Swift side runs each call on the main
//! thread and waits for it, so Rust calls it only from the blocking pool.

use std::{
    ffi::{CStr, CString, c_char},
    sync::{Arc, Mutex, PoisonError, atomic::AtomicU8, atomic::Ordering},
};

use super::{Bounds, OpenAnswer, OpenSpec, native_view};
use crate::webxdc::runner::{CONTENT_RULE_LIST, RULES_FAILED, RULES_INSTALLED};
use std::collections::BTreeMap;

unsafe extern "C" {
    fn hub_ios_webxdc_open(
        generation: u64,
        url: *const c_char,
        script: *const c_char,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> i32;
    fn hub_ios_webxdc_close(generation: u64) -> bool;
    fn hub_ios_webxdc_evaluate(generation: u64, script: *const c_char) -> bool;
    fn hub_ios_webxdc_set_visible(generation: u64, visible: bool) -> i32;
    fn hub_ios_webxdc_set_bounds(generation: u64, x: f64, y: f64, width: f64, height: f64) -> bool;
    #[cfg(feature = "runtime-e2e")]
    fn hub_ios_webxdc_snapshot_request(generation: u64) -> bool;
}

/// The runtime-e2e probe's pending snapshot: the Swift side answers through
/// [`hub_ios_webxdc_snapshot_result`] once the page's script ran. A product
/// build never asks, so this stays empty there.
type PendingSnapshot = Option<(u64, std::sync::mpsc::Sender<String>)>;
static SNAPSHOT: Mutex<PendingSnapshot> = Mutex::new(None);

/// The rule-list state of each live view, which the Swift side reports
/// once the asynchronous compile ends.
static RULES: Mutex<BTreeMap<u64, Arc<AtomicU8>>> = Mutex::new(BTreeMap::new());

fn c_string(value: &str) -> Result<CString, String> {
    CString::new(value).map_err(|_| "a mini app view string holds a NUL byte".to_owned())
}

pub(super) fn open(spec: &OpenSpec) -> Result<OpenAnswer, String> {
    let url = c_string(&spec.url)?;
    let script = c_string(&spec.script)?;
    RULES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(spec.generation, Arc::clone(&spec.rules));
    // SAFETY: both strings outlive the call; the Swift side copies them.
    let answer = unsafe {
        hub_ios_webxdc_open(
            spec.generation,
            url.as_ptr(),
            script.as_ptr(),
            spec.bounds.x,
            spec.bounds.y,
            spec.bounds.width,
            spec.bounds.height,
        )
    };
    match answer {
        // 1: built and shown; the store is always the non-persistent one.
        1 => Ok(OpenAnswer {
            native_visible: true,
            in_private: true,
        }),
        _ => Err("the mini app view could not be built".to_owned()),
    }
}

pub(super) fn close(generation: u64) -> Result<bool, String> {
    RULES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&generation);
    // SAFETY: a plain value call.
    Ok(unsafe { hub_ios_webxdc_close(generation) })
}

pub(super) fn evaluate(generation: u64, script: &str) -> Result<(), String> {
    let script = c_string(script)?;
    // SAFETY: the string outlives the call; the Swift side copies it.
    if unsafe { hub_ios_webxdc_evaluate(generation, script.as_ptr()) } {
        Ok(())
    } else {
        Err("the mini app view is not open".to_owned())
    }
}

pub(super) fn set_visible(generation: u64, visible: bool) -> Result<bool, String> {
    // SAFETY: a plain value call.
    match unsafe { hub_ios_webxdc_set_visible(generation, visible) } {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("the mini app view is not open".to_owned()),
    }
}

pub(super) fn set_bounds(generation: u64, bounds: Bounds) -> Result<(), String> {
    // SAFETY: a plain value call.
    if unsafe {
        hub_ios_webxdc_set_bounds(generation, bounds.x, bounds.y, bounds.width, bounds.height)
    } {
        Ok(())
    } else {
        Err("the mini app view is not open".to_owned())
    }
}

/// The hostile fixture's `window.__WEBXDC_PROBE__` (runtime-e2e harness only).
#[cfg(feature = "runtime-e2e")]
pub(super) fn snapshot(generation: u64) -> Result<String, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    *SNAPSHOT.lock().unwrap_or_else(PoisonError::into_inner) = Some((generation, sender));
    // SAFETY: a plain value call.
    if !unsafe { hub_ios_webxdc_snapshot_request(generation) } {
        return Err("the mini app view is not open".to_owned());
    }
    receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| "the mini app probe snapshot timed out".to_owned())
}

/// The page's answer to a probe snapshot. The Swift side links it in every
/// build; only a runtime-e2e build ever asks.
///
/// # Safety
/// `value` is null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_webxdc_snapshot_result(generation: u64, value: *const c_char) {
    // SAFETY: the caller's contract.
    let value = unsafe { read(value) }.unwrap_or_else(|| "null".to_owned());
    let pending = SNAPSHOT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some((asked, sender)) = pending
        && asked == generation
    {
        let _ = sender.send(value);
    }
}

// -- What `IOSWebxdcRunner.swift` reports. --

/// # Safety
/// `value` is null or a NUL-terminated string that lives for the call.
unsafe fn read(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

/// One request of the view: the framed response, or null to refuse it. A
/// non-null answer must be returned with [`hub_ios_webxdc_free`].
///
/// # Safety
/// `method` and `url` are NUL-terminated; `length` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_webxdc_serve(
    generation: u64,
    method: *const c_char,
    url: *const c_char,
    length: *mut usize,
) -> *mut u8 {
    // SAFETY: the caller's contract.
    let (Some(method), Some(url)) = (unsafe { read(method) }, unsafe { read(url) }) else {
        return std::ptr::null_mut();
    };
    let Some(framed) = native_view::serve(generation, &method, &url) else {
        return std::ptr::null_mut();
    };
    let framed = framed.into_boxed_slice();
    // SAFETY: the caller's contract.
    unsafe { *length = framed.len() };
    Box::into_raw(framed).cast::<u8>()
}

/// Free a response [`hub_ios_webxdc_serve`] returned.
///
/// # Safety
/// `pointer` and `length` are exactly one earlier answer, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_webxdc_free(pointer: *mut u8, length: usize) {
    if pointer.is_null() {
        return;
    }
    // SAFETY: the caller's contract: this is the boxed slice serve leaked.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(pointer, length)) });
}

/// One bridge message from a frame of the app's origin.
///
/// # Safety
/// Both strings are NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_webxdc_message(
    generation: u64,
    origin: *const c_char,
    body: *const c_char,
) {
    // SAFETY: the caller's contract.
    if let (Some(origin), Some(body)) = (unsafe { read(origin) }, unsafe { read(body) }) {
        native_view::message(generation, &origin, body);
    }
}

/// Whether a frame may navigate to `url`.
///
/// # Safety
/// `url` is NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_webxdc_navigable(generation: u64, url: *const c_char) -> bool {
    // SAFETY: the caller's contract.
    unsafe { read(url) }.is_some_and(|url| native_view::navigable(generation, url))
}

/// One refusal or page load the view reported.
///
/// # Safety
/// `url` is NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hub_ios_webxdc_event(generation: u64, code: i32, url: *const c_char) {
    // SAFETY: the caller's contract.
    if let (Some(event), Some(url)) = (native_view::Event::from_code(code), unsafe { read(url) }) {
        native_view::event(generation, event, url);
    }
}

/// The block-all rule list compiled (`installed`) or failed for the view.
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_webxdc_rules(generation: u64, installed: bool) {
    let rules = RULES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(state) = rules.get(&generation) {
        state.store(
            if installed {
                RULES_INSTALLED
            } else {
                RULES_FAILED
            },
            Ordering::Relaxed,
        );
    }
}

/// The rule list the Swift side compiles: the one macOS uses.
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_webxdc_content_rules() -> *const c_char {
    static RULE_LIST: std::sync::OnceLock<CString> = std::sync::OnceLock::new();
    RULE_LIST
        .get_or_init(|| CString::new(CONTENT_RULE_LIST).expect("the rule list has no NUL byte"))
        .as_ptr()
}
