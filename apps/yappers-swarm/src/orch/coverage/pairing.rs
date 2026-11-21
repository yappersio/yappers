//! Coverage 36 (T49): the four pairing words are compared on both devices. A matching pair
//! makes the new device ready with the account's Spaces and friends; a mismatch, a reused code
//! and an approver from another account each stop without adding a device.
use super::{call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::task::JoinHandle;

pub(super) async fn comparison_words(exec: &Arc<Exec>) -> Result<(), String> {
    let (existing, other, existing_id, other_id) = pair(exec)?;
    let approver = existing
        .devices
        .first()
        .ok_or("T49 needs an existing device on the first account")?;
    let joiner = existing
        .devices
        .get(1)
        .ok_or("T49 needs a spare, unpaired device slot on the first account")?;
    let second_approver = other
        .devices
        .first()
        .ok_or("T49 needs an existing device on the second account")?;
    let second_joiner = other
        .devices
        .get(1)
        .ok_or("T49 needs a spare, unpaired device slot on the second account")?;

    // The fixture friendship and one Space are what a new device must show after pairing.
    for device in [approver, second_approver] {
        poll(exec, device, "info", json!({}), |value| {
            value["accountReady"] == true && value["network"] == "ready"
        })
        .await?;
    }
    let created = call(
        exec,
        approver,
        "create_space",
        json!({"name":"pairing words"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let other_before = device_ids(&call(exec, second_approver, "info", json!({})).await?);

    // Case 1: both people see the same four words and confirm; the new device catches up. The
    // approver types the new device's short code when one was published (UX-2), so a short
    // code is only a way to the long code: the words below still gate the pairing.
    let (matching_code, matching_short) = start_pairing_codes(exec, joiner).await?;
    let typed = matching_short
        .clone()
        .unwrap_or_else(|| matching_code.clone());
    exec.log.write(&json!({
        "event": "coverage_t49_code_form",
        "shortCode": matching_short.is_some(),
    }));
    let approval = spawn_approval(exec, approver, &typed);
    let (joiner_session, approver_session, joiner_words, approver_words) =
        wait_for_comparing(exec, joiner, approver).await?;
    if joiner_words != approver_words {
        return Err(format!(
            "T49 showed different words: joiner {joiner_words}, approver {approver_words}"
        ));
    }
    let answerer = exec.spawn_pairing_words_answerer(joiner, approver);
    let approved = approval
        .await
        .map_err(|error| format!("T49 matching approval task failed: {error}"))?;
    answerer.abort();
    let approved =
        approved.map_err(|error| format!("T49 matching approval was refused: {error}"))?;
    exec.log.write(&json!({
        "event": "coverage_t49_match",
        "joinerSession": joiner_session,
        "approverSession": approver_session,
        "words": joiner_words,
        "pairedDeviceId": approved["pairedDeviceId"],
    }));
    let ready = poll(exec, joiner, "info", json!({}), |value| {
        value["accountReady"] == true
    })
    .await?;
    if ready["accountId"] != json!(existing_id) {
        return Err(format!(
            "T49 paired the new device into another account: {ready}"
        ));
    }
    let wanted_peer = json!(other_id);
    poll(exec, joiner, "contacts", json!({}), move |value| {
        value["contacts"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["accountId"] == wanted_peer && row["state"] == "accepted")
        })
    })
    .await
    .map_err(|error| format!("T49 the new device does not list its friend: {error}"))?;
    let wanted_space = space.clone();
    poll(exec, joiner, "spaces", json!({}), move |value| {
        value["spaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["spaceId"] == wanted_space && row["isMember"] == true)
        })
    })
    .await
    .map_err(|error| format!("T49 the new device does not list the Space: {error}"))?;

    // Case 2: a fresh code whose words both people reject ends the pairing without a device.
    let mismatch_code = start_pairing_code(exec, second_joiner).await?;
    let approval = spawn_approval(exec, second_approver, &mismatch_code);
    let (joiner_session, approver_session, joiner_words, approver_words) =
        wait_for_comparing(exec, second_joiner, second_approver).await?;
    if joiner_words != approver_words {
        return Err(format!(
            "T49 showed different words before a mismatch: joiner {joiner_words}, approver {approver_words}"
        ));
    }
    // The joiner's person answers first; the approver's gate still waits, so both refusals
    // are read as local decisions rather than as the peer ending the session.
    answer(exec, second_joiner, &joiner_session, false).await?;
    answer(exec, second_approver, &approver_session, false).await?;
    let refused = approval
        .await
        .map_err(|error| format!("T49 mismatch approval task failed: {error}"))?;
    if refused.as_ref().err().map(String::as_str) != Some("pairing_words_mismatch") {
        return Err(format!(
            "T49 mismatch did not refuse the approver: {refused:?}"
        ));
    }
    poll(exec, second_joiner, "snapshot", json!({}), |value| {
        let pairing = &value["account"]["pairing"];
        matches!(
            pairing["state"].as_str(),
            Some("failed" | "discard_required")
        ) && pairing["reason"] == "words_mismatch"
    })
    .await
    .map_err(|error| format!("T49 the joiner did not end on the mismatch: {error}"))?;
    if device_ids(&call(exec, second_approver, "info", json!({})).await?) != other_before {
        return Err("T49 the mismatch added a device to the approver".into());
    }

    // Case 3: the code that completed case 1 is spent.
    let reused = call(
        exec,
        approver,
        "approve_pairing",
        json!({"code":matching_code}),
    )
    .await;
    match reused {
        Err(code) if code == "pairing_code_used" => {}
        other => return Err(format!("T49 reused a pairing code: {other:?}")),
    }

    // Case 4: a device of another account answering the new device's code is refused, and
    // neither device list moves (DEV-03).
    let other_after_mismatch = device_ids(&call(exec, second_approver, "info", json!({})).await?);
    let existing_after_match = device_ids(&call(exec, approver, "info", json!({})).await?);
    let wrong_code = start_pairing_code(exec, second_joiner).await?;
    let approval = spawn_approval(exec, approver, &wrong_code);
    let (joiner_session, approver_session, _joiner_words, _approver_words) =
        wait_for_comparing(exec, second_joiner, approver).await?;
    // The new device's person sees another account and rejects the words; the wrong approver's
    // person then confirms its own leg, which the ended session refuses.
    answer(exec, second_joiner, &joiner_session, false).await?;
    answer(exec, approver, &approver_session, true).await?;
    let refused = approval
        .await
        .map_err(|error| format!("T49 wrong-account approval task failed: {error}"))?;
    match refused.as_ref().err().map(String::as_str) {
        Some("pairing_words_rejected" | "pairing_words_mismatch") => {}
        other => {
            return Err(format!(
                "T49 another account's approval was not refused: {other:?}"
            ));
        }
    }
    poll(exec, second_joiner, "snapshot", json!({}), |value| {
        let pairing = &value["account"]["pairing"];
        matches!(
            pairing["state"].as_str(),
            Some("failed" | "discard_required")
        ) && pairing["reason"] == "words_mismatch"
    })
    .await
    .map_err(|error| format!("T49 the new device did not end on the wrong account: {error}"))?;
    if device_ids(&call(exec, approver, "info", json!({})).await?) != existing_after_match {
        return Err("T49 the wrong approver's account gained a device".into());
    }
    if device_ids(&call(exec, second_approver, "info", json!({})).await?) != other_after_mismatch {
        return Err("T49 the new device's account gained a device from the wrong approver".into());
    }
    Ok(())
}

/// Coverage 37 (#79): the existing device shows a `hubjoin:` code and the new device joins
/// from it. A second scanner, a cancelled code and an expired code are refused, and forward
/// pairing still completes in the same run.
pub(super) async fn reverse_pairing(exec: &Arc<Exec>) -> Result<(), String> {
    let (existing, other, existing_id, other_id) = pair(exec)?;
    let approver = existing
        .devices
        .first()
        .ok_or("reverse pairing needs an existing device")?;
    let joiner = existing
        .devices
        .get(1)
        .ok_or("reverse pairing needs a spare, unpaired slot on the existing account")?;
    let second_scanner = other
        .devices
        .get(1)
        .ok_or("reverse pairing needs a spare, unpaired slot on the second account")?;
    poll(exec, approver, "info", json!({}), |value| {
        value["accountReady"] == true && value["network"] == "ready"
    })
    .await?;
    let created = call(
        exec,
        approver,
        "create_space",
        json!({"name":"reverse pairing"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let existing_before = device_ids(&call(exec, approver, "info", json!({})).await?);
    let other_before = device_ids(
        &call(
            exec,
            other
                .devices
                .first()
                .ok_or("second account device missing")?,
            "info",
            json!({}),
        )
        .await?,
    );

    // The existing device shows the code; the new device joins from it and both people see
    // the same four words. The new device types the short code when one was published (UX-2).
    let (shown, code, _session) = show_code(exec, approver).await?;
    let typed = shown["shortCode"]
        .as_str()
        .map_or_else(|| code.clone(), str::to_owned);
    exec.log.write(&json!({
        "event": "coverage_reverse_pairing_code_form",
        "shortCode": shown["shortCode"].is_string(),
    }));
    start_from_code(exec, joiner, &typed).await?;
    let (joiner_session, approver_session, joiner_words, approver_words) =
        wait_for_comparing(exec, joiner, approver).await?;
    if joiner_words != approver_words {
        return Err(format!(
            "reverse pairing showed different words: joiner {joiner_words}, approver {approver_words}"
        ));
    }

    // A second device presenting an offer for the claimed code is refused as a used code,
    // and the first pairing keeps its session.
    start_from_code(exec, second_scanner, &code).await?;
    poll(exec, second_scanner, "snapshot", json!({}), |value| {
        let pairing = &value["account"]["pairing"];
        pairing["state"] == "failed" && pairing["reason"] == "invitation_ended"
    })
    .await
    .map_err(|error| format!("the second scanner was not refused: {error}"))?;
    if device_ids(&call(exec, approver, "info", json!({})).await?)[..] != existing_before[..] {
        return Err("the second scanner changed the approver's device list".into());
    }

    answer(exec, joiner, &joiner_session, true).await?;
    // HUNT-pairing-1: the approver picks the four words the new device shows.
    answer_picked(exec, approver, &approver_session, &joiner_words).await?;
    let ready = poll(exec, joiner, "info", json!({}), |value| {
        value["accountReady"] == true
    })
    .await?;
    exec.log.write(&json!({
        "event": "coverage_reverse_pairing_match",
        "pairedDeviceId": ready["deviceId"],
        "shownExpiresAtMs": shown["expiresAtMs"],
    }));
    if ready["accountId"] != json!(existing_id) {
        return Err(format!(
            "reverse pairing joined the new device into another account: {ready}"
        ));
    }
    let wanted_peer = json!(other_id);
    poll(exec, joiner, "contacts", json!({}), move |value| {
        value["contacts"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["accountId"] == wanted_peer && row["state"] == "accepted")
        })
    })
    .await
    .map_err(|error| format!("reverse pairing did not bring the friend: {error}"))?;
    let wanted_space = space.clone();
    poll(exec, joiner, "spaces", json!({}), move |value| {
        value["spaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["spaceId"] == wanted_space && row["isMember"] == true)
        })
    })
    .await
    .map_err(|error| format!("reverse pairing did not bring the Space: {error}"))?;
    let existing_after = poll(exec, approver, "info", json!({}), |value| {
        device_ids(value).len() == existing_before.len() + 1
    })
    .await
    .map_err(|error| format!("reverse pairing did not add one device: {error}"))?;
    let existing_after = device_ids(&existing_after);

    // An expired code from the same shown session is refused by the joining device before it
    // dials. The code is moved past the clock skew rather than waited out for its five minutes.
    let (shown, code, session) = show_code(exec, approver).await?;
    let mut invitation = hub_core::pairing_code::decode_pairing_invitation(&code)
        .map_err(|error| format!("the shown reverse code did not decode: {error}"))?;
    invitation.expires_at_ms = hub_core::time::unix_now_ms_saturating()
        .saturating_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1);
    let expired = hub_core::pairing_code::encode_pairing_invitation(&invitation)
        .map_err(|error| format!("the expired reverse code did not encode: {error}"))?;
    match call(
        exec,
        second_scanner,
        "start_device_pairing_from_code",
        json!({"code":expired}),
    )
    .await
    {
        // UX-3: the joining device names the expired code rather than a failed start.
        Err(code) if code == "pairing_invitation_expired" => {}
        other => {
            return Err(format!(
                "an expired reverse code was not refused: {other:?}"
            ));
        }
    }
    call(
        exec,
        approver,
        "cancel_pairing_code",
        json!({"sessionId":session}),
    )
    .await?;
    exec.log.write(&json!({
        "event": "coverage_reverse_pairing_expired",
        "shownExpiresAtMs": shown["expiresAtMs"],
        "movedExpiryToMs": invitation.expires_at_ms,
    }));

    // A code cancelled before any scanner reads it answers that scanner with the ended code.
    let (shown, code, session) = show_code(exec, approver).await?;
    call(
        exec,
        approver,
        "cancel_pairing_code",
        json!({"sessionId":session}),
    )
    .await?;
    start_from_code(exec, second_scanner, &code).await?;
    poll(exec, second_scanner, "snapshot", json!({}), |value| {
        let pairing = &value["account"]["pairing"];
        pairing["state"] == "failed" && pairing["reason"] == "invitation_ended"
    })
    .await
    .map_err(|error| format!("the cancelled code was not refused: {error}"))?;
    exec.log.write(&json!({
        "event": "coverage_reverse_pairing_cancelled",
        "shownExpiresAtMs": shown["expiresAtMs"],
    }));
    if device_ids(&call(exec, approver, "info", json!({})).await?)[..] != existing_after[..] {
        return Err("a refused reverse code changed the approver's device list".into());
    }

    // Forward pairing still completes in the same run: the second account's spare device shows
    // a `hubpair:` code and that account's own first device approves it, so it joins the
    // second account.
    let other_approver = other
        .devices
        .first()
        .ok_or("second account device missing")?;
    let forward_code = start_pairing_code(exec, second_scanner).await?;
    let approval = spawn_approval(exec, other_approver, &forward_code);
    let (_, _, joiner_words, approver_words) =
        wait_for_comparing(exec, second_scanner, other_approver).await?;
    if joiner_words != approver_words {
        return Err(format!(
            "forward pairing showed different words: joiner {joiner_words}, approver {approver_words}"
        ));
    }
    let answerer = exec.spawn_pairing_words_answerer(second_scanner, other_approver);
    let approved = approval
        .await
        .map_err(|error| format!("forward pairing approval task failed: {error}"))?;
    answerer.abort();
    approved.map_err(|error| format!("forward pairing was refused: {error}"))?;
    let ready = poll(exec, second_scanner, "info", json!({}), |value| {
        value["accountReady"] == true
    })
    .await?;
    if ready["accountId"] != json!(other_id) {
        return Err(format!(
            "forward pairing joined the spare device into another account: {ready}"
        ));
    }
    poll(exec, other_approver, "info", json!({}), |value| {
        device_ids(value).len() == other_before.len() + 1
    })
    .await
    .map_err(|error| format!("forward pairing did not add one device: {error}"))?;
    exec.log.write(&json!({
        "event": "coverage_reverse_pairing_forward",
        "pairedDeviceId": ready["deviceId"],
    }));
    Ok(())
}

/// Starts a join from a shown code, retrying while the spare device's network is not ready.
async fn start_from_code(exec: &Exec, device: &str, code: &str) -> Result<Value, String> {
    poll(
        exec,
        device,
        "start_device_pairing_from_code",
        json!({"code":code}),
        |value| !value["pairing"].is_null(),
    )
    .await
}

/// Shows a `hubjoin:` code and returns the snapshot, its text and its session id.
async fn show_code(exec: &Exec, device: &str) -> Result<(Value, String, String), String> {
    let shown = call(exec, device, "show_pairing_code", json!({})).await?;
    let invitation = &shown["pairingInvitation"];
    let code = invitation["pairingCode"]
        .as_str()
        .ok_or("show_pairing_code returned no code")?
        .to_owned();
    let session = invitation["sessionId"]
        .as_str()
        .ok_or("show_pairing_code returned no session id")?
        .to_owned();
    Ok((invitation.clone(), code, session))
}

/// [`start_pairing_code`], with the short code standing for it when one was published.
async fn start_pairing_codes(
    exec: &Exec,
    device: &str,
) -> Result<(String, Option<String>), String> {
    let started = poll(exec, device, "start_pairing", json!({}), |value| {
        value["pairingCode"].is_string()
    })
    .await?;
    let code = started["pairingCode"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "T49 start_pairing returned no code".to_owned())?;
    Ok((code, started["shortCode"].as_str().map(str::to_owned)))
}

/// Starts pairing on a fresh slot, retrying while its network is not ready yet.
async fn start_pairing_code(exec: &Exec, device: &str) -> Result<String, String> {
    let started = poll(exec, device, "start_pairing", json!({}), |value| {
        value["pairingCode"].is_string()
    })
    .await?;
    started["pairingCode"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "T49 start_pairing returned no code".to_owned())
}

/// Runs the approval in the background so the probe can answer both devices' words.
fn spawn_approval(
    exec: &Arc<Exec>,
    approver: &str,
    code: &str,
) -> JoinHandle<Result<Value, String>> {
    let exec = Arc::clone(exec);
    let approver = approver.to_owned();
    let code = code.to_owned();
    tokio::spawn(
        async move { call(&exec, &approver, "approve_pairing", json!({"code":code})).await },
    )
}

/// Waits until both devices show the words and returns both session ids and word lists.
async fn wait_for_comparing(
    exec: &Exec,
    joiner: &str,
    approver: &str,
) -> Result<(String, String, Value, Value), String> {
    let joiner_snapshot = poll(exec, joiner, "snapshot", json!({}), |value| {
        value["account"]["pairing"]["state"] == "comparing"
    })
    .await?;
    let approver_snapshot = poll(exec, approver, "snapshot", json!({}), |value| {
        !value["account"]["pairingApproval"].is_null()
    })
    .await?;
    let pairing = &joiner_snapshot["account"]["pairing"];
    let approval = &approver_snapshot["account"]["pairingApproval"];
    let joiner_session = pairing["session_id"]
        .as_str()
        .or_else(|| pairing["sessionId"].as_str())
        .ok_or("T49 joiner session id missing")?
        .to_owned();
    let approver_session = approval["sessionId"]
        .as_str()
        .or_else(|| approval["session_id"].as_str())
        .ok_or("T49 approver session id missing")?
        .to_owned();
    // HUNT-pairing-1: a picker shows candidates, not the words; when they hold the joiner's
    // words, the approver's side reads as those words.
    let approver_words =
        if approval["words"].is_null() && crate::orch::exec::words_agree(pairing, approval) {
            pairing["words"].clone()
        } else {
            approval["words"].clone()
        };
    Ok((
        joiner_session,
        approver_session,
        pairing["words"].clone(),
        approver_words,
    ))
}

/// Answers "they match" on a picker with the four words the new device shows.
async fn answer_picked(
    exec: &Exec,
    device: &str,
    session: &str,
    words: &Value,
) -> Result<(), String> {
    call(
        exec,
        device,
        "answer_pairing_words",
        json!({"sessionId":session,"matches":true,"pickedWords":words}),
    )
    .await
    .map(|_| ())
    .map_err(|error| format!("answer_pairing_words with picks on {device}: {error}"))
}

async fn answer(exec: &Exec, device: &str, session: &str, matches: bool) -> Result<(), String> {
    call(
        exec,
        device,
        "answer_pairing_words",
        json!({"sessionId":session,"matches":matches}),
    )
    .await
    .map(|_| ())
    .map_err(|error| format!("T49 answer_pairing_words on {device}: {error}"))
}

/// The sorted `(device id, generation)` list an account's `info` reports.
fn device_ids(info: &Value) -> Vec<(String, u64)> {
    let mut devices = info["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|device| {
            Some((
                device["deviceId"].as_str()?.to_owned(),
                device["deviceGeneration"].as_u64().unwrap_or_default(),
            ))
        })
        .collect::<Vec<_>>();
    devices.sort();
    devices
}
