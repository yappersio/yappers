//! The iOS background-task assertion a swap holds: a normal swap finishes before
//! the system freezes the app. Other platforms have nothing to ask for.

/// One assertion, ended when the guard drops. A no-op off iOS.
pub(crate) struct Guard {
    #[cfg(target_os = "ios")]
    id: u64,
}

#[cfg(target_os = "ios")]
unsafe extern "C" {
    fn hub_ios_background_task_begin() -> u64;
    fn hub_ios_background_task_end(id: u64);
}

/// Asks iOS for a little extra time and answers the guard that ends it.
pub(crate) fn begin() -> Guard {
    #[cfg(target_os = "ios")]
    {
        // SAFETY: the Swift hook returns an opaque task id and end accepts the same id.
        return Guard {
            id: unsafe { hub_ios_background_task_begin() },
        };
    }
    #[cfg(not(target_os = "ios"))]
    Guard {}
}

impl Drop for Guard {
    fn drop(&mut self) {
        #[cfg(target_os = "ios")]
        {
            // SAFETY: the hook ends the task this guard began, once.
            unsafe { hub_ios_background_task_end(self.id) };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_guard_is_harmless_off_ios() {
        drop(super::begin());
    }
}
