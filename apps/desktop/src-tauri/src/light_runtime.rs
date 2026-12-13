//! The runtime of an inactive account (owner, 2026-11-15; multi-account Seeder 2026-11-20).
//!
//! An inactive account keeps one small runtime in the mode its owner chose
//! ([`crate::account_slots::WhileInactive`]). Light: the account endpoint with its DM/call ingress
//! ([`hub_app::AccountProtocolServer`]) and the existing mailbox receive owner
//! ([`hub_app::MailboxPollRuntime`]). Seeder: the same, on an endpoint that also serves its
//! Spaces, files, backups and own devices ([`hub_app::SeederRuntime`]), started on the shared
//! low-priority pool ([`crate::seeder_pool`]) within the budget every seeder shares. Neither
//! starts the full account network, voice or calls, and both open the slot's app serving-only
//! ([`hub_app::HubApp::set_serving_only`]): it authors no signed record. A new DM is already in
//! the slot's store when the mailbox poll returns; the watcher here raises the same system
//! notification path as the open account, with the account's local label, and records the unread
//! count the picker and switcher show.
//!
//! A slot whose device vault needs the app password is never started: [`slot_is_eligible`] reads
//! the vault record's protector kind without opening the vault, and the host leaves such a slot
//! push-only. The whole-app lock hides every light notice's content, exactly as it hides the open
//! account's.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hub_app::{
    AccountProtocolServer, DmCallDirection, DmCallPhase, DmCallView, MailboxInbox,
    MailboxPollRuntime, MailboxPollRuntimeConfig, StateInvalidationScope,
};
use hub_core::ids::AccountId;
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, VaultProtectorKind, VaultRecordKind};
use tauri::{AppHandle, Manager};

use crate::account_slots::{AccountEntry, SlotId};
use crate::state::DesktopState;
use crate::state::notice_settings::AccountNoticeSettings;

/// How many DMs one page of a notice read inspects; the read pages until the read mark.
const NOTICE_PAGE_MESSAGES: usize = 50;
/// The bound on stopping one inactive runtime's tasks.
const INACTIVE_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a stop looks whether the last holder of the slot's app let it go.
const STORE_RELEASE_POLL: Duration = Duration::from_millis(10);

/// Makes the next mailbox poll start fail, so the light start's server-shutdown path
/// can be tested without a real registration failure.
#[cfg(test)]
static FAIL_MAILBOX_POLL_START: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// The protocol servers a failed light start shut down.
#[cfg(test)]
static FAILED_START_SHUTDOWNS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Starts the mailbox poll, or fails at once when the test hook asks.
fn start_mailbox_poll(
    inbox: Arc<MailboxInbox>,
    endpoint: hub_net::IrohEndpoint,
) -> Result<MailboxPollRuntime, hub_app::MailboxPollRuntimeError> {
    #[cfg(test)]
    if FAIL_MAILBOX_POLL_START.swap(false, std::sync::atomic::Ordering::AcqRel) {
        return Err(hub_app::MailboxPollRuntimeError::RuntimeBusy);
    }
    MailboxPollRuntime::spawn(inbox, endpoint, MailboxPollRuntimeConfig::default())
}

/// Shuts a started server or seeder down after the rest of the start failed, so its
/// endpoint, blob store and resources do not outlive the attempt.
async fn shut_down_failed_start(serving: Serving, state: &DesktopState) {
    #[cfg(test)]
    FAILED_START_SHUTDOWNS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    serving.shutdown().await;
    state.close_seeder_blobs().await;
}

/// What a seeder start takes from the host: the budget every seeder shares and the device's
/// content conditions.
pub(crate) struct SeederStart {
    pub(crate) budget: Arc<hub_app::SeederBudget>,
    pub(crate) signals: tokio::sync::watch::Receiver<hub_app::ContentResourceSignals>,
}

/// Opens the slot's blob store and starts its seeder on the shared pool, so everything it
/// spawns runs there.
async fn start_seeder(
    state: &Arc<DesktopState>,
    seeder: SeederStart,
) -> Result<hub_app::SeederRuntime, InactiveRuntimeError> {
    let blobs = state
        .open_seeder_blobs()
        .await
        .map_err(InactiveRuntimeError::Start)?;
    let config = hub_app::SeederRuntimeConfig {
        mode: state.network_mode(),
        relays: state.relay_choice(),
        content: hub_app::AccountContentRuntimeConfig::new(blobs, seeder.signals),
        budget: seeder.budget,
        hidden_since_ms: state.presence_hidden_since_ms(),
    };
    let app = Arc::clone(state.app());
    let started = crate::seeder_pool::run(hub_app::SeederRuntime::start(app, config))
        .await
        .map_err(InactiveRuntimeError::Start)?;
    match started {
        Ok(seeder) => Ok(seeder),
        Err(error) => {
            state.close_seeder_blobs().await;
            Err(InactiveRuntimeError::Start(error.to_string()))
        }
    }
}

/// Why an inactive runtime did not start. Every reason leaves the slot push-only.
#[derive(Debug)]
pub(crate) enum InactiveRuntimeError {
    /// The slot needs the app password, so it is never opened in the background.
    PasswordSealed,
    /// A deadhand wipe or removal is pending for this slot.
    WipePending,
    /// The store, endpoint or mailbox owner did not start.
    Start(String),
}

impl std::fmt::Display for InactiveRuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PasswordSealed => {
                formatter.write_str("the slot's device vault needs the app password")
            }
            Self::WipePending => formatter.write_str("the slot has a pending wipe"),
            Self::Start(error) => formatter.write_str(error),
        }
    }
}

/// Whether a registry row may run a light runtime: it holds an account, its last open did not
/// fail, no wipe is pending, and its device vault opens without the app password.
pub(crate) fn slot_is_eligible(entry: &AccountEntry, directory: &Path, now_ms: u64) -> bool {
    entry.account_id.is_some()
        && entry.last_failure.is_none()
        && !hub_app::deadhand_wipe_pending(directory, now_ms)
        && !vault_needs_password(directory)
}

/// Whether the slot's device vault is sealed with the app password. Reads the vault files only:
/// no store and no vault is opened. A slot without a readable device record is not started.
pub(crate) fn vault_needs_password(directory: &Path) -> bool {
    let records = match hub_store::read_vault_records(directory) {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(%error, path = %directory.display(), "light runtime: vault records unreadable");
            return true;
        }
    };
    let mut device_record = false;
    let mut password_sealed = false;
    for record in records {
        if record.kind() != VaultRecordKind::Device {
            continue;
        }
        device_record = true;
        password_sealed |= protector_needs_password(record.protector_kind());
    }
    !device_record || password_sealed
}

/// Only the app-password protector stops a background open; every platform keystore opens
/// without one.
fn protector_needs_password(kind: VaultProtectorKind) -> bool {
    kind == VaultProtectorKind::PasswordArgon2id
}

/// The endpoint mode a light start uses: `HUB_NETWORK_LOCAL_ONLY=1` forces local-only exactly
/// as the full open does, whatever the slot saved.
fn light_mode_override(
    requested: Option<hub_net::EndpointMode>,
    local_only: bool,
) -> Option<hub_net::EndpointMode> {
    local_only
        .then_some(hub_net::EndpointMode::LocalOnly)
        .or(requested)
}

/// Whether the process runs with the network disabled, so no inactive account binds either.
pub(crate) fn light_network_disabled() -> bool {
    std::env::var_os(crate::network::HUB_NETWORK_DISABLED_ENV).is_some_and(|value| value == "1")
}

/// Where a light runtime's notices and unread marks go. The app sink raises the existing system
/// notification path and writes the registry; a host test records both.
pub(crate) trait LightNoticeSink: Send + Sync {
    /// The notice title: the account's local label, never its display name.
    fn title(&self, slot: &SlotId) -> String;
    /// Whether the whole-app lock hides the notice content.
    fn content_hidden(&self) -> bool;
    fn show(&self, title: &str, body: &str);
    fn activity(&self, slot: &SlotId, count: u32);
}

/// The product sink: the host's notice path and registry.
struct AppLightSink {
    app: AppHandle,
}

impl LightNoticeSink for AppLightSink {
    fn title(&self, slot: &SlotId) -> String {
        notice_title(
            crate::account_host::light_notice_title(&self.app, slot),
            crate::account_host::light_content_hidden(&self.app),
        )
    }

    fn content_hidden(&self) -> bool {
        crate::account_host::light_content_hidden(&self.app)
    }

    fn show(&self, title: &str, body: &str) {
        crate::system_notification::show_host_notice(&self.app, title, body);
    }

    fn activity(&self, slot: &SlotId, count: u32) {
        crate::account_host::light_activity(&self.app, slot, count);
    }
}

/// The account's notice settings applied to the sink: whether a chat may notice at all, the
/// content policy, and the language of the fixed words.
struct LightNotices {
    sink: Arc<dyn LightNoticeSink>,
    slot: SlotId,
    settings: AccountNoticeSettings,
}

impl LightNotices {
    /// A new direct message, with the body hidden by the app lock or a locked chat.
    fn direct_message(&self, peer: AccountId, text: &str, hidden: bool) {
        if !self.allows(peer) {
            return;
        }
        let body = if hidden {
            String::new()
        } else if self.settings.show_content {
            text.to_owned()
        } else {
            self.settings.language().new_message().to_owned()
        };
        self.show(body);
    }

    /// A ringing direct call, with the body hidden by the app lock.
    fn call(&self, peer: AccountId, video: bool, hidden: bool) {
        if !self.allows(peer) {
            return;
        }
        let body = if hidden {
            String::new()
        } else if video {
            self.settings.language().incoming_video_call().to_owned()
        } else {
            self.settings.language().incoming_call().to_owned()
        };
        self.show(body);
    }

    /// Unread counts keep moving even while the policy suppresses the notice itself.
    fn activity(&self, count: u32) {
        self.sink.activity(&self.slot, count);
    }

    fn allows(&self, peer: AccountId) -> bool {
        let chat = format!("dm:{}", crate::state::encode_id(peer.as_bytes()));
        self.settings.notifies()
            && !self
                .settings
                .chat_muted(&chat, hub_core::time::unix_now_ms_saturating())
    }

    fn show(&self, body: String) {
        let title = self.sink.title(&self.slot);
        self.sink.show(&title, &body);
    }
}

/// What serves the inactive account's endpoint: the light server alone, or a seeder.
enum Serving {
    Light(AccountProtocolServer),
    Seeder(hub_app::SeederRuntime),
}

impl Serving {
    fn server(&self) -> &AccountProtocolServer {
        match self {
            Self::Light(server) => server,
            Self::Seeder(seeder) => seeder.server(),
        }
    }

    /// The seeder goes offline in its Spaces, ends its sessions and content work, then its
    /// endpoint; the light server ends its endpoint.
    async fn shutdown(self) {
        match self {
            Self::Light(server) => {
                let _ = server.shutdown().await;
            }
            Self::Seeder(seeder) => seeder.shutdown().await,
        }
    }
}

/// One inactive account's runtime, light or seeder.
pub(crate) struct InactiveRuntime {
    slot: SlotId,
    state: Arc<DesktopState>,
    serving: Option<Serving>,
    poll: Option<MailboxPollRuntime>,
    tasks: Vec<tauri::async_runtime::JoinHandle<()>>,
    /// One permit is held for the duration of a blocking notice read; `stop` takes it
    /// back before dropping the store, even after it aborted the watcher.
    read_gate: Arc<tokio::sync::Semaphore>,
}

impl InactiveRuntime {
    /// Opens the slot and starts its endpoint, mailbox poll and notification watchers; with a
    /// `seeder` budget, a seeder on the shared pool instead of the light server.
    pub(crate) async fn start(
        app: &AppHandle,
        slot: SlotId,
        directory: &Path,
        now_ms: u64,
        seeder: Option<Arc<hub_app::SeederBudget>>,
    ) -> Result<Self, InactiveRuntimeError> {
        let resource_dir = app.path().resource_dir().ok();
        let sink = Arc::new(AppLightSink { app: app.clone() });
        let local_only = std::env::var_os(crate::network::HUB_NETWORK_LOCAL_ONLY_ENV)
            .is_some_and(|value| value == "1");
        let mode_override = light_mode_override(None, local_only);
        let seeder = seeder.map(|budget| SeederStart {
            budget,
            signals: app
                .state::<crate::account_host::AccountHost>()
                .subscribe_content_signals(),
        });
        Self::start_with_sink(
            slot,
            directory,
            resource_dir.as_deref(),
            mode_override,
            now_ms,
            sink,
            seeder,
        )
        .await
    }

    /// The same start with an explicit sink and optional endpoint mode, for the host test that
    /// records what would show.
    pub(crate) async fn start_with_sink(
        slot: SlotId,
        directory: &Path,
        resource_dir: Option<&Path>,
        mode_override: Option<hub_net::EndpointMode>,
        now_ms: u64,
        sink: Arc<dyn LightNoticeSink>,
        seeder: Option<SeederStart>,
    ) -> Result<Self, InactiveRuntimeError> {
        if hub_app::deadhand_wipe_pending(directory, now_ms) {
            return Err(InactiveRuntimeError::WipePending);
        }
        if vault_needs_password(directory) {
            return Err(InactiveRuntimeError::PasswordSealed);
        }
        let state = Arc::new(
            DesktopState::open_light_runtime(directory, resource_dir, mode_override)
                .await
                .map_err(|error| InactiveRuntimeError::Start(error.to_string()))?,
        );
        // A failed start drops its clones of the slot's app, but a task it spawned may drop one
        // a moment later on its own runtime: the host opens or wipes the slot only once it is
        // free, as after a stop.
        let app = Arc::downgrade(state.app());
        let started =
            Self::start_opened(slot.clone(), directory, state, now_ms, sink, seeder).await;
        if started.is_err() {
            let deadline = tokio::time::Instant::now() + INACTIVE_STOP_TIMEOUT;
            wait_store_released(&app, &slot, deadline).await;
        }
        started
    }

    /// The rest of a start, over the slot's opened store.
    async fn start_opened(
        slot: SlotId,
        directory: &Path,
        state: Arc<DesktopState>,
        now_ms: u64,
        sink: Arc<dyn LightNoticeSink>,
        seeder: Option<SeederStart>,
    ) -> Result<Self, InactiveRuntimeError> {
        // Owner decision 2026-11-20: every inactive runtime authors nothing, Light too.
        state.app().set_serving_only();
        let serving = match seeder {
            Some(seeder) => Serving::Seeder(start_seeder(&state, seeder).await?),
            None => Serving::Light(
                AccountProtocolServer::start_light(
                    Arc::clone(state.app()),
                    state.network_mode(),
                    &state.relay_choice(),
                )
                .await
                .map_err(|error| InactiveRuntimeError::Start(error.to_string()))?,
            ),
        };
        let server = serving.server();
        let account = server.identity().account_id();
        let device = server.shared_signing_device();
        let inbox = Arc::new(MailboxInbox::new(
            Arc::clone(state.app()),
            account,
            Arc::clone(&device),
        ));
        let mut poll = match start_mailbox_poll(inbox, server.endpoint().clone()) {
            Ok(poll) => poll,
            Err(error) => {
                shut_down_failed_start(serving, &state).await;
                return Err(InactiveRuntimeError::Start(error.to_string()));
            }
        };
        if let Err(error) = poll.wait_startup().await {
            let _ = poll.shutdown().await;
            shut_down_failed_start(serving, &state).await;
            return Err(InactiveRuntimeError::Start(error.to_string()));
        }
        let notices = Arc::new(LightNotices {
            sink,
            slot: slot.clone(),
            settings: crate::state::notice_settings::read(directory),
        });
        let read_gate = Arc::new(tokio::sync::Semaphore::new(1));
        let mut tasks = vec![
            spawn_dm_watcher(
                Arc::clone(&notices),
                Arc::clone(&state),
                account,
                Arc::clone(&device),
                Arc::clone(&read_gate),
                now_ms,
            ),
            spawn_call_watcher(notices, Arc::clone(&state), account),
        ];
        if matches!(serving, Serving::Seeder(_)) {
            tasks.push(spawn_mirror_revocations(Arc::clone(&state)));
        }
        Ok(Self {
            slot,
            state,
            serving: Some(serving),
            poll: Some(poll),
            tasks,
            read_gate,
        })
    }

    /// Whether this runtime seeds.
    #[cfg(all(test, windows))]
    pub(crate) fn seeds(&self) -> bool {
        matches!(self.serving, Some(Serving::Seeder(_)))
    }

    /// Runs one mailbox opportunity now: the host test's deterministic delivery, as the poll's
    /// own cadence does on a timer.
    #[cfg(all(test, windows))]
    pub(crate) async fn poll_now(
        &self,
    ) -> Result<hub_app::MailboxPollReport, hub_app::MailboxPollRuntimeError> {
        self.poll
            .as_ref()
            .expect("a running light runtime keeps its poll")
            .poll_now()
            .await
    }

    /// The slot's store, for the host test's read after delivery and the swarm's seeder probe.
    #[cfg(any(all(test, windows), feature = "swarm-hooks"))]
    pub(crate) fn state(&self) -> &Arc<DesktopState> {
        &self.state
    }

    /// The account tasks this runtime adds: the DM watcher and the call watcher, and a seeder's
    /// mirror revocation watcher. The mailbox poll owns its own one actor.
    #[cfg(test)]
    pub(crate) fn task_count(&self) -> usize {
        self.tasks.len()
    }

    /// Stops every task, the poll and the endpoint (a seeder first goes offline and ends its
    /// sessions and content work), then closes the slot's blob store and store.
    pub(crate) async fn stop(mut self) {
        let deadline = tokio::time::Instant::now() + INACTIVE_STOP_TIMEOUT;
        let tasks = std::mem::take(&mut self.tasks);
        for task in &tasks {
            task.abort();
        }
        // Aborting the watcher does not cancel its `spawn_blocking` read, which still holds
        // the slot's store and `.hub.lock`. Wait for it before the next full open.
        if !wait_for_blocking_reads(&self.read_gate, deadline).await {
            tracing::warn!(
                slot = %self.slot.as_str(),
                "inactive runtime: a notice read still held the store at the stop bound"
            );
        }
        if let Some(poll) = self.poll.take()
            && tokio::time::timeout_at(deadline, poll.shutdown())
                .await
                .is_err()
        {
            tracing::warn!(slot = %self.slot.as_str(), "inactive runtime: mailbox poll did not stop in time");
        }
        if let Some(serving) = self.serving.take()
            && tokio::time::timeout_at(deadline, serving.shutdown())
                .await
                .is_err()
        {
            tracing::warn!(slot = %self.slot.as_str(), "inactive runtime: endpoint did not stop in time");
        }
        if tokio::time::timeout_at(deadline, self.state.close_seeder_blobs())
            .await
            .is_err()
        {
            tracing::warn!(slot = %self.slot.as_str(), "inactive runtime: blob store did not close in time");
        }
        // An aborted watcher drops its state on its own runtime's next turn: wait for each, so
        // none still holds the store when this returns.
        for task in tasks {
            if tokio::time::timeout_at(deadline, task).await.is_err() {
                tracing::warn!(slot = %self.slot.as_str(), "inactive runtime: a watcher did not end in time");
            }
        }
        // Dropping the state closes redb and the slot's lock before the full runtime opens it.
        // A task the runtimes ended may still drop its app clone a moment later on its own
        // runtime (the seeder's run on the shared pool): wait for the last one, within the bound.
        let app = Arc::downgrade(self.state.app());
        let data_dir = self.state.app().data_dir().to_path_buf();
        drop(self.state);
        wait_store_released(&app, &self.slot, deadline).await;
        // Rank 41: the last app clone going is not yet the store's instance lock going (a
        // store clone that work outside the app held, such as the blob store's, drops a moment
        // later on its own runtime), and the full open that follows needs exactly that lock.
        wait_instance_lock_free(&data_dir, &self.slot, deadline).await;
    }
}

/// Waits, until `deadline`, until the slot's store instance lock (`.hub.lock`) can be taken,
/// and lets it go at once: what the next full open of the slot takes.
async fn wait_instance_lock_free(data_dir: &Path, slot: &SlotId, deadline: tokio::time::Instant) {
    loop {
        match hub_store::lock_instance(data_dir) {
            Ok(lock) => {
                drop(lock);
                return;
            }
            Err(hub_store::StoreError::DataDirLocked(_)) => {}
            // Anything else (the directory gone) is the open's own error to report.
            Err(_) => return,
        }
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(slot = %slot.as_str(), "inactive runtime: the store's lock was still held at the stop bound");
            return;
        }
        tokio::time::sleep(STORE_RELEASE_POLL).await;
    }
}

/// Waits, until `deadline`, for the last clone of a slot's app (and with it its store and
/// `.hub.lock`) to be dropped.
async fn wait_store_released(
    app: &std::sync::Weak<hub_app::HubApp>,
    slot: &SlotId,
    deadline: tokio::time::Instant,
) {
    while app.strong_count() > 0 {
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(slot = %slot.as_str(), "inactive runtime: the store was still held at the stop bound");
            return;
        }
        tokio::time::sleep(STORE_RELEASE_POLL).await;
    }
}

/// Follows the account's DM invalidations and turns each newly stored incoming DM into the
/// existing host notice and an unread mark. Runs on the same endpoint the mailbox poll uses.
fn spawn_dm_watcher(
    notices: Arc<LightNotices>,
    state: Arc<DesktopState>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    read_gate: Arc<tokio::sync::Semaphore>,
    started_at_ms: u64,
) -> tauri::async_runtime::JoinHandle<()> {
    let mut invalidations = state.subscribe_state_invalidations();
    tauri::async_runtime::spawn(async move {
        let mut told: HashMap<AccountId, u64> = HashMap::new();
        loop {
            let invalidation = match invalidations.recv().await {
                Ok(invalidation) => invalidation,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            for scope in invalidation.scopes.as_slice() {
                let StateInvalidationScope::Conversation { peer_account_id } = scope else {
                    continue;
                };
                let peer = *peer_account_id;
                let from = told.get(&peer).copied().unwrap_or(0);
                let Ok(read_permit) = Arc::clone(&read_gate).acquire_owned().await else {
                    continue;
                };
                let pages = {
                    let app = Arc::clone(state.app());
                    let device = Arc::clone(&device);
                    tokio::task::spawn_blocking(move || {
                        let _read_permit = read_permit;
                        load_pages(|before| {
                            app.message_history().page(
                                &device,
                                account,
                                peer,
                                before,
                                NOTICE_PAGE_MESSAGES,
                            )
                        })
                    })
                    .await
                };
                let Ok(Ok(pages)) = pages else {
                    continue;
                };
                let fresh = fresh_messages(&pages, started_at_ms, from);
                let Some(newest) = fresh
                    .iter()
                    .max_by_key(|message| (message.admitted_at_ms, message.archive_seq))
                else {
                    continue;
                };
                told.insert(peer, next_cursor(&fresh));
                let count = u32::try_from(fresh.len()).unwrap_or(u32::MAX);
                let hidden = notices.sink.content_hidden()
                    || state.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer));
                notices.direct_message(peer, &newest.text, hidden);
                notices.activity(count);
            }
        }
    })
}

/// Reads newest-first pages until the conversation's read mark or its oldest page.
fn load_pages<E>(
    mut load: impl FnMut(Option<&str>) -> Result<hub_app::ConversationHistoryPage, E>,
) -> Result<Vec<hub_app::ConversationHistoryPage>, E> {
    let mut pages = Vec::new();
    let mut before: Option<String> = None;
    loop {
        let page = load(before.as_deref())?;
        let done = page.messages.is_empty() || page.next_before.is_none() || read_reached(&page);
        before.clone_from(&page.next_before);
        pages.push(page);
        if done {
            return Ok(pages);
        }
    }
}

/// Whether the page's oldest DM is at or before the conversation's read mark, so
/// every older page is read too.
fn read_reached(page: &hub_app::ConversationHistoryPage) -> bool {
    page.read_through_created_at_ms.is_some_and(|through| {
        page.messages
            .last()
            .is_some_and(|oldest| oldest.created_at_ms <= through)
    })
}

/// The incoming unread DMs of `pages` newer than the last told archive sequence
/// and admitted since this light runtime started. Pre-existing unread is not news.
fn fresh_messages(
    pages: &[hub_app::ConversationHistoryPage],
    started_at_ms: u64,
    from: u64,
) -> Vec<&hub_app::ConversationMessage> {
    pages
        .iter()
        .flat_map(|page| {
            page.messages.iter().filter(|message| {
                message.direction == LocalMessageDirection::Incoming
                    && !message.friend_copy
                    && message.archive_seq > from
                    && message.admitted_at_ms >= started_at_ms
                    && unread_after(
                        message.archive_seq,
                        message.created_at_ms,
                        page.read_through_seq,
                        page.read_through_created_at_ms,
                    )
            })
        })
        .collect()
}

/// The cursor after the messages just told: the newest archive sequence, which is
/// unique per admission, unlike a millisecond timestamp.
fn next_cursor(fresh: &[&hub_app::ConversationMessage]) -> u64 {
    fresh
        .iter()
        .map(|message| message.archive_seq)
        .max()
        .unwrap_or(0)
}

/// Waits until the runtime's blocking notice read has ended, up to `deadline`. The
/// read moves its permit into the blocking closure, so aborting the watcher task does
/// not release it.
async fn wait_for_blocking_reads(
    gate: &Arc<tokio::sync::Semaphore>,
    deadline: tokio::time::Instant,
) -> bool {
    tokio::time::timeout_at(deadline, gate.acquire())
        .await
        .is_ok()
}

/// The title a light notice may carry: the local label while content is shown, the
/// generic product name while the app lock or the picker hides content.
fn notice_title(label: String, hidden: bool) -> String {
    if hidden { "Yappers".to_owned() } else { label }
}

/// Whether an incoming DM is past both of the page's read marks.
fn unread_after(
    archive_seq: u64,
    created_at_ms: u64,
    read_through_seq: Option<u64>,
    read_through_created_at_ms: Option<u64>,
) -> bool {
    read_through_seq.is_none_or(|through| archive_seq > through)
        && read_through_created_at_ms.is_none_or(|through| created_at_ms > through)
}

/// Rings once for a new incoming DM call, through the same notice path. The call itself stays
/// in the light runtime's state; opening the account hands the ringing call to the full
/// runtime's own state only after the old runtime has stopped.
/// A seeder's mirror revocations: a Space whose mirror standing the account lost drops its saved
/// consent durably, as the open account's `spawn_revocation_events` does, without the page event
/// (no page shows this account). Ends once the app's revocation watch is gone.
fn spawn_mirror_revocations(state: Arc<DesktopState>) -> tauri::async_runtime::JoinHandle<()> {
    let mut revocations = state.app().scoped_rooms().subscribe_mirror_revocations();
    tauri::async_runtime::spawn(async move {
        loop {
            let dropped = state.take_mirror_revocations().await;
            if !dropped.is_empty() {
                tracing::info!(
                    spaces = dropped.len(),
                    "inactive runtime: a seeder's mirror consent was dropped after a lost standing"
                );
            }
            if revocations.changed().await.is_err() {
                return;
            }
        }
    })
}

fn spawn_call_watcher(
    notices: Arc<LightNotices>,
    state: Arc<DesktopState>,
    _account: AccountId,
) -> tauri::async_runtime::JoinHandle<()> {
    let mut calls = state.subscribe_dm_call();
    tauri::async_runtime::spawn(async move {
        let mut ringing: Option<hub_app::DmCallView> = None;
        loop {
            if calls.changed().await.is_err() {
                return;
            }
            let view: Option<DmCallView> = *calls.borrow_and_update();
            let ring = view.filter(|view| {
                view.direction == DmCallDirection::Incoming && view.phase == DmCallPhase::Ringing
            });
            if ring == ringing {
                continue;
            }
            ringing = ring;
            let Some(view) = ring else {
                continue;
            };
            notices.call(
                view.peer_account_id,
                view.video,
                notices.sink.content_hidden(),
            );
            notices.activity(1);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Rank 41: a stop returns only once the slot's instance lock can be taken again, and a
    /// lock that never goes ends the wait at the stop bound.
    #[tokio::test]
    async fn a_stop_waits_for_the_instance_lock_to_go() {
        let directory = tempfile::tempdir().unwrap();
        let slot = SlotId::parse("0001020304050607").unwrap();
        let held = hub_store::lock_instance(directory.path()).unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            drop(held);
        });
        let started = tokio::time::Instant::now();
        wait_instance_lock_free(directory.path(), &slot, started + Duration::from_secs(5)).await;
        assert!(started.elapsed() >= Duration::from_millis(150));
        release.await.unwrap();
        assert!(hub_store::lock_instance(directory.path()).is_ok());

        let _kept = hub_store::lock_instance(directory.path()).unwrap();
        let started = tokio::time::Instant::now();
        wait_instance_lock_free(
            directory.path(),
            &slot,
            started + Duration::from_millis(100),
        )
        .await;
        assert!(started.elapsed() >= Duration::from_millis(100));
    }

    struct SilentSink;

    impl LightNoticeSink for SilentSink {
        fn title(&self, _slot: &SlotId) -> String {
            "Yappers".to_owned()
        }
        fn content_hidden(&self) -> bool {
            true
        }
        fn show(&self, _title: &str, _body: &str) {}
        fn activity(&self, _slot: &SlotId, _count: u32) {}
    }

    #[derive(Default)]
    struct RecordingSink {
        notices: std::sync::Mutex<Vec<(String, String)>>,
    }

    impl LightNoticeSink for RecordingSink {
        fn title(&self, _slot: &SlotId) -> String {
            "Work".to_owned()
        }
        fn content_hidden(&self) -> bool {
            false
        }
        fn show(&self, title: &str, body: &str) {
            self.notices
                .lock()
                .unwrap()
                .push((title.to_owned(), body.to_owned()));
        }
        fn activity(&self, _slot: &SlotId, _count: u32) {}
    }

    fn notices_with(settings: AccountNoticeSettings) -> (Arc<LightNotices>, Arc<RecordingSink>) {
        let sink = Arc::new(RecordingSink::default());
        let notices = Arc::new(LightNotices {
            sink: Arc::clone(&sink) as Arc<dyn LightNoticeSink>,
            slot: SlotId::parse("0001020304050607").unwrap(),
            settings,
        });
        (notices, sink)
    }

    fn entry(account_id: Option<&str>, failure: Option<&str>) -> AccountEntry {
        AccountEntry {
            slot: "0001020304050607".to_owned(),
            label: String::new(),
            display_name: None,
            account_id: account_id.map(str::to_owned),
            created_at_ms: 0,
            last_active_at_ms: 0,
            last_failure: failure.map(str::to_owned),
            push_route: "1011121314151617".to_owned(),
            push_enabled: false,
            push_waiting: false,
            auto_open: false,
            unread_count: 0,
            while_inactive: crate::account_slots::WhileInactive::Light,
        }
    }

    /// A password-sealed device vault and a slot with no account never qualify; a ready slot
    /// whose vault file is unreadable fails closed.
    #[test]
    fn only_the_app_password_protector_keeps_a_slot_push_only() {
        for kind in [
            VaultProtectorKind::WindowsUserDpapi,
            VaultProtectorKind::LinuxSecretService,
            VaultProtectorKind::MacOsUserKeychain,
            VaultProtectorKind::AndroidKeystore,
        ] {
            assert!(!protector_needs_password(kind), "{kind:?}");
        }
        assert!(protector_needs_password(
            VaultProtectorKind::PasswordArgon2id
        ));
    }

    #[test]
    fn only_a_ready_slot_without_a_password_vault_qualifies() {
        let directory = tempfile::tempdir().unwrap();
        let path: PathBuf = directory.path().to_path_buf();
        assert!(!slot_is_eligible(&entry(None, None), &path, 0));
        assert!(!slot_is_eligible(
            &entry(Some("11"), Some("store_corrupt")),
            &path,
            0
        ));
        assert!(!slot_is_eligible(&entry(Some("11"), None), &path, 0));
    }

    /// A real `PasswordArgon2id` device vault, not an empty directory: the slot stays
    /// push-only and the light start refuses it before opening the store.
    #[tokio::test]
    async fn a_password_sealed_device_vault_keeps_the_slot_push_only() {
        use hub_net::EndpointMode;

        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("correct horse battery".to_owned()))
            .await
            .expect("the password account is created");
        drop(state);

        assert!(
            vault_needs_password(directory.path()),
            "the fixture's device vault is sealed with the app password"
        );
        assert!(!slot_is_eligible(
            &entry(Some("11"), None),
            directory.path(),
            hub_core::time::unix_now_ms_saturating()
        ));
        let result = InactiveRuntime::start_with_sink(
            SlotId::parse("0001020304050607").unwrap(),
            directory.path(),
            None,
            Some(EndpointMode::LocalOnly),
            hub_core::time::unix_now_ms_saturating(),
            Arc::new(SilentSink),
            None,
        )
        .await;
        assert!(
            matches!(result, Err(InactiveRuntimeError::PasswordSealed)),
            "a password-sealed slot must never open a light store"
        );
    }

    /// A policy of none keeps every light notice off the screen; unread counts still move.
    #[test]
    fn a_none_policy_posts_no_light_notice() {
        use crate::state::notice_settings::NoticePolicy;

        let (notices, sink) = notices_with(AccountNoticeSettings {
            policy: NoticePolicy::None,
            ..AccountNoticeSettings::default()
        });
        let peer = AccountId::from_bytes([7; 32]);
        notices.direct_message(peer, "a private message", false);
        notices.call(peer, false, false);
        notices.activity(3);
        assert!(
            sink.notices.lock().unwrap().is_empty(),
            "a none policy posted a notice"
        );
    }

    /// The account's Turkish language reaches the fixed notice words, not only the page.
    #[test]
    fn a_turkish_account_notice_is_written_in_turkish() {
        use crate::state::notice_settings::NoticeLanguage;

        let (notices, sink) = notices_with(AccountNoticeSettings {
            language: Some(NoticeLanguage::Tr),
            ..AccountNoticeSettings::default()
        });
        let peer = AccountId::from_bytes([8; 32]);
        notices.call(peer, false, false);
        notices.call(peer, true, false);
        notices.direct_message(peer, "a private message", false);
        assert_eq!(
            sink.notices.lock().unwrap().as_slice(),
            [
                ("Work".to_owned(), "Gelen arama".to_owned()),
                ("Work".to_owned(), "Görüntülü arama".to_owned()),
                ("Work".to_owned(), "a private message".to_owned()),
            ]
        );
    }

    /// Content off says only that there is a new message, in the account's language.
    #[test]
    fn content_off_uses_the_localized_new_message_text() {
        use crate::state::notice_settings::NoticeLanguage;

        let (notices, sink) = notices_with(AccountNoticeSettings {
            show_content: false,
            language: Some(NoticeLanguage::Tr),
            ..AccountNoticeSettings::default()
        });
        notices.direct_message(AccountId::from_bytes([9; 32]), "secret", false);
        assert_eq!(
            sink.notices.lock().unwrap().as_slice(),
            [("Work".to_owned(), "Yeni mesaj".to_owned())]
        );
    }

    /// A muted direct chat and a locked page both suppress the notice; the lock also empties
    /// its body while the sink still decides the hidden title.
    #[test]
    fn a_muted_chat_posts_nothing_and_a_locked_page_hides_the_body() {
        use crate::state::notice_settings::NoticeLanguage;

        let peer = AccountId::from_bytes([10; 32]);
        let mut settings = AccountNoticeSettings {
            language: Some(NoticeLanguage::Tr),
            ..AccountNoticeSettings::default()
        };
        settings.muted_until.insert(
            format!("dm:{}", crate::state::encode_id(peer.as_bytes())),
            hub_core::time::unix_now_ms_saturating() + 60_000,
        );
        let (notices, sink) = notices_with(settings);
        notices.direct_message(peer, "secret", false);
        assert!(sink.notices.lock().unwrap().is_empty());

        let (notices, sink) = notices_with(AccountNoticeSettings::default());
        notices.direct_message(peer, "secret", true);
        assert_eq!(
            sink.notices.lock().unwrap().as_slice(),
            [("Work".to_owned(), String::new())]
        );
    }

    /// The same lock also hides the account label, exactly as `accounts_list` does.
    #[test]
    fn a_hidden_light_notice_never_shows_the_account_label() {
        assert_eq!(notice_title("Work".to_owned(), true), "Yappers");
        assert_eq!(notice_title("Work".to_owned(), false), "Work");
    }

    /// The light runtime starts the light protocol profile (whose handler set its own test
    /// asserts in `hub-app`) and constructs no Space, voice or content runtime. Only the seeder
    /// start (`start_seeder`) builds a content config, for `hub_app::SeederRuntime`, which owns
    /// every Space and content runtime a seeder runs.
    #[test]
    fn the_light_runtime_starts_the_light_protocol_profile_only() {
        let source = include_str!("light_runtime.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("the production module precedes its tests");
        let (before_seeder, seeder_and_after) = production
            .split_once("async fn start_seeder(")
            .expect("the seeder start is one function");
        let (seeder, after_seeder) = seeder_and_after
            .split_once("\n}\n")
            .expect("the seeder start ends");
        assert!(
            seeder.contains("hub_app::SeederRuntime::start(")
                && seeder.contains("crate::seeder_pool::run("),
            "a seeder starts through hub-app's seeder runtime, on the shared pool"
        );
        let production = format!("{before_seeder}{after_seeder}");
        assert!(
            production.contains("AccountProtocolServer::start_light("),
            "the light runtime must start the light profile"
        );
        assert!(
            !production.contains("AccountProtocolServer::start_with_relays("),
            "the light runtime must never start the full account server"
        );
        for forbidden in [
            "ScopedRoomSessionRuntime",
            "ScopedRoomSessionClient",
            "AccountNetworkRuntime",
            "FilesystemBlobStore",
            "AccountContentRuntimeConfig",
        ] {
            assert!(
                !production.contains(forbidden),
                "the light runtime must not construct {forbidden}"
            );
        }
    }

    #[test]
    fn local_only_environment_forces_a_light_endpoint_local() {
        use hub_net::EndpointMode;
        assert_eq!(
            light_mode_override(None, true),
            Some(EndpointMode::LocalOnly)
        );
        assert_eq!(
            light_mode_override(Some(EndpointMode::Public), true),
            Some(EndpointMode::LocalOnly)
        );
        assert_eq!(
            light_mode_override(Some(EndpointMode::Public), false),
            Some(EndpointMode::Public)
        );
    }

    fn notice_message(archive_seq: u64, admitted_at_ms: u64) -> hub_app::ConversationMessage {
        hub_app::ConversationMessage {
            peer_account_id: AccountId::from_bytes([9; 32]),
            direction: LocalMessageDirection::Incoming,
            delivery_id: hub_core::ids::DeliveryId::from_bytes([archive_seq as u8; 16]),
            packet_id: hub_core::ids::PacketId::from_bytes([archive_seq as u8; 32]),
            created_at_ms: admitted_at_ms,
            admitted_at_ms,
            archive_seq,
            page_cursor: String::new(),
            text: format!("message {archive_seq}"),
            edited_at_ms: None,
            unreadable: false,
            reply_to: None,
            attachments: Vec::new(),
            reactions: Vec::new(),
            poll: None,
            gif: None,
            gif_invalid: false,
            sticker: None,
            pinned: false,
            pinned_at_ms: 0,
            pinned_by_me: false,
            friend_copy: false,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
            ai_sent: None,
        }
    }

    fn notice_page(
        messages: Vec<hub_app::ConversationMessage>,
        next_before: Option<&str>,
    ) -> hub_app::ConversationHistoryPage {
        hub_app::ConversationHistoryPage {
            messages,
            next_before: next_before.map(str::to_owned),
            read_through_seq: None,
            read_through_created_at_ms: None,
        }
    }

    /// When the mailbox poll cannot start after the protocol server did, the server
    /// is shut down, not merely dropped.
    #[tokio::test]
    async fn a_failed_light_start_shuts_its_protocol_server_down() {
        use std::sync::atomic::Ordering;

        use hub_net::EndpointMode;

        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        drop(state);

        let before = FAILED_START_SHUTDOWNS.load(Ordering::Acquire);
        FAIL_MAILBOX_POLL_START.store(true, Ordering::Release);
        let result = InactiveRuntime::start_with_sink(
            SlotId::parse("0001020304050607").unwrap(),
            directory.path(),
            None,
            Some(EndpointMode::LocalOnly),
            hub_core::time::unix_now_ms_saturating(),
            Arc::new(SilentSink),
            None,
        )
        .await;
        assert!(result.is_err(), "the poll start was made to fail");
        assert_eq!(
            FAILED_START_SHUTDOWNS.load(Ordering::Acquire),
            before + 1,
            "the started protocol server was dropped without shutdown"
        );
    }

    /// The five unread DMs were already in the store when the light runtime started; a
    /// read receipt must not turn them into a new notice or badge increment.
    #[test]
    fn pre_existing_unread_is_not_retold_when_a_light_runtime_starts() {
        let page = notice_page(
            (1..=5)
                .map(|seq| notice_message(seq, 1_000 + seq))
                .collect(),
            None,
        );
        let pages = [page];
        let fresh = fresh_messages(&pages, 2_000, 0);
        assert!(
            fresh.is_empty(),
            "the light start retold {} pre-existing unread DMs",
            fresh.len()
        );
    }

    /// Two DMs committed separately in the same millisecond have distinct archive
    /// sequences; the cursor must not filter the second one.
    #[test]
    fn two_dms_in_the_same_millisecond_are_both_told() {
        let first = notice_page(vec![notice_message(10, 5_000)], None);
        let first_pages = [first];
        let fresh = fresh_messages(&first_pages, 4_000, 0);
        assert_eq!(fresh.len(), 1);
        let cursor = next_cursor(&fresh);
        let second = notice_page(vec![notice_message(11, 5_000)], None);
        let second_pages = [second];
        let next = fresh_messages(&second_pages, 4_000, cursor);
        assert_eq!(
            next.len(),
            1,
            "a DM admitted in the same millisecond was missed"
        );
    }

    /// Sixty unread DMs fill two pages; the notice count is the whole unread set, not 50.
    #[test]
    fn a_notice_read_pages_past_the_first_fifty_until_the_oldest_page() {
        let newest = (1..=50)
            .map(|seq| notice_message(seq, 5_000 + seq))
            .collect();
        let older = (51..=60)
            .map(|seq| notice_message(seq, 5_000 + seq))
            .collect();
        let first = notice_page(newest, Some("older"));
        let second = notice_page(older, None);
        let pages = load_pages(|before| {
            Ok::<_, std::convert::Infallible>(if before.is_some() {
                second.clone()
            } else {
                first.clone()
            })
        })
        .unwrap();
        let fresh = fresh_messages(&pages, 4_000, 0);
        assert_eq!(
            fresh.len(),
            60,
            "the notice count stopped at one page instead of the whole unread set"
        );
    }

    /// A stopping light runtime must wait for a blocking store read whose watcher was
    /// aborted: the read holds the slot's `.hub.lock` until it ends.
    #[tokio::test]
    async fn stopping_waits_for_a_blocking_notice_read_that_outlives_its_watcher() {
        let gate = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = Arc::clone(&gate).acquire_owned().await.unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let read = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let waiting = tokio::spawn({
            let gate = Arc::clone(&gate);
            async move {
                assert!(
                    wait_for_blocking_reads(
                        &gate,
                        tokio::time::Instant::now() + Duration::from_secs(5)
                    )
                    .await
                );
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !waiting.is_finished(),
            "stop returned while the blocking read still held the store"
        );

        release_tx.send(()).unwrap();
        waiting.await.unwrap();
        read.await.unwrap();
    }

    /// The wait is bounded: a read that never ends cannot hang the stop.
    #[tokio::test]
    async fn a_blocking_read_that_outlives_the_stop_bound_does_not_hang_the_stop() {
        let gate = Arc::new(tokio::sync::Semaphore::new(1));
        let _permit = Arc::clone(&gate).acquire_owned().await.unwrap();
        assert!(
            !wait_for_blocking_reads(
                &gate,
                tokio::time::Instant::now() + Duration::from_millis(20)
            )
            .await,
            "the wait must report the timeout"
        );
    }

    #[test]
    fn a_read_through_mark_hides_an_older_dm_from_the_notice() {
        assert!(unread_after(4, 101, Some(3), Some(100)));
        assert!(!unread_after(3, 101, Some(3), Some(100)));
        assert!(!unread_after(4, 100, Some(3), Some(100)));
        assert!(unread_after(4, 100, Some(3), Some(99)));
        assert!(unread_after(4, 101, None, None));
    }
}
