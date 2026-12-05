//! The bot swarm's fault switches in one place (audit assurance item AS-2):
//! hub-net's partition, duplicated and delayed sends
//! (`hub_net::swarm_hooks`), hub-store's full disk (`hub_store::swarm_hooks`)
//! and hub-app's corrupted backup offer (`hub_app::swarm_hooks`), plus the
//! backup buddy calls the fault schedule drives without a webview. Every
//! switch is off until a bot sets it.

use serde_json::{Value, json};

use crate::state::{
    DesktopState,
    account_state_export::{AccountExportCommandError, AccountExportInput},
};

/// Every fault switch at once.
#[derive(Clone, Debug, Default)]
pub struct Switches {
    /// Remote endpoint ids (64 hex characters) this process refuses, both
    /// directions; empty heals the partition.
    pub deny_endpoints: Vec<String>,
    pub duplicate_sends: bool,
    pub delay_ms: u64,
    pub storage_full: bool,
    pub corrupt_backup_offers: bool,
}

/// What the switches did so far in this process.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub refused_dials: u64,
    pub refused_accepts: u64,
    pub duplicated_sends: u64,
    pub delayed_sends: u64,
    pub refused_writes: u64,
    pub corrupted_backup_offers: u64,
}

fn endpoint_bytes(hex: &str) -> Option<[u8; 32]> {
    let bytes = data_encoding::HEXLOWER_PERMISSIVE
        .decode(hex.as_bytes())
        .ok()?;
    bytes.try_into().ok()
}

/// Sets every switch; refuses an endpoint id that is not 32 bytes of hex,
/// before anything changes.
pub fn set(switches: Switches) -> Result<(), String> {
    let denied = switches
        .deny_endpoints
        .iter()
        .map(|hex| endpoint_bytes(hex).ok_or_else(|| format!("not an endpoint id: {hex}")))
        .collect::<Result<Vec<_>, _>>()?;
    hub_net::swarm_hooks::set_denied(denied);
    hub_net::swarm_hooks::set_send_faults(switches.duplicate_sends, switches.delay_ms);
    hub_store::swarm_hooks::set_storage_full(switches.storage_full);
    hub_app::swarm_hooks::set_corrupt_backup_offers(switches.corrupt_backup_offers);
    Ok(())
}

#[must_use]
pub fn counters() -> Counters {
    let network = hub_net::swarm_hooks::counters();
    Counters {
        refused_dials: network.refused_dials,
        refused_accepts: network.refused_connections,
        duplicated_sends: network.duplicated_sends,
        delayed_sends: network.delayed_sends,
        refused_writes: hub_store::swarm_hooks::refused_writes(),
        corrupted_backup_offers: hub_app::swarm_hooks::corrupted_backup_offers(),
    }
}

fn code(error: &AccountExportCommandError) -> String {
    error.code.to_owned()
}

/// "Protect my trusted friends: keep and send backups", as its command sets it.
pub async fn backup_set_enabled(state: &DesktopState, enabled: bool) -> Result<(), String> {
    state
        .set_backup_friends_enabled(enabled)
        .await
        .map_err(|error| code(&error))
}

/// Trusts `peers` with this account's backup, as `set_backup_buddies` does: a
/// password-sealed bot's root opens with its app password, a keystore one's
/// with the platform protector.
pub async fn backup_trust(
    state: &DesktopState,
    account_id: String,
    peers: Vec<String>,
    password: Option<String>,
) -> Result<(), String> {
    state
        .set_desktop_backup_buddies(
            account_id,
            peers,
            true,
            password.map(zeroize::Zeroizing::new),
        )
        .await
        .map(|_| ())
        .map_err(|error| code(&error))
}

/// Stops trusting `peers` with this account's backup, as the settings switch
/// does when a person turns a friend off.
pub async fn backup_untrust(
    state: &DesktopState,
    account_id: String,
    peers: Vec<String>,
    password: Option<String>,
) -> Result<(), String> {
    state
        .set_desktop_backup_buddies(
            account_id,
            peers,
            false,
            password.map(zeroize::Zeroizing::new),
        )
        .await
        .map(|_| ())
        .map_err(|error| code(&error))
}

/// Seals a fresh backup for the buddies, as `back_up_to_buddies` does with
/// the webview's capture (`input`, the command's own JSON).
pub async fn backup_now(state: &DesktopState, input: Value) -> Result<(), String> {
    let input: AccountExportInput =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    let prepared = state
        .prepare_desktop_account_export(input)
        .await
        .map_err(|error| code(&error))?;
    state
        .save_desktop_account_export(prepared, None, None)
        .await
        .map_err(|error| code(&error))?;
    Ok(())
}

/// The backup status the settings show, as JSON.
pub fn backup_status(state: &DesktopState) -> Result<Value, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        });
    let status = state
        .account_backup_status(now)
        .map_err(|error| code(&error))?;
    serde_json::to_value(status).map_err(|error| error.to_string())
}

/// Every backup copy this device holds (its own and its friends'), as JSON:
/// owner, version, ciphertext hash and size.
pub fn held_backups(state: &DesktopState) -> Result<Value, String> {
    let held = state.swarm_held_backups()?;
    Ok(json!(held))
}
