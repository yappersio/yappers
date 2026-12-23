//! This device's clock against our servers' (#37), for message stamps only.
//!
//! [`MessageClock`] holds the offset the mailbox's time answer and the relay's `Date` agreed
//! on (`hub_core::message_clock`), in memory. It is dropped, and a new estimate asked for,
//! when it is two hours old or this device's wall clock stepped since (a user fixing their
//! clock), checked when a stamp reads it; without one the local clock stands.
//!
//! [`spawn`] keeps the estimate: on start, when the endpoint's home relay (re)connects -- a
//! network change -- when the estimate lapsed, and about hourly. A round that reaches no
//! server is tried again after 30 s, doubling up to 8 min, five times, then waits for one of
//! those triggers. Servers that answer but give no agreed time (an unsynced server, the two
//! disagreeing) leave the local clock until the next round.

use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

use hub_core::{
    codec::decode_canonical_body,
    direct_message::DirectMessageEdit,
    ids::AccountId,
    message_clock::{
        CLOCK_NOTICE_MS, CLOCK_SAMPLES, MailboxTimeSample, agreed_offset, author_stamp, corrected,
        mailbox_offset,
    },
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, relay_clock_offset};
use iroh::Watcher;

use crate::{HubApp, StateInvalidationScope};
mod mailbox_time;

/// How long an agreed offset stands without a new round.
const OFFSET_MAX_AGE: Duration = Duration::from_secs(2 * 60 * 60);
/// How far the wall clock may move against the monotonic one before the offset is void.
const WALL_STEP_MS: u128 = 1_000;
/// The wait between rounds that agreed: 55 to 65 minutes.
const RESAMPLE_EVERY: Duration = Duration::from_secs(55 * 60);
const RESAMPLE_JITTER_MS: u64 = 10 * 60 * 1_000;
/// The first wait after a round that reached no server, doubling up to [`RETRY_CAP`].
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_CAP: Duration = Duration::from_secs(8 * 60);
const MAX_RETRIES: u32 = 5;
/// The least time between two rounds, whatever wakes them.
const MIN_ROUND_GAP: Duration = Duration::from_secs(60);
/// How long one time request may take.
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(5);
/// From this offset on, it is logged and never applied: no clock is a day off by drift, and a
/// server pair must not move every DM stamp further (code review app-sync-dm #12). The user is
/// still told, through [`MessageClock::notice_offset_ms`].
const IMPLAUSIBLE_OFFSET_MS: u64 = 24 * 60 * 60 * 1_000;
/// How long the relay's health check may take as a whole.
const RELAY_CHECK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
struct Agreed {
    offset_ms: i64,
    raw_at_ms: u64,
    at: Instant,
}

/// How far ahead of this device's clock one peer account signed a record, as last seen.
#[derive(Clone, Copy, Debug)]
struct PeerAhead {
    ahead_ms: u64,
    raw_at_ms: u64,
    at: Instant,
}

/// How many distinct peer accounts must sign ahead of this clock by more than the allowed skew
/// before the device is told its clock is behind without our servers: one or two peers' clocks
/// (or two hostile members) may be wrong, three agreeing are evidence.
const PEER_EVIDENCE_ACCOUNTS: usize = 3;
/// How long one peer's evidence stands.
const PEER_EVIDENCE_MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// The peer accounts whose evidence is kept; the oldest goes first. Memory only.
const PEER_EVIDENCE_KEPT: usize = 16;

/// What the clock notice says (#37, the device clock warning): how far off this device's clock
/// is (server or peers minus local, ms; positive: behind) and whether message stamps are
/// corrected meanwhile (only by an agreed server offset under a day).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockNotice {
    pub offset_ms: i64,
    pub corrected: bool,
}

/// The agreed offset of this device's clock (see the module doc), and signed peer times that
/// put it behind.
#[derive(Debug, Default)]
pub struct MessageClock {
    agreed: Mutex<Option<Agreed>>,
    peers_ahead: Mutex<std::collections::BTreeMap<AccountId, PeerAhead>>,
    lapsed: Arc<tokio::sync::Notify>,
}

impl MessageClock {
    /// The agreed offset (server minus local, ms) at the local time `raw_ms`, while it stands
    /// and is plausible enough to correct stamps by.
    #[must_use]
    pub fn offset_ms(&self, raw_ms: u64) -> Option<i64> {
        self.held_offset_ms(raw_ms)
            .filter(|offset| offset.unsigned_abs() <= IMPLAUSIBLE_OFFSET_MS)
    }

    /// The agreed offset at the local time `raw_ms`, while it stands, however large.
    fn held_offset_ms(&self, raw_ms: u64) -> Option<i64> {
        let mut agreed = self.agreed.lock().unwrap_or_else(PoisonError::into_inner);
        let held = (*agreed)?;
        let elapsed = held.at.elapsed();
        let wall_ms = i128::from(raw_ms) - i128::from(held.raw_at_ms);
        let monotonic_ms = i128::try_from(elapsed.as_millis()).unwrap_or(i128::MAX);
        if elapsed >= OFFSET_MAX_AGE || wall_ms.abs_diff(monotonic_ms) > WALL_STEP_MS {
            *agreed = None;
            self.lapsed.notify_one();
            return None;
        }
        Some(held.offset_ms)
    }

    /// The local time `raw_ms`, corrected by the agreed offset while one stands and is
    /// plausible: the time protocol records (cards, tickets, requests) are signed at.
    #[must_use]
    pub fn now_ms(&self, raw_ms: u64) -> u64 {
        self.offset_ms(raw_ms)
            .map_or(raw_ms, |offset| corrected(raw_ms, offset))
    }

    /// CLK-A6: the time a message is stamped at, at the local time `raw_ms`: [`Self::now_ms`],
    /// save that an agreed offset of a day or more may move it back. A clock our servers put
    /// that far ahead would stamp messages every peer holds as not due for as long, so the
    /// earlier time stands, but never earlier than the time floor (this build, the last agreed
    /// time kept), so a hostile server pair cannot date them decades back either.
    fn stamp_now_ms(&self, raw_ms: u64) -> u64 {
        if self.offset_ms(raw_ms).is_some() {
            return self.now_ms(raw_ms);
        }
        self.held_offset_ms(raw_ms).map_or(raw_ms, |offset| {
            raw_ms.min(hub_core::time::lift_to_floor(corrected(raw_ms, offset)))
        })
    }

    /// CLK-2: the local time `raw_ms`, or our servers' time while a plausible agreed offset
    /// ([`Self::offset_ms`], under a day, as stamps use) stands and puts it later: the clock
    /// governance judges records dated ahead against. Never earlier than `raw_ms`, and never
    /// more than a day past it, so a server pair, even a hostile one, can make this device admit
    /// a record dated ahead at most a day early and never refuse one its own clock admits.
    #[must_use]
    pub fn gate_now_ms(&self, raw_ms: u64) -> u64 {
        self.offset_ms(raw_ms)
            .map_or(raw_ms, |offset| raw_ms.max(corrected(raw_ms, offset)))
    }

    /// CLK-1: whether our servers agree on the time at the local time `raw_ms` by a plausible
    /// offset ([`Self::offset_ms`]).
    #[must_use]
    pub fn agrees(&self, raw_ms: u64) -> bool {
        self.offset_ms(raw_ms).is_some()
    }

    /// The stamp of a message written at the local time `raw_ms` in a conversation whose
    /// newest shown stamp is `greatest_seen` (`hub_core::message_clock::author_stamp`).
    #[must_use]
    pub fn stamp(&self, raw_ms: u64, greatest_seen: Option<u64>) -> u64 {
        let now_ms = self.stamp_now_ms(raw_ms);
        let stamp = author_stamp(now_ms, greatest_seen);
        // A stamp moved back still sorts after what the conversation shows, within the floor's
        // reach past this device's own clock.
        greatest_seen.map_or(stamp, |seen| {
            stamp.max(
                seen.saturating_add(1)
                    .min(raw_ms.saturating_add(hub_core::message_clock::FLOOR_AHEAD_MS)),
            )
        })
    }

    /// The agreed offset when it is large enough to tell the user about.
    #[must_use]
    pub fn notice_offset_ms(&self, raw_ms: u64) -> Option<i64> {
        self.held_offset_ms(raw_ms)
            .filter(|offset| offset.unsigned_abs() >= CLOCK_NOTICE_MS.unsigned_abs())
    }

    /// The device clock warning at the local time `raw_ms`: the agreed server offset when it is
    /// worth telling, else, without our servers, how far behind signed peer times put this
    /// clock once [`PEER_EVIDENCE_ACCOUNTS`] peers signed more than the allowed skew ahead of
    /// it ([`Self::note_peer_signed`]). The app keeps working either way.
    #[must_use]
    pub fn notice(&self, raw_ms: u64) -> Option<ClockNotice> {
        // CLK-A20: a system clock reading below the time floor (before 1970, before this
        // build, before a time our servers once agreed) is wrong whatever else is known.
        if let Some(behind_ms) = hub_core::time::raw_clock_behind_floor_ms() {
            return Some(ClockNotice {
                offset_ms: i64::try_from(behind_ms).unwrap_or(i64::MAX),
                corrected: false,
            });
        }
        if let Some(offset_ms) = self.notice_offset_ms(raw_ms) {
            return Some(ClockNotice {
                offset_ms,
                corrected: self.offset_ms(raw_ms).is_some(),
            });
        }
        if self.held_offset_ms(raw_ms).is_some() {
            return None;
        }
        self.peer_behind_ms(raw_ms).map(|behind_ms| ClockNotice {
            offset_ms: i64::try_from(behind_ms).unwrap_or(i64::MAX),
            corrected: false,
        })
    }

    /// The device clock warning: a record `peer` signed at `signed_ms` arrived at the local
    /// time `raw_ms`. Only a record dated more than the allowed skew ahead counts. Returns
    /// whether the warning changed.
    pub fn note_peer_signed(&self, peer: AccountId, signed_ms: u64, raw_ms: u64) -> bool {
        let ahead_ms = signed_ms.saturating_sub(raw_ms);
        if ahead_ms <= hub_core::limits::ALLOWED_CLOCK_SKEW_MS {
            return false;
        }
        let before = self.notice(raw_ms);
        {
            let mut peers = self
                .peers_ahead
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            peers.insert(
                peer,
                PeerAhead {
                    ahead_ms,
                    raw_at_ms: raw_ms,
                    at: Instant::now(),
                },
            );
            while peers.len() > PEER_EVIDENCE_KEPT {
                let Some(oldest) = peers
                    .iter()
                    .min_by_key(|(_, seen)| seen.at)
                    .map(|(account, _)| *account)
                else {
                    break;
                };
                peers.remove(&oldest);
            }
        }
        self.notice(raw_ms) != before
    }

    /// How far behind the peers' evidence puts this clock at `raw_ms`: the least any of them
    /// saw, while enough distinct peers' evidence stands. Evidence lapses with age and when the
    /// wall clock stepped since (the user fixing it).
    fn peer_behind_ms(&self, raw_ms: u64) -> Option<u64> {
        let mut peers = self
            .peers_ahead
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        peers.retain(|_, seen| {
            let elapsed = seen.at.elapsed();
            let wall_ms = i128::from(raw_ms) - i128::from(seen.raw_at_ms);
            let monotonic_ms = i128::try_from(elapsed.as_millis()).unwrap_or(i128::MAX);
            elapsed < PEER_EVIDENCE_MAX_AGE && wall_ms.abs_diff(monotonic_ms) <= WALL_STEP_MS
        });
        if peers.len() < PEER_EVIDENCE_ACCOUNTS {
            return None;
        }
        peers.values().map(|seen| seen.ahead_ms).min()
    }

    #[cfg(test)]
    pub(crate) fn set_for_test(&self, offset_ms: i64, raw_at_ms: u64) {
        self.set(Some(offset_ms), raw_at_ms);
    }

    #[cfg(test)]
    pub(crate) fn clear_for_test(&self) {
        self.set(None, 0);
    }

    pub(crate) fn set(&self, offset_ms: Option<i64>, raw_at_ms: u64) {
        if let Some(offset_ms) = offset_ms
            && offset_ms.unsigned_abs() > IMPLAUSIBLE_OFFSET_MS
        {
            tracing::warn!(
                offset_ms,
                "message clock: our servers put this device's clock a day off or more;                  stamps keep the local clock"
            );
        }
        *self.agreed.lock().unwrap_or_else(PoisonError::into_inner) =
            offset_ms.map(|offset_ms| Agreed {
                offset_ms,
                raw_at_ms,
                at: Instant::now(),
            });
    }
}

/// CLK-A20: the file keeping the time floor across restarts, in the app's data directory
/// ([`hub_core::time::persisted`]). Device-local convenience; an unreadable, damaged or edited
/// file means no kept floor.
const TIME_FLOOR_FILE: &str = "time-floor";
const TIME_FLOOR_CONTEXT: &str = "hub.time-floor.v1";
/// How far above a sane system clock a kept floor may sit before the file is the suspect.
const KEPT_FLOOR_AHEAD_MS: u64 = 24 * 60 * 60 * 1_000;

/// The floor kept in `data_dir`, when the file holds one with a matching checksum.
fn kept_time_floor(data_dir: &std::path::Path) -> Option<u64> {
    hub_core::time::persisted::read(
        &data_dir.join(TIME_FLOOR_FILE),
        TIME_FLOOR_CONTEXT,
        1,
        |_| true,
    )
    .map(|kept| kept[0])
}

fn keep_time_floor(data_dir: &std::path::Path, floor_ms: u64) {
    if let Err(error) = hub_core::time::persisted::write(
        &data_dir.join(TIME_FLOOR_FILE),
        TIME_FLOOR_CONTEXT,
        &[floor_ms],
    ) {
        tracing::debug!(?error, "message clock: the time floor was not kept");
    }
}

/// CLK-A20: raises `floor` to the one kept in `data_dir`, if any, unless the system clock
/// (`system_ms`) is itself past the build time and the kept floor sits more than a day above
/// it: the clock then looks sane, and the file (damaged, edited, or kept from a wrong clock
/// servers confirmed) is the suspect.
pub(crate) fn load_time_floor(
    floor: &hub_core::time::TimeFloor,
    data_dir: &std::path::Path,
    system_ms: Option<u64>,
) {
    let Some(kept_ms) = kept_time_floor(data_dir) else {
        return;
    };
    let sane_system = system_ms.filter(|raw_ms| *raw_ms >= hub_core::time::BUILD_FLOOR_MS);
    if sane_system.is_some_and(|raw_ms| kept_ms > raw_ms.saturating_add(KEPT_FLOOR_AHEAD_MS)) {
        tracing::warn!(
            kept_ms,
            "message clock: a kept time floor far ahead of a sane clock is ignored"
        );
        return;
    }
    floor.raise(kept_ms);
}

/// CLK-A20: an agreed round at the local time `raw_ms` showed `offset_ms`. The earlier of the
/// local and the agreed time has passed for sure, whichever clock is wrong and even if the
/// servers lie, so it raises `floor` and is kept in `data_dir` for the next run. A kept or held
/// floor above the agreed time (kept from a clock set ahead, or a damaged file) comes down to
/// it.
fn remember_time_floor(
    floor: &hub_core::time::TimeFloor,
    data_dir: &std::path::Path,
    raw_ms: u64,
    offset_ms: i64,
) {
    let agreed_ms = corrected(raw_ms, offset_ms);
    let known_ms = raw_ms.min(agreed_ms);
    floor.lower(agreed_ms);
    floor.raise(known_ms);
    let kept_ms = kept_time_floor(data_dir);
    if kept_ms.is_none_or(|kept_ms| known_ms > kept_ms || kept_ms > agreed_ms) {
        keep_time_floor(data_dir, known_ms);
    }
}

/// The stamp of a new DM to `peer` written at the local time `raw_ms`: after the newest one
/// the conversation shows here ([`MessageClock::stamp`]). A conversation whose newest stamp
/// cannot be read is stamped by the clock alone.
pub(crate) fn dm_stamp(app: &HubApp, account: AccountId, peer: AccountId, raw_ms: u64) -> u64 {
    let due_ms = app
        .message_clock
        .now_ms(raw_ms)
        .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    let newest = app
        .store()
        .message_archive()
        .newest_shown_created_at(account, peer, due_ms)
        .unwrap_or_else(|error| {
            tracing::debug!(
                ?error,
                "DM send: the newest stamp is unreadable; stamped by the clock"
            );
            None
        });
    app.message_clock.stamp(raw_ms, newest)
}

/// The stamp of an edit (`payload`, a `DirectMessageEdit`) written at the local time `raw_ms`:
/// after the edit of its DM that wins here (D1-06), so a clock corrected backwards since an
/// earlier edit never makes the user's newer edit lose to it. An edit whose target or winning
/// edit cannot be read is stamped by the clock alone; its admission judges it. CLK-A17: never
/// after a winner dated beyond the allowed skew ahead -- a clock since set back -- which would
/// keep every later edit waiting at its receivers; the edit's revision outranks that winner.
pub(crate) fn dm_edit_stamp(app: &HubApp, account: AccountId, payload: &[u8], raw_ms: u64) -> u64 {
    let Ok(edit) = decode_canonical_body::<DirectMessageEdit>(payload) else {
        return raw_ms;
    };
    match app.store().message_archive().edit(account, edit.target) {
        Ok(winner) => winner.map_or(raw_ms, |winner| {
            let after = winner.edited_at_ms().saturating_add(1);
            if after > raw_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS) {
                raw_ms
            } else {
                raw_ms.max(after)
            }
        }),
        Err(error) => {
            tracing::debug!(
                ?error,
                "DM edit: the winning edit is unreadable; stamped by the clock"
            );
            raw_ms
        }
    }
}

/// What one round learnt.
enum Round {
    Agreed(i64),
    /// The servers answered without a time both give.
    NoAgreement,
    /// No server was reached.
    Unreachable,
}

/// Keeps `app`'s [`MessageClock`] for `account`'s network on `endpoint` (see the module doc);
/// stops when dropped. This device's endpoint is never a time source.
pub(crate) fn spawn(
    app: &Arc<HubApp>,
    endpoint: IrohEndpoint,
    account: AccountId,
) -> MessageClockTask {
    // The task never holds the app across a wait: a closed network lets it go at once.
    let lapsed = Arc::clone(&app.message_clock.lapsed);
    let app = Arc::downgrade(app);
    MessageClockTask(tokio::spawn(keep(app, lapsed, endpoint, account)))
}

/// The task [`spawn`] started; aborted when dropped, with the network it runs on.
#[derive(Debug)]
pub(crate) struct MessageClockTask(tokio::task::JoinHandle<()>);

impl MessageClockTask {
    /// Join cancellation before the endpoint's pinned UDP port can be rebound.
    pub(crate) async fn shutdown(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for MessageClockTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn keep(
    app: Weak<HubApp>,
    lapsed: Arc<tokio::sync::Notify>,
    endpoint: IrohEndpoint,
    account: AccountId,
) {
    let mut homes = endpoint.home_relay_status();
    let mut failures: u32 = 0;
    let mut last_round: Option<tokio::time::Instant> = None;
    // The connected home relay last seen: a new one, or the same after a disconnect, is a
    // network change.
    let mut seen: Option<iroh::RelayUrl> = None;
    let mut due = true;
    let mut next_round: Option<tokio::time::Instant> = None;
    loop {
        let relay = homes
            .get()
            .iter()
            .find(|status| status.is_connected())
            .map(|status| status.url().clone());
        let reconnected = relay.is_some() && relay != seen;
        due |= reconnected;
        if reconnected && let Some(app) = app.upgrade() {
            app.wake_mailbox_receive(account, crate::MailboxPollTrigger::Reconnect);
        }
        seen.clone_from(&relay);
        if let (true, Some(relay)) = (due, relay) {
            due = false;
            if let Some(last) = last_round {
                // The relay stays watched while this waits: one that drops and returns is a
                // network change, which wakes the mailbox.
                tokio::select! {
                    changed = homes.updated() => {
                        if changed.is_err() {
                            return;
                        }
                        due = true;
                        continue;
                    }
                    () = tokio::time::sleep_until(last + MIN_ROUND_GAP) => {}
                }
            }
            last_round = Some(tokio::time::Instant::now());
            let round = sample(&app, &endpoint, &relay).await;
            let Some(app) = app.upgrade() else { return };
            let raw_ms = hub_core::time::unix_now_ms_saturating();
            let notice_before = app.message_clock.notice_offset_ms(raw_ms);
            let wait = match round {
                Round::Unreachable => {
                    failures = failures.saturating_add(1);
                    (failures <= MAX_RETRIES).then(|| {
                        RETRY_FIRST
                            .saturating_mul(1 << (failures - 1).min(4))
                            .min(RETRY_CAP)
                    })
                }
                Round::Agreed(_) | Round::NoAgreement => {
                    failures = 0;
                    let offset = match round {
                        Round::Agreed(offset) => Some(offset),
                        _ => None,
                    };
                    app.message_clock.set(offset, raw_ms);
                    if let Some(offset) = app.message_clock.offset_ms(raw_ms) {
                        remember_time_floor(
                            hub_core::time::time_floor(),
                            app.data_dir(),
                            raw_ms,
                            offset,
                        );
                    }
                    Some(RESAMPLE_EVERY + Duration::from_millis(jitter_ms(RESAMPLE_JITTER_MS)))
                }
            };
            next_round = wait.map(|wait| tokio::time::Instant::now() + wait);
            if app.message_clock.notice_offset_ms(raw_ms) != notice_before {
                let _ =
                    app.publish_state_invalidation(account, [StateInvalidationScope::MessageClock]);
            }
        }
        tokio::select! {
            changed = homes.updated() => if changed.is_err() { return },
            () = lapsed.notified() => due = true,
            () = async {
                match next_round {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => due = true,
        }
    }
}

/// One round: configured service Describe hints, then the independent relay health Date.
async fn sample(app: &Weak<HubApp>, endpoint: &IrohEndpoint, relay: &iroh::RelayUrl) -> Round {
    let catalog = {
        let Some(app) = app.upgrade() else {
            return Round::Unreachable;
        };
        match app.mailbox_catalog() {
            Ok(catalog) => catalog,
            Err(_) => return Round::NoAgreement,
        }
    };
    let excluded = [endpoint.id()];
    let Some(configured) = catalog.stores().find(|service| {
        service
            .endpoints()
            .iter()
            .any(|candidate| !excluded.contains(candidate))
    }) else {
        return Round::NoAgreement;
    };
    let source =
        match mailbox_time::ClockSource::connect(endpoint, configured, &excluded, SAMPLE_TIMEOUT)
            .await
        {
            Ok(source) => source,
            Err(_) => return Round::Unreachable,
        };
    let mut samples = Vec::with_capacity(CLOCK_SAMPLES);
    let mut reached = false;
    for _ in 0..CLOCK_SAMPLES {
        let mut request_id = [0; 16];
        if OsEntropy.fill(&mut request_id).is_err() {
            return Round::Unreachable;
        }
        let started = Instant::now();
        let answer = tokio::time::timeout(SAMPLE_TIMEOUT, source.sample(request_id)).await;
        let rtt_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let answer = match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(
                mailbox_time::ClockSourceError::Signature(_)
                | mailbox_time::ClockSourceError::Binding,
            )) => return Round::NoAgreement,
            _ => continue,
        };
        reached = true;
        // A server whose clock is not synced says so: no sample from it this round.
        let Some(server_ms) = answer else {
            return Round::NoAgreement;
        };
        samples.push(MailboxTimeSample {
            server_ms,
            local_end_ms: hub_core::time::unix_now_ms_saturating(),
            rtt_ms,
        });
    }
    if !reached {
        return Round::Unreachable;
    }
    let mailbox = mailbox_offset(&samples);
    let relay = match mailbox {
        Some(_) => tokio::time::timeout(RELAY_CHECK_TIMEOUT, relay_clock_offset(endpoint, relay))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    match agreed_offset(mailbox, relay) {
        Some(offset) => Round::Agreed(offset),
        None => {
            tracing::info!(
                ?mailbox,
                ?relay,
                "message clock: no agreed server time; the local clock stands"
            );
            Round::NoAgreement
        }
    }
}

fn jitter_ms(range_ms: u64) -> u64 {
    let mut bytes = [0; 8];
    if OsEntropy.fill(&mut bytes).is_err() {
        return 0;
    }
    u64::from_le_bytes(bytes) % range_ms
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn shutdown_releases_a_stalled_clocks_endpoint_before_returning() {
        use std::sync::atomic::{AtomicBool, Ordering};

        /// Set when the stalled task's future is dropped, so the test can tell a
        /// joined task from one merely told to abort.
        struct Ended(Arc<AtomicBool>);

        impl Drop for Ended {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let endpoint = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x7b; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let address = endpoint
            .addr()
            .ip_addrs()
            .find(|addr| addr.is_ipv4())
            .copied()
            .unwrap();
        let held = endpoint.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let task_ended = Arc::clone(&ended);
        let (started, ready) = tokio::sync::oneshot::channel();
        let task = MessageClockTask(tokio::spawn(async move {
            // Declared before the endpoint clone so it drops after it: `ended`
            // means the task's endpoint clone is gone too.
            let _ended = Ended(task_ended);
            let _held = held;
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        }));
        ready.await.unwrap();
        endpoint.close().await;
        drop(endpoint);
        assert!(
            std::net::UdpSocket::bind(address).is_err(),
            "the stalled task still owns the socket"
        );
        task.shutdown().await;
        // On the current-thread runtime nothing else runs while shutdown does
        // not await, so a shutdown that only aborted would see this false.
        assert!(
            ended.load(Ordering::Acquire),
            "clock shutdown must join the stalled task before returning"
        );
        // The endpoint clone is gone, but iroh closes its UDP sockets on a
        // blocking pool after the last clone drops, so an immediate rebind can
        // still hit AddrInUse. Retry that alone, bounded, as a pinned-port
        // restart does (`local_device.rs`); a socket the task never released
        // still fails.
        let mut retries = 0;
        let rebound = loop {
            match std::net::UdpSocket::bind(address) {
                Ok(socket) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && retries < 100 => {
                    retries += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => {
                    panic!("clock shutdown left its endpoint's socket held: {error}")
                }
            }
        };
        drop(rebound);
    }

    use super::*;

    const RAW: u64 = 1_760_000_000_000;

    /// CLK-A20: an agreed round keeps the earlier of the local and agreed time as the floor,
    /// and the next run loads it.
    #[test]
    fn an_agreed_round_keeps_the_time_floor_for_the_next_run() {
        let directory = tempfile::tempdir().unwrap();
        let floor = hub_core::time::TimeFloor::new();
        let now = hub_core::time::unix_now_ms().unwrap();
        // The servers say this clock is a minute fast: the agreed (earlier) time is kept.
        remember_time_floor(&floor, directory.path(), now, -60_000);
        assert_eq!(kept_time_floor(directory.path()), Some(now - 60_000));
        // A lying pair saying the clock is slow keeps no later time than the local one.
        remember_time_floor(&floor, directory.path(), now - 120_000, 3_600_000);
        assert_eq!(kept_time_floor(directory.path()), Some(now - 60_000));
        let next_run = hub_core::time::TimeFloor::new();
        load_time_floor(&next_run, directory.path(), Some(now));
        assert!(next_run.lift(0) >= now - 60_000);
    }

    /// CLK-A20 review: a kept floor ten years ahead of a sane clock is ignored; one kept from a
    /// clock set to 2030 that servers confirmed comes down at the first honest round; a damaged
    /// checksum means no kept floor.
    #[test]
    fn a_bad_kept_floor_never_pins_the_clock_ahead() {
        let year = 365 * 24 * 60 * 60 * 1_000;
        let now = hub_core::time::unix_now_ms().unwrap();
        let directory = tempfile::tempdir().unwrap();
        keep_time_floor(directory.path(), now + 10 * year);
        let floor = hub_core::time::TimeFloor::new();
        load_time_floor(&floor, directory.path(), Some(now));
        assert!(
            floor.lift(0) < now + year,
            "a kept floor far ahead of a sane clock is ignored"
        );

        let set_ahead = now + 4 * year;
        let floor = hub_core::time::TimeFloor::new();
        remember_time_floor(&floor, directory.path(), set_ahead, 0);
        assert_eq!(kept_time_floor(directory.path()), Some(set_ahead));
        remember_time_floor(&floor, directory.path(), now, 0);
        assert_eq!(kept_time_floor(directory.path()), Some(now));
        assert!(floor.lift(0) < now + year, "the held floor came down too");

        std::fs::write(
            directory.path().join(TIME_FLOOR_FILE),
            format!("{} 0000000000000000", now + year),
        )
        .unwrap();
        assert_eq!(kept_time_floor(directory.path()), None);
    }

    /// CLK-2, review MAJOR 1: an agreed offset of a day or more moves no gate and agrees on
    /// nothing, whichever way; a plausible one moves the gate forward only.
    #[test]
    fn the_gate_follows_a_plausible_offset_only() {
        let clock = MessageClock::default();
        let year = 365 * 24 * 60 * 60 * 1_000_i64;
        clock.set(Some(80 * year), RAW);
        assert_eq!(clock.gate_now_ms(RAW), RAW);
        assert!(!clock.agrees(RAW));
        clock.set(Some(60 * 60 * 1_000), RAW);
        assert_eq!(clock.gate_now_ms(RAW), RAW + 60 * 60 * 1_000);
        assert!(clock.agrees(RAW));
        clock.set(Some(-60 * 60 * 1_000), RAW);
        assert_eq!(
            clock.gate_now_ms(RAW),
            RAW,
            "never earlier than the local clock"
        );
    }

    /// CLK-A6: a clock our servers put years ahead does not stamp messages years ahead: the
    /// agreed time stands; one they put years behind keeps its own time.
    #[test]
    fn a_clock_years_ahead_stamps_at_the_agreed_time() {
        let clock = MessageClock::default();
        let year = 365 * 24 * 60 * 60 * 1_000_i64;
        let real = hub_core::time::BUILD_FLOOR_MS + 30 * 24 * 60 * 60 * 1_000;
        let raw = real + 2 * year.unsigned_abs();
        clock.set(Some(-2 * year), raw);
        assert_eq!(clock.stamp(raw, None), real);
        assert_eq!(clock.now_ms(raw), raw, "protocol times are not moved back");
        clock.set(Some(2 * year), raw);
        assert_eq!(clock.stamp(raw, None), raw);
    }

    /// CLK-A6 review: a server pair putting this clock eighty years ahead moves no protocol
    /// time and no stamp below the time floor, and an own DM still sorts after the history.
    #[test]
    fn a_hostile_offset_moves_nothing_below_the_floor() {
        let clock = MessageClock::default();
        let raw = hub_core::time::BUILD_FLOOR_MS + 30 * 24 * 60 * 60 * 1_000;
        let eighty_years = 80 * 365 * 24 * 60 * 60 * 1_000_i64;
        clock.set(Some(-eighty_years), raw);
        assert_eq!(
            clock.now_ms(raw),
            raw,
            "card, ticket and request times stand"
        );
        assert!(clock.stamp(raw, None) >= hub_core::time::BUILD_FLOOR_MS);
        let newest = raw - 60_000;
        assert!(
            clock.stamp(raw, Some(newest)) > newest,
            "an own DM sorts after the history"
        );
    }

    /// The device clock warning without our servers: three peers signing well ahead of this
    /// clock say it is behind; two do not, nor records within the skew; the warning lapses
    /// when the clock is set right, and an agreed server time speaks instead of peers.
    #[test]
    fn three_peers_signing_ahead_warn_of_a_clock_behind() {
        let clock = MessageClock::default();
        let hour = 60 * 60 * 1_000;
        let first = AccountId::from_bytes([1; 32]);
        let second = AccountId::from_bytes([2; 32]);
        let third = AccountId::from_bytes([3; 32]);
        assert!(
            !clock.note_peer_signed(first, RAW + 60_000, RAW),
            "within the skew"
        );
        assert!(
            !clock.note_peer_signed(first, RAW + 2 * hour, RAW),
            "one peer"
        );
        assert!(
            !clock.note_peer_signed(second, RAW + 3 * hour, RAW),
            "two peers"
        );
        assert_eq!(clock.notice(RAW), None);
        assert!(clock.note_peer_signed(third, RAW + hour, RAW));
        assert_eq!(
            clock.notice(RAW),
            Some(ClockNotice {
                offset_ms: i64::try_from(hour).unwrap(),
                corrected: false
            })
        );
        // The user sets the clock right: the evidence described the old clock.
        assert_eq!(clock.notice(RAW + hour), None);
        clock.note_peer_signed(first, RAW + 2 * hour, RAW);
        clock.note_peer_signed(second, RAW + 2 * hour, RAW);
        clock.note_peer_signed(third, RAW + 2 * hour, RAW);
        clock.set(Some(-60_000), RAW);
        assert_eq!(
            clock.notice(RAW),
            Some(ClockNotice {
                offset_ms: -60_000,
                corrected: true
            })
        );
        clock.set(Some(0), RAW);
        assert_eq!(
            clock.notice(RAW),
            None,
            "our servers say the clock is right"
        );
    }

    #[test]
    fn an_offset_a_day_or_more_is_shown_but_never_applied() {
        let clock = MessageClock::default();
        let day = i64::try_from(IMPLAUSIBLE_OFFSET_MS).unwrap();
        clock.set(Some(day + 60 * 60 * 1_000), RAW);
        assert_eq!(clock.offset_ms(RAW), None);
        assert_eq!(clock.now_ms(RAW), RAW, "stamps keep the local clock");
        assert_eq!(clock.notice_offset_ms(RAW), Some(day + 60 * 60 * 1_000));
        clock.set(Some(-(day - 60 * 60 * 1_000)), RAW);
        assert_eq!(
            clock.now_ms(RAW),
            RAW - (IMPLAUSIBLE_OFFSET_MS - 60 * 60 * 1_000)
        );
    }

    #[test]
    fn an_agreed_offset_corrects_stamps_until_the_wall_clock_steps() {
        let clock = MessageClock::default();
        assert_eq!(clock.now_ms(RAW), RAW, "no agreement: the local clock");
        clock.set(Some(-3_400), RAW);
        assert_eq!(clock.now_ms(RAW), RAW - 3_400);
        assert_eq!(
            clock.stamp(RAW, Some(RAW)),
            RAW + 1,
            "never below the causal floor"
        );
        assert_eq!(
            clock.notice_offset_ms(RAW),
            None,
            "small drift is fixed silently"
        );
        // The user fixes the clock: the old offset no longer describes it.
        assert_eq!(clock.now_ms(RAW + 3_400), RAW + 3_400);
        assert_eq!(clock.offset_ms(RAW), None, "a lapsed offset stays dropped");
        clock.set(Some(-60_000), RAW);
        assert_eq!(clock.notice_offset_ms(RAW), Some(-60_000));
        clock.set(None, RAW);
        assert_eq!(
            clock.now_ms(RAW),
            RAW,
            "servers without agreement: the local clock"
        );
    }
}
