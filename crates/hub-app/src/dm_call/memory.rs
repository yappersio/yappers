//! An in-memory network for DM call tests: devices of accounts, each an
//! application instance, that ring each other without a handshake. A ring
//! is a pair of signal channels; closing a side is dropping it, and media
//! runs until either side stops it.

use std::{
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use hub_core::{
    ids::{AccountId, AudioSessionId, DeviceId},
    ring_holds::RingHolds,
};
use hub_net::live_audio::CallSignal;
use tokio::sync::{Notify, mpsc};

use super::{
    DmCallTransport, RingDialFailure, RingTarget,
    link::{LinkCommand, LinkEvent, LinkEvents, LinkId, RingSession},
};
use crate::HubApp;

/// One side of an in-memory ring.
pub(crate) struct MemoryRing {
    outgoing: mpsc::UnboundedSender<CallSignal>,
    incoming: mpsc::UnboundedReceiver<CallSignal>,
}

impl MemoryRing {
    pub(super) fn pair() -> (Self, Self) {
        let (first_out, second_in) = mpsc::unbounded_channel();
        let (second_out, first_in) = mpsc::unbounded_channel();
        (
            Self {
                outgoing: first_out,
                incoming: first_in,
            },
            Self {
                outgoing: second_out,
                incoming: second_in,
            },
        )
    }

    /// Sends a final signal and closes this side.
    pub(super) fn answer(self, signal: CallSignal) {
        let _ = self.outgoing.send(signal);
    }
}

/// The in-memory network's devices.
#[derive(Default)]
pub(crate) struct MemoryNetwork {
    devices: Mutex<Vec<MemoryDevice>>,
    /// F4: each device's latest ring-holds record, as the account-core sync carries it to
    /// its siblings.
    ring_holds: Mutex<Vec<(AccountId, DeviceId, RingHolds)>>,
}

struct MemoryDevice {
    account_id: AccountId,
    device_id: DeviceId,
    app: Weak<HubApp>,
    online: bool,
    /// The device's authority was withdrawn: it is no longer a ring target.
    withdrawn: bool,
    /// The device runs a build without the call protocol (D7).
    lacks_call_protocol: bool,
    /// Holds the caller's side of a ring to this device back until notified.
    held_dial: Option<Arc<Notify>>,
    /// How long a dial to this device waits for an answer while it is offline.
    silence: Duration,
    /// The dials to this device: all, those running, and the most that ran at once.
    dials: DialCount,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DialCount {
    pub(crate) started: usize,
    pub(crate) running: usize,
    pub(crate) most_at_once: usize,
}

impl MemoryNetwork {
    /// Adds `app` as `device_id` of `account_id`, online, and attaches this
    /// network as its DM call transport; returns the number it is attached
    /// as.
    pub(crate) fn join(
        self: &Arc<Self>,
        app: &Arc<HubApp>,
        account_id: AccountId,
        device_id: DeviceId,
    ) -> u64 {
        self.devices().push(MemoryDevice {
            account_id,
            device_id,
            app: Arc::downgrade(app),
            online: true,
            withdrawn: false,
            lacks_call_protocol: false,
            held_dial: None,
            silence: Duration::ZERO,
            dials: DialCount::default(),
        });
        app.dm_calls()
            .attach(DmCallTransport::Memory(MemoryTransport {
                network: Arc::clone(self),
                account_id,
                device_id,
            }))
    }

    /// Attaches `app`'s DM calls anew as the device that already joined, as
    /// its account network's restart does: a new attachment number.
    pub(crate) fn restart(
        self: &Arc<Self>,
        app: &Arc<HubApp>,
        account_id: AccountId,
        device_id: DeviceId,
    ) -> u64 {
        app.dm_calls()
            .attach(DmCallTransport::Memory(MemoryTransport {
                network: Arc::clone(self),
                account_id,
                device_id,
            }))
    }

    /// Takes `device_id` off the network: its account still lists it, but
    /// a ring to it goes nowhere.
    pub(crate) fn go_offline(&self, device_id: DeviceId) {
        for device in self.devices().iter_mut() {
            if device.device_id == device_id {
                device.online = false;
            }
        }
    }

    /// Puts `device_id` back on the network.
    pub(crate) fn go_online(&self, device_id: DeviceId) {
        for device in self.devices().iter_mut() {
            if device.device_id == device_id {
                device.online = true;
            }
        }
    }

    /// Withdraws `device_id`'s authority: it is no longer a ring target.
    pub(crate) fn withdraw_device(&self, device_id: DeviceId) {
        self.change(device_id, |device| device.withdrawn = true);
    }

    /// Makes `device_id` refuse the call protocol, as a build without it
    /// does in the handshake (D7).
    pub(crate) fn lack_call_protocol(&self, device_id: DeviceId) {
        for device in self.devices().iter_mut() {
            if device.device_id == device_id {
                device.lacks_call_protocol = true;
            }
        }
    }

    /// Makes every later ring to `device_id` ring it at once while its
    /// caller learns of the ring only once the returned notify fires: a slow
    /// handshake on the caller's side.
    pub(crate) fn hold_dials(&self, device_id: DeviceId) -> Arc<Notify> {
        let held = Arc::new(Notify::new());
        for device in self.devices().iter_mut() {
            if device.device_id == device_id {
                device.held_dial = Some(Arc::clone(&held));
            }
        }
        held
    }

    /// Makes a dial to `device_id` while it is offline go unanswered for `silence` before it
    /// fails, as a real one does.
    pub(crate) fn answer_nothing_for(&self, device_id: DeviceId, silence: Duration) {
        self.change(device_id, |device| device.silence = silence);
    }

    /// The dials to `device_id` so far.
    pub(crate) fn dials(&self, device_id: DeviceId) -> DialCount {
        self.devices()
            .iter()
            .find(|device| device.device_id == device_id)
            .map(|device| device.dials)
            .unwrap_or_default()
    }

    fn change(&self, device_id: DeviceId, change: impl FnOnce(&mut MemoryDevice)) {
        if let Some(device) = self
            .devices()
            .iter_mut()
            .find(|device| device.device_id == device_id)
        {
            change(device);
        }
    }

    /// F4: `device` of `account` signs `holds` as its latest ring-holds record.
    pub(crate) fn publish_ring_holds(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        holds: RingHolds,
    ) {
        let mut records = self
            .ring_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        records.retain(|(account, device, _)| (*account, *device) != (account_id, device_id));
        records.push((account_id, device_id, holds));
    }

    fn devices(&self) -> std::sync::MutexGuard<'_, Vec<MemoryDevice>> {
        self.devices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One running dial, counted on its device until it is dropped.
struct Dialing {
    network: Arc<MemoryNetwork>,
    device_id: DeviceId,
}

impl Dialing {
    fn start(network: &Arc<MemoryNetwork>, device_id: DeviceId) -> Self {
        network.change(device_id, |device| {
            device.dials.started += 1;
            device.dials.running += 1;
            device.dials.most_at_once = device.dials.most_at_once.max(device.dials.running);
        });
        Self {
            network: Arc::clone(network),
            device_id,
        }
    }
}

impl Drop for Dialing {
    fn drop(&mut self) {
        self.network
            .change(self.device_id, |device| device.dials.running -= 1);
    }
}

/// One device's view of the in-memory network.
pub(crate) struct MemoryTransport {
    network: Arc<MemoryNetwork>,
    account_id: AccountId,
    device_id: DeviceId,
}

impl MemoryTransport {
    pub(super) const fn device_id(&self) -> DeviceId {
        self.device_id
    }
    pub(super) const fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub(super) fn publish_ring_holds(&self, holds: RingHolds) {
        self.network
            .publish_ring_holds(self.account_id, self.device_id, holds);
    }

    /// When the latest hold of `caller` by another device of this account ends.
    pub(super) fn sibling_ring_hold(&self, caller: AccountId, now_ms: u64) -> Option<u64> {
        self.network
            .ring_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(account, device, _)| *account == self.account_id && *device != self.device_id)
            .filter_map(|(_, _, holds)| holds.hold(caller, now_ms))
            .max()
    }

    /// Every active device of `peer_account_id`, online or not.
    pub(super) fn targets(&self, peer_account_id: AccountId) -> Vec<RingTarget> {
        self.network
            .devices()
            .iter()
            .filter(|device| device.account_id == peer_account_id && !device.withdrawn)
            .map(|device| RingTarget::Memory(device.device_id))
            .collect()
    }

    /// Rings `device_id`: its application gets the other side of a fresh
    /// ring, `None` while it is offline.
    pub(super) async fn dial(
        &self,
        call_id: AudioSessionId,
        device_id: DeviceId,
        video: bool,
    ) -> Result<RingSession, RingDialFailure> {
        if self
            .network
            .devices()
            .iter()
            .any(|device| device.device_id == device_id && device.withdrawn)
        {
            return Err(RingDialFailure::Unreachable);
        }
        let _dialing = Dialing::start(&self.network, device_id);
        let silence = self
            .network
            .devices()
            .iter()
            .find(|device| device.device_id == device_id && !device.online)
            .map(|device| device.silence);
        if let Some(silence) = silence {
            tokio::time::sleep(silence).await;
            return Err(RingDialFailure::Unreachable);
        }
        let (app, held_dial) = {
            let devices = self.network.devices();
            let device = devices
                .iter()
                .find(|device| device.device_id == device_id)
                .ok_or(RingDialFailure::Unreachable)?;
            if device.lacks_call_protocol {
                return Err(RingDialFailure::PeerLacksProtocol);
            }
            let app = device.app.upgrade().ok_or(RingDialFailure::Unreachable)?;
            (app, device.held_dial.clone())
        };
        let (caller, callee) = MemoryRing::pair();
        super::incoming_ring(
            &app,
            RingSession::Memory(callee),
            self.account_id,
            call_id,
            video,
        );
        if let Some(held_dial) = held_dial {
            held_dial.notified().await;
        }
        Ok(RingSession::Memory(caller))
    }
}

/// A memory ring's link task, as `link.rs`'s live one: signals both ways
/// until media, then media until either side stops it.
pub(super) async fn run(
    id: LinkId,
    mut ring: MemoryRing,
    mut commands: mpsc::UnboundedReceiver<LinkCommand>,
    events: LinkEvents,
) {
    let media = loop {
        tokio::select! {
            signal = ring.incoming.recv() => match signal {
                Some(signal) => {
                    let _ = events.send((id, LinkEvent::Signal(signal)));
                    if signal.is_final() {
                        return;
                    }
                }
                None => {
                    let _ = events.send((id, LinkEvent::Closed));
                    return;
                }
            },
            command = commands.recv() => match command {
                Some(LinkCommand::Signal(signal)) => {
                    let _ = ring.outgoing.send(signal);
                    if signal.is_final() {
                        return;
                    }
                }
                Some(LinkCommand::Connect(media)) => {
                    let _ = ring.outgoing.send(CallSignal::Connect);
                    break media;
                }
                Some(LinkCommand::Media(media)) => break media,
                None => return,
            },
        }
    };
    tokio::select! {
        () = media.stop_token().cancelled() => {}
        _ = ring.incoming.recv() => {}
    }
    drop(ring);
    drop(media);
    let _ = events.send((
        id,
        LinkEvent::MediaEnded {
            failed: false,
            authority_changed: false,
        },
    ));
}
