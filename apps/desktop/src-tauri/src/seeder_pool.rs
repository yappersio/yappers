//! Multi-account Seeder (design `multiacct-seeder.md` section 3.1): one small runtime every
//! seeder runs in.
//!
//! Each seeder starts inside this runtime, so its endpoint, router, Space sessions and the
//! blocking store work they hand off all land on its [`SEEDER_POOL_WORKERS`] workers and
//! [`SEEDER_POOL_BLOCKING`] blocking threads. N seeders share those threads: their CPU cost is
//! flat in N, and the open account's runtime is never starved. Their threads run at a low
//! priority: the lowest on Windows, the utility service class on macOS, nice 10 on Linux.
//! Light-only runtimes stay on the app runtime, so a ring is never queued behind a seeder.

use std::{future::Future, sync::OnceLock};

/// The pool's async worker threads.
pub(crate) const SEEDER_POOL_WORKERS: usize = 2;
/// The pool's blocking threads: store work of every seeder together.
pub(crate) const SEEDER_POOL_BLOCKING: usize = 2;

/// The pool, or `None` when the operating system refused its threads.
static POOL: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();

fn pool() -> Option<&'static tokio::runtime::Runtime> {
    POOL.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(SEEDER_POOL_WORKERS)
            .max_blocking_threads(SEEDER_POOL_BLOCKING)
            .thread_name("yappers-seeder")
            .on_thread_start(lower_priority)
            .enable_all()
            .build()
            .inspect_err(|error| {
                tracing::warn!(%error, "seeder pool: its threads were refused; seeders run inline");
            })
            .ok()
    })
    .as_ref()
}

/// Runs `future` on the pool and answers its output. Everything it spawns stays on the pool.
/// Without a pool it runs where it is awaited.
pub(crate) async fn run<F>(future: F) -> Result<F::Output, String>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match pool() {
        Some(pool) => pool
            .spawn(future)
            .await
            .map_err(|error| format!("the seeder start ended early: {error}")),
        None => Ok(future.await),
    }
}

/// Lowers the calling pool thread's priority.
fn lower_priority() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
        };
        // SAFETY: `GetCurrentThread` returns this thread's pseudo handle, valid for the call,
        // and changing its own priority touches no memory.
        if let Err(error) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) }
        {
            tracing::debug!(%error, "seeder pool: the thread priority was not lowered");
        }
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: sets the calling thread's own service class; no memory is shared.
        let result =
            unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
        if result != 0 {
            tracing::debug!(result, "seeder pool: the thread priority was not lowered");
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Linux keeps the nice value per thread: the thread id names this thread alone.
        // SAFETY: both calls read or change only the calling thread's own scheduling value.
        let result = unsafe {
            let thread = libc::syscall(libc::SYS_gettid);
            libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, SEEDER_POOL_NICE)
        };
        if result != 0 {
            tracing::debug!("seeder pool: the thread priority was not lowered");
        }
    }
}

/// The nice value of the pool's threads on Linux: below the app's, never idle-only.
#[cfg(target_os = "linux")]
const SEEDER_POOL_NICE: libc::c_int = 10;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every seeder shares the pool's threads: however many futures run, they see at most
    /// the pool's workers.
    #[tokio::test]
    async fn every_seeder_shares_the_same_few_threads() {
        let mut names = std::collections::BTreeSet::new();
        let mut runs = Vec::new();
        for _ in 0..16 {
            runs.push(run(async {
                tokio::task::yield_now().await;
                std::thread::current().id()
            }));
        }
        for result in runs {
            names.insert(format!("{:?}", result.await.unwrap()));
        }
        assert!(names.len() <= SEEDER_POOL_WORKERS, "threads: {names:?}");
        assert!(
            run(async { std::thread::current().name().map(str::to_owned) })
                .await
                .unwrap()
                .is_some_and(|name| name == "yappers-seeder")
        );
    }
}
