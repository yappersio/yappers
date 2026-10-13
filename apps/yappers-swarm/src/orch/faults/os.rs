//! Freezing a bot's process: every thread suspended (Windows) or the
//! process stopped (`SIGSTOP`, elsewhere), then resumed. Nothing in the bot
//! runs meanwhile, so its connections and sessions time out at the peers
//! as a frozen machine's would. And the UDP sockets a bot's process holds,
//! from the OS socket table, which show a network restart bind new ones.

use std::collections::BTreeSet;

/// The local addresses (`ip:port`) of the UDP sockets process `pid` holds:
/// `netstat -ano -p UDP` and `-p UDPv6` on Windows, `lsof` elsewhere.
pub async fn udp_sockets(pid: u32) -> Result<BTreeSet<String>, String> {
    if pid == 0 {
        return Err("no process".to_owned());
    }
    if cfg!(windows) {
        let mut sockets = BTreeSet::new();
        for protocol in ["UDP", "UDPv6"] {
            let output = tokio::process::Command::new("netstat")
                .args(["-ano", "-p", protocol])
                .output()
                .await
                .map_err(|error| format!("netstat: {error}"))?;
            if !output.status.success() {
                return Err(format!(
                    "netstat -p {protocol} ended with {}",
                    output.status
                ));
            }
            sockets.extend(netstat_udp(&String::from_utf8_lossy(&output.stdout), pid));
        }
        Ok(sockets)
    } else {
        let output = tokio::process::Command::new("lsof")
            .args(["-nP", "-a", "-p", &pid.to_string(), "-iUDP", "-Fn"])
            .output()
            .await
            .map_err(|error| format!("lsof: {error}"))?;
        // lsof ends with 1 when the process holds no such socket.
        if !output.status.success() && !output.stdout.is_empty() {
            return Err(format!("lsof ended with {}", output.status));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix('n'))
            .map(str::to_owned)
            .collect())
    }
}

/// The local addresses of `pid`'s UDP sockets in `netstat -ano` output,
/// whose rows read `UDP <local> <foreign> <pid>`.
fn netstat_udp(text: &str, pid: u32) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let owner = fields.last()?.parse::<u32>().ok()?;
            (fields.len() == 4 && fields[0].eq_ignore_ascii_case("UDP") && owner == pid)
                .then(|| fields[1].to_owned())
        })
        .collect()
}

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

#[cfg(test)]
mod tests {
    use super::netstat_udp;

    #[test]
    fn netstat_rows_of_one_process() {
        let text = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  UDP    0.0.0.0:5353           *:*                                    4112\r\n  UDP    0.0.0.0:61022          *:*                                    20976\r\n  UDP    [::]:61023             *:*                                    20976\r\n  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       20976\r\n  UDP    127.0.0.1:1900         *:*                                    209760\r\n";
        assert_eq!(
            netstat_udp(text, 20_976),
            vec!["0.0.0.0:61022".to_owned(), "[::]:61023".to_owned()]
        );
        assert!(netstat_udp(text, 1).is_empty());
    }
}
