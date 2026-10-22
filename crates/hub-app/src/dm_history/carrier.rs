//! The authoring side of the sibling mailbox carrier (P-SIBLING-MAILBOX-CARRIER, section 3).
//!
//! A DM change this device authored -- a sent DM, an edit, a delete, an own reaction, a read
//! marker or a clear -- notes a carrier intent in the write that makes it, while the current own
//! manifest lists another active device ([`has_other_active_device`], [`carries_to_siblings`]).
//! This worker turns an intent that a sibling did not confirm over live DM history within the
//! grace ([`CARRIER_GRACE_MS`]) into one ordinary packet sealed to the own account, with key slots
//! for exactly the siblings that still lack the row (never this device), and submits it to the
//! account's own mailbox inbox ([`OwnMailboxTarget`]). A sibling admits it with the live path's
//! code (SC3).
//!
//! What a sibling holds is the in-memory [`SiblingConfirmations`] map: the DM history session
//! records each sibling's durable cursor in this device's log, from its Wants and from a converged
//! session. An intent is settled (compare-and-delete) once the mailbox accepted its copy, its
//! subject's log row moved on, or no current sibling lacks it. Submits are paced to
//! [`PACE_SUBMITS`] per [`PACE_WINDOW`], a failure backs off from 1 s doubling to 300 s, and a
//! graceful stop spends at most [`SHUTDOWN_FLUSH`] submitting what is still owed.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    dm_history::{DM_SIBLING_COPY_CONTENT_TYPE, DmHistoryLogId, DmSiblingCopy},
    ids::{AccountId, DeliveryId, DeviceId, MailboxInboxId, MailboxRequestId, ManifestId},
    limits::DEFAULT_MAILBOX_COPY_TTL_MS,
    mailbox::{
        MailboxItemAuthority, MailboxSubmitRequest, MailboxSubmitRequestExt, mailbox_packet_item_id,
    },
    manifest::{ActiveDeviceEntry, DeviceManifest},
    packet::PacketEnvelope,
    push::PushWakeClass,
    sender_authority::ArtifactKind,
    wire::{
        ContentType, FriendSubmissionSecret, MailboxItemKind, MailboxOutcome, PacketKind,
        PacketNonce, PayloadClass, WireVersion,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, OsEntropy, PacketMetadata, encrypt_packet_for_devices,
};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, IrohEndpointId, MailboxClient, MailboxItemFrame,
    endpoint_addr_from_hints,
};
use hub_store::{DmSiblingCarrierIntent, LocalIdentity, MessageArchiveHistoryEntry};
use tokio::{sync::broadcast, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    CurrentManifestAuthority, HubApp, RetryPolicy, StateInvalidationScope, latency_trace::Short,
};

/// How long after an intent was written (or after the worker started, if later) it waits for live
/// sync before a mailbox copy is built.
pub(super) const CARRIER_GRACE_MS: u64 = 5_000;
/// The most intents one round looks at, oldest first.
const ROUND_INTENTS: usize = 16;
/// The most submits per [`PACE_WINDOW`]: a quarter of the mailbox's per-capability budget, which
/// the account's friends share.
pub(super) const PACE_SUBMITS: usize = 30;
pub(super) const PACE_WINDOW: Duration = Duration::from_secs(60);
/// The most a graceful stop spends submitting intents that still have unconfirmed siblings.
pub(super) const SHUTDOWN_FLUSH: Duration = Duration::from_secs(3);
/// One submit's transport bound, so a stalled mailbox cannot hold the worker.
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(30);
/// The most sibling generations the confirmation map keeps; the device cap keeps far fewer.
const MAX_CONFIRMED_SIBLINGS: usize = 32;

type SiblingKey = (DeviceId, u32);

/// Per sibling (device, generation), the highest seq of this device's history log it holds, under
/// that log's id. The DM history session writes it while serving (each Want names the sibling's
/// durable cursor; a converged session proves it holds everything through this side's Hello head);
/// the carrier worker reads it to slot only the siblings that still lack a row. In memory only:
/// after a restart nothing is confirmed until a session runs, so a copy may go out that live sync
/// would have made unnecessary, never the reverse.
#[derive(Debug, Default)]
pub(crate) struct SiblingConfirmations(Mutex<Confirmations>);

#[derive(Debug, Default)]
struct Confirmations {
    log_id: Option<DmHistoryLogId>,
    held: BTreeMap<SiblingKey, u64>,
}

impl SiblingConfirmations {
    /// `sibling` holds this device's log `log_id` through `seq`. A record under another log id
    /// than the last one starts the map over: positions in an older log say nothing of this one.
    pub(crate) fn record(&self, log_id: DmHistoryLogId, sibling: SiblingKey, seq: u64) {
        let Ok(mut state) = self.0.lock() else {
            return;
        };
        if state.log_id != Some(log_id) {
            state.log_id = Some(log_id);
            state.held.clear();
        }
        if !state.held.contains_key(&sibling) && state.held.len() >= MAX_CONFIRMED_SIBLINGS {
            let lowest = state
                .held
                .iter()
                .min_by_key(|(_, held)| **held)
                .map(|(key, _)| *key);
            if let Some(lowest) = lowest {
                state.held.remove(&lowest);
            }
        }
        let held = state.held.entry(sibling).or_insert(0);
        *held = (*held).max(seq);
    }

    /// The highest seq of log `log_id` `sibling` is known to hold, 0 for none.
    pub(crate) fn confirmed(&self, log_id: DmHistoryLogId, sibling: SiblingKey) -> u64 {
        self.0
            .lock()
            .ok()
            .filter(|state| state.log_id == Some(log_id))
            .and_then(|state| state.held.get(&sibling).copied())
            .unwrap_or(0)
    }
}

/// Whether `manifest` lists `device_id` at `generation` and at least one other active device: a
/// local DM change then notes a carrier intent (`carry_to_siblings`).
pub(crate) fn has_other_active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    generation: u32,
) -> bool {
    let devices = manifest.id_body.active_devices.as_slice();
    let own = |entry: &ActiveDeviceEntry| {
        entry.device_id == device_id && entry.device_generation == generation
    };
    devices.iter().any(own) && devices.iter().any(|entry| !own(entry))
}

/// [`has_other_active_device`] for this device of `account` by its current own manifest; false
/// when either cannot be read.
pub(crate) fn carries_to_siblings(app: &HubApp, account: AccountId) -> bool {
    let Ok(Some(identity)) = app.store().local_identity() else {
        return false;
    };
    identity.account_id() == account
        && own_authority(app, account).is_some_and(|authority| {
            has_other_active_device(
                authority.manifest(),
                identity.device_id(),
                identity.device_generation(),
            )
        })
}

/// The account's current authority, from the sync cache when it is current.
fn own_authority(app: &HubApp, account: AccountId) -> Option<Arc<CurrentManifestAuthority>> {
    match app.cached_current_authority(account) {
        Ok(Some(authority)) => Some(authority),
        _ => app.current_manifest_authority(account).ok().map(Arc::new),
    }
}

/// The account's own mailbox inbox, from its current own card: the mailbox endpoint, its hints,
/// the inbox and the account's friend submission secret. The friend target
/// (`DeliveryMailboxTarget`) refuses the own account; this one only ever names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnMailboxTarget {
    destination: IrohEndpointAddr,
    account: AccountId,
    inbox_id: MailboxInboxId,
    submission_secret: FriendSubmissionSecret,
}

impl OwnMailboxTarget {
    /// The current route of `account`, whose current manifest is `manifest`; `None` while the
    /// account has no own card, or its card names another account or another inbox than the
    /// manifest.
    pub(crate) fn current(
        app: &HubApp,
        account: AccountId,
        manifest: &DeviceManifest,
        now_ms: u64,
    ) -> Option<Self> {
        let routes = app
            .store()
            .hub_cards()
            .mailbox_poll_routes(account, now_ms)
            .ok()??;
        let card = &routes.current().unsigned;
        if card.account_id != account
            || manifest.id_body.account_id != account
            || card.mailbox_inbox_id != manifest.id_body.mailbox_inbox_id
        {
            return None;
        }
        let destination = endpoint_addr_from_hints(
            card.mailbox_service_endpoint_id,
            &card.mailbox_service_direct_addresses,
            &card.mailbox_service_relay_urls,
        )
        .ok()
        .or_else(|| {
            IrohEndpointId::from_bytes(card.mailbox_service_endpoint_id.as_bytes())
                .ok()
                .map(IrohEndpointAddr::new)
        })?;
        Some(Self {
            destination,
            account,
            inbox_id: card.mailbox_inbox_id,
            submission_secret: card.friend_submission_secret.clone(),
        })
    }
}

/// How the worker reads the wall clock that intents are stamped with.
#[derive(Clone, Copy, Debug)]
pub(super) enum CarrierClock {
    System,
    /// Tests: `wall_ms` at `at`, then following tokio's (paused) time.
    #[cfg(test)]
    Tokio {
        wall_ms: u64,
        at: Instant,
    },
}

impl CarrierClock {
    pub(super) fn now_ms(self) -> Option<u64> {
        match self {
            Self::System => u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_millis(),
            )
            .ok(),
            #[cfg(test)]
            Self::Tokio { wall_ms, at } => wall_ms.checked_add(
                u64::try_from(Instant::now().saturating_duration_since(at).as_millis()).ok()?,
            ),
        }
    }
}

/// One copy the worker handed to the mailbox, as a test hook sees it.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(super) struct SubmittedCopy {
    pub(super) envelope: PacketEnvelope,
    pub(super) destination: IrohEndpointAddr,
    pub(super) inbox_id: MailboxInboxId,
    pub(super) requested_copy_expires_at_ms: u64,
    pub(super) wake: Option<PushWakeClass>,
}

/// A test's mailbox: the outcome of one submit, `None` for a transport error.
#[cfg(test)]
pub(super) type SubmitHook = Arc<
    dyn Fn(
            SubmittedCopy,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<MailboxOutcome>> + Send>>
        + Send
        + Sync,
>;

/// What a test sets for the worker the next [`spawn`] for its app starts.
#[cfg(test)]
pub(super) struct CarrierTestConfig {
    pub(super) clock: CarrierClock,
    pub(super) hook: SubmitHook,
}

#[cfg(test)]
static TEST_CONFIGS: std::sync::OnceLock<Mutex<BTreeMap<usize, CarrierTestConfig>>> =
    std::sync::OnceLock::new();

/// Makes the next worker [`spawn`] starts for `app` use `config`.
#[cfg(test)]
pub(super) fn configure_for_test(app: &Arc<HubApp>, config: CarrierTestConfig) {
    TEST_CONFIGS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(Arc::as_ptr(app) as usize, config);
}

enum Submitter {
    Mailbox(MailboxClient),
    #[cfg(test)]
    Hook(SubmitHook),
}

/// Starts this device's carrier worker; it stops when `cancel` fires, after its shutdown flush.
pub(super) fn spawn(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    #[cfg(test)]
    let configured = TEST_CONFIGS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .remove(&(Arc::as_ptr(&app) as usize));
    #[cfg(test)]
    let (clock, submitter) = match configured {
        Some(config) => (config.clock, Submitter::Hook(config.hook)),
        None => (
            CarrierClock::System,
            Submitter::Mailbox(MailboxClient::new()),
        ),
    };
    #[cfg(not(test))]
    let (clock, submitter) = (
        CarrierClock::System,
        Submitter::Mailbox(MailboxClient::new()),
    );
    let worker = Worker {
        started_ms: clock.now_ms().unwrap_or(0),
        app,
        endpoint,
        identity,
        device,
        clock,
        submitter,
        submits: VecDeque::with_capacity(PACE_SUBMITS),
        failures: 0,
        retry_at: None,
        failed_under: None,
    };
    tokio::spawn(worker.run(cancel))
}

/// The own manifest and route a failure was met under: a change of either resets the backoff.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RouteState {
    manifest_id: Option<ManifestId>,
    route: Option<OwnMailboxTarget>,
}

/// What one round found.
enum Round {
    /// It carried or dropped an intent: another round runs now.
    Progress,
    /// Nothing is due before this instant; `None` while no intent waits.
    Wait(Option<Instant>),
    /// The pace allows the next submit at this instant.
    Paced(Instant),
    /// It failed; the backoff decides when the next one runs.
    Failed,
}

/// What became of one intent.
enum Carried {
    Settled,
    Dropped,
    Paced(Instant),
    Failed,
}

/// What a round reads once, when its first due intent needs it.
struct RoundContext {
    log_id: DmHistoryLogId,
    authority: Arc<CurrentManifestAuthority>,
    siblings: Vec<ActiveDeviceEntry>,
    route: Option<OwnMailboxTarget>,
}

#[derive(Debug, thiserror::Error)]
enum SealError {
    /// The row cannot be served, as a live page could not serve it: the copy is dropped.
    #[error(transparent)]
    History(#[from] crate::MessageHistoryError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    ContentType(#[from] hub_core::wire::ContentTypeError),
    /// Sealing failed (entropy, keys): retried with the backoff.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}

struct Worker {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    clock: CarrierClock,
    submitter: Submitter,
    /// When this worker started, by `clock`: an intent written earlier is due a grace after it.
    started_ms: u64,
    /// The last submits, at most [`PACE_SUBMITS`] within [`PACE_WINDOW`].
    submits: VecDeque<Instant>,
    failures: u32,
    retry_at: Option<Instant>,
    failed_under: Option<RouteState>,
}

async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl Worker {
    async fn run(mut self, cancel: CancellationToken) {
        let account = self.identity.account_id();
        let mut events = self.app.subscribe_state_invalidations();
        let mut events_open = true;
        let mut wake = Some(Instant::now());
        loop {
            if wake.is_some_and(|at| at <= Instant::now()) {
                wake = self.step().await;
            }
            tokio::select! {
                () = cancel.cancelled() => break,
                () = deadline(wake) => {}
                event = events.recv(), if events_open => {
                    let (changed, routes) = match event {
                        Ok(event) if event.account_id == account => {
                            let scopes = event.scopes.as_slice();
                            (
                                scopes.iter().any(|scope| matches!(scope,
                                    StateInvalidationScope::DmHistory
                                    | StateInvalidationScope::Conversation { .. }
                                    | StateInvalidationScope::Activity)),
                                scopes.iter().any(|scope| matches!(scope,
                                    StateInvalidationScope::AccountProjection
                                    | StateInvalidationScope::NetworkRoutes)),
                            )
                        }
                        Ok(_) => (false, false),
                        Err(broadcast::error::RecvError::Lagged(_)) => (true, true),
                        Err(broadcast::error::RecvError::Closed) => {
                            events_open = false;
                            (false, false)
                        }
                    };
                    if routes {
                        self.reset_if_route_changed();
                    }
                    if changed || routes {
                        wake = Some(Instant::now());
                    }
                }
            }
        }
        self.flush().await;
    }

    /// Runs a round unless the backoff holds it; returns when the next one is due.
    async fn step(&mut self) -> Option<Instant> {
        if let Some(at) = self.retry_at.filter(|at| *at > Instant::now()) {
            return Some(at);
        }
        match self.round().await {
            Round::Progress => Some(Instant::now()),
            Round::Wait(at) => at,
            Round::Paced(at) => Some(at),
            Round::Failed => Some(self.fail()),
        }
    }

    /// Carries the due intents among the oldest [`ROUND_INTENTS`], oldest first, and stops at
    /// the first route failure or at the pace; a refused or expired intent is dropped.
    async fn round(&mut self) -> Round {
        let intents = match self.app.store().message_archive().carrier_intents(
            self.identity.account_id(),
            0,
            ROUND_INTENTS,
        ) {
            Ok(intents) => intents,
            Err(error) => {
                tracing::warn!(?error, "dm sibling copy: intents unavailable");
                return Round::Failed;
            }
        };
        if intents.is_empty() {
            return Round::Wait(None);
        }
        let Some(now_ms) = self.clock.now_ms() else {
            return Round::Failed;
        };
        let mut context = None;
        let mut next_due_ms = None::<u64>;
        let mut progressed = false;
        for intent in &intents {
            let due_ms = intent
                .created_at_ms
                .max(self.started_ms)
                .saturating_add(CARRIER_GRACE_MS);
            if due_ms > now_ms {
                next_due_ms = Some(next_due_ms.map_or(due_ms, |next| next.min(due_ms)));
                continue;
            }
            match self.carry(intent, now_ms, &mut context).await {
                Carried::Settled | Carried::Dropped => progressed = true,
                Carried::Paced(at) => return Round::Paced(at),
                Carried::Failed => return Round::Failed,
            }
        }
        if progressed {
            return Round::Progress;
        }
        Round::Wait(
            next_due_ms.map(|due_ms| {
                Instant::now() + Duration::from_millis(due_ms.saturating_sub(now_ms))
            }),
        )
    }

    /// Steps 1 to 4 of the design for one intent: drop it when its row moved on or no current
    /// sibling lacks it; otherwise seal one copy slotted to those siblings and submit it.
    async fn carry(
        &mut self,
        intent: &DmSiblingCarrierIntent,
        now_ms: u64,
        context: &mut Option<RoundContext>,
    ) -> Carried {
        // Code review app-sync-dm #7: an intent past a mailbox copy's own lifetime ends. Its row
        // stays archived, and a sibling's direct history pull still brings it.
        if now_ms.saturating_sub(intent.created_at_ms) > DEFAULT_MAILBOX_COPY_TTL_MS {
            tracing::info!(
                delivery = %Short(intent.delivery_id.as_bytes()),
                "dm sibling copy: intent expired; dropped"
            );
            return self.settle(intent, Carried::Dropped);
        }
        let entry = match self
            .app
            .store()
            .message_archive()
            .carrier_entry_at(intent, now_ms)
        {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(?error, "dm sibling copy: entry unavailable");
                return Carried::Failed;
            }
        };
        let Some(entry) = entry else {
            return self.settle(intent, Carried::Dropped);
        };
        if context.is_none() {
            *context = self.context();
        }
        let Some(context) = context.as_mut() else {
            return Carried::Failed;
        };
        let targets = context
            .siblings
            .iter()
            .filter(|sibling| {
                self.app.dm_sibling_confirmations.confirmed(
                    context.log_id,
                    (sibling.device_id, sibling.device_generation),
                ) < intent.history_seq
            })
            .cloned()
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return self.settle(intent, Carried::Dropped);
        }
        if let Some(at) = self.paced() {
            return Carried::Paced(at);
        }
        if context.route.is_none() {
            context.route = OwnMailboxTarget::current(
                &self.app,
                self.identity.account_id(),
                context.authority.manifest(),
                now_ms,
            );
        }
        let Some(route) = context.route.clone() else {
            tracing::debug!("dm sibling copy: no own mailbox route");
            return Carried::Failed;
        };
        let envelope = match self.seal(intent, &entry, &context.authority, &targets, now_ms) {
            Ok(envelope) => envelope,
            Err(
                error @ (SealError::History(_)
                | SealError::Canonical(_)
                | SealError::ContentType(_)),
            ) => {
                tracing::warn!(?error, "dm sibling copy: row cannot be carried; dropped");
                return self.settle(intent, Carried::Dropped);
            }
            Err(error) => {
                tracing::warn!(?error, "dm sibling copy: sealing failed");
                return Carried::Failed;
            }
        };
        self.submits.push_back(Instant::now());
        let outcome = self.submit(&route, &envelope, now_ms).await;
        let accepted = outcome == Some(MailboxOutcome::ACCEPTED);
        tracing::info!(
            delivery = %Short(intent.delivery_id.as_bytes()),
            revision = intent.revision,
            kind = intent.subject.kind().code(),
            slots = targets.len(),
            accepted,
            transport_ok = outcome.is_some(),
            "dm sibling copy: submitted"
        );
        // A refusal is about this copy: drop it and go on with the next intent. A transport
        // failure or RETRY_LATER is about the route, and backs the round off.
        if outcome == Some(MailboxOutcome::REJECTED) {
            tracing::warn!(
                delivery = %Short(intent.delivery_id.as_bytes()),
                "dm sibling copy: the mailbox refused the copy; dropped"
            );
            return self.settle(intent, Carried::Dropped);
        }
        if !accepted {
            return Carried::Failed;
        }
        self.reset_backoff();
        self.settle(intent, Carried::Settled)
    }

    /// The current log, the own authority with this device active in it, and its siblings.
    fn context(&self) -> Option<RoundContext> {
        let (log_id, _) = self.app.store().message_archive().history_log().ok()?;
        let authority = own_authority(&self.app, self.identity.account_id())?;
        let devices = authority.manifest().id_body.active_devices.as_slice();
        let own = devices.iter().find(|entry| {
            entry.device_id == self.device.device_id()
                && entry.device_generation == self.device.generation()
        })?;
        if own.signing_public_key != self.device.signing_key().public_key()
            || own.encryption_public_key != self.device.encryption_key().public_key()
            || own.iroh_endpoint_id.as_bytes() != self.endpoint.id().as_bytes()
        {
            return None;
        }
        let siblings = devices
            .iter()
            .filter(|entry| *entry != own)
            .cloned()
            .collect();
        Some(RoundContext {
            log_id,
            authority,
            siblings,
            route: None,
        })
    }

    /// One packet to the own account: the row exactly as a live page serves it, slotted to
    /// `targets`; the delivery id is the subject's carrier id, its revision the intent's, which is
    /// also the packet sequence.
    fn seal(
        &self,
        intent: &DmSiblingCarrierIntent,
        entry: &MessageArchiveHistoryEntry,
        authority: &CurrentManifestAuthority,
        targets: &[ActiveDeviceEntry],
        now_ms: u64,
    ) -> Result<PacketEnvelope, SealError> {
        let entry = self
            .app
            .message_history()
            .history_entry(&self.device, entry)?;
        let payload = encode_canonical_body(&DmSiblingCopy {
            version: WireVersion::new(),
            entry,
            ext: Default::default(),
        })?;
        let mut nonce = [0_u8; 24];
        OsEntropy.fill(&mut nonce)?;
        let manifest = authority.manifest();
        Ok(encrypt_packet_for_devices(
            &self.device,
            manifest,
            manifest,
            targets,
            PacketMetadata {
                delivery_id: intent.delivery_id,
                delivery_revision: intent.revision,
                packet_seq: u64::from(intent.revision),
                created_at_ms: now_ms,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(DM_SIBLING_COPY_CONTENT_TYPE.to_owned())?,
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            PacketNonce::from_bytes(nonce),
            &payload,
            &mut OsEntropy,
        )?)
    }

    /// Submits `envelope` to the own inbox; the mailbox's outcome, `None` for any local or
    /// transport failure. Only `ACCEPTED` stored the copy.
    async fn submit(
        &self,
        route: &OwnMailboxTarget,
        envelope: &PacketEnvelope,
        now_ms: u64,
    ) -> Option<MailboxOutcome> {
        let authority = self
            .app
            .prepare_packet_authority(envelope, &self.device)
            .ok()?;
        let requested_copy_expires_at_ms = now_ms.checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)?;
        let request = MailboxSubmitRequest {
            version: WireVersion::new(),
            friend_submission_secret: route.submission_secret.clone(),
            target_inbox_id: route.inbox_id,
            item_kind: MailboxItemKind::PACKET,
            item_id: mailbox_packet_item_id(envelope.packet_id),
            authority: MailboxItemAuthority {
                version: WireVersion::new(),
                kind: ArtifactKind::PACKET,
                carrier: authority.carrier,
            },
            requested_copy_expires_at_ms,
            // An own-device copy (a sent DM, an edit, a read marker) is sync, never new mail for
            // the user: it wakes no sibling.
            ext: MailboxSubmitRequestExt {
                wake: Some(PushWakeClass::NONE),
                ..Default::default()
            },
        };
        match &self.submitter {
            Submitter::Mailbox(client) => {
                let mut request_id = [0_u8; 16];
                request_id.copy_from_slice(&envelope.packet_id.as_bytes()[..16]);
                tokio::time::timeout(
                    SUBMIT_TIMEOUT,
                    client.submit(
                        &self.endpoint,
                        route.destination.clone(),
                        MailboxRequestId::from_bytes(request_id),
                        &request,
                        &MailboxItemFrame::Packet(envelope.clone()),
                        &authority.page_plan,
                    ),
                )
                .await
                .ok()?
                .ok()
                .map(|response| response.outcome)
            }
            #[cfg(test)]
            Submitter::Hook(hook) => {
                hook(SubmittedCopy {
                    envelope: envelope.clone(),
                    destination: route.destination.clone(),
                    inbox_id: request.target_inbox_id,
                    requested_copy_expires_at_ms,
                    wake: request.ext.wake,
                })
                .await
            }
        }
    }

    /// Settles `intent` (compare-and-delete: a newer local event for its subject stays) and
    /// answers `carried`, or a failure when the store cannot.
    fn settle(&self, intent: &DmSiblingCarrierIntent, carried: Carried) -> Carried {
        match self
            .app
            .store()
            .message_archive()
            .settle_carrier(&intent.subject, intent.revision)
        {
            Ok(_) => carried,
            Err(error) => {
                tracing::warn!(?error, "dm sibling copy: settle failed");
                Carried::Failed
            }
        }
    }

    /// When the pace allows the next submit, if not now.
    fn paced(&mut self) -> Option<Instant> {
        let now = Instant::now();
        while self
            .submits
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= PACE_WINDOW)
        {
            self.submits.pop_front();
        }
        (self.submits.len() >= PACE_SUBMITS).then(|| self.submits[0] + PACE_WINDOW)
    }

    /// Backs off: 1 s doubling to 300 s, with 20% jitter (the DM retry schedule).
    fn fail(&mut self) -> Instant {
        self.failures = self.failures.saturating_add(1);
        let delay_ms = RetryPolicy::default().next_retry_at_with_entropy(
            0,
            self.failures - 1,
            DeliveryId::from_bytes([0; 16]),
            &mut OsEntropy,
        );
        let at = Instant::now() + Duration::from_millis(delay_ms);
        self.retry_at = Some(at);
        self.failed_under = Some(self.route_state());
        at
    }

    fn reset_backoff(&mut self) {
        self.failures = 0;
        self.retry_at = None;
        self.failed_under = None;
    }

    /// A new own manifest or route ends the backoff a failure under the old ones began.
    fn reset_if_route_changed(&mut self) {
        if self
            .failed_under
            .as_ref()
            .is_some_and(|failed| *failed != self.route_state())
        {
            self.reset_backoff();
        }
    }

    fn route_state(&self) -> RouteState {
        let account = self.identity.account_id();
        let authority = own_authority(&self.app, account);
        RouteState {
            manifest_id: authority
                .as_ref()
                .map(|authority| authority.manifest().manifest_id),
            route: authority.and_then(|authority| {
                OwnMailboxTarget::current(
                    &self.app,
                    account,
                    authority.manifest(),
                    self.clock.now_ms()?,
                )
            }),
        }
    }

    /// A graceful stop: at most [`SHUTDOWN_FLUSH`] submitting every intent that still has an
    /// unconfirmed sibling, due or not, oldest first, each once; it ends at the first failure or
    /// at the pace. A hard kill loses only these mailbox copies: live sync delivers them when
    /// this device returns.
    async fn flush(&mut self) {
        let account = self.identity.account_id();
        let flushed = tokio::time::timeout(SHUTDOWN_FLUSH, async {
            let mut after_seq = 0;
            let mut context = None;
            loop {
                let Ok(intents) = self.app.store().message_archive().carrier_intents(
                    account,
                    after_seq,
                    ROUND_INTENTS,
                ) else {
                    return;
                };
                let Some(last) = intents.last() else {
                    return;
                };
                after_seq = last.history_seq;
                let Some(now_ms) = self.clock.now_ms() else {
                    return;
                };
                for intent in &intents {
                    match self.carry(intent, now_ms, &mut context).await {
                        Carried::Settled | Carried::Dropped => {}
                        Carried::Paced(_) | Carried::Failed => return,
                    }
                }
            }
        })
        .await;
        if flushed.is_err() {
            tracing::debug!("dm sibling copy: shutdown flush ran out of time");
        }
    }
}
