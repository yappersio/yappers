//! The governance checkpoint Space of the intensive run. Four accounts of
//! its own (`gv0`..`gv3`, one device each, outside the life loop) hold one
//! Space whose owner writes more governance records than the checkpoint
//! threshold (`GOVERNANCE_CHECKPOINT_DUE_RECORDS`, 256, see
//! `hub-app/src/scoped_room/checkpoint.rs`): Space renames, and every tenth
//! a role defined and assigned. The product writes the checkpoint on its own.
//!
//! - `gv1` stays online throughout; `gv2` is offline from before the first
//!   record until the checkpoint is written, then comes back and must catch
//!   up to it; `gv3` joins only after the checkpoint and must sync from it.
//! - Asserted (hard): the checkpoint is written (the owner shows an
//!   effective one), every member shows the same checkpoint with the same
//!   recomputed state root, and at the end every member shows the same
//!   governance (name, owner, channel count, members and their roles:
//!   `space_digest`'s `governanceDigest`).
//!
//! Nothing prunes: the product has no Space pruning trigger, so none is
//! driven here.

use std::{sync::Arc, time::Duration};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Intensive, analysis::finding, call, sleep};
use crate::{
    now_ms,
    orch::{
        exec::Exec,
        plan::{Plan, PlanAccount, PlanDevice, PlanPerson},
        verify::Finding,
    },
};

pub const ACCOUNTS: [&str; 4] = ["gv0", "gv1", "gv2", "gv3"];

/// Adds the step's four accounts to the plan (after the life schedule, so
/// the life loop never acts on them).
pub fn extend_plan(plan: &mut Plan) {
    for id in ACCOUNTS {
        let device = format!("{id}-d1");
        plan.persons.push(PlanPerson {
            id: id.to_owned(),
            kind: "single".to_owned(),
            accounts: vec![id.to_owned()],
        });
        plan.accounts.push(PlanAccount {
            id: id.to_owned(),
            person: id.to_owned(),
            display_name: format!("Gov {id}"),
            devices: vec![device.clone()],
        });
        plan.devices.push(PlanDevice {
            id: device,
            account: id.to_owned(),
            index: 0,
            endpoint_mode: None,
        });
    }
}

#[must_use]
pub fn device(account: &str) -> String {
    format!("{account}-d1")
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GovRecord {
    pub space_id: Option<String>,
    pub started_at: u64,
    pub records_written: u32,
    pub record_errors: u32,
    pub first_error: Option<String>,
    pub checkpoint_id: Option<String>,
    pub state_root: Option<String>,
    pub checkpoint_at: Option<u64>,
    pub offline_caught_up_at: Option<u64>,
    pub joiner_synced_at: Option<u64>,
    pub final_digests: Vec<(String, Option<String>)>,
    pub error: Option<String>,
    /// The voice pair's channel, its call segments and what failed in them.
    pub voice_channel: Option<String>,
    pub voice_segments: u32,
    pub voice_errors: Vec<String>,
}

impl Intensive {
    /// Runs the governance checkpoint Space; its findings go to the run.
    pub(super) async fn governance(self: &Arc<Self>, exec: &Arc<Exec>) {
        let mut record = GovRecord {
            started_at: now_ms(),
            ..GovRecord::default()
        };
        let result = self.governance_steps(exec, &mut record).await;
        if let Err(error) = result {
            record.error = Some(error.clone());
            self.push_finding(finding(
                "intensive_governance_checkpoint",
                true,
                None,
                record.space_id.as_deref(),
                format!(
                    "the governance checkpoint Space failed: {error}; look at \
                     intensive-ledger.json (governance) and gv0-d1..gv3-d1's bot logs"
                ),
            ));
        }
        self.records().governance = Some(record);
    }

    async fn governance_steps(
        self: &Arc<Self>,
        exec: &Arc<Exec>,
        record: &mut GovRecord,
    ) -> Result<(), String> {
        let [owner, stays, away, late] = ACCOUNTS.map(device);
        let fleet = &exec.fleet;
        let created = call(
            fleet,
            &owner,
            "create_space",
            json!({"name": "gov 0", "joinPolicy": "open"}),
            60,
        )
        .await?;
        let space = created["spaceId"]
            .as_str()
            .ok_or("create_space named no spaceId")?
            .to_owned();
        record.space_id = Some(space.clone());
        record.voice_channel = created["voiceChannels"][0]["channelId"]
            .as_str()
            .map(str::to_owned);
        for member in [&stays, &away] {
            self.join(fleet, &owner, member, &space).await?;
        }
        // gv2 is away from before the first record to after the checkpoint.
        let away_slot = fleet.slot(&away).ok_or("no gv2 slot")?;
        fleet.quit(&away_slot, Duration::from_secs(20)).await;
        let target = self.config.intensive.governance_records;
        let mut role = 0_u32;
        for index in 1..=target {
            let result = if index % 10 == 0 {
                role += 1;
                self.role(fleet, &owner, &space, role, &stays).await
            } else {
                call(
                    fleet,
                    &owner,
                    "rename_space",
                    json!({"spaceId": space, "name": format!("gov {index}")}),
                    60,
                )
                .await
                .map(|_| ())
            };
            match result {
                Ok(()) => record.records_written += if index % 10 == 0 { 2 } else { 1 },
                Err(error) => {
                    record.record_errors += 1;
                    record.first_error.get_or_insert(error);
                    sleep(1_000).await;
                }
            }
        }
        // The owner writes the final name last, so every member must end on it.
        call(
            fleet,
            &owner,
            "rename_space",
            json!({"spaceId": space, "name": "gov final"}),
            60,
        )
        .await?;
        let (checkpoint, root) = poll_checkpoint(fleet, &owner, &space, None, 900)
            .await
            .map_err(|error| {
                format!(
                    "no checkpoint after {} records ({} refused, first: {:?}): {error}",
                    record.records_written, record.record_errors, record.first_error
                )
            })?;
        record.checkpoint_id = Some(checkpoint.clone());
        record.state_root = Some(root.clone());
        record.checkpoint_at = Some(now_ms());
        // The member online throughout holds it.
        poll_checkpoint(fleet, &stays, &space, Some((&checkpoint, &root)), 600)
            .await
            .map_err(|error| format!("{stays}, online throughout: {error}"))?;
        // The member away across it comes back and catches up.
        fleet.start(&away_slot).await?;
        if !fleet
            .wait_online(
                &away_slot,
                Duration::from_secs(self.config.timeouts.startup_s),
            )
            .await
        {
            return Err(format!("{away} did not restart"));
        }
        poll_checkpoint(fleet, &away, &space, Some((&checkpoint, &root)), 900)
            .await
            .map_err(|error| format!("{away}, offline across the checkpoint: {error}"))?;
        record.offline_caught_up_at = Some(now_ms());
        // A new member joins after it and syncs from it.
        self.join(fleet, &owner, &late, &space).await?;
        poll_checkpoint(fleet, &late, &space, Some((&checkpoint, &root)), 900)
            .await
            .map_err(|error| format!("{late}, joined after the checkpoint: {error}"))?;
        record.joiner_synced_at = Some(now_ms());
        Ok(())
    }

    /// After the checkpoint steps: `gv0` and `gv1` talk in the Space's voice
    /// channel (the synthetic voice backend speaks for both) in four-minute
    /// calls, one after another, until `until_ms`. Every call that ends leaves a
    /// `media: link report` on both sides, so each wave has voice links to judge
    /// (the life loop's few calls rarely overlap).
    pub(super) async fn voice_pair(self: &Arc<Self>, exec: &Arc<Exec>, until_ms: u64) {
        let (space, channel) = {
            let records = self.records();
            let Some(record) = records.governance.as_ref() else {
                return;
            };
            if record.error.is_some() {
                return;
            }
            let (Some(space), Some(channel)) =
                (record.space_id.clone(), record.voice_channel.clone())
            else {
                return;
            };
            (space, channel)
        };
        let devices = [device(ACCOUNTS[0]), device(ACCOUNTS[1])];
        let fleet = &exec.fleet;
        let mut errors = Vec::new();
        for device in &devices {
            if let Err(error) = call(fleet, device, "voice_speaker", json!({"on": true}), 30).await
            {
                errors.push(format!("{device} voice_speaker: {error}"));
            }
        }
        let mut segments = 0_u32;
        while now_ms() + 60_000 < until_ms {
            for device in &devices {
                if let Err(error) = call(
                    fleet,
                    device,
                    "voice_join",
                    json!({"spaceId": space, "channelId": channel}),
                    60,
                )
                .await
                {
                    errors.push(format!("{device} voice_join: {error}"));
                }
            }
            let stay = 240_000_u64.min(until_ms.saturating_sub(now_ms() + 30_000));
            sleep(stay).await;
            for device in &devices {
                if let Err(error) = call(fleet, device, "voice_leave", json!({}), 60).await {
                    errors.push(format!("{device} voice_leave: {error}"));
                }
            }
            segments += 1;
            sleep(5_000).await;
        }
        if let Some(record) = self.records().governance.as_mut() {
            record.voice_segments = segments;
            record.voice_errors = errors;
        }
    }

    async fn join(
        &self,
        fleet: &crate::orch::procs::Fleet,
        owner: &str,
        member: &str,
        space: &str,
    ) -> Result<(), String> {
        let link = call(
            fleet,
            owner,
            "join_link",
            json!({"spaceId": space, "requiresApproval": false}),
            60,
        )
        .await?;
        let mut last = String::new();
        for _ in 0..5 {
            match call(
                fleet,
                member,
                "redeem_join_link",
                json!({"spaceId": space, "linkText": link["linkText"], "joinHistory": "all"}),
                120,
            )
            .await
            {
                Ok(_) => return self.wait_member(fleet, owner, member, space).await,
                Err(error) => last = error,
            }
            sleep(5_000).await;
        }
        Err(format!("{member} could not join: {last}"))
    }

    /// Until the owner and the member both list the member in the Space: a join the
    /// member's own device and the owner agree on, before the member may go away.
    async fn wait_member(
        &self,
        fleet: &crate::orch::procs::Fleet,
        owner: &str,
        member: &str,
        space: &str,
    ) -> Result<(), String> {
        let account = call(fleet, member, "info", json!({}), 30).await?["accountId"]
            .as_str()
            .ok_or("member has no account id")?
            .to_owned();
        let deadline = now_ms() + 120_000;
        loop {
            let mut listed = true;
            for device in [owner, member] {
                let members = call(fleet, device, "members", json!({"spaceId": space}), 30)
                    .await
                    .unwrap_or_default();
                listed &= members["members"].as_array().is_some_and(|rows| {
                    rows.iter().any(|row| row["accountId"] == account.as_str())
                });
            }
            if listed {
                return Ok(());
            }
            if now_ms() >= deadline {
                return Err(format!(
                    "{member} joined but {owner} and {member} did not both list it within 120 s"
                ));
            }
            sleep(1_000).await;
        }
    }

    async fn role(
        &self,
        fleet: &crate::orch::procs::Fleet,
        owner: &str,
        space: &str,
        role: u32,
        member: &str,
    ) -> Result<(), String> {
        let defined = call(
            fleet,
            owner,
            "define_role",
            json!({"spaceId": space, "name": format!("r{role}"), "permissions": ["invite"]}),
            60,
        )
        .await?;
        let role_id = defined["roleId"]
            .as_str()
            .ok_or_else(|| format!("define_role named no roleId: {defined}"))?
            .to_owned();
        let account = call(fleet, member, "info", json!({}), 30).await?["accountId"]
            .as_str()
            .ok_or("member has no account id")?
            .to_owned();
        call(
            fleet,
            owner,
            "assign_role",
            json!({"spaceId": space, "roleId": role_id, "accountId": account}),
            60,
        )
        .await
        .map(|_| ())
    }

    /// The end check: every member shows the same checkpoint and the same
    /// governance digest (retried for three minutes).
    pub(super) async fn governance_end(self: &Arc<Self>, exec: &Arc<Exec>) -> Vec<Finding> {
        let Some(record) = self.records().governance.clone() else {
            return Vec::new();
        };
        // A step that failed is already the finding; its members never all joined.
        if record.error.is_some() {
            return Vec::new();
        }
        let (Some(space), Some(checkpoint)) = (record.space_id.clone(), record.checkpoint_id)
        else {
            return Vec::new();
        };
        let devices: Vec<String> = ACCOUNTS.map(device).to_vec();
        let deadline = now_ms() + 180_000;
        loop {
            let mut digests = Vec::new();
            let mut checkpoints = Vec::new();
            for device in &devices {
                let digest = call(
                    &exec.fleet,
                    device,
                    "space_digest",
                    json!({"spaceId": space, "maxPages": 4}),
                    120,
                )
                .await
                .ok()
                .and_then(|value| value["governanceDigest"].as_str().map(str::to_owned));
                let shown = call(
                    &exec.fleet,
                    device,
                    "space_checkpoint",
                    json!({"spaceId": space}),
                    30,
                )
                .await
                .ok();
                digests.push((device.clone(), digest));
                checkpoints.push((device.clone(), shown));
            }
            let same_digest = digests
                .iter()
                .all(|(_, digest)| digest.is_some() && *digest == digests[0].1);
            // A later checkpoint is fine as long as every member shows the same one.
            let first = checkpoints[0].1.clone().unwrap_or(Value::Null);
            let same_checkpoint = first["checkpointId"].is_string()
                && checkpoints
                    .iter()
                    .all(|(_, shown)| shown.as_ref() == Some(&first));
            if (same_digest && same_checkpoint) || now_ms() >= deadline {
                let mut findings = Vec::new();
                if !same_digest {
                    findings.push(finding(
                        "intensive_governance_divergence",
                        true,
                        None,
                        Some(&space),
                        format!(
                            "the members of the governance checkpoint Space end with different \
                             governance digests: {digests:?}; look at space_digest on each and \
                             their bot logs"
                        ),
                    ));
                }
                if !same_checkpoint {
                    findings.push(finding(
                        "intensive_governance_checkpoint_divergence",
                        true,
                        None,
                        Some(&space),
                        format!(
                            "the members show different checkpoints at the end (written: \
                             {checkpoint}): {checkpoints:?}"
                        ),
                    ));
                }
                if let Some(record) = self.records().governance.as_mut() {
                    record.final_digests = digests;
                }
                return findings;
            }
            sleep(15_000).await;
        }
    }
}

/// Polls `device` until it shows an effective checkpoint of `space` (the
/// given one, with its root, when `expect` names it); `(id, root)`.
async fn poll_checkpoint(
    fleet: &crate::orch::procs::Fleet,
    device: &str,
    space: &str,
    expect: Option<(&str, &str)>,
    bound_s: u64,
) -> Result<(String, String), String> {
    let deadline = now_ms() + bound_s * 1_000;
    let mut last = Value::Null;
    loop {
        if let Ok(shown) = call(
            fleet,
            device,
            "space_checkpoint",
            json!({"spaceId": space}),
            30,
        )
        .await
        {
            last = shown.clone();
            if let (Some(id), Some(root)) =
                (shown["checkpointId"].as_str(), shown["stateRoot"].as_str())
            {
                match expect {
                    None => return Ok((id.to_owned(), root.to_owned())),
                    Some((want, want_root)) if id == want => {
                        if root == want_root {
                            return Ok((id.to_owned(), root.to_owned()));
                        }
                        return Err(format!(
                            "shows checkpoint {id} with state root {root}, the writer recomputed \
                             {want_root}"
                        ));
                    }
                    // Another checkpoint than the one waited for (a later one) is compared
                    // across every member at the end.
                    Some(_) => return Ok((id.to_owned(), root.to_owned())),
                }
            }
        }
        if now_ms() >= deadline {
            return Err(format!(
                "no matching checkpoint within {bound_s} s on {device}; last answer {last}"
            ));
        }
        sleep(5_000).await;
    }
}
