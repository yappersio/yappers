//! Coverage 79, `space-codes` (2026-12-04): a Space's 10-character short code and its
//! lifetime. A owns the Space; B joins by the code, C by a shared
//! `https://yapp.contact/space#CODE` link, D tries every code that must no longer work.
//!
//! - **Made.** A day code: `XXXXX-XXXXX`, lifetime `day`, ending a day from now.
//! - **Expired.** D, its clock a moment past the day code's end, is refused `code_expired`, and
//!   still two days on (the lookup also reads the record day before today's); three days on,
//!   the per-UTC-day records are gone, so `code_not_found`.
//! - **Joined.** B joins by the day code and is a member on A.
//! - **Rotated.** Rotating to a week, a month and then a never-ending code: each one ends as
//!   its lifetime says (none for never), and D is refused every code rotated away.
//! - **Link.** C joins by the never code inside a `yapp.contact/space#` link.
//! - **Listed.** A's code list shows the current short code.
//! - **Revoked.** After A revokes the code, D is refused it and A lists it no more.

use super::{call, pair, poll, refused};
use crate::bot::SPACE_LINK_PREFIX;
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// How far a code's end may sit from the lifetime's, for the time the call took.
const SLACK_MS: u64 = 10 * 60 * 1_000;

fn account(exec: &Exec, index: usize) -> Result<(PlanAccount, String), String> {
    let account = exec
        .plan
        .accounts
        .get(index)
        .cloned()
        .ok_or("the short code probe needs four accounts")?;
    let id = exec.real_account(&account.id).ok_or("account not ready")?;
    Ok((account, id))
}

fn short_code(dto: &Value) -> Result<String, String> {
    let code = dto["shortCode"]
        .as_str()
        .ok_or_else(|| format!("no short code: {dto}"))?;
    let letters = code.chars().filter(char::is_ascii_alphanumeric).count();
    if letters != 10 || code.len() != 11 || code.as_bytes()[5] != b'-' {
        return Err(format!("the short code {code} is not XXXXX-XXXXX"));
    }
    Ok(code.to_owned())
}

/// Checks `dto`'s lifetime and end against `days` from `at_ms` (`None`: never ends).
fn lifetime(dto: &Value, name: &str, days: Option<u64>, at_ms: u64) -> Result<(), String> {
    if dto["shortCodeLifetime"] != name {
        return Err(format!("a {name} code answered {dto}"));
    }
    match (days, dto["shortCodeExpiresAtMs"].as_u64()) {
        (None, None) => Ok(()),
        (Some(days), Some(end)) if end.abs_diff(at_ms + days * DAY_MS) <= SLACK_MS => Ok(()),
        _ => Err(format!("a {name} code ends wrong: {dto}")),
    }
}

async fn wait_member(exec: &Exec, device: &str, space: &Value) -> Result<(), String> {
    poll(exec, device, "spaces", json!({}), |v| {
        v["spaces"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["spaceId"] == *space && row["isMember"] == true)
        })
    })
    .await
    .map(drop)
}

async fn member_on(exec: &Exec, device: &str, space: &Value, account: &str) -> Result<(), String> {
    poll(exec, device, "members", json!({"spaceId": space}), |v| {
        v["members"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == account))
    })
    .await
    .map(drop)
}

async fn join(exec: &Exec, device: &str, code: &str, space: &Value) -> Result<Value, String> {
    call(
        exec,
        device,
        "join_space_by_code",
        json!({"code": code, "expectedSpaceId": space, "spaceId": space, "joinHistory": "all"}),
    )
    .await
}

/// D's join by `code` must be refused with one of `codes`.
async fn refused_join(
    exec: &Exec,
    device: &str,
    code: &str,
    space: &Value,
    codes: &[&str],
    why: &str,
) -> Result<(), String> {
    let refusal = refused(join(exec, device, code, space).await)
        .map_err(|error| format!("{why}: {error}"))?;
    if codes.contains(&refusal.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "{why}: refused {refusal}, expected one of {codes:?}"
        ))
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, _, _, _) = pair(exec)?;
    let (b, bid) = account(exec, 1)?;
    let (c, cid) = account(exec, 2)?;
    let (d, _) = account(exec, 3)?;
    let (owner, d_dev) = (&a.devices[0], &d.devices[0]);
    // A code without a target stands for a join link, which an invite-only Space refuses:
    // the Space is open to joins, as sharing a code makes it (rank 52, the UI's share dialog).
    let created = call(
        exec,
        owner,
        "create_space",
        json!({"name": "short codes", "joinPolicy": "open"}),
    )
    .await?;
    let space = created["spaceId"].clone();

    // A day code.
    let at = crate::now_ms();
    let made = call(
        exec,
        owner,
        "space_code",
        json!({"spaceId": space, "shortLifetime": "day"}),
    )
    .await?;
    let code = made["code"].as_str().ok_or("no Space code")?.to_owned();
    let day = short_code(&made)?;
    lifetime(&made, "day", Some(1), at)?;

    // A moment past its end, the same record day still holds the code: it has expired.
    call(
        exec,
        d_dev,
        "clock_offset",
        json!({"offsetMs": DAY_MS + 5_000}),
    )
    .await?;
    let expired = refused_join(
        exec,
        d_dev,
        &day,
        &space,
        &["code_expired"],
        "a day code just past its end",
    )
    .await;
    // Two days on, today's record day holds nothing but the day before's does, which the lookup
    // reads next (REL-19): the code is still known to have expired.
    call(exec, d_dev, "clock_offset", json!({"offsetMs": 2 * DAY_MS})).await?;
    let expired_later = refused_join(
        exec,
        d_dev,
        &day,
        &space,
        &["code_expired"],
        "a day code two days past its end",
    )
    .await;
    // Three days on, neither record day the lookup reads was ever published: not found.
    call(exec, d_dev, "clock_offset", json!({"offsetMs": 3 * DAY_MS})).await?;
    let gone = refused_join(
        exec,
        d_dev,
        &day,
        &space,
        &["code_not_found"],
        "a day code three days past its end",
    )
    .await;
    call(exec, d_dev, "clock_offset", json!({"offsetMs": 0})).await?;
    expired?;
    expired_later?;
    gone?;

    // B joins by it today.
    join(exec, &b.devices[0], &day, &space).await?;
    wait_member(exec, &b.devices[0], &space).await?;
    member_on(exec, owner, &space, &bid).await?;

    // Rotations: each new code ends as its lifetime says, the one before stops working.
    let mut current = day;
    for (name, days) in [("week", Some(7)), ("month", Some(30)), ("never", None)] {
        let at = crate::now_ms();
        let rotated = call(
            exec,
            owner,
            "rotate_space_code",
            json!({"code": code, "shortLifetime": name}),
        )
        .await?;
        let next = short_code(&rotated)?;
        lifetime(&rotated, name, days, at)?;
        if next == current {
            return Err(format!("rotating to {name} kept the code {next}"));
        }
        refused_join(
            exec,
            d_dev,
            &current,
            &space,
            &["code_not_found", "code_expired"],
            &format!("the code rotated away for {name}"),
        )
        .await?;
        current = next;
    }

    // C joins by the shared link.
    call(
        exec,
        &c.devices[0],
        "join_space_by_link",
        json!({
            "link": format!("{SPACE_LINK_PREFIX}{current}"),
            "expectedSpaceId": space,
            "spaceId": space,
            "joinHistory": "all",
        }),
    )
    .await?;
    wait_member(exec, &c.devices[0], &space).await?;
    member_on(exec, owner, &space, &cid).await?;

    let listed = call(exec, owner, "space_short_codes", json!({"spaceId": space})).await?;
    if !listed["codes"]
        .as_array()
        .is_some_and(|codes| codes.iter().any(|row| row["shortCode"] == current))
    {
        return Err(format!(
            "A does not list the current code {current}: {listed}"
        ));
    }

    // Revoked.
    let revoked = call(exec, owner, "revoke_space_code", json!({"code": code})).await?;
    if revoked["revoked"] != true {
        return Err(format!("the revoke answered {revoked}"));
    }
    // The revoke cancels the link at once; the code's own record retires on the
    // republisher's next pass (`ShortCodes::revoke_space_code`), so a lookup in
    // between still finds it and the join is refused by the revoked link.
    refused_join(
        exec,
        d_dev,
        &current,
        &space,
        &[
            "code_not_found",
            "short_code_failed",
            "join_link_unavailable",
        ],
        "a revoked code",
    )
    .await?;
    let listed = call(exec, owner, "space_short_codes", json!({"spaceId": space})).await?;
    if listed["codes"]
        .as_array()
        .is_some_and(|codes| codes.iter().any(|row| row["code"] == code.as_str()))
    {
        return Err(format!("A still lists the revoked code: {listed}"));
    }
    exec.log
        .write(&json!({"event":"coverage_79","spaceId":space}));
    Ok(())
}
