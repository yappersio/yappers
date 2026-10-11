//! Freezing a bot's process: every thread suspended (Windows) or the
//! process stopped (`SIGSTOP`, elsewhere), then resumed. Nothing in the bot
//! runs meanwhile, so its connections and sessions time out at the peers
//! as a frozen machine's would.

/// Suspends process `pid`; answers how many threads it suspended.
pub fn suspend(pid: u32) -> Result<usize, String> {
    imp::each_thread(pid, true)
}

/// Resumes process `pid` after [`suspend`].
pub fn resume(pid: u32) -> Result<usize, String> {
    imp::each_thread(pid, false)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            Threading::{OpenThread, ResumeThread, SuspendThread, THREAD_SUSPEND_RESUME},
        },
    };

    pub fn each_thread(pid: u32, suspend: bool) -> Result<usize, String> {
        if pid == 0 {
            return Err("no process".to_owned());
        }
        // SAFETY: a snapshot handle, checked and closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Err("CreateToolhelp32Snapshot failed".to_owned());
        }
        let mut entry = THREADENTRY32 {
            dwSize: u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap_or(0),
            ..THREADENTRY32::default()
        };
        let mut count = 0;
        // SAFETY: `entry` is a live, correctly sized structure.
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: a thread handle with only suspend and resume
                // rights, closed below.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: the handle is live.
                    let previous = unsafe {
                        if suspend {
                            SuspendThread(thread)
                        } else {
                            ResumeThread(thread)
                        }
                    };
                    if previous != u32::MAX {
                        count += 1;
                    }
                    // SAFETY: the handle is ours.
                    unsafe {
                        CloseHandle(thread);
                    }
                }
            }
            // SAFETY: as above.
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        // SAFETY: the handle is ours.
        unsafe {
            CloseHandle(snapshot);
        }
        if count == 0 {
            return Err(format!("no thread of process {pid} was reached"));
        }
        Ok(count)
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn each_thread(pid: u32, suspend: bool) -> Result<usize, String> {
        if pid == 0 {
            return Err("no process".to_owned());
        }
        let signal = if suspend { "-STOP" } else { "-CONT" };
        let status = std::process::Command::new("kill")
            .arg(signal)
            .arg(pid.to_string())
            .status()
            .map_err(|error| error.to_string())?;
        if status.success() {
            Ok(1)
        } else {
            Err(format!("kill {signal} {pid} failed"))
        }
    }
}
