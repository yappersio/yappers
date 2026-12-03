//! Shared load helpers for the lifetime and spam stress ranks: a small pool
//! of reusable bot slots, each wiped and signed up as a fresh stranger.
use super::call_within;
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Reusable stranger slots in the rank fixtures.
pub(super) const SLOTS: usize = 8;

pub(super) fn count(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

pub(super) fn millis(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

/// Stops `device`, wipes its account and work directories, starts it empty
/// and waits for its command API. The next `create_account` is a new account.
pub(super) async fn restart_blank(exec: &Arc<Exec>, device: &str) -> Result<(), String> {
    let slot = exec
        .fleet
        .slot(device)
        .ok_or_else(|| format!("{device}: spam slot missing"))?;
    exec.fleet.quit(&slot, Duration::from_secs(5)).await;
    let mut last = None;
    for attempt in 0..20 {
        match std::fs::remove_dir_all(&slot.data_dir) {
            Ok(()) => {
                last = None;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                last = None;
                break;
            }
            Err(error) => {
                last = Some(error);
                if attempt < 19 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    }
    if let Some(error) = last {
        return Err(format!("{device}: data directory: {error}"));
    }
    let _ = std::fs::remove_dir_all(&slot.work_dir);
    exec.fleet.start(&slot).await?;
    if !exec.fleet.wait_online(&slot, Duration::from_secs(30)).await {
        return Err(format!("{device}: did not come online"));
    }
    Ok(())
}

/// Creates a fresh account on `device` and returns its account id.
pub(super) async fn signup(
    exec: &Arc<Exec>,
    device: &str,
    display_name: &str,
) -> Result<String, String> {
    let info = call_within(
        exec,
        device,
        "create_account",
        json!({"displayName":display_name}),
        Duration::from_secs(180),
    )
    .await?;
    info["accountId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{device}: account id missing: {info}"))
}

/// One fresh stranger: wipe the slot, sign up and send a friend request to
/// `target` through its permanent code.
pub(super) async fn fresh_request(
    exec: &Arc<Exec>,
    device: &str,
    display_name: &str,
    code: &str,
    target: &str,
) -> Result<Value, String> {
    restart_blank(exec, device).await?;
    signup(exec, device, display_name).await?;
    call_within(
        exec,
        device,
        "request_friend",
        json!({
            "kind":"permanent",
            "code":code,
            "displayName":display_name,
            "expectedAccountId":target,
        }),
        Duration::from_secs(180),
    )
    .await
}

/// What one stranger burst did.
pub(super) struct Burst {
    pub attempted: usize,
    pub sent: usize,
    pub failed: usize,
    pub errors: BTreeMap<String, usize>,
    pub elapsed_ms: u64,
}

/// Runs `count` fresh stranger signups and requests across `devices`.
pub(super) async fn burst(
    exec: &Arc<Exec>,
    devices: &[String],
    code_device: &str,
    target: &str,
    count: usize,
    label: &str,
) -> Burst {
    let started = Instant::now();
    let next = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(AtomicUsize::new(0));
    let errors = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let code = Arc::new(Mutex::new(String::new()));
    let mut tasks = tokio::task::JoinSet::new();
    for device in devices {
        let exec = Arc::clone(exec);
        let device = device.clone();
        let code_device = code_device.to_owned();
        let target = target.to_owned();
        let label = label.to_owned();
        let next = Arc::clone(&next);
        let sent = Arc::clone(&sent);
        let errors = Arc::clone(&errors);
        let code = Arc::clone(&code);
        tasks.spawn(async move {
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= count {
                    break;
                }
                // The receiver's work level rises as the pending window
                // fills; every batch resolves the current code ticket again.
                let resolved =
                    if index.is_multiple_of(64) || code.lock().map_or(true, |c| c.is_empty()) {
                        call_within(
                            &exec,
                            &code_device,
                            "friend_code",
                            json!({"kind":"permanent"}),
                            Duration::from_secs(60),
                        )
                        .await
                        .ok()
                        .and_then(|value| value["code"].as_str().map(str::to_owned))
                    } else {
                        None
                    };
                if let Some(resolved) = resolved {
                    *code
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = resolved;
                }
                let code = code
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                if code.is_empty() {
                    *errors
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .entry("friend_code".to_owned())
                        .or_insert(0) += 1;
                    continue;
                }
                let name = format!("{label}-{index}");
                match fresh_request(&exec, &device, &name, &code, &target).await {
                    Ok(_) => {
                        sent.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => {
                        *errors
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .entry(error)
                            .or_insert(0) += 1;
                    }
                }
            }
        });
    }
    while tasks.join_next().await.is_some() {}
    let sent = sent.load(Ordering::Acquire);
    Burst {
        attempted: count,
        sent,
        failed: count.saturating_sub(sent),
        errors: match Arc::try_unwrap(errors) {
            Ok(lock) => lock
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Err(shared) => shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        },
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn a_missing_scale_uses_its_default() {
        assert_eq!(count("HUB_SWARM_TEST_MISSING_SCALE", 7), 7);
    }
}
