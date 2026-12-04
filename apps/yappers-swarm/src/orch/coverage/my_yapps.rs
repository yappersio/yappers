//! Coverage 81, `my-yapps` (2026-12-04): a Yapp received in a chat, saved to My Yapps and sent
//! on from there. H is friends with S and R; S and R are not friends.
//!
//! - **Received.** S sends H a Yapp in their DM; H's device archives the instance and fetches
//!   its bundle.
//! - **Saved.** H saves it to My Yapps: the entry's id is the bundle's hash and My Yapps lists
//!   it; saving it again answers the same entry and adds none.
//! - **Sent on.** H sends the kept Yapp from My Yapps to R; R's device archives an instance of
//!   the same bundle, fetches it from H and opens it with that hash.

use super::{SKIPPED, call, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

async fn instance(exec: &Exec, device: &str, peer: &str, hash: &str) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        if let Ok(found) = call(
            exec,
            device,
            "webxdc_find_dm_instance",
            json!({"peer": peer, "bundleHash": hash}),
        )
        .await
            && let Some(instance) = found["instance"].as_str()
        {
            return Ok(instance.to_owned());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device} never archived the DM Yapp {hash}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn kept(list: &Value, id: &str) -> usize {
    list["yapps"].as_array().map_or(0, |yapps| {
        yapps.iter().filter(|yapp| yapp["id"] == id).count()
    })
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let accounts = &exec.plan.accounts;
    let [h, s, r] = [0, 1, 2].map(|index| accounts.get(index).cloned());
    let (Some(h), Some(s), Some(r)) = (h, s, r) else {
        return Err("the My Yapps probe needs three accounts".into());
    };
    let id = |account: &crate::orch::plan::PlanAccount| {
        exec.real_account(&account.id)
            .ok_or_else(|| format!("{} is not ready", account.id))
    };
    let (hid, sid, rid) = (id(&h)?, id(&s)?, id(&r)?);
    let (h_dev, s_dev, r_dev) = (&h.devices[0], &s.devices[0], &r.devices[0]);

    let bundle = call(exec, s_dev, "webxdc_probe_bundle", json!({"kind": "plain"})).await?;
    let sent = call(
        exec,
        s_dev,
        "webxdc_send_dm_app",
        json!({"peer": hid, "bundle": bundle["bundle"]}),
    )
    .await?;
    let hash = sent["bundleHash"]
        .as_str()
        .ok_or("the sent Yapp has no hash")?
        .to_owned();

    let received = instance(exec, h_dev, &sid, &hash).await?;
    poll(
        exec,
        h_dev,
        "webxdc_fetch_dm_bundle",
        json!({"instance": received}),
        |_| true,
    )
    .await?;
    let saved = match call(exec, h_dev, "my_yapps_save", json!({"instance": received})).await {
        Err(code) if code == "unavailable_headless" => {
            return Err(format!(
                "{SKIPPED}My Yapps lives in a GUI module; this headless bot build has none"
            ));
        }
        other => other?,
    };
    if saved["id"] != hash.as_str() {
        return Err(format!("My Yapps kept {saved} for the bundle {hash}"));
    }
    let list = call(exec, h_dev, "my_yapps_list", json!({})).await?;
    if kept(&list, &hash) != 1 {
        return Err(format!(
            "My Yapps does not list the saved Yapp once: {list}"
        ));
    }
    let again = call(exec, h_dev, "my_yapps_save", json!({"instance": received})).await?;
    let list = call(exec, h_dev, "my_yapps_list", json!({})).await?;
    if again["id"] != hash.as_str() || kept(&list, &hash) != 1 {
        return Err(format!("saving again changed My Yapps: {again} {list}"));
    }

    let resent = call(
        exec,
        h_dev,
        "my_yapps_send_dm",
        json!({"id": hash, "peer": rid}),
    )
    .await?;
    if resent["bundleHash"] != hash.as_str() {
        return Err(format!("My Yapps sent another bundle: {resent}"));
    }
    let forwarded = instance(exec, r_dev, &hid, &hash).await?;
    poll(
        exec,
        r_dev,
        "webxdc_fetch_dm_bundle",
        json!({"instance": forwarded}),
        |_| true,
    )
    .await?;
    let opened = call(
        exec,
        r_dev,
        "webxdc_open_probe",
        json!({"instance": forwarded}),
    )
    .await?;
    if opened["ok"] != true || opened["bundleHash"] != hash.as_str() {
        return Err(format!(
            "R could not open the Yapp sent from My Yapps: {opened}"
        ));
    }
    exec.log
        .write(&json!({"event":"coverage_81","bundleHash":hash}));
    Ok(())
}
