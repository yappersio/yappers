//! Matched ranged history (P-RANGED-HISTORY, the join history window): a
//! device that joined a Space with a window of 7 or 30 days holds each
//! channel's writer chains from a seed at or below the window's start
//! instead of from their first operation.
//!
//! ## Seeds
//!
//! A chain's seed is an operation carrying an anchor (an `ANCHORED`, or an
//! `OPENED` naming one), or the chain's first: every position above it is
//! judged under the anchor in force there, exactly as on a device holding the
//! whole chain, so verdicts never depend on how much history a device holds.
//! Writers anchor again at least daily, so a seed lies at most about a day
//! below the window's start. A seed's floor comes from its signed body alone:
//! no unsigned tuple a peer sends ever makes one.
//!
//! ## Pages
//!
//! One request per Space is outstanding at a time (this module's [`Book`]),
//! bound by a nonce to the window and cursor it was asked under. A page
//! carries runs of whole chain links: the run its cursor stopped in, then
//! runs of at most eight more chains, each starting at its seed and named in
//! the page's `floors`. The page is checked whole ([`validate_page`]) and
//! lands whole or not at all: a cold chain's floor, a run below a floor, the
//! operations above and the cursor commit together. What this device cannot
//! link (a run starting above its tip) is left to ordinary repair or to a
//! later page.
//!
//! ## Below a floor
//!
//! A chain held from a floor fills upward below it, page by page, as its
//! lower segment (`hub_store::RoomScopedLowerSegment`): a seeded run below
//! the floor starts the segment, the next page goes on from its top, which
//! is the cursor, and the segment merges with the floor once it reaches the
//! floor's previous operation. A run may go on along another branch from a
//! held position within the segment, as a peer holding a fork serves it.
//! Nothing but a matched page's validated runs fills a lower segment
//! (`super::index`): a fork arriving otherwise waits.
//!
//! A run below a floor this device cannot link -- a seed off the segment (a
//! gap above its top, or a start below it), a run resting on nothing held,
//! a run reaching the floor's position off the floor's own link -- is no
//! peer's fault: it is skipped, the cursor still falls, and the chain pull
//! fills the hole. A page that would leave the cursor where it was is a
//! protocol error, never closing the session; a tails pass is also capped
//! per session by the pages its channel's chains can need, so a peer cannot
//! cycle seeds forever, and a walk is capped by the small pages one session
//! may land for one channel, so a peer cannot turn one anchor into one
//! durable cursor commit.
//!
//! ## Sources run out
//!
//! A pass that finished with a floor still left found no source holding
//! more: its cursor stays done, so ordinary sync serves the channel as usual,
//! but the channel is not complete. A session of a peer that served none of
//! it opens one more round for it alone, a bounded number of rounds
//! ([`Book::register`], [`Book::rearm`]); the peers that did serve one are
//! not asked again. A walk from the start ([`Book::mirror_walk`]) finds such
//! channels again from their floors, so a restart or a mirroring change
//! forgets none of them.
//!
//! A window's pass ends the same way when its last page leaves a chain held
//! from a floor created after the window's start: an honest peer holding
//! less than the window (its own shorter one) ends its chains there, and so
//! can any peer that chooses to. The channel's backfill is then not
//! complete: the peer that served it counts as tried, and a session of
//! another peer gets a round from the window's start, within the same
//! [`MAX_ROUNDS`] ([`Book::finished_pass`]). A window's pass never repeats
//! itself: the peer that served it would serve the same pages again.
//!
//! ## Live traffic first, within a bound
//!
//! Each live admission holds history back for a second
//! ([`Book::live`]), but a steady stream holds it back for at most
//! [`LIVE_DEFER_MAX`] at a time: then history gets at least a second of its
//! own before live traffic holds it back again, so a busy Space's backfill
//! always goes on.
//!
//! ## Lanes and ordinary sync
//!
//! While a windowed Space's channel backfills, ordinary pulls ask its topic
//! for governance and objects only, and a gap of a chain this device holds
//! nothing of waits for its seed instead of being repaired from the chain's
//! start ([`Book::lane_source`]). When no session can serve pages, the
//! channel falls back to ordinary full-history pulls, and so does one whose
//! pass made no progress for as long as a session's mark lasts
//! ([`CHANNEL_UNAVAILABLE_FOR`]) however many sessions it went round:
//! otherwise a page that can never land keeps the channel's cold chains
//! waiting for their seeds for good.
//!
//! ## Passes to the start
//!
//! While this device mirrors a windowed Space
//! (`super::ScopedRoomUseCases::is_mirrored`), each channel is asked for
//! from its start instead of the window's, under the same pages, budget and
//! checks, and its cursor is marked as that pass's (`full`). The window's
//! own cursor counts as no cursor for it, so turning the mirror on widens at
//! once; turning it off counts the mirror's cursor as done, which stops
//! further pages and keeps what is held, and turning it on again resumes
//! where the pass stopped. A Space whose window widened to `All` is served
//! by ordinary sync, which never asks below a floor: its channels holding a
//! window's cursor run the same pass to the start, mirrored or not, the
//! window change having restarted their cursors as such
//! (`hub_store::Store::put_room_scoped_history_window`). Both walk the
//! Space's readable channels a bounded batch at a time
//! ([`Book::mirror_walk`]), from a position kept until its selection is
//! cancelled.
use super::{
    ScopedRoomError, authoring, governance, index, objects,
    sync::{ScopedSyncError, WriterQueue},
};
use crate::HubApp;
use hub_core::{
    channel_publication::ChannelPublicationKind,
    codec::encode_canonical_body,
    ids::{AccountId, ChainRef, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedHistoryExt, RoomScopedHistoryFloor,
        RoomScopedHistoryPage, RoomScopedHistoryPull,
    },
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_store::{RoomScopedBackfillCursor, RoomScopedBackfillPhase, RoomScopedHistoryWindow};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

pub(super) const ACTIVATED: bool = true;
/// Whether this device backfills `room`'s channels to their start under
/// `window`: while it mirrors the Space, whatever its window; under `All`,
/// whose pass fills what an earlier window left below its floors; and under
/// a join's `AllNewestFirst`, whose epoch start is the same whole history.
pub(super) fn to_start(app: &Arc<HubApp>, room: RoomId, window: RoomScopedHistoryWindow) -> bool {
    !window.windowed()
        || window.choice == hub_store::RoomScopedHistoryChoice::AllNewestFirst
        || app.scoped_rooms().is_mirrored(room)
}
/// Whether `cursor` ends its channel's backfill for the pass `full` names:
/// a mirror's once its own cursor is done; the window's once either cursor
/// is, a mirror's pass covering every window.
fn finished(cursor: RoomScopedBackfillCursor, full: bool) -> bool {
    if full {
        cursor.full && cursor.done
    } else {
        cursor.done || cursor.full
    }
}
fn history_readable(
    state: &hub_room::GovernanceState,
    account: AccountId,
    channel: RoomChannelId,
) -> bool {
    state.is_member(account)
        && !state.is_archived()
        && !state.is_channel_archived(channel)
        // Yapps lane 2: an app room is never a backfill target, cursor or mirror-walk step;
        // its lanes come through ordinary sync (`lane_source`).
        && state.channel_type(channel) != Some(hub_core::room_scoped_control::RoomChannelType::APP)
        && state.channel_lane_basis(channel, account).is_some()
        && state
            .channel_permissions(account, channel)
            .is_some_and(|mask| {
                mask.contains(hub_core::room_permissions::RoomPermissions::VIEW_CHANNEL)
            })
}
const RATE: u64 = 256 * 1024;
/// The most operations one request asks for: the most a valid `HistoryPull`
/// may name.
const PAGE_OPS: u16 = hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS as u16;
const _: () =
    assert!(hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS <= u16::MAX as usize);
const MAX_TOPICS: usize = 64;
/// The index and floor rows the check after a pass reads at most.
const PASS_CHECK_WORK: usize = 16_384;
/// How many more rounds a channel whose pass finished with a floor left gets,
/// each for one peer that served none of it, until the window or mirroring
/// changes.
const MAX_ROUNDS: u8 = 2;
/// How many channels whose pass is done one step of a walk from the start
/// checks for a floor left ([`index::channel_floored`]).
const RECHECK_CHANNELS: usize = 8;
/// How long one live admission holds history back, and the most a steady
/// stream of them does before history gets a turn.
const LIVE_QUIET: Duration = Duration::from_secs(1);
const LIVE_DEFER_MAX: Duration = Duration::from_secs(3);
/// How long a page that cannot land yet waits for its sources before it is
/// tried again, and how long it may keep failing before its session is
/// given up for ranged history and another one, or the full-history
/// fallback, takes over.
const PARK_RETRY: Duration = Duration::from_secs(30);
/// M7: how many times one session is asked for the same page, 15 seconds
/// apart, before its peer counts as serving this Space no ranged history and
/// another session, or the full-history fallback, takes the request over.
const MAX_UNANSWERED: u8 = 4;
/// S9: how long a session stays marked unable to serve one channel's ranged
/// history before it may be asked again.
const CHANNEL_UNAVAILABLE_FOR: Duration = Duration::from_secs(300);
const PARK_GIVE_UP: Duration = Duration::from_secs(120);
/// S5 (G3/G7): at most this many chain targets wait or run in one Space;
/// each runs at most four pages and then leaves the rest to the pass.
const TARGET_QUEUE: usize = 32;
const TARGET_PAGES: u8 = 4;
/// How long one chain's target cools down after it settles.
const TARGET_COOL_DOWN: Duration = Duration::from_secs(60);
/// How far ahead of the Space's history rate targets may run, each minute.
const TARGET_AHEAD_BYTES: u64 = 512 * 1024;
/// G2: the open channel's head pages may run this far ahead of the rate.
const OPEN_HEAD_AHEAD: u64 = 1024 * 1024;
/// S4: how many chains one channel's hole repair asks per round, and how
/// many pages one chain may take in it.
const HOLE_CHAINS: usize = 64;
const HOLE_PAGES: u8 = 8;
/// The least tails pages one session may be served for one channel's pass,
/// whatever its chain count: past this a peer is cycling seeds instead of
/// serving the pass.
const TAILS_PAGE_BASE: u32 = 1024;
/// How many tails pages each of the channel's writer chains may need: its
/// crossing segment fills at most a page, and one more covers a segment split
/// across a page boundary.
const TAILS_PAGES_PER_CHAIN: u32 = 2;
/// Tails pages allowed beyond the per-chain count, for retries and the page
/// that ends the pass.
const TAILS_PAGE_MARGIN: u32 = 32;

/// The tails pages one session's pass of a channel whose chains so far are
/// `chains` may need, never below [`TAILS_PAGE_BASE`].
fn tails_page_limit(chains: usize) -> u32 {
    let chains = u32::try_from(chains).unwrap_or(u32::MAX);
    chains
        .saturating_mul(TAILS_PAGES_PER_CHAIN)
        .saturating_add(TAILS_PAGE_MARGIN)
        .max(TAILS_PAGE_BASE)
}
/// M8: how many walk pages that carry fewer than [`WALK_FULL_PAGE_OPS`]
/// operations one session may land for one channel's pass. An honest walk
/// only ends with such a page; a peer serving one anchored operation per
/// page burns this budget instead of one cursor commit per message.
const WALK_PAGE_BASE: u32 = 256;
/// The operations a full walk page carries ([`PAGE_OPS`]) with margin.
const WALK_FULL_PAGE_OPS: usize = 8;
/// G7: how long a join exchange's seal target hint lives.
const JOIN_HINT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capability {
    Unknown,
    Bound,
    Unavailable,
}
#[derive(Clone)]
pub(super) struct Outstanding {
    pub(super) session: u64,
    pub(super) peer: AccountId,
    pub(super) topic: RoomScopeId,
    pub(super) channel: RoomChannelId,
    pub(super) window: RoomScopedHistoryWindow,
    pub(super) cursor: Option<RoomScopedBackfillCursor>,
    pub(super) since: u64,
    pub(super) nonce: [u8; 16],
    pub(super) max_ops: u16,
    /// Whether it belongs to a mirror's pass to each chain's start.
    pub(super) full: bool,
    /// Which phase of the pass it asks: the walk (order 1) or the tails
    /// (order 2).
    pub(super) phase: RoomScopedBackfillPhase,
    /// A chain pull's one chain (W3).
    pub(super) chain: Option<(RoomScopeId, DeviceId, u32)>,
    /// The anchor a chain pull asks below; `None` asks its tail.
    pub(super) chain_before: Option<(u64, RoomOperationId)>,
    /// The position inside that segment the page goes on from (W2).
    pub(super) chain_within: Option<(u64, RoomOperationId)>,
    /// The queued chain job it serves, if any.
    pub(super) job: Option<u64>,
    /// Whether it is a target (G3/G7), which live quiet never holds back.
    pub(super) target: bool,
    /// The open channel's walk page (G2): live quiet never holds it back.
    pub(super) open_head: bool,
    retry_due: Instant,
    attempts: u8,
    /// When its page first failed to land, while it keeps failing.
    parked_since: Option<Instant>,
}
impl Outstanding {
    /// The position its pass goes on from: its cursor's, when the cursor
    /// belongs to the same pass, else the channel's start.
    pub(super) fn before(&self) -> Option<(u64, RoomOperationId)> {
        if self.chain.is_some() {
            return self.chain_before;
        }
        self.cursor
            .filter(|cursor| cursor.full == self.full && cursor.phase == self.phase)
            .and_then(|cursor| cursor.before)
    }
    /// The chain position inside a segment the page goes on from, when the
    /// cursor names one for this pass and phase.
    pub(super) fn within(&self) -> Option<(u64, RoomOperationId)> {
        if self.chain.is_some() {
            return self.chain_within;
        }
        // Only a walk continues inside a segment; a cursor a stale build
        // poisoned with one under tails must not keep sending it.
        if self.phase != RoomScopedBackfillPhase::Walk {
            return None;
        }
        self.cursor
            .filter(|cursor| cursor.full == self.full && cursor.phase == self.phase)
            .and_then(|cursor| cursor.within)
    }
    /// Targets are what the user asked for through a live message; live
    /// quiet never holds them back.
    fn exempt_live(&self) -> bool {
        self.target || self.open_head
    }
    fn order(&self) -> u8 {
        if self.chain.is_some() {
            return 1;
        }
        match self.phase {
            RoomScopedBackfillPhase::Walk => 1,
            RoomScopedBackfillPhase::Tails => 2,
        }
    }
}
struct Topic {
    channel: RoomChannelId,
    priority: u8,
    /// Head pages this channel has served: the open channel eight, every
    /// other two (G2).
    head_pages: u8,
    serial: u64,
    /// The one session a round for a new source asks it of ([`Book::rearm`]);
    /// `None` for any.
    session: Option<u64>,
}
impl Topic {
    fn serves(&self, id: u64) -> bool {
        self.session.is_none_or(|session| session == id)
    }
}
/// The peers that served a channel's pass to the start that finished with a
/// floor left, and the rounds it went for new sources.
#[derive(Default)]
struct Sources {
    tried: BTreeSet<AccountId>,
    rounds: u8,
}
/// One chain requested alone (W3): a targeted pull for a live message's cold
/// chain (G3), the issuer's seal (G7), or a hole below a window's floor.
#[derive(Clone)]
struct ChainJob {
    channel: RoomChannelId,
    topic: RoomScopeId,
    chain: index::HistoryChainRef,
    /// The anchor the segment below is asked for; `None` asks the tail.
    before: Option<(u64, RoomOperationId)>,
    /// The position inside that segment the next page goes on from (W2).
    within: Option<(u64, RoomOperationId)>,
    pages_left: u8,
    /// The one session a hole repair asks; `None` for any.
    session: Option<u64>,
    target: bool,
    /// The chain author's account, for the one-target-per-author bound.
    author: Option<AccountId>,
    since: u64,
}

/// A page as its session read it, with the operations the read left out as
/// unknown to this build (P-FORWARD-COMPAT), which its cursor goes on past.
pub(super) struct HeldPage {
    pub(super) page: RoomScopedHistoryPage,
    pub(super) not_understood: Vec<RoomOperationId>,
}
/// One session's tails pages for one channel: how many it has been served
/// and the chains whose seeds those pages named.
#[derive(Default)]
struct TailsPages {
    pages: u32,
    chains: BTreeSet<ChainRef>,
}
struct Room {
    sessions: BTreeMap<u64, (AccountId, Capability)>,
    topics: BTreeMap<RoomScopeId, Topic>,
    selected: Option<Outstanding>,
    held: Option<HeldPage>,
    debt: u64,
    debt_at: Instant,
    live_until: Option<Instant>,
    /// When the stream of live admissions holding history back now began.
    live_since: Option<Instant>,
    serial: u64,
    fallback: BTreeSet<RoomScopeId>,
    /// Topics handed to ordinary full-history pulls once no session could
    /// serve them pages, until the window changes.
    fell_back: BTreeSet<RoomScopeId>,
    /// M8: each session that serves one channel no ranged history -- its
    /// pages stalled, never landed or were never answered -- with that
    /// channel and when it was given up; S9: the mark expires, so the session
    /// serves the channel again later. The session goes on serving the
    /// Space's other channels meanwhile.
    unavailable: BTreeMap<(u64, RoomChannelId), Instant>,
    blocked: BTreeSet<u64>,
    /// The sessions that refused one chain's pull before serving any page:
    /// whether their peers serve ranged history at all shows only in a
    /// channel's page, so they are asked for no chain until they serve one.
    unproven: BTreeSet<u64>,
    /// A chain's pull held the Space's one request until its session was
    /// given up: no other goes before the channels' own pages while a
    /// session may serve one, so stuck chains never keep a pass from running
    /// -- or from falling back.
    passes_first: bool,
    /// Since when each channel's pass has had a page that failed to land,
    /// until one of its pages lands. A pass stalled for
    /// [`CHANNEL_UNAVAILABLE_FOR`] falls back however many sessions the
    /// Space has: a page going round more sessions than one mark outlives
    /// never finds them all given up at once.
    stalled: BTreeMap<RoomChannelId, Instant>,
    /// A parked page's source fence, and when it is tried again regardless.
    waiting_source: Option<((u64, u64), Instant)>,
    index_wait: BTreeMap<u64, RoomChannelId>,
    /// A mirror's walk of the Space's channels ([`Book::mirror_walk`]): the
    /// last one it inspected, and when it goes on; `None` once it passed the
    /// last or nothing is mirrored.
    walk_after: Option<RoomChannelId>,
    walk_due: Option<Instant>,
    /// Counts [`Book::cancel`]s, so a walk read before one never lands.
    generation: u64,
    /// Since the last [`Book::cancel`], each channel whose pass finished
    /// with a floor left: who served it, and its rounds for new sources.
    sources: BTreeMap<RoomChannelId, Sources>,
    /// The channels whose pass finished with a floor left, each with the
    /// session of a new source a round waits to be opened for
    /// ([`Book::rearm`]).
    rearm: BTreeMap<RoomChannelId, u64>,
    /// The walk from the start checks the channels whose pass is done for a
    /// floor left: the first walk, and the first after each [`Book::cancel`].
    recheck: bool,
    /// Chain pulls queued (G3, G7, hole repair), and the one in flight.
    chains: BTreeMap<u64, ChainJob>,
    running_chains: BTreeMap<u64, ChainJob>,
    chain_serial: u64,
    /// A chain's target settles before another may be opened for it.
    chain_cool_down: BTreeMap<index::HistoryChainRef, Instant>,
    /// The peer and device of a join exchange that just ran, whose seal the
    /// next channel selection asks for (G7).
    join_hint: Option<(AccountId, DeviceId, u32, Instant)>,
    seal_targeted: BTreeSet<RoomChannelId>,
    /// The channel on screen (G2): priority 0 and the head quota's first.
    on_screen: Option<RoomChannelId>,
    /// The target bytes charged in the current minute and when it began.
    target_minute: (Instant, u64),
    /// The channel a live admission last touched since the join (G2).
    live_channel: Option<RoomChannelId>,
    /// Tails pages served to one session for one channel in its current
    /// pass, bounded by what the channel's chains can need
    /// ([`Room::tails_page`]).
    tails_pages: BTreeMap<(u64, RoomChannelId), TailsPages>,
    /// M8: the walk pages under [`WALK_FULL_PAGE_OPS`] one session landed for
    /// one channel's pass, bounded by [`WALK_PAGE_BASE`].
    walk_pages: BTreeMap<(u64, RoomChannelId), u32>,
}
impl Room {
    fn new(now: Instant) -> Self {
        Self {
            sessions: BTreeMap::new(),
            topics: BTreeMap::new(),
            selected: None,
            held: None,
            debt: 0,
            debt_at: now,
            live_until: None,
            live_since: None,
            serial: 0,
            fallback: BTreeSet::new(),
            fell_back: BTreeSet::new(),
            unavailable: BTreeMap::new(),
            blocked: BTreeSet::new(),
            unproven: BTreeSet::new(),
            passes_first: false,
            stalled: BTreeMap::new(),
            waiting_source: None,
            index_wait: BTreeMap::new(),
            walk_after: None,
            walk_due: Some(now),
            generation: 0,
            sources: BTreeMap::new(),
            rearm: BTreeMap::new(),
            recheck: true,
            chains: BTreeMap::new(),
            running_chains: BTreeMap::new(),
            chain_serial: 0,
            chain_cool_down: BTreeMap::new(),
            join_hint: None,
            seal_targeted: BTreeSet::new(),
            on_screen: None,
            target_minute: (now, 0),
            live_channel: None,
            tails_pages: BTreeMap::new(),
            walk_pages: BTreeMap::new(),
        }
    }
    /// Whether the target byte allowance has room for another target page
    /// this minute: 512 KiB ahead of the Space's history rate.
    fn target_allowance(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.target_minute.0) >= Duration::from_secs(60) {
            self.target_minute = (now, 0);
        }
        self.target_minute.1 < TARGET_AHEAD_BYTES
    }
    /// Whether `chain` already has a target queued or in flight, or is
    /// cooling down.
    fn target_chain_busy(&self, chain: &index::HistoryChainRef, now: Instant) -> bool {
        self.chain_cool_down
            .get(chain)
            .is_some_and(|until| *until > now)
            || self
                .chains
                .values()
                .chain(self.running_chains.values())
                .any(|job| job.target && job.chain == *chain)
    }
    fn target_author_busy(&self, author: AccountId) -> bool {
        self.chains
            .values()
            .chain(self.running_chains.values())
            .any(|job| job.target && job.author == Some(author))
    }
    /// Queues one chain target (G3, G7) within the per-chain, per-author and
    /// per-Space bounds. The open channel's targets stay when the queue is
    /// full; the oldest other target leaves.
    fn queue_target(&mut self, mut job: ChainJob, now: Instant) -> bool {
        if self.target_chain_busy(&job.chain, now)
            || job
                .author
                .is_some_and(|author| self.target_author_busy(author))
        {
            return false;
        }
        let targets = self.chains.values().filter(|job| job.target).count();
        if targets >= TARGET_QUEUE {
            let Some((oldest, _)) = self
                .chains
                .iter()
                .filter(|(_, job)| job.target && Some(job.channel) != self.on_screen)
                .min_by_key(|(id, _)| **id)
            else {
                return false;
            };
            let oldest = *oldest;
            self.chains.remove(&oldest);
        }
        job.target = true;
        job.pages_left = TARGET_PAGES;
        self.chain_serial = self
            .chain_serial
            .checked_add(1)
            .expect("history chain serial exhausted");
        let id = self.chain_serial;
        self.chains.insert(id, job);
        true
    }
    /// Notes that `channel`'s pass finished with a floor left, and asks a
    /// round of the first session whose peer served none of it, while
    /// rounds are left.
    fn ran_out(&mut self, channel: RoomChannelId) {
        let (rounds, tried) = self
            .sources
            .get(&channel)
            .map(|sources| (sources.rounds, sources.tried.clone()))
            .unwrap_or_default();
        if rounds >= MAX_ROUNDS || self.rearm.contains_key(&channel) {
            return;
        }
        if let Some(id) = self
            .sessions
            .iter()
            .find(|(id, (peer, capability))| {
                *capability != Capability::Unavailable
                    && !self.channel_marked_unavailable(**id, channel, Instant::now())
                    && !tried.contains(peer)
            })
            .map(|(id, _)| *id)
        {
            self.rearm.insert(channel, id);
        }
    }
    fn replenish(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.debt_at).as_nanos();
        let credit = (elapsed.saturating_mul(u128::from(RATE)) / 1_000_000_000)
            .min(u128::from(u64::MAX)) as u64;
        self.debt = self.debt.saturating_sub(credit);
        self.debt_at = now;
        // S9: an expired mark lets the session serve the channel again, with
        // a fresh tails budget rather than one the mark covered.
        let mut expired = Vec::new();
        self.unavailable.retain(|key, given_up| {
            let live = now.saturating_duration_since(*given_up) < CHANNEL_UNAVAILABLE_FOR;
            if !live {
                expired.push(*key);
            }
            live
        });
        for key in expired {
            self.tails_pages.remove(&key);
            self.walk_pages.remove(&key);
        }
    }
    fn debt_due(&self, now: Instant) -> Instant {
        let nanos = u128::from(self.debt)
            .saturating_mul(1_000_000_000)
            .div_ceil(u128::from(RATE));
        now + Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64)
    }
    fn due(&self, now: Instant) -> Instant {
        let debt = self.debt_due(now);
        self.live_until.map_or(debt, |live| live.max(debt))
    }
    /// When a page may go. A page the user is looking at -- a target or the
    /// open channel's head -- ignores live quiet and may run
    /// [`OPEN_HEAD_AHEAD`] ahead of the Space's rate.
    fn due_for(&self, now: Instant, exempt: bool) -> Instant {
        if exempt {
            if self.debt <= OPEN_HEAD_AHEAD {
                now
            } else {
                self.debt_due(now)
            }
        } else {
            self.due(now)
        }
    }
    /// M8/S9: whether session `id`'s mark against serving `channel` is still
    /// live; an expired one is ignored.
    fn channel_marked_unavailable(&self, id: u64, channel: RoomChannelId, now: Instant) -> bool {
        self.unavailable
            .get(&(id, channel))
            .is_some_and(|given_up| {
                now.saturating_duration_since(*given_up) < CHANNEL_UNAVAILABLE_FOR
            })
    }
    /// M8/S9: whether session `id` may serve `channel` pages.
    fn serves_channel(&self, id: u64, channel: RoomChannelId, now: Instant) -> bool {
        self.sessions
            .get(&id)
            .is_some_and(|(_, capability)| *capability != Capability::Unavailable)
            && !self.channel_marked_unavailable(id, channel, now)
    }
    /// M8/S9: whether no session may serve `channel` pages.
    fn channel_unavailable(&self, channel: RoomChannelId, now: Instant) -> bool {
        !self.sessions.is_empty()
            && self
                .sessions
                .keys()
                .all(|id| !self.serves_channel(*id, channel, now))
    }
    /// Whether `channel`'s pass has had no page land for
    /// [`CHANNEL_UNAVAILABLE_FOR`] since one first failed to.
    fn channel_stalled(&self, channel: RoomChannelId, now: Instant) -> bool {
        self.stalled
            .get(&channel)
            .is_some_and(|since| now.saturating_duration_since(*since) >= CHANNEL_UNAVAILABLE_FOR)
    }
    /// Counts one tails page served to `id` for `channel`; `false` once the
    /// pass had the pages the chains it named so far can need. The floor of
    /// each new chain the page lands extends the bound ([`Self::landed_tails`]).
    fn tails_page(&mut self, id: u64, channel: RoomChannelId) -> bool {
        let progress = self.tails_pages.entry((id, channel)).or_default();
        progress.pages = progress.pages.saturating_add(1);
        progress.pages <= tails_page_limit(progress.chains.len())
    }
    /// Notes the chains whose seeds a landed tails page named, so the pass's
    /// bound grows with the channel instead of stalling at a fixed count.
    fn landed_tails(&mut self, id: u64, channel: RoomChannelId, chains: &[ChainRef]) {
        if let Some(progress) = self.tails_pages.get_mut(&(id, channel)) {
            progress.chains.extend(chains.iter().copied());
        }
    }
    /// M8: counts one walk page under [`WALK_FULL_PAGE_OPS`] operations;
    /// `false` once the session's budget for the channel's pass is spent.
    fn walk_page(&mut self, id: u64, channel: RoomChannelId) -> bool {
        let pages = self.walk_pages.entry((id, channel)).or_default();
        *pages = pages.saturating_add(1);
        *pages <= WALK_PAGE_BASE
    }
    /// Drops the selected page and settles its chain job: the job leaves
    /// `running_chains` and its chain cools down, so it is not asked again at
    /// once. Returns the job so a caller may queue it for another session.
    fn settle_selected(&mut self, now: Instant) -> Option<(u64, ChainJob)> {
        let selected = self.selected.take()?;
        self.held = None;
        self.waiting_source = None;
        let job_id = selected.job?;
        let job = self.running_chains.remove(&job_id)?;
        self.chain_cool_down
            .insert(job.chain, now + TARGET_COOL_DOWN);
        Some((job_id, job))
    }
    /// M8/S9: see [`Book::unsupported_channel`].
    fn give_up_channel(
        &mut self,
        id: u64,
        channel: RoomChannelId,
        topic: RoomScopeId,
        now: Instant,
    ) {
        self.unavailable.insert((id, channel), now);
        tracing::debug!(
            session = id,
            channel = %crate::latency_trace::Short(channel.as_bytes()),
            "ranged history: a session is given up for a channel"
        );
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| selected.session == id && selected.channel == channel)
            && let Some((job_id, mut job)) = self.settle_selected(now)
        {
            self.passes_first = true;
            // M3: a hole job goes to another session, and the peer that gave
            // up counts as tried so another round may replace it. A target
            // stays opportunistic and is dropped with its turn.
            if !job.target {
                job.session = None;
                self.chains.insert(job_id, job);
                if let Some((peer, _)) = self.sessions.get(&id) {
                    self.sources.entry(channel).or_default().tried.insert(*peer);
                }
                self.ran_out(channel);
            }
        }
        if self.channel_unavailable(channel, now) || self.channel_stalled(channel, now) {
            self.fallback.insert(topic);
        }
    }
    /// Session `id`'s peer refused the pull of one chain it was asked for: an
    /// answer about that chain. The chain cools down and no other session is
    /// asked the same: a target goes, and a hole counts the peer as tried,
    /// which opens a bounded round with another ([`Self::ran_out`]).
    fn refuse_chain(&mut self, id: u64, now: Instant) {
        let Some((_, job)) = self.settle_selected(now) else {
            return;
        };
        let Some((peer, capability)) = self.sessions.get(&id).copied() else {
            return;
        };
        if capability != Capability::Bound {
            self.unproven.insert(id);
        }
        if !job.target {
            self.sources
                .entry(job.channel)
                .or_default()
                .tried
                .insert(peer);
            self.ran_out(job.channel);
        }
    }
    /// Whether a channel's own page waits for a session that may serve it,
    /// whose peer reads the channel (`reads`).
    fn pass_waits(&self, now: Instant, reads: impl Fn(AccountId, RoomChannelId) -> bool) -> bool {
        self.topics.values().any(|topic| {
            self.sessions.iter().any(|(id, (peer, _))| {
                topic.serves(*id)
                    && self.serves_channel(*id, topic.channel, now)
                    && reads(*peer, topic.channel)
            })
        })
    }
    fn all_unavailable(&self) -> bool {
        !self.sessions.is_empty()
            && self
                .sessions
                .values()
                .all(|(_, capability)| *capability == Capability::Unavailable)
    }
}

/// Where a channel's writer lanes come from on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaneSource {
    /// Ordinary sync, from each chain's start: a Space without a window, or
    /// a channel no session can serve pages of.
    Ordinary,
    /// Ranged history; `outstanding` while the channel's backfill runs.
    Ranged { outstanding: bool },
}

#[derive(Default)]
pub(super) struct Book {
    rooms: Mutex<BTreeMap<RoomId, Room>>,
    wakes: Mutex<BTreeMap<RoomId, Arc<tokio::sync::Notify>>>,
    serial: std::sync::atomic::AtomicU64,
}
impl Book {
    /// Diagnostic reads only: never selects a topic, advances a cursor or wakes work.
    #[cfg(feature = "swarm-hooks")]
    pub(super) fn trace_state(
        &self,
        app: &HubApp,
        room_id: RoomId,
        channel: Option<RoomChannelId>,
        stage: &'static str,
    ) {
        if !crate::swarm_hooks::sync_trace_enabled() {
            return;
        }
        let now = Instant::now();
        // Copy only bounded metadata. Release the Book guard before Store reads,
        // formatting or logging, so diagnostics introduce no new lock ordering.
        let (channel, snapshot) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let room = rooms.get(&room_id);
            let channel =
                channel.or_else(|| room?.selected.as_ref().map(|selected| selected.channel));
            let snapshot = room.map(|room| {
                (
                    room.selected.clone(),
                    room.held.is_some(),
                    room.sessions.clone(),
                    room.topics
                        .iter()
                        .map(|(topic, state)| (*topic, state.channel, state.priority))
                        .collect::<Vec<_>>(),
                    room.blocked.clone(),
                    room.index_wait.clone(),
                    room.waiting_source,
                    room.debt,
                    room.live_until,
                    room.fallback.clone(),
                    room.fell_back.clone(),
                )
            });
            (channel, snapshot)
        };
        let window = app.store().room_scoped_history_window(room_id);
        let cursor =
            channel.map(|channel| app.store().room_scoped_backfill_cursor(room_id, channel));
        let state = snapshot.map(|(selected, held, sessions, topics, blocked, index_wait, waiting_source, debt, live_until, fallback, fell_back)| {
            let sessions: Vec<_> = sessions.into_iter().map(|(id, (peer, capability))| {
                let capability = match capability { Capability::Unknown => "unknown", Capability::Bound => "bound", Capability::Unavailable => "unavailable" };
                (id, crate::swarm_hooks::sync_trace_hex(peer.as_bytes()), capability)
            }).collect();
            let topics: Vec<_> = topics.into_iter().map(|(topic, channel, priority)| (crate::swarm_hooks::sync_trace_hex(topic.as_bytes()), crate::swarm_hooks::sync_trace_hex(channel.as_bytes()), priority)).collect();
            let selected_channel = selected.as_ref().map(|selected| selected.channel);
            let selected = selected.map(|selected| format!(
                "session={} peer={} channel={} nonce={:?} since={} window={:?} cursor={:?} attempts={} retry_ms={} parked_ms={:?}",
                selected.session,
                crate::swarm_hooks::sync_trace_hex(selected.peer.as_bytes()),
                crate::swarm_hooks::sync_trace_hex(selected.channel.as_bytes()),
                selected.nonce, selected.since, selected.window, selected.cursor, selected.attempts,
                selected.retry_due.saturating_duration_since(now).as_millis(),
                selected.parked_since.map(|at| now.saturating_duration_since(at).as_millis()),
            ));
            (
                (selected, selected_channel, held, topics, sessions),
                (blocked, index_wait, waiting_source),
                (debt, live_until.map(|at| at.saturating_duration_since(now).as_millis()), fallback, fell_back),
            )
        });
        super::sync_trace::state(Some(room_id), channel, stage, &(window, cursor, state));
    }

    pub(super) fn wake(&self, room: RoomId) -> Arc<tokio::sync::Notify> {
        self.wakes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(room)
            .or_insert_with(|| Arc::new(tokio::sync::Notify::new()))
            .clone()
    }
    /// A new session of `peer` in `room`. A peer that served none of a
    /// channel whose pass finished with a floor left gets a round of it
    /// ([`Self::rearm`]), while rounds are left.
    pub(super) fn register(&self, room: RoomId, peer: AccountId, now: Instant) -> u64 {
        let id = self
            .serial
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .checked_add(1)
            .expect("history session id exhausted");
        {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let room = rooms.entry(room).or_insert_with(|| Room::new(now));
            room.sessions.insert(id, (peer, Capability::Unknown));
            let ran_out: Vec<_> = room
                .sources
                .iter()
                .filter(|(channel, sources)| {
                    sources.rounds < MAX_ROUNDS
                        && !sources.tried.contains(&peer)
                        && !room.rearm.contains_key(*channel)
                })
                .map(|(channel, _)| *channel)
                .collect();
            for channel in ran_out {
                room.rearm.insert(channel, id);
            }
        }
        self.wake(room).notify_waiters();
        id
    }
    pub(super) fn unregister(&self, room: RoomId, id: u64) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.sessions.remove(&id);
            room.unavailable.retain(|(session, _), _| *session != id);
            room.blocked.remove(&id);
            room.unproven.remove(&id);
            room.index_wait.remove(&id);
            room.tails_pages.retain(|(session, _), _| *session != id);
            room.walk_pages.retain(|(session, _), _| *session != id);
            // A round left by its session goes on with any.
            room.rearm.retain(|_, session| *session != id);
            for job in room.chains.values_mut() {
                if job.session == Some(id) {
                    job.session = None;
                }
            }
            for topic in room.topics.values_mut() {
                if topic.session == Some(id) {
                    topic.session = None;
                }
            }
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
                && let Some((job, mut chain)) = room.settle_selected(Instant::now())
            {
                chain.session = None;
                room.chains.insert(job, chain);
            }
            if room.all_unavailable() {
                room.fallback.extend(room.topics.keys().copied());
            }
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    /// Selects `channel` for ranged history, first by `priority`, then by
    /// when it was selected; `false` when [`MAX_TOPICS`] others wait.
    pub(super) fn select(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        priority: u8,
    ) -> Result<bool, ScopedSyncError> {
        let room_id = room;
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel))?;
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms
            .entry(room)
            .or_insert_with(|| Room::new(Instant::now()));
        if !room.topics.contains_key(&topic) && room.topics.len() >= MAX_TOPICS {
            return Ok(false);
        }
        room.serial = room
            .serial
            .checked_add(1)
            .expect("history topic serial exhausted");
        // A round for one session stays that session's.
        let session = room.topics.get(&topic).and_then(|topic| topic.session);
        room.topics.insert(
            topic,
            Topic {
                channel,
                priority,
                head_pages: 0,
                serial: room.serial,
                session,
            },
        );
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(true)
    }
    /// Puts `channel` on screen (G2): it becomes priority 0 and keeps its
    /// place ahead of every other channel; the channel shown before goes
    /// back to priority 1. Selecting it here is enough for a pass not yet
    /// under way.
    pub(super) fn show(
        &self,
        room: RoomId,
        channel: Option<RoomChannelId>,
    ) -> Result<(), ScopedRoomError> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room_state = rooms
            .entry(room)
            .or_insert_with(|| Room::new(Instant::now()));
        if let Some(before) = room_state.on_screen
            && Some(before) != channel
            && let Some(topic) = room_state
                .topics
                .values_mut()
                .find(|topic| topic.channel == before)
        {
            topic.priority = 1;
        }
        room_state.on_screen = channel;
        if let Some(channel) = channel
            && let Some(topic) = room_state
                .topics
                .values_mut()
                .find(|topic| topic.channel == channel)
        {
            topic.priority = 0;
        }
        drop(rooms);
        self.wake(room).notify_waiters();
        Ok(())
    }

    /// Notes that a join exchange just ran with `peer`'s device in `room`;
    /// the first selection of each channel then asks for the issuer's own
    /// chain, which carries the key seal (G7).
    pub(super) fn join_ran(
        &self,
        app: &Arc<HubApp>,
        room: RoomId,
        peer: AccountId,
        device: DeviceId,
        generation: u32,
        now: Instant,
    ) {
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_governance_closed();
        let on_screen = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let state = rooms.entry(room).or_insert_with(|| Room::new(now));
            state.join_hint = Some((peer, device, generation, now));
            state.on_screen
        };
        if let Some(channel) = on_screen {
            self.maybe_seal_target(app, room, channel);
        }
        self.wake(room).notify_waiters();
    }

    /// The seal target for `channel` when a join hint is live (G7): the
    /// issuer's lane is `channel_lane_basis(channel, peer)` on its device; one
    /// page of its tail segment brings the seal with it.
    fn maybe_seal_target(&self, app: &Arc<HubApp>, room: RoomId, channel: RoomChannelId) {
        let hint = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(state) = rooms.get(&room) else {
                return;
            };
            let Some((peer, device, generation, at)) = state.join_hint else {
                return;
            };
            if at.elapsed() > JOIN_HINT || state.seal_targeted.contains(&channel) {
                return;
            }
            (peer, device, generation)
        };
        let Ok(governance) = governance::state(app, room) else {
            return;
        };
        let Some(membership) = governance.channel_lane_basis(channel, hint.0) else {
            return;
        };
        // A device that opened the channel's key already needs no seal.
        if governance.channel_key_epoch(channel).is_some_and(|epoch| {
            matches!(
                super::cached_channel_epoch_key(app, &governance, channel, epoch.epoch_id),
                Ok(Some(_))
            )
        }) {
            return;
        }
        let Ok(scope) =
            derive_room_scope_id(&authoring::writer_scope(room, channel, hint.0, membership))
        else {
            return;
        };
        // M7: mark the channel only once the target is really queued; a
        // refusal (queue full, author busy, allowance spent) leaves it
        // eligible for the next selection.
        if self
            .target_chain(room, channel, scope, hint.1, hint.2, hint.0, Instant::now())
            .unwrap_or(false)
        {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(state) = rooms.get_mut(&room) {
                state.seal_targeted.insert(channel);
            }
        }
    }

    /// Queues a chain target (G3, G7) within its bounds.
    #[expect(
        clippy::too_many_arguments,
        reason = "A target names its Space, channel, lane chain, author and time."
    )]
    pub(super) fn target_chain(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        lane_scope: RoomScopeId,
        device: DeviceId,
        generation: u32,
        author: AccountId,
        now: Instant,
    ) -> Result<bool, ScopedSyncError> {
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel))?;
        let job = ChainJob {
            channel,
            topic,
            chain: index::HistoryChainRef {
                lane_scope,
                device_id: device,
                device_generation: generation,
            },
            before: None,
            within: None,
            pages_left: TARGET_PAGES,
            session: None,
            target: true,
            author: Some(author),
            since: 0,
        };
        let queued = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let state = rooms.entry(room).or_insert_with(|| Room::new(now));
            if !state.target_allowance(now) {
                false
            } else {
                state.queue_target(job, now)
            }
        };
        if queued {
            self.wake(room).notify_waiters();
        }
        Ok(queued)
    }

    /// S4: queues at most [`HOLE_CHAINS`] chain pulls, each from the anchor
    /// its floor names downward, for the chains of `channel` whose floor is
    /// still created after `since`. A chain whose floor is not anchored
    /// cannot be asked below and is left to the rounds.
    pub(super) fn hole_repairs(
        &self,
        app: &Arc<HubApp>,
        room: RoomId,
        channel: RoomChannelId,
        since: u64,
        session: u64,
        now: Instant,
    ) -> Result<usize, ScopedSyncError> {
        let store = app.store();
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel))?;
        let mut work = PASS_CHECK_WORK;
        let mut after = None;
        let mut jobs = Vec::new();
        while jobs.len() < HOLE_CHAINS {
            let chain = match index::history_next_chain(store, room, channel, after, &mut work) {
                Ok(Some(chain)) => chain,
                Ok(None) | Err(ScopedRoomError::ActionAdmissionUnavailable) => break,
                Err(error) => return Err(error.into()),
            };
            after = Some(chain);
            let Some(floor) = store
                .room_scoped_lane_floor(chain.lane_scope, chain.device_id, chain.device_generation)
                .map_err(ScopedRoomError::from)?
            else {
                continue;
            };
            if index::history_position_time(store, floor.operation_id)?
                .is_some_and(|created| created <= since)
            {
                continue;
            }
            let Some((anchor_seq, anchor_op, anchor_time)) =
                index::history_anchor_at_or_below(store, &chain.reference(), floor.seq, &mut work)?
            else {
                continue;
            };
            if anchor_seq != floor.seq || anchor_op != floor.operation_id {
                continue;
            }
            jobs.push(ChainJob {
                channel,
                topic,
                chain: chain.reference(),
                before: Some((anchor_time, anchor_op)),
                within: None,
                pages_left: HOLE_PAGES,
                session: Some(session),
                target: false,
                author: Some(chain.account_id),
                since,
            });
        }
        let queued = jobs.len();
        if jobs.is_empty() {
            return Ok(0);
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let state = rooms.entry(room).or_insert_with(|| Room::new(now));
        for job in jobs {
            state.chain_serial = state
                .chain_serial
                .checked_add(1)
                .expect("history chain serial exhausted");
            let id = state.chain_serial;
            state.chains.insert(id, job);
        }
        drop(rooms);
        self.wake(room).notify_waiters();
        Ok(queued)
    }

    /// A chain page `job` landed: requeue it when the chain still needs more
    /// and the page named where to go on; otherwise cool it down and, for a
    /// hole no peer filled, count the serving peer as tried and ask another
    /// session within the rounds.
    #[expect(
        clippy::too_many_arguments,
        reason = "A landing binds its job, session, window start, next page and size."
    )]
    pub(super) fn chain_admitted(
        &self,
        app: &Arc<HubApp>,
        room: RoomId,
        job_id: u64,
        session: u64,
        since: u64,
        next: Option<(u64, RoomOperationId)>,
        within: Option<(u64, RoomOperationId)>,
        landed: usize,
    ) -> Result<(), ScopedSyncError> {
        let store = app.store();
        let (job, peer) = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(state) = rooms.get_mut(&room) else {
                return Ok(());
            };
            let peer = state.sessions.get(&session).map(|(peer, _)| *peer);
            let Some(job) = state.running_chains.remove(&job_id) else {
                return Ok(());
            };
            (job, peer)
        };
        let filled = store
            .room_scoped_lane_floor(
                job.chain.lane_scope,
                job.chain.device_id,
                job.chain.device_generation,
            )
            .map_err(ScopedRoomError::from)?
            .and_then(|floor| {
                index::history_position_time(store, floor.operation_id)
                    .ok()
                    .flatten()
            })
            .is_some_and(|created| created <= since);
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(state) = rooms.get_mut(&room) else {
            return Ok(());
        };
        if !filled
            && landed > 0
            && job.pages_left > 1
            && let Some(next) = next
        {
            let mut next_job = job;
            next_job.before = Some(next);
            next_job.within = within;
            next_job.pages_left -= 1;
            state.chain_serial = state
                .chain_serial
                .checked_add(1)
                .expect("history chain serial exhausted");
            let id = state.chain_serial;
            state.chains.insert(id, next_job);
            drop(rooms);
            self.wake(room).notify_waiters();
            return Ok(());
        }
        let now = Instant::now();
        state.chain_cool_down.retain(|_, until| *until > now);
        state
            .chain_cool_down
            .insert(job.chain, now + TARGET_COOL_DOWN);
        if !filled && !job.target {
            state
                .sources
                .entry(job.channel)
                .or_default()
                .tried
                .extend(peer);
            state.ran_out(job.channel);
        }
        drop(rooms);
        self.wake(room).notify_waiters();
        Ok(())
    }

    /// G2: the channel's history priority: 0 on screen, 1 for a live
    /// admission since the join or unread messages, 2 for the rest.
    fn history_priority(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        channel: RoomChannelId,
    ) -> Result<u8, ScopedSyncError> {
        let (on_screen, live) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let room = rooms.get(&room_id);
            (
                room.and_then(|room| room.on_screen),
                room.and_then(|room| room.live_channel),
            )
        };
        if on_screen == Some(channel) {
            return Ok(0);
        }
        if live == Some(channel) {
            return Ok(1);
        }
        let store = app.store();
        let local = app.scoped_room_runtime.local_account_id(store)?;
        let newest = index::newest_timeline_position(store, room_id, channel)?;
        let marker = store
            .room_scoped_read_marker(local, room_id, channel)
            .map_err(ScopedRoomError::from)?;
        let unread = newest.is_some_and(|(created_at_ms, operation_id)| {
            marker.is_none_or(|marker| {
                (created_at_ms, operation_id) > (marker.created_at_ms, marker.operation_id)
            })
        });
        Ok(if unread { 1 } else { 2 })
    }

    /// Where `topic`'s writer lanes come from on this device. A channel of a
    /// windowed Space whose backfill is not done is selected here, when
    /// first asked about, unless no session can serve its pages. A channel
    /// of an `All` Space whose pass to the start is not done is selected
    /// too, its lanes staying ordinary sync's.
    pub(super) fn lane_source(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        topic: RoomScopeId,
    ) -> Result<LaneSource, ScopedSyncError> {
        // Yapps lane 2 (review 5.3): an app room is never ranged history. Opened (or
        // mirrored), ordinary sync holds every chain of its epoch from the start whatever the
        // window, so a windowed member sees the same state; not opened, its lanes wait.
        if super::app_room::is_app_room_topic(app, room_id, topic)? {
            return Ok(LaneSource::Ordinary);
        }
        let store = app.store();
        let window = store
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(room) = rooms.get(&room_id) {
                if room.all_unavailable() || room.fell_back.contains(&topic) {
                    return Ok(LaneSource::Ordinary);
                }
                if window.windowed() && room.topics.contains_key(&topic) {
                    return Ok(LaneSource::Ranged { outstanding: true });
                }
            }
        }
        if !window.windowed()
            && !store
                .room_scoped_backfill_cursors_held(room_id)
                .map_err(ScopedRoomError::from)?
        {
            return Ok(LaneSource::Ordinary);
        }
        let Some(channel) = store
            .room_scoped_known_scope(room_id, topic)
            .map_err(ScopedRoomError::from)?
            .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
            .and_then(|scope| scope.channel_id)
        else {
            return Ok(LaneSource::Ordinary);
        };
        let full = to_start(app, room_id, window);
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        if !window.windowed() {
            // Under `All`, ordinary sync holds every chain from its tip up
            // and repairs every gap above a floor while a pass a window's
            // cursor left fills below the floors beside it.
            if cursor.is_some_and(|cursor| !finished(cursor, full))
                && self.select(
                    room_id,
                    channel,
                    self.history_priority(app, room_id, channel)?,
                )?
            {
                self.maybe_seal_target(app, room_id, channel);
            }
            return Ok(LaneSource::Ordinary);
        }
        if cursor.is_some_and(|cursor| finished(cursor, full)) {
            return Ok(LaneSource::Ranged { outstanding: false });
        }
        // A channel past the selection bound still waits for its turn.
        if self.select(
            room_id,
            channel,
            self.history_priority(app, room_id, channel)?,
        )? {
            self.maybe_seal_target(app, room_id, channel);
        }
        Ok(LaneSource::Ranged { outstanding: true })
    }
    /// Whether a lane gap at a chain of `scope` (`device`, `generation`)
    /// waits for its channel's backfill rather than an ordinary repair: the
    /// backfill runs and this device holds nothing of the chain, which a
    /// repair would ask for from its start, past the window.
    pub(super) fn holds_cold(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        scope: &RoomScopeIdBody,
        device: DeviceId,
        generation: u32,
    ) -> Result<bool, ScopedSyncError> {
        if scope.kind != RoomScopeKind::WRITER_LANE {
            return Ok(false);
        }
        let Some(channel) = scope.channel_id else {
            return Ok(false);
        };
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
        if self.lane_source(app, room_id, topic)? != (LaneSource::Ranged { outstanding: true }) {
            return Ok(false);
        }
        let lane = derive_room_scope_id(scope)?;
        let store = app.store();
        let floor = store
            .room_scoped_lane_floor(lane, device, generation)
            .map_err(ScopedRoomError::from)?;
        let tip = if floor.is_none() {
            index::lane_chain_tip(store, lane, device, generation)?
        } else {
            None
        };
        let held = floor.is_none() && tip.is_none();
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::sync_trace_enabled() {
            super::sync_trace::state(
                Some(room_id),
                Some(channel),
                "history_cold_decision",
                &(
                    crate::swarm_hooks::sync_trace_hex(lane.as_bytes()),
                    crate::swarm_hooks::sync_trace_hex(device.as_bytes()),
                    generation,
                    &floor,
                    &tip,
                    held,
                ),
            );
        }
        Ok(held)
    }
    pub(super) fn cancel(&self, room: RoomId) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.selected = None;
            room.held = None;
            room.topics.clear();
            room.fallback.clear();
            room.fell_back.clear();
            room.unavailable.clear();
            room.waiting_source = None;
            room.blocked.clear();
            room.passes_first = false;
            room.stalled.clear();
            room.index_wait.clear();
            room.walk_after = None;
            room.walk_due = Some(Instant::now());
            room.generation = room.generation.wrapping_add(1);
            room.sources.clear();
            room.rearm.clear();
            room.chains.clear();
            room.running_chains.clear();
            room.chain_cool_down.clear();
            room.tails_pages.clear();
            room.walk_pages.clear();
            room.seal_targeted.clear();
            room.join_hint = None;
            room.recheck = true;
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    /// A live admission in `room`: history waits [`LIVE_QUIET`] behind it,
    /// but a stream of them that began [`LIVE_DEFER_MAX`] ago holds history
    /// back no further. Once history had a quiet second, whether it took it
    /// or had nothing to do, the next admission begins a new stream.
    pub(super) fn live(&self, room: RoomId, channel: Option<RoomChannelId>, now: Instant) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            if let Some(channel) = channel {
                room.live_channel = Some(channel);
            }
            if room
                .live_until
                .is_none_or(|until| now.saturating_duration_since(until) >= LIVE_QUIET)
            {
                room.live_since = Some(now);
            }
            let since = *room.live_since.get_or_insert(now);
            room.live_until = Some((now + LIVE_QUIET).min(since + LIVE_DEFER_MAX));
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    pub(super) fn next_due(&self, room: RoomId, id: u64, now: Instant) -> Option<Instant> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.get_mut(&room)?;
        room.replenish(now);
        if room.blocked.contains(&id) || room.index_wait.contains_key(&id) {
            return None;
        }
        // A round for this session waits to be opened.
        if room.rearm.values().any(|session| *session == id) {
            return Some(now);
        }
        if room.held.is_some()
            && room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
        {
            let ready = room.waiting_source.map_or(now, |(_, retry)| retry.max(now));
            return Some(room.live_until.map_or(ready, |live| live.max(ready)));
        }
        if let Some(selected) = &room.selected {
            return (selected.session == id).then(|| {
                selected
                    .retry_due
                    .max(room.live_until.unwrap_or(now))
                    .max(room.due(now))
            });
        }
        if room.sessions.get(&id)?.1 == Capability::Unavailable {
            return None;
        }
        if room.topics.is_empty() {
            // A mirror's walk going on, or a first look whether one is due.
            return room.walk_due;
        }
        // Every channel selected waits for another session's round, or this
        // session serves it no pages.
        if !room.topics.values().any(|topic| {
            topic.serves(id) && !room.channel_marked_unavailable(id, topic.channel, Instant::now())
        }) {
            return None;
        }
        // No page is selected yet, so nothing here may ignore live quiet:
        // `request` chooses the page and applies that page's own exemption.
        // Waking at `due` keeps the loop asleep until it can really send.
        Some(room.due(now))
    }
    /// Only successful WriterQueue ownership records a nonce/cursor/phase.
    pub(super) fn request(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        id: u64,
        queue: &WriterQueue,
        now: Instant,
    ) -> Result<bool, ScopedSyncError> {
        let window = app
            .store()
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        let full = to_start(app, room_id, window);
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Ok(false);
        };
        room.replenish(now);
        let Some((peer, capability)) = room.sessions.get(&id).copied() else {
            return Ok(false);
        };
        let selected_exempt = room
            .selected
            .as_ref()
            .is_some_and(|selected| selected.exempt_live());
        if capability == Capability::Unavailable
            || room.blocked.contains(&id)
            || room.due_for(now, selected_exempt) > now
        {
            return Ok(false);
        }
        if let Some(selected) = room.selected.as_ref() {
            if selected.session != id || room.held.is_some() || selected.retry_due > now {
                return Ok(false);
            }
            // M7: a peer that never answers keeps no request of the channel.
            if selected.attempts >= MAX_UNANSWERED {
                let (channel, topic) = (selected.channel, selected.topic);
                room.give_up_channel(id, channel, topic, now);
                drop(rooms);
                self.wake(room_id).notify_waiters();
                return Ok(false);
            }
            if let Err(error) =
                super::index::require_scope_permission_fresh(app.store(), room_id, selected.channel)
            {
                if matches!(error, ScopedRoomError::Pending { .. }) {
                    room.index_wait.insert(id, selected.channel);
                    #[cfg(feature = "swarm-hooks")]
                    {
                        let channel = selected.channel;
                        let nonce = selected.nonce;
                        drop(rooms);
                        super::sync_trace::state(
                            Some(room_id),
                            Some(channel),
                            "history_request_index_wait",
                            &(id, nonce, &error),
                        );
                    }
                    return Ok(false);
                }
                return Err(error.into());
            }
            let cursor = app
                .store()
                .room_scoped_backfill_cursor(room_id, selected.channel)
                .map_err(ScopedRoomError::from)?;
            let local = app.scoped_room_runtime.local_account_id(app.store())?;
            let state = governance::state(app, room_id)?;
            let from = objects::channel_objects_from(app, room_id, local, selected.channel)?;
            if window != selected.window
                || (selected.chain.is_none() && cursor != selected.cursor)
                || full != selected.full
                || !history_readable(&state, local, selected.channel)
                || from.is_none_or(|from| from > selected.since)
            {
                room.settle_selected(now);
                return Ok(false);
            }
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                    topic: selected.topic,
                    since_ms: selected.since,
                    before: selected.before(),
                    max_ops: selected.max_ops,
                    ext: RoomScopedHistoryExt {
                        request_nonce: Some(selected.nonce),
                        order: Some(selected.order()),
                        within: selected.within(),
                        chain: selected.chain,
                        ..Default::default()
                    },
                }),
            };
            if !queue.enqueue_bulk(frame)? {
                room.blocked.insert(id);
                return Ok(false);
            }
            let selected = room.selected.as_mut().expect("owned request");
            selected.attempts = selected.attempts.saturating_add(1);
            selected.retry_due = now + Duration::from_secs(15);
            return Ok(true);
        }
        if room.topics.is_empty() && room.chains.is_empty() {
            return Ok(false);
        }
        let local = app.scoped_room_runtime.local_account_id(app.store())?;
        let state = governance::state(app, room_id)?;
        // M4: whether the asked peer reads a channel belongs to this session,
        // not to the job. A job this peer cannot serve stays for a session
        // that can; it goes only once the local account no longer reads the
        // channel (picked here so the arms below drop it).
        let askable = |channel: RoomChannelId| {
            history_readable(&state, peer, channel) || !history_readable(&state, local, channel)
        };
        let topic_job = room
            .topics
            .iter()
            .filter(|(_, job)| {
                job.serves(id)
                    && askable(job.channel)
                    && !room.channel_marked_unavailable(id, job.channel, Instant::now())
            })
            .min_by_key(|(_, job)| {
                let quota = if Some(job.channel) == room.on_screen {
                    8
                } else {
                    2
                };
                (u8::from(job.head_pages >= quota), job.priority, job.serial)
            })
            .map(|(topic, job)| (*topic, job.channel));
        let topic_finished = match topic_job {
            Some((_, channel)) => app
                .store()
                .room_scoped_backfill_cursor(room_id, channel)
                .map_err(ScopedRoomError::from)?
                .is_some_and(|cursor| finished(cursor, full)),
            None => true,
        };
        let head_waiting = !topic_finished
            && room.topics.values().any(|job| {
                job.priority == 0
                    && job.head_pages < 8
                    && job.serves(id)
                    && askable(job.channel)
                    && !room.channel_marked_unavailable(id, job.channel, Instant::now())
            });
        // G3/G7 targets keep their priority. A hole repair waits behind the
        // open channel's head pages, then goes before every other page --
        // unless a chain's pull just got stuck, or this session's peer refused
        // one and has served no page yet.
        let chains_wait = room.unproven.contains(&id)
            || (room.passes_first
                && room.pass_waits(now, |peer, channel| history_readable(&state, peer, channel)));
        let chain_job = room
            .chains
            .iter()
            .filter(|(_, job)| {
                !chains_wait
                    && job.session.is_none_or(|session| session == id)
                    && (job.target || !head_waiting)
                    && askable(job.channel)
            })
            .min_by_key(|(id, job)| (u8::from(!job.target), **id))
            .map(|(id, job)| (*id, job.clone()));
        if let Some((job_id, job)) = chain_job {
            if job.target && !room.target_allowance(now) {
                return Ok(false);
            }
            if let Err(error) =
                super::index::require_scope_permission_fresh(app.store(), room_id, job.channel)
            {
                if matches!(error, ScopedRoomError::Pending { .. }) {
                    room.index_wait.insert(id, job.channel);
                    return Ok(false);
                }
                return Err(error.into());
            }
            if !history_readable(&state, local, job.channel) {
                room.chains.remove(&job_id);
                return Ok(false);
            }
            let Some(entitlement) =
                objects::channel_objects_from(app, room_id, local, job.channel)?
            else {
                room.chains.remove(&job_id);
                return Ok(false);
            };
            let since = job.since.max(entitlement);
            let mut nonce = [0; 16];
            OsEntropy
                .fill(&mut nonce)
                .map_err(|_| ScopedSyncError::Protocol("history nonce entropy unavailable"))?;
            if nonce == [0; 16] {
                nonce[0] = 1;
            }
            let selected = Outstanding {
                session: id,
                peer,
                topic: job.topic,
                channel: job.channel,
                window,
                cursor: None,
                since,
                nonce,
                max_ops: PAGE_OPS,
                full,
                phase: RoomScopedBackfillPhase::Walk,
                chain: Some((
                    job.chain.lane_scope,
                    job.chain.device_id,
                    job.chain.device_generation,
                )),
                chain_before: job.before,
                chain_within: job.within,
                job: Some(job_id),
                target: job.target,
                open_head: false,
                retry_due: now + Duration::from_secs(15),
                attempts: 1,
                parked_since: None,
            };
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                    topic: job.topic,
                    since_ms: since,
                    before: selected.before(),
                    max_ops: selected.max_ops,
                    ext: RoomScopedHistoryExt {
                        request_nonce: Some(nonce),
                        order: Some(1),
                        within: selected.within(),
                        chain: selected.chain,
                        ..Default::default()
                    },
                }),
            };
            if !queue.enqueue_bulk(frame)? {
                room.blocked.insert(id);
                return Ok(false);
            }
            room.chains.remove(&job_id);
            room.running_chains.insert(job_id, job);
            room.selected = Some(selected);
            room.passes_first = false;
            return Ok(true);
        }
        let Some((topic, channel)) = topic_job else {
            return Ok(false);
        };
        let open_head = Some(channel) == room.on_screen;
        if let Err(error) =
            super::index::require_scope_permission_fresh(app.store(), room_id, channel)
        {
            if matches!(error, ScopedRoomError::Pending { .. }) {
                room.index_wait.insert(id, channel);
                return Ok(false);
            }
            return Err(error.into());
        }
        if !history_readable(&state, local, channel) {
            room.topics.remove(&topic);
            return Ok(false);
        }
        let cursor = app
            .store()
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        if cursor.is_some_and(|cursor| finished(cursor, full)) {
            room.topics.remove(&topic);
            return Ok(false);
        }
        let Some(entitlement) = objects::channel_objects_from(app, room_id, local, channel)? else {
            room.topics.remove(&topic);
            return Ok(false);
        };
        // A mirror asks from each chain's start; the entitlement still
        // bounds what it reads.
        let since = if full {
            entitlement
        } else {
            window.since_ms.max(entitlement)
        };
        let mut nonce = [0; 16];
        OsEntropy
            .fill(&mut nonce)
            .map_err(|_| ScopedSyncError::Protocol("history nonce entropy unavailable"))?;
        if nonce == [0; 16] {
            nonce[0] = 1;
        }
        let phase = cursor
            .filter(|cursor| cursor.full == full)
            .map_or(RoomScopedBackfillPhase::Walk, |cursor| cursor.phase);
        if phase == RoomScopedBackfillPhase::Tails {
            if !room.tails_page(id, channel) {
                // A peer cycling tails seeds ends its turn; another session
                // gets the channel after the mark expires.
                room.give_up_channel(id, channel, topic, now);
                drop(rooms);
                self.wake(room_id).notify_waiters();
                return Ok(false);
            }
        } else {
            room.tails_pages
                .retain(|(_, tail_channel), _| *tail_channel != channel);
        }
        let selected = Outstanding {
            session: id,
            peer,
            topic,
            channel,
            window,
            cursor,
            since,
            nonce,
            max_ops: PAGE_OPS,
            full,
            phase,
            chain: None,
            chain_before: None,
            chain_within: None,
            job: None,
            target: false,
            open_head: open_head && phase == RoomScopedBackfillPhase::Walk,
            retry_due: now + Duration::from_secs(15),
            attempts: 1,
            parked_since: None,
        };
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                topic,
                since_ms: since,
                before: selected.before(),
                max_ops: selected.max_ops,
                ext: RoomScopedHistoryExt {
                    request_nonce: Some(nonce),
                    order: Some(selected.order()),
                    within: selected.within(),
                    ..Default::default()
                },
            }),
        };
        if !queue.enqueue_bulk(frame)? {
            room.blocked.insert(id);
            return Ok(false);
        }
        room.selected = Some(selected);
        Ok(true)
    }
    /// An owned bounded canonical page consumes the shared Space byte debt.
    /// `not_understood` names the operations its read left out.
    pub(super) fn receive(
        &self,
        room_id: RoomId,
        id: u64,
        page: RoomScopedHistoryPage,
        not_understood: Vec<RoomOperationId>,
        now: Instant,
    ) -> Result<bool, ScopedSyncError> {
        // The page moves into its frame to be measured and back out: a page
        // can be a full session batch, so it is never copied.
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPage(page),
        };
        let bytes = encode_canonical_body(&frame)?.len() as u64;
        let RoomScopedFrameKind::HistoryPage(page) = frame.kind else {
            unreachable!("the frame was built from a history page");
        };
        // The probe's per-page seed time: the lowest created time among the
        // page's seeds, before the page moves into its hold.
        #[cfg(feature = "swarm-hooks")]
        let lowest_seed_ms = page
            .floors
            .as_slice()
            .iter()
            .filter_map(|floor| {
                page.operations
                    .as_slice()
                    .iter()
                    .find(|operation| operation.unsigned.operation_id == floor.operation_id)
                    .map(|operation| operation.unsigned.id_body.created_at_ms)
            })
            .min();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Ok(false);
        };
        let Some(selected) = room.selected.as_ref() else {
            return Ok(false);
        };
        if selected.session != id || selected.topic != page.topic {
            return Ok(false);
        }
        if page.ext.request_nonce != Some(selected.nonce) || room.held.is_some() {
            return Ok(false);
        }
        #[cfg(feature = "swarm-hooks")]
        let walk_page = selected.chain.is_none() && selected.phase == RoomScopedBackfillPhase::Walk;
        let target = selected.target;
        let channel = selected.channel;
        let topic = selected.topic;
        let small_walk = selected.chain.is_none()
            && selected.phase == RoomScopedBackfillPhase::Walk
            && page.operations.len() < WALK_FULL_PAGE_OPS;
        if small_walk && !room.walk_page(id, channel) {
            // M8: a peer serving one or two operations a page is cycling the
            // walk instead of serving it; another session may serve it later.
            room.give_up_channel(id, channel, topic, now);
            drop(rooms);
            self.wake(room_id).notify_waiters();
            return Ok(false);
        }
        room.replenish(now);
        room.debt = room.debt.saturating_add(bytes);
        if target {
            room.target_minute.1 = room.target_minute.1.saturating_add(bytes);
        }
        if let Some((_, capability)) = room.sessions.get_mut(&id) {
            *capability = Capability::Bound;
            room.unproven.remove(&id);
        }
        room.held = Some(HeldPage {
            page,
            not_understood,
        });
        room.waiting_source = None;
        drop(rooms);
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_history_page(bytes, if walk_page { lowest_seed_ms } else { None });
        self.wake(room_id).notify_waiters();
        Ok(true)
    }
    pub(super) fn take_ready(
        &self,
        room_id: RoomId,
        id: u64,
        now: Instant,
    ) -> Option<(Outstanding, HeldPage)> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.get_mut(&room_id)?;
        if room.waiting_source.is_some_and(|(_, retry)| retry > now) {
            return None;
        }
        let selected = room.selected.as_ref()?;
        if room.live_until.is_some_and(|live| live > now) && !selected.exempt_live() {
            return None;
        }
        if selected.session != id {
            return None;
        }
        Some((selected.clone(), room.held.take()?))
    }
    pub(super) fn settled(
        &self,
        room_id: RoomId,
        id: u64,
        nonce: [u8; 16],
        complete: bool,
        seeds: &[RoomScopedHistoryFloor],
    ) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id)
            && room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id && selected.nonce == nonce)
        {
            let selected = room.selected.take().expect("matched request");
            room.held = None;
            room.waiting_source = None;
            if selected.chain.is_none() {
                room.stalled.remove(&selected.channel);
            }
            // M1: a chain job settled without landing (its window changed)
            // leaves `running_chains` and cools down with its chain.
            if let Some(job_id) = selected.job
                && let Some(job) = room.running_chains.remove(&job_id)
            {
                room.chain_cool_down
                    .insert(job.chain, Instant::now() + TARGET_COOL_DOWN);
            }
            if selected.chain.is_none() && selected.phase == RoomScopedBackfillPhase::Tails {
                let chains: Vec<_> = seeds.iter().map(|seed| seed.chain).collect();
                room.landed_tails(selected.session, selected.channel, &chains);
            }
            if selected.chain.is_none()
                && selected.phase == RoomScopedBackfillPhase::Walk
                && let Some(topic) = room.topics.get_mut(&selected.topic)
            {
                topic.head_pages = topic.head_pages.saturating_add(1);
            }
            if complete && selected.chain.is_none() {
                room.topics.remove(&selected.topic);
                #[cfg(feature = "swarm-hooks")]
                crate::swarm_hooks::note_pass_done();
            }
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
    /// A channel's pass, whose last page session `id` served, finished.
    /// Reads at most [`PASS_CHECK_WORK`] rows; a channel too large to check
    /// is taken as floored.
    /// When a chain is still held from a floor created after the window's
    /// start (or any floor, for a pass to the start), the channel has holes:
    /// up to [`HOLE_CHAINS`] chain pulls are queued from the floor downward.
    /// A chain no peer could fill counts the serving peer as tried and asks
    /// another session within [`MAX_ROUNDS`] ([`Room::ran_out`],
    /// [`Self::rearm`]).
    /// Whether a finished pass must look for holes below its floors: a
    /// channel found floored, or one whose check the work bound ended (it
    /// cannot prove the channel whole, so it is taken as floored).
    fn pass_may_have_holes(floored: Option<bool>) -> bool {
        floored != Some(false)
    }

    pub(super) fn finished_pass(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        channel: RoomChannelId,
        id: u64,
        since: u64,
    ) -> Result<(), ScopedSyncError> {
        let store = app.store();
        let window = store
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        let full = to_start(app, room_id, window);
        let finished = if full {
            match cursor {
                Some(cursor) => cursor.full && cursor.done,
                None => !window.windowed(),
            }
        } else {
            cursor.is_some_and(|cursor| cursor.done && !cursor.full)
        };
        if !finished {
            return Ok(());
        }
        let above = if full { None } else { Some(since) };
        let mut work = PASS_CHECK_WORK;
        let holds_none = match index::history_next_chain(store, room_id, channel, None, &mut work) {
            Ok(chain) => chain.is_none(),
            Err(ScopedRoomError::ActionAdmissionUnavailable) => false,
            Err(error) => return Err(error.into()),
        };
        let floored = Self::pass_may_have_holes(index::channel_floored(
            store,
            room_id,
            channel,
            above,
            PASS_CHECK_WORK,
        )?);
        if !holds_none && !floored {
            return Ok(());
        }
        let queued = self.hole_repairs(
            app,
            room_id,
            channel,
            if full { 0 } else { since },
            id,
            Instant::now(),
        )?;
        if queued > 0 {
            return Ok(());
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms
            .entry(room_id)
            .or_insert_with(|| Room::new(Instant::now()));
        let peer = room.sessions.get(&id).map(|(peer, _)| *peer);
        room.sources.entry(channel).or_default().tried.extend(peer);
        room.ran_out(channel);
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(())
    }
    /// Opens each round waiting in `room_id` ([`Room::rearm`]): a channel
    /// whose pass is still done goes again from its start (a window's pass
    /// from the window's) for that session alone. A session gone by then
    /// leaves the round to any.
    pub(super) fn rearm(&self, app: &Arc<HubApp>, room_id: RoomId) -> Result<(), ScopedSyncError> {
        let (pending, generation) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(room) = rooms.get(&room_id) else {
                return Ok(());
            };
            if room.rearm.is_empty() {
                return Ok(());
            }
            let pending: Vec<_> = room
                .rearm
                .iter()
                .map(|(channel, id)| (*channel, *id))
                .collect();
            (pending, room.generation)
        };
        let store = app.store();
        let window = store
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        let full = to_start(app, room_id, window);
        let restart = RoomScopedBackfillCursor {
            before: None,
            done: false,
            full,
            within: None,
            phase: hub_store::RoomScopedBackfillPhase::Walk,
        };
        let mut opened = Vec::new();
        for (channel, id) in pending {
            let cursor = store
                .room_scoped_backfill_cursor(room_id, channel)
                .map_err(ScopedRoomError::from)?;
            // Only a round of the pass this device runs now reopens.
            let finished = match cursor {
                Some(cursor) => cursor.full == full && cursor.done,
                None => !window.windowed(),
            };
            let reopened = finished
                && store
                    .compare_and_put_room_scoped_backfill_cursor(
                        room_id, channel, window, cursor, restart,
                    )
                    .map_err(ScopedRoomError::from)?;
            let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
            opened.push((channel, id, topic, reopened));
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Ok(());
        };
        if room.generation != generation {
            return Ok(());
        }
        for (channel, id, topic, reopened) in opened {
            if room.rearm.get(&channel) != Some(&id) {
                continue;
            }
            room.rearm.remove(&channel);
            if !reopened {
                continue;
            }
            let sources = room.sources.entry(channel).or_default();
            sources.rounds = sources.rounds.saturating_add(1);
            let session = room.sessions.get(&id).map(|(peer, _)| (id, *peer));
            if let Some((_, peer)) = session {
                sources.tried.insert(peer);
            }
            room.serial = room
                .serial
                .checked_add(1)
                .expect("history topic serial exhausted");
            room.topics.insert(
                topic,
                Topic {
                    channel,
                    priority: 2,
                    head_pages: 0,
                    serial: room.serial,
                    session: session.map(|(id, _)| id),
                },
            );
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(())
    }
    /// Holds `page`, which cannot land yet, until its sources move or
    /// [`PARK_RETRY`] passes. A page that kept failing for [`PARK_GIVE_UP`]
    /// gives its session up for ranged history instead. `why` is what it
    /// waits on, logged once per page.
    pub(super) fn park(
        &self,
        app: &HubApp,
        room_id: RoomId,
        request: &Outstanding,
        page: HeldPage,
        now: Instant,
        why: &dyn std::fmt::Debug,
    ) -> Result<(), ScopedSyncError> {
        let revision = app
            .store()
            .room_scoped_revision(room_id)
            .map_err(ScopedRoomError::from)?;
        let authority = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut give_up = false;
        if let Some(room) = rooms.get_mut(&room_id)
            && let Some(selected) = room.selected.as_mut().filter(|selected| {
                selected.session == request.session && selected.nonce == request.nonce
            })
        {
            if selected.parked_since.is_none() {
                tracing::debug!(
                    room = %crate::latency_trace::Short(room_id.as_bytes()),
                    peer = %crate::latency_trace::Short(request.peer.as_bytes()),
                    channel = %crate::latency_trace::Short(request.channel.as_bytes()),
                    phase = ?request.phase,
                    chain_pull = request.chain.is_some(),
                    operations = page.page.operations.len(),
                    ?why,
                    "ranged history: a page waits"
                );
            }
            let since = *selected.parked_since.get_or_insert(now);
            if selected.chain.is_none() {
                room.stalled.entry(selected.channel).or_insert(since);
            }
            if now.saturating_duration_since(since) >= PARK_GIVE_UP {
                give_up = true;
            } else {
                room.held = Some(page);
                room.waiting_source = Some(((revision, authority), now + PARK_RETRY));
            }
        }
        drop(rooms);
        if give_up {
            self.unsupported_channel(room_id, request.session, request.channel, request.topic);
        }
        #[cfg(feature = "swarm-hooks")]
        self.trace_state(
            app,
            room_id,
            Some(request.channel),
            if give_up {
                "history_park_give_up"
            } else {
                "history_park"
            },
        );
        Ok(())
    }
    pub(super) fn source_event(
        &self,
        app: &HubApp,
        room_id: RoomId,
    ) -> Result<(), ScopedSyncError> {
        let revision = app
            .store()
            .room_scoped_revision(room_id)
            .map_err(ScopedRoomError::from)?;
        let authority = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        if let Some(room) = rooms.get_mut(&room_id)
            && room
                .waiting_source
                .is_some_and(|(fence, _)| fence != (revision, authority))
        {
            room.waiting_source = None;
            changed = true;
        }
        drop(rooms);
        if changed {
            self.wake(room_id).notify_waiters();
            #[cfg(feature = "swarm-hooks")]
            self.trace_state(app, room_id, None, "history_source_changed");
        }
        Ok(())
    }
    pub(super) fn index_room_ready(&self, app: &HubApp, room_id: RoomId) {
        let candidates = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            rooms
                .get(&room_id)
                .map(|room| {
                    room.index_wait
                        .values()
                        .copied()
                        .chain(
                            room.selected
                                .as_ref()
                                .filter(|_| room.waiting_source.is_some())
                                .map(|selected| selected.channel),
                        )
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default()
        };
        let ready = candidates
            .into_iter()
            .filter(|channel| {
                super::index::require_scope_permission_fresh(app.store(), room_id, *channel).is_ok()
            })
            .collect();
        self.index_ready_event(room_id, &ready);
    }
    pub(super) fn index_ready_event(&self, room_id: RoomId, channels: &BTreeSet<RoomChannelId>) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        if let Some(room) = rooms.get_mut(&room_id) {
            room.index_wait.retain(|_, channel| {
                let touched = channels.contains(channel);
                changed |= touched;
                !touched
            });
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| channels.contains(&selected.channel))
                && room.waiting_source.is_some()
            {
                room.waiting_source = None;
                changed = true;
            }
        }
        drop(rooms);
        if changed {
            self.wake(room_id).notify_waiters();
            #[cfg(feature = "swarm-hooks")]
            super::sync_trace::state(Some(room_id), None, "history_index_ready", &channels);
        }
    }
    /// Test-only (M7): the channels with a queued target.
    #[cfg(test)]
    pub(super) fn target_channels_for_test(&self, room: RoomId) -> Vec<RoomChannelId> {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room)
            .map(|state| {
                state
                    .chains
                    .values()
                    .filter(|job| job.target)
                    .map(|job| job.channel)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Test-only (M4): queues a hole repair of `chain` in `channel` for any
    /// session, as [`Self::hole_repairs`] leaves one whose session ended.
    #[cfg(test)]
    pub(super) fn queue_hole_for_test(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        chain: index::HistoryChainRef,
        author: AccountId,
        now: Instant,
    ) -> Result<(), ScopedSyncError> {
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel))?;
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let state = rooms.entry(room).or_insert_with(|| Room::new(now));
        state.chain_serial = state.chain_serial.checked_add(1).expect("test serial");
        state.chains.insert(
            state.chain_serial,
            ChainJob {
                channel,
                topic,
                chain,
                before: None,
                within: None,
                pages_left: HOLE_PAGES,
                session: None,
                target: false,
                author: Some(author),
                since: 0,
            },
        );
        Ok(())
    }

    /// Test-only (M4): the channels with a queued hole repair.
    #[cfg(test)]
    pub(super) fn hole_channels_for_test(&self, room: RoomId) -> Vec<RoomChannelId> {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room)
            .map(|state| {
                state
                    .chains
                    .values()
                    .filter(|job| !job.target)
                    .map(|job| job.channel)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Test-only (M7): frees the target queue, as if every target had landed.
    #[cfg(test)]
    pub(super) fn drop_queued_targets_for_test(&self, room: RoomId) {
        if let Some(state) = self
            .rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&room)
        {
            state.chains.retain(|_, job| !job.target);
        }
    }

    /// Whether `room_id` has no ranged history to drive: nothing selected,
    /// asked for or handed to the fallback.
    pub(super) fn idle(&self, room_id: RoomId) -> bool {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .is_none_or(|room| {
                room.topics.is_empty()
                    && room.selected.is_none()
                    && room.fallback.is_empty()
                    && room.rearm.is_empty()
                    && room.chains.is_empty()
                    && room.running_chains.is_empty()
            })
    }
    /// Whether session `id`'s request waits for room in its writer queue.
    pub(super) fn waits_for_capacity(&self, room_id: RoomId, id: u64) -> bool {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .is_some_and(|room| room.blocked.contains(&id))
    }
    pub(super) fn unblocked(&self, room_id: RoomId, id: u64) {
        if let Some(room) = self
            .rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&room_id)
        {
            room.blocked.remove(&id);
        }
    }
    /// M8: session `id` serves `channel` (`topic`) no ranged history: its
    /// request goes to another session, or once none is left to the
    /// full-history fallback; the session goes on with other channels.
    pub(super) fn unsupported_channel(
        &self,
        room_id: RoomId,
        id: u64,
        channel: RoomChannelId,
        topic: RoomScopeId,
    ) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id) {
            room.give_up_channel(id, channel, topic, Instant::now());
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
    /// Session `id`'s peer answered a history pull with `Unsupported`, which
    /// names neither the pull nor a reason. Asked for one chain, the peer
    /// does not serve that chain ([`Room::refuse_chain`]); asked for a
    /// channel's page after it served others, that channel. A peer that never
    /// served a page and refuses a channel's serves the Space none: its
    /// session is given up for ranged history.
    pub(super) fn unsupported(&self, room_id: RoomId, id: u64) {
        let now = Instant::now();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id) {
            let bound = room
                .sessions
                .get(&id)
                .is_some_and(|(_, capability)| *capability == Capability::Bound);
            let asked = room
                .selected
                .as_ref()
                .filter(|selected| selected.session == id)
                .map(|selected| (selected.channel, selected.topic, selected.chain.is_some()));
            let answered = match asked {
                Some((_, _, true)) => {
                    room.refuse_chain(id, now);
                    true
                }
                Some((channel, topic, false)) if bound => {
                    room.give_up_channel(id, channel, topic, now);
                    true
                }
                _ => false,
            };
            if answered {
                drop(rooms);
                self.wake(room_id).notify_waiters();
                return;
            }
            if let Some((_, capability)) = room.sessions.get_mut(&id) {
                *capability = Capability::Unavailable;
            }
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
            {
                if let Some(job) = room.selected.as_ref().and_then(|selected| selected.job)
                    && let Some(mut chain) = room.running_chains.remove(&job)
                {
                    chain.session = None;
                    room.chains.insert(job, chain);
                }
                room.selected = None;
                room.held = None;
                room.waiting_source = None;
            }
            let orphaned: Vec<(u64, ChainJob)> = room
                .running_chains
                .iter()
                .filter(|(job, _)| {
                    room.selected
                        .as_ref()
                        .is_none_or(|selected| selected.job != Some(**job))
                })
                .map(|(id, job)| (*id, job.clone()))
                .collect();
            for (id, mut job) in orphaned {
                if job.session == Some(id) {
                    job.session = None;
                    room.chains.insert(id, job);
                }
            }
            if room.all_unavailable() {
                room.fallback.extend(room.topics.keys().copied());
            }
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
    pub(super) fn fallback(&self, room_id: RoomId) -> Vec<RoomScopeId> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Vec::new();
        };
        // M8: a topic falls back once no session serves its channel.
        let channels: BTreeMap<RoomScopeId, Option<RoomChannelId>> = room
            .fallback
            .iter()
            .map(|topic| (*topic, room.topics.get(topic).map(|job| job.channel)))
            .collect();
        let (topics, recovered): (Vec<_>, Vec<_>) =
            channels.into_iter().partition(|(_, channel)| {
                room.all_unavailable()
                    || channel.is_some_and(|channel| {
                        room.channel_unavailable(channel, Instant::now())
                            || room.channel_stalled(channel, Instant::now())
                    })
            });
        room.fallback.clear();
        let topics: Vec<RoomScopeId> = topics.into_iter().map(|(topic, _)| topic).collect();
        for topic in &topics {
            tracing::debug!(
                room = %crate::latency_trace::Short(room_id.as_bytes()),
                topic = %crate::latency_trace::Short(topic.as_bytes()),
                "ranged history: a channel falls back to full-history pulls"
            );
            if let Some(job) = room.topics.remove(topic) {
                room.stalled.remove(&job.channel);
            }
            room.fell_back.insert(*topic);
        }
        // S9: a channel whose marks expired may take ranged history again.
        for (topic, _) in recovered {
            room.fell_back.remove(&topic);
        }
        topics
    }
    /// A pass to the start's walk of its Space's channels: while this
    /// device mirrors the windowed `room_id`, or holds it under `All` with a
    /// window's cursors left, and no channel is selected, the readable
    /// channels after the walk's position whose pass to the start is not
    /// done, at most [`MAX_TOPICS`], are selected behind every channel asked
    /// about. The walk goes on as they complete and ends past the last
    /// channel; [`Self::cancel`] starts it again. A Space with neither ends
    /// it at once. One cursor read per channel passed, once per walk. The
    /// first walk, and the first after each cancel, also finds the mirrored
    /// channels whose pass is done with a floor left, at most
    /// [`RECHECK_CHANNELS`] a step, and has a round asked for each
    /// ([`Room::ran_out`]).
    pub(super) fn mirror_walk(&self, app: &Arc<HubApp>, room_id: RoomId) {
        let now = Instant::now();
        let (after, generation, recheck) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(room) = rooms.get(&room_id) else {
                return;
            };
            if room.walk_due.is_none_or(|due| due > now)
                || !room.topics.is_empty()
                || room.selected.is_some()
                || room.all_unavailable()
            {
                return;
            }
            (room.walk_after, room.generation, room.recheck)
        };
        let walked = mirror_channels_after(app, room_id, after, recheck);
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return;
        };
        if room.generation != generation {
            return;
        }
        let channels = match walked {
            Ok(Some(step)) => {
                room.walk_after = step.last;
                if step.channels.is_empty() && !step.more {
                    room.walk_due = None;
                    room.recheck = false;
                }
                for channel in step.floored {
                    room.ran_out(channel);
                }
                step.channels
            }
            Ok(None) => {
                room.walk_due = None;
                room.recheck = false;
                return;
            }
            Err(error) => {
                tracing::debug!(?error, "mirror history walk deferred");
                room.walk_due = Some(now + PARK_RETRY);
                return;
            }
        };
        for (topic, channel) in channels {
            if room.fell_back.contains(&topic) {
                continue;
            }
            room.serial = room
                .serial
                .checked_add(1)
                .expect("history topic serial exhausted");
            room.topics.insert(
                topic,
                Topic {
                    channel,
                    priority: 2,
                    head_pages: 0,
                    serial: room.serial,
                    session: None,
                },
            );
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
}

/// One step of a mirror's walk.
struct MirrorWalkStep {
    /// The last channel it inspected.
    last: Option<RoomChannelId>,
    /// The channels, with their topics, it selects.
    channels: Vec<(RoomScopeId, RoomChannelId)>,
    /// The channels whose pass is done with a floor left.
    floored: Vec<RoomChannelId>,
    /// It stopped before the last channel.
    more: bool,
}

/// The next readable channels of `room_id` after `after` whose pass to the
/// start is not done, at most [`MAX_TOPICS`]: of a mirrored, windowed Space
/// every such channel, and of an `All` Space those a window's pass left a
/// cursor on. With `recheck`, a mirrored windowed Space's channels whose
/// pass is done are checked for a floor left too, at most
/// [`RECHECK_CHANNELS`]. `None` when this device neither mirrors the
/// windowed Space nor keeps a cursor of the `All` one, which ordinary sync
/// holds whole.
fn mirror_channels_after(
    app: &Arc<HubApp>,
    room_id: RoomId,
    after: Option<RoomChannelId>,
    recheck: bool,
) -> Result<Option<MirrorWalkStep>, ScopedSyncError> {
    let store = app.store();
    let windowed = store
        .room_scoped_history_window(room_id)
        .map_err(ScopedRoomError::from)?
        .windowed();
    let passes = if windowed {
        app.scoped_rooms().is_mirrored(room_id)
    } else {
        store
            .room_scoped_backfill_cursors_held(room_id)
            .map_err(ScopedRoomError::from)?
    };
    if !passes {
        return Ok(None);
    }
    let local = app.scoped_room_runtime.local_account_id(store)?;
    let state = governance::state(app, room_id)?;
    let mut step = MirrorWalkStep {
        last: after,
        channels: Vec::new(),
        floored: Vec::new(),
        more: false,
    };
    let mut checked = 0;
    for (channel, _) in state.channels_after(after) {
        if step.channels.len() == MAX_TOPICS || checked == RECHECK_CHANNELS {
            step.more = true;
            break;
        }
        step.last = Some(channel);
        if !history_readable(&state, local, channel) {
            continue;
        }
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        let done = match cursor {
            Some(cursor) => finished(cursor, true),
            // Under `All`, a channel no window's pass reached holds no floor.
            None => !windowed,
        };
        if done {
            if recheck && windowed {
                checked += 1;
                if index::channel_floored(store, room_id, channel, None, PASS_CHECK_WORK)?
                    == Some(true)
                {
                    step.floored.push(channel);
                }
            }
            continue;
        }
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
        step.channels.push((topic, channel));
    }
    Ok(Some(step))
}

/// A matched page as this device admits it: the runs it can link, and the
/// commit context binding them to the request's window and cursor.
pub(super) struct AdmissiblePage {
    pub(super) operations: Vec<SignedRoomScopedOperation>,
    pub(super) context: hub_store::RoomScopedHistoryAdmissionContext,
}

/// One chain's run in a page: positions `first..=last` of the page's
/// operations, each linking to the one before.
struct Run {
    scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
    first: usize,
    last: usize,
    seed: Option<hub_core::room_scoped_session::RoomScopedHistoryFloor>,
}

/// Whether a run below `floor` reaches the floor's position, if at all, by
/// the floor's own link: the floor's previous operation just below it, and
/// the floor's operation there. A run that does not -- another branch, as an
/// honest peer holding a fork may serve -- cannot close the floor.
fn closes_exactly(
    operations: &[SignedRoomScopedOperation],
    run: &Run,
    floor: hub_store::RoomScopedLaneFloor,
) -> bool {
    let first = operations[run.first].unsigned.id_body.author_seq;
    let Some(previous) = usize::try_from(floor.seq - 1 - first)
        .ok()
        .and_then(|below| run.first.checked_add(below))
        .filter(|position| *position <= run.last)
    else {
        return true;
    };
    let at_floor = previous + 1;
    operations[previous].unsigned.operation_id == floor.previous
        && (at_floor > run.last || operations[at_floor].unsigned.operation_id == floor.operation_id)
}

/// Where a run below its chain's floor goes on within the chain's lower
/// segment `lower`: the page position of its first operation this device
/// does not hold -- past the run's end when it holds them all -- once that
/// operation rests on a held position within the segment, at most one past
/// its top: the top's next link, or another branch the page goes on along.
/// `None` when it does not: the run starts below the segment's start or past
/// the position after its top, or rests on nothing held. At most one row
/// read per operation of the run.
fn lower_link(
    store: &hub_store::Store,
    operations: &[SignedRoomScopedOperation],
    run: &Run,
    lower: hub_store::RoomScopedLowerSegment,
) -> Result<Option<usize>, ScopedSyncError> {
    let next = lower.top_seq.saturating_add(1);
    let first = operations[run.first].unsigned.id_body.author_seq;
    if first < lower.start() || first > next {
        return Ok(None);
    }
    let held = |operation_id| {
        store
            .room_scoped_durable_operation(run.scope, operation_id)
            .map(|held| held.is_some())
            .map_err(ScopedRoomError::from)
    };
    let mut at = run.first;
    while at <= run.last && held(operations[at].unsigned.operation_id)? {
        at += 1;
    }
    if at > run.last {
        return Ok(Some(at));
    }
    let body = &operations[at].unsigned.id_body;
    if body.author_seq <= lower.start() || body.author_seq > next {
        return Ok(None);
    }
    let rests = at > run.first
        || match body.previous_operation_id {
            Some(previous) => held(previous)?,
            None => false,
        };
    Ok(rests.then_some(at))
}

/// Request matching has no effect on signature, author, anchor or object
/// entitlement admission. Validate the current selector before that path.
///
/// A page is a sequence of runs, one per chain, each of whole links. Every
/// run starts at its chain's seed, which carries an anchor or is the chain's
/// first and is named in the page's floors, except a first run going on from
/// the request's cursor or `within`. Of the runs, this device admits those it
/// can link (see the module doc); one it cannot link is skipped, and the
/// cursor still falls, so a hole is left for the chain pull. Below a floor a
/// run links to the chain's lower segment or starts it, and reaches the
/// floor only by its own link ([`closes_exactly`], [`lower_link`]). A walk
/// page that stopped inside a segment carries `within` at its last position
/// and its `next` names that segment's seed; an empty answer to a `within`
/// request goes on below the anchor the request named. When the page's read
/// left out `not_understood`, operations unknown to this build
/// (P-FORWARD-COMPAT), with what followed them on their chains, its
/// continuation may name what was left out, and the cursor goes on past it.
pub(super) fn validate_page(
    app: &Arc<HubApp>,
    room: RoomId,
    request: &Outstanding,
    page: &RoomScopedHistoryPage,
    not_understood: &[RoomOperationId],
) -> Result<AdmissiblePage, ScopedSyncError> {
    if request.topic != page.topic
        || page.ext.request_nonce != Some(request.nonce)
        || page.operations.len() > usize::from(request.max_ops)
    {
        return Err(ScopedSyncError::Protocol("stale or unmatched history page"));
    }
    let store = app.store();
    if store
        .room_scoped_history_window(room)
        .map_err(ScopedRoomError::from)?
        != request.window
        || (request.chain.is_none()
            && store
                .room_scoped_backfill_cursor(room, request.channel)
                .map_err(ScopedRoomError::from)?
                != request.cursor)
        || to_start(app, room, request.window) != request.full
    {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    // The revision the commit is bound to, read before any chain state the
    // page is judged by, so a change in between refuses the commit.
    let revision = store
        .room_scoped_revision(room)
        .map_err(ScopedRoomError::from)?;
    super::index::require_scope_permission_fresh(store, room, request.channel)?;
    let local = app.scoped_room_runtime.local_account_id(store)?;
    let state = governance::state(app, room)?;
    if !history_readable(&state, local, request.channel)
        || !history_readable(&state, request.peer, request.channel)
    {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    let Some(from) = objects::channel_objects_from(app, room, local, request.channel)? else {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    };
    if from > request.since {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    let operations = page.operations.as_slice();
    let mut runs: Vec<Run> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut chains = BTreeSet::new();
    for (position, operation) in operations.iter().enumerate() {
        operation
            .validate_integrity()
            .map_err(|_| ScopedSyncError::Protocol("history ORIGINAL integrity failure"))?;
        let body = &operation.unsigned.id_body;
        if body.scope.room_id != room
            || body.scope.kind != RoomScopeKind::WRITER_LANE
            || body.scope.channel_id != Some(request.channel)
            || body.scope.subject_account_id != Some(body.author_account_id)
            || !seen.insert(operation.unsigned.operation_id)
        {
            return Err(ScopedSyncError::Protocol(
                "history page scope violation or repeat",
            ));
        }
        let scope = derive_room_scope_id(&body.scope)?;
        if let Some(stored) = store
            .room_scoped_durable_operation(scope, operation.unsigned.operation_id)
            .map_err(ScopedRoomError::from)?
            && stored != *operation
        {
            return Err(ScopedSyncError::Protocol(
                "history duplicate differs from signed ORIGINAL",
            ));
        }
        let chain = (scope, body.author_device_id, body.author_device_generation);
        match runs.last_mut() {
            Some(run) if (run.scope, run.device, run.generation) == chain => {
                let before = &operations[run.last];
                if before.unsigned.id_body.author_seq.checked_add(1) != Some(body.author_seq)
                    || body.previous_operation_id != Some(before.unsigned.operation_id)
                {
                    return Err(ScopedSyncError::Protocol(
                        "history run breaks its chain's link",
                    ));
                }
                run.last = position;
            }
            _ => {
                if !chains.insert(chain) {
                    return Err(ScopedSyncError::Protocol("history page returns to a chain"));
                }
                runs.push(Run {
                    scope,
                    device: body.author_device_id,
                    generation: body.author_device_generation,
                    first: position,
                    last: position,
                    seed: None,
                });
            }
        }
    }
    for floor in page.floors.as_slice() {
        let run = runs
            .iter_mut()
            .find(|run| operations[run.first].unsigned.operation_id == floor.operation_id)
            .ok_or(ScopedSyncError::Protocol(
                "history floor names no run's first operation",
            ))?;
        let seed = &operations[run.first];
        let body = &seed.unsigned.id_body;
        let chain = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
            &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                version: WireVersion::new(),
                scope: body.scope,
                account_id: body.author_account_id,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            },
        )?;
        if chain != floor.chain
            || body.author_seq != floor.seq
            || (body.author_seq != 1 && !index::carries_anchor(seed))
            || run.seed.replace(*floor).is_some()
        {
            return Err(ScopedSyncError::Protocol(
                "history seed is not its run's anchored first operation",
            ));
        }
    }
    if request.phase == RoomScopedBackfillPhase::Walk && request.chain.is_none() {
        for run in &runs {
            if run.seed.is_some()
                && operations[run.first].unsigned.id_body.created_at_ms <= request.since
            {
                return Err(ScopedSyncError::Protocol(
                    "history walk seed is not after the window",
                ));
            }
        }
    }
    let cursor = request.before();
    let within = request.within();
    for (position, run) in runs.iter().enumerate() {
        let first = &operations[run.first].unsigned.id_body;
        let continues = if request.chain.is_some() {
            // A chain page's first run is seeded, or, with `within`, goes on
            // from that exact position inside the segment.
            position == 0
                && within.is_some_and(|(seq, previous)| {
                    first.author_seq == seq.saturating_add(1)
                        && first.previous_operation_id == Some(previous)
                })
        } else {
            match request.phase {
                // A walk page continues no run: its first run either starts a
                // segment (seeded) or, when the request carries `within`, goes on
                // from that exact position.
                RoomScopedBackfillPhase::Walk => {
                    position == 0
                        && within.is_some_and(|(seq, previous)| {
                            first.author_seq == seq.saturating_add(1)
                                && first.previous_operation_id == Some(previous)
                        })
                }
                RoomScopedBackfillPhase::Tails => {
                    position == 0
                        && first.previous_operation_id.is_some_and(|previous| {
                            cursor == Some((first.author_seq.saturating_sub(1), previous))
                        })
                }
            }
        };
        if run.seed.is_none() && !continues {
            return Err(ScopedSyncError::Protocol(
                "history run neither seeded nor continued",
            ));
        }
        if request.phase == RoomScopedBackfillPhase::Walk
            && within.is_some()
            && position == 0
            && run.seed.is_some()
        {
            return Err(ScopedSyncError::Protocol(
                "history within continuation is not seeded",
            ));
        }
    }
    if request.chain.is_some() {
        let (scope, device, generation) = request.chain.expect("checked");
        if runs.len() > 1 {
            return Err(ScopedSyncError::Protocol(
                "history chain page carries more than one run",
            ));
        }
        if operations.is_empty() {
            // A page whose read left out an unknown seed keeps its cursor,
            // which names an operation this build cannot link.
            if page.next.is_some() && not_understood.is_empty() {
                return Err(ScopedSyncError::Protocol(
                    "history empty chain page names a continuation",
                ));
            }
        } else {
            let chain = index::HistoryChainRef {
                lane_scope: scope,
                device_id: device,
                device_generation: generation,
            };
            let run = &runs[0];
            if (run.scope, run.device, run.generation)
                != (chain.lane_scope, chain.device_id, chain.device_generation)
            {
                return Err(ScopedSyncError::Protocol(
                    "history chain page carries another chain's run",
                ));
            }
            let first = &operations[runs[0].first];
            // A page that goes on from `within` names the segment's anchor,
            // the request's cursor; a first page names its seed operation.
            let anchor = if within.is_some() {
                cursor
            } else {
                Some((
                    first.unsigned.id_body.created_at_ms,
                    first.unsigned.operation_id,
                ))
            };
            if page.next.is_some() && page.next != anchor {
                return Err(ScopedSyncError::Protocol(
                    "history chain page does not name its segment anchor",
                ));
            }
            if page.next.is_none() && page.ext.within.is_some() {
                return Err(ScopedSyncError::Protocol(
                    "history chain page stops inside a segment without a next",
                ));
            }
            let last = operations.last().map(|operation| {
                (
                    operation.unsigned.id_body.author_seq,
                    operation.unsigned.operation_id,
                )
            });
            if let Some(within) = page.ext.within
                && Some(within) != last
                && not_understood.is_empty()
            {
                return Err(ScopedSyncError::Protocol(
                    "history chain within does not name the page's last position",
                ));
            }
        }
    } else {
        match request.phase {
            RoomScopedBackfillPhase::Walk => match within {
                Some((within_seq, _)) => {
                    // A peer that holds nothing at `within` answers with no
                    // operations; the pass goes on below the anchor it named.
                    if operations.is_empty() {
                        if cursor.is_none() {
                            return Err(ScopedSyncError::Protocol(
                                "history empty within page names no anchor",
                            ));
                        }
                    } else {
                        let chain = runs
                            .first()
                            .map(|run| index::HistoryChainRef {
                                lane_scope: run.scope,
                                device_id: run.device,
                                device_generation: run.generation,
                            })
                            .expect("a page with operations has a run");
                        let mut work = 64;
                        let Some((_, anchor_op, anchor_time)) = index::history_anchor_at_or_below(
                            store, &chain, within_seq, &mut work,
                        )?
                        else {
                            return Err(ScopedSyncError::Protocol(
                                "history within position has no anchor",
                            ));
                        };
                        let last = operations.last().map(|operation| {
                            (
                                operation.unsigned.id_body.author_seq,
                                operation.unsigned.operation_id,
                            )
                        });
                        if page.ext.within.is_some()
                            && page.ext.within != last
                            && not_understood.is_empty()
                        {
                            return Err(ScopedSyncError::Protocol(
                                "history within does not name the page's last position",
                            ));
                        }
                        if let Some(before) = cursor {
                            if page.next != Some(before) {
                                return Err(ScopedSyncError::Protocol(
                                    "history within page does not go on below its anchor",
                                ));
                            }
                        } else if page.next != Some((anchor_time, anchor_op)) {
                            return Err(ScopedSyncError::Protocol(
                                "history within page does not name its segment anchor",
                            ));
                        }
                    }
                }
                None => {
                    if let Some(within) = page.ext.within {
                        let last = operations.last().map(|operation| {
                            (
                                operation.unsigned.id_body.author_seq,
                                operation.unsigned.operation_id,
                            )
                        });
                        let Some(run) = runs.last() else {
                            return Err(ScopedSyncError::Protocol(
                                "history walk within names no run",
                            ));
                        };
                        let seed = operations
                            .get(run.first)
                            .filter(|_| run.seed.is_some())
                            .map(|seed| {
                                (
                                    seed.unsigned.id_body.created_at_ms,
                                    seed.unsigned.operation_id,
                                )
                            });
                        if (Some(within) != last || page.next != seed) && not_understood.is_empty()
                        {
                            return Err(ScopedSyncError::Protocol(
                                "history walk within does not finish its run's segment",
                            ));
                        }
                    }
                    if let Some(next) = page.next {
                        if let Some(before) = cursor
                            && next >= before
                        {
                            return Err(ScopedSyncError::Protocol(
                                "history walk continuation does not fall",
                            ));
                        }
                        let mut lowest = None;
                        for run in &runs {
                            let Some(seed) = run.seed else {
                                continue;
                            };
                            let seed_operation = operations
                                .iter()
                                .find(|operation| {
                                    operation.unsigned.operation_id == seed.operation_id
                                })
                                .ok_or(ScopedSyncError::Protocol(
                                    "history seed is not in its page",
                                ))?;
                            let position = (
                                seed_operation.unsigned.id_body.created_at_ms,
                                seed.operation_id,
                            );
                            lowest =
                                Some(lowest.map_or(position, |lowest: (u64, RoomOperationId)| {
                                    lowest.min(position)
                                }));
                        }
                        // A page whose read left out an unknown operation may
                        // continue past what it left out; a page that served
                        // no run at all names where its scan went on.
                        if not_understood.is_empty() && !runs.is_empty() {
                            let Some(lowest) = lowest else {
                                return Err(ScopedSyncError::Protocol(
                                    "history walk page seeds nothing",
                                ));
                            };
                            if next != lowest {
                                return Err(ScopedSyncError::Protocol(
                                    "history walk continuation is not the lowest seed",
                                ));
                            }
                        }
                    }
                }
            },
            RoomScopedBackfillPhase::Tails => {
                // `within` continues a walk's segment, never a tails page;
                // accepting one would persist a position no order-2 request
                // may use and poison every later request.
                if page.ext.within.is_some() {
                    return Err(ScopedSyncError::Protocol(
                        "history tails page carries a within continuation",
                    ));
                }
                let last = operations.last().map(|operation| {
                    (
                        operation.unsigned.id_body.author_seq,
                        operation.unsigned.operation_id,
                    )
                });
                if page.next.is_some() && page.next != last && not_understood.is_empty() {
                    return Err(ScopedSyncError::Protocol(
                        "history continuation does not name the page's last position",
                    ));
                }
                if page.next.is_some() && operations.is_empty() && not_understood.is_empty() {
                    return Err(ScopedSyncError::Protocol(
                        "history tail continuation carries no operations",
                    ));
                }
            }
        }
    }
    // Which runs this device can link and the seeds that move its floors. A
    // run it cannot link is skipped, not a stop: with a strictly falling
    // cursor the pass goes on, and a hole is filled by the chain pull.
    let mut admitted = Vec::new();
    let mut seeds = Vec::new();
    for run in runs.iter() {
        let held = store
            .room_scoped_lane_chain(run.scope, run.device, run.generation)
            .map_err(ScopedRoomError::from)?;
        let floor = held.map(|(floor, _)| floor);
        let tip = index::lane_chain_tip(store, run.scope, run.device, run.generation)?;
        let first = operations[run.first].unsigned.id_body.author_seq;
        let mut from = run.first;
        let (links, seeded) = match (tip, floor) {
            (_, Some(floor)) if first < floor.seq => {
                let lower = held.and_then(|(_, lower)| lower);
                let start = if closes_exactly(operations, run, floor) {
                    match lower {
                        // A seeded run starts the chain's lower segment.
                        None => run.seed.map(|_| run.first),
                        Some(lower) => lower_link(store, operations, run, lower)?,
                    }
                } else {
                    None
                };
                let Some(start) = start else {
                    continue;
                };
                from = start;
                (true, lower.is_none())
            }
            (Some((tip, _)), _) => (first <= tip.saturating_add(1), false),
            (None, None) => (run.seed.is_some(), true),
            (None, Some(_)) => (false, false),
        };
        if !links {
            continue;
        }
        if from <= run.last {
            admitted.extend_from_slice(&operations[from..=run.last]);
        }
        if seeded && let Some(seed) = run.seed {
            seeds.push(seed);
        }
    }
    let admitted_ids: BTreeSet<_> = admitted
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    // A partial run the page served but this device could not admit leaves
    // no `within`: the pass goes on below the anchor, and the chain pull
    // fills the segment. An empty answer to `within` does the same.
    let last_admitted = operations
        .last()
        .is_some_and(|operation| admitted_ids.contains(&operation.unsigned.operation_id));
    let empty_within = request.chain.is_none()
        && request.phase == RoomScopedBackfillPhase::Walk
        && request.within().is_some()
        && operations.is_empty();
    let page_within = page.ext.within.filter(|_| last_admitted);
    let mut cursor = RoomScopedBackfillCursor {
        before: page.next,
        within: page_within,
        phase: match request.phase {
            RoomScopedBackfillPhase::Walk
                if !empty_within && page.next.is_none() && page.ext.within.is_none() =>
            {
                RoomScopedBackfillPhase::Tails
            }
            phase => phase,
        },
        done: request.chain.is_none()
            && request.phase == RoomScopedBackfillPhase::Tails
            && page.next.is_none()
            && page.ext.within.is_none(),
        full: request.full,
    };
    if empty_within {
        cursor.before = request.before();
        cursor.within = None;
        cursor.phase = RoomScopedBackfillPhase::Walk;
        cursor.done = false;
    }
    let next = if request.chain.is_some() {
        request.cursor.unwrap_or_default()
    } else {
        cursor
    };
    let mut entitlement = objects::ObjectEntitlement::new(local);
    let mut allowed = BTreeMap::new();
    let mut required = BTreeSet::new();
    for operation in operations {
        if operation.unsigned.id_body.operation_kind
            == hub_core::room_operation::RoomOperationKind::MESSAGE
        {
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(operation)
                    .map_err(|_| ScopedSyncError::Protocol("history publication body invalid"))?;
            // SW-24: an attachment origin's commitment names its blob, which
            // travels as content, never as a channel object: a page neither
            // owes one for it nor may carry one.
            if publication.kind == ChannelPublicationKind::ATTACHMENT {
                continue;
            }
            if entitlement.sends(app, room, operation)? {
                let digest = hub_core::channel_object::derive_channel_object_commitment_digest(
                    &publication.commitment,
                )?;
                if admitted_ids.contains(&operation.unsigned.operation_id) {
                    required.insert(digest);
                }
                allowed.insert(digest, publication.commitment);
            }
        }
    }
    let mut supplied = BTreeSet::new();
    for object in page.objects.as_slice() {
        let digest =
            hub_core::channel_object::derive_channel_object_commitment_digest(&object.commitment)?;
        if allowed.get(&digest) != Some(&object.commitment) || !supplied.insert(digest) {
            return Err(ScopedSyncError::Protocol(
                "history object lacks exact current entitled publication",
            ));
        }
    }
    for digest in &required {
        if !supplied.contains(digest)
            && !store
                .room_scoped_object_exists(*digest)
                .map_err(ScopedRoomError::from)?
        {
            return Err(ScopedRoomError::Pending { missing: 1 }.into());
        }
    }
    let context = hub_store::RoomScopedHistoryAdmissionContext {
        room,
        channel: request.channel,
        window: request.window,
        expected_cursor: request.cursor,
        next,
        expected_room_revision: revision,
        keep_cursor: request.chain.is_some(),
        required_operations: admitted
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect(),
        required_scopes: admitted
            .iter()
            .map(|operation| {
                derive_room_scope_id(&operation.unsigned.id_body.scope)
                    .map(|scope| (operation.unsigned.operation_id, scope))
            })
            .collect::<Result<_, _>>()?,
        seeds,
    };
    Ok(AdmissiblePage {
        operations: admitted,
        context,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S9: a session's mark against one channel expires, so a silent peer is
    /// tried again later instead of forcing the fallback for the session's
    /// whole life.
    #[test]
    fn a_channel_unavailability_mark_expires() {
        let start = Instant::now();
        let mut room = Room::new(start);
        let channel = RoomChannelId::from_bytes([4; 32]);
        let topic = RoomScopeId::from_bytes([5; 32]);
        room.sessions
            .insert(1, (AccountId::from_bytes([6; 32]), Capability::Unknown));
        room.give_up_channel(1, channel, topic, start);
        assert!(!room.serves_channel(1, channel, start));
        assert!(room.channel_unavailable(channel, start));
        let later = start + CHANNEL_UNAVAILABLE_FOR;
        assert!(room.serves_channel(1, channel, later));
        assert!(!room.channel_unavailable(channel, later));
    }

    /// C1-02: live admissions go first, but a steady stream of them -- one every 200 ms, as
    /// a busy Space's chat brings -- holds a selected channel's history back for at most
    /// [`LIVE_DEFER_MAX`] at a time: it is due again within every
    /// `LIVE_DEFER_MAX + LIVE_QUIET` (a held page waits behind the same `live_until`).
    #[test]
    fn a_steady_stream_of_live_admissions_leaves_history_a_turn() {
        let book = Book::default();
        let room = RoomId::from_bytes([1; 32]);
        let start = Instant::now();
        let id = book.register(room, AccountId::from_bytes([2; 32]), start);
        assert!(
            book.select(room, RoomChannelId::from_bytes([3; 32]), 1)
                .unwrap()
        );
        let step = Duration::from_millis(200);
        let mut turns = Vec::new();
        for index in 0..100u32 {
            let now = start + step * index;
            book.live(room, None, now);
            let due = book
                .next_due(room, id, now)
                .expect("the channel is selected");
            if index == 0 {
                assert!(due > now, "a live admission goes first");
            }
            if due <= now {
                turns.push(now);
            }
        }
        assert!(!turns.is_empty(), "twenty seconds of chat starve history");
        let window = LIVE_DEFER_MAX + LIVE_QUIET;
        let mut last = start;
        for turn in &turns {
            assert!(
                turn.saturating_duration_since(last) <= window,
                "history waited {:?}",
                turn.saturating_duration_since(last)
            );
            last = *turn;
        }
        assert!(
            (start + step * 99).saturating_duration_since(last) <= window,
            "history is never held back longer than {window:?}"
        );
    }

    /// T5 (S5): the chain targets are bounded -- 32 a Space, one per author
    /// and chain, four pages each, a 60 s cool-down, and 512 KiB a minute
    /// ahead of the rate -- and the open channel's targets stay when the
    /// queue is full.
    #[test]
    fn targets_of_many_cold_authors_stay_within_their_bounds() {
        let book = Book::default();
        let room = RoomId::from_bytes([7; 32]);
        let channel = RoomChannelId::from_bytes([8; 32]);
        let start = Instant::now();
        let target = |index: u8| {
            (
                RoomScopeId::from_bytes([index; 32]),
                DeviceId::from_bytes([index; 32]),
                AccountId::from_bytes([index; 32]),
            )
        };
        for index in 0..TARGET_QUEUE as u8 {
            let (lane, device, author) = target(index);
            assert!(
                book.target_chain(room, channel, lane, device, 1, author, start)
                    .unwrap(),
                "target {index} is queued"
            );
        }
        {
            let rooms = book.rooms.lock().unwrap();
            let state = rooms.get(&room).unwrap();
            assert_eq!(state.chains.len(), TARGET_QUEUE);
            assert!(state.chains.values().all(|job| {
                job.target && job.pages_left == TARGET_PAGES && job.author.is_some()
            }));
        }
        let (lane, device, author) = target(0);
        assert!(
            !book
                .target_chain(
                    room,
                    channel,
                    lane,
                    device,
                    1,
                    AccountId::from_bytes([0x51; 32]),
                    start,
                )
                .unwrap(),
            "a chain has one target at a time"
        );
        assert!(
            !book
                .target_chain(
                    room,
                    channel,
                    RoomScopeId::from_bytes([0x52; 32]),
                    DeviceId::from_bytes([0x52; 32]),
                    1,
                    author,
                    start,
                )
                .unwrap(),
            "an author has one target at a time"
        );
        let (lane, device, author) = target(0x40);
        assert!(
            book.target_chain(room, channel, lane, device, 1, author, start)
                .unwrap(),
            "the oldest non-open target leaves for a new one"
        );
        {
            let rooms = book.rooms.lock().unwrap();
            let state = rooms.get(&room).unwrap();
            assert_eq!(state.chains.len(), TARGET_QUEUE);
            assert!(
                state
                    .chains
                    .values()
                    .all(|job| job.chain.lane_scope != RoomScopeId::from_bytes([0; 32]))
            );
        }
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            state.on_screen = Some(channel);
        }
        let (lane, device, author) = target(0x41);
        assert!(
            !book
                .target_chain(room, channel, lane, device, 1, author, start)
                .unwrap(),
            "the open channel's targets stay when the queue is full"
        );
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            state.target_minute.1 = TARGET_AHEAD_BYTES;
        }
        let (lane, device, author) = target(0x42);
        assert!(
            !book
                .target_chain(room, channel, lane, device, 1, author, start)
                .unwrap(),
            "the target byte allowance bounds a minute"
        );
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            state.target_minute.1 = 0;
            state.chain_cool_down.insert(
                index::HistoryChainRef {
                    lane_scope: RoomScopeId::from_bytes([0x43; 32]),
                    device_id: DeviceId::from_bytes([0x43; 32]),
                    device_generation: 1,
                },
                start + TARGET_COOL_DOWN,
            );
        }
        let (lane, device, author) = target(0x43);
        assert!(
            !book
                .target_chain(room, channel, lane, device, 1, author, start)
                .unwrap(),
            "a settled chain cools down"
        );
    }

    /// S1: a channel whose chains need more than the old 1,024 tails pages
    /// is not given up at 1,024; the bound follows what its chains can need.
    #[test]
    fn a_large_channels_tails_pass_is_not_cut_at_the_old_bound() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x31; 32]);
        let channel = RoomChannelId::from_bytes([0x32; 32]);
        let start = Instant::now();
        let id = book.register(room, AccountId::from_bytes([0x33; 32]), start);
        let chains = 600;
        let limit = tails_page_limit(chains);
        assert!(
            limit > 1_024,
            "six hundred chains may need {limit} tails pages"
        );
        assert_eq!(
            tails_page_limit(10),
            TAILS_PAGE_BASE,
            "a small channel keeps the base"
        );
        let known: BTreeSet<ChainRef> = (0..chains)
            .map(|index| {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
                ChainRef::from_bytes(bytes)
            })
            .collect();
        let mut rooms = book.rooms.lock().unwrap();
        let state = rooms.get_mut(&room).unwrap();
        state.tails_pages.insert(
            (id, channel),
            TailsPages {
                pages: 0,
                chains: known,
            },
        );
        for page in 1..=1_025 {
            assert!(state.tails_page(id, channel), "page {page} is served");
        }
        for _ in 1_026..=limit {
            assert!(state.tails_page(id, channel), "the bound is not 1,024");
        }
        assert!(
            !state.tails_page(id, channel),
            "the pass ends after {limit} pages"
        );
    }

    /// M2: a floor check the work bound ended (`None`) is not "not floored":
    /// the channel is taken as floored and the pass queues hole repairs and a
    /// new round instead of ending silently incomplete.
    #[test]
    fn a_bound_exhausted_floor_check_still_looks_for_holes() {
        assert!(
            Book::pass_may_have_holes(None),
            "a channel too large to check is taken as floored"
        );
        assert!(Book::pass_may_have_holes(Some(true)));
        assert!(!Book::pass_may_have_holes(Some(false)));
    }

    /// M8: a walk peer serving a page of fewer than [`WALK_FULL_PAGE_OPS`]
    /// operations every time is given up after [`WALK_PAGE_BASE`] such pages,
    /// instead of making the requester commit a cursor per message.
    #[test]
    fn a_walk_peer_serving_tiny_pages_gives_the_channel_up() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x91; 32]);
        let channel = RoomChannelId::from_bytes([0x92; 32]);
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap();
        let start = Instant::now();
        let id = book.register(room, AccountId::from_bytes([0x93; 32]), start);
        let nonce = [0x31; 16];
        let page = || RoomScopedHistoryPage {
            topic,
            operations: hub_core::room_scoped_session::RoomScopedOpsList::new(Vec::new()).unwrap(),
            objects: hub_core::room_scoped_session::RoomScopedObjectBatch::new(Vec::new()).unwrap(),
            next: None,
            floors: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: RoomScopedHistoryExt {
                request_nonce: Some(nonce),
                ..Default::default()
            },
        };
        for served in 0..=WALK_PAGE_BASE {
            {
                let mut rooms = book.rooms.lock().unwrap();
                let state = rooms.get_mut(&room).unwrap();
                state.selected = Some(Outstanding {
                    session: id,
                    peer: AccountId::from_bytes([0x93; 32]),
                    topic,
                    channel,
                    window: RoomScopedHistoryWindow::at(
                        hub_store::RoomScopedHistoryChoice::Last7Days,
                        0,
                    ),
                    cursor: None,
                    since: 0,
                    nonce,
                    max_ops: PAGE_OPS,
                    full: false,
                    phase: RoomScopedBackfillPhase::Walk,
                    chain: None,
                    chain_before: None,
                    chain_within: None,
                    job: None,
                    target: false,
                    open_head: false,
                    retry_due: start,
                    attempts: 1,
                    parked_since: None,
                });
            }
            let accepted = book.receive(room, id, page(), Vec::new(), start).unwrap();
            if served < WALK_PAGE_BASE {
                assert!(accepted, "page {served} is within the budget");
                book.settled(room, id, nonce, false, &[]);
            } else {
                assert!(
                    !accepted,
                    "a page past the budget is not taken; the channel is given up"
                );
            }
        }
        let rooms = book.rooms.lock().unwrap();
        assert!(!rooms.get(&room).unwrap().serves_channel(id, channel, start));
    }

    /// M1: a chain page settled because its window changed leaves no job in
    /// `running_chains`; its chain cools down instead, so the book can become
    /// idle and the chain is not asked again at once.
    #[test]
    fn a_settled_chain_job_leaves_running_chains_and_cools_down() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x51; 32]);
        let channel = RoomChannelId::from_bytes([0x52; 32]);
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap();
        let start = Instant::now();
        let author = AccountId::from_bytes([0x53; 32]);
        let lane = RoomScopeId::from_bytes([0x54; 32]);
        let device = DeviceId::from_bytes([0x55; 32]);
        let id = book.register(room, author, start);
        assert!(
            book.target_chain(room, channel, lane, device, 1, author, start)
                .unwrap()
        );
        let chain = index::HistoryChainRef {
            lane_scope: lane,
            device_id: device,
            device_generation: 1,
        };
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            let (job_id, job) = state
                .chains
                .iter()
                .next()
                .map(|(id, job)| (*id, job.clone()))
                .expect("the target is queued");
            state.chains.remove(&job_id);
            state.running_chains.insert(job_id, job);
            state.selected = Some(Outstanding {
                session: id,
                peer: author,
                topic,
                channel,
                window: RoomScopedHistoryWindow::at(
                    hub_store::RoomScopedHistoryChoice::Last7Days,
                    0,
                ),
                cursor: None,
                since: 0,
                nonce: [9; 16],
                max_ops: PAGE_OPS,
                full: false,
                phase: RoomScopedBackfillPhase::Walk,
                chain: Some((lane, device, 1)),
                chain_before: None,
                chain_within: None,
                job: Some(job_id),
                target: true,
                open_head: false,
                retry_due: start,
                attempts: 1,
                parked_since: None,
            });
        }
        book.settled(room, id, [9; 16], false, &[]);
        let rooms = book.rooms.lock().unwrap();
        let state = rooms.get(&room).unwrap();
        assert!(state.selected.is_none());
        assert!(
            state.running_chains.is_empty(),
            "a settled job never stays running without a selected request"
        );
        assert!(
            state.target_chain_busy(&chain, Instant::now()),
            "its chain cools down"
        );
    }

    /// M3: giving a session up for a channel re-queues its selected hole job
    /// for another session and counts the peer it gave up on as tried, so the
    /// hole is not lost with the session's turn.
    #[test]
    fn giving_up_a_channel_requeues_its_hole_job() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x61; 32]);
        let channel = RoomChannelId::from_bytes([0x62; 32]);
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap();
        let start = Instant::now();
        let peer = AccountId::from_bytes([0x63; 32]);
        let lane = RoomScopeId::from_bytes([0x64; 32]);
        let device = DeviceId::from_bytes([0x65; 32]);
        let id = book.register(room, peer, start);
        let job = ChainJob {
            channel,
            topic,
            chain: index::HistoryChainRef {
                lane_scope: lane,
                device_id: device,
                device_generation: 1,
            },
            before: Some((500, RoomOperationId::from_bytes([0x66; 32]))),
            within: None,
            pages_left: HOLE_PAGES,
            session: Some(id),
            target: false,
            author: Some(peer),
            since: 0,
        };
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            state.running_chains.insert(1, job.clone());
            state.selected = Some(Outstanding {
                session: id,
                peer,
                topic,
                channel,
                window: RoomScopedHistoryWindow::at(
                    hub_store::RoomScopedHistoryChoice::Last7Days,
                    0,
                ),
                cursor: None,
                since: 0,
                nonce: [11; 16],
                max_ops: PAGE_OPS,
                full: false,
                phase: RoomScopedBackfillPhase::Walk,
                chain: Some((lane, device, 1)),
                chain_before: job.before,
                chain_within: None,
                job: Some(1),
                target: false,
                open_head: false,
                retry_due: start,
                attempts: 1,
                parked_since: None,
            });
        }
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            state.give_up_channel(id, channel, topic, start);
        }
        let rooms = book.rooms.lock().unwrap();
        let state = rooms.get(&room).unwrap();
        assert!(state.selected.is_none());
        assert!(state.running_chains.is_empty());
        let queued = state
            .chains
            .values()
            .find(|job| job.channel == channel && !job.target)
            .expect("the hole job is queued for another session");
        assert_eq!(queued.session, None, "any session may take it");
        assert!(
            state
                .sources
                .get(&channel)
                .is_some_and(|sources| sources.tried.contains(&peer)),
            "the giving-up peer is counted tried"
        );
    }

    /// M4: while no request is selected, the session sleeps until it may
    /// actually send; live quiet does not wake the history loop over and over
    /// for a page `request` still refuses.
    #[test]
    fn live_quiet_does_not_wake_a_session_with_no_selected_request() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x71; 32]);
        let channel = RoomChannelId::from_bytes([0x72; 32]);
        let start = Instant::now();
        let id = book.register(room, AccountId::from_bytes([0x73; 32]), start);
        assert!(book.select(room, channel, 0).unwrap());
        book.show(room, Some(channel)).unwrap();
        book.live(room, Some(channel), start);
        let due = book
            .next_due(room, id, start)
            .expect("the channel is selected");
        assert!(
            due > start,
            "the loop sleeps until the live quiet ends, not wakes now"
        );
    }

    /// M9: a cancel forgets the join hint with the seal targets, so a later
    /// selection cannot target an old device or generation.
    #[test]
    fn cancel_forgets_the_join_hint() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x81; 32]);
        let start = Instant::now();
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.entry(room).or_insert_with(|| Room::new(start));
            state.join_hint = Some((
                AccountId::from_bytes([0x82; 32]),
                DeviceId::from_bytes([0x83; 32]),
                2,
                start,
            ));
        }
        book.cancel(room);
        let rooms = book.rooms.lock().unwrap();
        assert_eq!(rooms.get(&room).unwrap().join_hint, None);
    }

    /// S1: a pass that lands a new chain's seed page after page keeps going:
    /// each seed extends the bound, so no honest channel is stalled at a
    /// fixed count.
    #[test]
    fn a_tails_pass_grows_with_each_chains_seed_it_lands() {
        let start = Instant::now();
        let mut room = Room::new(start);
        let channel = RoomChannelId::from_bytes([0x37; 32]);
        room.sessions
            .insert(1, (AccountId::from_bytes([0x38; 32]), Capability::Unknown));
        for page in 1..=2_000u64 {
            assert!(room.tails_page(1, channel), "page {page} is served");
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&page.to_be_bytes());
            room.landed_tails(1, channel, &[ChainRef::from_bytes(bytes)]);
        }
    }

    /// S9/S1: when a channel's unavailability mark expires, the session's
    /// tails counter for it starts afresh instead of giving up again.
    #[test]
    fn a_tails_counter_resets_when_the_unavailability_mark_expires() {
        let start = Instant::now();
        let mut room = Room::new(start);
        let channel = RoomChannelId::from_bytes([0x34; 32]);
        let topic = RoomScopeId::from_bytes([0x35; 32]);
        room.sessions
            .insert(1, (AccountId::from_bytes([0x36; 32]), Capability::Unknown));
        for _ in 0..TAILS_PAGE_BASE {
            assert!(room.tails_page(1, channel));
        }
        assert!(!room.tails_page(1, channel), "the base bound holds");
        room.give_up_channel(1, channel, topic, start);
        assert!(!room.serves_channel(1, channel, start));
        let later = start + CHANNEL_UNAVAILABLE_FOR;
        room.replenish(later);
        assert!(room.serves_channel(1, channel, later), "the mark expired");
        assert!(
            !room.tails_pages.contains_key(&(1, channel)),
            "the tails counter started afresh"
        );
    }

    /// S9: giving up a channel with a chain job selected settles the job, so
    /// neither its chain nor its author stays busy past the cool-down.
    #[test]
    fn giving_up_a_channel_settles_its_selected_chain_job() {
        let book = Book::default();
        let room = RoomId::from_bytes([0x41; 32]);
        let channel = RoomChannelId::from_bytes([0x42; 32]);
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel)).unwrap();
        let start = Instant::now();
        let author = AccountId::from_bytes([0x43; 32]);
        let lane = RoomScopeId::from_bytes([0x44; 32]);
        let device = DeviceId::from_bytes([0x45; 32]);
        let id = book.register(room, author, start);
        assert!(
            book.target_chain(room, channel, lane, device, 1, author, start)
                .unwrap()
        );
        let chain = index::HistoryChainRef {
            lane_scope: lane,
            device_id: device,
            device_generation: 1,
        };
        {
            let mut rooms = book.rooms.lock().unwrap();
            let state = rooms.get_mut(&room).unwrap();
            let (job_id, job) = state
                .chains
                .iter()
                .next()
                .map(|(id, job)| (*id, job.clone()))
                .expect("the target is queued");
            state.chains.remove(&job_id);
            state.running_chains.insert(job_id, job);
            state.selected = Some(Outstanding {
                session: id,
                peer: author,
                topic,
                channel,
                window: RoomScopedHistoryWindow::at(
                    hub_store::RoomScopedHistoryChoice::Last7Days,
                    0,
                ),
                cursor: None,
                since: 0,
                nonce: [7; 16],
                max_ops: PAGE_OPS,
                full: false,
                phase: RoomScopedBackfillPhase::Walk,
                chain: Some((lane, device, 1)),
                chain_before: None,
                chain_within: None,
                job: Some(job_id),
                target: true,
                open_head: false,
                retry_due: start,
                attempts: 1,
                parked_since: None,
            });
            assert!(state.target_chain_busy(&chain, start));
            assert!(state.target_author_busy(author));
        }
        book.unsupported_channel(room, id, channel, topic);
        {
            let rooms = book.rooms.lock().unwrap();
            let state = rooms.get(&room).unwrap();
            assert!(state.running_chains.is_empty(), "the selected job left");
            assert!(state.selected.is_none());
            assert!(!state.target_author_busy(author), "the author is free");
            assert!(
                state.target_chain_busy(&chain, start),
                "the chain cools down first"
            );
        }
        let cooled = Instant::now() + TARGET_COOL_DOWN + Duration::from_millis(1);
        let rooms = book.rooms.lock().unwrap();
        let state = rooms.get(&room).unwrap();
        assert!(
            !state.target_chain_busy(&chain, cooled),
            "the chain is free after the cool-down"
        );
        assert!(!state.target_author_busy(author));
    }
}
