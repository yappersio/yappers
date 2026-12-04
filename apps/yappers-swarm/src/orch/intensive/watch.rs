//! The intensive run's call watch: every bot command the orchestrator sends
//! (`Fleet::call`), with its device, start, end and outcome, and the ones
//! still outstanding, so the hang detector can name a command pending past
//! its bound and the slowdown detector can read command latency per window.
//! Installed only by the intensive run; elsewhere `begin` is one atomic load.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::Serialize;

use crate::now_ms;

/// One finished command.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallSample {
    pub device: String,
    pub cmd: String,
    pub started: u64,
    pub finished: u64,
    /// The error code; `None` for an answer.
    pub error: Option<String>,
}

/// One command still outstanding.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InFlight {
    pub token: u64,
    pub device: String,
    pub cmd: String,
    pub started: u64,
}

#[derive(Default)]
pub struct CallWatch {
    next: AtomicU64,
    in_flight: Mutex<BTreeMap<u64, InFlight>>,
    done: Mutex<Vec<CallSample>>,
}

static WATCH: OnceLock<Arc<CallWatch>> = OnceLock::new();

/// Installs the process's call watch (once) and returns it.
pub fn install() -> Arc<CallWatch> {
    Arc::clone(WATCH.get_or_init(Arc::default))
}

/// A call starts; `None` when no watch is installed.
pub fn begin(device: &str, cmd: &str) -> Option<u64> {
    let watch = WATCH.get()?;
    let token = watch.next.fetch_add(1, Ordering::AcqRel);
    watch
        .in_flight
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            token,
            InFlight {
                token,
                device: device.to_owned(),
                cmd: cmd.to_owned(),
                started: now_ms(),
            },
        );
    Some(token)
}

/// The call `token` ended with `error` (`None`: answered).
pub fn end(token: Option<u64>, error: Option<String>) {
    let (Some(token), Some(watch)) = (token, WATCH.get()) else {
        return;
    };
    let started = watch
        .in_flight
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&token);
    if let Some(call) = started {
        watch
            .done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(CallSample {
                device: call.device,
                cmd: call.cmd,
                started: call.started,
                finished: now_ms(),
                error,
            });
    }
}

impl CallWatch {
    /// The calls outstanding now.
    #[must_use]
    pub fn in_flight(&self) -> Vec<InFlight> {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Every finished call so far.
    #[must_use]
    pub fn samples(&self) -> Vec<CallSample> {
        self.done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
