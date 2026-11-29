//! One process-local account child's invalidation wake; never authority.
//! All callbacks execute only AFTER source commit released the DB writer.
use crate::Store;
use hub_core::ids::RoomId;
use std::sync::{Arc, Weak};
pub type MirrorSourceObserver = dyn Fn(Option<RoomId>) + Send + Sync + 'static;
impl Store {
    /// Exactly one active account child; replacing a live owner is refused.
    /// Caller keeps the strong token until its child has cancelled and joined.
    pub fn register_mirror_source_observer(&self, observer: &Arc<MirrorSourceObserver>) -> bool {
        let mut slot = self
            .mirror_source_observer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.as_ref().and_then(Weak::upgrade).is_some() {
            return false;
        }
        *slot = Some(Arc::downgrade(observer));
        true
    }
    pub(crate) fn note_mirror_source_change(&self, room: Option<RoomId>) {
        let observer = self
            .mirror_source_observer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(Weak::upgrade);
        if let Some(observer) = observer {
            // Auxiliary Mirror observers cannot make a committed ordinary write fail.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observer(room)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_index_commit_observer_reads_actual_committed_rows_and_aborts_do_not_wake() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(Some(dir.path())).unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let weak = Arc::downgrade(&store);
        let output = Arc::clone(&seen);
        let room = RoomId::from_bytes([7; 32]);
        let other = RoomId::from_bytes([8; 32]);
        let observer: Arc<MirrorSourceObserver> = Arc::new(move |context| {
            let store = weak.upgrade().unwrap();
            // A real read transaction inside the callback proves the writer is released.
            let row = store
                .room_scoped_index_get(crate::RoomScopedIndexTable::IndexMeta, room.as_bytes())
                .unwrap();
            output.lock().unwrap().push((context, row));
        });
        assert!(store.register_mirror_source_observer(&observer));
        assert!(
            !store.register_mirror_source_observer(&observer),
            "never silently replace a live account child"
        );
        let mut delta = crate::RoomScopedIndexDelta::for_room(room);
        delta.put(
            crate::RoomScopedIndexTable::IndexMeta,
            room.as_bytes(),
            b"committed",
        );
        store.commit_room_scoped_index(&delta).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(Some(room), Some(b"committed".to_vec()))]
        );
        let mut wrong = crate::RoomScopedIndexDelta::for_room(other);
        wrong.put(
            crate::RoomScopedIndexTable::IndexMeta,
            room.as_bytes(),
            b"wrong",
        );
        let rejected = crate::RoomScopedAdmissionBatch {
            room_id: room,
            operations: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            objects: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            index: wrong,
            deletion_work: false,
            key_bundle_listings: Vec::new(),
        };
        assert!(store.commit_room_scoped_admission(&rejected, 1).is_err());
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "aborted/context-mismatched writer emits nothing"
        );
        let mut unknown = crate::RoomScopedIndexDelta::default();
        unknown.put(
            crate::RoomScopedIndexTable::IndexMeta,
            room.as_bytes(),
            b"unknown",
        );
        store.commit_room_scoped_index_deferred(&unknown).unwrap();
        assert_eq!(
            seen.lock().unwrap().last().unwrap(),
            &(None, Some(b"unknown".to_vec()))
        );
    }
}
