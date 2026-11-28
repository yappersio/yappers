//! Note 33, S7: mini app realtime in a DM (webxdc `joinRealtimeChannel`).
//!
//! Only memory: no inbox, outbox, receipt, archive, mailbox or store writer is
//! called here, and nothing is parked or replayed. A device takes part in an
//! instance's realtime only while an open view joined it
//! ([`HubApp::join_webxdc_realtime`]); leaving, or joining again, ends the
//! earlier channel at once.
//!
//! A frame goes to the friend's current devices that hold a live friend-packet
//! connection ([`crate::DmTypingSender::send_app_realtime`]), as a typing
//! notice does: no dial, so a friend that is offline gets nothing. A received
//! frame was proved by its connection; this module takes it only when this
//! device joined the frame's instance, the instance is a DM with exactly the
//! sender, the sender's device is current ([`HubApp::receive_dm_app_realtime`])
//! and the sender's byte bucket holds it. The sender's own host judges the same
//! bucket before it sends. Anything over budget is dropped, never queued.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

use hub_core::{
    ids::{AccountId, DeviceId},
    webxdc::WebxdcInstanceId,
    webxdc_realtime::{RealtimeBucket, RealtimeVerdict, WEBXDC_REALTIME_MAX_BYTES},
};
use hub_store::WebxdcPlace;
use tokio::{sync::mpsc, time::Instant};

use crate::HubApp;

/// The most received frames one joined channel holds before the view takes
/// them; a frame past it is dropped.
pub const WEBXDC_REALTIME_INBOX_FRAMES: usize = 64;

/// Why a realtime join or send was refused.
#[derive(Debug, thiserror::Error)]
pub enum WebxdcRealtimeError {
    #[error("the mini app instance is not on this device")]
    InstanceMissing,
    #[error("this mini app instance has no live session here")]
    Unsupported,
    #[error("this device has not joined the instance's realtime channel")]
    NotJoined,
    #[error("the realtime frame is larger than 128,000 bytes")]
    TooLarge,
    #[error("the realtime frame is over the sender's budget and was dropped")]
    OverBudget,
    #[error("the local mini app store is unavailable")]
    Store,
    #[error(transparent)]
    Live(#[from] crate::DmTypingError),
}

/// What a sent frame reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebxdcRealtimeSendOutcome {
    /// At least one of the friend's devices took it.
    Written,
    /// No device of the friend holds a live connection: the frame is gone.
    NoLiveConnection,
}

/// The frames a joined channel receives, payload bytes only: the app is never
/// told who sent one.
#[derive(Debug)]
pub struct WebxdcRealtimeChannel {
    pub frames: mpsc::Receiver<Vec<u8>>,
}

struct Joined {
    peer: AccountId,
    inbox: mpsc::Sender<Vec<u8>>,
    /// This device's own bucket: its host judges a frame before sending it.
    own: RealtimeBucket,
    /// One bucket per sending device of the peer; the peer's current device
    /// roster bounds it.
    senders: BTreeMap<DeviceId, RealtimeBucket>,
}

/// Every joined realtime channel of this app, by account and instance.
pub(crate) struct WebxdcRealtimeRegistry {
    joined: Mutex<BTreeMap<(AccountId, WebxdcInstanceId), Joined>>,
    started: Instant,
}

impl Default for WebxdcRealtimeRegistry {
    fn default() -> Self {
        Self {
            joined: Mutex::new(BTreeMap::new()),
            started: Instant::now(),
        }
    }
}

impl WebxdcRealtimeRegistry {
    fn now_ms(&self) -> u64 {
        u64::try_from(
            Instant::now()
                .saturating_duration_since(self.started)
                .as_millis(),
        )
        .unwrap_or(u64::MAX)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<(AccountId, WebxdcInstanceId), Joined>> {
        self.joined.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The peer of a joined channel, once this device's own bucket took a
    /// frame of `bytes`.
    pub(crate) fn take_send(
        &self,
        account: AccountId,
        instance: WebxdcInstanceId,
        bytes: usize,
    ) -> Result<AccountId, WebxdcRealtimeError> {
        if bytes > WEBXDC_REALTIME_MAX_BYTES {
            return Err(WebxdcRealtimeError::TooLarge);
        }
        let now = self.now_ms();
        let mut joined = self.lock();
        let channel = joined
            .get_mut(&(account, instance))
            .ok_or(WebxdcRealtimeError::NotJoined)?;
        match channel.own.admit(bytes, now) {
            RealtimeVerdict::Pass => Ok(channel.peer),
            RealtimeVerdict::Drop | RealtimeVerdict::Expel => Err(WebxdcRealtimeError::OverBudget),
        }
    }

    /// Hands a verified frame from `peer`'s `device` to the channel `account`
    /// joined for `instance`. Dropped when nothing joined it, when the
    /// instance is a DM with another account, when the sender's bucket is
    /// spent or when the view has not taken earlier frames yet.
    fn deliver(
        &self,
        account: AccountId,
        instance: WebxdcInstanceId,
        peer: AccountId,
        device: DeviceId,
        payload: Vec<u8>,
    ) -> bool {
        let now = self.now_ms();
        let mut joined = self.lock();
        let Some(channel) = joined.get_mut(&(account, instance)) else {
            return false;
        };
        if channel.peer != peer {
            return false;
        }
        let bucket = channel
            .senders
            .entry(device)
            .or_insert_with(|| RealtimeBucket::new(now));
        if bucket.admit(payload.len(), now) != RealtimeVerdict::Pass {
            return false;
        }
        channel.inbox.try_send(payload).is_ok()
    }
}

impl HubApp {
    /// Joins `instance`'s realtime channel on this device for `account`. Only a
    /// DM instance has one here; a channel instance's live session is a voice
    /// session, which this does not start. A second join replaces the first,
    /// whose frames end.
    pub fn join_webxdc_realtime(
        &self,
        account: AccountId,
        instance: WebxdcInstanceId,
    ) -> Result<WebxdcRealtimeChannel, WebxdcRealtimeError> {
        let record = self
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| WebxdcRealtimeError::Store)?
            .ok_or(WebxdcRealtimeError::InstanceMissing)?;
        let WebxdcPlace::Dm { peer, .. } = record.place else {
            return Err(WebxdcRealtimeError::Unsupported);
        };
        let (inbox, frames) = mpsc::channel(WEBXDC_REALTIME_INBOX_FRAMES);
        let now = self.webxdc_realtime.now_ms();
        self.webxdc_realtime.lock().insert(
            (account, instance),
            Joined {
                peer,
                inbox,
                own: RealtimeBucket::new(now),
                senders: BTreeMap::new(),
            },
        );
        Ok(WebxdcRealtimeChannel { frames })
    }

    /// Leaves `instance`'s realtime channel; its receiver ends. Nothing when
    /// it was not joined.
    pub fn leave_webxdc_realtime(&self, account: AccountId, instance: WebxdcInstanceId) {
        self.webxdc_realtime.lock().remove(&(account, instance));
    }

    /// Leaves every realtime channel of `account`: a lock, an account switch
    /// or the end of its network.
    pub fn leave_all_webxdc_realtime(&self, account: AccountId) {
        self.webxdc_realtime
            .lock()
            .retain(|(owner, _), _| *owner != account);
    }

    /// Whether this device joined `instance`'s realtime channel.
    #[must_use]
    pub fn webxdc_realtime_joined(&self, account: AccountId, instance: WebxdcInstanceId) -> bool {
        self.webxdc_realtime
            .lock()
            .contains_key(&(account, instance))
    }

    /// A frame whose connection proof verified, from the device at the other
    /// end of that connection: delivered only when the receiving account is
    /// this app's, the frame names this device's account, the sender is a
    /// current contact device on exactly that connection's endpoint, and the
    /// joined instance is a DM with the sender.
    pub(crate) fn receive_dm_app_realtime(
        &self,
        epoch: u64,
        device: crate::dm_typing::LocalTypingBinding,
        endpoint: hub_core::ids::IrohEndpointId,
        frame: hub_core::webxdc_realtime::DmAppRealtimeFrame,
    ) -> Result<bool, crate::DmTypingError> {
        let body = frame.unsigned;
        let (identity, _roster) = self.check_live_sender(
            epoch,
            device,
            endpoint,
            crate::dm_typing::LiveSender {
                to_account: body.to_account,
                from_account: body.from_account,
                from_device: body.from_device,
                device_generation: body.device_generation,
            },
            crate::dm_typing::LiveOwner::Typing,
        )?;
        Ok(self.webxdc_realtime.deliver(
            identity.account_id(),
            body.instance,
            body.from_account,
            body.from_device,
            body.payload.into_inner(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry_with(peer: AccountId) -> (WebxdcRealtimeRegistry, mpsc::Receiver<Vec<u8>>) {
        let registry = WebxdcRealtimeRegistry::default();
        let (inbox, frames) = mpsc::channel(WEBXDC_REALTIME_INBOX_FRAMES);
        registry.lock().insert(
            (AccountId::from_bytes([1; 32]), [7; 16]),
            Joined {
                peer,
                inbox,
                own: RealtimeBucket::new(0),
                senders: BTreeMap::new(),
            },
        );
        (registry, frames)
    }

    #[tokio::test]
    async fn a_frame_reaches_only_the_joined_instance_of_its_own_peer() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let (registry, mut frames) = registry_with(peer);
        let device = DeviceId::from_bytes([3; 32]);
        assert!(registry.deliver(local, [7; 16], peer, device, b"hi".to_vec()));
        assert_eq!(frames.recv().await.unwrap(), b"hi");
        // Another account, or an instance this device did not join, gets nothing.
        let stranger = AccountId::from_bytes([4; 32]);
        assert!(!registry.deliver(local, [7; 16], stranger, device, b"x".to_vec()));
        assert!(!registry.deliver(local, [8; 16], peer, device, b"x".to_vec()));
        assert!(frames.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_sender_over_its_bucket_is_dropped_not_queued() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let (registry, mut frames) = registry_with(peer);
        let device = DeviceId::from_bytes([3; 32]);
        assert!(registry.deliver(local, [7; 16], peer, device, vec![1; 128_000]));
        assert!(!registry.deliver(local, [7; 16], peer, device, vec![2; 64_000]));
        assert_eq!(frames.recv().await.unwrap().len(), 128_000);
        assert!(
            frames.try_recv().is_err(),
            "the dropped frame never arrives"
        );
        // The host's own bucket judges sends the same way.
        assert!(registry.take_send(local, [7; 16], 128_000).is_ok());
        assert!(matches!(
            registry.take_send(local, [7; 16], 64_000),
            Err(WebxdcRealtimeError::OverBudget)
        ));
        assert!(matches!(
            registry.take_send(local, [7; 16], 128_001),
            Err(WebxdcRealtimeError::TooLarge)
        ));
        assert!(matches!(
            registry.take_send(local, [8; 16], 1),
            Err(WebxdcRealtimeError::NotJoined)
        ));
    }

    #[tokio::test]
    async fn a_full_inbox_drops_the_newest_frame() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let (registry, mut frames) = registry_with(peer);
        let device = DeviceId::from_bytes([3; 32]);
        for index in 0..WEBXDC_REALTIME_INBOX_FRAMES {
            assert!(registry.deliver(
                local,
                [7; 16],
                peer,
                device,
                vec![u8::try_from(index % 250).unwrap()]
            ));
        }
        assert!(!registry.deliver(local, [7; 16], peer, device, vec![9]));
        let mut taken = 0;
        while frames.try_recv().is_ok() {
            taken += 1;
        }
        assert_eq!(taken, WEBXDC_REALTIME_INBOX_FRAMES);
    }
}
