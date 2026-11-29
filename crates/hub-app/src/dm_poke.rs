//! Opt-in, evening-only pokes on a live DM connection.
//!
//! A poke is an ephemeral notice on the same authenticated friend channel as
//! typing: it is never a packet, history row, mailbox item, queued send or
//! retry. The receiver enforces the whole abuse budget in memory before any
//! UI work; nothing here writes to the store.
use crate::{HubApp, StateInvalidationScope};
use hub_core::{
    dm_poke::DmPokeUnsigned,
    ids::{AccountId, DeviceId, IrohEndpointId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{FriendPacketClient, FriendTypingSendOutcome, IrohEndpoint};
use hub_store::LocalIdentity;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    sync::{Notify, broadcast},
    task::JoinHandle,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

/// A sender may poke the same friend once per this interval.
pub(crate) const SEND_COOLDOWN: Duration = Duration::from_secs(30);
/// The most pokes one friend may deliver inside [`FRIEND_WINDOW`].
const FRIEND_WINDOW: Duration = Duration::from_secs(10 * 60);
const FRIEND_WINDOW_MAX: usize = 5;
/// The most pokes all friends together may deliver inside [`GLOBAL_WINDOW`].
const GLOBAL_WINDOW: Duration = Duration::from_secs(60);
const GLOBAL_WINDOW_MAX: usize = 10;
/// Dropped pokes that, inside [`DROP_WINDOW`], auto-mute the friend.
const DROP_WINDOW: Duration = Duration::from_secs(10 * 60);
const DROP_LIMIT: usize = 20;
const AUTO_MUTE: Duration = Duration::from_secs(60 * 60);
/// A poke's signed wall-clock time must be within this of the receiver's.
/// It is deliberately stricter than [`ALLOWED_CLOCK_SKEW_MS`].
pub(crate) const FRESHNESS_MS: u64 = 60_000;
const _: () = assert!(FRESHNESS_MS <= ALLOWED_CLOCK_SKEW_MS);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmPokeEvent {
    pub account_id: AccountId,
    pub peer_account_id: AccountId,
    pub at_ms: u64,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PokeVerdict {
    Accepted,
    Off,
    Muted,
    AutoMuted,
    RateLimited,
    Stale,
    Replay,
}

#[cfg(feature = "swarm-hooks")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmPokeStats {
    pub delivered: u64,
    pub dropped: u64,
    pub auto_muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmPokeSendOutcome {
    Written,
    NoLiveConnection,
    SelfOff,
    PeerDoesNotAccept,
    Cooldown { retry_after_ms: u64 },
}

/// The sender-side conditions for one friend's Poke action, as the current
/// network owner sees them. The receiver's own mute is deliberately unknowable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmPokeState {
    /// The sender's own signed profile accepts pokes.
    pub self_accepts_pokes: bool,
    /// The peer is a current accepted contact.
    pub accepted: bool,
    /// The peer's fetched signed card says it accepts pokes.
    pub peer_accepts_pokes: bool,
    /// A live friend-packet connection to one of its current devices exists.
    pub online: bool,
    /// The sender's own 30-second cooldown remaining.
    pub cooldown_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum DmPokeError {
    #[error("live DM poke owner is closed or replaced")]
    Closed,
    #[error("current accepted contact or device authority is unavailable")]
    Authority,
    #[error("poke owner sequence exhausted")]
    Exhausted,
    #[error(transparent)]
    Typing(#[from] crate::DmTypingError),
    #[error(transparent)]
    Network(#[from] hub_net::FriendTypingSendError),
}

#[derive(Default)]
struct FriendState {
    last_sent: Option<Instant>,
    /// The last accepted `at_ms` ordering stamp of each current device.
    last_accepted_at_ms: BTreeMap<DeviceId, u64>,
    accepted: VecDeque<Instant>,
    dropped: VecDeque<Instant>,
    auto_muted_until: Option<Instant>,
    delivered: u64,
    dropped_total: u64,
}

impl FriendState {
    fn prune(&mut self, now: Instant) {
        while self
            .accepted
            .front()
            .is_some_and(|at| (*at + FRIEND_WINDOW) <= now)
        {
            self.accepted.pop_front();
        }
        while self
            .dropped
            .front()
            .is_some_and(|at| (*at + DROP_WINDOW) <= now)
        {
            self.dropped.pop_front();
        }
        if self.auto_muted_until.is_some_and(|until| until <= now) {
            self.auto_muted_until = None;
        }
    }

    fn drop_one(&mut self, now: Instant) {
        self.dropped_total = self.dropped_total.saturating_add(1);
        while self
            .dropped
            .front()
            .is_some_and(|at| (*at + DROP_WINDOW) <= now)
        {
            self.dropped.pop_front();
        }
        self.dropped.push_back(now);
        if self.dropped.len() > DROP_LIMIT {
            self.auto_muted_until = Some(now + AUTO_MUTE);
            self.dropped.clear();
        }
    }
}

struct Owner {
    identity: LocalIdentity,
    generation: u64,
    /// The local signed profile's current opt-in, refreshed off the profile
    /// projection; the hot path never reads the store for it.
    accepts_pokes: bool,
    friends: BTreeMap<AccountId, FriendState>,
    global_accepted: VecDeque<Instant>,
    events: broadcast::Sender<DmPokeEvent>,
}

#[derive(Default)]
struct State {
    next: u64,
    owner: Option<Owner>,
}

#[derive(Default)]
pub(crate) struct DmPokeRegistry {
    state: Mutex<State>,
    changed: Notify,
}

impl DmPokeRegistry {
    pub(crate) fn epoch(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner
            .as_ref()
            .map_or(0, |o| o.generation)
    }

    pub(crate) fn current(&self, epoch: u64, identity: LocalIdentity) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner
            .as_ref()
            .is_some_and(|o| o.generation == epoch && o.identity == identity)
    }

    /// The cached local opt-in of this owner epoch; false without a current owner.
    pub(crate) fn accepts_pokes(&self, epoch: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner
            .as_ref()
            .is_some_and(|o| o.generation == epoch && o.accepts_pokes)
    }

    /// The current owner's cached opt-in for `account`; false without one.
    fn cached_accepts_pokes(&self, account: AccountId) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner
            .as_ref()
            .is_some_and(|o| o.identity.account_id() == account && o.accepts_pokes)
    }

    fn set_accepts_pokes(&self, account: AccountId, accepts: bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(owner) = state
            .owner
            .as_mut()
            .filter(|o| o.identity.account_id() == account)
        {
            owner.accepts_pokes = accepts;
        }
    }

    fn emit(owner: &Owner, peer: AccountId, at_ms: u64) {
        let _ = owner.events.send(DmPokeEvent {
            account_id: owner.identity.account_id(),
            peer_account_id: peer,
            at_ms,
            generation: owner.generation,
        });
    }

    fn clear(owner: &mut Owner) {
        owner.friends.clear();
        owner.global_accepted.clear();
    }

    pub(crate) fn cancel(&self, epoch: u64) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.owner.as_ref().is_some_and(|o| o.generation == epoch)
            && let Some(mut owner) = state.owner.take()
        {
            Self::clear(&mut owner);
        }
        self.changed.notify_one();
    }

    /// Drops per-friend state and local mute rows of peers no longer accepted.
    fn clear_ended(&self, epoch: u64, app: &HubApp) {
        let (account, peers) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(owner) = state.owner.as_ref().filter(|o| o.generation == epoch) else {
                return;
            };
            (
                owner.identity.account_id(),
                owner.friends.keys().copied().collect::<Vec<_>>(),
            )
        };
        let view = app
            .store()
            .account_views()
            .current_view(account)
            .ok()
            .flatten();
        let Some(view) = view else {
            // A view still rebuilding names no contact change; keep the bounded state.
            return;
        };
        let accepted: BTreeSet<AccountId> = view
            .contacts()
            .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        app.dm_poke_mutes
            .retain(account, |peer| accepted.contains(&peer));
        if peers.is_empty() {
            return;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(owner) = state.owner.as_mut().filter(|o| o.generation == epoch) {
            owner.friends.retain(|peer, _| accepted.contains(peer));
        }
        self.changed.notify_one();
    }

    /// A read-only cheap judgment on a claimed sender before any authority
    /// work or CPU-lane admission. It never creates a row and never moves a
    /// counter; `true` means the expensive checks may run.
    pub(crate) fn precheck(
        &self,
        account: AccountId,
        peer: AccountId,
        muted: bool,
        now: Instant,
    ) -> bool {
        if muted {
            return false;
        }
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(owner) = state
            .owner
            .as_ref()
            .filter(|o| o.identity.account_id() == account)
        else {
            return false;
        };
        if owner
            .global_accepted
            .iter()
            .filter(|at| **at + GLOBAL_WINDOW > now)
            .count()
            >= GLOBAL_WINDOW_MAX
        {
            return false;
        }
        let Some(friend) = owner.friends.get(&peer) else {
            return true;
        };
        if friend.auto_muted_until.is_some_and(|until| until > now) {
            return false;
        }
        friend
            .accepted
            .back()
            .is_none_or(|last| now.saturating_duration_since(*last) >= SEND_COOLDOWN)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "One poke judgment binds the authenticated peer, its signed time, both clocks and the local opt-in and mute."
    )]
    fn receive_from(
        &self,
        epoch: u64,
        identity: LocalIdentity,
        peer: AccountId,
        device: DeviceId,
        at_ms: u64,
        now: Instant,
        now_ms: u64,
        local_accepts: bool,
        muted: bool,
    ) -> Result<PokeVerdict, DmPokeError> {
        if !local_accepts {
            return Ok(PokeVerdict::Off);
        }
        if muted {
            return Ok(PokeVerdict::Muted);
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = state
            .owner
            .as_mut()
            .filter(|o| o.generation == epoch && o.identity == identity)
            .ok_or(DmPokeError::Closed)?;
        let friend = owner.friends.entry(peer).or_default();
        friend.prune(now);
        if friend.auto_muted_until.is_some() {
            return Ok(PokeVerdict::AutoMuted);
        }
        let too_soon = friend
            .accepted
            .back()
            .is_some_and(|last| now.saturating_duration_since(*last) < SEND_COOLDOWN);
        if too_soon || friend.accepted.len() >= FRIEND_WINDOW_MAX {
            friend.drop_one(now);
            return Ok(PokeVerdict::RateLimited);
        }
        while owner
            .global_accepted
            .front()
            .is_some_and(|at| (*at + GLOBAL_WINDOW) <= now)
        {
            owner.global_accepted.pop_front();
        }
        if owner.global_accepted.len() >= GLOBAL_WINDOW_MAX {
            return Ok(PokeVerdict::RateLimited);
        }
        let age = now_ms.abs_diff(at_ms);
        if age > FRESHNESS_MS {
            friend.drop_one(now);
            return Ok(PokeVerdict::Stale);
        }
        if friend
            .last_accepted_at_ms
            .get(&device)
            .is_some_and(|last| at_ms.min(now_ms.saturating_add(5_000)) <= *last)
        {
            friend.drop_one(now);
            return Ok(PokeVerdict::Replay);
        }
        friend
            .last_accepted_at_ms
            .insert(device, at_ms.min(now_ms.saturating_add(5_000)));
        friend.delivered = friend.delivered.saturating_add(1);
        friend.accepted.push_back(now);
        owner.global_accepted.push_back(now);
        Self::emit(owner, peer, at_ms);
        self.changed.notify_one();
        Ok(PokeVerdict::Accepted)
    }

    #[cfg(test)]
    #[expect(
        clippy::too_many_arguments,
        reason = "The test wrapper keeps the pre-device call shape while supplying one fixed device."
    )]
    fn receive(
        &self,
        epoch: u64,
        identity: LocalIdentity,
        peer: AccountId,
        at_ms: u64,
        now: Instant,
        now_ms: u64,
        local_accepts: bool,
        muted: bool,
    ) -> Result<PokeVerdict, DmPokeError> {
        self.receive_from(
            epoch,
            identity,
            peer,
            DeviceId::from_bytes([0xD1; 32]),
            at_ms,
            now,
            now_ms,
            local_accepts,
            muted,
        )
    }

    fn reserve_send(
        &self,
        epoch: u64,
        identity: LocalIdentity,
        peer: AccountId,
        at: Instant,
    ) -> Result<Result<(), Duration>, DmPokeError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = state
            .owner
            .as_mut()
            .filter(|o| o.generation == epoch && o.identity == identity)
            .ok_or(DmPokeError::Closed)?;
        let friend = owner.friends.entry(peer).or_default();
        if let Some(last) = friend.last_sent {
            let elapsed = at.saturating_duration_since(last);
            if elapsed < SEND_COOLDOWN {
                return Ok(Err(SEND_COOLDOWN - elapsed));
            }
        }
        friend.last_sent = Some(at);
        Ok(Ok(()))
    }

    fn cooldown(
        &self,
        epoch: u64,
        identity: LocalIdentity,
        peer: AccountId,
        at: Instant,
    ) -> Result<u64, DmPokeError> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owner = state
            .owner
            .as_ref()
            .filter(|o| o.generation == epoch && o.identity == identity)
            .ok_or(DmPokeError::Closed)?;
        Ok(owner
            .friends
            .get(&peer)
            .and_then(|friend| {
                friend.last_sent.and_then(|last| {
                    let elapsed = at.saturating_duration_since(last);
                    (elapsed < SEND_COOLDOWN).then(|| {
                        u64::try_from((SEND_COOLDOWN - elapsed).as_millis()).unwrap_or(u64::MAX)
                    })
                })
            })
            .unwrap_or(0))
    }

    #[cfg(feature = "swarm-hooks")]
    fn stats(&self, account: AccountId, peer: AccountId) -> DmPokeStats {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(owner) = state
            .owner
            .as_ref()
            .filter(|o| o.identity.account_id() == account)
        else {
            return DmPokeStats::default();
        };
        let friend = owner.friends.get(&peer);
        DmPokeStats {
            delivered: friend.map_or(0, |friend| friend.delivered),
            dropped: friend.map_or(0, |friend| friend.dropped_total),
            auto_muted: friend.is_some_and(|friend| friend.auto_muted_until.is_some()),
        }
    }

    fn release_unsent(&self, epoch: u64, peer: AccountId, at: Instant) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(owner) = state.owner.as_mut().filter(|o| o.generation == epoch)
            && let Some(friend) = owner.friends.get_mut(&peer)
            && friend.last_sent == Some(at)
        {
            friend.last_sent = None;
            if friend.last_accepted_at_ms.is_empty()
                && friend.accepted.is_empty()
                && friend.dropped.is_empty()
                && friend.auto_muted_until.is_none()
            {
                owner.friends.remove(&peer);
            }
        }
    }
}

/// The device-local per-friend mute list for pokes. It is never signed or sent.
#[derive(Default)]
pub(crate) struct DmPokeMutes {
    state: Mutex<BTreeMap<AccountId, BTreeSet<AccountId>>>,
}

impl DmPokeMutes {
    pub(crate) fn is_muted(&self, account: AccountId, peer: AccountId) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&account)
            .is_some_and(|peers| peers.contains(&peer))
    }

    pub(crate) fn set(&self, account: AccountId, peer: AccountId, muted: bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if muted {
            state.entry(account).or_default().insert(peer);
        } else if let Some(peers) = state.get_mut(&account) {
            peers.remove(&peer);
            if peers.is_empty() {
                state.remove(&account);
            }
        }
    }

    pub(crate) fn list(&self, account: AccountId) -> BTreeSet<AccountId> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&account)
            .cloned()
            .unwrap_or_default()
    }

    fn retain(&self, account: AccountId, keep: impl Fn(AccountId) -> bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(peers) = state.get_mut(&account) {
            peers.retain(|peer| keep(*peer));
            if peers.is_empty() {
                state.remove(&account);
            }
        }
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
pub struct DmPokeSender(Weak<SenderContext>);

impl DmPokeSender {
    pub async fn send(&self, peer: AccountId) -> Result<DmPokeSendOutcome, DmPokeError> {
        let context = self.0.upgrade().ok_or(DmPokeError::Closed)?;
        let app = context.app.upgrade().ok_or(DmPokeError::Closed)?;
        let device = context.device.upgrade().ok_or(DmPokeError::Closed)?;
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>Err(DmPokeError::Closed),
            result=send(&app,context.epoch,&device,context.identity,&context.endpoint,peer)=>result,
        }
    }

    /// Swarm hooks: a modified client sends a poke without the local opt-in,
    /// contact or cooldown gates. The receiver still enforces every rule.
    #[cfg(feature = "swarm-hooks")]
    pub async fn send_forced(
        &self,
        peer: AccountId,
        at_ms: u64,
    ) -> Result<DmPokeSendOutcome, DmPokeError> {
        let context = self.0.upgrade().ok_or(DmPokeError::Closed)?;
        let app = context.app.upgrade().ok_or(DmPokeError::Closed)?;
        let device = context.device.upgrade().ok_or(DmPokeError::Closed)?;
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>Err(DmPokeError::Closed),
            result=send_forced(&app,context.epoch,&device,context.identity,&context.endpoint,peer,at_ms)=>result,
        }
    }

    /// The sender-side gate for the Poke action: accepted friend, the peer's
    /// signed opt-in, a live connection, and the local cooldown. It produces no
    /// packet and creates no sender cooldown state.
    pub async fn state(&self, peer: AccountId) -> Result<DmPokeState, DmPokeError> {
        let context = self.0.upgrade().ok_or(DmPokeError::Closed)?;
        let app = context.app.upgrade().ok_or(DmPokeError::Closed)?;
        let device = context.device.upgrade().ok_or(DmPokeError::Closed)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let admission = app
            .typing_cpu_lane
            .admit(deadline)
            .await
            .map_err(|_| DmPokeError::Closed)?;
        let app_job = Arc::clone(&app);
        let binding = crate::dm_typing::LocalTypingBinding::from_device(&device);
        let identity = context.identity;
        let epoch = context.epoch;
        let local_endpoint = context.endpoint.id();
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>Err(DmPokeError::Closed),
            result=admission.run_until(deadline, move || {
                if std::time::Instant::now() >= deadline {
                    return Err(DmPokeError::Closed);
                }
                validate_poke_local(&app_job, epoch, binding, identity)?;
                let self_accepts_pokes = app_job.dm_poke.accepts_pokes(epoch);
                if crate::dm_typing::require_typing_contact(
                    &app_job,
                    identity.account_id(),
                    peer,
                )
                .is_err()
                {
                    return Ok(DmPokeState {
                        self_accepts_pokes,
                        accepted: false,
                        peer_accepts_pokes: false,
                        online: false,
                        cooldown_ms: 0,
                    });
                }
                let peer_accepts_pokes = app_job.peer_accepts_pokes(identity.account_id(), peer);
                let online = crate::dm_typing::current_typing_destinations(&app_job, identity, peer)
                    .is_ok_and(|destinations| {
                        has_live_connection(&app_job, local_endpoint, &destinations)
                    });
                let cooldown_ms = app_job
                    .dm_poke
                    .cooldown(epoch, identity, peer, Instant::now())?;
                Ok(DmPokeState {
                    self_accepts_pokes,
                    accepted: true,
                    peer_accepts_pokes,
                    online,
                    cooldown_ms,
                })
            }) => result.map_err(|_| DmPokeError::Closed)?,
        }
    }
}

pub(crate) struct DmPokeRuntime {
    sender: Arc<SenderContext>,
    registry: Arc<DmPokeRegistry>,
    epoch: u64,
    cancel: CancellationToken,
    join: Option<JoinHandle<()>>,
}

impl DmPokeRuntime {
    pub(crate) fn spawn(
        app: &Arc<HubApp>,
        identity: LocalIdentity,
        device: &Arc<DeviceKeyBundle>,
        endpoint: IrohEndpoint,
    ) -> Result<Self, DmPokeError> {
        let registry = Arc::clone(&app.dm_poke);
        let accepts_pokes = app
            .read_stored_accepts_pokes(identity.account_id())
            .unwrap_or(false);
        let epoch = {
            let mut state = registry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.next = state.next.checked_add(1).ok_or(DmPokeError::Exhausted)?;
            if let Some(mut old) = state.owner.take() {
                DmPokeRegistry::clear(&mut old);
            }
            let (events, _) = broadcast::channel(64);
            let epoch = state.next;
            state.owner = Some(Owner {
                identity,
                generation: epoch,
                accepts_pokes,
                friends: BTreeMap::new(),
                global_accepted: VecDeque::new(),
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
                tokio::select! {
                    biased;
                    _=stopped.cancelled()=>break,
                    _=registry.changed.notified()=>{},
                    notice=events.recv()=>{
                        let recheck=match notice {
                            Ok(n)=>n.account_id==identity.account_id()&&n.scopes.as_slice().iter().any(|s|matches!(s,StateInvalidationScope::AccountProjection|StateInvalidationScope::NetworkRoutes)),
                            Err(broadcast::error::RecvError::Lagged(_))=>true,
                            Err(broadcast::error::RecvError::Closed)=>break,
                        };
                        if recheck && let Some(app)=views.upgrade() {
                            app.sync_dm_poke_acceptance(identity.account_id());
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

    pub(crate) fn sender(&self) -> DmPokeSender {
        DmPokeSender(Arc::downgrade(&self.sender))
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

impl Drop for DmPokeRuntime {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl HubApp {
    /// Whether this account's stored signed profile accepts pokes (absent means false).
    /// While the stored view is being rebuilt it answers the receiver's cached opt-in.
    pub fn stored_accepts_pokes(&self, account: AccountId) -> bool {
        self.read_stored_accepts_pokes(account)
            .unwrap_or_else(|| self.dm_poke.cached_accepts_pokes(account))
    }

    /// The stored profile's opt-in, or `None` while the current view is not
    /// readable (a rebuild after a profile edit or a dirty peer): unknown, not off.
    fn read_stored_accepts_pokes(&self, account: AccountId) -> Option<bool> {
        let view = self
            .store()
            .account_views()
            .current_view(account)
            .ok()
            .flatten()?;
        let Some(profile) = view.profile().cloned() else {
            return Some(false);
        };
        self.profile_accepts_pokes(account, profile.operation_id)
            .ok()
            .flatten()
    }

    /// Whether the friend's last fetched signed profile card accepts pokes.
    pub fn peer_accepts_pokes(&self, local: AccountId, peer: AccountId) -> bool {
        self.store()
            .profile_cache()
            .get(local, peer)
            .ok()
            .flatten()
            .and_then(|snapshot| snapshot.card().unsigned.ext.accepts_pokes)
            .unwrap_or(false)
    }

    pub fn dm_poke_generation(&self, account: AccountId) -> Option<u64> {
        let state = self
            .dm_poke
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .owner
            .as_ref()
            .filter(|o| o.identity.account_id() == account)
            .map(|o| o.generation)
    }

    pub fn subscribe_dm_pokes(
        &self,
        account: AccountId,
    ) -> Result<broadcast::Receiver<DmPokeEvent>, DmPokeError> {
        let identity = self
            .store()
            .local_identity()
            .map_err(|_| DmPokeError::Closed)?
            .ok_or(DmPokeError::Closed)?;
        if identity.account_id() != account {
            return Err(DmPokeError::Closed);
        }
        let state = self
            .dm_poke
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(state
            .owner
            .as_ref()
            .filter(|o| o.identity == identity)
            .ok_or(DmPokeError::Closed)?
            .events
            .subscribe())
    }

    #[cfg(feature = "swarm-hooks")]
    pub fn dm_poke_stats(&self, account: AccountId, peer: AccountId) -> DmPokeStats {
        self.dm_poke.stats(account, peer)
    }

    pub fn dm_poke_muted_peers(&self, account: AccountId) -> BTreeSet<AccountId> {
        self.dm_poke_mutes.list(account)
    }

    pub fn set_dm_poke_muted(&self, account: AccountId, peer: AccountId, muted: bool) {
        self.dm_poke_mutes.set(account, peer, muted);
    }

    /// Refreshes the receiver's cached opt-in from the stored profile projection; a view
    /// still being rebuilt leaves the cached opt-in as it is.
    pub fn sync_dm_poke_acceptance(&self, account: AccountId) {
        if let Some(accepts) = self.read_stored_accepts_pokes(account) {
            self.dm_poke.set_accepts_pokes(account, accepts);
        }
    }

    /// Applies an opt-in this device just wrote, before the projection catches up.
    pub fn set_dm_poke_acceptance(&self, account: AccountId, accepts: bool) {
        self.dm_poke.set_accepts_pokes(account, accepts);
    }

    pub(crate) fn precheck_dm_poke(
        &self,
        account: AccountId,
        peer: AccountId,
        now: Instant,
    ) -> bool {
        self.dm_poke.precheck(
            account,
            peer,
            self.dm_poke_mutes.is_muted(account, peer),
            now,
        )
    }

    pub(crate) fn receive_dm_poke(
        &self,
        epoch: u64,
        device: crate::dm_typing::LocalTypingBinding,
        endpoint: IrohEndpointId,
        notice: &hub_core::dm_poke::DmPokeNotice,
        at: Instant,
        now_ms: u64,
    ) -> Result<(), DmPokeError> {
        let body = &notice.unsigned;
        let (identity, _) = self.check_live_sender(
            epoch,
            device,
            endpoint,
            crate::dm_typing::LiveSender {
                to_account: body.to_account,
                from_account: body.from_account,
                from_device: body.from_device,
                device_generation: body.device_generation,
            },
            crate::dm_typing::LiveOwner::Poke,
        )?;
        let account = identity.account_id();
        if !self
            .live_notices
            .admit_account(body.from_account, std::time::Instant::now())
        {
            tracing::debug!("dm poke: a friend's poke was over the account's live notice budget");
            return Ok(());
        }
        let muted = self.dm_poke_mutes.is_muted(account, body.from_account);
        let verdict = self.dm_poke.receive_from(
            epoch,
            identity,
            body.from_account,
            body.from_device,
            body.at_ms,
            at,
            now_ms,
            self.dm_poke.accepts_pokes(epoch),
            muted,
        )?;
        if verdict != PokeVerdict::Accepted {
            tracing::debug!(?verdict, "dm poke: a friend's poke was not shown");
        }
        Ok(())
    }
}

/// The poke owner's manifest and device authority, without the typing owner's epoch.
fn validate_poke_local(
    app: &HubApp,
    epoch: u64,
    device: crate::dm_typing::LocalTypingBinding,
    identity: LocalIdentity,
) -> Result<(), DmPokeError> {
    if !app.dm_poke.current(epoch, identity) {
        return Err(DmPokeError::Closed);
    }
    crate::dm_typing::validate_local_authority(app, device, identity)?;
    Ok(())
}

/// Whether the pooled friend channel holds a live connection to one of `destinations`.
fn has_live_connection(
    app: &HubApp,
    local: iroh::EndpointId,
    destinations: &[iroh::EndpointId],
) -> bool {
    destinations.iter().any(|destination| {
        app.friend_packet_connections.has_live_connection(
            local,
            *destination,
            hub_net::HubProtocol::FriendPacket,
        )
    })
}

pub(crate) async fn send(
    app: &Arc<HubApp>,
    epoch: u64,
    device: &Arc<DeviceKeyBundle>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    peer: AccountId,
) -> Result<DmPokeSendOutcome, DmPokeError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let admission = app
        .typing_cpu_lane
        .admit(deadline)
        .await
        .map_err(|_| DmPokeError::Closed)?;
    let app_job = Arc::clone(app);
    let binding = crate::dm_typing::LocalTypingBinding::from_device(device);
    let local_endpoint = endpoint.id();
    let prepared = admission
        .run_until(deadline, move || {
            if std::time::Instant::now() >= deadline {
                return Err(DmPokeError::Closed);
            }
            validate_poke_local(&app_job, epoch, binding, identity)?;
            crate::dm_typing::require_typing_contact(&app_job, identity.account_id(), peer)?;
            if !app_job.dm_poke.accepts_pokes(epoch) {
                return Ok(Err(DmPokeSendOutcome::SelfOff));
            }
            if !app_job.peer_accepts_pokes(identity.account_id(), peer) {
                return Ok(Err(DmPokeSendOutcome::PeerDoesNotAccept));
            }
            let retry_ms = app_job
                .dm_poke
                .cooldown(epoch, identity, peer, Instant::now())?;
            if retry_ms > 0 {
                return Ok(Err(DmPokeSendOutcome::Cooldown {
                    retry_after_ms: retry_ms,
                }));
            }
            let destinations =
                crate::dm_typing::current_typing_destinations(&app_job, identity, peer)?;
            if !has_live_connection(&app_job, local_endpoint, &destinations) {
                return Ok(Err(DmPokeSendOutcome::NoLiveConnection));
            }
            let at = Instant::now();
            if let Err(retry) = app_job.dm_poke.reserve_send(epoch, identity, peer, at)? {
                return Ok(Err(DmPokeSendOutcome::Cooldown {
                    retry_after_ms: u64::try_from(retry.as_millis()).unwrap_or(u64::MAX),
                }));
            }
            validate_poke_local(&app_job, epoch, binding, identity)?;
            crate::dm_typing::require_typing_contact(&app_job, identity.account_id(), peer)?;
            Ok(Ok((destinations, at)))
        })
        .await
        .map_err(|_| DmPokeError::Closed)??;
    let (destinations, at) = match prepared {
        Ok(prepared) => prepared,
        Err(outcome) => return Ok(outcome),
    };
    if !app.dm_poke.current(epoch, identity) {
        return Err(DmPokeError::Closed);
    }
    let at_ms = hub_core::time::unix_now_ms().map_err(|_| DmPokeError::Authority)?;
    if at_ms == 0 {
        return Err(DmPokeError::Authority);
    }
    let client =
        FriendPacketClient::new().with_connection_pool(app.friend_packet_connections.clone());
    let body = DmPokeUnsigned {
        version: WireVersion::new(),
        from_account: identity.account_id(),
        to_account: peer,
        from_device: device.device_id(),
        device_generation: device.generation(),
        sequence: 0,
        at_ms,
        ext: Default::default(),
    };
    let mut written = false;
    let mut failure = None;
    for destination in destinations {
        match client
            .send_poke_on_live_connection(endpoint, destination, device, body.clone())
            .await
        {
            Ok(FriendTypingSendOutcome::Written) => written = true,
            Ok(FriendTypingSendOutcome::NoLiveConnection) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
        if !app.dm_poke.current(epoch, identity) {
            return Err(DmPokeError::Closed);
        }
    }
    if written {
        return Ok(DmPokeSendOutcome::Written);
    }
    app.dm_poke.release_unsent(epoch, peer, at);
    if let Some(error) = failure {
        return Err(error.into());
    }
    Ok(DmPokeSendOutcome::NoLiveConnection)
}

#[cfg(feature = "swarm-hooks")]
async fn send_forced(
    app: &Arc<HubApp>,
    epoch: u64,
    device: &Arc<DeviceKeyBundle>,
    identity: LocalIdentity,
    endpoint: &IrohEndpoint,
    peer: AccountId,
    at_ms: u64,
) -> Result<DmPokeSendOutcome, DmPokeError> {
    if at_ms == 0 {
        return Err(DmPokeError::Authority);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let admission = app
        .typing_cpu_lane
        .admit(deadline)
        .await
        .map_err(|_| DmPokeError::Closed)?;
    let app_job = Arc::clone(app);
    let binding = crate::dm_typing::LocalTypingBinding::from_device(device);
    let destinations = admission
        .run_until(deadline, move || -> Result<_, DmPokeError> {
            validate_poke_local(&app_job, epoch, binding, identity)?;
            Ok(crate::dm_typing::current_typing_destinations(
                &app_job, identity, peer,
            )?)
        })
        .await
        .map_err(|_| DmPokeError::Closed)??;
    let body = DmPokeUnsigned {
        version: WireVersion::new(),
        from_account: identity.account_id(),
        to_account: peer,
        from_device: device.device_id(),
        device_generation: device.generation(),
        sequence: 0,
        at_ms,
        ext: Default::default(),
    };
    let client =
        FriendPacketClient::new().with_connection_pool(app.friend_packet_connections.clone());
    let mut written = false;
    for destination in destinations {
        if let Ok(FriendTypingSendOutcome::Written) = client
            .send_poke_on_live_connection(endpoint, destination, device, body.clone())
            .await
        {
            written = true;
        }
    }
    Ok(if written {
        DmPokeSendOutcome::Written
    } else {
        DmPokeSendOutcome::NoLiveConnection
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::AccountId;

    fn identity() -> LocalIdentity {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        fixture.app.store().local_identity().unwrap().unwrap()
    }

    fn peer(n: u64) -> AccountId {
        let mut bytes = [9u8; 32];
        bytes[..8].copy_from_slice(&n.to_be_bytes());
        AccountId::from_bytes(bytes)
    }

    fn registry_with(identity: LocalIdentity) -> DmPokeRegistry {
        let registry = DmPokeRegistry::default();
        let (events, _) = broadcast::channel(16);
        registry.state.lock().unwrap().owner = Some(Owner {
            identity,
            generation: 1,
            accepts_pokes: true,
            friends: BTreeMap::new(),
            global_accepted: VecDeque::new(),
            events,
        });
        registry
    }

    fn cache_peer_card(
        fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture,
        accepts: bool,
    ) {
        let peer = &fixture.peer;
        let manifest = peer.proof.manifest.decode().unwrap();
        let device = peer.device(0);
        let card = device
            .sign_profile_card(hub_core::profile_card::ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id: peer.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                profile_revision: 1,
                display_name: hub_core::domain::ProfileDisplayName::new("Peer".to_owned()).unwrap(),
                about: None,
                status: None,
                issued_at_ms: 3_000,
                ext: hub_core::profile_card::ProfileCardExt {
                    accepts_pokes: accepts.then_some(true),
                    ..Default::default()
                },
            })
            .unwrap();
        fixture
            .app
            .profile_search()
            .cache_peer_profile_card(fixture.local.account_id(), &card, 3_000)
            .unwrap();
    }

    fn own_owner(fixture: &crate::friend_private_decision::lifecycle_tests::AcceptedFixture) {
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let (events, _) = broadcast::channel(16);
        fixture.app.dm_poke.state.lock().unwrap().owner = Some(Owner {
            identity,
            generation: 1,
            accepts_pokes: true,
            friends: BTreeMap::new(),
            global_accepted: VecDeque::new(),
            events,
        });
    }

    /// Rank 67: the opt-in read back from the account's own profile follows every write, on
    /// and off, and so does the running owner's cached opt-in once it rechecks.
    #[test]
    fn the_stored_opt_in_follows_each_profile_write() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        own_owner(&fixture);
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let account = identity.account_id();
        let device = fixture.local.device(0);
        fixture
            .app
            .profile_authoring()
            .set(
                &device,
                crate::ProfileUpdate {
                    display_name: hub_core::bounded::BoundedString::new("Poker".to_owned())
                        .unwrap(),
                    about: None,
                    status: None,
                    avatar: crate::ProfileAvatarUpdate::Remove,
                    banner: crate::ProfileBannerUpdate::Remove,
                    automated: None,
                },
                9_000,
            )
            .unwrap();
        for (at, accepts) in [(10_000, true), (11_000, false), (12_000, true)] {
            fixture
                .app
                .profile_authoring()
                .set_accepts_pokes(&device, accepts, at)
                .unwrap();
            assert_eq!(fixture.app.stored_accepts_pokes(account), accepts);
            fixture.app.sync_dm_poke_acceptance(account);
            assert_eq!(fixture.app.dm_poke.accepts_pokes(1), accepts);
        }
    }

    /// M9: a profile edit drops the stored view until its rebuild; a recheck in that window
    /// keeps the receiver's opt-in instead of turning it off.
    #[test]
    fn a_view_being_rebuilt_keeps_the_cached_poke_opt_in() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        own_owner(&fixture);
        let account = fixture.local.account_id();
        hub_store::touch_account_evidence_for_test(fixture.app.store(), account);
        assert!(
            fixture
                .app
                .store()
                .account_views()
                .current_view(account)
                .unwrap()
                .is_none(),
            "the evidence write dropped the stored view"
        );

        fixture.app.sync_dm_poke_acceptance(account);

        assert!(fixture.app.dm_poke.accepts_pokes(1));
        assert!(fixture.app.stored_accepts_pokes(account));
    }

    #[tokio::test]
    async fn sender_gate_sends_nothing_off_not_friend_or_offline_and_honours_cooldown() {
        use hub_net::{EndpointConfig, EndpointMode};

        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        own_owner(&fixture);
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let device = fixture.local.device(0);
        let endpoint = EndpointConfig::new(
            fixture.local.endpoint_secrets[0].clone(),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let friend = fixture.peer.account_id();
        let outbox_before = fixture
            .app
            .store()
            .outbox()
            .pending_due(100_000, 100)
            .unwrap()
            .len();

        // The sender's own opt-in is off: no frame is even built.
        fixture
            .app
            .dm_poke
            .set_accepts_pokes(identity.account_id(), false);
        let self_off = send(&fixture.app, 1, &device, identity, &endpoint, friend)
            .await
            .unwrap();
        assert_eq!(self_off, DmPokeSendOutcome::SelfOff);
        assert!(
            fixture.app.friend_packet_connections.is_empty(),
            "self-off produced no friend connection or packet"
        );
        fixture
            .app
            .dm_poke
            .set_accepts_pokes(identity.account_id(), true);

        // The peer's signed card is absent: off means no packet is built at all.
        let off = send(&fixture.app, 1, &device, identity, &endpoint, friend)
            .await
            .unwrap();
        assert_eq!(off, DmPokeSendOutcome::PeerDoesNotAccept);
        assert!(
            fixture.app.friend_packet_connections.is_empty(),
            "off produced no friend connection or packet"
        );
        assert!(
            fixture
                .app
                .store()
                .outbox()
                .pending_due(100_000, 100)
                .unwrap()
                .len()
                == outbox_before
        );

        cache_peer_card(&fixture, true);
        // Accepting but with no pooled live connection: nothing leaves and the
        // cooldown is released for the next online attempt.
        let offline = send(&fixture.app, 1, &device, identity, &endpoint, friend)
            .await
            .unwrap();
        assert_eq!(offline, DmPokeSendOutcome::NoLiveConnection);
        let offline_again = send(&fixture.app, 1, &device, identity, &endpoint, friend)
            .await
            .unwrap();
        assert_eq!(offline_again, DmPokeSendOutcome::NoLiveConnection);

        // A sender that just sent waits, and still produces no packet.
        fixture
            .app
            .dm_poke
            .state
            .lock()
            .unwrap()
            .owner
            .as_mut()
            .unwrap()
            .friends
            .entry(friend)
            .or_default()
            .last_sent = Some(Instant::now());
        let wait = send(&fixture.app, 1, &device, identity, &endpoint, friend)
            .await
            .unwrap();
        assert!(
            matches!(wait, DmPokeSendOutcome::Cooldown { .. }),
            "expected a cooldown, got {wait:?}"
        );

        // A stranger is refused by the accepted-contact gate.
        let stranger = self::peer(99);
        let refused = send(&fixture.app, 1, &device, identity, &endpoint, stranger).await;
        assert!(matches!(refused, Err(DmPokeError::Typing(_))));
        assert!(
            fixture
                .app
                .store()
                .outbox()
                .pending_due(100_000, 100)
                .unwrap()
                .len()
                == outbox_before
        );
    }

    #[tokio::test]
    async fn a_muted_friend_costs_no_authority_work_and_no_lane_slot() {
        use hub_core::{
            dm_poke::{DmPokeNotice, DmPokeUnsigned},
            wire::WireVersion,
        };
        use hub_net::FriendPacketService;

        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        own_owner(&fixture);
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let friend = fixture.peer.account_id();
        fixture
            .app
            .set_dm_poke_muted(identity.account_id(), friend, true);
        let ingress = crate::FriendPacketIngress::new_with_authority(
            Arc::clone(&fixture.app),
            fixture.local.device(0),
            fixture
                .app
                .current_manifest_authority(identity.account_id())
                .unwrap(),
        )
        .unwrap();
        let peer =
            hub_net::AuthenticatedTransportPeer::from_endpoint_id(fixture.peer.endpoint_id(0));
        let notice = DmPokeNotice {
            connection_proof: [1; 32],
            unsigned: DmPokeUnsigned {
                version: WireVersion::new(),
                from_account: friend,
                to_account: identity.account_id(),
                from_device: fixture.peer.device(0).device_id(),
                device_generation: 1,
                sequence: 1,
                at_ms: 1_000,
                ext: Default::default(),
            },
        };
        for _ in 0..10 {
            ingress.handle_poke(peer, notice.clone()).await.unwrap();
        }
        assert_eq!(fixture.app.live_sender_checks_for_test(), 0);
        assert_eq!(fixture.app.typing_cpu_lane.admissions_for_test(), 0);
    }

    #[test]
    fn precheck_rejects_a_muted_auto_muted_cooling_or_globally_full_peer_without_state() {
        let identity = identity();
        let registry = registry_with(identity);
        let account = identity.account_id();
        let now = Instant::now();
        let friend = peer(1);
        assert!(!registry.precheck(account, friend, true, now), "muted");
        let state = registry.state.lock().unwrap();
        let owner = state.owner.as_ref().unwrap();
        assert!(
            owner.friends.is_empty(),
            "no unauthenticated row was created"
        );
        drop(state);

        registry
            .state
            .lock()
            .unwrap()
            .owner
            .as_mut()
            .unwrap()
            .friends
            .entry(friend)
            .or_default()
            .accepted
            .push_back(now);
        assert!(!registry.precheck(account, friend, false, now), "cooldown");

        registry
            .state
            .lock()
            .unwrap()
            .owner
            .as_mut()
            .unwrap()
            .friends
            .entry(friend)
            .or_default()
            .auto_muted_until = Some(now + Duration::from_secs(60));
        assert!(
            !registry.precheck(account, friend, false, now),
            "auto-muted"
        );

        let mut state = registry.state.lock().unwrap();
        let owner = state.owner.as_mut().unwrap();
        owner.friends.clear();
        for _ in 0..GLOBAL_WINDOW_MAX {
            owner.global_accepted.push_back(now);
        }
        drop(state);
        assert!(
            !registry.precheck(account, self::peer(2), false, now),
            "global window"
        );
    }

    #[tokio::test]
    async fn forged_claims_from_one_endpoint_stop_after_five_authority_failures() {
        use hub_core::{
            dm_poke::{DmPokeNotice, DmPokeUnsigned},
            wire::WireVersion,
        };
        use hub_net::{FriendPacketService, LiveNoticeKind};

        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        own_owner(&fixture);
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        let friend = fixture.peer.account_id();
        let ingress = crate::FriendPacketIngress::new_with_authority(
            Arc::clone(&fixture.app),
            fixture.local.device(0),
            fixture
                .app
                .current_manifest_authority(identity.account_id())
                .unwrap(),
        )
        .unwrap();
        let forged_endpoint = hub_core::ids::IrohEndpointId::from_bytes([0x55; 32]);
        let peer = hub_net::AuthenticatedTransportPeer::from_endpoint_id(forged_endpoint);
        let notice = DmPokeNotice {
            connection_proof: [1; 32],
            unsigned: DmPokeUnsigned {
                version: WireVersion::new(),
                from_account: friend,
                to_account: identity.account_id(),
                from_device: fixture.peer.device(0).device_id(),
                device_generation: 1,
                sequence: 1,
                at_ms: 1_000,
                ext: Default::default(),
            },
        };
        for _ in 0..30 {
            if !ingress.admit_live_notice(peer, LiveNoticeKind::Poke) {
                continue;
            }
            let _ = ingress.handle_poke(peer, notice.clone()).await;
        }
        assert_eq!(
            fixture.app.live_sender_checks_for_test(),
            crate::friend_packet_ingress::POKE_AUTH_FAILURES as usize,
            "only five forged claims reach the authority check"
        );
        assert!(!ingress.admit_live_notice(peer, LiveNoticeKind::Poke));

        let other = hub_net::AuthenticatedTransportPeer::from_endpoint_id(
            hub_core::ids::IrohEndpointId::from_bytes([0x66; 32]),
        );
        assert!(
            ingress.admit_live_notice(other, LiveNoticeKind::Poke),
            "another endpoint is unaffected"
        );
        let _ = ingress.handle_poke(other, notice).await;
        assert_eq!(
            fixture.app.live_sender_checks_for_test(),
            crate::friend_packet_ingress::POKE_AUTH_FAILURES as usize + 1
        );
    }

    #[test]
    fn an_unfriended_peer_loses_all_receiver_state_and_its_mute() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        fixture
            .app
            .rebuild_account_view(identity.account_id())
            .unwrap();
        own_owner(&fixture);
        let registry = Arc::clone(&fixture.app.dm_poke);
        let friend = fixture.peer.account_id();
        let stranger = peer(55);
        let start = Instant::now();
        for peer in [friend, stranger] {
            registry
                .receive(1, identity, peer, 1_000, start, 1_000, true, false)
                .unwrap();
        }
        fixture
            .app
            .set_dm_poke_muted(identity.account_id(), stranger, true);
        registry.clear_ended(1, &fixture.app);
        let state = registry.state.lock().unwrap();
        let owner = state.owner.as_ref().unwrap();
        assert_eq!(owner.friends.keys().copied().collect::<Vec<_>>(), [friend]);
        assert!(
            !fixture
                .app
                .dm_poke_muted_peers(identity.account_id())
                .contains(&stranger)
        );
    }

    #[test]
    fn a_stranger_never_reaches_poke_state() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let identity = fixture.app.store().local_identity().unwrap().unwrap();
        own_owner(&fixture);
        assert!(
            crate::dm_typing::require_typing_contact(
                &fixture.app,
                identity.account_id(),
                peer(77),
            )
            .is_err()
        );
        let state = fixture.app.dm_poke.state.lock().unwrap();
        assert!(state.owner.as_ref().unwrap().friends.is_empty());
    }

    #[test]
    fn off_never_creates_state_and_mute_beats_the_buckets() {
        let identity = identity();
        let registry = registry_with(identity);
        let now = Instant::now();
        assert_eq!(
            registry
                .receive(1, identity, peer(1), 1_000, now, 1_000, false, false)
                .unwrap(),
            PokeVerdict::Off
        );
        assert!(
            registry
                .state
                .lock()
                .unwrap()
                .owner
                .as_ref()
                .unwrap()
                .friends
                .is_empty()
        );
        assert_eq!(
            registry
                .receive(1, identity, peer(1), 1_000, now, 1_000, true, true)
                .unwrap(),
            PokeVerdict::Muted
        );
        assert!(
            registry
                .state
                .lock()
                .unwrap()
                .owner
                .as_ref()
                .unwrap()
                .friends
                .is_empty()
        );
    }

    #[test]
    fn buckets_are_one_per_thirty_seconds_five_per_ten_minutes_and_ten_globally() {
        let identity = identity();
        let registry = registry_with(identity);
        let start = Instant::now();
        assert_eq!(
            registry
                .receive(1, identity, peer(1), 1_000, start, 1_000, true, false)
                .unwrap(),
            PokeVerdict::Accepted
        );
        assert_eq!(
            registry
                .receive(
                    1,
                    identity,
                    peer(1),
                    2_000,
                    start + Duration::from_secs(29),
                    2_000,
                    true,
                    false
                )
                .unwrap(),
            PokeVerdict::RateLimited
        );
        for index in 0..4 {
            let at = start + Duration::from_secs(30 * (index + 1));
            assert_eq!(
                registry
                    .receive(
                        1,
                        identity,
                        peer(1),
                        2_000 + index,
                        at,
                        2_000 + index,
                        true,
                        false
                    )
                    .unwrap(),
                PokeVerdict::Accepted
            );
        }
        assert_eq!(
            registry
                .receive(
                    1,
                    identity,
                    peer(1),
                    9_000,
                    start + Duration::from_secs(150),
                    9_000,
                    true,
                    false
                )
                .unwrap(),
            PokeVerdict::RateLimited,
            "the sixth poke in ten minutes is over the friend window"
        );
        let other = peer(2);
        let mut accepted = 0;
        for index in 0..8 {
            let at = start + Duration::from_secs(150 + 30 * index);
            if registry
                .receive(
                    1,
                    identity,
                    other,
                    20_000 + index,
                    at,
                    20_000 + index,
                    true,
                    false,
                )
                .unwrap()
                == PokeVerdict::Accepted
            {
                accepted += 1;
            }
        }
        assert!(accepted <= 5);
    }

    #[test]
    fn two_devices_with_a_five_second_clock_difference_are_both_accepted() {
        let identity = identity();
        let registry = registry_with(identity);
        let start = Instant::now();
        let friend = peer(1);
        let d1 = DeviceId::from_bytes([0x11; 32]);
        let d2 = DeviceId::from_bytes([0x22; 32]);
        assert_eq!(
            registry
                .receive_from(
                    1, identity, friend, d1, 105_000, start, 100_000, true, false
                )
                .unwrap(),
            PokeVerdict::Accepted
        );
        // D2's clock is five seconds behind D1; it is still the newest poke from D2.
        assert_eq!(
            registry
                .receive_from(
                    1,
                    identity,
                    friend,
                    d2,
                    100_000,
                    start + Duration::from_secs(30),
                    100_000,
                    true,
                    false
                )
                .unwrap(),
            PokeVerdict::Accepted
        );
    }

    #[test]
    fn freshness_replay_and_auto_mute_are_enforced() {
        let identity = identity();
        let registry = registry_with(identity);
        let start = Instant::now();
        assert_eq!(
            registry
                .receive(1, identity, peer(1), 10_000, start, 100_000, true, false)
                .unwrap(),
            PokeVerdict::Stale
        );
        assert_eq!(
            registry
                .receive(
                    1,
                    identity,
                    peer(1),
                    100_000,
                    start + Duration::from_secs(30),
                    100_000,
                    true,
                    false
                )
                .unwrap(),
            PokeVerdict::Accepted
        );
        assert_eq!(
            registry
                .receive(
                    1,
                    identity,
                    peer(1),
                    100_000,
                    start + Duration::from_secs(60),
                    100_000,
                    true,
                    false
                )
                .unwrap(),
            PokeVerdict::Replay
        );
        for index in 0..21 {
            let at = start + Duration::from_secs(60 + index);
            assert_ne!(
                registry
                    .receive(1, identity, peer(1), 1, at, 100_000, true, false)
                    .unwrap(),
                PokeVerdict::Accepted
            );
        }
        let state = registry.state.lock().unwrap();
        let friend = state.owner.as_ref().unwrap().friends.get(&peer(1)).unwrap();
        assert!(
            friend.auto_muted_until.is_some(),
            "twenty-one drops mute for an hour"
        );
    }
}
