//! The account switcher's commands: the page's binding, the list, add, switch,
//! rename and the cached avatar. They use [`AccountHost`] only, never `Active`,
//! so they also work on the lock screen and the startup error screen.

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::account_host::{AccountHost, slot_error_code};
use crate::account_slots::{AccountEntry, SlotId, WhileInactive};
use crate::command_error::CommandError;
use crate::startup_recovery::DesktopStartup;

/// One row of the switcher, exactly the DTO the UI bridge parses.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSlotEntry {
    slot: String,
    label: String,
    display_name: Option<String>,
    account_id: Option<String>,
    has_avatar: bool,
    active: bool,
    state: &'static str,
    last_failure: Option<String>,
    last_active_at_ms: Option<u64>,
    push_waiting: bool,
    auto_open: bool,
    unread_count: u32,
    /// What the account does while it is not the one in use.
    while_inactive: WhileInactive,
    /// Whether it may run while not in use at all: an app password keeps it push-only.
    inactive_eligible: bool,
    /// Whether the app password seals it (the reason the row gives when it is push-only).
    password_sealed: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSlotsResponse {
    accounts: Vec<AccountSlotEntry>,
}

/// The page's binding: its slot and session, as a decimal string ("0" for a
/// failed slot).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountBinding {
    slot: String,
    session_id: String,
    /// The slot's page-storage namespace (never-brick D03); 0 unless a purge was given up.
    storage_epoch: u32,
}

/// Every slot argument comes from the page as text: only 16 lowercase hex
/// characters build a path or a registry lookup.
fn parse_slot(value: &str) -> Result<SlotId, CommandError> {
    SlotId::parse(value).map_err(|error| CommandError::from_code(slot_error_code(&error)))
}

impl AccountSlotEntry {
    fn from_entry(
        entry: &AccountEntry,
        active: &str,
        has_avatar: bool,
        hidden: bool,
        inactive_eligible: bool,
        password_sealed: bool,
    ) -> Self {
        // A slot that never held an account is still being set up, even when its first
        // launch failed before onboarding finished: it is never a real account in need of
        // attention.
        let state = if entry.account_id.is_none() {
            "setup"
        } else if entry.last_failure.is_some() {
            "attention"
        } else {
            "ready"
        };
        Self {
            slot: entry.slot.clone(),
            label: entry.label.clone(),
            display_name: if hidden {
                None
            } else {
                entry.display_name.clone()
            },
            account_id: if hidden {
                None
            } else {
                entry.account_id.clone()
            },
            has_avatar: has_avatar && !hidden,
            active: entry.slot == active,
            state,
            last_failure: entry.last_failure.clone(),
            last_active_at_ms: (entry.last_active_at_ms != 0).then_some(entry.last_active_at_ms),
            push_waiting: entry.push_waiting,
            auto_open: entry.auto_open,
            unread_count: entry.unread_count,
            while_inactive: entry.while_inactive,
            inactive_eligible,
            password_sealed,
        }
    }
}

/// Whether names, account ids and avatars must stay hidden: only an open, unlocked account
/// may show them. A failed or not-yet-open slot shows none.
fn names_hidden(host: &AccountHost) -> bool {
    host.current().is_none_or(|state| {
        state
            .app_lock_status()
            .map_or(true, |status| status.locked())
    })
}

/// Waits for the first open and any running swap, then binds this page to the
/// current account. The first call of a freshly loaded page.
#[tauri::command]
pub async fn accounts_bind_ui(app: AppHandle) -> Result<AccountBinding, CommandError> {
    if let Some(startup) = app.try_state::<DesktopStartup>() {
        startup.wait_for_open().await;
    }
    let host = app.state::<AccountHost>();
    let (slot, session_id) = host
        .bind_ui_after_swap()
        .await
        .map_err(CommandError::from_code)?;
    let storage_epoch = crate::account_slots::SlotId::parse(&slot)
        .map_or(0, |id| crate::web_storage_purge::epoch(host.root(), &id));
    Ok(AccountBinding {
        slot,
        session_id: session_id.to_string(),
        storage_epoch,
    })
}

/// The slots whose page storage a wipe still owes; the page clears them before it binds.
#[tauri::command]
pub fn web_storage_purge_pending(app: AppHandle) -> Result<Vec<String>, CommandError> {
    let host = app.state::<AccountHost>();
    Ok(crate::web_storage_purge::pending(host.root())
        .iter()
        .map(|slot| slot.as_str().to_owned())
        .collect())
}

/// Records the slots the page cleared. An id this command does not name stays pending.
#[tauri::command]
pub fn web_storage_purge_ack(slots: Vec<String>, app: AppHandle) -> Result<(), CommandError> {
    let slots = slots
        .iter()
        .map(|slot| parse_slot(slot))
        .collect::<Result<Vec<_>, _>>()?;
    let host = app.state::<AccountHost>();
    crate::web_storage_purge::acknowledge(host.root(), &slots).map_err(|error| {
        tracing::warn!(%error, "the page storage purge could not be acknowledged");
        CommandError::from_code("store_io_failed")
    })
}

/// The switcher's rows, read from the registry only.
#[tauri::command]
pub async fn accounts_list(app: AppHandle) -> Result<AccountSlotsResponse, CommandError> {
    let host = app.state::<AccountHost>();
    let hidden = names_hidden(&host);
    let active = host.current_slot();
    let active = active.as_ref().map_or("", SlotId::as_str);
    let accounts = host
        .entries()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let slot = SlotId::parse(&entry.slot).ok();
            let has_avatar = slot.as_ref().is_some_and(|slot| host.has_avatar(slot));
            let inactive_eligible = slot
                .as_ref()
                .is_some_and(|slot| host.inactive_eligible(entry, slot));
            let password_sealed = entry.account_id.is_some()
                && slot.as_ref().is_some_and(|slot| host.password_sealed(slot));
            AccountSlotEntry::from_entry(
                entry,
                active,
                has_avatar,
                hidden,
                inactive_eligible,
                password_sealed,
            )
        })
        .collect();
    Ok(AccountSlotsResponse { accounts })
}

/// A new empty slot, then the swap into it; the page lands in onboarding.
#[tauri::command]
pub async fn accounts_add(app: AppHandle) -> Result<(), CommandError> {
    crate::webxdc::close_for_account_change(&app).await;
    app.state::<AccountHost>().add_account(&app).await
}

/// Swaps the open account to `slot`. Answers only on failure: the page reloads.
#[tauri::command]
pub async fn accounts_switch(
    slot: String,
    force: Option<bool>,
    app: AppHandle,
) -> Result<(), CommandError> {
    let slot = parse_slot(&slot)?;
    crate::webxdc::close_for_account_change(&app).await;
    app.state::<AccountHost>()
        .swap_to(&app, slot, force.unwrap_or(false))
        .await
}

/// Renames a slot for this device and answers the new list.
#[tauri::command]
pub async fn accounts_rename(
    slot: String,
    label: String,
    app: AppHandle,
) -> Result<AccountSlotsResponse, CommandError> {
    let slot = parse_slot(&slot)?;
    app.state::<AccountHost>().rename(&slot, &label)?;
    accounts_list(app).await
}

/// Marks one slot to open directly at the next start, clearing every other mark, and
/// answers the new list.
#[tauri::command]
pub async fn accounts_set_auto_open(
    slot: String,
    enabled: bool,
    app: AppHandle,
) -> Result<AccountSlotsResponse, CommandError> {
    let slot = parse_slot(&slot)?;
    app.state::<AccountHost>().set_auto_open(&slot, enabled)?;
    accounts_list(app).await
}

/// Removes a slot. An inactive ready account is refused; the active one is
/// swapped away from first. A slot with data Start fresh kept aside is refused
/// with `account_remove_has_old_data` unless `discard_old_data` (SD-14). Answers
/// the new list, or nothing when the removed slot was active (the page reloads).
#[tauri::command]
pub async fn accounts_remove(
    slot: String,
    force: Option<bool>,
    discard_old_data: Option<bool>,
    app: AppHandle,
) -> Result<Option<AccountSlotsResponse>, CommandError> {
    let slot = parse_slot(&slot)?;
    let host = app.state::<AccountHost>();
    if host.current_slot().as_ref() == Some(&slot) {
        crate::webxdc::close_for_account_change(&app).await;
    }
    let removed_active = host
        .remove_account(
            &app,
            slot,
            force.unwrap_or(false),
            discard_old_data.unwrap_or(false),
        )
        .await?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if !host.any_push_on() {
        crate::push_commands::disable_native_push(&app).await;
    }
    if removed_active {
        Ok(None)
    } else {
        accounts_list(app).await.map(Some)
    }
}

/// Records what `slot` does while it is not the one in use (multi-account Seeder): `off`,
/// `light` or `seeder`. The slot's runtime is restarted in the new mode; answers the new list.
#[tauri::command]
pub async fn accounts_set_while_inactive(
    slot: String,
    mode: String,
    app: AppHandle,
) -> Result<AccountSlotsResponse, CommandError> {
    let slot = parse_slot(&slot)?;
    let mode = WhileInactive::parse(&mode)
        .ok_or_else(|| CommandError::from_code("account_while_inactive_write_failed"))?;
    app.state::<AccountHost>().set_while_inactive(&slot, mode)?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    crate::account_host::spawn_inactive_reconcile(&app);
    accounts_list(app).await
}

/// The cached switcher avatar as raw bytes; empty when the slot has none.
#[tauri::command]
pub async fn accounts_avatar(
    slot: String,
    app: AppHandle,
) -> Result<tauri::ipc::Response, CommandError> {
    let slot = parse_slot(&slot)?;
    let host = app.state::<AccountHost>();
    let bytes = if names_hidden(&host) {
        Vec::new()
    } else {
        host.avatar_bytes(&slot)?
    };
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_slots::AccountEntry;

    fn entry(slot: &str, label: &str) -> AccountEntry {
        AccountEntry {
            slot: slot.to_owned(),
            label: label.to_owned(),
            display_name: None,
            account_id: None,
            created_at_ms: 0,
            last_active_at_ms: 0,
            last_failure: None,
            push_route: "1011121314151617".to_owned(),
            push_enabled: false,
            push_waiting: false,
            auto_open: false,
            unread_count: 0,
            while_inactive: crate::account_slots::WhileInactive::Light,
        }
    }

    /// The three slot arguments (`accounts_switch`, `accounts_rename`,
    /// `accounts_avatar`) all go through the one parser, so `..` can never
    /// become a path.
    #[test]
    fn every_slot_argument_refuses_a_dot_dot_path() {
        assert_eq!(parse_slot("..").unwrap_err().code(), "account_slot_unknown");
        assert_eq!(
            parse_slot("../x").unwrap_err().code(),
            "account_slot_unknown"
        );
        assert!(parse_slot("0001020304050607").is_ok());
    }

    #[test]
    fn the_list_row_names_setup_attention_ready_and_the_active_slot() {
        let mut setup = entry("0001020304050607", "");
        let row =
            AccountSlotEntry::from_entry(&setup, "0001020304050607", false, false, false, false);
        assert_eq!(row.state, "setup");
        assert!(row.active);
        assert!(!row.has_avatar);
        assert_eq!(row.last_active_at_ms, None);

        setup.account_id = Some("11".repeat(32));
        let row =
            AccountSlotEntry::from_entry(&setup, "0001020304050607", true, false, false, false);
        assert_eq!(row.state, "ready");
        assert_eq!(row.account_id.as_deref(), Some("11".repeat(32).as_str()));
        assert!(row.has_avatar);
        setup.auto_open = true;
        setup.unread_count = 4;
        let row =
            AccountSlotEntry::from_entry(&setup, "0001020304050607", true, false, false, false);
        assert!(row.auto_open);
        assert_eq!(row.unread_count, 4);

        setup.last_failure = Some("store_corrupt".to_owned());
        let row =
            AccountSlotEntry::from_entry(&setup, "0001020304050607", false, false, false, false);
        assert_eq!(row.state, "attention");
        assert_eq!(row.last_failure.as_deref(), Some("store_corrupt"));

        // A first launch that failed before onboarding finished is still a slot being set up,
        // never an account in need of attention.
        let mut cut_short = entry("0001020304050608", "");
        cut_short.last_failure = Some("keystore_unavailable".to_owned());
        let row = AccountSlotEntry::from_entry(&cut_short, "", false, false, false, false);
        assert_eq!(row.state, "setup");
    }

    #[test]
    fn a_locked_list_keeps_the_local_label_only() {
        let mut entry = entry("0001020304050607", "Home");
        entry.display_name = Some("Ada".to_owned());
        entry.account_id = Some("11".repeat(32));
        let row = AccountSlotEntry::from_entry(&entry, "", true, true, false, false);
        assert_eq!(row.label, "Home");
        assert_eq!(row.display_name, None);
        assert_eq!(row.account_id, None);
        assert!(!row.has_avatar);
    }

    /// Multi-account Seeder: every row names its mode as the page parses it, and whether it may
    /// run while not in use at all.
    #[test]
    fn a_row_carries_its_while_inactive_mode_and_eligibility() {
        let mut entry = entry("0001020304050607", "Home");
        entry.while_inactive = crate::account_slots::WhileInactive::Seeder;
        let row = serde_json::to_value(AccountSlotEntry::from_entry(
            &entry, "", false, false, true, false,
        ))
        .unwrap();
        assert_eq!(row["whileInactive"], "seeder");
        assert_eq!(row["inactiveEligible"], true);
        let row = serde_json::to_value(AccountSlotEntry::from_entry(
            &entry, "", false, false, false, true,
        ))
        .unwrap();
        assert_eq!(row["inactiveEligible"], false);
        assert_eq!(row["passwordSealed"], true);
    }

    /// A startup failure or a slot that has not opened yet has no account to unlock, so
    /// the switcher shows labels only there too.
    #[test]
    fn a_failed_or_missing_account_hides_names_too() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        assert!(names_hidden(&host));
    }

    #[test]
    fn the_binding_serializes_the_session_as_a_string() {
        let value = serde_json::to_value(AccountBinding {
            slot: "0001020304050607".to_owned(),
            session_id: "0".to_owned(),
            storage_epoch: 2,
        })
        .unwrap();
        assert_eq!(value["sessionId"], "0");
        assert_eq!(value["storageEpoch"], 2);
    }
}
