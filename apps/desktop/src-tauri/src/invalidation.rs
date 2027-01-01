use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use hub_app::{StateInvalidation, StateInvalidationScope};
use hub_core::ids::{AccountId, RoomId};
use serde::Serialize;
#[cfg(feature = "gui")]
use tauri::AppHandle;
use tokio::sync::{broadcast::error::RecvError, watch};

use crate::latency_trace;
use crate::state::{NetworkRefreshBinding, encode_id};

pub(crate) const STATE_CHANGED_EVENT: &str = "app-state-changed";
pub(crate) const INVALIDATION_BATCH_WINDOW: Duration = Duration::from_millis(16);
/// B5: the batch window while the main window is not in the foreground: nobody watches a frame,
/// so a burst of changes reaches the webview as one event instead of many.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const BACKGROUND_INVALIDATION_BATCH_WINDOW: Duration = Duration::from_millis(150);
/// Whether the main window is focused, as its focus events say.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static FOREGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Follows the main window's focus (`window_lifecycle`).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn set_foreground(foreground: bool) {
    FOREGROUND.store(foreground, Ordering::Relaxed);
}

/// The batch window for the next batch.
fn batch_window() -> Duration {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if FOREGROUND.load(Ordering::Relaxed) {
        return INVALIDATION_BATCH_WINDOW;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return BACKGROUND_INVALIDATION_BATCH_WINDOW;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    INVALIDATION_BATCH_WINDOW
}
pub(crate) const MAX_INVALIDATION_BATCH_EVENTS: usize = 64;
const MAX_TAURI_INVALIDATION_SCOPES: usize = 64;
/// The most member rows one `spaceMemberProfiles` scope names; a batch that changed more of one
/// Space's cards names none, and the member list reloads instead (G7-01).
pub(crate) const MAX_MEMBER_PROFILE_ACCOUNTS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum InvalidationScope {
    Account,
    DmHistory,
    ProfilePhoto {
        account_id: String,
    },
    Conversation {
        peer_account_id: String,
    },
    Activity,
    Delivery {
        peer_account_id: String,
        delivery_id: String,
    },
    SpaceList,
    SpacesDashboard,
    SpaceDashboard {
        space_id: String,
    },
    Space {
        space_id: String,
    },
    SpaceReports {
        space_id: String,
    },
    SpaceChannel {
        space_id: String,
        channel_id: String,
        /// B5: what changed in the channel includes a new mention of the local account; sent
        /// only when true, so a notification watcher reads only these channels.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        mentions_reader: bool,
    },
    /// docs/design/threads.md: a message of another account arrived in a
    /// thread the reader follows, or it mentions the reader (`mention`, sent
    /// only when true).
    SpaceThread {
        space_id: String,
        channel_id: String,
        thread: String,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        mention: bool,
    },
    /// Plan slice S44f: who of the Space's members is online, or an offline
    /// member's last seen, changed.
    SpacePresence {
        space_id: String,
    },
    /// G7-01: the cards of these members of the Space changed, nothing else of the Space did.
    /// `account_ids` is `None` when more than [`MAX_MEMBER_PROFILE_ACCOUNTS`] did in one batch.
    SpaceMemberProfiles {
        space_id: String,
        account_ids: Option<Vec<String>>,
    },
    /// B4: these members of the Space joined, left, were removed, banned, unbanned or purged;
    /// nothing else of the Space changed. `account_ids` is `None` when more than
    /// [`MAX_MEMBER_PROFILE_ACCOUNTS`] did in one batch.
    SpaceMembers {
        space_id: String,
        account_ids: Option<Vec<String>>,
    },
    /// B4: the Space's roles, their permissions or who holds them changed.
    SpaceRoles {
        space_id: String,
    },
    /// B4: the Space's channels or categories changed.
    SpaceChannels {
        space_id: String,
    },
    /// B4: the Space's moderation settings changed.
    SpaceModeration {
        space_id: String,
    },
    /// #37: whether this device's clock is off enough to tell its user changed
    /// (`message_clock_notice`).
    MessageClock,
    /// What this device keeps as a Space mirror changed (`scoped_mirror_spaces`).
    Mirror,
}

/// Why an event is full, which tells the frontend how much to catch up: after `Overflow` or `Lag`
/// anything may have arrived, after `Command` only what this device itself did has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum FullCause {
    /// One batch changed more scopes than an event names.
    Overflow,
    /// Invalidations were lost: the receiver lagged or a sequence number was skipped.
    Lag,
    /// A local command's result or state change (`emit_full`); nothing arrived from outside.
    Command,
}

/// `full_cause` is set exactly when `full` is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppInvalidatedEvent {
    pub revision: u64,
    pub account_id: Option<String>,
    pub session_id: u64,
    pub full: bool,
    pub full_cause: Option<FullCause>,
    pub scopes: Vec<InvalidationScope>,
}

#[cfg(feature = "gui")]
pub(crate) fn spawn(app: AppHandle, runtime: &std::sync::Arc<crate::account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    crate::webxdc::spawn_update_forwarder(app.clone(), runtime);
    crate::state::spawn_status_forwarder(app.clone(), runtime);
    crate::state::spawn_typing_forwarder(app.clone(), runtime);
    crate::state::spawn_poke_forwarder(app.clone(), runtime);
    crate::state::spawn_sync_status_forwarder(app.clone(), runtime);
    spawn_device_revocations(app.clone(), runtime);
    let mut invalidations = state.subscribe_state_invalidations();
    let network_refresh = spawn_network_refresh(app.clone(), runtime);
    runtime.spawn("invalidation", async move {
        let mut last_sequence = None;
        let mut pending_full = false;
        loop {
            let first = match invalidations.recv().await {
                Ok(invalidation) => invalidation,
                Err(RecvError::Lagged(skipped)) => {
                    tracing::info!(target: "hub_latency", skipped, "inval.lagged");
                    pending_full = true;
                    continue;
                }
                Err(RecvError::Closed) => return,
            };
            let received_at = latency_trace::enabled().then(Instant::now);
            let mut batch = InvalidationBatch::new(pending_full);
            pending_full = false;
            batch.push(first, &mut last_sequence);
            let deadline = tokio::time::sleep(batch_window());
            tokio::pin!(deadline);
            while batch.event_count < MAX_INVALIDATION_BATCH_EVENTS {
                tokio::select! {
                    () = &mut deadline => break,
                    received = invalidations.recv() => match received {
                        Ok(invalidation) => batch.push(invalidation, &mut last_sequence),
                        Err(RecvError::Lagged(skipped)) => {
                            tracing::info!(target: "hub_latency", skipped, "inval.lagged");
                            batch.full = true;
                        }
                        Err(RecvError::Closed) => break,
                    },
                }
            }

            let Some(account_id) = state.event_account_id() else {
                continue;
            };
            let activity_audience_changed = batch.activity_audience_changed();
            let trace = received_at.map(|received| BatchTrace::new(received, &batch));
            let Some(prepared) = batch.prepare_for(account_id) else {
                if activity_audience_changed {
                    state.refresh_activity_audience().await;
                }
                continue;
            };
            // MC3 F1-b: a refresh runs apart, and this batch goes out now.
            if prepared.refresh_network
                && let Some(binding) = state.network_refresh_binding(account_id)
            {
                network_refresh.send_replace(Some(binding));
            }
            // A route wake requests native reconciliation, not a snapshot read.
            // Its refresh publishes Account only when the observed report changed.
            if prepared.full_cause.is_none() && prepared.scopes.is_empty() {
                continue;
            }
            let applying = trace.as_ref().map(|_| Instant::now());
            let Some(revision) = state
                .apply_state_invalidation(account_id, prepared.serialize)
                .await
            else {
                continue;
            };
            state.prune_poke_mutes();
            if activity_audience_changed {
                state.refresh_activity_audience().await;
            }
            if let Some(trace) = trace {
                trace.emitted(revision, &prepared, applying);
            }
            emit(
                &app,
                state.event_session_id(),
                AppInvalidatedEvent {
                    revision,
                    account_id: Some(encode_id(account_id.as_bytes())),
                    session_id: state.event_session_id(),
                    full: prepared.full_cause.is_some(),
                    full_cause: prepared.full_cause,
                    scopes: prepared.scopes,
                },
            );
        }
    });
}

#[cfg(feature = "gui")]
/// MC3 F1-b: runs the network refresh a batch asks for -- one naming the
/// account's routes, or a lost one -- apart from the invalidation loop,
/// which never waits for it. Requests coalesce: however many arrive while a
/// refresh runs, one more refresh follows it, for the newest immutable
/// session/device/network-generation binding asked.
/// A refresh that ran for the account still in place is told to the
/// frontend as that account's own scope, so it reads the refreshed network
/// condition. The task ends with the loop, which owns the returned sender.
fn spawn_network_refresh(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) -> watch::Sender<Option<NetworkRefreshBinding>> {
    let (sender, receiver) = watch::channel::<Option<NetworkRefreshBinding>>(None);
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("network-refresh", async move {
        run_network_refresh(receiver, |binding| {
            let app = app.clone();
            let state = std::sync::Arc::clone(&state);
            async move {
                let account_id = binding.account_id();
                let started = latency_trace::enabled().then(Instant::now);
                let Some(revision) = state
                    .refresh_network_after_invalidation_for_binding(binding)
                    .await
                else {
                    return;
                };
                if !state.network_refresh_binding_is_current(binding) {
                    return;
                }
                if let Some(started) = started {
                    tracing::info!(
                        target: "hub_latency",
                        revision,
                        refresh_us = latency_trace::micros(started, Instant::now()),
                        "inval.netrefresh"
                    );
                }
                emit(
                    &app,
                    state.event_session_id(),
                    AppInvalidatedEvent {
                        revision,
                        account_id: Some(encode_id(account_id.as_bytes())),
                        session_id: binding.session_id(),
                        full: false,
                        full_cause: None,
                        scopes: vec![InvalidationScope::Account],
                    },
                );
            }
        })
        .await;
    });
    sender
}

/// The receiving end of [`spawn_network_refresh`]'s requests.
struct NetworkRefreshRequests<T>(watch::Receiver<Option<T>>);

impl<T: Copy> NetworkRefreshRequests<T> {
    /// The newest request binding, once per run of requests;
    /// `None` once the sender is gone.
    async fn next(&mut self) -> Option<T> {
        loop {
            self.0.changed().await.ok()?;
            let requested = *self.0.borrow_and_update();
            if requested.is_some() {
                return requested;
            }
        }
    }
}

/// The production watch actor awaits the active refresh before taking the
/// newest trailing request. Failure never manufactures another request; the
/// runtime's bounded retry wake follows the same path as any new dirty hint.
pub(crate) async fn run_network_refresh<T: Copy, F, Fut>(
    receiver: watch::Receiver<Option<T>>,
    mut refresh: F,
) where
    F: FnMut(T) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut requests = NetworkRefreshRequests(receiver);
    while let Some(binding) = requests.next().await {
        refresh(binding).await;
    }
}

/// What the latency trace tells of one batch (see `crate::latency_trace`):
/// its sequences, and from its first invalidation to its emission.
struct BatchTrace {
    received: Instant,
    first_sequence: u64,
    last_sequence: u64,
    events: usize,
}

impl BatchTrace {
    fn new(received: Instant, batch: &InvalidationBatch) -> Self {
        let (first_sequence, last_sequence) = batch.sequence_range();
        Self {
            received,
            first_sequence,
            last_sequence,
            events: batch.event_count,
        }
    }

    /// Writes the batch's line: `batch_us` from its first invalidation to
    /// the account check, `apply_us` for the check itself, which waits for
    /// `operations` only when `serialized`.
    fn emitted(&self, revision: u64, prepared: &PreparedInvalidation, applying: Option<Instant>) {
        let applying = applying.unwrap_or(self.received);
        tracing::info!(
            target: "hub_latency",
            revision,
            first_seq = self.first_sequence,
            last_seq = self.last_sequence,
            events = self.events,
            full = prepared.full_cause.is_some(),
            serialized = prepared.serialize,
            scopes = prepared.scopes.len(),
            batch_us = latency_trace::micros(self.received, applying),
            apply_us = latency_trace::micros(applying, Instant::now()),
            "inval.emit"
        );
    }
}

/// The newest revision any event told; a failed command that moved nothing past it tells nothing.
static LAST_EMITTED_REVISION: AtomicU64 = AtomicU64::new(0);

/// Starts the next account's revisions from zero: its numbers know nothing of
/// the account that just ended.
pub(crate) fn forget_process_state() {
    LAST_EMITTED_REVISION.store(0, Ordering::Release);
}

#[cfg(test)]
pub(crate) fn last_emitted_revision_for_test() -> u64 {
    LAST_EMITTED_REVISION.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn set_last_emitted_revision_for_test(revision: u64) {
    LAST_EMITTED_REVISION.store(revision, Ordering::Release);
}

#[cfg(feature = "gui")]
/// A full event for a local command's result or state change ([`FullCause::Command`]).
pub(crate) fn emit_full(app: &AppHandle, state: &crate::state::DesktopState, revision: u64) {
    emit(
        app,
        state.event_session_id(),
        AppInvalidatedEvent {
            revision,
            account_id: state
                .event_account_id()
                .map(|account_id| encode_id(account_id.as_bytes())),
            session_id: state.event_session_id(),
            full: true,
            full_cause: Some(FullCause::Command),
            scopes: Vec::new(),
        },
    );
}

#[cfg(feature = "gui")]
/// A failed command's full event, only when the revision moved past every event told: an error
/// that changed nothing sends the frontend nothing to read again.
pub(crate) fn emit_full_if_moved(
    app: &AppHandle,
    state: &crate::state::DesktopState,
    revision: u64,
) {
    if revision > LAST_EMITTED_REVISION.load(Ordering::Acquire) {
        emit_full(app, state, revision);
    }
}

#[cfg(feature = "gui")]
/// A local command's own change, named by the scopes it changed: a DM command's conversation and
/// delivery. Nothing is told without a signed-in account (such a command fails before changing).
pub(crate) fn emit_command_scopes(
    app: &AppHandle,
    state: &crate::state::DesktopState,
    revision: u64,
    scopes: Vec<InvalidationScope>,
) {
    let Some(account_id) = state.event_account_id() else {
        return;
    };
    emit(
        app,
        state.event_session_id(),
        AppInvalidatedEvent {
            revision,
            account_id: Some(encode_id(account_id.as_bytes())),
            session_id: state.event_session_id(),
            full: false,
            full_cause: None,
            scopes,
        },
    );
}

#[cfg(feature = "gui")]
fn emit(app: &AppHandle, session_id: u64, event: AppInvalidatedEvent) {
    LAST_EMITTED_REVISION.fetch_max(event.revision, Ordering::AcqRel);
    crate::account_events::emit_account(app, session_id, STATE_CHANGED_EVENT, event);
}

#[derive(Default)]
pub(crate) struct InvalidationBatch {
    pub(crate) event_count: usize,
    /// Invalidations were lost before or inside this batch (a lagged receiver, a skipped sequence).
    pub(crate) full: bool,
    invalidations: Vec<StateInvalidation>,
}

impl InvalidationBatch {
    pub(crate) fn new(full: bool) -> Self {
        Self {
            full,
            ..Self::default()
        }
    }

    /// Whether this batch may change who is in a friends-only audience: the
    /// account's contacts or a Space's membership. Presence changes do not
    /// change the audience; the desktop recomputes before the batch goes on.
    pub(crate) fn activity_audience_changed(&self) -> bool {
        self.full
            || self.invalidations.iter().any(|invalidation| {
                invalidation.scopes.as_slice().iter().any(|scope| {
                    matches!(
                        scope,
                        StateInvalidationScope::AccountProjection
                            | StateInvalidationScope::ContactProfiles
                            | StateInvalidationScope::SpaceList
                            | StateInvalidationScope::Space { .. }
                            | StateInvalidationScope::SpaceMember { .. }
                    )
                })
            })
    }

    pub(crate) fn push(
        &mut self,
        invalidation: StateInvalidation,
        last_sequence: &mut Option<u64>,
    ) {
        if last_sequence.is_some_and(|last| last.checked_add(1) != Some(invalidation.sequence)) {
            self.full = true;
        }
        *last_sequence = Some(invalidation.sequence);
        self.event_count += 1;
        self.invalidations.push(invalidation);
    }

    /// The sequences of the batch's first and last invalidations.
    fn sequence_range(&self) -> (u64, u64) {
        let first = self.invalidations.first().map_or(0, |item| item.sequence);
        let last = self.invalidations.last().map_or(0, |item| item.sequence);
        (first, last)
    }

    pub(crate) fn prepare_for(self, account_id: AccountId) -> Option<PreparedInvalidation> {
        let mut scopes = BTreeSet::new();
        let mut member_profiles: BTreeMap<RoomId, BTreeSet<AccountId>> = BTreeMap::new();
        let mut members: BTreeMap<RoomId, BTreeSet<AccountId>> = BTreeMap::new();
        let mut mentions = BTreeSet::new();
        let mut threads = BTreeMap::new();
        let mut matched = false;
        let mut full_cause = self.full.then_some(FullCause::Lag);
        let mut refresh_network = full_cause.is_some();
        for invalidation in self
            .invalidations
            .into_iter()
            .filter(|invalidation| invalidation.account_id == account_id)
        {
            matched = true;
            for scope in invalidation.scopes.as_ref() {
                refresh_network |= matches!(scope, StateInvalidationScope::NetworkRoutes);
                if let StateInvalidationScope::SpaceMemberProfile {
                    room_id,
                    account_id,
                } = *scope
                {
                    member_profiles
                        .entry(room_id)
                        .or_default()
                        .insert(account_id);
                    continue;
                }
                if let StateInvalidationScope::SpaceMember {
                    room_id,
                    account_id,
                } = *scope
                {
                    members.entry(room_id).or_default().insert(account_id);
                    continue;
                }
                if let StateInvalidationScope::SpaceChannelMention {
                    room_id,
                    channel_id,
                } = *scope
                {
                    mentions.insert((room_id, channel_id));
                    continue;
                }
                if let StateInvalidationScope::SpaceThreadActivity {
                    room_id,
                    channel_id,
                    thread,
                    mention,
                } = *scope
                {
                    *threads
                        .entry((room_id, channel_id, thread))
                        .or_insert(false) |= mention;
                    continue;
                }
                if let Some(visible) = map_scope(*scope) {
                    scopes.insert(visible);
                }
            }
        }
        if !matched && full_cause.is_none() {
            return None;
        }
        // B5: a channel with a new mention is named once, as mentioning the reader.
        for (room_id, channel_id) in mentions {
            let space_id = encode_id(room_id.as_bytes());
            let channel_id = encode_id(channel_id.as_bytes());
            scopes.remove(&InvalidationScope::SpaceChannel {
                space_id: space_id.clone(),
                channel_id: channel_id.clone(),
                mentions_reader: false,
            });
            scopes.insert(InvalidationScope::SpaceChannel {
                space_id,
                channel_id,
                mentions_reader: true,
            });
        }
        // A followed thread is named once, mentioning the reader when any of its messages did.
        for ((room_id, channel_id, thread), mention) in threads {
            scopes.insert(InvalidationScope::SpaceThread {
                space_id: encode_id(room_id.as_bytes()),
                channel_id: encode_id(channel_id.as_bytes()),
                thread: encode_id(thread.as_bytes()),
                mention,
            });
        }
        // One scope per Space however many of its cards changed (G7-01).
        for (room_id, accounts) in member_profiles {
            let account_ids = (accounts.len() <= MAX_MEMBER_PROFILE_ACCOUNTS).then(|| {
                accounts
                    .iter()
                    .map(|account_id| encode_id(account_id.as_bytes()))
                    .collect()
            });
            scopes.insert(InvalidationScope::SpaceMemberProfiles {
                space_id: encode_id(room_id.as_bytes()),
                account_ids,
            });
        }
        // B4: one scope per Space however many of its members changed.
        for (room_id, accounts) in members {
            let account_ids = (accounts.len() <= MAX_MEMBER_PROFILE_ACCOUNTS).then(|| {
                accounts
                    .iter()
                    .map(|account_id| encode_id(account_id.as_bytes()))
                    .collect()
            });
            scopes.insert(InvalidationScope::SpaceMembers {
                space_id: encode_id(room_id.as_bytes()),
                account_ids,
            });
        }
        if scopes.len() > MAX_TAURI_INVALIDATION_SCOPES {
            full_cause = full_cause.or(Some(FullCause::Overflow));
            refresh_network = true;
            scopes.clear();
        }
        let serialize = full_cause.is_some() || !scopes.iter().all(is_query_scope);
        Some(PreparedInvalidation {
            full_cause,
            refresh_network,
            serialize,
            scopes: scopes.into_iter().collect(),
        })
    }
}

pub(crate) struct PreparedInvalidation {
    /// Set when the event goes out full; `Lag` wins over `Overflow`.
    pub(crate) full_cause: Option<FullCause>,
    pub(crate) refresh_network: bool,
    /// MC3 F1-b: this batch goes out only after the operations in flight
    /// (`DesktopState::apply_state_invalidation`): it is full, or names a
    /// scope whose frontend reader compares revisions -- the snapshot's
    /// account, or a direct conversation, activity or delivery, whose pages
    /// read their data before their revision. A batch of Space scopes alone
    /// never waits.
    pub(crate) serialize: bool,
    pub(crate) scopes: Vec<InvalidationScope>,
}

/// Whether the frontend reads `scope` only through the scoped Space
/// queries, which refetch without comparing revisions (MC3 F1-b).
fn is_query_scope(scope: &InvalidationScope) -> bool {
    matches!(
        scope,
        InvalidationScope::SpaceList
            | InvalidationScope::DmHistory
            | InvalidationScope::ProfilePhoto { .. }
            | InvalidationScope::Space { .. }
            | InvalidationScope::SpaceChannel { .. }
            | InvalidationScope::SpacePresence { .. }
            | InvalidationScope::SpaceMemberProfiles { .. }
            | InvalidationScope::SpaceMembers { .. }
            | InvalidationScope::SpaceRoles { .. }
            | InvalidationScope::SpaceChannels { .. }
            | InvalidationScope::SpaceModeration { .. }
            | InvalidationScope::SpaceReports { .. }
            | InvalidationScope::MessageClock
            | InvalidationScope::Mirror
    )
}

fn map_scope(scope: StateInvalidationScope) -> Option<InvalidationScope> {
    Some(match scope {
        StateInvalidationScope::NetworkRoutes => return None,
        StateInvalidationScope::AccountProjection => InvalidationScope::Account,
        StateInvalidationScope::ProfilePhoto { account_id } => InvalidationScope::ProfilePhoto {
            account_id: encode_id(account_id.as_bytes()),
        },
        StateInvalidationScope::DmHistory
        | StateInvalidationScope::DmHistoryPeerReady { .. }
        | StateInvalidationScope::DmHistoryShare { .. } => InvalidationScope::DmHistory,
        StateInvalidationScope::Conversation { peer_account_id } => {
            InvalidationScope::Conversation {
                peer_account_id: encode_id(peer_account_id.as_bytes()),
            }
        }
        StateInvalidationScope::Activity => InvalidationScope::Activity,
        StateInvalidationScope::Delivery {
            peer_account_id,
            delivery_id,
        } => InvalidationScope::Delivery {
            peer_account_id: encode_id(peer_account_id.as_bytes()),
            delivery_id: encode_id(delivery_id.as_bytes()),
        },
        StateInvalidationScope::SpaceList => InvalidationScope::SpaceList,
        StateInvalidationScope::SpacesDashboard => InvalidationScope::SpacesDashboard,
        StateInvalidationScope::SpaceDashboard { room_id } => InvalidationScope::SpaceDashboard {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::Space { room_id } => InvalidationScope::Space {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceReports { room_id } => InvalidationScope::SpaceReports {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        } => InvalidationScope::SpaceChannel {
            space_id: encode_id(room_id.as_bytes()),
            channel_id: encode_id(channel_id.as_bytes()),
            mentions_reader: false,
        },
        StateInvalidationScope::SpacePresence { room_id } => InvalidationScope::SpacePresence {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceRoles { room_id } => InvalidationScope::SpaceRoles {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceChannels { room_id } => InvalidationScope::SpaceChannels {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::SpaceModeration { room_id } => InvalidationScope::SpaceModeration {
            space_id: encode_id(room_id.as_bytes()),
        },
        StateInvalidationScope::MessageClock => InvalidationScope::MessageClock,
        StateInvalidationScope::Mirror => InvalidationScope::Mirror,
        StateInvalidationScope::BackupBuddies => InvalidationScope::Account,
        StateInvalidationScope::ContactProfiles => InvalidationScope::Account,
        // Folded per Space, channel or thread by `InvalidationBatch::prepare_for`.
        StateInvalidationScope::SpaceMemberProfile { .. }
        | StateInvalidationScope::SpaceMember { .. }
        | StateInvalidationScope::SpaceThreadActivity { .. }
        | StateInvalidationScope::SpaceChannelMention { .. } => return None,
    })
}

#[cfg(feature = "gui")]
/// Separate transient cause event; the fresh readonly query repairs missed events.
fn spawn_device_revocations(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let mut events = state.subscribe_device_revocation();
    runtime.spawn("device-revocations", async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    // An event queued before a device/account transition is never attributed to the new one.
                    if let Ok(current) = state.current_device_revocation().await
                        && current == event
                        && current.revoked
                    {
                        crate::account_events::emit_account(
                            &app,
                            state.event_session_id(),
                            "current-device-revoked",
                            current.clone(),
                        );
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use hub_app::BoundedInvalidationScopes;
    use hub_core::ids::{DeliveryId, RoomChannelId, RoomId, RoomOperationId};

    use crate::state::DesktopState;

    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    #[test]
    fn photo_availability_targets_one_owner_without_snapshot_or_network_refresh() {
        let local = account(1);
        let owner = account(2);
        let mut sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                local,
                [StateInvalidationScope::ProfilePhoto { account_id: owner }],
            ),
            &mut sequence,
        );
        let prepared = batch.prepare_for(local).unwrap();
        assert!(!prepared.serialize);
        assert!(!prepared.refresh_network);
        assert_eq!(prepared.full_cause, None);
        assert_eq!(
            prepared.scopes,
            vec![InvalidationScope::ProfilePhoto {
                account_id: encode_id(owner.as_bytes()),
            }]
        );
        assert_eq!(
            serde_json::to_value(&prepared.scopes[0]).unwrap(),
            serde_json::json!({
                "kind": "profilePhoto",
                "accountId": encode_id(owner.as_bytes()),
            })
        );
    }

    fn event(
        sequence: u64,
        account_id: AccountId,
        scopes: impl IntoIterator<Item = StateInvalidationScope>,
    ) -> StateInvalidation {
        StateInvalidation {
            sequence,
            account_id,
            scopes: BoundedInvalidationScopes::try_from_scopes(scopes).unwrap(),
        }
    }

    #[test]
    fn membership_and_contact_batches_refresh_the_activity_audience() {
        let account_id = account(1);
        let room_id = RoomId::from_bytes([3; 32]);
        for scope in [
            StateInvalidationScope::SpaceMember {
                room_id,
                account_id: account(2),
            },
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::ContactProfiles,
        ] {
            let mut batch = InvalidationBatch::new(false);
            batch.push(event(1, account_id, [scope]), &mut None);
            assert!(batch.activity_audience_changed());
        }

        let mut conversation = InvalidationBatch::new(false);
        conversation.push(
            event(
                1,
                account_id,
                [StateInvalidationScope::Conversation {
                    peer_account_id: account(2),
                }],
            ),
            &mut None,
        );
        assert!(!conversation.activity_audience_changed());
    }

    /// B5: a channel whose change includes a new mention of the reader is named once, as
    /// mentioning the reader; the others stay plain, and the flag serializes only when true.
    #[test]
    fn a_channel_mention_marks_its_channel_scope_once() {
        let account_id = account(1);
        let room_id = RoomId::from_bytes([3; 32]);
        let mentioned = RoomChannelId::from_bytes([4; RoomChannelId::BYTE_LEN]);
        let plain = RoomChannelId::from_bytes([5; RoomChannelId::BYTE_LEN]);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                account_id,
                [
                    StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id: mentioned,
                    },
                    StateInvalidationScope::SpaceChannelMention {
                        room_id,
                        channel_id: mentioned,
                    },
                    StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id: plain,
                    },
                ],
            ),
            &mut last_sequence,
        );
        let prepared = batch.prepare_for(account_id).unwrap();
        let space_id = encode_id(room_id.as_bytes());
        let expected = [
            InvalidationScope::SpaceChannel {
                space_id: space_id.clone(),
                channel_id: encode_id(mentioned.as_bytes()),
                mentions_reader: true,
            },
            InvalidationScope::SpaceChannel {
                space_id,
                channel_id: encode_id(plain.as_bytes()),
                mentions_reader: false,
            },
        ];
        let mut scopes = prepared.scopes.clone();
        scopes.sort();
        let mut sorted = expected.to_vec();
        sorted.sort();
        assert_eq!(scopes, sorted);
        let json = serde_json::to_value(&prepared.scopes).unwrap();
        let flagged = json
            .as_array()
            .unwrap()
            .iter()
            .filter(|scope| scope.get("mentionsReader") == Some(&serde_json::json!(true)))
            .count();
        assert_eq!(flagged, 1);
        assert_eq!(
            json.as_array()
                .unwrap()
                .iter()
                .filter(|scope| scope.get("mentionsReader").is_none())
                .count(),
            1
        );
    }

    /// A plain arrival and a mention in one followed thread are one scope that mentions the
    /// reader, whichever came first; another thread of the channel stays plain.
    #[test]
    fn a_thread_mention_marks_its_thread_scope_once() {
        let account_id = account(1);
        let room_id = RoomId::from_bytes([3; 32]);
        let channel_id = RoomChannelId::from_bytes([4; RoomChannelId::BYTE_LEN]);
        let activity = |thread: u8, mention| StateInvalidationScope::SpaceThreadActivity {
            room_id,
            channel_id,
            thread: RoomOperationId::from_bytes([thread; 32]),
            mention,
        };
        let scope = |thread: u8, mention| InvalidationScope::SpaceThread {
            space_id: encode_id(room_id.as_bytes()),
            channel_id: encode_id(channel_id.as_bytes()),
            thread: encode_id(&[thread; 32]),
            mention,
        };
        for mention_first in [false, true] {
            let mut last_sequence = None;
            let mut batch = InvalidationBatch::new(false);
            batch.push(
                event(
                    1,
                    account_id,
                    [activity(6, mention_first), activity(7, false)],
                ),
                &mut last_sequence,
            );
            batch.push(
                event(2, account_id, [activity(6, !mention_first)]),
                &mut last_sequence,
            );
            let prepared = batch.prepare_for(account_id).unwrap();
            assert_eq!(prepared.scopes, [scope(6, true), scope(7, false)]);
        }
    }

    #[test]
    fn batch_deduplicates_scopes_and_classifies_network_refresh() {
        let account_id = account(1);
        let peer_account_id = account(2);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                account_id,
                [
                    StateInvalidationScope::AccountProjection,
                    StateInvalidationScope::Conversation { peer_account_id },
                ],
            ),
            &mut last_sequence,
        );
        batch.push(
            event(
                2,
                account_id,
                [
                    StateInvalidationScope::NetworkRoutes,
                    StateInvalidationScope::Conversation { peer_account_id },
                ],
            ),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(account_id).unwrap();
        assert_eq!(prepared.full_cause, None);
        assert!(prepared.refresh_network);
        assert!(prepared.serialize);
        assert_eq!(
            prepared.scopes,
            [
                InvalidationScope::Account,
                InvalidationScope::Conversation {
                    peer_account_id: encode_id(peer_account_id.as_bytes()),
                },
            ]
        );
    }

    #[test]
    fn route_only_wake_requests_reconciliation_without_account_snapshot_work() {
        let local = account(1);
        let mut sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(1, local, [StateInvalidationScope::NetworkRoutes]),
            &mut sequence,
        );
        let prepared = batch.prepare_for(local).unwrap();
        assert!(prepared.refresh_network);
        assert_eq!(prepared.full_cause, None);
        assert!(!prepared.serialize);
        assert!(prepared.scopes.is_empty());
    }

    #[test]
    fn route_wake_preserves_a_real_conversation_invalidation_in_the_same_batch() {
        let local = account(1);
        let peer = account(2);
        let mut sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                local,
                [
                    StateInvalidationScope::NetworkRoutes,
                    StateInvalidationScope::Conversation {
                        peer_account_id: peer,
                    },
                ],
            ),
            &mut sequence,
        );
        let prepared = batch.prepare_for(local).unwrap();
        assert!(prepared.refresh_network);
        assert!(prepared.serialize);
        assert_eq!(prepared.full_cause, None);
        assert_eq!(
            prepared.scopes,
            vec![InvalidationScope::Conversation {
                peer_account_id: encode_id(peer.as_bytes()),
            }]
        );
    }

    #[test]
    fn sequence_gap_becomes_full_and_previous_account_scopes_are_discarded() {
        let previous = account(3);
        let current = account(4);
        let mut last_sequence = Some(4);
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(6, previous, [StateInvalidationScope::Activity]),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(current).unwrap();
        assert_eq!(prepared.full_cause, Some(FullCause::Lag));
        assert!(prepared.refresh_network);
        assert!(prepared.serialize);
        assert!(prepared.scopes.is_empty());
    }

    #[test]
    fn profile_only_batch_does_not_refresh_network() {
        let account_id = account(5);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(1, account_id, [StateInvalidationScope::AccountProjection]),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(account_id).unwrap();
        assert!(!prepared.refresh_network);
        assert!(prepared.serialize);
        assert_eq!(prepared.scopes, [InvalidationScope::Account]);
    }

    /// MC3 F1-b: a batch of Space scopes alone neither waits for account
    /// operations nor asks for a network refresh.
    #[test]
    fn space_scopes_are_emitted_without_serializing() {
        let account_id = account(10);
        let room_id = RoomId::from_bytes([13; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([14; RoomChannelId::BYTE_LEN]);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                account_id,
                [
                    StateInvalidationScope::SpaceList,
                    StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id,
                    },
                ],
            ),
            &mut last_sequence,
        );
        batch.push(
            event(
                2,
                account_id,
                [
                    StateInvalidationScope::Space { room_id },
                    StateInvalidationScope::SpaceReports { room_id },
                ],
            ),
            &mut last_sequence,
        );
        assert_eq!(batch.sequence_range(), (1, 2));

        let prepared = batch.prepare_for(account_id).unwrap();
        assert_eq!(prepared.full_cause, None);
        assert!(!prepared.refresh_network);
        assert!(!prepared.serialize);
        assert_eq!(prepared.scopes.len(), 4);
    }

    /// MC3 F1-b: a direct conversation's page reads its data before its
    /// revision, so a batch naming one still waits for the operations in
    /// flight, Space scopes beside it or not.
    #[test]
    fn conversation_scopes_still_serialize() {
        let account_id = account(15);
        let peer_account_id = account(16);
        let room_id = RoomId::from_bytes([17; RoomId::BYTE_LEN]);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                account_id,
                [
                    StateInvalidationScope::Conversation { peer_account_id },
                    StateInvalidationScope::Space { room_id },
                ],
            ),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(account_id).unwrap();
        assert_eq!(prepared.full_cause, None);
        assert!(!prepared.refresh_network);
        assert!(prepared.serialize);
    }

    /// MC3 F1-b: refresh requests coalesce -- a run of them is served once,
    /// for the newest account asked -- and end with their sender.
    #[tokio::test]
    async fn network_refresh_requests_coalesce() {
        let (sender, receiver) = watch::channel(None);
        let mut requests = NetworkRefreshRequests(receiver);
        sender.send_replace(Some(account(11)));
        sender.send_replace(Some(account(12)));
        assert_eq!(requests.next().await, Some(account(12)));
        let idle = tokio::time::timeout(Duration::from_millis(20), requests.next()).await;
        assert!(idle.is_err(), "a served run must not be served again");
        sender.send_replace(Some(account(12)));
        assert_eq!(requests.next().await, Some(account(12)));
        drop(sender);
        assert_eq!(requests.next().await, None);
    }

    #[tokio::test]
    async fn route_refresh_actor_runs_one_active_and_latest_generation_trailing() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let (sender, receiver) = watch::channel(None);
        let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
        let releases = Arc::new(tokio::sync::Semaphore::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let worker = tokio::spawn({
            let releases = Arc::clone(&releases);
            let active = Arc::clone(&active);
            let maximum = Arc::clone(&maximum);
            async move {
                run_network_refresh(receiver, move |binding: (AccountId, u64)| {
                    let releases = Arc::clone(&releases);
                    let active = Arc::clone(&active);
                    let maximum = Arc::clone(&maximum);
                    let started = started.clone();
                    async move {
                        let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                        maximum.fetch_max(count, Ordering::SeqCst);
                        started.send(binding).unwrap();
                        releases.acquire().await.unwrap().forget();
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                })
                .await;
            }
        });
        sender.send_replace(Some((account(1), 1)));
        assert_eq!(starts.recv().await, Some((account(1), 1)));
        for generation in 2..=64 {
            sender.send_replace(Some((account(2), generation)));
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), starts.recv())
                .await
                .is_err()
        );
        assert_eq!(active.load(Ordering::SeqCst), 1);
        releases.add_permits(1);
        assert_eq!(starts.recv().await, Some((account(2), 64)));
        assert_eq!(maximum.load(Ordering::SeqCst), 1);
        // A change during the trailing execution itself must not be lost.
        sender.send_replace(Some((account(2), 65)));
        releases.add_permits(1);
        assert_eq!(starts.recv().await, Some((account(2), 65)));
        drop(sender);
        releases.add_permits(1);
        worker.await.unwrap();
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(maximum.load(Ordering::SeqCst), 1);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn unsuccessful_route_refresh_actor_waits_for_a_new_bounded_retry_wake() {
        let directory = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        state.create_account().await.unwrap();
        let current = state.event_account_id().unwrap();
        let (sender, receiver) = watch::channel(None);
        let (attempted, mut attempts) = tokio::sync::mpsc::unbounded_channel();
        let worker = tokio::spawn(async move {
            run_network_refresh(receiver, move |account_id| {
                let state = std::sync::Arc::clone(&state);
                let attempted = attempted.clone();
                async move {
                    let result = state.refresh_network_after_invalidation(account_id).await;
                    attempted.send((account_id, result.is_some())).unwrap();
                }
            })
            .await;
        });
        sender.send_replace(Some(account(222)));
        assert_eq!(attempts.recv().await, Some((account(222), false)));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), attempts.recv())
                .await
                .is_err()
        );
        sender.send_replace(Some(account(223)));
        sender.send_replace(Some(current));
        // The current account is served, but its unchanged report emits no revision.
        assert_eq!(attempts.recv().await, Some((current, false)));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), attempts.recv())
                .await
                .is_err()
        );
        drop(sender);
        worker.await.unwrap();
    }

    #[test]
    fn previous_account_event_without_loss_is_rejected() {
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(1, account(6), [StateInvalidationScope::Activity]),
            &mut last_sequence,
        );
        assert!(batch.prepare_for(account(7)).is_none());
    }

    #[test]
    fn event_dto_contains_only_revision_account_full_and_scoped_ids() {
        let account_id = account(7);
        let peer_account_id = account(8);
        let delivery_id = DeliveryId::from_bytes([9; DeliveryId::BYTE_LEN]);
        let room_id = RoomId::from_bytes([10; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([11; RoomChannelId::BYTE_LEN]);
        let encoded = serde_json::to_value(AppInvalidatedEvent {
            revision: 12,
            account_id: Some(encode_id(account_id.as_bytes())),
            session_id: 13,
            full: false,
            full_cause: None,
            scopes: vec![
                InvalidationScope::Delivery {
                    peer_account_id: encode_id(peer_account_id.as_bytes()),
                    delivery_id: encode_id(delivery_id.as_bytes()),
                },
                InvalidationScope::SpaceChannel {
                    space_id: encode_id(room_id.as_bytes()),
                    channel_id: encode_id(channel_id.as_bytes()),
                    mentions_reader: false,
                },
            ],
        })
        .unwrap();

        assert_eq!(
            encoded,
            serde_json::json!({
                "revision": 12,
                "accountId": encode_id(account_id.as_bytes()),
                "sessionId": 13,
                "full": false,
                "fullCause": null,
                "scopes": [
                    {
                        "kind": "delivery",
                        "peerAccountId": encode_id(peer_account_id.as_bytes()),
                        "deliveryId": encode_id(delivery_id.as_bytes()),
                    },
                    {
                        "kind": "spaceChannel",
                        "spaceId": encode_id(room_id.as_bytes()),
                        "channelId": encode_id(channel_id.as_bytes()),
                    },
                ],
            })
        );
    }

    /// G7-01: a batch's changed member cards reach the frontend as one scope per Space naming
    /// their rows, or none past the bound, and never as the Space's general scope.
    #[test]
    fn member_cards_fold_into_one_scope_per_space() {
        let local = account(9);
        let busy = RoomId::from_bytes([12; RoomId::BYTE_LEN]);
        let quiet = RoomId::from_bytes([13; RoomId::BYTE_LEN]);
        let card = |room_id, byte: u8| StateInvalidationScope::SpaceMemberProfile {
            room_id,
            account_id: AccountId::from_bytes([byte; AccountId::BYTE_LEN]),
        };
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(1, local, [card(quiet, 2), card(quiet, 1)]),
            &mut last_sequence,
        );
        batch.push(event(2, local, [card(quiet, 2)]), &mut last_sequence);
        let mut sequence = 3;
        for chunk in (0..=u8::try_from(MAX_MEMBER_PROFILE_ACCOUNTS).unwrap())
            .collect::<Vec<_>>()
            .chunks(hub_app::MAX_STATE_INVALIDATION_SCOPES)
        {
            batch.push(
                event(sequence, local, chunk.iter().map(|byte| card(busy, *byte))),
                &mut last_sequence,
            );
            sequence += 1;
        }

        let prepared = batch.prepare_for(local).unwrap();
        assert_eq!(prepared.full_cause, None);
        assert!(!prepared.serialize);
        assert_eq!(
            serde_json::to_value(&prepared.scopes).unwrap(),
            serde_json::json!([
                {
                    "kind": "spaceMemberProfiles",
                    "spaceId": encode_id(busy.as_bytes()),
                    "accountIds": null,
                },
                {
                    "kind": "spaceMemberProfiles",
                    "spaceId": encode_id(quiet.as_bytes()),
                    "accountIds": [
                        encode_id(&[1; AccountId::BYTE_LEN]),
                        encode_id(&[2; AccountId::BYTE_LEN]),
                    ],
                },
            ])
        );
    }

    /// Plan slice S44f: a presence change reaches the frontend as its own
    /// Space scope.
    #[test]
    fn space_presence_maps_to_its_own_scope() {
        let account_id = account(9);
        let room_id = RoomId::from_bytes([12; RoomId::BYTE_LEN]);
        let mut last_sequence = None;
        let mut batch = InvalidationBatch::new(false);
        batch.push(
            event(
                1,
                account_id,
                [StateInvalidationScope::SpacePresence { room_id }],
            ),
            &mut last_sequence,
        );

        let prepared = batch.prepare_for(account_id).unwrap();
        assert_eq!(prepared.full_cause, None);
        assert!(!prepared.refresh_network);
        assert!(!prepared.serialize);
        assert_eq!(
            serde_json::to_value(&prepared.scopes).unwrap(),
            serde_json::json!([
                { "kind": "spacePresence", "spaceId": encode_id(room_id.as_bytes()) },
            ])
        );
    }

    #[test]
    fn pre_account_full_event_uses_session_binding_without_fabricating_account() {
        let encoded = serde_json::to_value(AppInvalidatedEvent {
            revision: 2,
            account_id: None,
            session_id: 3,
            full: true,
            full_cause: Some(FullCause::Command),
            scopes: Vec::new(),
        })
        .unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "revision": 2,
                "accountId": null,
                "sessionId": 3,
                "full": true,
                "fullCause": "command",
                "scopes": [],
            })
        );
    }

    #[test]
    fn full_cause_names_what_made_the_event_full() {
        let local = account(1);

        let mut sequence = None;
        let mut lagged = InvalidationBatch::new(true);
        lagged.push(
            event(1, local, [StateInvalidationScope::Activity]),
            &mut sequence,
        );
        assert_eq!(
            lagged.prepare_for(local).unwrap().full_cause,
            Some(FullCause::Lag)
        );

        let mut sequence = None;
        let mut overflowing = InvalidationBatch::new(false);
        for index in 0..=MAX_TAURI_INVALIDATION_SCOPES as u64 {
            overflowing.push(
                event(
                    index + 1,
                    local,
                    [StateInvalidationScope::Conversation {
                        peer_account_id: account(index as u8 + 2),
                    }],
                ),
                &mut sequence,
            );
        }
        let prepared = overflowing.prepare_for(local).unwrap();
        assert_eq!(prepared.full_cause, Some(FullCause::Overflow));
        assert!(prepared.scopes.is_empty());

        let mut sequence = None;
        let mut within = InvalidationBatch::new(false);
        within.push(
            event(1, local, [StateInvalidationScope::Activity]),
            &mut sequence,
        );
        assert_eq!(within.prepare_for(local).unwrap().full_cause, None);
    }

    #[test]
    fn reporting_scope_serializes_without_broadening_to_space() {
        let scope = map_scope(StateInvalidationScope::SpaceReports {
            room_id: RoomId::from_bytes([1; 32]),
        })
        .unwrap();
        let value = serde_json::to_value(scope).unwrap();
        assert_eq!(value["kind"], "spaceReports");
        assert_eq!(value["spaceId"], "01".repeat(32));
    }

    /// P2: the page moved on to another session, so the old account's event is not sent.
    #[test]
    fn an_event_of_the_previous_session_is_dropped_after_the_page_moves_on() {
        use crate::account_host::AccountHost;

        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let slot = crate::account_slots::SlotId::parse(&host.entries().unwrap()[0].slot).unwrap();
        let runtime = host.install(
            slot,
            DesktopState::open(Some(&root.path().join("store"))).unwrap(),
        );
        host.bind_ui();
        let session = runtime.state().event_session_id();
        let event = |revision| AppInvalidatedEvent {
            revision,
            account_id: None,
            session_id: session,
            full: true,
            full_cause: Some(FullCause::Command),
            scopes: Vec::new(),
        };
        let mut recorded = Vec::new();
        let mut record = |_: &str, event: AppInvalidatedEvent| recorded.push(event);
        crate::account_events::emit_if_heard(
            host.ui_session(),
            session,
            STATE_CHANGED_EVENT,
            event(1),
            &mut record,
        );
        host.set_ui_session_for_test(session + 1);
        crate::account_events::emit_if_heard(
            host.ui_session(),
            session,
            STATE_CHANGED_EVENT,
            event(2),
            &mut record,
        );
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].revision, 1);
    }
}
