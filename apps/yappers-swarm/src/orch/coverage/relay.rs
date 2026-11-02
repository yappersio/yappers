use super::{call, online};
use crate::orch::exec::Exec;
use serde_json::json;

pub(super) async fn relay_trust(exec: &Exec) -> Result<(), String> {
    let device = exec
        .plan
        .devices
        .iter()
        .find(|d| d.endpoint_mode.as_deref() != Some("relay_only"))
        .ok_or("no device without a transport override")?;
    let a = exec
        .plan
        .accounts
        .iter()
        .find(|a| a.id == device.account)
        .ok_or("privacy account missing")?
        .clone();
    let device = &device.id;
    let before = call(exec, device, "privacy", json!({})).await?;
    let result: Result<(), String> = async {
        let privacy = call(exec, device, "privacy", json!({"choice":"private"})).await?;
        if privacy["applies"] != true {
            return Err(
                "transport override prevents exercising privacy setting; use --network public"
                    .into(),
            );
        }
        let space = call(
            exec,
            device,
            "create_space",
            json!({"name":"coverage relay trust"}),
        )
        .await?["spaceId"]
            .clone();
        let first = "https://swarm-relay-one.invalid/";
        let second = "https://swarm-relay-two.invalid/";
        let input = json!({"spaceId":space,"relays":[first]});
        call(exec, device, "space_relays_set", input).await?;
        let plan = call(exec, device, "relay_plan", json!({})).await?;
        if plan["relays"]
            .as_array()
            .ok_or("relay view missing")?
            .contains(&json!(first))
        {
            return Err("untrusted relay entered plan".into());
        }
        let input = json!({"spaceId":space,"relays":[first],"trusted":true});
        let trusted = call(exec, device, "space_relay_trust", input).await?;
        if trusted["trust"] != "trusted" {
            return Err("trust not granted".into());
        }
        let plan = call(exec, device, "relay_plan", json!({})).await?;
        if !plan["relays"]
            .as_array()
            .ok_or("relay view missing")?
            .contains(&json!(first))
        {
            return Err("trusted relay absent from plan".into());
        }
        let input = json!({"spaceId":space,"relays":[second]});
        call(exec, device, "space_relays_set", input).await?;
        if call(
            exec,
            device,
            "space_relay_trust",
            json!({"spaceId":space,"relays":[first],"trusted":true}),
        )
        .await
        .err()
        .as_deref()
            != Some("scoped_action_changed")
        {
            return Err("stale trust did not fail closed".into());
        }
        let changed = call(exec, device, "space_relays", json!({"spaceId":space})).await?;
        if changed["trust"] != "changed" {
            return Err("changed pins not reported".into());
        }
        let plan = call(exec, device, "relay_plan", json!({})).await?;
        if plan["relays"]
            .as_array()
            .ok_or("relay view missing")?
            .contains(&json!(second))
        {
            return Err("changed relay entered plan".into());
        }
        let input = json!({"spaceId":space,"relays":[second],"trusted":true});
        call(exec, device, "space_relay_trust", input).await?;
        call(exec, device, "coverage_corrupt_trust", json!({})).await?;
        online(exec, &a, false).await?;
        online(exec, &a, true).await?;
        if call(exec, device, "space_relays", json!({"spaceId":space})).await?["trust"] != "off" {
            return Err("malformed trust persisted as trusted".into());
        }
        if call(exec, device, "relay_plan", json!({})).await?["relays"]
            .as_array()
            .ok_or("relay view missing")?
            .contains(&json!(second))
        {
            return Err("malformed trust granted a route".into());
        }
        let input = json!({"spaceId":space,"trusted":false});
        call(exec, device, "space_relay_trust", input).await?;
        Ok(())
    }
    .await;
    let input = json!({"choice":before["connectionPrivacy"]});
    call(exec, device, "privacy", input).await?;
    result
}
