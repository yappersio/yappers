//! Coverage 49, `soundboard` (2026-11-18 design, 7.4): accounts A (the Space
//! owner), B and C in one Space's voice channel, and eight more listeners for
//! the forwarder repeat.
//!
//! - **Pack.** B, a member without `manage_sounds`, is refused adding a sound
//!   (`sound_permission_denied`); A adds a generated tone and renames it, and
//!   B and C list it and fetch its clip.
//! - **Play.** A plays it; B and C each hear it within [`HEAR_WITHIN`].
//! - **Mute.** B mutes the soundboard; A plays again; C hears it, B drops it
//!   as muted and hears nothing more.
//! - **Burst.** With A's plays back, A sends five plays at once: at least two
//!   are refused `soundboard_rate_limited` here, A's counters show them, and
//!   C hears at most three of them.
//! - **No microphone leak.** A, no synthetic speaker, plays twice: B hears
//!   both, and A's capture chain counts no speech frame more
//!   (`voiceActivity`), so no clip went into A's outgoing voice.
//! - **Missing clip.** A adds a second sound nobody fetches; its first play
//!   is dropped as missing by B and C, their devices fetch the clip on their
//!   own, and the next play is heard.
//! - **Forwarder repeat.** The eight listeners join, the call switches to
//!   forwarders, and A's play reaches B and C exactly once.
//! - **Removal.** A removes the sound and B no longer lists it.
//!
//! The default pack ships no clips yet, so the probe plays a Space sound.
//! Every bot appends its plays and counters to `soundboard.jsonl` beside
//! `voice.jsonl` for the report.

use super::{call, poll};
use crate::orch::{exec::Exec, ledger, plan::PlanAccount};
use serde_json::{Value, json};
use std::time::Duration;

/// How soon a listener hears a play, command round trips included.
const HEAR_WITHIN: Duration = Duration::from_millis(1_500);
/// How long A waits for a spent play to come back (one play every 2 s).
const REFILL: Duration = Duration::from_millis(2_100);
/// How long A waits for all three plays to come back.
const FULL_REFILL: Duration = Duration::from_millis(6_300);
/// Plays in the burst; the bucket holds three.
const BURST: usize = 5;
/// How long the call may take to switch to forwarders, and a forwarded play
/// to arrive.
const FORWARDERS_WITHIN: Duration = Duration::from_secs(60);

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, c, listeners) = accounts(exec)?;
    let (a_dev, b_dev, c_dev) = (&a.devices[0], &b.devices[0], &c.devices[0]);
    let cast = [a_dev.as_str(), b_dev.as_str(), c_dev.as_str()];
    let mut members = vec![&b, &c];
    members.extend(listeners.iter());
    let (space, voice) = voice_space(exec, &a, &members).await?;

    // Pack: a member may not add; the owner adds and renames, the members list and fetch.
    match call(
        exec,
        b_dev,
        "sound_add",
        json!({"spaceId":space,"name":"Refused","durationMs":500}),
    )
    .await
    {
        Err(code) if code == "sound_permission_denied" => {}
        other => return Err(format!("a member's sound_add was not refused: {other:?}")),
    }
    let added = call(
        exec,
        a_dev,
        "sound_add",
        json!({"spaceId":space,"name":"Tone","durationMs":800}),
    )
    .await?;
    let sound_id = added["soundId"]
        .as_str()
        .ok_or("sound_add answered no sound id")?
        .to_owned();
    call(
        exec,
        a_dev,
        "sound_update",
        json!({"spaceId":space,"soundId":sound_id,"name":"Beep"}),
    )
    .await?;
    for device in [b_dev, c_dev] {
        let id = sound_id.clone();
        poll(
            exec,
            device,
            "space_sounds",
            json!({"spaceId":space}),
            move |v| listed(v, &id).is_some_and(|sound| sound["name"] == "Beep"),
        )
        .await?;
        let fetch = json!({"spaceId":space,"soundId":sound_id});
        poll(exec, device, "sound_fetch", fetch, |_| true).await?;
        let id = sound_id.clone();
        poll(
            exec,
            device,
            "space_sounds",
            json!({"spaceId":space}),
            move |v| listed(v, &id).is_some_and(|sound| sound["available"] == true),
        )
        .await?;
    }

    for device in [a_dev, b_dev, c_dev] {
        call(
            exec,
            device,
            "voice_join",
            json!({"spaceId":space,"channelId":voice}),
        )
        .await?;
    }
    poll(
        exec,
        a_dev,
        "voice_participants",
        json!({"spaceId":space,"channelId":voice}),
        |v| {
            let participants = v["participants"].as_array().map_or(&[][..], Vec::as_slice);
            participants.len() == 3
                && participants
                    .iter()
                    .all(|p| p["isLocal"] == true || p["link"]["state"] == "connected")
        },
    )
    .await?;

    let play = json!({
        "spaceId": space,
        "channelId": voice,
        "sound": {"kind":"space","spaceId":space,"soundId":sound_id},
    });

    // Play: both listeners hear it.
    play_until_linked(exec, a_dev, &play).await?;
    for device in [b_dev, c_dev] {
        heard_within(exec, device, |counters| {
            counters["heard"].as_u64() >= Some(1)
        })
        .await?;
    }

    // Mute: B drops the next play, C hears it.
    call(exec, b_dev, "soundboard_mute", json!({"on":true})).await?;
    tokio::time::sleep(REFILL).await;
    call(exec, a_dev, "soundboard_play", play.clone()).await?;
    heard_within(exec, c_dev, |counters| {
        counters["heard"].as_u64() >= Some(2)
    })
    .await?;
    heard_within(exec, b_dev, |counters| {
        counters["droppedMuted"].as_u64() >= Some(1)
    })
    .await?;
    let muted = counters(exec, b_dev).await?;
    if muted["heard"].as_u64() != Some(1) {
        return Err(format!("B heard a play while muted: {muted}"));
    }
    call(exec, b_dev, "soundboard_mute", json!({"on":false})).await?;

    // Burst: five plays at once, at most three go out.
    tokio::time::sleep(FULL_REFILL).await;
    let before = counters(exec, c_dev).await?["heard"].as_u64().unwrap_or(0);
    let mut refused = 0;
    for _ in 0..BURST {
        match call(exec, a_dev, "soundboard_play", play.clone()).await {
            Ok(_) => {}
            Err(code) if code == "soundboard_rate_limited" => refused += 1,
            Err(code) => return Err(format!("a burst play failed: {code}")),
        }
    }
    if refused < 2 {
        return Err(format!(
            "only {refused} of {BURST} burst plays were rate limited"
        ));
    }
    let sender = counters(exec, a_dev).await?;
    if sender["rateLimited"].as_u64() < Some(2) {
        return Err(format!(
            "A's counters miss the rate-limited plays: {sender}"
        ));
    }
    tokio::time::sleep(HEAR_WITHIN).await;
    let heard = counters(exec, c_dev).await?["heard"].as_u64().unwrap_or(0);
    if heard.saturating_sub(before) > 3 {
        return Err(format!(
            "C heard {} burst plays, over the bucket's three",
            heard - before
        ));
    }

    no_microphone_leak(exec, a_dev, b_dev, &play).await?;
    missing_clip_is_fetched(exec, [a_dev, b_dev, c_dev], &space, &voice).await?;
    forwarded_once(
        exec,
        [a_dev, b_dev, c_dev],
        &listeners,
        &space,
        &voice,
        &play,
    )
    .await?;

    // Removal: the sound leaves every pack.
    call(
        exec,
        a_dev,
        "sound_remove",
        json!({"spaceId":space,"soundId":sound_id}),
    )
    .await?;
    poll(
        exec,
        b_dev,
        "space_sounds",
        json!({"spaceId":space}),
        move |v| listed(v, &sound_id).is_none(),
    )
    .await?;
    let everyone = cast.into_iter().chain(
        listeners
            .iter()
            .map(|listener| listener.devices[0].as_str()),
    );
    for device in everyone {
        call(exec, device, "voice_leave", json!({})).await?;
    }
    Ok(())
}

/// A plays twice as no synthetic speaker: B hears both, and A's capture
/// chain counts no speech frame more, so neither clip entered A's outgoing
/// voice.
async fn no_microphone_leak(
    exec: &Exec,
    a_dev: &str,
    b_dev: &str,
    play: &Value,
) -> Result<(), String> {
    call(exec, a_dev, "voice_speaker", json!({"on":false})).await?;
    tokio::time::sleep(FULL_REFILL).await;
    let speech = counters(exec, a_dev).await?["voiceActivity"].as_u64();
    let heard = counters(exec, b_dev).await?["heard"].as_u64().unwrap_or(0);
    for _ in 0..2 {
        call(exec, a_dev, "soundboard_play", play.clone()).await?;
        tokio::time::sleep(REFILL).await;
    }
    heard_within(exec, b_dev, |counters| {
        counters["heard"].as_u64() >= Some(heard + 2)
    })
    .await?;
    let after = counters(exec, a_dev).await?["voiceActivity"].as_u64();
    if speech.is_none() || after != speech {
        return Err(format!(
            "A's capture chain counted speech while it only played sounds: {speech:?} -> {after:?}"
        ));
    }
    Ok(())
}

/// A adds a sound nobody else fetched: its first play is dropped as missing
/// by B and C, their devices fetch the clip on their own, and the next play
/// is heard.
async fn missing_clip_is_fetched(
    exec: &Exec,
    [a_dev, b_dev, c_dev]: [&str; 3],
    space: &str,
    voice: &str,
) -> Result<(), String> {
    let added = call(
        exec,
        a_dev,
        "sound_add",
        json!({"spaceId":space,"name":"Late","durationMs":600}),
    )
    .await?;
    let sound_id = added["soundId"]
        .as_str()
        .ok_or("sound_add answered no sound id")?
        .to_owned();
    for device in [b_dev, c_dev] {
        let id = sound_id.clone();
        poll(
            exec,
            device,
            "space_sounds",
            json!({"spaceId":space}),
            move |v| listed(v, &id).is_some(),
        )
        .await?;
    }
    let play = json!({
        "spaceId": space,
        "channelId": voice,
        "sound": {"kind":"space","spaceId":space,"soundId":sound_id},
    });
    tokio::time::sleep(FULL_REFILL).await;
    let missing = [
        counters(exec, b_dev).await?["droppedMissing"]
            .as_u64()
            .unwrap_or(0),
        counters(exec, c_dev).await?["droppedMissing"]
            .as_u64()
            .unwrap_or(0),
    ];
    call(exec, a_dev, "soundboard_play", play.clone()).await?;
    for (device, before) in [b_dev, c_dev].into_iter().zip(missing) {
        heard_within(exec, device, |counters| {
            counters["droppedMissing"].as_u64() > Some(before)
        })
        .await?;
        let id = sound_id.clone();
        poll(
            exec,
            device,
            "space_sounds",
            json!({"spaceId":space}),
            move |v| listed(v, &id).is_some_and(|sound| sound["available"] == true),
        )
        .await?;
    }
    let heard = counters(exec, b_dev).await?["heard"].as_u64().unwrap_or(0);
    tokio::time::sleep(REFILL).await;
    call(exec, a_dev, "soundboard_play", play).await?;
    heard_within(exec, b_dev, |counters| {
        counters["heard"].as_u64() > Some(heard)
    })
    .await
}

/// The eight listeners join and tip the call onto forwarders; A's next play
/// then reaches B and C through them exactly once.
async fn forwarded_once(
    exec: &Exec,
    [a_dev, b_dev, c_dev]: [&str; 3],
    listeners: &[PlanAccount],
    space: &str,
    voice: &str,
    play: &Value,
) -> Result<(), String> {
    for listener in listeners {
        call(
            exec,
            &listener.devices[0],
            "voice_join",
            json!({"spaceId":space,"channelId":voice}),
        )
        .await?;
    }
    let deadline = tokio::time::Instant::now() + FORWARDERS_WITHIN;
    loop {
        let state = call(exec, a_dev, "voice_state", json!({})).await?;
        if state["call"]["forwarded"] == true {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("the call never switched to forwarders: {state}"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::time::sleep(FULL_REFILL).await;
    let before = [
        counters(exec, b_dev).await?["heard"].as_u64().unwrap_or(0),
        counters(exec, c_dev).await?["heard"].as_u64().unwrap_or(0),
    ];
    call(exec, a_dev, "soundboard_play", play.clone()).await?;
    for (device, before) in [b_dev, c_dev].into_iter().zip(before) {
        let deadline = tokio::time::Instant::now() + FORWARDERS_WITHIN;
        loop {
            let heard = counters(exec, device).await?["heard"].as_u64().unwrap_or(0);
            if heard > before {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("{device} never heard the forwarded play"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // A duplicate by mesh and by forwarder still plays once.
        tokio::time::sleep(HEAR_WITHIN).await;
        let heard = counters(exec, device).await?["heard"].as_u64().unwrap_or(0);
        if heard != before + 1 {
            return Err(format!(
                "{device} heard the forwarded play {} times",
                heard - before
            ));
        }
    }
    Ok(())
}

/// The fixture's accounts: A, B, C and the forwarder repeat's listeners.
type Cast = (PlanAccount, PlanAccount, PlanAccount, Vec<PlanAccount>);

fn accounts(exec: &Exec) -> Result<Cast, String> {
    match exec.plan.accounts.as_slice() {
        [a, b, c, listeners @ ..] if listeners.len() == 8 => {
            Ok((a.clone(), b.clone(), c.clone(), listeners.to_vec()))
        }
        _ => Err("the soundboard probe needs eleven accounts".into()),
    }
}

/// A Space `owner` creates with its default voice channel, every one of
/// `members` invited and joined; answers the Space and voice channel ids.
pub(super) async fn voice_space(
    exec: &Exec,
    owner: &PlanAccount,
    members: &[&PlanAccount],
) -> Result<(String, String), String> {
    let created = call(
        exec,
        &owner.devices[0],
        "create_space",
        json!({"name":"soundboard"}),
    )
    .await?;
    let space = created["spaceId"]
        .as_str()
        .ok_or("create_space answered no Space")?
        .to_owned();
    let voice = created["voiceChannels"][0]["channelId"]
        .as_str()
        .ok_or("the Space has no voice channel")?
        .to_owned();
    for member in members {
        let member_id = ledger::lock(&exec.ledger)
            .account_id(&member.id)
            .ok_or("member account id missing")?;
        let invite = call(
            exec,
            &owner.devices[0],
            "invite_link",
            json!({"spaceId":space,"targetAccountId":member_id}),
        )
        .await?;
        call(
            exec,
            &member.devices[0],
            "redeem_invite",
            json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"}),
        )
        .await?;
        super::spaces::joined_membership(exec, owner, member, &member_id, &json!(space)).await?;
    }
    Ok((space, voice))
}

/// The sound `sound_id` in a `space_sounds` answer.
fn listed<'a>(value: &'a Value, sound_id: &str) -> Option<&'a Value> {
    value["sounds"]
        .as_array()?
        .iter()
        .find(|sound| sound["soundId"] == sound_id)
}

/// A's first play, sent again while the call still answers
/// `soundboard_unavailable` (nobody linked yet, which plays here only).
async fn play_until_linked(exec: &Exec, device: &str, play: &Value) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        match call(exec, device, "soundboard_play", play.clone()).await {
            Ok(_) => return Ok(()),
            Err(code) if code == "soundboard_unavailable" => {
                if tokio::time::Instant::now() >= deadline {
                    return Err("the first play never reached the call".into());
                }
                // One spent play comes back before the next try.
                tokio::time::sleep(REFILL).await;
            }
            Err(code) => return Err(format!("the first play failed: {code}")),
        }
    }
}

/// `device`'s call counters.
async fn counters(exec: &Exec, device: &str) -> Result<Value, String> {
    let state = call(exec, device, "soundboard_state", json!({})).await?;
    if state["counters"].is_null() {
        return Err(format!("{device} is in no call"));
    }
    Ok(state["counters"].clone())
}

/// Waits up to [`HEAR_WITHIN`] for `device`'s counters to match.
async fn heard_within(
    exec: &Exec,
    device: &str,
    matches: impl Fn(&Value) -> bool,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + HEAR_WITHIN;
    loop {
        let counters = counters(exec, device).await?;
        if matches(&counters) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{device} did not hear in time: {counters}"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
