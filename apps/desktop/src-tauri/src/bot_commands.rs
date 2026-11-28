//! Bots in the desktop app (docs/bots.md, "Owners" and "Local bots"), as Tauri commands.
//!
//! - **My bots (owner side).** `bot_owner_*` pair the open account with a bot (either side's
//!   code), list its bots, send a paired bot a control command over the encrypted control
//!   channel ([`RemoteController`]) and unpair. The packets an owner receives are taken by
//!   `hub_app::bot_owner::OwnerBook` as they are committed; nothing here runs in the background.
//!   On every platform: the phone manages server bots too. Local bots are desktop only
//!   (`local_bot_commands`).
//!
//! Every refusal is `{code, message}`; the codes are the bot protocol's and the control
//! commands' (`not_found`, `invalid`, `forbidden`, `quota`, `bot_unreachable`, ...).
use crate::account_host::Active;
use crate::state::DesktopState;
use hub_bot_host::account::BoxFuture;
use hub_bot_host::control::{
    BotController, ControlCommand, ControlError, OwnerLink, RemoteController,
};
use hub_core::bot_owner::{BotControlReply, BotControlRequest, BotPairCode, BotPairRole};
use hub_core::{
    bounded::BoundedBytes,
    codec::{OpaqueExtensions, encode_canonical_body},
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

/// How long a control command waits for the bot's reply.
const REPLY_WITHIN: Duration = Duration::from_secs(30);
/// How long entering a bot's code waits for the bot to accept the friend request.
const ACCEPT_WITHIN: Duration = Duration::from_secs(20);
/// How long a proved pairing waits for the bot operator's approval (its grant).
const APPROVAL_WITHIN_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Serialize)]
pub struct BotCommandError {
    pub(crate) code: String,
    message: String,
}

impl From<ControlError> for BotCommandError {
    fn from(error: ControlError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<crate::command_error::CommandError> for BotCommandError {
    fn from(error: crate::command_error::CommandError) -> Self {
        Self::new(error.code(), "")
    }
}

impl From<crate::state::DesktopStateError> for BotCommandError {
    fn from(error: crate::state::DesktopStateError) -> Self {
        crate::command_error::CommandError::from(error).into()
    }
}

impl BotCommandError {
    pub(crate) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

pub(crate) type BotResult<T> = Result<T, BotCommandError>;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// A command from the page: `{"kind": "...", ...fields}` (docs/bots.md, "Control commands").
pub(crate) fn parse_command(command: Value) -> BotResult<ControlCommand> {
    serde_json::from_value(command).map_err(|e| BotCommandError::new("invalid", e.to_string()))
}

// ---------------------------------------------------------------------------------------------
// Owner side

/// The open account's end of the control channel.
struct AppOwnerLink {
    state: Arc<DesktopState>,
}

impl OwnerLink for AppOwnerLink {
    fn send_control(
        &self,
        bot: &str,
        kind: u16,
        body: Vec<u8>,
    ) -> BoxFuture<'_, Result<BotControlReply, ControlError>> {
        let bot = bot.to_owned();
        Box::pin(async move {
            let bot_id = crate::state::parse_account_id(&bot)
                .map_err(|_| ControlError::invalid("not an account id"))?;
            let app = self.state.app();
            let seq = app
                .paired_bots()
                .take_seq(&bot)
                .map_err(|_| ControlError::new("internal", "the owner's book could not be saved"))?
                .ok_or_else(|| {
                    ControlError::new("not_paired", "this account does not own that bot")
                })?;
            let mut request_id = [0_u8; 16];
            OsEntropy
                .fill(&mut request_id)
                .map_err(|_| ControlError::new("internal", "no system randomness"))?;
            let request = BotControlRequest {
                version: WireVersion::new(),
                request_id,
                seq,
                issued_at_ms: now_ms(),
                kind,
                body: BoundedBytes::new(body)
                    .map_err(|_| ControlError::invalid("the command is too large"))?,
                ext: OpaqueExtensions::default(),
            };
            let payload = encode_canonical_body(&request)
                .map_err(|_| ControlError::invalid("the command could not be encoded"))?;
            let reply = app.bot_owner().await_reply(bot_id, request_id);
            self.state
                .send_packet(
                    bot,
                    hub_app::bot_owner::BotOwnerPacketKind::Control
                        .content_type()
                        .to_owned(),
                    payload,
                )
                .await
                .map_err(|e| {
                    ControlError::new(crate::command_error::CommandError::from(e).code(), "")
                })?;
            match tokio::time::timeout(REPLY_WITHIN, reply).await {
                Ok(Ok(reply)) => Ok(reply),
                // A command queued longer than the freshness window is dropped by the bot
                // (or answered `expired`): either way it did not run.
                _ => Err(ControlError::new(
                    "bot_unreachable",
                    "the bot did not answer in time; the command did not run",
                )),
            }
        })
    }
}

fn contacts(state: &DesktopState) -> BotResult<Vec<Value>> {
    let snapshot = serde_json::to_value(state.snapshot()?)
        .map_err(|_| BotCommandError::new("internal", ""))?;
    Ok(snapshot["account"]["contacts"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// Sends the proof of every entered bot code whose bot has accepted this account by now.
async fn send_due_proofs(state: &DesktopState) -> BotResult<usize> {
    let Some(own) = state.event_account_id() else {
        return Ok(0);
    };
    let accepted: Vec<String> = contacts(state)?
        .into_iter()
        .filter(|c| c["state"] == "accepted")
        .filter_map(|c| c["accountId"].as_str().map(str::to_owned))
        .collect();
    let due = state.app().bot_owner().take_due_proofs(now_ms(), |bot| {
        accepted.contains(&hub_app::bot_owner::account_hex(bot))
    });
    let sent = due.len();
    for code in due {
        // The operator approves after comparing the words; its grant may come much later.
        state
            .app()
            .bot_owner()
            .expect_until(code.issuer, now_ms().saturating_add(APPROVAL_WITHIN_MS));
        let proof = hub_app::bot_owner::prove(&code, own, now_ms());
        let payload = encode_canonical_body(&proof)
            .map_err(|_| BotCommandError::new("internal", "the proof could not be encoded"))?;
        state
            .send_packet(
                hub_app::bot_owner::account_hex(code.issuer),
                hub_app::bot_owner::BotOwnerPacketKind::Pair
                    .content_type()
                    .to_owned(),
                payload,
            )
            .await?;
    }
    Ok(sent)
}

async fn friend_invite(state: &DesktopState) -> BotResult<String> {
    let snapshot = serde_json::to_value(state.prepare_friend_invite().await?)
        .map_err(|_| BotCommandError::new("internal", ""))?;
    snapshot["account"]["friendInvite"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| BotCommandError::new("friend_invite_unavailable", ""))
}

/// A code for a bot to enter (`yappers-server bot owner add <name> <code>`). The bot asks this
/// account for friendship; accepting that request completes the pairing.
#[tauri::command]
pub async fn bot_owner_issue_code(state: Active) -> BotResult<Value> {
    let own = state
        .event_account_id()
        .ok_or_else(|| BotCommandError::new("state_unavailable", ""))?;
    let invite = friend_invite(&state).await?;
    let code = state
        .app()
        .bot_owner()
        .issue_code(own, invite, now_ms())
        .map_err(|e| BotCommandError::new("pairing", e.to_string()))?;
    let text = code
        .encode()
        .map_err(|_| BotCommandError::new("internal", "the code could not be encoded"))?;
    Ok(json!({
        "code": text,
        "words": hub_app::bot_owner::pairing_words(&code),
        "expiresAtMs": code.expires_at_ms,
    }))
}

/// Enters a bot's code (`yappers-server bot owner pair <name>`): asks the bot for friendship
/// (it accepts while its code is open), then proves the code. Answers `paired` once the bot's
/// grant arrived, else `waiting` (listing again retries the proof).
#[tauri::command]
pub async fn bot_owner_enter_code(code: String, state: Active) -> BotResult<Value> {
    let code = BotPairCode::decode(code.trim())
        .map_err(|e| BotCommandError::new("invalid", e.to_string()))?;
    if code.role != BotPairRole::BOT {
        return Err(BotCommandError::new(
            "invalid",
            "this code was made by an app, not by a bot",
        ));
    }
    let bot = hub_app::bot_owner::account_hex(code.issuer);
    let own = state
        .event_account_id()
        .ok_or_else(|| BotCommandError::new("state_unavailable", ""))?;
    // The words of this redeemer: the bot's log shows the same ones beside this account.
    let words = hub_app::bot_owner::redeemer_words(&code, own);
    state
        .app()
        .bot_owner()
        .enter_bot_code(code.clone(), now_ms())
        .map_err(|e| BotCommandError::new("pairing", e.to_string()))?;
    state
        .request_friend(code.friend_invite.as_str().to_owned(), "Bot".to_owned())
        .await?;
    let deadline = tokio::time::Instant::now() + ACCEPT_WITHIN;
    let mut proved = false;
    while tokio::time::Instant::now() < deadline {
        if !proved && send_due_proofs(&state).await? > 0 {
            proved = true;
        }
        if state.app().paired_bots().list().contains_key(&bot) {
            return Ok(json!({ "bot": bot, "words": words, "state": "paired" }));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // Proved: the bot's operator approves it after comparing the words.
    let waiting = if proved {
        "waiting_approval"
    } else {
        "waiting"
    };
    Ok(json!({ "bot": bot, "words": words, "state": waiting }))
}

/// The bots this account owns, and those it is pairing with.
#[tauri::command]
pub async fn bot_owner_bots(state: Active) -> BotResult<Value> {
    send_due_proofs(&state).await?;
    let names: BTreeMap<String, Value> = contacts(&state)?
        .into_iter()
        .filter_map(|c| {
            let account = c["accountId"].as_str()?.to_owned();
            Some((account, c["profile"]["displayName"].clone()))
        })
        .collect();
    let app = state.app();
    let bots: Vec<Value> = app
        .paired_bots()
        .list()
        .into_iter()
        .map(|(account, paired)| {
            json!({
                "account": account,
                "name": names.get(&account).cloned().unwrap_or(Value::Null),
                "grantedAtMs": paired.granted_at_ms,
            })
        })
        .collect();
    let pairing: Vec<String> = app
        .bot_owner()
        .pairing(now_ms())
        .into_iter()
        .map(hub_app::bot_owner::account_hex)
        .collect();
    let confirm: Vec<Value> = app
        .bot_owner()
        .awaiting_confirmation(now_ms())
        .into_iter()
        .map(|(bot, words)| json!({ "bot": hub_app::bot_owner::account_hex(bot), "words": words }))
        .collect();
    Ok(json!({ "bots": bots, "pairing": pairing, "confirm": confirm }))
}

/// The owner confirms the words of a bot that entered this account's code
/// (`yappers-server bot owner add`): only then does the bot's grant count. Compare them with
/// the words the bot printed.
#[tauri::command]
pub async fn bot_owner_confirm(bot: String, state: Active) -> BotResult<Value> {
    let bot_id = crate::state::parse_account_id(&bot)?;
    let data_dir = state.app().store().data_dir().to_path_buf();
    state
        .app()
        .bot_owner()
        .confirm(&data_dir, bot_id, now_ms())
        .map_err(|e| BotCommandError::new("not_found", e.to_string()))?;
    Ok(json!({}))
}

/// One control command to a bot this account owns; answers the bot's result.
#[tauri::command]
pub async fn bot_owner_control(bot: String, command: Value, state: Active) -> BotResult<Value> {
    let command = parse_command(command)?;
    let link: Arc<dyn OwnerLink> = Arc::new(AppOwnerLink {
        state: Arc::clone(state.state()),
    });
    Ok(RemoteController::new(link, bot).control(command).await?)
}

/// Whether an unpair may forget the bot after the bot answered `answer`: only once the bot
/// confirmed this account is no longer its owner (or never was).
fn unpair_confirmed(answer: &Result<Value, ControlError>) -> bool {
    match answer {
        Ok(_) => true,
        Err(error) => error.code == "not_found" || error.code == "not_paired",
    }
}

/// Stops owning `bot`: tells it (`owner_remove` of this account) and forgets it once the bot
/// confirmed. Without that answer the bot keeps this account as an owner, so the app keeps the
/// bot and answers `still_an_owner` (try again when the bot is online).
#[tauri::command]
pub async fn bot_owner_unpair(bot: String, state: Active) -> BotResult<Value> {
    let bot_id = crate::state::parse_account_id(&bot)?;
    let own = state
        .event_account_id()
        .ok_or_else(|| BotCommandError::new("state_unavailable", ""))?;
    let link: Arc<dyn OwnerLink> = Arc::new(AppOwnerLink {
        state: Arc::clone(state.state()),
    });
    let answer = RemoteController::new(link, bot.clone())
        .control(ControlCommand::OwnerRemove {
            account: hub_app::bot_owner::account_hex(own),
        })
        .await;
    if !unpair_confirmed(&answer) {
        return Err(BotCommandError::new(
            "still_an_owner",
            "the bot did not confirm; this account is still an owner on the bot",
        ));
    }
    let data_dir = state.app().store().data_dir().to_path_buf();
    state
        .app()
        .bot_owner()
        .forget(&data_dir, bot_id)
        .map_err(|_| BotCommandError::new("internal", "the owner's book could not be saved"))?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M3: a failed unpair keeps the bot listed; only the bot's confirmation forgets it.
    #[test]
    fn an_unpair_forgets_the_bot_only_once_the_bot_confirmed() {
        assert!(unpair_confirmed(&Ok(json!({}))));
        assert!(unpair_confirmed(&Err(ControlError::new("not_found", ""))));
        for code in ["bot_unreachable", "expired", "internal", "forbidden"] {
            assert!(
                !unpair_confirmed(&Err(ControlError::new(code, ""))),
                "{code}"
            );
        }
    }
}
