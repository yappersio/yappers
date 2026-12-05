//! The commands the account-switch probe adds (`orch::coverage::account_switch`): this bot opens
//! a second account's store in full in its own process, beside its own account, as the desktop
//! host opens the slot it switches to while the account it left keeps running. Each hosted
//! account has its own store, identity and network; the probe checks nothing crosses between
//! them.
//!
//! - `hosted_open { dataDir }`: opens the closed account in `dataDir` (its own process must have
//!   quit) and starts its network: `{ accountId, deviceId, network }`.
//! - `hosted_send_dm { dataDir, peer, text }`: a DM as the hosted account.
//! - `hosted_find_dm { dataDir, peer, nonce }`: the hosted account's DM carrying the item nonce,
//!   from its newest pages; `nonce_not_found` when none does.
//! - `hosted_close { dataDir }`: stops its network and lets its store go, as the host does
//!   before another process (or slot) opens it: `{ released }`.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_desktop_lib::swarm_hooks::{self, DesktopState};
use serde_json::{Value, json};

use super::{
    Bot, CmdError, CmdResult,
    view::{message_text, messages_of, str_field, to_json},
};
use crate::nonce;

/// The accounts this bot holds open beside its own, by data directory.
#[derive(Default)]
pub struct Hosted {
    open: Mutex<HashMap<PathBuf, Arc<DesktopState>>>,
}

impl Hosted {
    fn get(&self, directory: &PathBuf) -> Result<Arc<DesktopState>, CmdError> {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(directory)
            .cloned()
            .ok_or_else(|| CmdError::new("hosted_not_open", directory.display().to_string()))
    }
}

/// The hosted-account commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "hosted_open" => open(bot, args).await,
        "hosted_send_dm" => send_dm(bot, args).await,
        "hosted_find_dm" => find_dm(bot, args).await,
        "hosted_close" => close(bot, args).await,
        _ => return None,
    })
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

async fn open(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    if bot.hosted.get(&directory).is_ok() {
        return Err(CmdError::new(
            "hosted_already_open",
            directory.display().to_string(),
        ));
    }
    // A password-sealed bot's folder (a multi-host run's remote bots): its data key and its
    // account open with the password, as its own process opens them at start (`bot::main_entry`
    // and `bot::run`). Without it the store does not open and the account stays locked.
    let password = std::env::var(crate::store_stamp::DATA_KEY_PASSWORD_ENV).ok();
    if let Some(password) = password.as_deref()
        && hub_store::data_key::read_data_key_record(&directory).is_some()
    {
        let password = hub_crypto::VaultPassword::new(password.to_owned());
        hub_store::data_key::unlock_or_create_with_password(&directory, &password)
            .map_err(|error| CmdError::new("hosted_open_failed", format!("data key: {error}")))?;
    }
    let state = swarm_hooks::open(directory.clone(), None)
        .await
        .map_err(|error| CmdError::new("hosted_open_failed", error))?;
    if let Some(password) = password {
        swarm_hooks::coverage::unlock_with_password(&state, password)
            .await
            .map_err(|error| CmdError::new("hosted_unlock_failed", error))?;
    }
    swarm_hooks::network_start(&state).await;
    let snapshot = to_json(&state.snapshot()?)?;
    bot.hosted
        .open
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(directory, state);
    Ok(json!({
        "accountId": snapshot["account"]["accountId"],
        "deviceId": snapshot["account"]["deviceId"],
        "network": snapshot["backend"]["network"]["state"],
    }))
}

async fn send_dm(bot: &Bot, args: &Value) -> CmdResult {
    let state = bot.hosted.get(&PathBuf::from(string(args, "dataDir")?))?;
    let response = state
        .send_direct_message_for_request(string(args, "peer")?, string(args, "text")?, None, None)
        .await?;
    let response = to_json(&response)?;
    Ok(json!({
        "deliveryId": response["deliveryId"],
        "deliveryPath": response["deliveryPath"],
    }))
}

/// Pages of the hosted account's conversation the find reads before it gives up.
const FIND_PAGES: usize = 20;

async fn find_dm(bot: &Bot, args: &Value) -> CmdResult {
    let state = bot.hosted.get(&PathBuf::from(string(args, "dataDir")?))?;
    let peer = string(args, "peer")?;
    let wanted = string(args, "nonce")?;
    let mut before = None;
    for _ in 0..FIND_PAGES {
        let page = to_json(&state.conversation_page(peer.clone(), before).await?)?;
        if let Some(found) = messages_of(&page).into_iter().find(|message| {
            message_text(message)
                .and_then(nonce::item_of)
                .is_some_and(|found| found == wanted)
        }) {
            return Ok(found);
        }
        before = str_field(&page, "nextBeforeSeq").map(str::to_owned);
        if before.is_none() {
            break;
        }
    }
    Err(CmdError::new(
        "nonce_not_found",
        format!("no hosted DM carries {wanted}"),
    ))
}

async fn close(bot: &Bot, args: &Value) -> CmdResult {
    let directory = PathBuf::from(string(args, "dataDir")?);
    let state = bot
        .hosted
        .open
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&directory)
        .ok_or_else(|| CmdError::new("hosted_not_open", directory.display().to_string()))?;
    let _ = state.shutdown_network().await;
    // The account's own process opens it next: wait until this open let the store go.
    let released = Arc::downgrade(&state);
    drop(state);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while released.strong_count() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(json!({ "released": released.strong_count() == 0 }))
}
