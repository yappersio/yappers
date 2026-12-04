//! The intensive run's bot commands (`orch::intensive`):
//!
//! - `impair` / `impair_counters`: hub-net's in-process impairment profile
//!   (latency, jitter, loss bursts, datagram bandwidth cap) and what it did;
//! - `proc_stats`: this process's own resident and private memory, open
//!   handles or file descriptors and threads, read by the bot itself so a
//!   remote host reports the same numbers the local sampler reads;
//! - `space_checkpoint`: a Space's newest effective governance checkpoint
//!   and the state root this device recomputed for it.

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks;
use hub_net::swarm_hooks::{Impairment, impair_counters, impairment, set_impairment};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult};

/// The intensive commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "impair" => {
            let number = |key: &str| args.get(key).and_then(Value::as_u64).unwrap_or(0);
            let profile = Impairment {
                delay_ms: number("delayMs"),
                jitter_ms: number("jitterMs"),
                loss_pct: args.get("lossPct").and_then(Value::as_f64).unwrap_or(0.0),
                loss_burst: u32::try_from(number("lossBurst")).unwrap_or(1),
                rate_kbps: number("rateKbps"),
            };
            tracing::warn!(target: "swarm", ?profile, "impairment set");
            set_impairment(Some(profile));
            Ok(json!({ "on": impairment().is_some(), "counters": counters() }))
        }
        "impair_counters" => Ok(json!({ "on": impairment().is_some(), "counters": counters() })),
        "proc_stats" => Ok(proc_stats()),
        "space_checkpoint" => match args.get("spaceId").and_then(Value::as_str) {
            Some(space) => swarm_hooks::coverage::space_checkpoint(&bot.state, space)
                .map_err(|detail| CmdError::new("space_checkpoint", detail)),
            None => Err(CmdError::bad_args("missing string `spaceId`")),
        },
        _ => return None,
    })
}

fn counters() -> Value {
    let counters = impair_counters();
    json!({
        "datagramsSeen": counters.datagrams_seen,
        "datagramsDropped": counters.datagrams_dropped,
        "datagramsPoliced": counters.datagrams_policed,
        "datagramsDelayed": counters.datagrams_delayed,
        "reliableDelayed": counters.reliable_delayed,
        "reliablePenalties": counters.reliable_penalties,
        "reliableDelayMs": counters.reliable_delay_ms,
    })
}

/// `{ pid, rssBytes, privateBytes, handles, threads }`; a figure the platform
/// does not give is null. `handles` is open handles on Windows and open file
/// descriptors elsewhere.
fn proc_stats() -> Value {
    let pid = std::process::id();
    let (rss, private, handles, threads) = imp::read(pid);
    json!({
        "pid": pid,
        "rssBytes": rss,
        "privateBytes": private,
        "handles": handles,
        "threads": threads,
    })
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
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetCurrentProcess, GetProcessHandleCount},
        },
    };

    pub fn read(pid: u32) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
        let process = unsafe { GetCurrentProcess() };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(0),
            ..PROCESS_MEMORY_COUNTERS_EX::default()
        };
        // SAFETY: the pseudo handle needs no closing; `counters` is live and sized.
        let memory_ok = unsafe {
            K32GetProcessMemoryInfo(
                process,
                std::ptr::from_mut(&mut counters).cast(),
                counters.cb,
            )
        } != 0;
        let mut handles = 0_u32;
        // SAFETY: the out-pointer is a live local.
        let handles_ok = unsafe { GetProcessHandleCount(process, &mut handles) } != 0;
        (
            memory_ok.then_some(counters.WorkingSetSize as u64),
            memory_ok.then_some(counters.PrivateUsage as u64),
            handles_ok.then_some(u64::from(handles)),
            threads(pid),
        )
    }

    fn threads(pid: u32) -> Option<u64> {
        // SAFETY: a snapshot handle, checked and closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = THREADENTRY32 {
            dwSize: u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap_or(0),
            ..THREADENTRY32::default()
        };
        let mut count = 0_u64;
        // SAFETY: `entry` is live and sized; the snapshot is ours.
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                count += 1;
            }
            // SAFETY: as above.
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        // SAFETY: the handle is ours.
        unsafe {
            CloseHandle(snapshot);
        }
        Some(count)
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub fn read(_pid: u32) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let field = |name: &str| {
            status
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|value| value.parse::<u64>().ok())
        };
        let rss = field("VmRSS:").map(|kib| kib * 1024);
        let anon = field("RssAnon:").map(|kib| kib * 1024);
        let fds = std::fs::read_dir("/proc/self/fd")
            .ok()
            .map(|dir| dir.count() as u64);
        (rss, anon, fds, field("Threads:"))
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
mod imp {
    pub fn read(pid: u32) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
        let ps = |args: &[&str]| {
            std::process::Command::new("ps")
                .args(args)
                .output()
                .ok()
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let pid = pid.to_string();
        let rss = ps(&["-o", "rss=", "-p", &pid])
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(|kib| kib * 1024);
        // `ps -M` lists one line per thread after its header.
        let threads = ps(&["-M", "-p", &pid])
            .map(|text| text.lines().count().saturating_sub(1) as u64)
            .filter(|count| *count > 0);
        let fds = std::fs::read_dir("/dev/fd")
            .ok()
            .map(|dir| dir.count() as u64);
        (rss, None, fds, threads)
    }
}
