//! Coverage 52: the join-link text codec and its two refusals. An app-built
//! link is the current version and joins; a link of any other version fails as
//! `UnsupportedVersion`;
//! a link whose signed record names a mirror role is refused at intake and by
//! the evaluator, and nobody joins through it.

use super::{call, poll, refused, spaces};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

/// The join-link version this build writes (`hub_app::scoped_join_link`'s
/// `SCOPED_JOIN_LINK_VERSION`). Every backend and wire format restarted at version one
/// before the release (b3220fd46, 2026-11-25); the rank once named its version 5.
const CURRENT_VERSION: u8 = 1;
/// A version this build does not read: the next one.
const OTHER_VERSION: u8 = CURRENT_VERSION + 1;

fn as_version(link: &str, version: u8) -> Result<String, String> {
    let body = link
        .strip_prefix(hub_app::SCOPED_JOIN_LINK_PREFIX)
        .ok_or("join link prefix")?;
    let mut binary = data_encoding::BASE64URL_NOPAD
        .decode(body.as_bytes())
        .map_err(|e| e.to_string())?;
    *binary.first_mut().ok_or("join link empty")? = version;
    Ok(format!(
        "{}{}",
        hub_app::SCOPED_JOIN_LINK_PREFIX,
        data_encoding::BASE64URL_NOPAD.encode(&binary)
    ))
}

async fn has_space(exec: &Exec, device: &str, space: &Value) -> Result<bool, String> {
    let listed = call(exec, device, "spaces", json!({})).await?;
    Ok(listed["spaces"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["spaceId"].as_str() == space.as_str() && row["isMember"] == true)
    }))
}

async fn open_space(exec: &Exec, owner: &PlanAccount, name: &str) -> Result<Value, String> {
    let created = call(
        exec,
        &owner.devices[0],
        "create_space",
        json!({
            "name": name,
            "joinPolicy": "open",
        }),
    )
    .await?;
    Ok(created["spaceId"].clone())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, _) = super::pair(exec)?;
    let space = open_space(exec, &a, "link v5").await?;
    let created = call(
        exec,
        &a.devices[0],
        "join_link",
        json!({"spaceId":space.clone()}),
    )
    .await?;
    let link = created["linkText"]
        .as_str()
        .ok_or("join link text")?
        .to_owned();
    let info = call(
        exec,
        &a.devices[0],
        "join_link_info",
        json!({"linkText":link}),
    )
    .await?;
    if info["ok"] != true || info["version"] != CURRENT_VERSION {
        return Err(format!(
            "the app-built link is not version {CURRENT_VERSION}: {info}"
        ));
    }

    // Another version is refused before the checksum is even read.
    let old = as_version(&link, OTHER_VERSION)?;
    let old_info = call(
        exec,
        &a.devices[0],
        "join_link_info",
        json!({"linkText":old}),
    )
    .await?;
    if old_info["ok"] != false || old_info["error"] != "UnsupportedVersion" {
        return Err(format!(
            "a version-{OTHER_VERSION} link did not fail as UnsupportedVersion: {old_info}"
        ));
    }
    let v4_intake = refused(
        call(
            exec,
            &b.devices[0],
            "redeem_join_link",
            json!({"linkText":old,"spaceId":space.clone(),"joinHistory":"all"}),
        )
        .await,
    )?;
    if v4_intake != "scoped_invalid_input" {
        return Err(format!(
            "a version-{OTHER_VERSION} link was refused as {v4_intake}"
        ));
    }
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    if has_space(exec, &b.devices[0], &space).await? {
        return Err(format!("the version-{OTHER_VERSION} link joined the Space"));
    }

    // The current version joins.
    call(
        exec,
        &b.devices[0],
        "redeem_join_link",
        json!({"linkText":link,"spaceId":space.clone(),"joinHistory":"all"}),
    )
    .await?;
    spaces::joined_membership(
        exec,
        &a,
        &b,
        &exec.real_account(&b.id).ok_or("B id")?,
        &space,
    )
    .await?;
    poll(exec, &b.devices[0], "spaces", json!({}), |listed| {
        listed["spaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["spaceId"].as_str() == space.as_str() && row["isMember"] == true)
        })
    })
    .await?;

    // A mirror-role link: the evaluator keeps the record but admits nobody,
    // intake refuses it as a link this app cannot honour, and no one joins.
    let second = open_space(exec, &a, "link mirror").await?;
    let mirror = call(
        exec,
        &a.devices[0],
        "join_link_mirror",
        json!({"spaceId":second,"mirrorRole":"44".repeat(32)}),
    )
    .await?;
    let mirror_text = mirror["linkText"]
        .as_str()
        .ok_or("mirror link text")?
        .to_owned();
    let mirror_info = call(
        exec,
        &a.devices[0],
        "join_link_info",
        json!({"linkText":mirror_text}),
    )
    .await?;
    if mirror_info["ok"] != true || mirror_info["version"] != CURRENT_VERSION {
        return Err(format!("the mirror-role link is malformed: {mirror_info}"));
    }
    let state = poll(
        exec,
        &a.devices[0],
        "join_link_state",
        json!({"spaceId":second,"linkOperationId":mirror["linkOperationId"]}),
        |state| state["known"] == true,
    )
    .await?;
    if state["known"] != true || state["mirrorRole"] != "44".repeat(32) || state["admits"] != false
    {
        return Err(format!(
            "the evaluator did not keep and refuse the mirror-role link: {state}"
        ));
    }
    let mirror_intake = refused(
        call(
            exec,
            &b.devices[0],
            "redeem_join_link",
            json!({"linkText":mirror_text,"spaceId":second.clone(),"joinHistory":"all"}),
        )
        .await,
    )?;
    if mirror_intake != "scoped_link_needs_newer_app" {
        return Err(format!(
            "the mirror-role link was refused as {mirror_intake}"
        ));
    }
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    if has_space(exec, &b.devices[0], &second).await? {
        return Err("the mirror-role link joined the Space".into());
    }

    exec.log.write(&json!({
        "event": "coverage_52_link_v5",
        "version": CURRENT_VERSION,
        "v4Error": old_info["error"],
        "v4Intake": v4_intake,
        "mirrorState": state,
        "mirrorIntake": mirror_intake,
        "joined": true,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::as_version;

    #[test]
    fn a_downgraded_link_names_the_old_version() {
        use data_encoding::BASE64URL_NOPAD;
        let link = format!("{}AAEC", hub_app::SCOPED_JOIN_LINK_PREFIX);
        let old = as_version(&link, 4).unwrap();
        let body = old.strip_prefix(hub_app::SCOPED_JOIN_LINK_PREFIX).unwrap();
        let bytes = BASE64URL_NOPAD.decode(body.as_bytes()).unwrap();
        assert_eq!(bytes.first(), Some(&4));
    }
}
