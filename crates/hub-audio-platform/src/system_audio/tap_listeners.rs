//! Core Audio notifications owned by the capture thread; callbacks only mark and wake it.
use super::{SYSTEM_OBJECT, SystemAudioError, objects, setup};
use block2::RcBlock;
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectPropertySelector, AudioObjectRemovePropertyListenerBlock,
    kAudioHardwarePropertyProcessObjectList, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioProcessPropertyIsRunningOutput,
};
use std::{
    collections::BTreeMap,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

#[derive(Default)]
pub(super) struct Changes(Arc<AtomicBool>);
impl Changes {
    pub(super) fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
    pub(super) fn listen(
        &self,
        object: AudioObjectID,
        selector: AudioObjectPropertySelector,
    ) -> Result<Listener, SystemAudioError> {
        let dirty = Arc::clone(&self.0);
        let worker = thread::current();
        let block = RcBlock::new(move |_: u32, _: NonNull<AudioObjectPropertyAddress>| {
            dirty.store(true, Ordering::Release);
            worker.unpark();
        });
        let mut listener = Listener {
            object,
            address: AudioObjectPropertyAddress {
                mSelector: selector,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain,
            },
            block,
        };
        // Core Audio copies the block. A matching remove precedes dropping our own reference.
        setup(unsafe {
            AudioObjectAddPropertyListenerBlock(
                object,
                NonNull::from(&mut listener.address),
                None,
                RcBlock::as_ptr(&listener.block),
            )
        })?;
        Ok(listener)
    }
}
pub(super) struct Listener {
    object: AudioObjectID,
    address: AudioObjectPropertyAddress,
    block: RcBlock<dyn Fn(u32, NonNull<AudioObjectPropertyAddress>)>,
}
impl Drop for Listener {
    fn drop(&mut self) {
        // A process may already have vanished. Removal then fails harmlessly; the callback
        // owns only an Arc and a Thread, never a pointer to a tap or this listener.
        unsafe {
            AudioObjectRemovePropertyListenerBlock(
                self.object,
                NonNull::from(&mut self.address),
                None,
                RcBlock::as_ptr(&self.block),
            );
        }
    }
}
pub(super) struct Processes {
    _list: Listener,
    running: BTreeMap<AudioObjectID, Listener>,
}
impl Processes {
    pub(super) fn new(changes: &Changes) -> Result<Self, SystemAudioError> {
        let mut watch = Self {
            _list: changes.listen(SYSTEM_OBJECT, kAudioHardwarePropertyProcessObjectList)?,
            running: BTreeMap::new(),
        };
        watch.refresh(changes);
        Ok(watch)
    }
    pub(super) fn refresh(&mut self, changes: &Changes) {
        let Some(objects) = objects(
            SYSTEM_OBJECT,
            kAudioHardwarePropertyProcessObjectList,
            kAudioObjectPropertyScopeGlobal,
        ) else {
            return;
        };
        self.running.retain(|id, _| objects.contains(id));
        for id in objects {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.running.entry(id) {
                // Processes can disappear between enumeration and registration.
                if let Ok(listener) = changes.listen(id, kAudioProcessPropertyIsRunningOutput) {
                    entry.insert(listener);
                }
            }
        }
    }
}
