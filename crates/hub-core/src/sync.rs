//! One rule for a poisoned mutex: go on with the value. A panic in one task must not turn every
//! later use of a lock into an error until the app restarts.

use std::sync::{Mutex, MutexGuard, PoisonError};

pub trait LockExt<T: ?Sized> {
    /// Locks, taking the value also when another thread panicked while it held the lock.
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for Mutex<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::LockExt;

    #[test]
    fn a_mutex_poisoned_by_a_panicking_thread_still_locks_and_holds_its_value() {
        let mutex = Arc::new(Mutex::new(7_u8));
        let poisoner = Arc::clone(&mutex);
        let poisoned = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("poison the mutex");
        })
        .join();
        assert!(poisoned.is_err());
        assert!(mutex.lock().is_err());
        assert_eq!(*mutex.lock_unpoisoned(), 7);
    }
}
