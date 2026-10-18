//! An in-memory network for DM call tests: devices of accounts, each an
//! application instance, that ring each other without a handshake. A ring
//! is a pair of signal channels; closing a side is dropping it, and media
//! runs until either side stops it.

use std::sync::{Arc, Mutex, Weak};

use hub_core::ids::{AccountId, AudioSessionId, DeviceId};
use hub_net::live_audio::CallSignal;
use tokio::sync::mpsc;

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
}

struct MemoryDevice {
    account_id: AccountId,
    device_id: DeviceId,
    app: Weak<HubApp>,
    online: bool,
    /// The device runs a build without the call protocol (D7).
    lacks_call_protocol: bool,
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
            lacks_call_protocol: false,
        });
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

    /// Makes `device_id` refuse the call protocol, as a build without it
    /// does in the handshake (D7).
    pub(crate) fn lack_call_protocol(&self, device_id: DeviceId) {
        for device in self.devices().iter_mut() {
            if device.device_id == device_id {
                device.lacks_call_protocol = true;
            }
        }
    }

    fn devices(&self) -> std::sync::MutexGuard<'_, Vec<MemoryDevice>> {
        self.devices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

    /// Every device of `peer_account_id`, online or not.
    pub(super) fn targets(&self, peer_account_id: AccountId) -> Vec<RingTarget> {
        self.network
            .devices()
            .iter()
            .filter(|device| device.account_id == peer_account_id)
            .map(|device| RingTarget::Memory(device.device_id))
            .collect()
    }

    /// Rings `device_id`: its application gets the other side of a fresh
    /// ring, `None` while it is offline.
    pub(super) fn dial(
        &self,
        call_id: AudioSessionId,
        device_id: DeviceId,
    ) -> Result<RingSession, RingDialFailure> {
        let app = {
            let devices = self.network.devices();
            let device = devices
                .iter()
                .find(|device| device.device_id == device_id && device.online)
                .ok_or(RingDialFailure::Unreachable)?;
            if device.lacks_call_protocol {
                return Err(RingDialFailure::PeerLacksProtocol);
            }
            device.app.upgrade().ok_or(RingDialFailure::Unreachable)?
        };
        let (caller, callee) = MemoryRing::pair();
        super::incoming_ring(&app, RingSession::Memory(callee), self.account_id, call_id);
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
