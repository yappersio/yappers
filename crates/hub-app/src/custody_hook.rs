//! Test-only hook on every path that imports a ciphertext and then commits
//! its first owner (tests 0.0.1 #23 and #27): a Space avatar, a staged Space
//! attachment, the local account's member photo and a fetched Space copy.
//! Each such path holds one `#[cfg(test)]` line calling [`run`] at the point
//! where content reconciliation may act on the imported blob before its
//! owner is committed.
//!
//! The reconciliation worker records a journaled blob with no record as an
//! unowned orphan, under the physical-blob barrier and with its own clock.
//! An orphan stamped after the clock reading an owner commit uses refuses
//! that owner as a time regression (`PhysicalBlobStoreError::InvalidTime`),
//! so each path holds the barrier from its import until its owner commits.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use hub_store::PhysicalBlobKey;

use crate::HubApp;

/// What a test runs at the hook point: the app, the imported blob's key and
/// its size.
pub(crate) type CustodyHook = Box<dyn FnMut(&HubApp, PhysicalBlobKey, u64)>;

thread_local! {
    static CUSTODY_HOOK: RefCell<Option<CustodyHook>> = const { RefCell::new(None) };
}

/// Clears the hook [`set`] installed when dropped.
pub(crate) struct CustodyHookGuard;

impl Drop for CustodyHookGuard {
    fn drop(&mut self) {
        CUSTODY_HOOK.with(|slot| slot.borrow_mut().take());
    }
}

/// Runs `hook` at every hook point this thread reaches until the guard drops.
pub(crate) fn set(hook: CustodyHook) -> CustodyHookGuard {
    CUSTODY_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    CustodyHookGuard
}

/// Does what reconciliation would at this point, as the worker does it: when
/// the physical-blob barrier is free, records the blob as an unowned orphan
/// stamped `stamp_ms`, a reading later than the path's own. The flag tells
/// whether a hook point was reached.
pub(crate) fn reconciliation_admits_at(stamp_ms: u64) -> (CustodyHookGuard, Rc<Cell<bool>>) {
    let ran = Rc::new(Cell::new(false));
    let hook_ran = Rc::clone(&ran);
    let guard = set(Box::new(move |app: &HubApp, key, bytes| {
        hook_ran.set(true);
        if let Ok(_barrier) = app.physical_blob_operations.try_lock() {
            app.store()
                .physical_blobs()
                .admit_unowned(key, bytes, stamp_ms)
                .expect("admit the blob as an unowned orphan");
        }
    }));
    (guard, ran)
}

/// Runs the hook [`set`] installed on this thread, if any.
pub(crate) fn run(app: &HubApp, key: PhysicalBlobKey, bytes: u64) {
    CUSTODY_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(app, key, bytes);
        }
    });
}
