//! The headless server's facade (`apps/yappers-server`): one ordinary account opened over the
//! desktop runtime without a webview, the device mirror for the Spaces the operator turns on,
//! and the member actions its bots ask for. No swarm hook is compiled in.
//!
//! - **Keys.** No OS keystore runs on a server: the data-at-rest key and both vaults are sealed
//!   under the server password ([`ServerAccount::open`]), which the binary reads from a key file
//!   or passphrase kept outside the data folder. A script is never handed that password or a key.
//! - **Membership.** The server joins with an ordinary invite or join link and acts only with
//!   the roles the Space gives its account: mirroring needs `mirror_space` or `manage_space`,
//!   and every bot action is checked by the same governance as a person's.
//! - **Errors** are the desktop's stable command codes ([`ServerError::code`]).
use crate::headless_runtime;
use crate::state::{
    DesktopState, DesktopStateError, ScopedAttachmentSelectionRef, StickerSendInput,
};
use hub_app::{MirrorFileMode, StateInvalidation};
use hub_core::ids::RoomId;
use hub_crypto::VaultPassword;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use tokio::sync::broadcast;

/// A refusal with the desktop's stable command code (`scoped_send_paced`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerError {
    code: String,
}

impl ServerError {
    fn new(code: impl Into<String>) -> Self {
        Self { code: code.into() }
    }

    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.code)
    }
}

impl std::error::Error for ServerError {}

impl From<DesktopStateError> for ServerError {
    fn from(error: DesktopStateError) -> Self {
        Self::new(crate::command_error::CommandError::from(error).code())
    }
}

fn value(serialized: impl serde::Serialize) -> Result<Value, ServerError> {
    serde_json::to_value(serialized).map_err(|_| ServerError::new("internal"))
}

/// Whether `data_dir` holds an initialized server account, read without opening anything.
#[must_use]
pub fn is_initialized(data_dir: &std::path::Path) -> bool {
    data_dir.join(hub_store::data_key::DATA_KEY_FILE).is_file()
}

/// What a sent message is known by: its create operation, the id every later action names.
pub struct Sent {
    pub message_id: String,
}

/// The server's one account over the desktop runtime.
pub struct ServerAccount {
    state: Arc<DesktopState>,
}

impl ServerAccount {
    /// Opens the account in `data_dir` with `password`, creating it first when `create` is set
    /// and the folder has none. A folder with an account is never re-created; one without is
    /// refused unless `create`.
    pub async fn open(
        data_dir: PathBuf,
        password: &str,
        create: bool,
    ) -> Result<Self, ServerError> {
        if !create && !is_initialized(&data_dir) {
            return Err(ServerError::new("server_not_initialized"));
        }
        hub_store::data_key::unlock_or_create_with_password(
            &data_dir,
            &VaultPassword::new(password),
        )
        .map_err(|error| match error {
            hub_store::StoreError::DataKey(_) => ServerError::new("server_password_refused"),
            _ => ServerError::new("store_open_failed"),
        })?;
        {
            let directory = data_dir.clone();
            let password = password.to_owned();
            hub_app::run_store_work(move || -> Result<(), ServerError> {
                let app = hub_app::HubApp::open(Some(&directory))
                    .map_err(|_| ServerError::new("store_open_failed"))?;
                if app
                    .store()
                    .local_identity()
                    .map_err(|_| ServerError::new("store_open_failed"))?
                    .is_none()
                {
                    if !create {
                        return Err(ServerError::new("server_not_initialized"));
                    }
                    app.create_server_account(&VaultPassword::new(&password))
                        .map_err(|_| ServerError::new("account_initialization_failed"))?;
                }
                Ok(())
            })?;
        }
        let state = headless_runtime::open(data_dir, None)
            .await
            .map_err(|error| {
                ServerError::new(error.split(':').next().unwrap_or("store_open_failed"))
            })?;
        state.app_unlock(password.to_owned()).await?;
        let account = Self { state };
        account.mark_automated();
        Ok(account)
    }

    /// The BOT flag (lane feat/bot-account-flag, `HubApp::set_automated_account`): every
    /// server account is marked automated at each open. SEAM: until that API lands on master
    /// this sets nothing; wire it here and nowhere else.
    fn mark_automated(&self) {}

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
    ) -> Result<String, ServerError> {
        use crate::state::ScopedRedeemJoinLinkResponse as Joined;
        match self
            .state
            .scoped_redeem_join_link(link.clone(), display_name, None)
            .await
        {
            Ok(Joined::Joined { space_id }) => Ok(space_id),
            Ok(Joined::RequestPending { space_id } | Joined::Queued { space_id }) => {
                Err(ServerError::new(format!("server_join_pending:{space_id}")))
            }
            Err(_) => {
                let joined = value(self.state.scoped_redeem_invite_link(link).await?)?;
                Ok(joined["spaceId"].as_str().unwrap_or_default().to_owned())
            }
        }
    }

    pub async fn leave(&self, space_id: String) -> Result<(), ServerError> {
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
    ) -> Result<(), ServerError> {
        let saved = value(
            self.state
                .headless_set_mirror_space(space_id.clone(), enabled)
                .await?,
        )?;
        if saved["saved"] != json!(true) {
            return Err(ServerError::new("scoped_storage_unavailable"));
        }
        if enabled && let Some(limit_bytes) = limit_bytes {
            self.state
                .headless_set_mirror_limit(space_id, limit_bytes)
                .await?;
        }
        Ok(())
    }

    /// Replaces every mirrored Space's file mode (the server config keeps them).
    pub fn set_mirror_file_modes(&self, modes: &BTreeMap<String, MirrorFileMode>) {
        let modes = modes
            .iter()
            .filter_map(|(space, mode)| Some((parse_room(space)?, *mode)))
            .collect();
        self.state.app().scoped_rooms().set_mirror_file_modes(modes);
    }

    /// The Spaces, the mirrors with what they hold, and the network state.
    pub async fn status(&self) -> Result<Value, ServerError> {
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

    pub async fn spaces(&self) -> Result<Value, ServerError> {
        value(self.state.scoped_list_spaces().await?)
    }

    pub async fn channels(&self, space_id: String) -> Result<Value, ServerError> {
        value(self.state.scoped_space_channels(space_id).await?)
    }

    /// The newest `limit` messages of a channel, or of a thread when `thread` names its anchor.
    pub async fn messages(
        &self,
        space_id: String,
        channel_id: String,
        thread: Option<String>,
        limit: usize,
    ) -> Result<Value, ServerError> {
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
    ) -> Result<Value, ServerError> {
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
    ) -> Result<Value, ServerError> {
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
    ) -> Result<Value, ServerError> {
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
    ) -> Result<Value, ServerError> {
        value(
            self.state
                .scoped_space_members_by_id(space_id, accounts)
                .await?,
        )
    }

    pub async fn bans(&self, space_id: String) -> Result<Value, ServerError> {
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
    ) -> Result<Sent, ServerError> {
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
            .map_err(|_| ServerError::new("internal"))?;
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
        Ok(Sent {
            message_id: sent["operationId"].as_str().unwrap_or_default().to_owned(),
        })
    }

    pub async fn edit(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        text: String,
    ) -> Result<(), ServerError> {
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
    ) -> Result<(), ServerError> {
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
    ) -> Result<(), ServerError> {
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
    ) -> Result<String, ServerError> {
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
    ) -> Result<(), ServerError> {
        self.state
            .scoped_time_out_member(space_id, account_id, Some(duration_ms))
            .await?;
        Ok(())
    }

    pub async fn kick(&self, space_id: String, account_id: String) -> Result<(), ServerError> {
        self.state.scoped_kick_member(space_id, account_id).await?;
        Ok(())
    }

    pub async fn ban(&self, space_id: String, account_id: String) -> Result<(), ServerError> {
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
    ) -> Result<(), ServerError> {
        let snapshot = value(self.state.snapshot()?)?;
        let profile = &snapshot["account"]["profile"];
        let current = |field: &str| profile[field].as_str().unwrap_or_default().to_owned();
        self.state
            .update_profile(
                name.unwrap_or_else(|| current("displayName")),
                about.unwrap_or_else(|| current("about")),
                current("status"),
                None,
                None,
            )
            .await?;
        Ok(())
    }

    /// A direct message to `account_id` (a bot's ephemeral reply): delivered only where the
    /// accounts may message each other, as any person's.
    pub async fn send_direct(&self, account_id: String, text: String) -> Result<(), ServerError> {
        self.state
            .send_direct_message_for_request(account_id, text, None, None)
            .await?;
        Ok(())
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
            ServerAccount::open(path.clone(), "server secret", false)
                .await
                .err()
                .unwrap()
                .code(),
            "server_not_initialized"
        );
        let first = ServerAccount::open(path.clone(), "server secret", true)
            .await
            .unwrap();
        let id = first.account_id().unwrap();
        assert!(is_initialized(&path));
        first.shutdown().await;
        drop(first);
        let second = ServerAccount::open(path.clone(), "server secret", false)
            .await
            .unwrap();
        assert_eq!(second.account_id().unwrap(), id);
        // No backup ceremony waits on a server account.
        let account = second.state.event_account_id().unwrap();
        assert!(!second.state.app().account_backup_pending(account).unwrap());
        second.shutdown().await;
    }
}
