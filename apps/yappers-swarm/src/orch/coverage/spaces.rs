use super::call;
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) async fn space_pair(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    bid: &str,
) -> Result<(Value, Value), String> {
    space_pair_with(exec, a, b, bid, json!({"name":"coverage"})).await
}

/// [`space_pair`] with its own `create_space` input (a join policy, say).
pub(super) async fn space_pair_with(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    bid: &str,
    input: Value,
) -> Result<(Value, Value), String> {
    let created = call(exec, &a.devices[0], "create_space", input).await?;
    let space = created["spaceId"].clone();
    let channel = created["channels"][0]["channelId"].clone();
    let input = json!({"spaceId":space,"targetAccountId":bid});
    let invite = call(exec, &a.devices[0], "invite_link", input).await?;
    let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
    call(exec, &b.devices[0], "redeem_invite", input).await?;
    joined_membership(exec, a, b, bid, &space).await?;
    Ok((space, channel))
}

pub(super) async fn joined_membership(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    bid: &str,
    space: &Value,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let mut ids = Vec::new();
        let mut observed = serde_json::Map::new();
        for device in a.devices.iter().chain(&b.devices) {
            let response = call(exec, device, "members", json!({"spaceId":space})).await;
            let id = response
                .as_ref()
                .ok()
                .and_then(|v| v["members"].as_array())
                .and_then(|rows| rows.iter().find(|row| row["accountId"] == bid))
                .and_then(|row| row["membershipOperationId"].as_str())
                .map(str::to_owned);
            observed.insert(
                device.clone(),
                json!({"membership":id,"error":response.err()}),
            );
            ids.push(id);
        }
        if let Some(Some(first)) = ids.first()
            && ids.iter().all(|id| id.as_ref() == Some(first))
        {
            exec.log.write(&json!({"event":"coverage_membership",
                "spaceId":space,
                "accountId":bid,
                "membership":first}));
            return Ok(json!(first));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "membership convergence failed: {}",
                Value::Object(observed)
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
