//! `g4 probe` (the owner's privacy check, 2026-10-03): a fresh member joins
//! an existing Space by its join link or Space code and reports, every few
//! seconds, what this member's device lists and holds: each channel the
//! projection shows it (name, private, access), how many of each channel's
//! newest messages it can read, and how many scopes its store registered per
//! channel. A scope is registered only once an operation of it was admitted
//! here, so a scope of a channel the projection does not list means that
//! channel's operations reached this device. Read only: it posts nothing and
//! joins no voice channel. Run it beside a channel made private to someone
//! else, post there, and see whether anything of that channel arrives.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

use clap::Args;
use hub_app::{ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView};
use hub_core::{
    ids::{RoomChannelId, RoomId},
    room_scoped_control::RoomChannelType,
};
use serde::Serialize;
use tokio::{sync::watch, time::Instant};

use super::{
    G4Error, ms_since,
    node::G4Node,
    stopped,
    swarm::{Bot, BotHeader, RESULT_FILE, SwarmArgs, join_space, stop_on_ctrl_c, write_result},
};
use crate::commands::encode_id;

/// The newest messages a look reads per channel.
const PAGE: usize = 50;
/// The most message texts a look keeps per channel, each cut to
/// [`SAMPLE_CHARS`].
const SAMPLES: usize = 3;
const SAMPLE_CHARS: usize = 60;

#[derive(Debug, Args)]
pub struct ProbeArgs {
    #[command(flatten)]
    pub swarm: SwarmArgs,
    /// Seconds between two looks.
    #[arg(long, default_value_t = 5)]
    pub every: u64,
}

/// One probe's `result.json`.
#[derive(Debug, Serialize)]
struct ProbeResult {
    #[serde(flatten)]
    header: BotHeader,
    space_id: Option<String>,
    join_ms: Option<u64>,
    looks: Vec<Look>,
    error: Option<String>,
}

/// What the member's device lists and holds at one moment.
#[derive(Debug, Serialize)]
struct Look {
    at_ms: u64,
    channels: Vec<ChannelSeen>,
    /// Registered scopes that name no channel (the Space's own).
    space_scopes: usize,
    /// Registered scopes of channels the projection does not list, by
    /// channel id: operations of a channel this member is not shown.
    unlisted_channel_scopes: BTreeMap<String, usize>,
}

#[derive(Debug, Serialize)]
struct ChannelSeen {
    channel_id: String,
    name: String,
    private: bool,
    kind: String,
    access: String,
    known_scopes: usize,
    messages: MessageCounts,
    read_error: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct MessageCounts {
    readable: usize,
    key_pending: usize,
    content_pending: usize,
    deleted: usize,
    malformed: usize,
    /// Up to [`SAMPLES`] readable texts, each cut to [`SAMPLE_CHARS`].
    samples: Vec<String>,
}

pub async fn run_probe(args: ProbeArgs) -> Result<(), G4Error> {
    let mut bot = Bot::start(&args.swarm, "probe").await?;
    let stop = Arc::new(watch::Sender::new(false));
    let interrupter = stop_on_ctrl_c(&stop);
    let mut result = ProbeResult {
        header: bot.header.clone(),
        space_id: None,
        join_ms: None,
        looks: Vec::new(),
        error: None,
    };
    let probed = probe(&mut bot, &args, &stop, &mut result).await;
    interrupter.abort();
    let Bot { node, dir, .. } = bot;
    node.shutdown().await;
    result.error = probed.as_ref().err().map(ToString::to_string);
    write_result(&dir, &result)?;
    println!("g4: result in {}", dir.join(RESULT_FILE).display());
    probed
}

/// Joins the Space, then looks every `--every` seconds until `--duration`.
async fn probe(
    bot: &mut Bot,
    args: &ProbeArgs,
    stop: &watch::Sender<bool>,
    result: &mut ProbeResult,
) -> Result<(), G4Error> {
    let mut stopping = stop.subscribe();
    let (room_id, join_ms) = join_space(&mut bot.node, &args.swarm, &mut stopping).await?;
    result.space_id = Some(encode_id(room_id.as_bytes()));
    result.join_ms = Some(join_ms);
    let every = Duration::from_secs(args.every.clamp(1, 300));
    println!(
        "g4: joined; looking every {} s for {} s",
        every.as_secs(),
        args.swarm.duration
    );
    let started = Instant::now();
    let end = started + Duration::from_secs(args.swarm.duration);
    loop {
        let look = look(&bot.node, room_id, ms_since(started))?;
        print_look(&look);
        result.looks.push(look);
        let now = Instant::now();
        if now >= end {
            return Ok(());
        }
        tokio::select! {
            () = stopped(&mut stopping) => return Ok(()),
            () = tokio::time::sleep_until((now + every).min(end)) => {}
        }
    }
}

fn look(node: &G4Node, room_id: RoomId, at_ms: u64) -> Result<Look, G4Error> {
    let rooms = node.app.scoped_rooms();
    let listed = rooms.channels(room_id)?;
    let mut scopes: HashMap<Option<RoomChannelId>, usize> = HashMap::new();
    for scope in node.app.store().room_scoped_known_scopes(room_id)? {
        *scopes.entry(scope.channel_id).or_default() += 1;
    }
    let mut channels = Vec::with_capacity(listed.len());
    for channel in &listed {
        let known_scopes = scopes.remove(&Some(channel.channel_id)).unwrap_or(0);
        let page = ScopedMessagePageRequest {
            before: None,
            limit: PAGE,
        };
        let (messages, read_error) = if channel.channel_type == RoomChannelType::VOICE {
            (MessageCounts::default(), None)
        } else {
            match rooms.messages(&node.device, room_id, channel.channel_id, page) {
                Ok(page) => (count(&page.messages), None),
                Err(error) => (MessageCounts::default(), Some(error.to_string())),
            }
        };
        channels.push(ChannelSeen {
            channel_id: encode_id(channel.channel_id.as_bytes()),
            name: channel.name.as_str().to_owned(),
            private: channel.is_private,
            kind: format!("{:?}", channel.channel_type),
            access: format!("{:?}", channel.mode),
            known_scopes,
            messages,
            read_error,
        });
    }
    let space_scopes = scopes.remove(&None).unwrap_or(0);
    let unlisted_channel_scopes = scopes
        .into_iter()
        .filter_map(|(channel, count)| channel.map(|id| (encode_id(id.as_bytes()), count)))
        .collect();
    Ok(Look {
        at_ms,
        channels,
        space_scopes,
        unlisted_channel_scopes,
    })
}

fn count(messages: &[ScopedMessageView]) -> MessageCounts {
    let mut counts = MessageCounts::default();
    for message in messages {
        match &message.content {
            ScopedMessageContent::Available { text, .. } => {
                counts.readable += 1;
                if let Some(text) = text
                    && counts.samples.len() < SAMPLES
                {
                    counts
                        .samples
                        .push(text.chars().take(SAMPLE_CHARS).collect());
                }
            }
            ScopedMessageContent::KeyPending => counts.key_pending += 1,
            ScopedMessageContent::ContentPending => counts.content_pending += 1,
            ScopedMessageContent::Deleted => counts.deleted += 1,
            ScopedMessageContent::Malformed | ScopedMessageContent::NeedsNewerVersion => {
                counts.malformed += 1;
            }
        }
    }
    counts
}

fn print_look(look: &Look) {
    let channels = look
        .channels
        .iter()
        .map(|channel| {
            let read = match &channel.read_error {
                Some(error) => format!("read refused ({error})"),
                None => format!(
                    "{} readable, {} key-pending",
                    channel.messages.readable, channel.messages.key_pending
                ),
            };
            format!(
                "#{} [{}{}] {read}, {} scopes",
                channel.name,
                if channel.private { "private, " } else { "" },
                channel.access,
                channel.known_scopes
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let unlisted = if look.unlisted_channel_scopes.is_empty() {
        "none".to_owned()
    } else {
        look.unlisted_channel_scopes
            .iter()
            .map(|(id, count)| format!("{}..: {count}", &id[..12.min(id.len())]))
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!(
        "g4: look {} s: {channels}; unlisted channel scopes: {unlisted}",
        look.at_ms / 1_000
    );
}
