//! Coverage 90, `voice-reports` (2026-12-04, `docs/audio/ses-motoru-onemli.md`): every voice
//! link ends with its `media: link report` (`LiveAudioSessionReport`), so a broken call can be
//! told network from code. A and B talk in a Space voice channel (the synthetic audio backend
//! speaks for both), then leave.
//!
//! - **Produced.** Each bot's log holds a link report for the call with the path, round trip,
//!   jitter, loss, late frames, NetEQ's delay target, PLC/expand and FEC counters and the
//!   encoder's final and lowest bitrate, and the link carried frames both ways.
//! - **No drop on jitter.** Where the peer lost none of a sender's frames and the sender's
//!   queue never dropped any, the sender's lowest bitrate never went under its start
//!   (`hub_audio::INITIAL_BITRATE_BPS`): bitrate falls on loss and send pressure only, never
//!   on jitter.
//!
//! Not asserted, with the reason recorded in the run log: the `AudioPipelineReport` is written
//! by the desktop audio device worker, which a swarm bot (synthetic backend) does not run, and
//! the link report carries no RED state field. Video reports: swarm bots cannot share a screen
//! or camera (no capture backend), so none is asked for.

use super::{call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Map, Value, json};
use std::time::Duration;

/// `hub_audio::INITIAL_BITRATE_BPS`: where a Space link's encoder starts.
const START_BITRATE_BPS: u64 = 32_000;
/// How long the two talk.
const TALK: Duration = Duration::from_secs(15);
/// The fields a link report must carry.
const FIELDS: [&str; 16] = [
    "path",
    "final_rtt_ms",
    "max_jitter_ms",
    "lost_frames",
    "late_frames",
    "received_frames",
    "sent_frames",
    "max_target_ms",
    "plc_frames",
    "stretched_frames",
    "fec_frames",
    "concealed_ms",
    "bitrate_bps",
    "min_bitrate_bps",
    "fec",
    "send_pressure_drops",
];

/// The `key=value` fields of one tracing line (values may be quoted or `Debug`-printed).
fn fields(line: &str) -> Map<String, Value> {
    let mut map = Map::new();
    for token in line.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        let value = value.trim_matches('"');
        let parsed = value
            .parse::<u64>()
            .map(Value::from)
            .or_else(|_| value.parse::<bool>().map(Value::from))
            .unwrap_or_else(|_| Value::from(value));
        map.insert(key.to_owned(), parsed);
    }
    map
}

/// The link reports `device`'s log holds after byte `from`.
fn reports(exec: &Exec, device: &str, from: u64) -> Result<Vec<Map<String, Value>>, String> {
    let slot = exec.fleet.slot(device).ok_or("missing slot")?;
    let text = std::fs::read(&slot.log).map_err(|error| format!("{device} log: {error}"))?;
    let start = usize::try_from(from).unwrap_or(usize::MAX).min(text.len());
    Ok(String::from_utf8_lossy(&text[start..])
        .lines()
        .filter(|line| line.contains("media: link report"))
        .map(fields)
        .collect())
}

fn log_len(exec: &Exec, device: &str) -> Result<u64, String> {
    let slot = exec.fleet.slot(device).ok_or("missing slot")?;
    Ok(std::fs::metadata(&slot.log).map_or(0, |meta| meta.len()))
}

fn number(report: &Map<String, Value>, key: &str) -> u64 {
    report.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let devices = [&a.devices[0], &b.devices[0]];
    let created = call(
        exec,
        devices[0],
        "create_space",
        json!({"name": "voice reports"}),
    )
    .await?;
    let space = created["spaceId"].clone();
    let voice = created["voiceChannels"][0]["channelId"].clone();
    let invite = call(
        exec,
        devices[0],
        "invite_link",
        json!({"spaceId": space, "targetAccountId": bid}),
    )
    .await?;
    call(
        exec,
        devices[1],
        "redeem_invite",
        json!({"linkText": invite["linkText"], "spaceId": space, "joinHistory": "all"}),
    )
    .await?;
    super::spaces::joined_membership(exec, &a, &b, &bid, &space).await?;

    let marks = [log_len(exec, devices[0])?, log_len(exec, devices[1])?];
    for device in devices {
        call(exec, device, "voice_speaker", json!({"on": true})).await?;
        call(
            exec,
            device,
            "voice_join",
            json!({"spaceId": space, "channelId": voice}),
        )
        .await?;
    }
    poll(
        exec,
        devices[0],
        "voice_participants",
        json!({"spaceId": space, "channelId": voice}),
        |v| {
            let participants = v["participants"].as_array().map_or(&[][..], Vec::as_slice);
            participants.len() == 2
                && participants
                    .iter()
                    .all(|p| p["isLocal"] == true || p["link"]["state"] == "connected")
        },
    )
    .await?;
    tokio::time::sleep(TALK).await;
    for device in devices {
        call(exec, device, "voice_leave", json!({})).await?;
    }

    // The reports are written as the links end; give the log a moment to flush.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let found = loop {
        let found = [
            reports(exec, devices[0], marks[0])?,
            reports(exec, devices[1], marks[1])?,
        ];
        if found.iter().all(|reports| !reports.is_empty()) {
            break found;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "no link report after the call: A {} B {}",
                found[0].len(),
                found[1].len()
            ));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    for (index, reports) in found.iter().enumerate() {
        let report = reports.last().ok_or("no report")?;
        let missing: Vec<_> = FIELDS
            .iter()
            .filter(|field| !report.contains_key(**field))
            .collect();
        if !missing.is_empty() {
            return Err(format!("a link report lacks {missing:?}: {report:?}"));
        }
        if number(report, "received_frames") == 0 || number(report, "sent_frames") == 0 {
            return Err(format!("{} carried no audio: {report:?}", devices[index]));
        }
        // The peer's loss of this sender's frames is in the peer's report.
        let peer = found[1 - index].last().ok_or("no peer report")?;
        if number(peer, "lost_frames") == 0
            && number(report, "send_pressure_drops") == 0
            && number(report, "min_bitrate_bps") < START_BITRATE_BPS
        {
            return Err(format!(
                "{} lowered its bitrate with no loss and no send pressure (jitter {} ms): \
                 {report:?}",
                devices[index],
                number(peer, "max_jitter_ms")
            ));
        }
    }
    exec.log.write(&json!({
        "event":"coverage_90",
        "reports":[found[0].last(), found[1].last()],
        "notAsserted":[
            "AudioPipelineReport: written by the desktop audio device worker, not the synthetic backend",
            "RED state: the link report has no RED field",
            "video reports: swarm bots have no capture backend",
        ],
    }));
    Ok(())
}
