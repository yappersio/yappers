//! Coverage 92, `yapp-crowd` (2026-12-04): one official Yapp used by a crowd on the real
//! network. O owns the Space; ten members M0..M9 are in it.
//!
//! **The Yapp: Watch together** (`apps/desktop/src-tauri/yapps/watch-together.xdc`). Of the
//! official Yapps it is the one that leans on both core carriers at once: its durable state
//! (`{v, media, playing, position, rate, at, dev}`, the newest wins) rides signed updates, and
//! its controls and position beat ride the realtime session. No official Yapp holds a ledger
//! or a host mode without a bot of its own (Boncuk, XOX Arena and Poll need theirs; Spacecoin
//! is a bot example, rank 77), so the ledger and host paths stay with ranks 69 and 77. The
//! probe writes the Yapp's own update shape through the core, as its page would; the page's
//! fold (newest state wins) is computed here.
//!
//! Three rounds: the Space with the Yapp **posted by O** (a person), the Space with it
//! **posted by a bot** (`crowd-bot` under `yappers-server`'s headless runtime), and a
//! ten-member **group** with it posted by O. Each round asserts:
//!
//! - **Same state.** Every member writes a control; then O writes the final one. Every
//!   member's device holds the same update log (sender address, payload) and folds the same
//!   state.
//! - **Realtime.** Every member joins the Yapp's live session; O's frames reach all of them.
//! - **Offline catch-up.** M9 is offline through the activity and holds the same log after it
//!   reconnects.
//! - **Restart.** M3 restarts and keeps the same log.
//! - **Forged.** M1 writes a control naming O as its sender: every device keys it to M1's own
//!   address, so a fold of O's controls never sees it.
//! - **Oversized.** M2's update over `hub_core::webxdc::WEBXDC_MAX_UPDATE_BYTES` is refused and
//!   reaches no one.
//! - **Private.** No published update carries any account id.
//!
//! The person-posted Space round also checks the **pace** (`hub_core::webxdc_records::
//! APP_UPDATE_PACE`, a burst of 60 then one a second): M5's honest burst of 60 all counts and
//! its 61st is refused before it is signed; M6, a modified client skipping the pace, floods 90
//! and every other device keeps at most the burst. The pace is per author for every member
//! alike: the core has no stranger/trusted split for Yapp updates. The group round ends with a
//! **kick**: once O removes M4 its later update counts nowhere.

use super::yappers_server_samples::{control, join, no_raw_account, open_bot, update_log};
use super::{call, poll, refused};
use crate::orch::{exec::Exec, plan::PlanAccount};
use hub_bot_host::{account::YappSource, control::ControlCommand};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) const TIMEOUT: Duration = Duration::from_secs(45 * 60);
/// O and ten members.
pub(super) const ACCOUNTS: usize = 11;
const BURST: usize = hub_core::webxdc_records::APP_UPDATE_PACE.burst;
const SKIP_PACING: u64 = hub_app::swarm_hooks::SKIP_PACING as u64;

fn bundle_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../desktop/src-tauri/yapps/watch-together.xdc")
}

/// One posted Yapp: where it is and which devices take part.
struct Round<'a> {
    exec: &'a Exec,
    name: &'static str,
    space: String,
    channel: String,
    message: String,
    owner: &'a PlanAccount,
    members: Vec<&'a PlanAccount>,
    ids: Vec<String>,
}

fn control_payload(marker: &str, position: f64) -> Value {
    json!({
        "v": 1,
        "media": {"name": "film.mp4", "bytes": 1_048_576,
            "hash": "5f1c0ad2b0f7e7a2c1d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5"},
        "playing": true,
        "position": position,
        "rate": 1,
        "at": crate::now_ms(),
        "dev": marker,
    })
}

/// The state a page folds from `updates`: the newest control by its sender's clock (`at`),
/// as Watch together picks it, not the order a device stored them in.
fn fold(updates: &Value) -> Value {
    updates
        .as_array()
        .into_iter()
        .flatten()
        .filter(|update| update["payload"]["v"] == 1)
        .max_by_key(|update| update["payload"]["at"].as_u64().unwrap_or(0))
        .map(|update| update["payload"].clone())
        .unwrap_or(Value::Null)
}

/// A device's update log as a multiset of (sender address, payload): each
/// device numbers its updates in the order they reached it, so two devices hold
/// the same log in different orders when updates cross (2026-12-05 intensive
/// run, under load every round); the Yapp folds by its own `at`, not arrival.
fn shape(log: &Value) -> Vec<String> {
    let mut entries: Vec<String> = log["updates"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|update| format!("{}|{}", update["sender_addr"], update["payload"]))
        .collect();
    entries.sort();
    entries
}

fn count_marker(log: &Value, marker: &str) -> usize {
    log["updates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|update| {
            update["payload"]["dev"]
                .as_str()
                .is_some_and(|dev| dev.starts_with(marker))
        })
        .count()
}

impl Round<'_> {
    fn everyone(&self) -> Vec<&PlanAccount> {
        std::iter::once(self.owner)
            .chain(self.members.iter().copied())
            .collect()
    }

    fn target(&self) -> Value {
        json!({"spaceId": self.space, "channelId": self.channel, "operationId": self.message})
    }

    async fn log(&self, account: &PlanAccount) -> Result<Value, String> {
        update_log(
            self.exec,
            &account.devices[0],
            &self.space,
            &self.channel,
            &self.message,
        )
        .await
    }

    async fn write(&self, account: &PlanAccount, payload: &Value) -> Result<Value, String> {
        call(
            self.exec,
            &account.devices[0],
            "webxdc_channel_update",
            json!({"spaceId": self.space, "channelId": self.channel,
                "operationId": self.message, "payload": payload.to_string()}),
        )
        .await
    }

    async fn holds(&self, account: &PlanAccount) -> Result<(), String> {
        poll(
            self.exec,
            &account.devices[0],
            "webxdc_channel_payloads",
            self.target(),
            |v| v["payloads"].is_array(),
        )
        .await
        .map(drop)
        .map_err(|error| format!("{}: {} never held the Yapp: {error}", self.name, account.id))
    }

    /// Waits until every account of `accounts` shows the log O shows, `accept`ed.
    async fn converged(
        &self,
        accounts: &[&PlanAccount],
        accept: impl Fn(&Value) -> bool,
    ) -> Result<Value, String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(240);
        loop {
            let reference = self.log(self.owner).await?;
            let mut differing = Vec::new();
            if accept(&reference) {
                for account in accounts {
                    match self.log(account).await {
                        Ok(log) if shape(&log) == shape(&reference) => {}
                        _ => differing.push(account.id.clone()),
                    }
                }
                if differing.is_empty() {
                    return Ok(reference);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "{}: the Yapp's state did not converge (differing {differing:?})",
                    self.name
                ));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// The whole round but the pace and the kick.
    async fn play(&self) -> Result<(), String> {
        let seed = self.exec.config.seed;
        let marker = |what: &str| {
            format!(
                "{}-{}",
                self.name,
                &crate::nonce::item_nonce(seed, &format!("cov92-{}-{what}", self.name))[..10]
            )
        };
        for account in self.everyone() {
            self.holds(account).await?;
        }
        let late = self.members[9];
        super::online(self.exec, late, false).await?;

        // Every online member writes a control; O writes the last one.
        let online: Vec<&PlanAccount> = self.members[..9].to_vec();
        for (index, account) in online.iter().enumerate() {
            let payload = control_payload(&marker(&format!("m{index}")), index as f64);
            self.write(account, &payload).await?;
        }
        let last = marker("final");
        self.write(self.owner, &control_payload(&last, 42.0))
            .await?;
        let want = online.len() + 1;
        let settled = self
            .converged(&online, |log| {
                count_marker(log, self.name) >= want && fold(&log["updates"])["dev"] == last
            })
            .await?;
        for account in &online {
            if fold(&self.log(account).await?["updates"]) != fold(&settled["updates"]) {
                return Err(format!("{}: {} folds another state", self.name, account.id));
            }
        }

        // Realtime: O's frames reach every member in the live session.
        self.realtime(&online).await?;

        // The offline member catches up; a restarted one keeps its log.
        super::online(self.exec, late, true).await?;
        self.converged(&[late], |log| fold(&log["updates"])["dev"] == last)
            .await?;
        let restarted = self.members[3];
        super::online(self.exec, restarted, false).await?;
        super::online(self.exec, restarted, true).await?;
        self.converged(&[restarted], |log| fold(&log["updates"])["dev"] == last)
            .await?;

        // Forged: M1 names O's address as its sender.
        let deployer = settled["deployer"].clone();
        let owner_addr = settled["updates"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|update| update["payload"]["dev"] == last)
            .map(|update| update["sender_addr"].clone())
            .ok_or("O's update")?;
        let forged = marker("forged");
        let mut payload = control_payload(&forged, 999.0);
        payload["by"] = owner_addr.clone();
        payload["sender_addr"] = owner_addr.clone();
        self.write(self.members[1], &payload).await?;
        let everyone = self.everyone();
        let logged = self
            .converged(&everyone[1..], |log| count_marker(log, &forged) == 1)
            .await?;
        let entry = logged["updates"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|update| update["payload"]["dev"] == forged.as_str())
            .ok_or("the forged update")?;
        if entry["sender_addr"] == owner_addr || entry["sender_addr"] == deployer {
            return Err(format!(
                "{}: a member's update was keyed to O's address: {entry}",
                self.name
            ));
        }

        // Oversized: refused before it is signed, and nobody holds it.
        let oversized = marker("oversized");
        let mut payload = control_payload(&oversized, 1.0);
        payload["pad"] = json!("x".repeat(hub_core::webxdc::WEBXDC_MAX_UPDATE_BYTES + 512));
        refused(self.write(self.members[2], &payload).await)
            .map_err(|error| format!("{}: an oversized update was sent: {error}", self.name))?;
        tokio::time::sleep(Duration::from_secs(5)).await;
        for account in self.everyone() {
            if count_marker(&self.log(account).await?, &oversized) != 0 {
                return Err(format!(
                    "{}: {} holds an oversized update",
                    self.name, account.id
                ));
            }
        }

        // Private: no published update names an account.
        let ids: Vec<&str> = self.ids.iter().map(String::as_str).collect();
        no_raw_account(&logged["updates"], &ids)
            .map_err(|error| format!("{}: {error}", self.name))?;
        Ok(())
    }

    async fn realtime(&self, online: &[&PlanAccount]) -> Result<(), String> {
        let tag = format!("cov92-{}", self.name);
        for account in std::iter::once(&self.owner).chain(online) {
            call(
                self.exec,
                &account.devices[0],
                "webxdc_live_join",
                self.target(),
            )
            .await?;
        }
        let mut reached = false;
        for _ in 0..60 {
            call(
                self.exec,
                &self.owner.devices[0],
                "webxdc_live_burst",
                json!({"tag": tag, "count": 1}),
            )
            .await?;
            let mut everyone = true;
            for account in online {
                let got = call(
                    self.exec,
                    &account.devices[0],
                    "webxdc_live_received",
                    json!({}),
                )
                .await?;
                everyone &= got["frames"].as_array().is_some_and(|frames| {
                    frames
                        .iter()
                        .any(|frame| frame[0].as_str().is_some_and(|name| name.starts_with(&tag)))
                });
            }
            if everyone {
                reached = true;
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        for account in std::iter::once(&self.owner).chain(online) {
            call(
                self.exec,
                &account.devices[0],
                "webxdc_live_leave",
                json!({}),
            )
            .await?;
        }
        if reached {
            Ok(())
        } else {
            Err(format!(
                "{}: O's realtime frames never reached every member",
                self.name
            ))
        }
    }

    /// The pace: an honest burst all counts, a flood is held to the burst.
    async fn pace(&self) -> Result<(), String> {
        let (honest, flooder) = (self.members[5], self.members[6]);
        let mark = format!("{}-pace-honest", self.name);
        // The honest member's own controls from the round still count in its lane's
        // window; a burst from an empty window is what the pace grants (2026-12-05
        // intensive run: the burst's last update was refused `scoped_send_paced`).
        tokio::time::sleep(Duration::from_millis(
            hub_core::webxdc_records::APP_UPDATE_PACE.window_ms() + 2_000,
        ))
        .await;
        for index in 0..BURST {
            self.write(honest, &control_payload(&format!("{mark}-{index}"), 1.0))
                .await?;
        }
        refused(
            self.write(honest, &control_payload(&format!("{mark}-over"), 1.0))
                .await,
        )
        .map_err(|error| format!("{}: an update past the pace was signed: {error}", self.name))?;
        let flood = format!("{}-pace-flood", self.name);
        call(
            self.exec,
            &flooder.devices[0],
            "spam_modified_client",
            json!({"flags": SKIP_PACING}),
        )
        .await?;
        let mut sent = 0;
        for index in 0..BURST + 30 {
            if self
                .write(flooder, &control_payload(&format!("{flood}-{index}"), 2.0))
                .await
                .is_ok()
            {
                sent += 1;
            }
        }
        call(
            self.exec,
            &flooder.devices[0],
            "spam_modified_client",
            json!({"flags": 0}),
        )
        .await?;
        if sent <= BURST {
            return Err(format!(
                "{}: the flooder signed only {sent} updates",
                self.name
            ));
        }
        let others: Vec<&PlanAccount> = self
            .everyone()
            .into_iter()
            .filter(|account| account.id != flooder.id)
            .collect();
        self.converged(&others, |log| count_marker(log, &mark) == BURST)
            .await?;
        tokio::time::sleep(Duration::from_secs(10)).await;
        for account in &others {
            let held = count_marker(&self.log(account).await?, &flood);
            if held > BURST {
                return Err(format!(
                    "{}: {} counts {held} of a flood past the pace",
                    self.name, account.id
                ));
            }
        }
        Ok(())
    }

    /// The kick: M4's update after O removed it counts nowhere.
    async fn kick(&self, kicked: &PlanAccount, kicked_id: &str) -> Result<(), String> {
        call(
            self.exec,
            &self.owner.devices[0],
            "group_action",
            json!({"groupId": self.space, "action": "kick", "accountId": kicked_id}),
        )
        .await?;
        poll(
            self.exec,
            &self.owner.devices[0],
            "group_info",
            json!({"groupId": self.space}),
            |v| v["memberCount"] == self.members.len() + 1,
        )
        .await?;
        let after = format!("{}-kicked", self.name);
        let _ = self.write(kicked, &control_payload(&after, 7.0)).await;
        tokio::time::sleep(Duration::from_secs(15)).await;
        for account in self.everyone() {
            if account.id != kicked.id && count_marker(&self.log(account).await?, &after) != 0 {
                return Err(format!(
                    "{}: {} counts an update a kicked member wrote",
                    self.name, account.id
                ));
            }
        }
        Ok(())
    }
}

async fn join_space(
    exec: &Exec,
    owner: &PlanAccount,
    member: &PlanAccount,
    id: &str,
    space: &Value,
) -> Result<(), String> {
    let invite = call(
        exec,
        &owner.devices[0],
        "invite_link",
        json!({"spaceId": space, "targetAccountId": id}),
    )
    .await?;
    call(
        exec,
        &member.devices[0],
        "redeem_invite",
        json!({"linkText": invite["linkText"], "spaceId": space, "joinHistory": "all"}),
    )
    .await
    .map(drop)
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let accounts = &exec.plan.accounts;
    if accounts.len() < ACCOUNTS {
        return Err("the crowd probe needs eleven accounts".into());
    }
    let owner = &accounts[0];
    let members: Vec<&PlanAccount> = accounts[1..ACCOUNTS].iter().collect();
    let mut ids = Vec::new();
    for account in &accounts[..ACCOUNTS] {
        ids.push(
            exec.real_account(&account.id)
                .ok_or_else(|| format!("{} is not ready", account.id))?,
        );
    }
    let bundle =
        std::fs::read(bundle_path()).map_err(|error| format!("watch-together.xdc: {error}"))?;

    // The Space and its ten members.
    let created = call(
        exec,
        &owner.devices[0],
        "create_space",
        // Open to joins: round 2's bot joins by a link, which an invite-only Space refuses.
        json!({"name": "yapp crowd", "joinPolicy": "open"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let channel = created["channels"][0]["channelId"].clone();
    for (member, id) in members.iter().zip(&ids[1..]) {
        join_space(exec, owner, member, id, &space).await?;
    }
    let space_id = space.as_str().ok_or("space id")?.to_owned();
    let channel_id = channel.as_str().ok_or("channel id")?.to_owned();
    poll(
        exec,
        &owner.devices[0],
        "members",
        json!({"spaceId": space}),
        |v| {
            v["members"]
                .as_array()
                .is_some_and(|rows| rows.len() >= ACCOUNTS)
        },
    )
    .await?;

    // Round 1: posted by O.
    let sent = call(
        exec,
        &owner.devices[0],
        "webxdc_send_channel_bundle",
        json!({"spaceId": space, "channelId": channel, "bundle": bundle}),
    )
    .await?;
    let person = Round {
        exec,
        name: "space-person",
        space: space_id.clone(),
        channel: channel_id.clone(),
        message: sent["operationId"]
            .as_str()
            .ok_or("posted Yapp")?
            .to_owned(),
        owner,
        members: members.clone(),
        ids: ids.clone(),
    };
    person.play().await?;
    person.pace().await?;
    // The pace's honest member spent its whole burst; round 2 writes from the same
    // members, so it starts when their window is empty again (2026-12-05 busy run:
    // the bot round's first update was refused `scoped_send_paced` 2 s early).
    tokio::time::sleep(Duration::from_millis(
        hub_core::webxdc_records::APP_UPDATE_PACE.window_ms() + 2_000,
    ))
    .await;

    // Round 2: posted by a bot.
    let root = exec
        .fleet
        .slot(&owner.devices[0])
        .ok_or("owner missing")?
        .data_dir
        .parent()
        .and_then(Path::parent)
        .ok_or("bots root missing")?
        .join(format!("cov92-bots-{}", crate::now_ms()))
        .join("bots");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let bot = open_bot(&root, "crowd-bot", "echo").await?;
    let botted = async {
        join(exec, &bot, &owner.devices[0], &space_id).await?;
        control(&bot, ControlCommand::Start).await?;
        // The join answers before the bot's own store holds its membership and then the
        // channel; under load it posted too early (`scoped_not_member`, 2026-12-05;
        // `scoped_not_found`, 2027-01-02), so it tries again for a minute as a bot's
        // script would.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let posted = loop {
            match bot
                .account
                .send_yapp(
                    space_id.clone(),
                    channel_id.clone(),
                    YappSource::Package {
                        path: bundle_path(),
                    },
                    Some("Watch together".to_owned()),
                )
                .await
            {
                Ok(posted) => break posted,
                Err(error)
                    if matches!(
                        error.code.as_str(),
                        "scoped_not_member" | "scoped_not_found"
                    ) && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                Err(error) => {
                    return Err(format!("the bot could not post the Yapp: {}", error.code));
                }
            }
        };
        let mut all_ids = ids.clone();
        all_ids.push(bot.account.account_id().ok_or("bot account")?);
        let round = Round {
            exec,
            name: "space-bot",
            space: space_id.clone(),
            channel: channel_id.clone(),
            message: posted["message_id"]
                .as_str()
                .ok_or("the bot's Yapp message")?
                .to_owned(),
            owner,
            members: members.clone(),
            ids: all_ids,
        };
        round.play().await
    }
    .await;
    bot.close().await;
    botted?;

    // Round 3: a ten-member group, posted by O, ending with a kick.
    let made = call(
        exec,
        &owner.devices[0],
        "group_create",
        json!({"name": "yapp crowd group", "members": ids[1..].to_vec()}),
    )
    .await?;
    let group = made["group"]["groupId"].clone();
    for (index, member) in members.iter().enumerate() {
        call(
            exec,
            &member.devices[0],
            "redeem_invite",
            json!({"linkText": made["invitations"][index]["linkText"], "spaceId": group,
                "joinHistory": "all"}),
        )
        .await?;
    }
    poll(
        exec,
        &owner.devices[0],
        "group_info",
        json!({"groupId": group}),
        |v| v["memberCount"] == ACCOUNTS && v["syncing"] == false,
    )
    .await?;
    let group_channel = made["group"]["textChannelId"].clone();
    let sent = call(
        exec,
        &owner.devices[0],
        "webxdc_send_channel_bundle",
        json!({"spaceId": group, "channelId": group_channel, "bundle": bundle}),
    )
    .await?;
    let mut round = Round {
        exec,
        name: "group-person",
        space: group.as_str().ok_or("group id")?.to_owned(),
        channel: group_channel.as_str().ok_or("group channel")?.to_owned(),
        message: sent["operationId"]
            .as_str()
            .ok_or("posted Yapp")?
            .to_owned(),
        owner,
        members: members.clone(),
        ids: ids.clone(),
    };
    round.play().await?;
    let kicked = round.members.remove(4);
    round.kick(kicked, &ids[5]).await?;
    exec.log
        .write(&json!({"event": "coverage_92", "spaceId": space, "groupId": group}));
    Ok(())
}
