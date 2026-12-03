//! Test round 0.0.1 #58: a friend's signed profile card is asked for, not only waited for.
//!
//! A friend pushes its card once per revision (`crate::profile_publication`), so a device
//! that lost it -- restored from its words, say, while the friend's marker says it was sent --
//! showed the friend as a bare key. Now an accepted, unblocked friend whose card this device
//! holds none of, or one signed under another manifest than the friend's current one, is asked
//! for it with a friend packet under [`PROFILE_CARD_REQUEST_CONTENT_TYPE`]; the friend answers
//! with its card ([`HubApp::answer_profile_card_request`]): the asker is owed the card in
//! memory, and only the publication runtime is woken to queue it. Each friend is answered at
//! most once per [`ANSWER_EVERY`]; an ask within it is receipted and does nothing more.
//!
//! It is asked when the network starts (every accepted friend with no card), when the friend
//! answers this device directly after a silence (`crate::direct_contacts`), and when its DM
//! opens. While the card stays missing the ask repeats after [`RETRY_DELAYS`], each retry only
//! while the direct link holds; then the friend's next connect, no sooner than
//! [`RECHECK_AFTER`] after the last check, asks again. Memory only; nothing polls.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    ids::AccountId,
    profile_card::PROFILE_CARD_REQUEST_CONTENT_TYPE,
    wire::{ContentType, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, latency_trace::Short};

/// The waits between the asks while a card stays missing: the first retry 5 s after the
/// first ask, and so on. The last wait also ends the round with one final check.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
];
/// A friend checked, or asked, less than this long ago is not checked again on a trigger.
const RECHECK_AFTER: Duration = Duration::from_secs(60);
/// Queued triggers; a full queue drops one, which the next trigger repeats.
const QUEUE: usize = 64;
/// A friend's ask is answered at most once per this long.
const ANSWER_EVERY: Duration = Duration::from_secs(60);

type AskError = Box<dyn std::error::Error + Send + Sync>;

/// Why a friend's card is checked; named in the log line of an ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AskReason {
    /// The network started.
    Start,
    /// The friend answered this device directly after a silence.
    Connect,
    /// The friend's DM opened.
    DmOpen,
    /// The account accepted the friend's request (#200).
    Accept,
    /// A retry of an earlier ask.
    Retry,
}

enum Trigger {
    All(AccountId),
    Peer(AccountId, AccountId, AskReason),
}

/// The running worker's queue, and the answers owed to friends that asked (see the module
/// doc).
#[derive(Default)]
pub(crate) struct ProfileCardAsks {
    queue: Mutex<Option<mpsc::Sender<Trigger>>>,
    answers: Mutex<Answers>,
    /// Wakes the publication runtime, and nothing else, for an owed card.
    pub(crate) wake: tokio::sync::Notify,
    /// Test-only: route-cost benchmarks whose fixture friends hold no cards measure a quiet
    /// network; the asks those friends would draw are background sends, not point work.
    #[cfg(test)]
    pub(crate) paused: std::sync::atomic::AtomicBool,
    /// Test-only: the peer triggers queued, in order, so a test can assert an accept asks.
    #[cfg(test)]
    pub(crate) asked: Mutex<Vec<(AccountId, AccountId, AskReason)>>,
}

#[derive(Debug, Default)]
struct Answers {
    limit: AnswerLimit,
    /// The friends owed this account's card, whatever their publication marker says.
    owed: BTreeSet<AccountId>,
}

impl ProfileCardAsks {
    /// The friends owed this account's card now.
    pub(crate) fn owed(&self) -> BTreeSet<AccountId> {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .owed
            .clone()
    }

    /// `peer`'s card was queued, or it is due none: it is owed nothing more.
    pub(crate) fn settle(&self, peer: AccountId) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .owed
            .remove(&peer);
    }

    /// Nothing is owed: this account has no card to send.
    pub(crate) fn settle_all(&self) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .owed
            .clear();
    }
}

impl HubApp {
    /// Checks whether `local` misses `peer`'s profile card, and asks for it when so (see the
    /// module doc).
    pub(crate) fn ask_profile_card(&self, local: AccountId, peer: AccountId, reason: AskReason) {
        self.queue_profile_card_ask(Trigger::Peer(local, peer, reason));
    }

    /// #58: the DM of `local` with `peer` opened; `peer`'s missing profile card is asked for.
    pub fn ask_profile_card_on_dm_open(&self, local: AccountId, peer: AccountId) {
        self.ask_profile_card(local, peer, AskReason::DmOpen);
    }

    /// #58: the accepted friend `peer` asked for this account's profile card. Once per
    /// [`ANSWER_EVERY`], `peer` is owed the card in memory and the publication runtime
    /// (`crate::profile_publication`) is woken to queue it; nothing is written here.
    pub(crate) fn answer_profile_card_request(&self, peer: AccountId) {
        let admitted = {
            let mut answers = self
                .profile_card_asks
                .answers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let admitted = answers.limit.admit(peer, Instant::now());
            if admitted {
                answers.owed.insert(peer);
            }
            admitted
        };
        if !admitted {
            tracing::debug!("profile card: a friend asked again within a minute; not answered");
            return;
        }
        tracing::info!(
            peer = %Short(peer.as_bytes()),
            "profile card: a friend asked for this account's card; sending it"
        );
        self.profile_card_asks.wake.notify_one();
    }

    fn queue_profile_card_ask(&self, trigger: Trigger) {
        #[cfg(test)]
        if let Trigger::Peer(local, peer, reason) = &trigger {
            self.profile_card_asks
                .asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((*local, *peer, *reason));
        }
        if let Some(queue) = self
            .profile_card_asks
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && queue.try_send(trigger).is_err()
        {
            tracing::debug!("profile card: ask queue full or stopped; the next trigger repeats it");
        }
    }
}

/// Starts the worker for `local`, signing its asks with `device`, until `cancel`; it checks
/// every accepted friend first. Replaces the queue of any earlier worker.
pub(crate) fn spawn(
    app: Arc<HubApp>,
    local: AccountId,
    device: Arc<DeviceKeyBundle>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    let (sender, receiver) = mpsc::channel(QUEUE);
    let _ = sender.try_send(Trigger::All(local));
    *app.profile_card_asks
        .queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(sender);
    tokio::spawn(run(app, local, device, receiver, cancel))
}

async fn run(
    app: Arc<HubApp>,
    local: AccountId,
    device: Arc<DeviceKeyBundle>,
    mut triggers: mpsc::Receiver<Trigger>,
    cancel: CancellationToken,
) {
    let mut schedule = AskSchedule::default();
    loop {
        let due = schedule.next_due();
        let trigger = tokio::select! {
            () = cancel.cancelled() => return,
            () = sleep_until(due), if due.is_some() => None,
            trigger = triggers.recv() => match trigger {
                Some(trigger) => Some(trigger),
                None => return,
            },
        };
        let now = Instant::now();
        match trigger {
            Some(Trigger::All(account)) if account == local => {
                let missing = crate::run_store_work(|| friends_without_card(&app, local));
                match missing {
                    Ok(peers) => {
                        for peer in peers {
                            if schedule.should_check(peer, now, AskReason::Start) {
                                ask(&app, &device, local, peer, AskReason::Start);
                                schedule.asked(peer, now);
                            }
                        }
                    }
                    Err(error) => tracing::debug!(%error, "profile card: friends unreadable"),
                }
            }
            Some(Trigger::Peer(account, peer, reason)) if account == local => {
                if !schedule.should_check(peer, now, reason) {
                    continue;
                }
                match crate::run_store_work(|| card_need(&app, local, peer)) {
                    Ok(CardNeed::Missing) => {
                        ask(&app, &device, local, peer, reason);
                        schedule.asked(peer, now);
                    }
                    Ok(CardNeed::Held) => {
                        schedule.held(peer, now);
                    }
                    Ok(CardNeed::NotDue) => schedule.forget(peer),
                    Err(error) => tracing::debug!(%error, "profile card: a friend unreadable"),
                }
            }
            Some(_) => {}
            None => {
                for peer in schedule.due(now) {
                    let need = crate::run_store_work(|| card_need(&app, local, peer));
                    match need {
                        Ok(CardNeed::Missing) => {
                            let live = hub_core::time::unix_now_ms().is_ok_and(|now_ms| {
                                app.direct_contact_online_until(local, peer, now_ms)
                                    .is_some()
                            });
                            if schedule.still_missing(peer, now, live) {
                                ask(&app, &device, local, peer, AskReason::Retry);
                            } else {
                                tracing::info!(
                                    peer = %Short(peer.as_bytes()),
                                    live,
                                    "profile card: still missing from a friend; asked again on \
                                     the next connect"
                                );
                            }
                        }
                        Ok(CardNeed::Held) => {
                            if schedule.held(peer, now) {
                                tracing::info!(
                                    peer = %Short(peer.as_bytes()),
                                    "profile card: received from a friend"
                                );
                            }
                        }
                        Ok(CardNeed::NotDue) => schedule.forget(peer),
                        Err(error) => {
                            tracing::debug!(%error, "profile card: a friend unreadable");
                            schedule.still_missing(peer, now, false);
                        }
                    }
                }
            }
        }
    }
}

async fn sleep_until(due: Option<Instant>) {
    if let Some(due) = due {
        tokio::time::sleep_until(due).await;
    }
}

/// Queues one ask of `peer` for its card, signed by `device`; a failure is logged and left
/// to the next retry or trigger.
fn ask(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    peer: AccountId,
    reason: AskReason,
) {
    #[cfg(test)]
    if app
        .profile_card_asks
        .paused
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return;
    }
    let queued = crate::run_store_work(|| -> Result<(), AskError> {
        let content_type = ContentType::new(PROFILE_CARD_REQUEST_CONTENT_TYPE.to_owned())
            .map_err(|_| "the profile card request content type is invalid")?;
        // Hostile audit of land/c2: an ask is an automatic delivery; a peer whose share of the
        // pending queue is full is asked again on the next retry or trigger.
        if !app.store().outbox().automatic_room(local, peer)? {
            return Err("the peer's share of the pending queue is full".into());
        }
        let authority = app.current_manifest_authority(local)?;
        app.friend_packet_authoring().enqueue_with_payload_class(
            device,
            authority,
            peer,
            content_type,
            PayloadClass::INLINE,
            &[],
            hub_core::time::unix_now_ms_saturating(),
            &mut OsEntropy,
        )?;
        Ok(())
    });
    match queued {
        Ok(()) => {
            app.signal_delivery_retry_for_new_work(local, peer);
            tracing::info!(
                peer = %Short(peer.as_bytes()),
                ?reason,
                "profile card: asked a friend for its card"
            );
        }
        Err(error) => tracing::debug!(%error, ?reason, "profile card: the ask did not queue"),
    }
}

/// What `local` needs of a friend's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardNeed {
    /// It holds the card the friend's current manifest signs.
    Held,
    /// It holds none, or one of another manifest: the card is asked for.
    Missing,
    /// The friend is not an accepted, unblocked friend with a known manifest: nothing is asked.
    NotDue,
}

fn card_need(app: &HubApp, local: AccountId, peer: AccountId) -> Result<CardNeed, AskError> {
    let cache = app.store().profile_cache();
    if peer == local || !cache.is_visible(local, peer)? || app.account_block(local, peer)?.is_some()
    {
        return Ok(CardNeed::NotDue);
    }
    let (_, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local, peer)?;
    // Without the friend's manifest no ask can be sealed to it, nor its card checked.
    let Some(current) = guard
        .current_manifest()
        .map(|manifest| manifest.manifest_id)
    else {
        return Ok(CardNeed::NotDue);
    };
    Ok(match cache.get(local, peer)? {
        Some(snapshot) if snapshot.card().unsigned.manifest_id == current => CardNeed::Held,
        _ => CardNeed::Missing,
    })
}

/// The accepted, unblocked friends of `local` whose card it holds none of, in one read of the
/// cache; a stale card is left to the per-friend triggers.
fn friends_without_card(app: &HubApp, local: AccountId) -> Result<Vec<AccountId>, AskError> {
    let view = app.current_view(local)?;
    let accepted: BTreeSet<_> = view.accepted_contacts().collect();
    let held = app
        .store()
        .profile_cache()
        .get_many(local, accepted.iter().copied())?;
    let mut missing = Vec::new();
    for peer in accepted.into_iter().filter(|peer| !held.contains_key(peer)) {
        if app.account_block(local, peer)?.is_none() {
            missing.push(peer);
        }
    }
    Ok(missing)
}

/// When each friend's ask was last answered, within [`ANSWER_EVERY`]: older entries go at
/// each admission, so it holds only the friends answered in the last minute.
#[derive(Debug, Default)]
struct AnswerLimit {
    answered: BTreeMap<AccountId, Instant>,
}

impl AnswerLimit {
    /// Whether `peer`'s ask at `now` is answered: not when it was within [`ANSWER_EVERY`].
    fn admit(&mut self, peer: AccountId, now: Instant) -> bool {
        self.answered
            .retain(|_, at| now.saturating_duration_since(*at) < ANSWER_EVERY);
        if self.answered.contains_key(&peer) {
            return false;
        }
        self.answered.insert(peer, now);
        true
    }
}

/// When each friend was last checked or asked, and its next retry while its card is missing.
#[derive(Debug, Default)]
struct AskSchedule {
    peers: BTreeMap<AccountId, AskState>,
}

#[derive(Clone, Copy, Debug)]
struct AskState {
    checked: Instant,
    /// Asks made after the first one of this round.
    retries: usize,
    /// The next check while the card is missing; `None` waits for a trigger.
    due: Option<Instant>,
    /// An ask of this round is outstanding: the card's arrival is logged.
    asked: bool,
    /// The last round ended with the card still missing: only a connect starts another.
    gave_up: bool,
}

impl AskSchedule {
    /// Whether a trigger for `reason` checks `peer` at `now`: not while a retry is armed, nor
    /// within [`RECHECK_AFTER`] of its last check, nor, after a round that ended with the card
    /// still missing, for anything but a connect or an acceptance.
    fn should_check(&self, peer: AccountId, now: Instant, reason: AskReason) -> bool {
        self.peers.get(&peer).is_none_or(|state| {
            state.due.is_none()
                && now.saturating_duration_since(state.checked) >= RECHECK_AFTER
                && (!state.gave_up || matches!(reason, AskReason::Connect | AskReason::Accept))
        })
    }

    /// `peer` was asked at `now`, starting a round: its first retry is armed.
    fn asked(&mut self, peer: AccountId, now: Instant) {
        self.peers.insert(
            peer,
            AskState {
                checked: now,
                retries: 0,
                due: Some(now + RETRY_DELAYS[0]),
                asked: true,
                gave_up: false,
            },
        );
    }

    /// `peer`'s card was found held at `now`; whether an ask of it was outstanding.
    fn held(&mut self, peer: AccountId, now: Instant) -> bool {
        self.peers
            .insert(
                peer,
                AskState {
                    checked: now,
                    retries: 0,
                    due: None,
                    asked: false,
                    gave_up: false,
                },
            )
            .is_some_and(|state| state.asked)
    }

    /// `peer`'s check came due at `now` with its card still missing: whether to ask again.
    /// With no `live` link, or past the last retry, the round ends and `peer` waits for the
    /// next trigger.
    fn still_missing(&mut self, peer: AccountId, now: Instant, live: bool) -> bool {
        let Some(state) = self.peers.get_mut(&peer) else {
            return false;
        };
        state.checked = now;
        if !live || state.retries >= RETRY_DELAYS.len() {
            state.due = None;
            state.gave_up = true;
            return false;
        }
        state.retries += 1;
        let wait = RETRY_DELAYS
            .get(state.retries)
            .or(RETRY_DELAYS.last())
            .copied()
            .unwrap_or(RECHECK_AFTER);
        state.due = Some(now + wait);
        true
    }

    /// `peer` is due no card: it is forgotten.
    fn forget(&mut self, peer: AccountId) {
        self.peers.remove(&peer);
    }

    /// The friends whose check is due at `now`.
    fn due(&self, now: Instant) -> Vec<AccountId> {
        self.peers
            .iter()
            .filter(|(_, state)| state.due.is_some_and(|due| due <= now))
            .map(|(peer, _)| *peer)
            .collect()
    }

    fn next_due(&self) -> Option<Instant> {
        self.peers.values().filter_map(|state| state.due).min()
    }
}

#[cfg(test)]
mod tests {
    use super::{AskReason::*, *};

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn a_missing_card_is_retried_after_5_15_and_60_seconds_then_waits_for_a_connect() {
        let mut schedule = AskSchedule::default();
        let peer = account(2);
        let start = Instant::now();
        assert!(schedule.should_check(peer, start, DmOpen));
        schedule.asked(peer, start);
        assert!(!schedule.should_check(peer, start + secs(1), Connect));
        assert_eq!(schedule.next_due(), Some(start + secs(5)));
        assert!(schedule.due(start + secs(4)).is_empty());

        let mut now = start + secs(5);
        assert_eq!(schedule.due(now), vec![peer]);
        for wait in [15, 60] {
            assert!(schedule.still_missing(peer, now, true));
            assert_eq!(schedule.next_due(), Some(now + secs(wait)));
            now += secs(wait);
        }
        // The third retry is asked, and one last check follows it.
        assert!(schedule.still_missing(peer, now, true));
        assert_eq!(schedule.next_due(), Some(now + secs(60)));
        now += secs(60);
        assert!(!schedule.still_missing(peer, now, true));
        assert_eq!(schedule.next_due(), None);

        // The friend's next connect asks again, once a minute has passed since the last check;
        // opening its DM does not, but accepting a new request of it does.
        assert!(!schedule.should_check(peer, now + secs(59), Connect));
        let later = now + RECHECK_AFTER;
        assert!(schedule.should_check(peer, later, Connect));
        assert!(schedule.should_check(peer, later, Accept));
        assert!(!schedule.should_check(peer, later, DmOpen));
        // A new round that finds the card clears the give-up.
        schedule.asked(peer, later);
        assert!(schedule.held(peer, later + secs(5)));
        assert!(schedule.should_check(peer, later + secs(65), DmOpen));
    }

    #[test]
    fn a_retry_without_a_live_link_ends_the_round() {
        let mut schedule = AskSchedule::default();
        let peer = account(2);
        let start = Instant::now();
        schedule.asked(peer, start);
        let due = start + secs(5);
        assert!(!schedule.still_missing(peer, due, false));
        assert_eq!(schedule.next_due(), None);
        let later = due + RECHECK_AFTER;
        assert!(schedule.should_check(peer, later, Connect));
        assert!(!schedule.should_check(peer, later, DmOpen));
    }

    #[test]
    fn a_card_that_arrives_ends_the_round_and_is_reported_once() {
        let mut schedule = AskSchedule::default();
        let peer = account(2);
        let start = Instant::now();
        schedule.asked(peer, start);
        let due = start + secs(5);
        assert!(schedule.held(peer, due));
        assert_eq!(schedule.next_due(), None);
        // A card found held without an ask is not reported as received.
        assert!(!schedule.held(peer, due + RECHECK_AFTER));
        assert!(!schedule.held(account(3), due));
    }

    #[test]
    fn triggers_check_a_held_card_at_most_once_a_minute() {
        let mut schedule = AskSchedule::default();
        let peer = account(2);
        let start = Instant::now();
        assert!(!schedule.held(peer, start));
        assert!(!schedule.should_check(peer, start + secs(30), Connect));
        assert!(schedule.should_check(peer, start + RECHECK_AFTER, DmOpen));
        // Another friend is checked on its own.
        assert!(schedule.should_check(account(3), start, DmOpen));
    }

    #[test]
    fn a_friend_is_answered_at_most_once_a_minute() {
        let mut limit = AnswerLimit::default();
        let (peer, other) = (account(2), account(3));
        let start = Instant::now();
        assert!(limit.admit(peer, start));
        assert!(!limit.admit(peer, start + secs(1)));
        assert!(!limit.admit(peer, start + secs(59)));
        // Another friend has its own minute.
        assert!(limit.admit(other, start + secs(30)));
        assert!(limit.admit(peer, start + ANSWER_EVERY));
        // Answers older than the minute leave the map.
        assert!(limit.admit(account(4), start + secs(91)));
        assert_eq!(limit.answered.len(), 2);
        assert!(!limit.answered.contains_key(&other));
    }

    #[test]
    fn a_friend_due_no_card_is_forgotten() {
        let mut schedule = AskSchedule::default();
        let peer = account(2);
        let start = Instant::now();
        schedule.asked(peer, start);
        schedule.forget(peer);
        assert_eq!(schedule.next_due(), None);
        assert!(schedule.should_check(peer, start, DmOpen));
        assert!(!schedule.still_missing(peer, start, true));
    }
}
