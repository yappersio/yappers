//! #35: the join requests this device sent and waits on.
//!
//! A join link that answers "request stored" leaves a row
//! (`hub_store::RoomScopedOutgoingJoin`): the Space shows as waiting for
//! approval, across restarts, until the join completes, its owner cancels it,
//! the Space declines it, or [`OUTGOING_JOIN_LIFETIME_MS`] passes.
//!
//! 0.0.1 test #165: a link no member answered leaves the same row with
//! `waiting_for_member` set, so the join waits for a member to come online
//! instead of failing. The first answer from the link device clears the flag.
//!
//! One task per session runtime asks the link device again about every
//! waiting row ([`spawn`]): first at once when the runtime starts, then after
//! [`BACKOFF`] for each ask that changes nothing, capped at its last step,
//! and at once again when the network routes change (at most every
//! [`WAKE_SPACING`]). It runs only while a waiting row exists; with none it
//! waits for one without a timer. Each ask carries the time the request was
//! first signed (`JoinLinkRequestExt::pending_since_ms`), so a link device
//! holding a denial of it answers refused, and the row turns declined: asking
//! again never undoes a denial. An approval shows as the invite the ask then
//! joins through, the same join as a redemption's. A cancelled row is no
//! longer asked about, and an approval that reaches an ask already on its way
//! is dropped (`join`'s link requester).

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use hub_core::{ids::RoomId, room_scoped_session::RoomScopedJoinLinkRefusal};
use hub_store::{OUTGOING_JOIN_LIFETIME_MS, RoomScopedOutgoingJoin};
use tokio::{
    sync::broadcast,
    task::{JoinHandle, JoinSet},
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

use super::{
    ScopedJoinError, ScopedRoomError, ScopedRoomUseCases,
    session_runtime::{
        ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError, ScopedRoomSessionClient,
        current_time_ms,
    },
};
use crate::{HubApp, ScopedJoinLink, StateInvalidation, StateInvalidationScope};

/// How long after each ask that changed nothing the next one waits; the last
/// step repeats.
const BACKOFF: [Duration; 5] = [
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];

/// The least time between two asks a change of the network routes starts.
const WAKE_SPACING: Duration = Duration::from_secs(10);

/// A join request this device waits on, as the Space list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPendingJoin {
    pub room_id: RoomId,
    /// The Space's name as its join link names it, if it does.
    pub space_name: Option<String>,
    pub requested_at_ms: u64,
    /// Whether the Space refused the request (or its link admits nobody
    /// now): shown until dismissed ([`ScopedRoomUseCases::cancel_pending_join`]).
    pub declined: bool,
    /// No member answered the link yet, so the request waits for one to come
    /// online (0.0.1 test #165).
    pub waiting_for_member: bool,
}

impl ScopedRoomUseCases {
    /// Every join request this device waits on or was refused, by room; an
    /// expired one is left out.
    pub fn pending_joins(&self, now_ms: u64) -> Result<Vec<ScopedPendingJoin>, ScopedRoomError> {
        let rows = self.app.store().outgoing_joins()?;
        Ok(rows
            .into_iter()
            .filter(|(_, join)| !expired(join, now_ms))
            .map(|(room_id, join)| ScopedPendingJoin {
                room_id,
                space_name: ScopedJoinLink::parse(&join.link)
                    .ok()
                    .and_then(|link| link.display_hint().map(|hint| hint.space_name().to_owned())),
                requested_at_ms: join.requested_at_ms,
                declined: join.declined,
                waiting_for_member: join.waiting_for_member,
            })
            .collect())
    }

    /// Stops waiting on the request for `room_id`, or dismisses its refusal:
    /// only this device forgets it; a later approval is not joined through.
    /// Whether there was one.
    pub fn cancel_pending_join(&self, room_id: RoomId) -> Result<bool, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let removed = self.app.store().remove_outgoing_join(room_id)?;
        if removed {
            tracing::info!(room = ?room_id, "scoped join: a pending join request was cancelled");
            changed(&self.app);
        }
        Ok(removed)
    }
}

/// Whether this device waits on a request for `room_id`.
pub(super) fn waiting_for(
    app: &HubApp,
    room: RoomId,
    link: hub_core::ids::RoomOperationId,
    since: u64,
) -> bool {
    matches!(app.store().outgoing_join(room), Ok(Some(join)) if !join.declined && join.requested_at_ms == since
        && current_time_ms().is_some_and(|now| !expired(&join, now))
        && ScopedJoinLink::parse(&join.link).is_ok_and(|held| held.link_operation_id() == link))
}

/// Notes what a redemption of `link`, asked at `asked_at_ms`, came to: a
/// stored request is waited on, a join ends any wait. A link no member
/// answered is queued by [`note_unreachable`] before this is called (#165).
pub(super) fn note_redeemed(
    app: &Arc<HubApp>,
    link: &ScopedJoinLink,
    display_name: Option<String>,
    note: Option<String>,
    asked_at_ms: Option<u64>,
    redemption: ScopedJoinLinkRedemption,
) {
    crate::run_store_work(|| {
        let Ok(owner) = app.scoped_rooms().room_owner(link.room_id()) else {
            return;
        };
        let _guard = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match redemption {
            ScopedJoinLinkRedemption::Joined(room_id) => {
                if matches!(app.store().remove_outgoing_join(room_id), Ok(true)) {
                    changed(app);
                }
            }
            ScopedJoinLinkRedemption::RequestPending(room_id) => {
                let (Some(requested_at_ms), Ok(text)) = (asked_at_ms, link.clone().into_text())
                else {
                    tracing::warn!(room = ?room_id, "scoped join: a pending request is not kept");
                    return;
                };
                let join = RoomScopedOutgoingJoin {
                    link: text,
                    display_name,
                    note,
                    requested_at_ms,
                    declined: false,
                    waiting_for_member: false,
                };
                if let Err(error) = app.store().put_outgoing_join(room_id, &join) {
                    tracing::warn!(room = ?room_id, ?error, "scoped join: a pending request is not kept");
                    return;
                }
                changed(app);
            }
            // A queued result is written by `note_unreachable` itself, once its
            // row is known to be kept; writing it again here would only repeat.
            ScopedJoinLinkRedemption::Queued(_) => {}
        }
    });
}

/// Queues a join of `link` nobody answered yet (#165): the link's own text is
/// kept with the name and note it asked with, and the background task asks
/// again until a member admits it. Whether the row was kept.
pub(super) fn note_unreachable(
    app: &Arc<HubApp>,
    link: &ScopedJoinLink,
    display_name: Option<String>,
    note: Option<String>,
    asked_at_ms: u64,
) -> bool {
    let Ok(text) = link.clone().into_text() else {
        return false;
    };
    let room_id = link.room_id();
    let Ok(owner) = app.scoped_rooms().room_owner(room_id) else {
        return false;
    };
    let _guard = owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let join = RoomScopedOutgoingJoin {
        link: text,
        display_name,
        note,
        requested_at_ms: asked_at_ms,
        declined: false,
        waiting_for_member: true,
    };
    if let Err(error) = app.store().put_outgoing_join(room_id, &join) {
        tracing::warn!(room = ?room_id, ?error, "scoped join: a queued join is not kept");
        return false;
    }
    changed(app);
    true
}

fn expired(join: &RoomScopedOutgoingJoin, now_ms: u64) -> bool {
    now_ms.saturating_sub(join.requested_at_ms) >= OUTGOING_JOIN_LIFETIME_MS
}

/// The Space list shows waiting requests: it reads them again, and the task
/// looks at its rows again.
fn changed(app: &HubApp) {
    app.scoped_room_runtime.outgoing_join_wake().notify_one();
    publish_changed(app);
}

fn publish_changed(app: &HubApp) {
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ = app
            .publish_state_invalidation(identity.account_id(), [StateInvalidationScope::SpaceList]);
    }
}

/// Starts the task that asks again about this device's waiting requests
/// (see the module doc), until `cancel`.
pub(super) fn spawn(
    app: Arc<HubApp>,
    client: ScopedRoomSessionClient,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    // Multi-account Seeder: an approval would join, which authors; the rows wait for the
    // account to be open again.
    if app.serving_only() {
        return tokio::spawn(async {});
    }
    tokio::spawn(run(
        app,
        move |join| {
            let client = client.clone();
            async move { ask_again(&client, &join).await }
        },
        cancel,
    ))
}

const MAX_CONCURRENT_ASKS: usize = 4;

async fn run<Ask, Work>(app: Arc<HubApp>, ask: Ask, cancel: CancellationToken)
where
    Ask: Fn(RoomScopedOutgoingJoin) -> Work + Send,
    Work: std::future::Future<Output = Asked> + Send + 'static,
{
    let mut invalidations = app.subscribe_state_invalidations();
    let mut invalidations_open = true;
    let mut due: BTreeMap<RoomId, (usize, Instant)> = BTreeMap::new();
    let mut tasks = JoinSet::new();
    let mut active: BTreeMap<RoomId, (RoomScopedOutgoingJoin, tokio::task::AbortHandle)> =
        BTreeMap::new();
    let mut started = true;
    let mut last_wake: Option<Instant> = None;
    loop {
        let now = Instant::now();
        let wall = current_time_ms();
        let rows = match crate::run_store_work(|| app.store().outgoing_joins()) {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(?error, "pending join store is unavailable");
                tasks.shutdown().await;
                return;
            }
        };
        active.retain(|room, (held, task)| {
            let current = rows.iter().any(|(id, join)| {
                id == room
                    && join == held
                    && !join.declined
                    && wall.is_none_or(|now| !expired(join, now))
            });
            if !current {
                task.abort();
                due.remove(room);
            }
            current
        });
        due.retain(|room, _| rows.iter().any(|(id, join)| id == room && !join.declined));
        let mut next: Option<Instant> = None;
        for (room, join) in rows {
            let Some(wall) = wall else {
                continue;
            };
            if expired(&join, wall) {
                finish_ask(&app, room, &join, Asked::Joined);
                due.remove(&room);
                continue;
            }
            let expires = now
                + Duration::from_millis(
                    join.requested_at_ms
                        .saturating_add(OUTGOING_JOIN_LIFETIME_MS)
                        .saturating_sub(wall),
                );
            next = Some(next.map_or(expires, |held| held.min(expires)));
            if join.declined || active.contains_key(&room) {
                continue;
            }
            let entry = due
                .entry(room)
                .or_insert((0, if started { now } else { now + BACKOFF[0] }));
            if entry.1 > now {
                next = Some(next.map_or(entry.1, |held| held.min(entry.1)));
            } else if tasks.len() < MAX_CONCURRENT_ASKS {
                let work = ask(join.clone());
                let captured = join.clone();
                let task = tasks.spawn(async move { (room, captured, work.await) });
                active.insert(room, (join, task));
            }
        }
        started = false;
        let wake = app.scoped_room_runtime.outgoing_join_wake();
        tokio::select! {
            () = cancel.cancelled() => { tasks.shutdown().await; return; }
            outcome = tasks.join_next_with_id(), if !tasks.is_empty() => {
                let completed = match outcome {
                    Some(Ok((id, (room, join, outcome)))) if active.get(&room).is_some_and(|(_, task)| task.id() == id) => Some((room, join, outcome)),
                    Some(Err(error)) => {
                        tracing::debug!(?error, "pending join attempt ended");
                        active.iter().find(|(_, (_, task))| task.id() == error.id()).map(|(room, (join, _))| (*room, join.clone(), Asked::Unchanged))
                    }
                    _ => None,
                };
                if let Some((room, join, outcome)) = completed {
                    active.remove(&room);
                    match finish_ask(&app, room, &join, outcome) {
                        Some(Asked::Unchanged) | Some(Asked::AwaitingApproval) => {
                            let entry = due.entry(room).or_insert((0, Instant::now()));
                            entry.0 = entry.0.saturating_add(1);
                            entry.1 = Instant::now() + BACKOFF[(entry.0 - 1).min(BACKOFF.len() - 1)];
                        }
                        _ => { due.remove(&room); }
                    }
                }
            }
            () = wake.notified() => {}
            () = sleep_until(next.unwrap_or(now)), if next.is_some() => {}
            routes = route_event(&mut invalidations), if invalidations_open => {
                if !routes { invalidations_open = false; }
                else if last_wake.is_none_or(|last| last.elapsed() >= WAKE_SPACING) {
                    last_wake = Some(Instant::now());
                    for entry in due.values_mut() { entry.1 = Instant::now(); }
                }
            }
        }
    }
}

// The caller owns this exact request, not any later request in the same room.
fn finish_ask(
    app: &Arc<HubApp>,
    room: RoomId,
    captured: &RoomScopedOutgoingJoin,
    outcome: Asked,
) -> Option<Asked> {
    crate::run_store_work(|| {
        let owner = app.scoped_rooms().room_owner(room).ok()?;
        let _guard = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match app.store().outgoing_join(room) {
            Ok(held) if held.as_ref() == Some(captured) => {}
            Ok(_) => return None,
            Err(error) => {
                tracing::warn!(?error, "pending join result could not read its owner");
                return Some(Asked::Unchanged);
            }
        }
        let changed = match outcome {
            Asked::Joined => match app.store().remove_outgoing_join(room) {
                Ok(changed) => changed,
                Err(error) => {
                    tracing::warn!(?error, "pending join completion was not saved");
                    return Some(Asked::Unchanged);
                }
            },
            Asked::Declined => {
                let declined = RoomScopedOutgoingJoin {
                    declined: true,
                    waiting_for_member: false,
                    ..captured.clone()
                };
                if let Err(error) = app.store().put_outgoing_join(room, &declined) {
                    tracing::warn!(?error, "pending join refusal was not saved");
                    return Some(Asked::Unchanged);
                }
                true
            }
            Asked::AwaitingApproval => {
                // #165: the link device answered, so the request waits for its
                // approval now, not for a member to come online.
                let awaiting = RoomScopedOutgoingJoin {
                    waiting_for_member: false,
                    ..captured.clone()
                };
                if awaiting == *captured {
                    false
                } else if let Err(error) = app.store().put_outgoing_join(room, &awaiting) {
                    tracing::warn!(?error, "pending join answer was not saved");
                    return Some(Asked::Unchanged);
                } else {
                    true
                }
            }
            Asked::Unchanged => false,
        };
        if changed {
            publish_changed(app);
        }
        Some(outcome)
    })
}

async fn route_event(events: &mut broadcast::Receiver<StateInvalidation>) -> bool {
    loop {
        match events.recv().await {
            Ok(event) if routes_changed(&event) => return true,
            Err(broadcast::error::RecvError::Lagged(_)) => return true,
            Err(broadcast::error::RecvError::Closed) => return false,
            _ => {}
        }
    }
}

fn routes_changed(event: &StateInvalidation) -> bool {
    event
        .scopes
        .as_slice()
        .contains(&StateInvalidationScope::NetworkRoutes)
}

/// What one ask came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Joined,
    Declined,
    /// The link device stored the request (#35) or answered that it holds it.
    AwaitingApproval,
    Unchanged,
}

async fn ask_again(client: &ScopedRoomSessionClient, join: &RoomScopedOutgoingJoin) -> Asked {
    let Ok(link) = ScopedJoinLink::parse(&join.link) else {
        return Asked::Declined;
    };
    let room_id = link.room_id();
    match client
        .redeem_join_link_since(
            link,
            join.display_name.clone(),
            join.note.clone(),
            Some(join.requested_at_ms),
        )
        .await
    {
        Ok(ScopedJoinLinkRedemption::Joined(_)) => Asked::Joined,
        Ok(ScopedJoinLinkRedemption::RequestPending(_))
        | Ok(ScopedJoinLinkRedemption::Queued(_)) => Asked::AwaitingApproval,
        Err(error) => {
            let outcome = asked_for_error(&error);
            tracing::debug!(room = ?room_id, ?error, ?outcome, "scoped join: asking about a pending request failed");
            outcome
        }
    }
}

pub(super) fn note_refusal(
    app: &Arc<HubApp>,
    link: &ScopedJoinLink,
    prior: &RoomScopedOutgoingJoin,
    error: &ScopedJoinLinkRedemptionError,
) {
    if !prior.declined
        && asked_for_error(error) == Asked::Declined
        && ScopedJoinLink::parse(&prior.link)
            .is_ok_and(|held| held.link_operation_id() == link.link_operation_id())
        && finish_ask(app, link.room_id(), prior, Asked::Declined) == Some(Asked::Declined)
    {
        app.scoped_room_runtime.outgoing_join_wake().notify_one();
    }
}

fn asked_for_error(error: &ScopedJoinLinkRedemptionError) -> Asked {
    use ScopedJoinLinkRedemptionError as E;
    match error {
        E::JoinRefused(ScopedJoinError::LinkRefused(code)) => asked_for_refusal(*code),
        E::IssuerBlocked
        | E::InvalidEndpointHint(_)
        | E::DialFailed(hub_net::ScopedLinkError::PeerLacksProtocol(_)) => Asked::Declined,
        _ if error.is_refusal() => Asked::Declined,
        _ => Asked::Unchanged,
    }
}

/// What a link device's typed refusal means for the waiting row. Every
/// refusal ends the wait except a full request book, which a member's
/// request leaving frees: a revoked, expired or used-up link answers
/// `POLICY_CLOSED`, and asking again never undoes a denial.
fn asked_for_refusal(code: RoomScopedJoinLinkRefusal) -> Asked {
    if code == RoomScopedJoinLinkRefusal::REQUEST_BOOK_FULL {
        Asked::Unchanged
    } else {
        Asked::Declined
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Arc<HubApp>) {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("p8-outgoing");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        (dir, app)
    }
    fn room(id: u8) -> RoomId {
        RoomId::from_bytes([id; 32])
    }
    fn row(id: u8, at: u64) -> RoomScopedOutgoingJoin {
        RoomScopedOutgoingJoin {
            link: id.to_string(),
            display_name: None,
            note: None,
            requested_at_ms: at,
            declined: false,
            waiting_for_member: false,
        }
    }
    #[test]
    fn a_serving_only_refusal_ends_a_previously_queued_join() {
        use hub_core::room_scoped_session::RoomScopedCloseCode;
        let (_dir, app) = fixture();
        let queued = RoomScopedOutgoingJoin {
            waiting_for_member: true,
            ..row(1, 10)
        };
        app.store().put_outgoing_join(room(1), &queued).unwrap();
        let refused = |code: RoomScopedCloseCode, delay| {
            asked_for_error(
                &ScopedJoinError::ClosedByPeer {
                    code: code.code(),
                    retry_after_ms: delay,
                }
                .into(),
            )
        };
        assert_eq!(
            refused(RoomScopedCloseCode::BUSY, Some(1_000)),
            Asked::Unchanged
        );
        let outcome = refused(RoomScopedCloseCode::UNAUTHORIZED, None);
        assert_eq!(outcome, Asked::Declined);
        assert_eq!(
            finish_ask(&app, room(1), &queued, outcome),
            Some(Asked::Declined)
        );
        let saved = app.store().outgoing_join(room(1)).unwrap().unwrap();
        assert!(saved.declined && !saved.waiting_for_member);
    }

    #[test]
    fn p8_an_old_outcome_cannot_remove_or_decline_a_replacement_request() {
        let (_dir, app) = fixture();
        let old = row(1, 10);
        let fresh = row(2, 11);
        app.store().put_outgoing_join(room(1), &fresh).unwrap();
        for result in [Asked::Joined, Asked::Declined] {
            assert_eq!(finish_ask(&app, room(1), &old, result), None);
            assert_eq!(
                app.store().outgoing_join(room(1)).unwrap(),
                Some(fresh.clone())
            );
        }
    }
    #[test]
    fn p165_an_answer_clears_waiting_for_member() {
        let (_dir, app) = fixture();
        let queued = RoomScopedOutgoingJoin {
            waiting_for_member: true,
            ..row(1, 10)
        };
        app.store().put_outgoing_join(room(1), &queued).unwrap();
        assert_eq!(
            finish_ask(&app, room(1), &queued, Asked::AwaitingApproval),
            Some(Asked::AwaitingApproval)
        );
        let held = app.store().outgoing_join(room(1)).unwrap().unwrap();
        assert!(!held.waiting_for_member);
        assert!(!held.declined);
    }

    /// PM-4: a revoked, expired or used-up link answers `POLICY_CLOSED`;
    /// ending its wait turns a waiting row declined, and its full request
    /// book stays the one transient refusal.
    #[test]
    fn p2_a_revoked_links_refusal_declines_a_waiting_join() {
        let (_dir, app) = fixture();
        let queued = RoomScopedOutgoingJoin {
            waiting_for_member: true,
            ..row(1, 10)
        };
        app.store().put_outgoing_join(room(1), &queued).unwrap();
        let asked = asked_for_refusal(RoomScopedJoinLinkRefusal::POLICY_CLOSED);
        assert_eq!(asked, Asked::Declined);
        assert_eq!(
            finish_ask(&app, room(1), &queued, asked),
            Some(Asked::Declined)
        );
        let held = app.store().outgoing_join(room(1)).unwrap().unwrap();
        assert!(held.declined);
        assert!(!held.waiting_for_member);
        assert_eq!(
            asked_for_refusal(RoomScopedJoinLinkRefusal::REQUEST_BOOK_FULL),
            Asked::Unchanged,
            "a full request book frees"
        );
        assert_eq!(
            asked_for_refusal(RoomScopedJoinLinkRefusal::ALREADY_MEMBER),
            Asked::Declined
        );
    }
    #[tokio::test]
    async fn p8_four_asks_fill_available_slots_and_a_fast_issuer_is_not_blocked() {
        let (_dir, app) = fixture();
        let now = current_time_ms().unwrap();
        for id in 0..6 {
            app.store()
                .put_outgoing_join(room(id), &row(id, now))
                .unwrap();
        }
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let work = tokio::spawn(run(
            Arc::clone(&app),
            move |join| {
                let gate = Arc::clone(&gate);
                let started = started.clone();
                async move {
                    let id: u8 = join.link.parse().unwrap();
                    started.send(id).unwrap();
                    if id != 2 {
                        gate.acquire().await.unwrap().forget();
                    }
                    Asked::Joined
                }
            },
            cancel.clone(),
        ));
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..5 {
            seen.insert(
                tokio::time::timeout(Duration::from_secs(2), starts.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        assert!(seen.contains(&2));
        assert!(app.store().outgoing_join(room(2)).unwrap().is_none());
        assert!(
            starts.try_recv().is_err(),
            "four blocked asks exhaust the concurrency budget"
        );
        cancel.cancel();
        work.await.unwrap();
        assert_eq!(
            app.store().outgoing_joins().unwrap().len(),
            5,
            "cancellation preserves pending intent"
        );
    }
    #[tokio::test]
    async fn p8_expiry_cancels_an_inflight_ask_without_waiting_for_another_event() {
        let (_dir, app) = fixture();
        let now = current_time_ms().unwrap();
        app.store()
            .put_outgoing_join(room(1), &row(1, now - OUTGOING_JOIN_LIFETIME_MS + 100))
            .unwrap();
        let cancel = CancellationToken::new();
        let work = tokio::spawn(run(
            Arc::clone(&app),
            |_| std::future::pending::<Asked>(),
            cancel.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.store().outgoing_join(room(1)).unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        cancel.cancel();
        work.await.unwrap();
    }
    #[tokio::test]
    async fn p8_view_invalidations_do_not_rearm_join_work() {
        let (_dir, app) = fixture();
        let mut events = app.subscribe_state_invalidations();
        let account = app.store().local_identity().unwrap().unwrap().account_id();
        let waiter = tokio::spawn(async move { route_event(&mut events).await });
        app.publish_state_invalidation(account, [StateInvalidationScope::SpaceList])
            .unwrap();
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        app.publish_state_invalidation(account, [StateInvalidationScope::NetworkRoutes])
            .unwrap();
        assert!(waiter.await.unwrap());
    }
}
