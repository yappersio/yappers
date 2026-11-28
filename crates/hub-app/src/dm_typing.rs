//! One owned live-DM typing epoch; only memory and monotonic deadlines.
//! No inbox/outbox/receipt/archive/mailbox/source-log writer is called here.
use crate::{HubApp, StateInvalidationScope};
use hub_core::{
    dm_typing::DmTypingUnsigned,
    ids::{AccountId, IrohEndpointId},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{FriendPacketClient, FriendTypingSendOutcome, IrohEndpoint};
use hub_store::{DeviceRouteSelector, LocalIdentity};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    sync::{Notify, broadcast},
    task::JoinHandle,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const SEND_INTERVAL: Duration = Duration::from_secs(3);
const EXPIRES: Duration = Duration::from_secs(6);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmTypingEvent {
    pub account_id: AccountId,
    pub peer_account_id: AccountId,
    pub active: bool,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmTypingSendOutcome {
    Written,
    Coalesced,
    NoLiveConnection,
}
#[derive(Debug, thiserror::Error)]
pub enum DmTypingError {
    #[error("live DM typing owner is closed or replaced")]
    Closed,
    #[error("current accepted contact or device authority is unavailable")]
    Authority,
    #[error("typing owner sequence exhausted")]
    Exhausted,
    #[error(transparent)]
    Network(#[from] hub_net::FriendTypingSendError),
}
struct Seen {
    at: Instant,
    active: bool,
}
struct Received {
    at: Instant,
    active: bool,
    generation: u32,
    endpoint: IrohEndpointId,
    last_on: Option<Instant>,
}
#[derive(Default)]
struct PeerReceived {
    devices: BTreeMap<hub_core::ids::DeviceId, Received>,
}
impl PeerReceived {
    fn visible(&self, now: Instant) -> bool {
        self.devices
            .values()
            .any(|s| s.active && s.at + EXPIRES > now)
    }
    fn active(&self) -> bool {
        self.devices.values().any(|s| s.active)
    }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ExpiryKey {
    Sent(AccountId),
    Received(AccountId, hub_core::ids::DeviceId),
}
struct Owner {
    identity: LocalIdentity,
    generation: u64,
    sent: BTreeMap<AccountId, Seen>,
    received: BTreeMap<AccountId, PeerReceived>,
    expiry: BTreeMap<(Instant, ExpiryKey), ()>,
    events: broadcast::Sender<DmTypingEvent>,
    #[cfg(test)]
    work: usize,
}
#[derive(Default)]
struct State {
    next: u64,
    owner: Option<Owner>,
}
#[derive(Default)]
pub(crate) struct DmTypingRegistry {
    state: Mutex<State>,
    changed: Notify,
}
impl DmTypingRegistry {
    pub(crate) fn epoch(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner
            .as_ref()
            .map_or(0, |o| o.generation)
    }
    fn current(&self, epoch: u64, identity: LocalIdentity) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner
            .as_ref()
            .is_some_and(|o| o.generation == epoch && o.identity == identity)
    }
    fn emit(owner: &Owner, peer: AccountId, active: bool) {
        let _ = owner.events.send(DmTypingEvent {
            account_id: owner.identity.account_id(),
            peer_account_id: peer,
            active,
            generation: owner.generation,
        });
    }
    fn clear(owner: &mut Owner) {
        for (peer, state) in &owner.received {
            if state.active() {
                Self::emit(owner, *peer, false);
            }
        }
        owner.received.clear();
        owner.sent.clear();
        owner.expiry.clear();
    }
    pub(crate) fn cancel(&self, epoch: u64) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.owner.as_ref().is_some_and(|o| o.generation == epoch)
            && let Some(mut o) = state.owner.take()
        {
            Self::clear(&mut o);
        }
        self.changed.notify_one();
    }
    /// Drops the typing state of each peer this owner tracks that is no
    /// longer an accepted contact in the current view, all of it when there is
    /// none. Everyone else's indicator stays; only tracked peers are checked.
    fn clear_ended(&self, epoch: u64, app: &HubApp) {
        let (account, peers) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(owner) = state.owner.as_ref().filter(|o| o.generation == epoch) else {
                return;
            };
            let peers = owner
                .received
                .keys()
                .chain(owner.sent.keys())
                .copied()
                .collect::<std::collections::BTreeSet<_>>();
            (owner.identity.account_id(), peers)
        };
        if peers.is_empty() {
            return;
        }
        let view = app
            .store()
            .account_views()
            .current_view(account)
            .ok()
            .flatten();
        let accepted = |peer: &AccountId| {
            view.as_ref().is_some_and(|view| {
                view.contact(*peer)
                    .is_some_and(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            })
        };
        let ended = peers
            .into_iter()
            .filter(|peer| !accepted(peer))
            .collect::<Vec<_>>();
        if ended.is_empty() {
            return;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(owner) = state.owner.as_mut().filter(|o| o.generation == epoch) {
            for peer in ended {
                Self::clear_peer(owner, peer);
            }
        }
        self.changed.notify_one();
    }
    fn clear_peer(owner: &mut Owner, peer: AccountId) {
        if let Some(received) = owner.received.remove(&peer) {
            for (device, slot) in &received.devices {
                owner
                    .expiry
                    .remove(&(slot.at + EXPIRES, ExpiryKey::Received(peer, *device)));
            }
            if received.active() {
                Self::emit(owner, peer, false);
            }
        }
        if let Some(sent) = owner.sent.remove(&peer) {
            owner
                .expiry
                .remove(&(sent.at + SEND_INTERVAL, ExpiryKey::Sent(peer)));
        }
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Typing admission binds the authenticated device generation and endpoint to the current roster and runtime epoch."
    )]
    fn receive(
        &self,
        epoch: u64,
        identity: LocalIdentity,
        peer: AccountId,
        device: hub_core::ids::DeviceId,
        generation: u32,
        endpoint: IrohEndpointId,
        active: bool,
        at: Instant,
        roster: &[(hub_core::ids::DeviceId, u32, IrohEndpointId)],
    ) -> Result<(), DmTypingError> {
        let now = Instant::now();
        if now.saturating_duration_since(at) >= Duration::from_secs(2) {
            return Err(DmTypingError::Closed);
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = state
            .owner
            .as_mut()
            .filter(|o| o.generation == epoch && o.identity == identity)
            .ok_or(DmTypingError::Closed)?;
        let peer_state = owner.received.entry(peer).or_default();
        #[cfg(test)]
        {
            owner.work += peer_state.devices.len() * 3 + 1;
        }
        let before = peer_state.visible(now);
        // Only this peer's protocol-bounded current device roster is visited.
        let stale = peer_state
            .devices
            .iter()
            .filter(|(d, s)| !roster.contains(&(**d, s.generation, s.endpoint)))
            .map(|(d, _)| *d)
            .collect::<Vec<_>>();
        for d in stale {
            if let Some(old) = peer_state.devices.remove(&d) {
                owner
                    .expiry
                    .remove(&(old.at + EXPIRES, ExpiryKey::Received(peer, d)));
            }
        }
        let ignored = peer_state.devices.get(&device).is_some_and(|old| {
            old.at >= at
                || active
                    && old
                        .last_on
                        .is_some_and(|on| at.saturating_duration_since(on) < SEND_INTERVAL)
                || !active && !old.active
        });
        if !ignored {
            let old = peer_state.devices.remove(&device);
            if let Some(old) = &old {
                owner
                    .expiry
                    .remove(&(old.at + EXPIRES, ExpiryKey::Received(peer, device)));
            }
            let last_on = if active {
                Some(at)
            } else {
                old.and_then(|s| s.last_on)
            };
            peer_state.devices.insert(
                device,
                Received {
                    at,
                    active,
                    generation,
                    endpoint,
                    last_on,
                },
            );
            owner
                .expiry
                .insert((at + EXPIRES, ExpiryKey::Received(peer, device)), ());
        }
        let after = peer_state.visible(now);
        if before != after {
            Self::emit(owner, peer, after);
        }
        self.changed.notify_one();
        Ok(())
    }
    fn reserve_send(
        &self,
        epoch: u64,
        identity: LocalIdentity,
        peer: AccountId,
        active: bool,
        at: Instant,
    ) -> Result<bool, DmTypingError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = state
            .owner
            .as_mut()
            .filter(|o| o.generation == epoch && o.identity == identity)
            .ok_or(DmTypingError::Closed)?;
        #[cfg(test)]
        {
            owner.work += 1;
        }
        if owner.sent.get(&peer).is_some_and(|old| {
            at.saturating_duration_since(old.at) < SEND_INTERVAL && (old.active == active || active)
        }) {
            return Ok(false);
        }
        if let Some(old) = owner.sent.remove(&peer) {
            owner
                .expiry
                .remove(&(old.at + SEND_INTERVAL, ExpiryKey::Sent(peer)));
        }
        owner.sent.insert(peer, Seen { at, active });
        owner
            .expiry
            .insert((at + SEND_INTERVAL, ExpiryKey::Sent(peer)), ());
        self.changed.notify_one();
        Ok(true)
    }
    fn release_unsent(&self, epoch: u64, peer: AccountId, at: Instant) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(owner) = state.owner.as_mut().filter(|o| o.generation == epoch)
            && owner.sent.get(&peer).is_some_and(|s| s.at == at)
        {
            owner.sent.remove(&peer);
            owner
                .expiry
                .remove(&(at + SEND_INTERVAL, ExpiryKey::Sent(peer)));
        }
    }
    /// At most64 ordered due entries, no scan of other peers or future timers.
    fn tick(&self, epoch: u64) -> Option<(Option<Instant>, bool)> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = state.owner.as_mut().filter(|o| o.generation == epoch)?;
        let now = Instant::now();
        for _ in 0..64 {
            let Some((&(at, key), _)) = owner.expiry.first_key_value() else {
                break;
            };
            if at > now {
                break;
            }
            owner.expiry.remove(&(at, key));
            #[cfg(test)]
            {
                owner.work += 1;
            }
            match key {
                ExpiryKey::Sent(peer) => {
                    owner.sent.remove(&peer);
                }
                ExpiryKey::Received(peer, device) => {
                    let mut emit = false;
                    let mut empty = false;
                    if let Some(state) = owner.received.get_mut(&peer) {
                        let before = state.active();
                        state.devices.remove(&device);
                        emit = before && !state.active();
                        empty = state.devices.is_empty();
                        #[cfg(test)]
                        {
                            owner.work += state.devices.len() + 1;
                        }
                    }
                    if empty {
                        owner.received.remove(&peer);
                    }
                    if emit {
                        Self::emit(owner, peer, false);
                    }
                }
            }
        }
        let next = owner.expiry.first_key_value().map(|((at, _), _)| *at);
        Some((next, next.is_some_and(|at| at <= now)))
    }
}
struct SenderContext {
    app: Weak<HubApp>,
    device: Weak<DeviceKeyBundle>,
    identity: LocalIdentity,
    epoch: u64,
    endpoint: IrohEndpoint,
    cancel: CancellationToken,
}
/// Opaque lease of the current network owner; it exposes no credentials or endpoint.
#[derive(Clone)]
pub struct DmTypingSender(Weak<SenderContext>);
impl DmTypingSender {
    pub async fn send(
        &self,
        peer: AccountId,
        active: bool,
    ) -> Result<DmTypingSendOutcome, DmTypingError> {
        let context = self.0.upgrade().ok_or(DmTypingError::Closed)?;
        let app = context.app.upgrade().ok_or(DmTypingError::Closed)?;
        let device = context.device.upgrade().ok_or(DmTypingError::Closed)?;
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>Err(DmTypingError::Closed),
            result=send(&app,context.epoch,&device,context.identity,&context.endpoint,peer,active)=>result,
        }
    }
}
impl DmTypingSender {
    /// Note 33, S7: sends one mini app realtime frame of `instance` to the
    /// friend's current devices that hold a live connection. The instance must
    /// be joined on this device ([`HubApp::join_webxdc_realtime`]) and the
    /// frame must fit this device's own bucket; a frame over it is dropped.
    pub async fn send_app_realtime(
        &self,
        instance: hub_core::webxdc::WebxdcInstanceId,
        payload: Vec<u8>,
    ) -> Result<crate::WebxdcRealtimeSendOutcome, crate::WebxdcRealtimeError> {
        let context = self.0.upgrade().ok_or(DmTypingError::Closed)?;
        let app = context.app.upgrade().ok_or(DmTypingError::Closed)?;
        let device = context.device.upgrade().ok_or(DmTypingError::Closed)?;
        tokio::select! {
            biased;
            _ = context.cancel.cancelled() => Err(DmTypingError::Closed.into()),
            result = send_app_realtime(
                &app,
                context.epoch,
                &device,
                context.identity,
                &context.endpoint,
                instance,
                payload,
            ) => result,
        }
    }
}
pub(crate) struct DmTypingRuntime {
    sender: Arc<SenderContext>,
    registry: Arc<DmTypingRegistry>,
    epoch: u64,
    cancel: CancellationToken,
    join: Option<JoinHandle<()>>,
}
impl DmTypingRuntime {
    pub(crate) fn spawn(
        app: &Arc<HubApp>,
        identity: LocalIdentity,
        device: &Arc<DeviceKeyBundle>,
        endpoint: IrohEndpoint,
    ) -> Result<Self, DmTypingError> {
        let registry = Arc::clone(&app.dm_typing);
        let epoch = {
            let mut state = registry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.next = state.next.checked_add(1).ok_or(DmTypingError::Exhausted)?;
            if let Some(mut old) = state.owner.take() {
                DmTypingRegistry::clear(&mut old);
            }
            let (events, _) = broadcast::channel(128);
            let epoch = state.next;
            state.owner = Some(Owner {
                identity,
                generation: epoch,
                sent: BTreeMap::new(),
                received: BTreeMap::new(),
                expiry: BTreeMap::new(),
                #[cfg(test)]
                work: 0,
                events,
            });
            epoch
        };
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        let weak = Arc::downgrade(&registry);
        let views = Arc::downgrade(app);
        let mut events = app.subscribe_state_invalidations();
        let join = tokio::spawn(async move {
            loop {
                let Some(registry) = Weak::upgrade(&weak) else {
                    break;
                };
                let Some((deadline, more)) = registry.tick(epoch) else {
                    break;
                };
                if more {
                    tokio::task::yield_now().await;
                    continue;
                }
                let wait = async {
                    match deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    biased;
                    _=stopped.cancelled()=>break,
                    _=registry.changed.notified()=>{},
                    _=wait=>{},
                    notice=events.recv()=>{
                        // A relationship change may end typing with the peers
                        // it touched; a missed notice may have been one.
                        let recheck=match notice {
                            Ok(n)=>n.account_id==identity.account_id()&&n.scopes.as_slice().iter().any(|s|matches!(s,StateInvalidationScope::AccountProjection|StateInvalidationScope::NetworkRoutes)),
                            Err(broadcast::error::RecvError::Lagged(_))=>true,
                            Err(broadcast::error::RecvError::Closed)=>break,
                        };
                        if recheck && let Some(app)=views.upgrade() {
                            registry.clear_ended(epoch,&app);
                        }
                    }
                }
            }
            if let Some(registry) = Weak::upgrade(&weak) {
                registry.cancel(epoch);
            }
        });
        let sender = Arc::new(SenderContext {
            app: Arc::downgrade(app),
            device: Arc::downgrade(device),
            identity,
            epoch,
            endpoint,
            cancel: cancel.clone(),
        });
        Ok(Self {
            sender,
            registry,
            epoch,
            cancel,
            join: Some(join),
        })
    }
    pub(crate) fn sender(&self) -> DmTypingSender {
        DmTypingSender(Arc::downgrade(&self.sender))
    }
    pub(crate) fn cancel(&self) {
        self.registry.cancel(self.epoch);
        self.cancel.cancel();
    }
    pub(crate) async fn shutdown(mut self) {
        self.cancel();
        if let Some(join) = self.join.take() {
            let _ = join.await;
        }
    }
}
impl Drop for DmTypingRuntime {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LocalTypingBinding {
    device: hub_core::ids::DeviceId,
    generation: u32,
    signing: hub_core::wire::Ed25519PublicKey,
    encryption: hub_core::wire::X25519PublicKey,
}
impl LocalTypingBinding {
    pub(crate) fn from_device(device: &DeviceKeyBundle) -> Self {
        Self {
            device: device.device_id(),
            generation: device.generation(),
            signing: device.signing_key().public_key(),
            encryption: device.encryption_key().public_key(),
        }
    }
}
/// Who a live-only notice says sent it, to whom: checked against the connection
/// it came on by [`HubApp::check_live_sender`].
#[derive(Clone, Copy)]
pub(crate) struct LiveSender {
    pub(crate) to_account: AccountId,
    pub(crate) from_account: AccountId,
    pub(crate) from_device: hub_core::ids::DeviceId,
    pub(crate) device_generation: u32,
}

/// The local live-only owner that admitted a notice. Typing and mini app
/// realtime share the typing epoch; an opt-in poke has its own.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveOwner {
    Typing,
    Poke,
}

/// A sender's current devices: id, generation and stable endpoint.
pub(crate) type LiveRoster = Vec<(hub_core::ids::DeviceId, u32, IrohEndpointId)>;

/// MEDIUM-2: a typing notice's contact check. Typing is best effort and its
/// authority work runs in the typing CPU lane, so it reads the
/// stored current account view only -- or, with none, the last published
/// view's contact while neither the account's evidence nor the pair's has
/// changed since (MEDIUM-4): anything else is no contact at once, never a
/// wait for the view's rebuild or a rebuild run here.
pub(crate) fn require_typing_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), DmTypingError> {
    crate::with_stored_account_view(|| {
        crate::friend_packet_authoring::require_accepted_contact(app, local_account, peer_account)
    })
    .map_err(|_| DmTypingError::Authority)
}
pub(crate) fn validate_local(
    app: &HubApp,
    epoch: u64,
    device: LocalTypingBinding,
    identity: LocalIdentity,
) -> Result<(), DmTypingError> {
    if !app.dm_typing.current(epoch, identity) {
        return Err(DmTypingError::Closed);
    }
    validate_local_authority(app, device, identity)
}

/// The manifest, frontier and device checks of a live-only owner, without
/// which owner (typing, poke, realtime) admitted the notice.
pub(crate) fn validate_local_authority(
    app: &HubApp,
    device: LocalTypingBinding,
    identity: LocalIdentity,
) -> Result<(), DmTypingError> {
    if app
        .store()
        .local_identity()
        .map_err(|_| DmTypingError::Authority)?
        != Some(identity)
    {
        return Err(DmTypingError::Closed);
    }
    let authority = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| DmTypingError::Authority)?;
    // Same trusted manifest/frontier/key checks as validate_local_device, using
    // only public selectors so a read-only CPU job retains no private credentials.
    let manifest = authority.manifest();
    let trusted = app
        .store()
        .manifests()
        .get_trusted(identity.account_id(), manifest.manifest_id)
        .map_err(|_| DmTypingError::Authority)?;
    let frontier = app
        .store()
        .governance()
        .frontier(identity.account_id())
        .map_err(|_| DmTypingError::Authority)?;
    if trusted.as_ref() != Some(manifest)
        || frontier != manifest.id_body.governance_heads.as_slice()
    {
        return Err(DmTypingError::Authority);
    }
    if !authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|d| {
            d.device_id == device.device
                && d.device_generation == device.generation
                && d.iroh_endpoint_id == identity.iroh_endpoint_id()
                && d.signing_public_key == device.signing
                && d.encryption_public_key == device.encryption
        })
    {
        return Err(DmTypingError::Authority);
    }
    Ok(())
}
impl HubApp {
    #[cfg(all(test, windows))]
    pub(crate) fn dm_typing_received_slots_for_test(
        &self,
    ) -> Vec<(AccountId, hub_core::ids::DeviceId, u32, Instant, bool)> {
        let state = self
            .dm_typing
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.owner.as_ref().map_or(Vec::new(), |o| {
            o.received
                .iter()
                .flat_map(|(p, state)| {
                    state
                        .devices
                        .iter()
                        .map(move |(d, s)| (*p, *d, s.generation, s.at, s.active))
                })
                .collect()
        })
    }
    pub fn dm_typing_generation(&self, account: AccountId) -> Option<u64> {
        let state = self
            .dm_typing
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .owner
            .as_ref()
            .filter(|o| o.identity.account_id() == account)
            .map(|o| o.generation)
    }
    pub fn subscribe_dm_typing(
        &self,
        account: AccountId,
    ) -> Result<broadcast::Receiver<DmTypingEvent>, DmTypingError> {
        let identity = self
            .store()
            .local_identity()
            .map_err(|_| DmTypingError::Closed)?
            .ok_or(DmTypingError::Closed)?;
        if identity.account_id() != account {
            return Err(DmTypingError::Closed);
        }
        let state = self
            .dm_typing
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(state
            .owner
            .as_ref()
            .filter(|o| o.identity == identity)
            .ok_or(DmTypingError::Closed)?
            .events
            .subscribe())
    }
    pub fn dm_typing_active(&self, account: AccountId, peer: AccountId) -> bool {
        let Ok(Some(identity)) = self.store().local_identity() else {
            return false;
        };
        if identity.account_id() != account {
            return false;
        }
        if require_typing_contact(self, account, peer).is_err() {
            return false;
        }
        let state = self
            .dm_typing
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .owner
            .as_ref()
            .filter(|o| o.identity == identity)
            .is_some_and(|o| {
                o.received
                    .get(&peer)
                    .is_some_and(|state| state.visible(Instant::now()))
            })
    }
    pub(crate) fn receive_dm_typing(
        &self,
        epoch: u64,
        device: LocalTypingBinding,
        endpoint: IrohEndpointId,
        notice: &hub_core::dm_typing::DmTypingNotice,
        at: Instant,
    ) -> Result<(), DmTypingError> {
        let body = &notice.unsigned;
        let (identity, roster) = self.check_live_sender(
            epoch,
            device,
            endpoint,
            LiveSender {
                to_account: body.to_account,
                from_account: body.from_account,
                from_device: body.from_device,
                device_generation: body.device_generation,
            },
            LiveOwner::Typing,
        )?;
        self.dm_typing.receive(
            epoch,
            identity,
            body.from_account,
            body.from_device,
            body.device_generation,
            endpoint,
            body.active,
            at,
            &roster,
        )
    }

    /// The checks every live-only notice on a friend-packet connection runs,
    /// typing and (note 33, S7) mini app realtime alike: the notice names this
    /// device's account, the typing owner is current, the sender is an accepted
    /// contact, and its device is current in its account's manifest on exactly
    /// the connection's `endpoint`. Answers this device's identity and the
    /// sender's current device roster.
    pub(crate) fn check_live_sender(
        &self,
        epoch: u64,
        device: LocalTypingBinding,
        endpoint: IrohEndpointId,
        sender: LiveSender,
        owner: LiveOwner,
    ) -> Result<(LocalIdentity, LiveRoster), DmTypingError> {
        #[cfg(test)]
        self.live_sender_checks
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let identity = self
            .store()
            .local_identity()
            .map_err(|_| DmTypingError::Authority)?
            .ok_or(DmTypingError::Closed)?;
        if sender.to_account != identity.account_id() {
            return Err(DmTypingError::Authority);
        }
        let validate = || -> Result<(), DmTypingError> {
            match owner {
                LiveOwner::Typing => validate_local(self, epoch, device, identity),
                LiveOwner::Poke => {
                    if !self.dm_poke.current(epoch, identity) {
                        return Err(DmTypingError::Closed);
                    }
                    validate_local_authority(self, device, identity)
                }
            }
        };
        validate()?;
        require_typing_contact(self, identity.account_id(), sender.from_account)?;
        let authority = self
            .store()
            .peer_destinations()
            .prepare_current_device(
                identity.account_id(),
                sender.from_account,
                DeviceRouteSelector {
                    account_id: sender.from_account,
                    device_id: sender.from_device,
                    device_generation: sender.device_generation,
                },
            )
            .map_err(|_| DmTypingError::Authority)?;
        if authority.stable_endpoint() != endpoint {
            return Err(DmTypingError::Authority);
        }
        let _entry = authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|d| {
                d.device_id == sender.from_device && d.device_generation == sender.device_generation
            })
            .ok_or(DmTypingError::Authority)?;
        self.store()
            .peer_destinations()
            .revalidate(&authority)
            .map_err(|_| DmTypingError::Authority)?;
        validate()?;
        require_typing_contact(self, identity.account_id(), sender.from_account)?;
        let roster = authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .map(|d| (d.device_id, d.device_generation, d.iroh_endpoint_id))
            .collect::<Vec<_>>();
        Ok((identity, roster))
    }

    #[cfg(test)]
    pub(crate) fn live_sender_checks_for_test(&self) -> usize {
        self.live_sender_checks
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

pub(crate) async fn send(
    app: &Arc<HubApp>,
    epoch: u64,
    device: &Arc<DeviceKeyBundle>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    peer: AccountId,
    active: bool,
) -> Result<DmTypingSendOutcome, DmTypingError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let admission = app
        .typing_cpu_lane
        .admit(deadline)
        .await
        .map_err(|_| DmTypingError::Closed)?;
    let app_job = Arc::clone(app);
    let binding = LocalTypingBinding::from_device(device);
    // Only public selectors enter the CPU job; cancellation cannot retain
    // credentials or an endpoint in detached authority work.
    let prepared = admission
        .run_until(deadline, move || {
            if std::time::Instant::now() >= deadline {
                return Err(DmTypingError::Closed);
            }
            validate_local(&app_job, epoch, binding, identity)?;
            require_typing_contact(&app_job, identity.account_id(), peer)?;
            // A typing notice never dials or learns a route. Delivery routing's
            // failover resolver writes recency metadata even without a connection;
            // freeze the current authenticated stable endpoints read-only: the card's
            // signer first, then every other current device (D1-07), so a notice
            // reaches whichever of them ordinary delivery holds a live link to.
            let destinations = current_typing_destinations(&app_job, identity, peer)?;
            validate_local(&app_job, epoch, binding, identity)?;
            require_typing_contact(&app_job, identity.account_id(), peer)?;
            let at = Instant::now();
            if std::time::Instant::now() >= deadline {
                return Err(DmTypingError::Closed);
            }
            if !app_job
                .dm_typing
                .reserve_send(epoch, identity, peer, active, at)?
            {
                return Ok(None);
            }
            Ok(Some((destinations, at)))
        })
        .await
        .map_err(|_| DmTypingError::Closed)??;
    let Some((destinations, at)) = prepared else {
        return Ok(DmTypingSendOutcome::Coalesced);
    };
    if !app.dm_typing.current(epoch, identity) {
        return Err(DmTypingError::Closed);
    }
    let client =
        FriendPacketClient::new().with_connection_pool(app.friend_packet_connections.clone());
    let body = DmTypingUnsigned {
        version: WireVersion::new(),
        from_account: identity.account_id(),
        to_account: peer,
        from_device: device.device_id(),
        device_generation: device.generation(),
        sequence: 0,
        active,
        ext: Default::default(),
    };
    // Each current device with a live pooled connection gets the notice; one
    // without is skipped, never dialed.
    let mut written = false;
    let mut failure = None;
    for destination in destinations {
        match client
            .send_typing_on_live_connection(endpoint, destination, device, body.clone())
            .await
        {
            Ok(FriendTypingSendOutcome::Written) => written = true,
            Ok(FriendTypingSendOutcome::NoLiveConnection) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
        if !app.dm_typing.current(epoch, identity) {
            return Err(DmTypingError::Closed);
        }
    }
    if written {
        return Ok(DmTypingSendOutcome::Written);
    }
    if let Some(error) = failure {
        return Err(error.into());
    }
    app.dm_typing.release_unsent(epoch, peer, at);
    Ok(DmTypingSendOutcome::NoLiveConnection)
}

/// Note 33, S7: one realtime frame to `instance`'s peer, on live connections
/// only. The registry's own bucket judges it first, so an app over budget
/// costs no authority work.
async fn send_app_realtime(
    app: &Arc<HubApp>,
    epoch: u64,
    device: &Arc<DeviceKeyBundle>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    instance: hub_core::webxdc::WebxdcInstanceId,
    payload: Vec<u8>,
) -> Result<crate::WebxdcRealtimeSendOutcome, crate::WebxdcRealtimeError> {
    let peer = app
        .webxdc_realtime
        .take_send(identity.account_id(), instance, payload.len())?;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let admission = app
        .typing_cpu_lane
        .admit(deadline)
        .await
        .map_err(|_| DmTypingError::Closed)?;
    let app_job = Arc::clone(app);
    let binding = LocalTypingBinding::from_device(device);
    let destinations = admission
        .run_until(deadline, move || {
            if std::time::Instant::now() >= deadline {
                return Err(DmTypingError::Closed);
            }
            validate_local(&app_job, epoch, binding, identity)?;
            require_typing_contact(&app_job, identity.account_id(), peer)?;
            current_typing_destinations(&app_job, identity, peer)
        })
        .await
        .map_err(|_| DmTypingError::Closed)??;
    let payload = hub_core::bounded::BoundedBytes::new(payload)
        .map_err(|_| crate::WebxdcRealtimeError::TooLarge)?;
    let body = hub_core::webxdc_realtime::DmAppRealtimeUnsigned {
        version: WireVersion::new(),
        from_account: identity.account_id(),
        to_account: peer,
        from_device: device.device_id(),
        device_generation: device.generation(),
        instance,
        sequence: 0,
        payload,
        ext: Default::default(),
    };
    let client =
        FriendPacketClient::new().with_connection_pool(app.friend_packet_connections.clone());
    let mut written = false;
    for destination in destinations {
        // A device without a live connection, or a failed write, loses this
        // frame only: realtime is never retried or queued.
        if let Ok(FriendTypingSendOutcome::Written) = client
            .send_app_realtime_on_live_connection(endpoint, destination, device, body.clone())
            .await
        {
            written = true;
        }
        if !app.dm_typing.current(epoch, identity) {
            return Err(DmTypingError::Closed.into());
        }
    }
    Ok(if written {
        crate::WebxdcRealtimeSendOutcome::Written
    } else {
        crate::WebxdcRealtimeSendOutcome::NoLiveConnection
    })
}

/// The stable endpoints of `peer`'s current devices a typing notice may go to, each frozen
/// and revalidated read-only against current peer authority: the current card's signer
/// first, then the manifest's other active devices. Another device whose authority does not
/// prepare is left out; the signer's is [`DmTypingError::Authority`].
pub(crate) fn current_typing_destinations(
    app: &HubApp,
    identity: LocalIdentity,
    peer: AccountId,
) -> Result<Vec<iroh::EndpointId>, DmTypingError> {
    let destinations_store = app.store().peer_destinations();
    let first = destinations_store
        .prepare_current(identity.account_id(), peer, None)
        .map_err(|_| DmTypingError::Authority)?;
    destinations_store
        .revalidate(&first)
        .map_err(|_| DmTypingError::Authority)?;
    let mut stable = vec![first.stable_endpoint()];
    for entry in first.manifest().id_body.active_devices.as_slice() {
        if stable.contains(&entry.iroh_endpoint_id) {
            continue;
        }
        let selector = DeviceRouteSelector {
            account_id: peer,
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        let Ok(authority) =
            destinations_store.prepare_current_device(identity.account_id(), peer, selector)
        else {
            continue;
        };
        if destinations_store.revalidate(&authority).is_ok() {
            stable.push(authority.stable_endpoint());
        }
    }
    stable
        .into_iter()
        .map(|endpoint| {
            iroh::EndpointId::from_bytes(endpoint.as_bytes()).map_err(|_| DmTypingError::Authority)
        })
        .collect()
}

#[cfg(test)]
mod bounded_work_tests {
    use super::*;
    #[tokio::test]
    async fn a_full_typing_lane_leaves_the_account_document_lane_free() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let app = &fixture.app;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let running = app.typing_cpu_lane.admit(deadline).await.unwrap();
        let lane = Arc::clone(&app.typing_cpu_lane);
        let queued = tokio::spawn(async move { lane.admit(deadline).await.is_ok() });
        while app.typing_cpu_lane.available_queued_for_test() != 0 {
            tokio::task::yield_now().await;
        }
        assert!(matches!(
            app.typing_cpu_lane.admit(deadline).await,
            Err(crate::sync::cpu_lane::CpuLaneError::Full)
        ));
        assert_eq!(app.document_cpu_lane.available_running_for_test(), 2);
        let first = app.document_cpu_lane.admit(deadline).await.unwrap();
        let second = app.document_cpu_lane.admit(deadline).await.unwrap();
        drop((first, second, running));
        assert!(queued.await.unwrap());
    }
    #[tokio::test(start_paused = true)]
    async fn multi_peer_notice_and_ordered_expiry_visit_only_one_peer_and64_due_entries() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let registry = DmTypingRegistry::default();
        let (events, _) = broadcast::channel(128);
        registry.state.lock().unwrap().owner = Some(Owner {
            identity,
            generation: 1,
            sent: BTreeMap::new(),
            received: BTreeMap::new(),
            expiry: BTreeMap::new(),
            events,
            work: 0,
        });
        let device = fixture.peer.device(0);
        let endpoint = fixture.peer.endpoint_id(0);
        let roster = [(device.device_id(), device.generation(), endpoint)];
        let peer_at = Instant::now();
        let peer = |n: u64| {
            let mut bytes = [17u8; 32];
            bytes[..8].copy_from_slice(&n.to_be_bytes());
            AccountId::from_bytes(bytes)
        };
        for n in 1..=1024 {
            registry
                .receive(
                    1,
                    identity,
                    peer(n),
                    device.device_id(),
                    device.generation(),
                    endpoint,
                    true,
                    peer_at,
                    &roster,
                )
                .unwrap();
            registry
                .reserve_send(1, identity, peer(n), true, peer_at)
                .unwrap();
        }
        {
            let mut state = registry.state.lock().unwrap();
            let owner = state.owner.as_mut().unwrap();
            assert_eq!(owner.received.len(), 1024);
            assert_eq!(owner.expiry.len(), 2048);
            owner.work = 0;
        }
        // Updating one peer cannot scan the other1,023 peers/sender entries.
        tokio::time::advance(Duration::from_millis(1)).await;
        registry
            .receive(
                1,
                identity,
                peer(512),
                device.device_id(),
                device.generation(),
                endpoint,
                false,
                Instant::now(),
                &roster,
            )
            .unwrap();
        registry
            .reserve_send(1, identity, peer(512), false, Instant::now())
            .unwrap();
        {
            let state = registry.state.lock().unwrap();
            let owner = state.owner.as_ref().unwrap();
            assert!(
                owner.work <= 8,
                "only the addressed bounded device roster and sender row are visited"
            );
            assert_eq!(
                owner.expiry.len(),
                2048,
                "timer replacement cannot accumulate stale heap entries"
            );
        }
        tokio::time::advance(Duration::from_secs(3)).await;
        {
            let mut state = registry.state.lock().unwrap();
            state.owner.as_mut().unwrap().work = 0;
        }
        let (_, more) = registry.tick(1).unwrap();
        assert!(more);
        {
            let state = registry.state.lock().unwrap();
            let owner = state.owner.as_ref().unwrap();
            assert_eq!(owner.work, 64);
            assert_eq!(owner.sent.len(), 960, "exactly one bounded due batch");
            assert_eq!(
                owner.received.len(),
                1024,
                "future receiver timers were not scanned or expired"
            );
        }
        while registry.tick(1).unwrap().1 {}
        tokio::time::advance(Duration::from_secs(3)).await;
        {
            let mut state = registry.state.lock().unwrap();
            state.owner.as_mut().unwrap().work = 0;
        }
        let (_, more) = registry.tick(1).unwrap();
        assert!(more);
        {
            let state = registry.state.lock().unwrap();
            let owner = state.owner.as_ref().unwrap();
            assert!(owner.work <= 128);
            assert_eq!(owner.received.len(), 960);
        }
        while registry.tick(1).unwrap().1 {}
        let state = registry.state.lock().unwrap();
        let owner = state.owner.as_ref().unwrap();
        assert!(owner.received.is_empty());
        assert!(owner.sent.is_empty());
        assert!(owner.expiry.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_relationship_change_clears_only_peers_no_longer_accepted() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let account = identity.account_id();
        fixture.app.rebuild_account_view(account).unwrap();
        let friend = fixture.peer.account_id();
        let stranger = AccountId::from_bytes([0x33; 32]);
        assert!(
            crate::friend_packet_authoring::require_accepted_contact(&fixture.app, account, friend)
                .is_ok()
        );
        let registry = DmTypingRegistry::default();
        let (events, mut seen) = broadcast::channel(16);
        registry.state.lock().unwrap().owner = Some(Owner {
            identity,
            generation: 1,
            sent: BTreeMap::new(),
            received: BTreeMap::new(),
            expiry: BTreeMap::new(),
            events,
            work: 0,
        });
        let device = fixture.peer.device(0);
        let endpoint = fixture.peer.endpoint_id(0);
        let roster = [(device.device_id(), device.generation(), endpoint)];
        for peer in [friend, stranger] {
            registry
                .receive(
                    1,
                    identity,
                    peer,
                    device.device_id(),
                    device.generation(),
                    endpoint,
                    true,
                    Instant::now(),
                    &roster,
                )
                .unwrap();
            assert!(
                registry
                    .reserve_send(1, identity, peer, true, Instant::now())
                    .unwrap()
            );
            assert!(seen.try_recv().unwrap().active);
        }

        registry.clear_ended(1, &fixture.app);
        let ended = seen.try_recv().unwrap();
        assert_eq!((ended.peer_account_id, ended.active), (stranger, false));
        assert!(seen.try_recv().is_err(), "the friend's indicator stays");
        let state = registry.state.lock().unwrap();
        let owner = state.owner.as_ref().unwrap();
        assert_eq!(owner.received.keys().copied().collect::<Vec<_>>(), [friend]);
        assert_eq!(owner.sent.keys().copied().collect::<Vec<_>>(), [friend]);
        assert_eq!(owner.expiry.len(), 2, "only the friend's two timers remain");
    }
}
