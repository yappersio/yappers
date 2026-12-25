//! The speed probe's fetcher command: one Space or DM attachment fetch with
//! the app's own viewer path, sampled for first byte and in-flight window.
//!
//! `speed_fetch` answers what the orchestrator's `speed` role records: the
//! wall time to the app's verified completion, the transfer's own counters
//! (`AttachmentTransferStats`: ranges, holders, transport, RTT, retries,
//! stalls), the first verified byte's time, and the swarm's in-flight GET and
//! byte window over time (`hub_app::swarm_hooks`). It then exports and hashes
//! the saved file, so the run proves the bytes, not just the app's word.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use hub_desktop_lib::swarm_hooks::{
    self, ReceivedAttachmentExpectedMetadata, ReceivedAttachmentFetchPurpose,
};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult, view};
use crate::{files, now_ms};

/// The probe's progress poll: fine enough for a LAN first byte, cheap enough
/// to leave the download alone.
const PROGRESS_POLL: Duration = Duration::from_millis(10);
/// How many progress samples the command keeps; it reports the first and the
/// peak, not the whole curve.
const MAX_PROGRESS_SAMPLES: usize = 64;
/// One progress entry this often, at most.
const SAMPLE_EVERY: Duration = Duration::from_millis(100);

struct Progress {
    started: Instant,
    first_byte: Option<u64>,
    peak: u64,
    samples: Vec<Value>,
    last_sample: Option<Instant>,
}

impl Progress {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            first_byte: None,
            peak: 0,
            samples: Vec::new(),
            last_sample: None,
        }
    }

    fn observe(&mut self, received: u64) {
        if received == 0 {
            return;
        }
        let elapsed = millis(self.started.elapsed());
        if self.first_byte.is_none() {
            self.first_byte = Some(elapsed);
        }
        self.peak = self.peak.max(received);
        if self.samples.len() < MAX_PROGRESS_SAMPLES
            && self
                .last_sample
                .is_none_or(|last| last.elapsed() >= SAMPLE_EVERY)
        {
            self.last_sample = Some(Instant::now());
            self.samples.push(json!({
                "ms": elapsed,
                "bytes": received,
            }));
        }
    }
}

/// What one `speed_fetch` downloads, resolved before its clock starts.
enum Prepared {
    Space {
        space: String,
        channel: String,
        operation: String,
        origin: String,
        metadata: ReceivedAttachmentExpectedMetadata,
    },
    Dm {
        peer: String,
        delivery: String,
        content: String,
        metadata: ReceivedAttachmentExpectedMetadata,
    },
}

impl Prepared {
    /// The id `attachment_download_progress` reports for this download.
    fn download_id(&self) -> &str {
        match self {
            Self::Space { origin, .. } => origin,
            Self::Dm { content, .. } => content,
        }
    }
}

fn is_our_progress(
    entry: &hub_desktop_lib::swarm_hooks::DownloadProgress,
    kind: &str,
    prepared: &Prepared,
) -> bool {
    entry.kind == kind && entry.id == prepared.download_id()
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The commands this module owns; `None` for any other.
pub async fn dispatch(bot: &std::sync::Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    match cmd {
        "speed_fetch" => Some(fetch(bot, args).await),
        _ => None,
    }
}

async fn fetch(bot: &std::sync::Arc<Bot>, args: &Value) -> CmdResult {
    let kind = string(args, "kind")?;
    let nonce = string(args, "nonce")?;
    let file_name = string(args, "fileName")?;
    let timeout = Duration::from_millis(
        args.get("timeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(600_000),
    );
    let expected_sha = string(args, "expectedSha256")?;
    let prepared = prepare(bot, args, &kind, &nonce, &file_name).await?;

    swarm_hooks::start_swarm_trace();
    swarm_hooks::reset_dm_transfer_path();
    let transfer_count = bot.state.attachment_transfer_stats().len();
    let started_ms = now_ms();
    let mut progress = Progress::new();
    let mut tick = tokio::time::interval(PROGRESS_POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    let invoke = async {
        match &prepared {
            Prepared::Space {
                space,
                channel,
                operation,
                origin,
                metadata,
            } => {
                let response = bot
                    .state
                    .scoped_fetch_attachment(
                        space.clone(),
                        channel.clone(),
                        operation.clone(),
                        origin.clone(),
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata.clone(),
                    )
                    .await?;
                if response.waits_for_holder() {
                    return Err(CmdError::new(
                        "waits_for_holder",
                        "the Space file has no holder yet",
                    ));
                }
                Ok(())
            }
            Prepared::Dm {
                peer,
                delivery,
                content,
                metadata,
            } => {
                let response = bot
                    .state
                    .dm_fetch_attachment(
                        peer.clone(),
                        delivery.clone(),
                        content.clone(),
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata.clone(),
                    )
                    .await?;
                if response.waits_for_holder() {
                    return Err(CmdError::new(
                        "waits_for_holder",
                        "the DM file has no holder yet",
                    ));
                }
                Ok(())
            }
        }
    };
    tokio::pin!(invoke);

    let outcome = loop {
        tokio::select! {
            result = &mut invoke => break result,
            _ = tick.tick() => {
                let running = swarm_hooks::attachment_download_progress(&bot.state).await;
                if let Some(entry) = running
                    .iter()
                    .find(|entry| is_our_progress(entry, &kind, &prepared))
                {
                    progress.observe(entry.received_bytes);
                }
            }
            () = &mut deadline => {
                return Err(CmdError::new(
                    "speed_timeout",
                    format!("no verified file within {} ms", timeout.as_millis()),
                ));
            }
        }
    };
    let fetch_ms = millis(progress.started.elapsed());
    outcome?;
    if kind == "dm" && swarm_hooks::dm_transfer_path().is_none() {
        return Err(CmdError::new(
            "no_transfer_path",
            "the DM file was already held; no network transfer ran",
        ));
    }

    let transfers = bot.state.attachment_transfer_stats();
    let transfer = (transfers.len() > transfer_count)
        .then(|| transfers.last().copied())
        .flatten();
    let trace = swarm_hooks::swarm_trace();
    let dm_path = swarm_hooks::dm_transfer_path();

    let export_started = Instant::now();
    let (sha256, size) = export_and_hash(bot, &prepared, args).await?;
    let export_ms = millis(export_started.elapsed());
    let verified = expected_sha == sha256;

    Ok(json!({
        "ok": true,
        "kind": kind,
        "startedMs": started_ms,
        "fetchMs": fetch_ms,
        "exportMs": export_ms,
        "endToEndMs": now_ms().saturating_sub(started_ms),
        "ttfbMs": progress.first_byte,
        "bytes": size,
        "sha256": sha256,
        "expectedSha256": expected_sha,
        "verified": verified,
        "progress": {
            "peakBytes": progress.peak,
            "samples": progress.samples,
        },
        "transfer": transfer.map(|transfer| json!({
            "bytes": transfer.bytes,
            "elapsedMs": transfer.elapsed_ms,
            "ranges": transfer.ranges,
            "holders": transfer.holders,
            "transport": transport_name(transfer.transport),
            "rttMs": transfer.rtt_ms,
            "meanRangeMs": transfer.mean_range_ms,
            "retries": transfer.retries,
            "stalls": transfer.stalls,
            "complete": transfer.complete,
        })),
        "dmPath": dm_path.map(|path| json!({
            "direct": path.direct,
            "relayed": path.relayed,
            "rttMs": path.rtt_ms,
        })),
        "trace": trace,
    }))
}

fn transport_name(transport: hub_app::AttachmentTransferTransport) -> &'static str {
    match transport {
        hub_app::AttachmentTransferTransport::Direct => "direct",
        hub_app::AttachmentTransferTransport::Relay => "relay",
        hub_app::AttachmentTransferTransport::Mixed => "mixed",
        hub_app::AttachmentTransferTransport::Unknown => "unknown",
    }
}

async fn prepare(
    bot: &Bot,
    args: &Value,
    kind: &str,
    nonce: &str,
    file_name: &str,
) -> Result<Prepared, CmdError> {
    match kind {
        "space" => {
            let space = string(args, "spaceId")?;
            let channel = string(args, "channelId")?;
            let message = view::find_space_message(bot, &space, &channel, nonce).await?;
            let operation = view::str_field(&message, "createOperationId")
                .unwrap_or_default()
                .to_owned();
            let attachment = attachment_of(&message["content"]["attachments"], file_name)?;
            let origin = view::str_field(&attachment, "originOperationId")
                .unwrap_or_default()
                .to_owned();
            Ok(Prepared::Space {
                space,
                channel,
                operation,
                origin,
                metadata: expected_metadata(&attachment)?,
            })
        }
        "dm" => {
            let peer = string(args, "peer")?;
            let message = view::find_dm(bot, &peer, nonce).await?;
            let delivery = view::str_field(&message, "deliveryId")
                .unwrap_or_default()
                .to_owned();
            let attachment = attachment_of(&message["attachments"], file_name)?;
            let content = view::str_field(&attachment, "contentId")
                .unwrap_or_default()
                .to_owned();
            Ok(Prepared::Dm {
                peer,
                delivery,
                content,
                metadata: expected_metadata(&attachment)?,
            })
        }
        other => Err(CmdError::bad_args(format!("unknown kind {other}"))),
    }
}

fn attachment_of(attachments: &Value, file_name: &str) -> Result<Value, CmdError> {
    attachments
        .as_array()
        .into_iter()
        .flatten()
        .find(|attachment| view::str_field(attachment, "fileName") == Some(file_name))
        .cloned()
        .ok_or_else(|| CmdError::new("attachment_not_listed", file_name.to_owned()))
}

fn expected_metadata(attachment: &Value) -> Result<ReceivedAttachmentExpectedMetadata, CmdError> {
    serde_json::from_value(json!({
        "fileName": attachment["fileName"],
        "mediaType": attachment["mediaType"],
        "plaintextBytes": attachment["plaintextBytes"],
    }))
    .map_err(|error| CmdError::new("attachment_metadata", error.to_string()))
}

async fn export_and_hash(
    bot: &Bot,
    prepared: &Prepared,
    args: &Value,
) -> Result<(String, u64), CmdError> {
    let folder = bot.work_dir.join("speed-export").join(format!(
        "{}-{}",
        now_ms(),
        crate::prng::fnv1a(args.to_string().as_bytes())
    ));
    std::fs::create_dir_all(&folder)
        .map_err(|error| CmdError::new("work_dir", error.to_string()))?;
    let destination = match prepared {
        Prepared::Space {
            space,
            channel,
            operation,
            origin,
            ..
        } => {
            let exported = swarm_hooks::export_scoped_attachment(
                &bot.state,
                space.clone(),
                channel.clone(),
                operation.clone(),
                origin.clone(),
                &folder,
            )
            .await?;
            destination_of(&exported)?
        }
        Prepared::Dm {
            peer,
            delivery,
            content,
            ..
        } => {
            let exported = swarm_hooks::export_dm_attachment(
                &bot.state,
                peer.clone(),
                delivery.clone(),
                content.clone(),
                &folder,
            )
            .await?;
            destination_of(&exported)?
        }
    };
    let (sha256, size) = hash_file(PathBuf::from(destination)).await?;
    let _ = std::fs::remove_dir_all(&folder);
    Ok((sha256, size))
}

async fn hash_file(path: PathBuf) -> Result<(String, u64), CmdError> {
    tokio::task::spawn_blocking(move || files::sha256_file(&path))
        .await
        .map_err(|error| CmdError::new("hash", error.to_string()))?
        .map_err(|error| CmdError::new("hash", error.to_string()))
}

fn destination_of(value: &impl serde::Serialize) -> Result<String, CmdError> {
    let value = serde_json::to_value(value)
        .map_err(|error| CmdError::new("serialize", error.to_string()))?;
    value["destination"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| CmdError::new("export", "no destination in the export answer"))
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> ReceivedAttachmentExpectedMetadata {
        serde_json::from_value(serde_json::json!({
            "fileName": "file.bin",
            "mediaType": "application/octet-stream",
            "plaintextBytes": 4096,
        }))
        .unwrap()
    }

    fn progress(kind: &'static str, id: &str) -> hub_desktop_lib::swarm_hooks::DownloadProgress {
        hub_desktop_lib::swarm_hooks::DownloadProgress {
            kind: kind.to_owned(),
            id: id.to_owned(),
            received_bytes: 1,
            total_bytes: 2,
        }
    }

    #[test]
    fn progress_must_match_the_prepared_download_id() {
        let prepared = Prepared::Space {
            space: "space".to_owned(),
            channel: "channel".to_owned(),
            operation: "operation".to_owned(),
            origin: "aa".to_owned(),
            metadata: metadata(),
        };
        assert!(is_our_progress(
            &progress("space", "aa"),
            "space",
            &prepared
        ));
        assert!(!is_our_progress(
            &progress("space", "bb"),
            "space",
            &prepared
        ));
        assert!(!is_our_progress(&progress("dm", "aa"), "space", &prepared));
    }

    #[test]
    fn a_dm_prepared_download_uses_its_content_id() {
        let prepared = Prepared::Dm {
            peer: "peer".to_owned(),
            delivery: "delivery".to_owned(),
            content: "cc".to_owned(),
            metadata: metadata(),
        };
        assert!(is_our_progress(&progress("dm", "cc"), "dm", &prepared));
        assert!(!is_our_progress(&progress("dm", "dd"), "dm", &prepared));
    }
}
