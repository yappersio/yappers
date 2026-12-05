//! `--observer-dir <path>`: an account for the operator to open in the real
//! desktop app with no setup at all.
//!
//! The desktop app's data folder (`HUB_DATA_DIR`) is an *accounts root*, not a
//! store: `accounts.json` and one complete data directory per account under
//! `accounts/<slot>/` (`hub_desktop_lib::account_slots`). A bot's data
//! directory is one such slot. So the run makes `<path>` an accounts root with
//! the desktop's own code, runs one extra local bot -- "Owner (watching)" --
//! with that slot as its data directory, sealed by the OS keystore exactly as
//! the app seals it (no bot password), and then:
//!
//! 1. creates the account (backup words confirmed, profile set);
//! 2. befriends the busy Space's three owner-hook bots (else three plan
//!    accounts): they request its permanent code, it accepts;
//! 3. joins every plan Space through a reusable join link with the full
//!    history, and checks it lists them, the `watch-party` text channel and the
//!    watch-party voice channel included;
//! 4. quits, records the account in the registry and marks its slot to open
//!    at startup (`autoOpen`), as the app's own first open would;
//! 5. dry run: a fresh process opens the slot through the same open the app
//!    runs (`DesktopState::open_runtime`), and must show the account ready and
//!    every Space joined; the registry's startup slot must be this slot;
//! 6. quits for good (the slot is retired: no quiesce, restart or crash
//!    supervisor starts it again) and prints `OBSERVER-READY <path>`.
//!
//! Then `HUB_DATA_DIR=<path> yappers.exe` opens straight at home, on this
//! machine and this OS user (the keystore credential is the user's).

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use hub_desktop_lib::account_slots::{AccountLayout, AccountSlots, SlotId, inspect_layout};
use serde_json::{Value, json};

use super::exec::Exec;
use crate::now_ms;

/// The observer's device id in the fleet; no plan account names it, so the
/// verification and every plan step leave it alone.
pub const DEVICE: &str = "observer-d1";
pub const DISPLAY_NAME: &str = "Owner (watching)";
const CALL: Duration = Duration::from_secs(120);

/// The accounts root and the observer's slot in it.
pub struct Observer {
    pub root: PathBuf,
    slot: SlotId,
    pub slot_dir: PathBuf,
}

impl Observer {
    /// Makes `root` a desktop accounts root with one fresh slot. Refuses a
    /// root that already holds anything: an old observer is the operator's to
    /// delete, never the run's.
    pub fn prepare(root: &Path) -> Result<Self, String> {
        if root
            .read_dir()
            .is_ok_and(|mut entries| entries.next().is_some())
        {
            return Err(format!(
                "--observer-dir {} is not empty; give an empty or new folder",
                root.display()
            ));
        }
        if std::env::var_os("HUB_SWARM_DATA_KEY_PASSWORD").is_some() {
            return Err(
                "--observer-dir needs the OS keystore, as the app uses it: unset \
                 HUB_SWARM_DATA_KEY_PASSWORD for this run"
                    .to_owned(),
            );
        }
        let slots = AccountSlots::open(root, now_ms())
            .map_err(|error| format!("--observer-dir {}: {error}", root.display()))?;
        let slot = SlotId::parse(&slots.active().slot)
            .map_err(|error| format!("--observer-dir slot: {error}"))?;
        let slot_dir = slots.slot_dir(&slot);
        Ok(Self {
            root: std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf()),
            slot,
            slot_dir,
        })
    }

    /// Steps 1-6 of the module doc. `hooks` are the accounts that befriend
    /// the observer. Answers what it did, for the report.
    pub async fn run(&self, exec: &Exec, hooks: &[String]) -> Result<Value, String> {
        let fleet = &exec.fleet;
        let slot = fleet.slot(DEVICE).ok_or("no observer slot")?;
        fleet.start(&slot).await?;
        if !fleet.wait_online(&slot, Duration::from_secs(120)).await {
            return Err("the observer bot did not start".to_owned());
        }
        let call = |cmd: &'static str, args: Value| {
            let slot = std::sync::Arc::clone(&slot);
            async move {
                fleet
                    .call(&slot, cmd, args, CALL)
                    .await
                    .map(|answer| answer.result)
                    .map_err(|error| {
                        format!(
                            "{cmd}: {} {}",
                            error.code(),
                            error.detail().unwrap_or_default()
                        )
                    })
            }
        };
        // 1. The account.
        let created = call("create_account", json!({ "displayName": DISPLAY_NAME })).await?;
        let account_id = created["accountId"]
            .as_str()
            .ok_or("create_account: no accountId")?
            .to_owned();
        exec.progress(&format!(
            "observer: account {account_id} in {}",
            self.slot_dir.display()
        ));

        // 2. Friends: the owner hooks request its code, it accepts.
        let kind = if exec.config.local_only() {
            "invite"
        } else {
            "permanent"
        };
        let code = call("friend_code", json!({ "kind": kind })).await?["code"]
            .as_str()
            .ok_or("friend_code: no code")?
            .to_owned();
        let mut friends = Vec::new();
        for hook in hooks {
            let Some(account) = exec.plan.accounts.iter().find(|a| a.id == *hook) else {
                continue;
            };
            let Some(hook_id) = exec.real_account(hook) else {
                continue;
            };
            let Some(hook_slot) = fleet.slot(&account.devices[0]) else {
                continue;
            };
            if let Err(error) = fleet
                .call(
                    &hook_slot,
                    "request_friend",
                    json!({ "kind": kind, "code": code, "displayName": DISPLAY_NAME }),
                    CALL,
                )
                .await
            {
                exec.progress(&format!(
                    "observer: {hook} could not request: {}",
                    error.code()
                ));
                continue;
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            loop {
                if call("accept_friend", json!({ "peer": hook_id }))
                    .await
                    .is_ok()
                {
                    friends.push(hook.clone());
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    exec.progress(&format!("observer: {hook}'s request never arrived"));
                    break;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
        exec.add_friend_code_accounts(&friends);

        // 3. Every plan Space, with its whole history.
        let mut joined = Vec::new();
        for space in &exec.plan.spaces {
            let Some(space_id) = exec.space_id(&space.id) else {
                continue;
            };
            let link = match exec.open_join_link(space).await {
                Ok(link) => link,
                Err(error) => {
                    exec.progress(&format!("observer: no link to {}: {error}", space.name));
                    continue;
                }
            };
            let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
            loop {
                let answer = call(
                    "redeem_join_link",
                    json!({ "linkText": link, "spaceId": space_id,
                        "displayName": DISPLAY_NAME, "joinHistory": "all" }),
                )
                .await;
                if answer.as_ref().is_ok_and(|v| v["outcome"] == "joined") {
                    joined.push((space.name.clone(), space_id.clone()));
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("could not join {}: {answer:?}", space.name));
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        let shown = self.shows_spaces(exec, &account_id, &joined).await?;

        // 4. The registry, as the app's own first open records it.
        fleet.quit(&slot, Duration::from_secs(30)).await;
        let mut slots =
            AccountSlots::open(&self.root, now_ms()).map_err(|error| error.to_string())?;
        slots
            .record_open(&self.slot, Some(&account_id), Some(DISPLAY_NAME), None)
            .map_err(|error| error.to_string())?;
        slots
            .set_auto_open(&self.slot, true)
            .map_err(|error| error.to_string())?;

        // 5. Dry run: what the app's start will find.
        let check = AccountSlots::open(&self.root, now_ms()).map_err(|error| error.to_string())?;
        if inspect_layout(&self.root).map_err(|error| error.to_string())? != AccountLayout::Accounts
            || check.startup_slot().as_ref() != Some(&self.slot)
        {
            return Err("the accounts root would not open the observer at startup".to_owned());
        }
        fleet.start(&slot).await?;
        if !fleet.wait_online(&slot, Duration::from_secs(120)).await {
            return Err("the observer's store did not open again".to_owned());
        }
        let reopened = self.shows_spaces(exec, &account_id, &joined).await?;

        // 6. Handed over.
        fleet.retire(&slot, Duration::from_secs(30)).await;
        println!("OBSERVER-READY {}", self.root.display());
        exec.progress(&format!(
            "observer ready: {DISPLAY_NAME} with {} friends and {} Spaces; open the app with \
             HUB_DATA_DIR={}",
            friends.len(),
            joined.len(),
            self.root.display()
        ));
        Ok(json!({
            "root": self.root,
            "slot": self.slot.as_str(),
            "accountId": account_id,
            "friends": friends,
            "spaces": joined.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            "channels": shown,
            "reopened": reopened,
        }))
    }

    /// The observer shows its account ready and every joined Space, and the
    /// busy lounge's watch-party channels. Answers the channel names it lists.
    async fn shows_spaces(
        &self,
        exec: &Exec,
        account_id: &str,
        joined: &[(String, String)],
    ) -> Result<Value, String> {
        let slot = exec.fleet.slot(DEVICE).ok_or("no observer slot")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            let info = exec.fleet.call(&slot, "info", json!({}), CALL).await;
            let spaces = exec.fleet.call(&slot, "spaces", json!({}), CALL).await;
            let ready = info.as_ref().is_ok_and(|info| {
                info.result["accountReady"] == true && info.result["accountId"] == account_id
            });
            let all = spaces.as_ref().is_ok_and(|spaces| {
                joined.iter().all(|(_, id)| {
                    spaces.result["spaces"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|row| row["spaceId"] == id.as_str() && row["isMember"] == true)
                })
            });
            if ready && all {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "the observer does not show its account and Spaces (ready {ready}, all \
                     Spaces {all})"
                ));
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let mut channels = serde_json::Map::new();
        for (name, id) in joined {
            if let Ok(listed) = exec
                .fleet
                .call(&slot, "space_channels", json!({ "spaceId": id }), CALL)
                .await
            {
                let names: Vec<Value> = listed.result["channels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|channel| channel["name"].clone())
                    .collect();
                channels.insert(name.clone(), Value::Array(names));
            }
        }
        if exec.config.busy.enabled {
            let lounge = channels.get("Busy Lounge").cloned().unwrap_or(Value::Null);
            let lists = |name: &str| {
                lounge
                    .as_array()
                    .is_some_and(|names| names.iter().any(|listed| listed == name))
            };
            let party = &exec.config.busy.party_channel;
            if !lists("watch-party") || (exec.config.busy.parties > 0 && !lists(party)) {
                return Err(format!(
                    "the observer's Busy Lounge lacks the watch-party channels: {lounge}"
                ));
            }
        }
        Ok(Value::Object(channels))
    }
}
