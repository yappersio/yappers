//! `--coverage app-live`: a channel Yapp's live session as the runner joins it
//! (`DesktopState::webxdc_realtime_join`), with every received frame stamped
//! the moment it arrives, so the probe reads latency and loss.
//!
//! A burst sends frames named `"{tag}:{sequence}:{sent_ms}"`, padded with `.`
//! to `bytes`, the sender's wall clock in them; a receiver's stamp is its own
//! wall clock. Hosts of one run keep NTP time, so the difference is the
//! latency within their clock skew.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hub_core::{ids::AccountId, webxdc::WebxdcInstanceId};

use crate::state::{
    DesktopState, DesktopStateError,
    webxdc::{RealtimeCarrier, RealtimeRefusal},
};

/// What one account's joined session received, each frame with its arrival
/// time in wall-clock milliseconds.
type Received = Arc<Mutex<Vec<(String, u64)>>>;

struct Joined {
    instance: WebxdcInstanceId,
    received: Received,
    pump: tokio::task::JoinHandle<()>,
}

static JOINED: Mutex<BTreeMap<AccountId, Joined>> = Mutex::new(BTreeMap::new());

fn joined() -> MutexGuard<'static, BTreeMap<AccountId, Joined>> {
    JOINED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn unavailable() -> DesktopStateError {
    DesktopStateError::Webxdc("webxdc_unavailable")
}

/// Joins the live session of the channel Yapp message `operation_id` starts.
pub async fn join(
    state: &DesktopState,
    space_id: &str,
    channel_id: &str,
    operation_id: &str,
) -> Result<(), DesktopStateError> {
    let account = state.event_account_id().ok_or_else(unavailable)?;
    let record = state
        .webxdc_channel_instance(space_id, channel_id, operation_id)
        .await?
        .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
    let joined_session = state
        .webxdc_realtime_join(account, record.instance)
        .await
        .map_err(|refusal: RealtimeRefusal| DesktopStateError::Webxdc(refusal.reason()))?;
    if joined_session.carrier != RealtimeCarrier::Channel {
        return Err(unavailable());
    }
    let received: Received = Arc::default();
    let into = Arc::clone(&received);
    let mut frames = joined_session.frames;
    let pump = tokio::spawn(async move {
        while let Some(frame) = frames.recv().await {
            let at = now_ms();
            let text = String::from_utf8_lossy(&frame).into_owned();
            into.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((text, at));
        }
    });
    if let Some(previous) = joined().insert(
        account,
        Joined {
            instance: record.instance,
            received,
            pump,
        },
    ) {
        previous.pump.abort();
    }
    Ok(())
}

/// Sends `count` frames `interval_ms` apart, each `bytes` long at least,
/// named after `tag`; answers how many the session took.
pub async fn burst(
    state: &DesktopState,
    tag: &str,
    count: u32,
    interval_ms: u64,
    bytes: usize,
) -> Result<u32, DesktopStateError> {
    let account = state.event_account_id().ok_or_else(unavailable)?;
    let instance = joined()
        .get(&account)
        .map(|joined| joined.instance)
        .ok_or(DesktopStateError::Webxdc("webxdc_not_joined"))?;
    let mut sent = 0;
    for sequence in 1..=count {
        let mut frame = format!("{tag}:{sequence}:{}", now_ms()).into_bytes();
        if frame.len() < bytes {
            frame.resize(bytes, b'.');
        }
        if state
            .webxdc_channel_realtime_send(account, instance, frame)
            .is_ok()
        {
            sent += 1;
        }
        if interval_ms > 0 {
            tokio::time::sleep(Duration::from_millis(interval_ms)).await;
        }
    }
    Ok(sent)
}

/// Every frame received so far, each as `[name, arrival_ms]` with the padding
/// cut off.
#[must_use]
pub fn received(state: &DesktopState) -> Vec<(String, u64)> {
    let Some(account) = state.event_account_id() else {
        return Vec::new();
    };
    joined().get(&account).map_or_else(Vec::new, |joined| {
        joined
            .received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(text, at)| (text.trim_end_matches('.').to_owned(), *at))
            .collect()
    })
}

/// Leaves the live session; nothing of it stays.
pub fn leave(state: &DesktopState) {
    let Some(account) = state.event_account_id() else {
        return;
    };
    if let Some(joined) = joined().remove(&account) {
        joined.pump.abort();
        state.webxdc_realtime_leave(account, joined.instance, RealtimeCarrier::Channel);
    }
}

/// How many live frames this device's sessions were handed at all.
#[must_use]
pub fn frames_seen() -> u64 {
    hub_app::swarm_hooks::app_live_frames_seen()
}
