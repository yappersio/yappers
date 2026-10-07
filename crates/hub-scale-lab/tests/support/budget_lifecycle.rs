//! The event mutex alone cannot isolate a timing probe from another test's
//! signed fixture generation or store reopen work. Hold this distinct outer
//! mutex through fixture creation, both sizes, probes, events and judging.

use std::sync::{Mutex, MutexGuard, PoisonError};

static LIFECYCLE: Mutex<()> = Mutex::new(());

pub(super) fn lock() -> MutexGuard<'static, ()> {
    LIFECYCLE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc::sync_channel, thread, time::Duration};

    use hub_scale_lab::scenarios;

    use super::{LIFECYCLE, lock};

    #[test]
    fn real_scenario_lifecycle_excludes_another_fixture_and_can_take_the_event_lock() {
        // Wait for other budget lifecycles before starting a bounded channel wait.
        let lifecycle = lock();
        // This builds a real signed Space fixture, closes/probes/reopens it,
        // and takes the separate measurement mutex for all six events.
        let cost = scenarios::message_applied(2).expect("first isolated scenario");
        assert!(cost.rows_per_event > 0.0);
        let (ready_send, ready_receive) = sync_channel(0);
        assert!(
            LIFECYCLE.try_lock().is_err(),
            "another lifecycle cannot enter while the completed scenario still owns its guard"
        );
        let second = thread::spawn(move || {
            ready_send.send(()).unwrap();
            let _lifecycle = lock();
            let cost = scenarios::message_applied(2).expect("second isolated scenario");
            assert!(cost.rows_per_event > 0.0);
        });
        ready_receive
            .recv_timeout(Duration::from_secs(30))
            .expect("the second scenario worker reaches the lifecycle lock");
        drop(lifecycle);
        second.join().unwrap();
    }
}
