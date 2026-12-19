//! The DMs of the person running the desktop app, as a local bot's MCP engine reaches them
//! ("Read my private messages", "Reply for me", docs/bots-ai-agent.md). The desktop app
//! implements [`OwnerDms`] over its own open account; yappers-server has none, so these tools
//! never exist there.
//!
//! The engine checks the owner's grant ([`super::access::OwnerPolicy`]) on every call; the
//! implementation refuses a locked chat, and signs every DM it sends with the "sent by <bot>
//! for <owner>" mark, so a recipient always sees who wrote it.
use crate::account::{AccountError, BoxFuture};
use serde_json::Value;

/// The open account of the desktop app, as an AI agent's local bot may use it.
pub trait OwnerDms: Send + Sync + 'static {
    /// The account open in the app now (lowercase hex); `None` while none is ready.
    fn owner(&self) -> Option<String>;
    /// The account's accepted friends: `{"friends": [{"account", "name"}]}`.
    fn friends(&self, owner: String) -> BoxFuture<'_, Result<Value, AccountError>>;
    /// The newest `limit` messages of the DM with `peer`, in the shape of
    /// [`crate::account::AccountCall::DirectMessages`]; a locked chat is refused
    /// (`chat_locked`).
    fn messages(
        &self,
        owner: String,
        peer: String,
        limit: usize,
    ) -> BoxFuture<'_, Result<Value, AccountError>>;
    /// Sends `text` to `peer` as the account, marked "sent by `bot_name` for the owner" with
    /// the bot's account id `bot`; answers `{"delivery_id": ...}`. A locked chat is refused.
    fn send(
        &self,
        owner: String,
        peer: String,
        text: String,
        bot: String,
        bot_name: String,
    ) -> BoxFuture<'_, Result<Value, AccountError>>;
    /// The account's My Yapps: `{"yapps": [{"id", "name", "description", "fileName"}]}`.
    fn my_yapps(&self, _owner: String) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async { Err(AccountError::new("unavailable")) })
    }
    /// One of the account's My Yapps by id: its file name and bytes.
    fn my_yapp_bundle(
        &self,
        _owner: String,
        _id: String,
    ) -> BoxFuture<'_, Result<(String, Vec<u8>), AccountError>> {
        Box::pin(async { Err(AccountError::new("unavailable")) })
    }
    /// Keeps a checked Yapp in the account's My Yapps: `{"id", "name"}`.
    fn save_yapp(
        &self,
        _owner: String,
        _file_name: String,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async { Err(AccountError::new("unavailable")) })
    }
}
