//! From-grant joins and rejoins, compared with admitted signed operations.
use super::{call, poll, spaces::joined_membership};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

pub(super) async fn from_grant(
    exec: &Exec,
    owner: &PlanAccount,
    member: &PlanAccount,
    member_id: &str,
) -> Result<(), String> {
    let input = json!({"name":"signed history", "historyPolicy":"from_grant", "joinPolicy":"open"});
    let created = call(exec, &owner.devices[0], "create_space", input).await?;
    let space = &created["spaceId"];
    let channel = &created["channels"][0]["channelId"];
    let before = crate::nonce::item_nonce(exec.config.seed, "history-before-join");
    let input =
        json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(&before)});
    let sent = call(exec, &owner.devices[0], "send_space", input).await?;
    let input = json!({"spaceId":space,"channelId":channel,"nonce":before});
    call(exec, &owner.devices[0], "pin_space", input).await?;
    let mut earlier = vec![(before, sent)];
    let mut previous_floor = None;
    for phase in ["join", "rejoin"] {
        let latest = earlier.iter().try_fold(0u64, |latest, (_, sent)| {
            sent["createdAtMs"]
                .as_u64()
                .map(|created| latest.max(created))
                .ok_or("signed pre-anchor message time missing")
        })?;
        // All bots share this clock. Establish the ordering before signing the join;
        // exclusion is still checked against the actual signed anchor, without grace.
        let budget =
            std::time::Duration::from_millis(hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1_000);
        if !exec.wait_until(budget, || crate::now_ms() > latest).await {
            return Err(format!(
                "{phase}: joining clock did not pass pre-anchor message time {latest}"
            ));
        }
        exec.log
            .write(&json!({"event":"coverage_history_ready", "phase":phase,
            "latestPreCreatedAtMs":latest, "nowMs":crate::now_ms()}));
        let evidence = join(exec, owner, member, member_id, space).await?;
        let channel_id = channel.as_str().ok_or("channel ID missing")?;
        let history = &evidence["channels"][channel_id];
        let floor = history["createdAtMs"]
            .as_u64()
            .ok_or("signed anchor missing")?;
        if history["kind"] != "from_anchor"
            || previous_floor.is_some_and(|previous| floor <= previous)
        {
            return Err(format!(
                "{phase}: wrong or unchanged signed history: {evidence}"
            ));
        }
        let (nonce, sent) = check_reading(
            exec,
            owner,
            member,
            (space, channel),
            &earlier,
            (&evidence, phase),
        )
        .await?;
        exec.log.write(
            &json!({"event":"coverage_history","phase":phase,"spaceId":space,
            "channelId":channel,"evidence":evidence,"earlier":earlier,"later":sent}),
        );
        previous_floor = Some(floor);
        earlier.push((nonce, sent));
        if phase == "join" {
            call(exec, &member.devices[0], "leave", json!({"spaceId":space})).await?;
            let input = json!({"spaceId":space});
            poll(exec, &owner.devices[0], "members", input, |v| {
                v["members"]
                    .as_array()
                    .is_some_and(|rows| !rows.iter().any(|row| row["accountId"] == member_id))
            })
            .await?;
        }
    }
    Ok(())
}

async fn join(
    exec: &Exec,
    owner: &PlanAccount,
    member: &PlanAccount,
    member_id: &str,
    space: &Value,
) -> Result<Value, String> {
    let input = json!({"spaceId":space,"requiresApproval":false});
    let link = call(exec, &owner.devices[0], "join_link", input).await?;
    let input = json!({"spaceId":space,"linkText":link["linkText"],"joinHistory":"all"});
    call(exec, &member.devices[0], "redeem_join_link", input).await?;
    let membership = joined_membership(exec, owner, member, member_id, space).await?;
    let evidence = call(
        exec,
        &member.devices[0],
        "space_history",
        json!({"spaceId":space}),
    )
    .await?;
    if evidence["membershipOperationId"] != membership {
        return Err(format!(
            "signed history names another membership: {evidence}"
        ));
    }
    Ok(evidence)
}

async fn check_reading(
    exec: &Exec,
    owner: &PlanAccount,
    member: &PlanAccount,
    (space, channel): (&Value, &Value),
    earlier: &[(String, Value)],
    (evidence, phase): (&Value, &str),
) -> Result<(String, Value), String> {
    let channel_id = channel.as_str().ok_or("channel ID missing")?;
    let history = &evidence["channels"][channel_id];
    let floor = history["createdAtMs"]
        .as_u64()
        .ok_or("signed anchor missing")?;
    for (_, sent) in earlier {
        if sent["createdAtMs"]
            .as_u64()
            .is_none_or(|created| created >= floor)
        {
            return Err(format!(
                "{phase}: pre-anchor condition not established: {sent}; {history}"
            ));
        }
    }
    let nonce = crate::nonce::item_nonce(exec.config.seed, &format!("history-after-{phase}"));
    let input =
        json!({"spaceId":space,"channelId":channel,"text":crate::nonce::item_marker(&nonce)});
    let sent = call(exec, &owner.devices[0], "send_space", input).await?;
    if sent["createdAtMs"]
        .as_u64()
        .is_none_or(|created| created < floor)
    {
        return Err(format!(
            "{phase}: post-anchor condition not established: {sent}; {history}"
        ));
    }
    for device in &member.devices {
        let input = json!({"spaceId":space,"channelId":channel,"nonce":nonce});
        poll(exec, device, "space_find", input, |v| {
            v["content"]["kind"] == "available"
        })
        .await?;
        exclude_earlier(exec, device, space, channel, earlier).await?;
        let own = call(exec, device, "space_history", json!({"spaceId":space})).await?;
        if own["channels"][channel_id] != *history {
            return Err(format!("{device} has a different signed history: {own}"));
        }
    }
    Ok((nonce, sent))
}

async fn exclude_earlier(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    earlier: &[(String, Value)],
) -> Result<(), String> {
    let pins = call(
        exec,
        device,
        "pins",
        json!({"spaceId":space,"channelId":channel}),
    )
    .await?;
    for (nonce, sent) in earlier {
        if pins.to_string().contains(nonce) {
            return Err(format!("{device}: pre-anchor pin is readable"));
        }
        let input = json!({"spaceId":space,"channelId":channel,"nonce":nonce});
        let page = call(exec, device, "space_find", input).await;
        if page.as_ref().err().map(String::as_str) != Some("nonce_not_found") {
            return Err(format!("{device}: pre-anchor timeline item: {page:?}"));
        }
        let input = json!({"spaceId":space,"channelId":channel,"operationId":sent["operationId"]});
        let around = call(exec, device, "space_around", input).await;
        if around.as_ref().err().map(String::as_str) != Some("scoped_not_found") {
            return Err(format!("{device}: pre-anchor lookup by ID: {around:?}"));
        }
    }
    Ok(())
}
