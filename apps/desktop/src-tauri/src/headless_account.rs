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
    DesktopState, DesktopStateError, ScopedAttachmentSelectionRef, StickerSendInput,
};
use hub_app::StateInvalidation;
use hub_bot_host::account::{AccountCall, AccountError, BotAccount, BoxFuture, MirrorFiles};
use hub_core::ids::RoomId;
use hub_crypto::VaultPassword;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use tokio::sync::broadcast;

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
        Ok(Self {
            account,
            bot,
            owner,
        })
    }

    /// Stops the owner service, the script and the account.
    pub async fn close(&self) {
        self.owner.stop();
        self.bot.shutdown();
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
        let state = headless_runtime::open(data_dir.clone(), None)
            .await
            .map_err(|error| {
                AccountError::new(error.split(':').next().unwrap_or("store_open_failed"))
            })?;
        if let Some(password) = password {
            state.app_unlock(password).await?;
        }
        Ok(Self { state, data_dir })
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
        let mut revocations = self.state.headless_subscribe_mirror_revocations();
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            loop {
                state.take_mirror_revocations().await;
                if revocations.changed().await.is_err() {
                    return;
                }
            }
        });
        let mut events = headless_runtime::start_services(&self.state);
        tokio::spawn(async move { while events.recv().await.is_some() {} });
        headless_runtime::network_start(&self.state).await;
    }

    pub async fn shutdown(&self) {
        self.state.shutdown_network().await;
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

    /// Joins with a join link (`hubjoin`-style Space link) or an invite link; answers the
    /// Space id. A link that asks for approval answers `server_join_pending`.
    pub async fn join(
        &self,
        link: String,
        display_name: Option<String>,
    ) -> Result<String, AccountError> {
        use crate::state::ScopedRedeemJoinLinkResponse as Joined;
        // A bot holds the Space lean: the newest week, never the whole history from before it
        // joined (docs/bots.md, "Storage").
        let room = hub_app::ScopedJoinLink::parse(link.trim())
            .map(|link| link.room_id())
            .or_else(|_| hub_app::ScopedInviteLink::parse(link.trim()).map(|link| link.room_id()));
        if let Ok(room) = room {
            self.state
                .scoped_choose_join_history(
                    crate::state::encode_id(room.as_bytes()),
                    BOT_JOIN_HISTORY.to_owned(),
                )
                .await?;
        }
        match self
            .state
            .scoped_redeem_join_link(link.clone(), display_name, None)
            .await
        {
            Ok(Joined::Joined { space_id }) => Ok(space_id),
            Ok(Joined::RequestPending { space_id } | Joined::Queued { space_id }) => {
                Err(AccountError::new(format!("server_join_pending:{space_id}")))
            }
            Err(_) => {
                let joined = value(self.state.scoped_redeem_invite_link(link).await?)?;
                Ok(joined["spaceId"].as_str().unwrap_or_default().to_owned())
            }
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

    pub async fn spaces(&self) -> Result<Value, AccountError> {
        value(self.state.scoped_list_spaces().await?)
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
    ) -> Result<Value, AccountError> {
        value(
            self.state
                .scoped_channel_messages_around(space_id, channel_id, create_operation_id, 1)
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

    /// Sends text (with a reply, in a thread), files by path, or a Space sticker.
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
    ) -> Result<Value, AccountError> {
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
            match self
                .state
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
            {
                Ok(sent) => value(sent)?,
                Err(error) => {
                    let _ = self
                        .state
                        .discard_space_attachment_selection(space_id, channel_id, token);
                    return Err(error.into());
                }
            }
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

    pub async fn edit(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        text: String,
    ) -> Result<(), AccountError> {
        self.state
            .scoped_edit_message(space_id, channel_id, create_operation_id, text, None)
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
                AccountCall::MessageAround { space, channel, id } => {
                    self.message_around(space, channel, id).await
                }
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
                } => {
                    self.send(space, channel, thread, text, reply_to, files, sticker)
                        .await
                }
                AccountCall::Edit {
                    space,
                    channel,
                    id,
                    text,
                } => self.edit(space, channel, id, text).await.map(|()| done),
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
                AccountCall::SendDirect { account, text } => {
                    self.send_direct(account, text).await.map(|()| done)
                }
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
                AccountCall::Status => self.status().await,
            }
        })
    }
}

fn parse_room(space_id: &str) -> Option<RoomId> {
    let bytes = data_encoding::HEXLOWER.decode(space_id.as_bytes()).ok()?;
    Some(RoomId::from_bytes(bytes.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
