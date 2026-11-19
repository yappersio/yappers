//! The light runtime of an inactive account (owner, 2026-11-15).
//!
//! An inactive account keeps one small runtime: the account endpoint with its DM/call ingress
//! ([`hub_app::AccountProtocolServer`]) and the existing mailbox receive owner
//! ([`hub_app::MailboxPollRuntime`]). It never starts the full account network, a Space session,
//! voice or content work. A new DM is already in the slot's store when the mailbox poll returns;
//! the watcher here raises the same system notification path as the open account, with the
//! account's local label, and records the unread count the picker and switcher show.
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

/// How many DMs one notice read inspects: the newest page, as the background watcher reads.
const NOTICE_PAGE_MESSAGES: usize = 50;
/// The bound on stopping one light runtime's tasks.
const LIGHT_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a light runtime did not start. Every reason leaves the slot push-only.
#[derive(Debug)]
pub(crate) enum LightRuntimeError {
    /// The slot needs the app password, so it is never opened in the background.
    PasswordSealed,
    /// A deadhand wipe or removal is pending for this slot.
    WipePending,
    /// The store, endpoint or mailbox owner did not start.
    Start(String),
}

impl std::fmt::Display for LightRuntimeError {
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
fn vault_needs_password(directory: &Path) -> bool {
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
        crate::account_host::light_notice_title(&self.app, slot)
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

/// One inactive account's light runtime.
pub(crate) struct LightRuntime {
    slot: SlotId,
    state: Arc<DesktopState>,
    server: Option<AccountProtocolServer>,
    poll: Option<MailboxPollRuntime>,
    tasks: Vec<tauri::async_runtime::JoinHandle<()>>,
}

impl LightRuntime {
    /// Opens the slot and starts its endpoint, mailbox poll and notification watchers.
    pub(crate) async fn start(
        app: &AppHandle,
        slot: SlotId,
        directory: &Path,
        now_ms: u64,
    ) -> Result<Self, LightRuntimeError> {
        let resource_dir = app.path().resource_dir().ok();
        let sink = Arc::new(AppLightSink { app: app.clone() });
        let local_only = std::env::var_os(crate::network::HUB_NETWORK_LOCAL_ONLY_ENV)
            .is_some_and(|value| value == "1");
        let mode_override = light_mode_override(None, local_only);
        Self::start_with_sink(
            slot,
            directory,
            resource_dir.as_deref(),
            mode_override,
            now_ms,
            sink,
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
    ) -> Result<Self, LightRuntimeError> {
        if hub_app::deadhand_wipe_pending(directory, now_ms) {
            return Err(LightRuntimeError::WipePending);
        }
        if vault_needs_password(directory) {
            return Err(LightRuntimeError::PasswordSealed);
        }
        let state = Arc::new(
            DesktopState::open_light_runtime(directory, resource_dir, mode_override)
                .await
                .map_err(|error| LightRuntimeError::Start(error.to_string()))?,
        );
        let server = AccountProtocolServer::start_with_relays(
            Arc::clone(state.app()),
            state.network_mode(),
            &state.relay_choice(),
        )
        .await
        .map_err(|error| LightRuntimeError::Start(error.to_string()))?;
        let account = server.identity().account_id();
        let device = server.shared_signing_device();
        let inbox = Arc::new(MailboxInbox::new(
            Arc::clone(state.app()),
            account,
            Arc::clone(&device),
        ));
        let mut poll = MailboxPollRuntime::spawn(
            inbox,
            server.endpoint().clone(),
            MailboxPollRuntimeConfig::default(),
        )
        .map_err(|error| LightRuntimeError::Start(error.to_string()))?;
        poll.wait_startup()
            .await
            .map_err(|error| LightRuntimeError::Start(error.to_string()))?;
        let tasks = vec![
            spawn_dm_watcher(
                Arc::clone(&sink),
                slot.clone(),
                Arc::clone(&state),
                account,
                Arc::clone(&device),
            ),
            spawn_call_watcher(Arc::clone(&sink), slot.clone(), Arc::clone(&state), account),
        ];
        Ok(Self {
            slot,
            state,
            server: Some(server),
            poll: Some(poll),
            tasks,
        })
    }

    /// Runs one mailbox opportunity now: the host test's deterministic delivery, as the poll's
    /// own cadence does on a timer.
    #[cfg(test)]
    pub(crate) async fn poll_now(
        &self,
    ) -> Result<hub_app::MailboxPollReport, hub_app::MailboxPollRuntimeError> {
        self.poll
            .as_ref()
            .expect("a running light runtime keeps its poll")
            .poll_now()
            .await
    }

    /// The slot's store, for the host test's read after delivery.
    #[cfg(test)]
    pub(crate) fn state(&self) -> &Arc<DesktopState> {
        &self.state
    }

    /// The account tasks this runtime adds: the DM watcher and the call watcher. The mailbox
    /// poll owns its own one actor.
    #[cfg(test)]
    pub(crate) const fn task_count(&self) -> usize {
        2
    }

    /// Stops every task, the poll and the endpoint, then closes the slot's store.
    pub(crate) async fn stop(mut self) {
        let deadline = tokio::time::Instant::now() + LIGHT_STOP_TIMEOUT;
        for task in self.tasks.drain(..) {
            task.abort();
        }
        if let Some(poll) = self.poll.take()
            && tokio::time::timeout_at(deadline, poll.shutdown())
                .await
                .is_err()
        {
            tracing::warn!(slot = %self.slot.as_str(), "light runtime: mailbox poll did not stop in time");
        }
        if let Some(server) = self.server.take()
            && tokio::time::timeout_at(deadline, server.shutdown())
                .await
                .is_err()
        {
            tracing::warn!(slot = %self.slot.as_str(), "light runtime: endpoint did not stop in time");
        }
        // Dropping the state closes redb and the slot's lock before the full runtime opens it.
        drop(self.state);
    }
}

/// Follows the account's DM invalidations and turns each newly stored incoming DM into the
/// existing host notice and an unread mark. Runs on the same endpoint the mailbox poll uses.
fn spawn_dm_watcher(
    sink: Arc<dyn LightNoticeSink>,
    slot: SlotId,
    state: Arc<DesktopState>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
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
                let page = {
                    let app = Arc::clone(state.app());
                    let device = Arc::clone(&device);
                    tokio::task::spawn_blocking(move || {
                        app.message_history().page(
                            &device,
                            account,
                            peer,
                            None,
                            NOTICE_PAGE_MESSAGES,
                        )
                    })
                    .await
                };
                let Ok(Ok(page)) = page else {
                    continue;
                };
                let fresh = page
                    .messages
                    .iter()
                    .filter(|message| {
                        message.direction == LocalMessageDirection::Incoming
                            && !message.friend_copy
                            && message.admitted_at_ms >= from
                            && unread_after(
                                message.archive_seq,
                                message.created_at_ms,
                                page.read_through_seq,
                                page.read_through_created_at_ms,
                            )
                    })
                    .collect::<Vec<_>>();
                let Some(newest) = fresh.iter().max_by_key(|message| message.admitted_at_ms) else {
                    continue;
                };
                told.insert(peer, newest.admitted_at_ms.saturating_add(1));
                let count = u32::try_from(fresh.len()).unwrap_or(u32::MAX);
                let hidden = sink.content_hidden()
                    || state.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer));
                let body = notice_body(hidden, &newest.text);
                let title = sink.title(&slot);
                sink.show(&title, &body);
                sink.activity(&slot, count);
            }
        }
    })
}

/// The body a light notice may carry: nothing while the whole-app lock or that chat is locked.
fn notice_body(hidden: bool, text: &str) -> String {
    if hidden {
        String::new()
    } else {
        text.to_owned()
    }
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
fn spawn_call_watcher(
    sink: Arc<dyn LightNoticeSink>,
    slot: SlotId,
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
            let body = notice_body(
                sink.content_hidden(),
                if view.video {
                    "Incoming video call"
                } else {
                    "Incoming call"
                },
            );
            let title = sink.title(&slot);
            sink.show(&title, &body);
            sink.activity(&slot, 1);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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

    /// The whole-app lock (or a locked chat) never lets a light notice carry its text.
    #[test]
    fn a_locked_light_notice_keeps_the_label_and_no_content() {
        assert_eq!(notice_body(true, "a private message"), "");
        assert_eq!(notice_body(false, "a private message"), "a private message");
    }

    /// The light runtime links no Space, voice or content runtime: its only host tasks are the
    /// two watchers, and the mailbox poll is the existing receive owner.
    #[test]
    fn the_light_runtime_starts_no_space_voice_or_content_runtime() {
        let source = include_str!("light_runtime.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("the production module precedes its tests");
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

    #[test]
    fn a_read_through_mark_hides_an_older_dm_from_the_notice() {
        assert!(unread_after(4, 101, Some(3), Some(100)));
        assert!(!unread_after(3, 101, Some(3), Some(100)));
        assert!(!unread_after(4, 100, Some(3), Some(100)));
        assert!(unread_after(4, 100, Some(3), Some(99)));
        assert!(unread_after(4, 101, None, None));
    }
}
