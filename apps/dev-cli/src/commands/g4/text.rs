//! The text measurement over the Space's text channel: the host sends a
//! numbered ping every two seconds and the joiner answers each with a pong;
//! the host times each round trip on its own clock. After the last ping the
//! host sends an end marker, the joiner acknowledges it once every ping has
//! arrived, and each side then counts every probe in its channel to check
//! that each arrived exactly once. Every wait here is bounded.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
    time::Duration,
};

use hub_app::{
    HubApp, MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedMessageContent, ScopedMessagePageRequest,
    StateInvalidation, StateInvalidationScope,
};
use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomMessageId};
use hub_crypto::DeviceKeyBundle;
use serde::Serialize;
use tokio::{
    sync::{broadcast, watch},
    time::{Instant, MissedTickBehavior, interval},
};

use super::{
    G4Error, current_time_ms, ms_since,
    probe::Probe,
    stats::{ExactlyOnce, TextSummary, TextTally},
    stopped,
};

const PING_INTERVAL: Duration = Duration::from_secs(2);
/// How often the channel is read without a change notice.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Every this many polls the whole channel is read: a message that
/// arrives late, after an outage, sorts among older ones, where the quick
/// read, which stops at the first page it has seen, does not look.
const FULL_READ_EVERY_POLLS: u32 = 20;
/// Most pages one read walks: 10,000 messages, well above the 3,600 a
/// one-hour run writes.
const MAX_READ_PAGES: usize = 100;
/// Bound on waiting, after the last ping, for every probe to arrive.
pub const QUIESCENCE_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the joiner waits for the host's done marker after its
/// acknowledgement, and the host lingers after sending it, so the last
/// message syncs before the network stops.
const DONE_WAIT: Duration = Duration::from_secs(30);
const DONE_LINGER: Duration = Duration::from_secs(5);

/// The Space a G4 run measures.
pub struct G4Space {
    pub app: Arc<HubApp>,
    pub device: Arc<DeviceKeyBundle>,
    pub local: AccountId,
    pub room_id: RoomId,
    pub text_channel: RoomChannelId,
    pub voice_channel: RoomChannelId,
}

impl G4Space {
    fn send(&self, probe: Probe) -> Result<(), G4Error> {
        self.app.scoped_rooms().send_text(
            &self.device,
            self.room_id,
            self.text_channel,
            &probe.text(),
            current_time_ms()?,
        )?;
        Ok(())
    }

    fn concerns_text_channel(&self, invalidation: &StateInvalidation) -> bool {
        invalidation.scopes.as_slice().iter().any(|scope| {
            matches!(
                scope,
                StateInvalidationScope::SpaceChannel { room_id, channel_id }
                    if *room_id == self.room_id && *channel_id == self.text_channel
            )
        })
    }
}

/// One probe found in the channel.
struct FoundProbe {
    probe: Probe,
    own: bool,
}

/// Reads the probes of the text channel it has not seen yet.
#[derive(Default)]
struct ChannelReader {
    seen: HashSet<RoomMessageId>,
    polls: u32,
}

impl ChannelReader {
    /// Newest pages first; a quick read stops after the first page that
    /// holds a message it has seen, a full read walks every page. A message
    /// whose text is not resolved yet is looked at again later.
    fn read(&mut self, space: &G4Space, full: bool) -> Result<Vec<FoundProbe>, G4Error> {
        let mut found = Vec::new();
        let mut before = None;
        for _ in 0..MAX_READ_PAGES {
            let page = space.app.scoped_rooms().messages(
                &space.device,
                space.room_id,
                space.text_channel,
                ScopedMessagePageRequest {
                    before,
                    limit: MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
                },
            )?;
            let mut reached_seen = false;
            for message in &page.messages {
                if !self.seen.insert(message.message_id) {
                    reached_seen = true;
                    continue;
                }
                let ScopedMessageContent::Available {
                    text: Some(text), ..
                } = &message.content
                else {
                    self.seen.remove(&message.message_id);
                    continue;
                };
                if let Some(probe) = Probe::parse(text) {
                    found.push(FoundProbe {
                        probe,
                        own: message.author_account_id == space.local,
                    });
                }
            }
            match page.next_cursor {
                Some(cursor) if full || !reached_seen => before = Some(cursor),
                _ => break,
            }
        }
        Ok(found)
    }

    /// A poll's read: quick, and full every [`FULL_READ_EVERY_POLLS`].
    fn poll(&mut self, space: &G4Space) -> Result<Vec<FoundProbe>, G4Error> {
        self.polls = self.polls.wrapping_add(1);
        let full = self.polls.is_multiple_of(FULL_READ_EVERY_POLLS);
        self.read(space, full)
    }
}

/// How many messages of each probe the channel holds now.
fn census(space: &G4Space) -> Result<BTreeMap<Probe, u32>, G4Error> {
    let mut counts = BTreeMap::new();
    let mut before = None;
    for _ in 0..MAX_READ_PAGES {
        let page = space.app.scoped_rooms().messages(
            &space.device,
            space.room_id,
            space.text_channel,
            ScopedMessagePageRequest {
                before,
                limit: MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
            },
        )?;
        for message in &page.messages {
            if let ScopedMessageContent::Available {
                text: Some(text), ..
            } = &message.content
                && let Some(probe) = Probe::parse(text)
            {
                *counts.entry(probe).or_insert(0_u32) += 1;
            }
        }
        match page.next_cursor {
            Some(cursor) => before = Some(cursor),
            None => break,
        }
    }
    Ok(counts)
}

/// The counts of one numbered probe kind, by number.
fn numbered(counts: &BTreeMap<Probe, u32>, kind: fn(Probe) -> Option<u32>) -> BTreeMap<u32, u32> {
    counts
        .iter()
        .filter_map(|(probe, count)| kind(*probe).map(|number| (number, *count)))
        .collect()
}

fn ping_number(probe: Probe) -> Option<u32> {
    match probe {
        Probe::Ping(number) => Some(number),
        _ => None,
    }
}

fn pong_number(probe: Probe) -> Option<u32> {
    match probe {
        Probe::Pong(number) => Some(number),
        _ => None,
    }
}

/// What woke a text loop.
enum Wake {
    Stop,
    Deadline,
    Tick,
    Changed,
    Poll,
}

/// Change notices for the text channel; `None` once the sender is gone,
/// which the loops then stop listening to instead of spinning on it.
async fn next_notice(
    notices: &mut Option<broadcast::Receiver<StateInvalidation>>,
    space: &G4Space,
) -> Wake {
    let Some(receiver) = notices.as_mut() else {
        return std::future::pending().await;
    };
    loop {
        match receiver.recv().await {
            Ok(invalidation) if space.concerns_text_channel(&invalidation) => return Wake::Changed,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => return Wake::Changed,
            Err(broadcast::error::RecvError::Closed) => {
                *notices = None;
                return std::future::pending().await;
            }
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct HostText {
    pub summary: TextSummary,
    /// Pongs the joiner said it sent, from its end acknowledgement.
    pub end_ack: Option<u32>,
    /// From the last ping to the acknowledgement and every pong.
    pub quiescence_ms: Option<u64>,
    pub pings: ExactlyOnce,
    pub pongs: ExactlyOnce,
    pub send_errors: u32,
    pub read_errors: u32,
    pub interrupted: bool,
}

/// The host's text loop: pings until `duration` has passed, then waits,
/// bounded, for the end acknowledgement and every pong. The tally it
/// returns is split by the outages the caller saw.
pub async fn run_host(
    space: &G4Space,
    mut stop: watch::Receiver<bool>,
    start: Instant,
    duration: Duration,
) -> (HostText, TextTally) {
    let mut result = HostText::default();
    let mut tally = TextTally::default();
    let mut reader = ChannelReader::default();
    let mut notices = Some(space.app.subscribe_state_invalidations());
    let mut ping_tick = interval(PING_INTERVAL);
    ping_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut poll_tick = interval(POLL_INTERVAL);
    poll_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut next_ping = 1_u32;
    let mut end_sent_at: Option<Instant> = None;
    loop {
        let wake = tokio::select! {
            biased;
            () = stopped(&mut stop) => Wake::Stop,
            _ = ping_tick.tick(), if end_sent_at.is_none() => Wake::Tick,
            wake = next_notice(&mut notices, space) => wake,
            _ = poll_tick.tick() => Wake::Poll,
        };
        match wake {
            Wake::Stop => {
                result.interrupted = true;
                break;
            }
            Wake::Tick if start.elapsed() < duration => {
                tally.record_ping(next_ping, ms_since(start));
                if space.send(Probe::Ping(next_ping)).is_err() {
                    result.send_errors += 1;
                }
                next_ping += 1;
            }
            Wake::Tick => {
                if space.send(Probe::End(tally.last_ping())).is_err() {
                    result.send_errors += 1;
                }
                end_sent_at = Some(Instant::now());
            }
            Wake::Deadline | Wake::Changed | Wake::Poll => {}
        }
        let found = if matches!(wake, Wake::Poll) {
            reader.poll(space)
        } else {
            reader.read(space, false)
        };
        match found {
            Ok(found) => {
                for found in found.into_iter().filter(|found| !found.own) {
                    match found.probe {
                        Probe::Pong(number) => {
                            tally.record_pong(number, ms_since(start));
                        }
                        Probe::EndAck(count) => result.end_ack = Some(count),
                        _ => {}
                    }
                }
            }
            Err(_) => result.read_errors += 1,
        }
        if let Some(sent_at) = end_sent_at {
            let settled = result
                .end_ack
                .is_some_and(|count| tally.pongs_received() >= count as usize);
            if settled {
                result.quiescence_ms = Some(ms_since(sent_at));
                break;
            }
            if sent_at.elapsed() >= QUIESCENCE_TIMEOUT {
                break;
            }
        }
    }
    let last_ping = tally.last_ping();
    match census(space) {
        Ok(counts) => {
            result.pings = ExactlyOnce::check(&numbered(&counts, ping_number), last_ping);
            result.pongs = ExactlyOnce::check_subset(
                &numbered(&counts, pong_number),
                last_ping,
                result.end_ack.unwrap_or(0),
            );
        }
        Err(_) => result.read_errors += 1,
    }
    if !result.interrupted && end_sent_at.is_some() {
        if space.send(Probe::Done).is_err() {
            result.send_errors += 1;
        }
        tokio::select! {
            () = stopped(&mut stop) => result.interrupted = true,
            () = tokio::time::sleep(DONE_LINGER) => {}
        }
    }
    (result, tally)
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct JoinerText {
    /// The host's ping count, from its end marker.
    pub end: Option<u32>,
    pub pings_answered: u32,
    pub ack_sent: bool,
    pub done_seen: bool,
    pub pings: ExactlyOnce,
    pub pongs: ExactlyOnce,
    pub send_errors: u32,
    pub read_errors: u32,
    pub interrupted: bool,
    pub timed_out: bool,
}

/// The joiner's text loop: answers every ping once, acknowledges the end
/// once every ping has arrived or the quiescence bound passed, and stops at
/// the host's done marker, at `deadline`, or when stopped.
pub async fn run_joiner(
    space: &G4Space,
    mut stop: watch::Receiver<bool>,
    deadline: Instant,
) -> JoinerText {
    let mut result = JoinerText::default();
    let mut reader = ChannelReader::default();
    let mut notices = Some(space.app.subscribe_state_invalidations());
    let mut poll_tick = interval(POLL_INTERVAL);
    poll_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut answered = BTreeSet::new();
    let mut end: Option<(u32, Instant)> = None;
    let mut ack_sent_at: Option<Instant> = None;
    loop {
        let wake = tokio::select! {
            biased;
            () = stopped(&mut stop) => Wake::Stop,
            () = tokio::time::sleep_until(deadline) => Wake::Deadline,
            wake = next_notice(&mut notices, space) => wake,
            _ = poll_tick.tick() => Wake::Poll,
        };
        match wake {
            Wake::Stop => {
                result.interrupted = true;
                break;
            }
            Wake::Deadline => {
                result.timed_out = true;
                break;
            }
            Wake::Tick | Wake::Changed | Wake::Poll => {}
        }
        let found = if matches!(wake, Wake::Poll) {
            reader.poll(space)
        } else {
            reader.read(space, false)
        };
        let Ok(found) = found else {
            result.read_errors += 1;
            continue;
        };
        for found in found.into_iter().filter(|found| !found.own) {
            match found.probe {
                Probe::Ping(number) if answered.insert(number) => {
                    if space.send(Probe::Pong(number)).is_err() {
                        result.send_errors += 1;
                    }
                }
                Probe::End(count) if end.is_none() => end = Some((count, Instant::now())),
                Probe::Done => result.done_seen = true,
                _ => {}
            }
        }
        let ack_due = match end {
            Some((count, seen_at)) if ack_sent_at.is_none() => {
                answered.range(1..=count).count() == count as usize
                    || seen_at.elapsed() >= QUIESCENCE_TIMEOUT
            }
            _ => false,
        };
        if ack_due {
            let pongs = u32::try_from(answered.len()).unwrap_or(u32::MAX);
            if space.send(Probe::EndAck(pongs)).is_err() {
                result.send_errors += 1;
            }
            result.ack_sent = true;
            ack_sent_at = Some(Instant::now());
        }
        if result.done_seen || ack_sent_at.is_some_and(|sent| sent.elapsed() >= DONE_WAIT) {
            break;
        }
    }
    result.end = end.map(|(count, _)| count);
    result.pings_answered = u32::try_from(answered.len()).unwrap_or(u32::MAX);
    match census(space) {
        Ok(counts) => {
            let expected = result.end.unwrap_or(0);
            result.pings = ExactlyOnce::check(&numbered(&counts, ping_number), expected);
            result.pongs = ExactlyOnce::check_subset(
                &numbered(&counts, pong_number),
                expected,
                result.pings_answered,
            );
        }
        Err(_) => result.read_errors += 1,
    }
    result
}
