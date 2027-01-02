//! A bot's account over the desktop runtime without a webview: what `yappers-server` runs for
//! each of its bots, and the desktop app for its local bots. It implements hub-bot-host's
//! [`BotAccount`]; no swarm hook is compiled in.
//!
//! - **Keys.** On a server no OS keystore runs: the data-at-rest key and both vaults are sealed
//!   under the server password ([`Protector::Password`]), which the binary reads from a key file
//!   or passphrase kept outside the data folder. A local bot on the desktop uses the OS keystore
//!   like the app's own account ([`Protector::Platform`]). A script never gets a key.
//! - **Membership.** A bot joins with an ordinary invite or join link and acts only with the
//!   roles the Space gives its account: mirroring needs `mirror_space` or `manage_space`, and
//!   every bot action is checked by the same governance as a person's.
//! - **Errors** are the desktop's stable command codes.
use crate::headless_runtime;
use crate::state::{
    DesktopState, DesktopStateError, DmAttachmentSelectionRef, ScopedAttachmentSelectionRef,
    StickerSendInput,
};
use hub_app::{ScopedBotRich, StateInvalidation};
use hub_bot_host::account::{
    AccountCall, AccountError, BotAccount, BoxFuture, MirrorFiles, YappSource,
};
use hub_core::ids::RoomId;
use hub_core::sync::LockExt;
use hub_crypto::{VaultPassword, WebxdcAddressKey};
use hub_store::WebxdcPlace;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{broadcast, watch},
    task::JoinSet,
};

impl From<DesktopStateError> for AccountError {
    fn from(error: DesktopStateError) -> Self {
        Self::new(crate::command_error::CommandError::from(error).code())
    }
}

fn value(serialized: impl serde::Serialize) -> Result<Value, AccountError> {
    serde_json::to_value(serialized).map_err(|_| AccountError::new("internal"))
}

/// Whether `data_dir` holds an initialized server account, read without opening anything.
#[must_use]
pub fn is_initialized(data_dir: &std::path::Path) -> bool {
    data_dir.join(hub_store::data_key::DATA_KEY_FILE).is_file()
}

/// One bot opened over its account: the account, the bot host, and its owner service. What
/// `yappers-server` holds for each bot and the desktop app for each local bot.
pub struct LoadedBot {
    pub account: Arc<HeadlessAccount>,
    pub bot: Arc<hub_bot_host::bot::Bot>,
    pub owner: Arc<hub_bot_host::owner::OwnerService>,
    pub add: Arc<hub_bot_host::add::AddService>,
}

// Only interrupted opens are registered here. A second open of that
// directory can arrive as soon as the first future is dropped, before
// the runtime has polled its asynchronous shutdown even once.
static CLOSING: Mutex<BTreeMap<PathBuf, watch::Sender<()>>> = Mutex::new(BTreeMap::new());

struct Closing(PathBuf);

impl Drop for Closing {
    fn drop(&mut self) {
        CLOSING.lock_unpoisoned().remove(&self.0);
    }
}

pub(crate) async fn wait_for_bot_close(dir: &std::path::Path) {
    let key = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    let waiting = CLOSING
        .lock_unpoisoned()
        .get(&key)
        .map(watch::Sender::subscribe);
    if let Some(mut done) = waiting {
        // Removing the sender signals all waiters, including late polls.
        let _ = done.changed().await;
    }
}

struct BotStartup {
    account: Option<Arc<HeadlessAccount>>,
    runtime: tokio::runtime::Handle,
}

impl Drop for BotStartup {
    fn drop(&mut self) {
        let Some(account) = self.account.take() else {
            return;
        };
        let key = account.state.app().store().data_dir().to_owned();
        CLOSING
            .lock_unpoisoned()
            .insert(key.clone(), watch::channel(()).0);
        let closing = Closing(key);
        self.runtime.spawn(async move {
            account.shutdown().await;
            drop(account);
            drop(closing);
        });
    }
}

impl LoadedBot {
    /// Opens the bot `name` in `bots_dir` (creating its folder and account when `create`; a
    /// failed create leaves nothing behind) and starts its account, host and owner service.
    /// A bot sealed with the OS keystore ([`Protector::Platform`]) is a local bot of the
    /// desktop app, which never takes code from an owner. `limits` carries how its script is
    /// kept apart (its own user, or a PID namespace). `mirrors` is shared by every bot of
    /// the process: one mirror per Space per host.
    pub async fn open(
        bots_dir: &std::path::Path,
        name: &str,
        protector: Protector<'_>,
        create: bool,
        limits: hub_bot_host::supervisor::Limits,
        mirrors: Arc<hub_bot_host::mirrors::HostMirrors>,
    ) -> Result<Self, AccountError> {
        use hub_bot_host::bot;
        let local = matches!(protector, Protector::Platform);
        let root = if create {
            bot::create_root(bots_dir, name).map_err(AccountError::new)?
        } else {
            let root = bots_dir.join(name);
            if !hub_bot_host::protocol::valid_name(name) || !root.join(bot::SETTINGS_FILE).is_file()
            {
                return Err(AccountError::new("bot_not_found"));
            }
            root
        };
        let account =
            match HeadlessAccount::open(root.join(bot::ACCOUNT_DIR), protector, create).await {
                Ok(account) => Arc::new(account),
                Err(error) => {
                    if create {
                        let _ = std::fs::remove_dir_all(&root);
                    }
                    return Err(error);
                }
            };
        if let Err(error) = account.mark_automated(name).await {
            if create {
                account.shutdown().await;
                let _ = std::fs::remove_dir_all(&root);
            }
            return Err(error);
        }
        let mut starting = BotStartup {
            account: Some(account.clone()),
            runtime: tokio::runtime::Handle::current(),
        };
        account.start().await;
        let bot = bot::Bot::open(
            name,
            &root,
            bots_dir,
            account.clone(),
            limits,
            local,
            mirrors,
        )
        .map_err(AccountError::new)?;
        let owner = hub_bot_host::owner::OwnerService::start(account.clone(), Arc::clone(&bot));
        let add = hub_bot_host::add::AddService::start(account.clone(), Arc::clone(&bot));
        starting.account = None;
        Ok(Self {
            account,
            bot,
            owner,
            add,
        })
    }

    /// Stops the owner service, the add service, the script and the account.
    pub async fn close(&self) {
        self.owner.stop();
        self.add.stop();
        self.bot.shutdown().await;
        self.account.shutdown().await;
    }
}

/// The history a bot's account holds of a Space it joins: the newest week only.
pub const BOT_JOIN_HISTORY: &str = "last_7_days";

/// What seals the account's data-at-rest key and vaults.
pub enum Protector<'a> {
    /// The server password (key file or passphrase), on a server.
    Password(&'a str),
    /// The OS keystore, for a local bot in the desktop app.
    Platform,
}

/// One bot's account over the desktop runtime.
pub struct HeadlessAccount {
    state: Arc<DesktopState>,
    data_dir: PathBuf,
    workers: Mutex<JoinSet<()>>,
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static HOLD_NETWORK_START: Arc<tokio::sync::Notify>;
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static WORKER_START: (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);
}

impl HeadlessAccount {
    /// Opens the account in `data_dir`, creating it first when `create` is set and the folder
    /// has none. A folder with an account is never re-created; one without is refused unless
    /// `create`.
    pub async fn open(
        data_dir: PathBuf,
        protector: Protector<'_>,
        create: bool,
    ) -> Result<Self, AccountError> {
        wait_for_bot_close(&data_dir).await;
        if !create && !is_initialized(&data_dir) {
            return Err(AccountError::new("bot_not_initialized"));
        }
        let password = match protector {
            Protector::Password(password) => {
                hub_store::data_key::unlock_or_create_with_password(
                    &data_dir,
                    &VaultPassword::new(password),
                )
                .map_err(|error| match error {
                    hub_store::StoreError::DataKey(_) => {
                        AccountError::new("server_password_refused")
                    }
                    _ => AccountError::new("store_open_failed"),
                })?;
                Some(password.to_owned())
            }
            Protector::Platform => {
                hub_store::data_key::unlock_or_create(&data_dir)
                    .await
                    .map_err(|_| AccountError::new("store_open_failed"))?;
                None
            }
        };
        let directory = data_dir.clone();
        let sealed = password.clone();
        let needs_platform_account =
            hub_app::run_store_work(move || -> Result<bool, AccountError> {
                let app = hub_app::HubApp::open(Some(&directory))
                    .map_err(|_| AccountError::new("store_open_failed"))?;
                if app
                    .store()
                    .local_identity()
                    .map_err(|_| AccountError::new("store_open_failed"))?
                    .is_some()
                {
                    return Ok(false);
                }
                if !create {
                    return Err(AccountError::new("bot_not_initialized"));
                }
                let Some(password) = sealed else {
                    return Ok(true);
                };
                app.create_server_account(&VaultPassword::new(&password))
                    .map_err(|_| AccountError::new("account_initialization_failed"))?;
                Ok(false)
            })?;
        if needs_platform_account {
            let app = hub_app::HubApp::open(Some(&data_dir))
                .map_err(|_| AccountError::new("store_open_failed"))?;
            app.create_account_platform_user(None)
                .await
                .map_err(|_| AccountError::new("account_initialization_failed"))?;
        }
        let open = headless_runtime::open(data_dir.clone(), None);
        #[cfg(test)]
        let open = async {
            if WORKER_START.try_with(|_| ()).is_ok() {
                return DesktopState::open_runtime_with_options(
                    Some(&data_dir),
                    false,
                    hub_net::EndpointMode::LocalOnly,
                    Default::default(),
                )
                .await
                .map(Arc::new)
                .map_err(|error| error.to_string());
            }
            open.await
        };
        let state = open.await.map_err(|error| {
            AccountError::new(error.split(':').next().unwrap_or("store_open_failed"))
        })?;
        if let Some(password) = password {
            state.app_unlock(password).await?;
        }
        Ok(Self {
            state,
            data_dir,
            workers: Mutex::default(),
        })
    }

    /// Flags the account as a bot (a BOT badge by its name everywhere), giving it the profile
    /// name `name` first when it has none; a no-op when it is flagged already.
    pub async fn mark_automated(&self, name: &str) -> Result<(), AccountError> {
        let snapshot = value(self.state.snapshot()?)?;
        if snapshot["account"]["profile"]["displayName"]
            .as_str()
            .is_none_or(str::is_empty)
        {
            self.set_profile(Some(name.to_owned()), None, None).await?;
        }
        self.state.set_automated_account(true).await?;
        Ok(())
    }

    /// Starts the account's background services, the network and the mirror revocation
    /// follower, as the desktop app does after an unlock.
    pub async fn start(&self) {
        // Reproduce the worker winning the generation race while the
        // foreground start has already returned to the bot host.
        #[cfg(test)]
        if let Ok(gate) = WORKER_START.try_with(Clone::clone) {
            let state = self.state.clone();
            self.workers.lock_unpoisoned().spawn(
                hub_app::AccountNetworkRuntime::with_session_start_gate_for_test(
                    gate,
                    async move {
                        state.keep_starting_network(|_| {}).await;
                    },
                ),
            );
            return;
        }
        self.start_workers();
        #[cfg(test)]
        if let Ok(entered) = HOLD_NETWORK_START.try_with(Arc::clone) {
            entered.notify_one();
            std::future::pending::<()>().await;
        }
        headless_runtime::network_start(&self.state).await;
    }

    fn start_workers(&self) {
        let mut workers = self.workers.lock_unpoisoned();
        let mut revocations = self.state.headless_subscribe_mirror_revocations();
        let state = Arc::clone(&self.state);
        workers.spawn(async move {
            loop {
                state.take_mirror_revocations().await;
                if revocations.changed().await.is_err() {
                    return;
                }
            }
        });
        workers.spawn(resync_channel_yapps(Arc::clone(&self.state)));
        let mut events = headless_runtime::start_services_in(&self.state, &mut workers);
        workers.spawn(async move { while events.recv().await.is_some() {} });
        // Space onboarding: a bot is never held; its host accepts for it in
        // every Space whose governance changed (docs/design/space-onboarding.md).
        let mut changes = self.state.subscribe_state_invalidations();
        let state = Arc::clone(&self.state);
        workers.spawn(async move {
            loop {
                let invalidation = match changes.recv().await {
                    Ok(invalidation) => invalidation,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                let rooms: std::collections::BTreeSet<_> = invalidation
                    .scopes
                    .as_slice()
                    .iter()
                    .filter_map(|scope| match scope {
                        hub_app::StateInvalidationScope::Space { room_id } => Some(*room_id),
                        hub_app::StateInvalidationScope::SpaceMember {
                            room_id,
                            account_id,
                        } if *account_id == invalidation.account_id => Some(*room_id),
                        _ => None,
                    })
                    .collect();
                for room_id in rooms {
                    state.accept_space_onboarding_as_bot(room_id).await;
                    if invalidation.scopes.as_slice().contains(
                        &hub_app::StateInvalidationScope::SpaceMember {
                            room_id,
                            account_id: invalidation.account_id,
                        },
                    ) {
                        state.announce_joined_bot(room_id).await;
                    }
                }
            }
        });
    }

    pub async fn shutdown(&self) {
        // A worker can hold the network transition with newly spawned
        // sessions that it has not yet handed to the supervisor. Let that
        // transition settle and shut down its owner before aborting workers.
        self.state.shutdown_network().await;
        let mut workers = std::mem::take(&mut *self.workers.lock_unpoisoned());
        workers.shutdown().await;
    }

    /// The account id, lowercase hex.
    #[must_use]
    pub fn account_id(&self) -> Option<String> {
        self.state
            .event_account_id()
            .map(|account| crate::state::encode_id(account.as_bytes()))
    }

    /// Every state change hub-app publishes; the bot event source reads these.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<StateInvalidation> {
        self.state.subscribe_state_invalidations()
    }

    // Use the app's resolver, including its code cache, expiry and account checks.
    // Redemption contacts the issuer, so no extra preview dial is needed.
    async fn resolve_join(
        &self,
        input: &str,
    ) -> Result<hub_app::ScopedJoinPreviewLink, AccountError> {
        use hub_app::{ScopedJoinPreviewStatus as Status, ScopedPreviewDial};
        let input = hub_app::ScopedJoinPreviewer::join_input(input);
        let preview = self
            .state
            .checked_join_preview(&input, ScopedPreviewDial::Unasked)
            .await?;
        match preview.status {
            Status::Expired => return Err(AccountError::new("code_expired")),
            Status::Revoked | Status::NotForYou => {
                return Err(AccountError::new("scoped_rejected"));
            }
            Status::Invalid => return Err(AccountError::new("scoped_invalid_input")),
            Status::NeedsUpdate if preview.link.is_none() => {
                return Err(AccountError::new("code_unsupported"));
            }
            // A valid link can still be redeemed if the peer cannot answer previews.
            _ => {}
        }
        preview
            .link
            .ok_or_else(|| AccountError::new("code_unreachable"))
    }

    /// Join by Space code, invite or join link. Pending approvals carry the Space id.
    pub async fn join(
        &self,
        link: String,
        display_name: Option<String>,
    ) -> Result<String, AccountError> {
        use crate::state::ScopedRedeemJoinLinkResponse as Joined;
        use hub_app::ScopedJoinLinkKind;

        let resolved = self.resolve_join(&link).await?;
        self.state
            .scoped_choose_join_history(
                crate::state::encode_id(resolved.room_id.as_bytes()),
                BOT_JOIN_HISTORY.to_owned(),
            )
            .await?;
        // A request can be visible to approvers before the signed member
        // card is available. Use the configured profile for unnamed requests.
        let display_name = if resolved.kind == ScopedJoinLinkKind::Join && display_name.is_none() {
            value(self.state.snapshot()?)?["account"]["profile"]["displayName"]
                .as_str()
                .filter(|name| {
                    hub_core::room_scoped_session::typed_join_link_text(Some(name), None).is_ok()
                })
                .map(str::to_owned)
        } else {
            display_name
        };
        match resolved.kind {
            ScopedJoinLinkKind::Invite => Ok(self
                .state
                .scoped_redeem_invite_link(resolved.link_text)
                .await?
                .space_id),
            ScopedJoinLinkKind::Join => match self
                .state
                .scoped_redeem_join_link(resolved.link_text, display_name, None)
                .await?
            {
                Joined::Joined { space_id } => Ok(space_id),
                Joined::RequestPending { space_id } | Joined::Queued { space_id } => {
                    Err(AccountError::new(format!("server_join_pending:{space_id}")))
                }
            },
        }
    }

    /// How much of `space_id`'s history this account holds: `last_7_days`, `last_30_days`,
    /// `last_90_days` or `all`.
    pub async fn history_window(&self, space_id: &str) -> Result<String, AccountError> {
        use hub_store::RoomScopedHistoryChoice as Choice;
        let room = RoomId::from_bytes(
            data_encoding::HEXLOWER
                .decode(space_id.as_bytes())
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| AccountError::new("invalid"))?,
        );
        let window = self
            .state
            .app()
            .scoped_rooms()
            .device_history_window(room)
            .map_err(|_| AccountError::new("not_found"))?;
        Ok(match window.choice {
            Choice::Last7Days => "last_7_days",
            Choice::Last30Days => "last_30_days",
            Choice::Last90Days => "last_90_days",
            Choice::All | Choice::AllNewestFirst => "all",
        }
        .to_owned())
    }

    pub async fn leave(&self, space_id: String) -> Result<(), AccountError> {
        if self.state.headless_is_mirrored(&space_id).unwrap_or(false) {
            self.state
                .headless_set_mirror_space(space_id.clone(), false)
                .await?;
        }
        self.state.scoped_leave_space(space_id).await?;
        Ok(())
    }

    /// Turns `space_id`'s mirror on or off. Turning it on sets its storage limit when one is
    /// given (`Some(None)` unlimited); a new mirror without one gets the app's default.
    pub async fn set_mirror(
        &self,
        space_id: String,
        enabled: bool,
        limit_bytes: Option<Option<u64>>,
    ) -> Result<(), AccountError> {
        let saved = value(
            self.state
                .headless_set_mirror_space(space_id.clone(), enabled)
                .await?,
        )?;
        if saved["saved"] != json!(true) {
            return Err(AccountError::new("scoped_storage_unavailable"));
        }
        if enabled && let Some(limit_bytes) = limit_bytes {
            self.state
                .headless_set_mirror_limit(space_id, limit_bytes)
                .await?;
        }
        Ok(())
    }

    /// Replaces every mirrored Space's file mode (the server config keeps them).
    pub fn set_mirror_file_modes(&self, modes: &BTreeMap<String, MirrorFiles>) {
        let modes = modes
            .iter()
            .filter_map(|(space, files)| Some((parse_room(space)?, files.mode())))
            .collect();
        self.state.app().scoped_rooms().set_mirror_file_modes(modes);
    }

    /// The Spaces, the mirrors with what they hold, and the network state.
    pub async fn status(&self) -> Result<Value, AccountError> {
        let spaces = value(self.state.scoped_list_spaces().await?)?;
        let mirrors = value(self.state.headless_mirror_spaces().await?)?;
        let network = self.state.network_diagnostic_snapshot().await;
        Ok(json!({
            "account": self.account_id(),
            "spaces": spaces["spaces"],
            "mirrors": mirrors["status"],
            "diskPauses": mirrors["diskPauses"],
            "network": {
                "state": network.network_owner,
                "lastFailure": network.last_refresh_failure,
            },
        }))
    }

    pub async fn storage_snapshot(&self) -> Result<Value, AccountError> {
        let snapshot = self.state.storage_snapshot().await?;
        value(snapshot)
    }

    /// Removes what the prune matches, or with `dry_run` only answers
    /// `{"dryRun": true, "wouldRemove", "wouldFreeBytes"}` and removes nothing.
    pub async fn storage_prune(
        &self,
        older_than_ms: u64,
        target_bytes: Option<u64>,
        scope_key: Option<String>,
        kind: Option<String>,
        only_channels: Option<Vec<String>>,
        dry_run: bool,
    ) -> Result<Value, AccountError> {
        let binding = self.storage_binding().await?;
        let answer = self
            .state
            .storage_prune(
                binding,
                crate::state::StoragePruneInput {
                    older_than_age_ms: Some(older_than_ms),
                    target_bytes,
                    scope_key,
                    kind,
                    only_channels,
                    dry_run,
                },
            )
            .await
            .map_err(AccountError::new)?;
        if dry_run {
            return Ok(json!({
                "dryRun": true,
                "wouldRemove": answer.removed,
                "wouldFreeBytes": answer.freed_bytes,
            }));
        }
        value(answer)
    }

    pub async fn storage_gc(&self) -> Result<Value, AccountError> {
        let binding = self.storage_binding().await?;
        value(
            self.state
                .storage_prune(
                    binding,
                    crate::state::StoragePruneInput {
                        older_than_age_ms: None,
                        target_bytes: Some(0),
                        scope_key: None,
                        kind: None,
                        only_channels: None,
                        dry_run: false,
                    },
                )
                .await
                .map_err(AccountError::new)?,
        )
    }

    pub async fn storage_unshare(
        &self,
        file: Option<String>,
        chat: Option<String>,
        unshared: bool,
    ) -> Result<Value, AccountError> {
        let (kind, key) = match (file, chat) {
            (Some(file), None) => ("file", file),
            (None, Some(chat)) => ("chat", chat),
            _ => return Err(AccountError::new("storage_invalid_selection")),
        };
        self.state
            .storage_unshare(crate::state::StorageUnshareInput {
                kind: kind.to_owned(),
                key,
                unshared,
            })
            .await
            .map_err(AccountError::new)?;
        Ok(json!({ "unshared": unshared }))
    }

    async fn storage_binding(&self) -> Result<crate::state::LocalDeviceBinding, AccountError> {
        let status = self.state.current_device_revocation().await?;
        if status.revoked || status.reason.is_some() {
            return Err(AccountError::new("device_revoked"));
        }
        Ok(status.binding)
    }

    pub async fn spaces(&self) -> Result<Value, AccountError> {
        // A group chat is a scoped room on the same engine, so a bot's Spaces
        // are its Spaces and groups together: events, commands and replies
        // must reach both.
        let mut listed = value(self.state.scoped_list_spaces().await?)?;
        let groups = self.state.scoped_list_groups().await?;
        let rows = listed["spaces"]
            .as_array_mut()
            .ok_or_else(|| AccountError::new("state_unavailable"))?;
        for group in groups {
            if rows
                .iter()
                .any(|row| row["spaceId"] == group.group_id.as_str())
            {
                continue;
            }
            rows.push(json!({
                "spaceId": group.group_id,
                "name": group.name,
                "isGroup": true,
            }));
        }
        Ok(listed)
    }

    pub async fn channels(&self, space_id: String) -> Result<Value, AccountError> {
        value(self.state.scoped_space_channels(space_id).await?)
    }

    /// The newest `limit` messages of a channel, or of a thread when `thread` names its anchor.
    pub async fn messages(
        &self,
        space_id: String,
        channel_id: String,
        thread: Option<String>,
        limit: usize,
    ) -> Result<Value, AccountError> {
        match thread {
            Some(anchor) => value(
                self.state
                    .scoped_thread_messages(space_id, channel_id, anchor, None, limit)
                    .await?,
            ),
            None => value(
                self.state
                    .scoped_channel_messages(space_id, channel_id, None, limit)
                    .await?,
            ),
        }
    }

    /// The message created by `create_operation_id`, with its neighbours.
    pub async fn message_around(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        radius: usize,
    ) -> Result<Value, AccountError> {
        value(
            self.state
                .scoped_channel_messages_around(
                    space_id,
                    channel_id,
                    create_operation_id,
                    radius.clamp(1, 50),
                )
                .await?,
        )
    }

    pub async fn reactors(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
        emoji: String,
        limit: usize,
    ) -> Result<Value, AccountError> {
        value(
            self.state
                .scoped_message_reactors(space_id, channel_id, message_id, emoji, limit)
                .await?,
        )
    }

    pub async fn members_page(
        &self,
        space_id: String,
        after: Option<String>,
        limit: usize,
    ) -> Result<Value, AccountError> {
        value(
            self.state
                .scoped_space_members_page(space_id, after, limit)
                .await?,
        )
    }

    pub async fn members_by_id(
        &self,
        space_id: String,
        accounts: Vec<String>,
    ) -> Result<Value, AccountError> {
        value(
            self.state
                .scoped_space_members_by_id(space_id, accounts)
                .await?,
        )
    }

    pub async fn bans(&self, space_id: String) -> Result<Value, AccountError> {
        value(self.state.scoped_space_bans(space_id).await?)
    }

    /// Sends text (with a reply, in a thread), files by path, or a Space sticker, with a bot's
    /// embeds and components.
    #[allow(clippy::too_many_arguments)]
    pub async fn send(
        &self,
        space_id: String,
        channel_id: String,
        thread: Option<String>,
        text: String,
        reply_to: Option<String>,
        files: Vec<PathBuf>,
        sticker: Option<String>,
        rich: ScopedBotRich,
    ) -> Result<Value, AccountError> {
        let bot_rich = rich.embeds.is_some() || rich.components.is_some();
        let sent = if let Some(pack_item) = sticker {
            self.state
                .scoped_send_sticker(
                    space_id,
                    channel_id,
                    StickerSendInput::Space { pack_item },
                    reply_to,
                    thread,
                )
                .await
                .map(value)??
        } else if !files.is_empty() {
            let selection = value(self.state.register_space_attachment_selection(
                space_id.clone(),
                channel_id.clone(),
                files,
            )?)?;
            let token = selection["selectionToken"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let selection: ScopedAttachmentSelectionRef = serde_json::from_value(json!({
                "selectionToken": selection["selectionToken"],
                "generation": selection["generation"],
            }))
            .map_err(|_| AccountError::new("internal"))?;
            let text = (!text.is_empty()).then_some(text);
            let result = if bot_rich {
                self.state
                    .scoped_send_bot_attachments(
                        space_id.clone(),
                        channel_id.clone(),
                        text,
                        reply_to,
                        thread,
                        rich,
                        selection,
                    )
                    .await
            } else {
                self.state
                    .scoped_send_attachments(
                        space_id.clone(),
                        channel_id.clone(),
                        text,
                        reply_to,
                        thread,
                        Vec::new(),
                        None,
                        selection,
                    )
                    .await
            };
            match result {
                Ok(sent) => value(sent)?,
                Err(error) => {
                    let _ = self
                        .state
                        .discard_space_attachment_selection(space_id, channel_id, token);
                    return Err(error.into());
                }
            }
        } else if bot_rich {
            let operation = self
                .state
                .scoped_send_bot_message(space_id, channel_id, thread, reply_to, text, rich)
                .await?;
            json!({"operationId": operation})
        } else {
            self.state
                .scoped_send_text_for_request(
                    space_id,
                    channel_id,
                    text,
                    reply_to,
                    thread,
                    Vec::new(),
                    None,
                    None,
                )
                .await
                .map(value)??
        };
        Ok(json!({"message_id": sent["operationId"]}))
    }

    /// Posts a Yapp with the app's own send path: a catalog id resolves through the
    /// signed catalog the account fetched, or a `.xdc` the host already checked inside the
    /// package folder is read and titled by the request or its file name.
    pub async fn send_yapp(
        &self,
        space_id: String,
        channel_id: String,
        yapp: YappSource,
        title: Option<String>,
    ) -> Result<Value, AccountError> {
        let (file_name, stem, bundle) = match yapp {
            YappSource::Catalog { id } => {
                #[cfg(not(feature = "gui"))]
                {
                    let _ = id;
                    return Err(AccountError::new("webxdc_catalog_not_configured"));
                }
                #[cfg(feature = "gui")]
                {
                    let (id, _version, bytes) =
                        crate::webxdc_catalog::download_catalog_app(&self.state, &id)
                            .await
                            .map_err(|error| AccountError::new(error.code()))?;
                    (format!("{id}.xdc"), id, bytes)
                }
            }
            YappSource::Bundle { file_name, bytes } => {
                let stem = file_name
                    .strip_suffix(".xdc")
                    .unwrap_or(&file_name)
                    .to_owned();
                (file_name, stem, bytes)
            }
            YappSource::Package { path } => {
                let file_name = path
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
                    .unwrap_or("app.xdc")
                    .to_owned();
                let stem = file_name
                    .strip_suffix(".xdc")
                    .unwrap_or(&file_name)
                    .to_owned();
                use tokio::io::AsyncReadExt;
                let file = tokio::fs::File::open(&path)
                    .await
                    .map_err(|_| AccountError::new("not_found"))?;
                let mut bytes = Vec::new();
                const MAX_YAPP_BYTES: u64 = 10 * 1024 * 1024;
                file.take(MAX_YAPP_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|_| AccountError::new("not_found"))?;
                if bytes.is_empty() || bytes.len() as u64 > MAX_YAPP_BYTES {
                    return Err(AccountError::new("invalid"));
                }
                (file_name, stem, bytes)
            }
        };
        let name = yapp_name(&title.unwrap_or(stem));
        let bundle_hash = hub_core::webxdc::app_bundle_hash(&bundle);
        let sent = self
            .state
            .scoped_send_app(
                &space_id,
                &channel_id,
                file_name,
                bundle,
                Some((name, None, bundle_hash)),
            )
            .await?;
        let instance = self
            .state
            .webxdc_channel_instance(&space_id, &channel_id, &sent.operation_id)
            .await?
            .ok_or_else(|| AccountError::new("webxdc_instance_missing"))?;
        let self_addr =
            WebxdcAddressKey::for_instance_salt(&instance.salt).account_addr(instance.account);
        Ok(
            json!({"instance": instance.instance_hex(), "message_id": sent.operation_id,
            "self_addr": self_addr}),
        )
    }

    /// Writes one update into a channel Yapp as this account; answers `{}`.
    pub async fn update_yapp(
        &self,
        instance: String,
        payload: String,
        summary: String,
    ) -> Result<Value, AccountError> {
        let key = self
            .state
            .webxdc_device_key()
            .await
            .map_err(|_| AccountError::new("webxdc_unavailable"))?;
        self.state
            .webxdc_send_update(instance, &key, payload, summary, false)
            .await?;
        Ok(json!({}))
    }

    /// Creates a native poll through the same path the app's composer uses.
    pub async fn send_poll(
        &self,
        space_id: String,
        channel_id: String,
        question: String,
        options: Vec<String>,
        multiple: bool,
        duration_s: u64,
    ) -> Result<Value, AccountError> {
        let now = hub_core::time::unix_now_ms().map_err(|_| AccountError::new("internal"))?;
        let ends_at_ms = now.saturating_add(duration_s.saturating_mul(1_000));
        let sent = value(
            self.state
                .scoped_create_poll(
                    space_id,
                    channel_id,
                    question,
                    options,
                    multiple,
                    false,
                    Some(ends_at_ms),
                )
                .await?,
        )?;
        Ok(json!({"poll": sent["messageId"], "message_id": sent["operationId"]}))
    }

    /// Every channel Yapp this device holds, with its newest local serial.
    pub async fn yapps(&self) -> Result<Value, AccountError> {
        let account = self
            .state
            .event_account_id()
            .ok_or_else(|| AccountError::new("account_no_open"))?;
        let records = self
            .state
            .app()
            .store()
            .webxdc_state()
            .instances(account)
            .map_err(|_| AccountError::new("internal"))?;
        let yapps: Vec<Value> = records
            .into_iter()
            .filter_map(|record| {
                let (space, channel) = yapp_place(&record)?;
                Some(json!({
                    "instance": record.instance_hex(),
                    "space": space,
                    "channel": channel,
                    "serial": record.next_serial.saturating_sub(1),
                }))
            })
            .collect();
        Ok(json!({"yapps": yapps}))
    }

    /// One channel Yapp's updates after a local serial, oldest first.
    pub async fn yapp_updates(
        &self,
        instance_hex: String,
        after_serial: u64,
        limit: usize,
    ) -> Result<Value, AccountError> {
        let instance = hub_app::webxdc::decode_instance_hex(&instance_hex)
            .ok_or_else(|| AccountError::new("invalid"))?;
        let account = self
            .state
            .event_account_id()
            .ok_or_else(|| AccountError::new("account_no_open"))?;
        let record = self
            .state
            .app()
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| AccountError::new("internal"))?
            .ok_or_else(|| AccountError::new("not_found"))?;
        let (space, channel) = yapp_place(&record).ok_or_else(|| AccountError::new("not_found"))?;
        let address_key = WebxdcAddressKey::for_instance_salt(&record.salt);
        let key = self
            .state
            .webxdc_device_key()
            .await
            .map_err(|_| AccountError::new("webxdc_unavailable"))?;
        let raw = self
            .state
            .app()
            .store()
            .webxdc_state()
            .updates(&key, account, &instance, after_serial, limit.clamp(1, 50))
            .map_err(|_| AccountError::new("internal"))?;
        // A1 residue: the cursor is the last raw row examined, before carries or unparseable
        // payloads are filtered, so a page of them never jumps over later real updates.
        let page_rows = raw.len();
        let page_last_serial = raw
            .last()
            .map_or(after_serial, |update| update.local_serial);
        let updates: Vec<Value> = raw
            .into_iter()
            .filter(|update| !update.carry)
            .filter_map(|update| {
                Some(json!({
                    "local_serial": update.local_serial,
                    "serial": update.author_serial,
                    "sender": crate::state::encode_id(update.author_account.as_bytes()),
                    "sender_addr": address_key.account_addr(update.author_account),
                    "payload": serde_json::from_slice::<Value>(&update.payload).ok()?,
                }))
            })
            .collect();
        Ok(json!({
            "instance": instance_hex,
            "space": space,
            "channel": channel,
            "latest_serial": record.next_serial.saturating_sub(1),
            "page_last_serial": page_last_serial,
            "page_rows": page_rows,
            "updates": updates,
        }))
    }

    pub async fn edit(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        text: String,
        rich: ScopedBotRich,
    ) -> Result<(), AccountError> {
        self.state
            .scoped_edit_bot_message(space_id, channel_id, create_operation_id, text, rich)
            .await?;
        Ok(())
    }

    pub async fn delete(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
    ) -> Result<(), AccountError> {
        self.state
            .scoped_delete_message(space_id, channel_id, create_operation_id)
            .await?;
        Ok(())
    }

    /// Adds or removes the account's reaction; `message_id` is the message's own id.
    pub async fn react(
        &self,
        space_id: String,
        channel_id: String,
        message_id: String,
        emoji: String,
        present: bool,
    ) -> Result<(), AccountError> {
        self.state
            .scoped_set_reaction(space_id, channel_id, message_id, emoji, present)
            .await?;
        Ok(())
    }

    /// A thread on `anchor` (then `text` is its first message), or a new post with `text`.
    pub async fn create_thread(
        &self,
        space_id: String,
        channel_id: String,
        title: String,
        anchor: Option<String>,
        text: String,
    ) -> Result<String, AccountError> {
        match anchor {
            Some(anchor) => {
                self.state
                    .scoped_create_thread(
                        space_id.clone(),
                        channel_id.clone(),
                        anchor.clone(),
                        title,
                    )
                    .await?;
                if !text.is_empty() {
                    self.send(
                        space_id,
                        channel_id,
                        Some(anchor.clone()),
                        text,
                        None,
                        Vec::new(),
                        None,
                        ScopedBotRich::default(),
                    )
                    .await?;
                }
                Ok(anchor)
            }
            None => {
                let started = value(
                    self.state
                        .scoped_start_thread(space_id, channel_id, title, text, None, Vec::new())
                        .await?,
                )?;
                Ok(started["threadId"].as_str().unwrap_or_default().to_owned())
            }
        }
    }

    pub async fn time_out(
        &self,
        space_id: String,
        account_id: String,
        duration_ms: u64,
    ) -> Result<(), AccountError> {
        self.state
            .scoped_time_out_member(space_id, account_id, Some(duration_ms))
            .await?;
        Ok(())
    }

    pub async fn kick(&self, space_id: String, account_id: String) -> Result<(), AccountError> {
        self.state.scoped_kick_member(space_id, account_id).await?;
        Ok(())
    }

    pub async fn ban(&self, space_id: String, account_id: String) -> Result<(), AccountError> {
        self.state
            .scoped_ban_member(space_id, account_id, None)
            .await?;
        Ok(())
    }

    /// Sets the account's own profile; an absent field keeps its value.
    pub async fn set_profile(
        &self,
        name: Option<String>,
        about: Option<String>,
        avatar_png: Option<Vec<u8>>,
    ) -> Result<(), AccountError> {
        let snapshot = value(self.state.snapshot()?)?;
        let profile = &snapshot["account"]["profile"];
        let current = |field: &str| profile[field].as_str().unwrap_or_default().to_owned();
        let avatar = avatar_png.map(|png| crate::state::ProfileAvatarInput::Set {
            avatar_base64: data_encoding::BASE64.encode(&png),
        });
        self.state
            .update_profile(
                name.unwrap_or_else(|| current("displayName")),
                about.unwrap_or_else(|| current("about")),
                current("status"),
                avatar,
                None,
            )
            .await?;
        Ok(())
    }

    /// Sends a friend request with a friend invite link; answers the request.
    pub async fn friend_add(&self, invite: String) -> Result<Value, AccountError> {
        let name = value(self.state.snapshot()?)?["account"]["profile"]["displayName"]
            .as_str()
            .unwrap_or("Bot")
            .to_owned();
        value(self.state.request_friend(invite, name).await?)
    }

    pub async fn friend_remove(&self, account: String) -> Result<(), AccountError> {
        self.state.remove_friend(account).await?;
        Ok(())
    }

    /// The account's contacts: friends and pending requests.
    pub fn friends(&self) -> Result<Value, AccountError> {
        let snapshot = value(self.state.snapshot()?)?;
        let friends: Vec<Value> = snapshot["account"]["contacts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                json!({"account": c["accountId"], "state": c["state"],
                    "name": c["profile"]["displayName"], "requestId": c["requestId"],
                    "canAccept": c["canAccept"]})
            })
            .collect();
        Ok(json!({"friends": friends}))
    }

    pub async fn friend_accept(&self, request_id: String) -> Result<(), AccountError> {
        self.state.accept_contact(request_id).await?;
        Ok(())
    }

    /// The account's friend invite (`hubfriend1:…`), made when it has none yet.
    pub async fn friend_invite(&self) -> Result<Value, AccountError> {
        let snapshot = value(self.state.prepare_friend_invite().await?)?;
        let invite = snapshot["account"]["friendInvite"].clone();
        if invite.is_null() {
            return Err(AccountError::new("friend_invite_unavailable"));
        }
        Ok(json!({ "invite": invite }))
    }

    /// The bot's add codes: the permanent lookup code and the 24 hour short
    /// code, published under the bot-add subject.
    pub async fn bot_add_code(
        &self,
        policy: hub_core::bot_add::BotAddPolicy,
    ) -> Result<Value, AccountError> {
        value(self.state.bot_add_code(policy).await?)
    }

    /// The local profile pieces an "Add a bot" card shows.
    pub fn bot_card(&self) -> Result<Value, AccountError> {
        let account = self
            .state
            .event_account_id()
            .ok_or_else(|| AccountError::new("state_unavailable"))?;
        let card = self
            .state
            .app()
            .local_bot_card(account)
            .ok_or_else(|| AccountError::new("state_unavailable"))?;
        let commands: Vec<Value> = card
            .commands
            .iter()
            .map(|command| {
                json!({
                    "name": command.name.as_str(),
                    "description": command.description.as_str(),
                })
            })
            .collect();
        Ok(json!({
            "name": card.name,
            "about": card.about,
            "automated": card.automated,
            "avatarPng": card.avatar.map(|avatar| data_encoding::BASE64.encode(&avatar)),
            "commands": commands,
        }))
    }

    /// Whether this account is currently a member of `space`.
    pub fn is_member(&self, space: String) -> Result<Value, AccountError> {
        let room = parse_room(&space).ok_or_else(|| AccountError::new("invalid"))?;
        let account = self
            .state
            .event_account_id()
            .ok_or_else(|| AccountError::new("state_unavailable"))?;
        let member = self
            .state
            .app()
            .scoped_rooms()
            .is_member(room, account)
            .map_err(|_| AccountError::new("state_unavailable"))?;
        Ok(json!({ "member": member }))
    }

    /// Whether `code` is a live bot add code of this account.
    pub fn bot_add_code_lives(&self, code: String) -> Result<Value, AccountError> {
        let live = self
            .state
            .app()
            .short_codes()
            .bot_add_code_lives(&code, now_ms())
            .map_err(|_| AccountError::new("state_unavailable"))?;
        Ok(json!({ "live": live }))
    }

    /// Whether `request`'s device is a current device of its requester in
    /// this account's own copy of the requester's governance.
    pub fn bot_add_requester_known(&self, request: &hub_core::bot_add::BotAddRequest) -> Value {
        json!({ "known": self.state.app().bot_add_requester_device_known(request) })
    }

    /// Verifies one add request against this device's own synced room copy.
    pub fn verify_bot_add_request(
        &self,
        space: String,
        request: hub_core::bot_add::BotAddRequest,
        invite: String,
    ) -> Result<Value, AccountError> {
        let room = parse_room(&space).ok_or_else(|| AccountError::new("invalid"))?;
        // A copy this device cannot read yet answers "not yet": the bot polls
        // until its deadline and then refuses (fail closed).
        Ok(
            match self
                .state
                .app()
                .scoped_rooms()
                .verify_bot_add_request(room, &request, &invite)
            {
                Ok(Ok(())) => json!({ "verified": true }),
                Ok(Err(refusal)) => json!({ "verified": false, "refusal": refusal.as_str() }),
                Err(_) => json!({ "verified": false }),
            },
        )
    }

    /// One friend packet of `content_type` to the friend `account`.
    pub async fn send_packet(
        &self,
        account: String,
        content_type: String,
        payload: Vec<u8>,
    ) -> Result<(), AccountError> {
        self.state
            .send_packet(account, content_type, payload)
            .await?;
        Ok(())
    }

    /// A direct message to `account_id` (a bot's ephemeral reply): delivered only where the
    /// accounts may message each other, as any person's.
    pub async fn send_direct(&self, account_id: String, text: String) -> Result<(), AccountError> {
        self.state
            .send_direct_message_for_request(account_id, text, None, None)
            .await?;
        Ok(())
    }

    /// A DM with files by path (the caller checked them) and an optional caption.
    pub async fn send_direct_files(
        &self,
        account_id: String,
        text: String,
        files: Vec<PathBuf>,
    ) -> Result<Value, AccountError> {
        let selection = value(
            self.state
                .register_dm_attachment_selection(account_id.clone(), files)?,
        )?;
        let token = selection["selectionToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let selection: DmAttachmentSelectionRef = serde_json::from_value(json!({
            "selectionToken": selection["selectionToken"],
            "generation": selection["generation"],
        }))
        .map_err(|_| AccountError::new("internal"))?;
        let text = (!text.is_empty()).then_some(text);
        match self
            .state
            .dm_send_attachments_labelled(
                account_id.clone(),
                text,
                None,
                selection,
                false,
                Vec::new(),
            )
            .await
        {
            Ok(sent) => Ok(json!({"delivery_id": value(sent)?["deliveryId"]})),
            Err(error) => {
                let _ = self
                    .state
                    .discard_dm_attachment_selection(account_id, token);
                Err(error.into())
            }
        }
    }

    /// The newest `limit` messages of the DM with `account_id` ([`dm_rows`]).
    pub async fn direct_messages(
        &self,
        account_id: String,
        limit: usize,
    ) -> Result<Value, AccountError> {
        let page = value(self.state.conversation_page(account_id, None).await?)?;
        Ok(json!({"messages": dm_rows(&page, limit)}))
    }
}

/// A checked Yapp's manifest name, icon hash and bundle hash.
type CheckedYapp = (String, Option<[u8; 32]>, [u8; 32]);

/// A Yapp checked as the app checks an imported one (`webxdc::checked_yapp`); a build without
/// the Yapp runtime cannot check one.
fn check_yapp(file_name: &str, bytes: &[u8]) -> Result<CheckedYapp, AccountError> {
    #[cfg(feature = "gui")]
    {
        crate::webxdc::checked_yapp(file_name, bytes)
            .map_err(|error| AccountError::new(error.code()))
    }
    #[cfg(not(feature = "gui"))]
    {
        let _ = (file_name, bytes);
        Err(AccountError::new("webxdc_unavailable"))
    }
}

impl HeadlessAccount {
    /// The Yapps this account may post: the official ones and the ones it kept.
    fn yapp_library(&self) -> Value {
        #[cfg(feature = "gui")]
        {
            let (official, kept) = crate::my_yapps::library(&self.state);
            let prefixed = |rows: Vec<Value>, prefix: &str| -> Vec<Value> {
                rows.into_iter()
                    .map(|mut row| {
                        row["id"] = json!(format!(
                            "{prefix}:{}",
                            row["id"].as_str().unwrap_or_default()
                        ));
                        row
                    })
                    .collect()
            };
            json!({"official": prefixed(official, "official"), "yapps": prefixed(kept, "bot")})
        }
        #[cfg(not(feature = "gui"))]
        {
            json!({"official": [], "yapps": []})
        }
    }

    /// One Yapp of [`Self::yapp_library`] by its prefixed id.
    fn yapp_bundle(&self, id: &str) -> Result<Value, AccountError> {
        let hash = id
            .strip_prefix("official:")
            .or_else(|| id.strip_prefix("bot:"))
            .ok_or_else(|| AccountError::new("not_found"))?;
        #[cfg(feature = "gui")]
        {
            let (file_name, bytes) = crate::my_yapps::named_bundle(&self.state, hash)
                .ok_or_else(|| AccountError::new("not_found"))?;
            Ok(json!({"fileName": file_name, "bytes": data_encoding::BASE64.encode(&bytes)}))
        }
        #[cfg(not(feature = "gui"))]
        {
            let _ = hash;
            Err(AccountError::new("webxdc_unavailable"))
        }
    }

    /// A checked Yapp as a fresh DM instance to `account`.
    async fn send_direct_yapp(
        &self,
        account: String,
        file_name: String,
        bytes: Vec<u8>,
    ) -> Result<Value, AccountError> {
        let (name, icon, hash) = check_yapp(&file_name, &bytes)?;
        let (instance, delivery) = self
            .state
            .dm_send_app(account, file_name, bytes, name, icon, hash)
            .await?;
        Ok(json!({"instance": instance, "delivery_id": value(delivery)?["deliveryId"]}))
    }
}

/// A conversation page as MCP's DM tools read it ([`AccountCall::DirectMessages`]): newest
/// first, at most `limit`, unreadable rows left out.
#[must_use]
pub fn dm_rows(page: &Value, limit: usize) -> Vec<Value> {
    let mut rows: Vec<Value> = page["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["unreadable"] != true)
        .map(|message| {
            let attachments: Vec<Value> = message["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|file| {
                    json!({"name": file["fileName"], "bytes": file["plaintextBytes"],
                        "mediaType": file["mediaType"]})
                })
                .collect();
            json!({
                "id": message["deliveryId"],
                "outgoing": message["direction"] == "outgoing",
                "text": message["text"],
                "createdAtMs": message["createdAtMs"],
                "attachments": attachments,
                "aiSent": message["aiSentBy"],
            })
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row["createdAtMs"].as_u64().unwrap_or(0)));
    rows.truncate(limit);
    rows
}

impl BotAccount for HeadlessAccount {
    fn account_id(&self) -> Option<String> {
        HeadlessAccount::account_id(self)
    }

    fn subscribe(&self) -> broadcast::Receiver<StateInvalidation> {
        HeadlessAccount::subscribe(self)
    }

    fn set_mirror_file_modes(&self, modes: &BTreeMap<String, MirrorFiles>) {
        HeadlessAccount::set_mirror_file_modes(self, modes);
    }

    fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    fn subscribe_owner_packets(&self) -> broadcast::Receiver<hub_app::bot_owner::BotOwnerPacket> {
        self.state.app().subscribe_bot_owner_packets()
    }

    fn subscribe_bot_add_calls(&self) -> tokio::sync::mpsc::UnboundedReceiver<hub_app::BotAddCall> {
        self.state.app().subscribe_bot_add_calls()
    }

    fn subscribe_yapp_updates(&self) -> broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice> {
        self.state.app().subscribe_webxdc_updates()
    }

    fn subscribe_bot_interactions(&self) -> broadcast::Receiver<hub_app::BotInteractionEvent> {
        self.state.bot_interaction_events()
    }

    fn declare_bot_host(&self, declarations: hub_app::BotHostDeclarations) {
        self.state.declare_bot_host(declarations);
    }

    fn reply_bot_interaction(
        &self,
        room_id: hub_core::ids::RoomId,
        sender: hub_core::ids::AccountId,
        call_id: hub_core::bot_interaction::BotCallId,
        answer: hub_app::BotReplyAnswer,
    ) -> Result<(), AccountError> {
        self.state
            .reply_bot_interaction(room_id, sender, call_id, answer)
            .map_err(AccountError::from)
    }

    fn bot_host_status(&self) -> hub_app::BotHostStatus {
        self.state.bot_host_status()
    }

    fn call(&self, call: AccountCall) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            let done = json!({});
            match call {
                AccountCall::Spaces => self.spaces().await,
                AccountCall::Channels { space } => self.channels(space).await,
                AccountCall::Messages {
                    space,
                    channel,
                    thread,
                    limit,
                } => self.messages(space, channel, thread, limit).await,
                AccountCall::MessageAround {
                    space,
                    channel,
                    id,
                    radius,
                } => self.message_around(space, channel, id, radius).await,
                AccountCall::Reactors {
                    space,
                    channel,
                    message_id,
                    emoji,
                    limit,
                } => {
                    self.reactors(space, channel, message_id, emoji, limit)
                        .await
                }
                AccountCall::MembersPage {
                    space,
                    after,
                    limit,
                } => self.members_page(space, after, limit).await,
                AccountCall::MembersById { space, accounts } => {
                    self.members_by_id(space, accounts).await
                }
                AccountCall::Bans { space } => self.bans(space).await,
                AccountCall::Send {
                    space,
                    channel,
                    thread,
                    text,
                    reply_to,
                    files,
                    sticker,
                    rich,
                } => {
                    self.send(space, channel, thread, text, reply_to, files, sticker, rich)
                        .await
                }
                AccountCall::Edit {
                    space,
                    channel,
                    id,
                    text,
                    rich,
                } => self
                    .edit(space, channel, id, text, rich)
                    .await
                    .map(|()| done),
                AccountCall::Delete { space, channel, id } => {
                    self.delete(space, channel, id).await.map(|()| done)
                }
                AccountCall::React {
                    space,
                    channel,
                    message_id,
                    emoji,
                    present,
                } => self
                    .react(space, channel, message_id, emoji, present)
                    .await
                    .map(|()| done),
                AccountCall::CreateThread {
                    space,
                    channel,
                    title,
                    anchor,
                    text,
                } => self
                    .create_thread(space, channel, title, anchor, text)
                    .await
                    .map(|thread| json!({ "thread": thread })),
                AccountCall::SendYapp {
                    space,
                    channel,
                    yapp,
                    title,
                } => self.send_yapp(space, channel, yapp, title).await,
                AccountCall::UpdateYapp {
                    instance,
                    payload,
                    summary,
                } => self.update_yapp(instance, payload, summary).await,
                AccountCall::SendPoll {
                    space,
                    channel,
                    question,
                    options,
                    multiple,
                    duration_s,
                } => {
                    self.send_poll(space, channel, question, options, multiple, duration_s)
                        .await
                }
                AccountCall::Yapps => self.yapps().await,
                AccountCall::YappUpdates {
                    instance,
                    after_serial,
                    limit,
                } => self.yapp_updates(instance, after_serial, limit).await,
                AccountCall::TimeOut {
                    space,
                    account,
                    duration_ms,
                } => self
                    .time_out(space, account, duration_ms)
                    .await
                    .map(|()| done),
                AccountCall::Kick { space, account } => {
                    self.kick(space, account).await.map(|()| done)
                }
                AccountCall::Ban { space, account } => {
                    self.ban(space, account).await.map(|()| done)
                }
                AccountCall::SetProfile {
                    name,
                    about,
                    avatar_png,
                } => self
                    .set_profile(name, about, avatar_png)
                    .await
                    .map(|()| done),
                AccountCall::SetCommands { commands } => self
                    .state
                    .set_bot_commands(commands)
                    .await
                    .map(|()| done)
                    .map_err(AccountError::from),
                AccountCall::SetAiOperated { enabled } => self
                    .state
                    .set_ai_operated(enabled)
                    .await
                    .map(|()| done)
                    .map_err(AccountError::from),
                AccountCall::SendDirect { account, text } => {
                    self.send_direct(account, text).await.map(|()| done)
                }
                AccountCall::SendDirectFiles {
                    account,
                    text,
                    files,
                } => self.send_direct_files(account, text, files).await,
                AccountCall::DirectMessages { account, limit } => {
                    self.direct_messages(account, limit).await
                }
                AccountCall::Search {
                    space,
                    channel,
                    query,
                    limit,
                } => {
                    let found = value(
                        self.state
                            .scoped_search_messages(space, channel, query, None, limit)
                            .await?,
                    )?;
                    Ok(json!({ "results": found["results"] }))
                }
                AccountCall::Roles { space } => {
                    value(self.state.scoped_space_roles(space).await?)
                }
                AccountCall::YappLibrary => Ok(self.yapp_library()),
                AccountCall::YappBundle { id } => self.yapp_bundle(&id),
                AccountCall::CheckYapp { file_name, bytes } => {
                    check_yapp(&file_name, &bytes).map(|(name, _, hash)| {
                        json!({"id": data_encoding::HEXLOWER.encode(&hash), "name": name})
                    })
                }
                AccountCall::SendDirectYapp {
                    account,
                    file_name,
                    bytes,
                } => self.send_direct_yapp(account, file_name, bytes).await,
                AccountCall::ResolveJoin { input } => self
                    .resolve_join(&input)
                    .await
                    .map(|link| Value::String(link.link_text)),
                AccountCall::Join { link } => self
                    .join(link, None)
                    .await
                    .map(|space| json!({ "space": space })),
                AccountCall::Leave { space } => self.leave(space).await.map(|()| done),
                AccountCall::SetMirror {
                    space,
                    enabled,
                    limit_bytes,
                } => self
                    .set_mirror(space, enabled, limit_bytes)
                    .await
                    .map(|()| done),
                AccountCall::FriendAdd { code } => self.friend_add(code).await,
                AccountCall::FriendRemove { account } => {
                    self.friend_remove(account).await.map(|()| done)
                }
                AccountCall::FriendList => self.friends(),
                AccountCall::FriendAccept { request_id } => {
                    self.friend_accept(request_id).await.map(|()| done)
                }
                AccountCall::FriendInvite => self.friend_invite().await,
                AccountCall::SendPacket {
                    account,
                    content_type,
                    payload,
                } => self
                    .send_packet(account, content_type, payload)
                    .await
                    .map(|()| done),
                AccountCall::BotCard => self.bot_card(),
                AccountCall::IsMember { space } => self.is_member(space),
                AccountCall::BotAddCodeLives { code } => self.bot_add_code_lives(code),
                AccountCall::BotAddRequesterKnown { request } => {
                    Ok(self.bot_add_requester_known(&request))
                }
                AccountCall::VerifyBotAddRequest {
                    space,
                    request,
                    invite,
                } => self.verify_bot_add_request(space, request, invite),
                AccountCall::StorageSnapshot => self.storage_snapshot().await,
                AccountCall::StoragePrune {
                    older_than_ms,
                    target_bytes,
                    scope,
                    kind,
                    only_channels,
                    dry_run,
                } => {
                    self.storage_prune(
                        older_than_ms,
                        target_bytes,
                        Some(scope),
                        kind,
                        only_channels,
                        dry_run,
                    )
                    .await
                }
                AccountCall::StorageUnshare {
                    file,
                    chat,
                    unshared,
                } => self.storage_unshare(file, chat, unshared).await,
                AccountCall::Status => self.status().await,
            }
        })
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn parse_room(space_id: &str) -> Option<RoomId> {
    let bytes = data_encoding::HEXLOWER.decode(space_id.as_bytes()).ok()?;
    Some(RoomId::from_bytes(bytes.try_into().ok()?))
}

/// A Yapp's instance name: plain text, at most the instance message's 80 bytes.
fn yapp_name(name: &str) -> String {
    let mut clipped = String::new();
    for character in name.chars() {
        if character.is_control() {
            continue;
        }
        if clipped.len() + character.len_utf8() > hub_core::webxdc::WEBXDC_MAX_MANIFEST_NAME_BYTES {
            break;
        }
        clipped.push(character);
    }
    let clipped = clipped.trim();
    if clipped.is_empty() {
        "Yapp".to_owned()
    } else {
        clipped.to_owned()
    }
}

/// Rank 69: a member's update to a group or Space Yapp is admitted into the channel's queue,
/// and only a sync applies it to the instance, which then announces it
/// (`HubApp::subscribe_webxdc_updates`). The desktop syncs the one app a person has open
/// (`webxdc::spawn_channel_resync`); a headless account opens none, so it syncs every Yapp it
/// holds in a channel whose content changed, and its bot's `yapp_update` events follow. After
/// missed events it syncs each channel Yapp once.
async fn resync_channel_yapps(state: Arc<DesktopState>) {
    let mut invalidations = state.subscribe_state_invalidations();
    let mut yapps = ChannelYapps::default();
    loop {
        let (account, due) = match invalidations.recv().await {
            Ok(invalidation) => {
                let channels = invalidation
                    .scopes
                    .as_ref()
                    .iter()
                    .filter_map(|scope| match scope {
                        hub_app::StateInvalidationScope::SpaceChannel {
                            room_id,
                            channel_id,
                        } => Some((*room_id, *channel_id)),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                if channels.is_empty() {
                    continue;
                }
                let account = invalidation.account_id;
                (account, yapps.of_channels(&state, account, &channels))
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let Some(account) = state.event_account_id() else {
                    continue;
                };
                (account, yapps.all(&state, account))
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        for instance in due {
            if let Err(error) = state.webxdc_channel_sync(account, &instance).await {
                tracing::debug!(%error, "headless Yapp channel re-sync failed");
            }
        }
    }
}

/// The account's channel Yapps by their channel, read from the store again only when one was
/// added or deleted: an ordinary message costs a look-up, however many Yapps the account holds.
#[derive(Default)]
struct ChannelYapps {
    read_at: Option<(hub_core::ids::AccountId, u64)>,
    by_channel: std::collections::BTreeMap<
        (hub_core::ids::RoomId, hub_core::ids::RoomChannelId),
        Vec<String>,
    >,
    /// How many times the instances were read.
    #[cfg(test)]
    reads: usize,
}

impl ChannelYapps {
    fn refresh(&mut self, state: &DesktopState, account: hub_core::ids::AccountId) {
        let webxdc = state.app().store().webxdc_state();
        // The revision is read first: a Yapp added meanwhile only causes one more read.
        let Ok(revision) = webxdc.instances_revision(account) else {
            return;
        };
        if self.read_at == Some((account, revision)) {
            return;
        }
        let Ok(records) = webxdc.instances(account) else {
            return;
        };
        #[cfg(test)]
        {
            self.reads += 1;
        }
        self.by_channel.clear();
        for record in records {
            if let WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            }
            | WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                ..
            } = record.place
            {
                self.by_channel
                    .entry((room_id, channel_id))
                    .or_default()
                    .push(record.instance_hex());
            }
        }
        self.read_at = Some((account, revision));
    }

    fn of_channels(
        &mut self,
        state: &DesktopState,
        account: hub_core::ids::AccountId,
        channels: &[(hub_core::ids::RoomId, hub_core::ids::RoomChannelId)],
    ) -> Vec<String> {
        self.refresh(state, account);
        channels
            .iter()
            .filter_map(|channel| self.by_channel.get(channel))
            .flatten()
            .cloned()
            .collect()
    }

    fn all(&mut self, state: &DesktopState, account: hub_core::ids::AccountId) -> Vec<String> {
        self.refresh(state, account);
        self.by_channel.values().flatten().cloned().collect()
    }
}

/// A channel Yapp's Space and channel as the host states them; `None` for a DM instance.
fn yapp_place(record: &hub_store::WebxdcInstance) -> Option<(String, String)> {
    let (room, channel) = match record.place {
        WebxdcPlace::Channel {
            room_id,
            channel_id,
            ..
        }
        | WebxdcPlace::AppRoom {
            room_id,
            channel_id,
            ..
        } => (room_id, channel_id),
        WebxdcPlace::Dm { .. } => return None,
    };
    Some((
        crate::state::encode_id(room.as_bytes()),
        crate::state::encode_id(channel.as_bytes()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The instances are read once and again only after one was added or deleted; a message in a
    /// channel without a Yapp reads none.
    #[test]
    fn ordinary_chat_reads_no_yapp_instances() {
        use hub_core::ids::{
            AccountId, CiphertextBlobHash, ContentId, RoomChannelId, RoomId, RoomOperationId,
        };
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([1; 32]);
        let room_id = RoomId::from_bytes([2; 32]);
        let key = hub_crypto::WebxdcStorageKey::for_device(
            &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
        );
        let channel = |n: u8| RoomChannelId::from_bytes([n; 32]);
        let add = |n: u8| {
            let salt = [n; 32];
            let record = hub_store::WebxdcInstance {
                account,
                instance: hub_core::webxdc::channel_instance_id(
                    room_id,
                    channel(n),
                    account,
                    &salt,
                ),
                created_by: account,
                place: WebxdcPlace::Channel {
                    room_id,
                    channel_id: channel(n),
                    create_operation_id: RoomOperationId::from_bytes([n; 32]),
                    bundle_origin: RoomOperationId::from_bytes([9; 32]),
                },
                salt,
                manifest_name: "App".to_owned(),
                icon_hash: None,
                bundle_hash: [5; 32],
                bundle: hub_store::WebxdcBundleRef {
                    content_id: ContentId::from_bytes([6; 32]),
                    ciphertext_blob_hash: CiphertextBlobHash::from_bytes([7; 32]),
                    ciphertext_bytes: 2,
                    plaintext_bytes: 1,
                    file_name: "app.xdc".to_owned(),
                    media_type: "application/x-webxdc".to_owned(),
                },
                next_sequence: 1,
                next_serial: 1,
                dropped_updates: 0,
                last_seen_serial: 0,
                created_at_ms: 1,
                mode: Default::default(),
            };
            let webxdc = state.app().store().webxdc_state();
            assert!(webxdc.insert_instance(&key, &record).unwrap());
            record
        };
        let first = add(1);
        let mut yapps = ChannelYapps::default();
        for _ in 0..3 {
            assert!(
                yapps
                    .of_channels(&state, account, &[(room_id, channel(40))])
                    .is_empty()
            );
        }
        assert_eq!(yapps.reads, 1);
        assert_eq!(
            yapps.of_channels(&state, account, &[(room_id, channel(1))]),
            [first.instance_hex()]
        );
        assert_eq!(yapps.reads, 1);
        let second = add(2);
        assert_eq!(
            yapps.of_channels(&state, account, &[(room_id, channel(2))]),
            [second.instance_hex()]
        );
        assert_eq!(yapps.all(&state, account).len(), 2);
        let webxdc = state.app().store().webxdc_state();
        assert!(webxdc.forget_instance(account, &first.instance).unwrap());
        assert_eq!(yapps.all(&state, account), [second.instance_hex()]);
        assert_eq!(yapps.reads, 3);
    }

    #[tokio::test]
    async fn close_during_worker_network_start_releases_the_bot_store() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let open = |create| {
            LoadedBot::open(
                dir.path(),
                "worker",
                Protector::Password("worker bot password"),
                create,
                Default::default(),
                Default::default(),
            )
        };
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let bot = WORKER_START
            .scope((entered.clone(), release.clone()), open(true))
            .await
            .unwrap();
        let id = bot.account.account_id().unwrap();
        let state = &bot.account.state;
        let account = state.event_account_id().unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            entered.notified().await;
            let binding = state.network_refresh_binding(account).unwrap();
            let unblock = async {
                // Shutdown advances the generation before it waits on
                // the worker's network transition.
                while state.network_refresh_binding_is_current(binding) {
                    tokio::task::yield_now().await;
                }
                release.notify_one();
            };
            tokio::join!(bot.close(), unblock);
        })
        .await
        .expect("the session start and close must finish");
        drop(bot);
        let reopened = open(false)
            .await
            .expect("the first reopen must acquire the store");
        assert_eq!(reopened.account.account_id(), Some(id));
        reopened.close().await;
    }

    #[tokio::test]
    async fn aborting_a_bot_open_during_network_start_releases_its_store() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let root = hub_bot_host::bot::create_root(dir.path(), "reopen").unwrap();
        let password = "temporary bot password";
        let seed = HeadlessAccount::open(
            root.join(hub_bot_host::bot::ACCOUNT_DIR),
            Protector::Password(password),
            true,
        )
        .await
        .unwrap();
        let id = seed.account_id().unwrap();
        seed.shutdown().await;
        drop(seed);

        let open = || {
            let path = dir.path().to_owned();
            async move {
                LoadedBot::open(
                    &path,
                    "reopen",
                    Protector::Password(password),
                    false,
                    Default::default(),
                    Default::default(),
                )
                .await
            }
        };
        let entered = Arc::new(tokio::sync::Notify::new());
        let opening = tokio::spawn(HOLD_NETWORK_START.scope(entered.clone(), open()));
        tokio::time::timeout(Duration::from_secs(30), entered.notified())
            .await
            .expect("the bot reached network start with its services running");
        opening.abort();
        assert!(opening.await.err().unwrap().is_cancelled());

        let reopened = tokio::time::timeout(Duration::from_secs(30), open())
            .await
            .expect("the interrupted start must finish cleaning up")
            .expect("the same bot must reopen without retrying");
        assert_eq!(reopened.account.account_id(), Some(id));
        reopened.close().await;
    }

    #[tokio::test]
    async fn the_server_account_reopens_with_its_password_and_only_with_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        assert_eq!(
            HeadlessAccount::open(path.clone(), Protector::Password("server secret"), false)
                .await
                .err()
                .unwrap()
                .code,
            "bot_not_initialized"
        );
        let first = HeadlessAccount::open(path.clone(), Protector::Password("server secret"), true)
            .await
            .unwrap();
        let id = first.account_id().unwrap();
        assert!(is_initialized(&path));
        first.shutdown().await;
        drop(first);
        let second =
            HeadlessAccount::open(path.clone(), Protector::Password("server secret"), false)
                .await
                .unwrap();
        assert_eq!(second.account_id().unwrap(), id);
        // No backup ceremony waits on a server account.
        let account = second.state.event_account_id().unwrap();
        assert!(!second.state.app().account_backup_pending(account).unwrap());
        second.shutdown().await;
    }

    /// The bot protocol's new account calls answer without a Space: the store holds no
    /// channel Yapp before one is sent.
    #[tokio::test]
    async fn a_bot_account_lists_when_it_holds_no_yapp() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        let account = HeadlessAccount::open(path, Protector::Password("server secret"), true)
            .await
            .unwrap();
        assert_eq!(
            account.call(AccountCall::Yapps).await.unwrap()["yapps"],
            json!([])
        );
        account.shutdown().await;
    }

    /// The bot account exposes hub-app's interaction surface: a receiver, declarations, the
    /// counters, and a refusal for a call that is not waiting.
    #[tokio::test]
    async fn a_bot_account_exposes_its_interaction_surface() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        let account = HeadlessAccount::open(path, Protector::Password("server secret"), true)
            .await
            .unwrap();
        let _events = account.subscribe_bot_interactions();
        assert_eq!(account.bot_host_status(), hub_app::BotHostStatus::default());
        account.declare_bot_host(hub_app::BotHostDeclarations::default());
        let refused = account
            .reply_bot_interaction(
                hub_core::ids::RoomId::from_bytes([1; 32]),
                hub_core::ids::AccountId::from_bytes([2; 32]),
                [3; 16],
                hub_app::BotReplyAnswer::Ack,
            )
            .unwrap_err();
        assert!(!refused.code.is_empty());
        account.shutdown().await;
    }

    /// Space onboarding: the bot host's acceptance path runs on every Space
    /// change; where the bot is not held (here, a Space it does not hold) it
    /// authors nothing and never fails the account.
    #[tokio::test]
    async fn a_bot_account_accepts_onboarding_only_where_it_is_held() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        let account = HeadlessAccount::open(path, Protector::Password("server secret"), true)
            .await
            .unwrap();
        account
            .state
            .accept_space_onboarding_as_bot(hub_core::ids::RoomId::from_bytes([9; 32]))
            .await;
        // The status read answers or refuses; it never panics or hangs.
        let _ = account
            .state
            .scoped_space_onboarding(crate::state::encode_id(&[9; 32]))
            .await;
        account.shutdown().await;
    }
}
