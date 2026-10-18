//! #35: the join requests this device sent and waits on.
//!
//! A join link that answers "request stored" leaves a row
//! (`hub_store::RoomScopedOutgoingJoin`): the Space shows as waiting for
//! approval, across restarts, until the join completes, its owner cancels it,
//! the Space declines it, or [`OUTGOING_JOIN_LIFETIME_MS`] passes.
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
    task::JoinHandle,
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
            })
            .collect())
    }

    /// Stops waiting on the request for `room_id`, or dismisses its refusal:
    /// only this device forgets it; a later approval is not joined through.
    /// Whether there was one.
    pub fn cancel_pending_join(&self, room_id: RoomId) -> Result<bool, ScopedRoomError> {
        let removed = self.app.store().remove_outgoing_join(room_id)?;
        if removed {
            tracing::info!(room = ?room_id, "scoped join: a pending join request was cancelled");
            changed(&self.app);
        }
        Ok(removed)
    }
}

/// Whether this device waits on a request for `room_id`.
pub(super) fn waiting(app: &HubApp, room_id: RoomId) -> bool {
    matches!(app.store().outgoing_join(room_id), Ok(Some(join)) if !join.declined)
}

/// Notes what a redemption of `link`, asked at `asked_at_ms`, came to: a
/// stored request is waited on, a join ends any wait.
pub(super) fn note_redeemed(
    app: &HubApp,
    link: &ScopedJoinLink,
    display_name: Option<String>,
    note: Option<String>,
    asked_at_ms: Option<u64>,
    redemption: ScopedJoinLinkRedemption,
) {
    match redemption {
        ScopedJoinLinkRedemption::Joined(room_id) => {
            if matches!(app.store().remove_outgoing_join(room_id), Ok(true)) {
                changed(app);
            }
        }
        ScopedJoinLinkRedemption::RequestPending(room_id) => {
            let (Some(requested_at_ms), Ok(text)) = (asked_at_ms, link.clone().into_text()) else {
                tracing::warn!(room = ?room_id, "scoped join: a pending request is not kept");
                return;
            };
            let join = RoomScopedOutgoingJoin {
                link: text,
                display_name,
                note,
                requested_at_ms,
                declined: false,
            };
            if let Err(error) = app.store().put_outgoing_join(room_id, &join) {
                tracing::warn!(room = ?room_id, ?error, "scoped join: a pending request is not kept");
                return;
            }
            changed(app);
        }
    }
}

fn expired(join: &RoomScopedOutgoingJoin, now_ms: u64) -> bool {
    now_ms.saturating_sub(join.requested_at_ms) >= OUTGOING_JOIN_LIFETIME_MS
}

/// The Space list shows waiting requests: it reads them again, and the task
/// looks at its rows again.
fn changed(app: &HubApp) {
    app.scoped_room_runtime.outgoing_join_wake().notify_one();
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
    tokio::spawn(run(app, client, cancel))
}

async fn run(app: Arc<HubApp>, client: ScopedRoomSessionClient, cancel: CancellationToken) {
    let mut invalidations = app.subscribe_state_invalidations();
    let mut invalidations_open = true;
    // Per waiting room: the asks that changed nothing, and when the next is.
    let mut due: BTreeMap<RoomId, (usize, Instant)> = BTreeMap::new();
    let mut started = true;
    let mut last_wake: Option<Instant> = None;
    loop {
        let now = Instant::now();
        let rows = app.store().outgoing_joins().unwrap_or_else(|error| {
            tracing::warn!(?error, "scoped join: the pending requests are unreadable");
            Vec::new()
        });
        due.retain(|room_id, _| {
            rows.iter()
                .any(|(room, join)| room == room_id && !join.declined)
        });
        let mut next: Option<Instant> = None;
        for (room_id, join) in rows {
            if current_time_ms().is_some_and(|now_ms| expired(&join, now_ms)) {
                if matches!(app.store().remove_outgoing_join(room_id), Ok(true)) {
                    tracing::info!(room = ?room_id, "scoped join: a pending request expired");
                    changed(&app);
                }
                continue;
            }
            if join.declined {
                continue;
            }
            let first = if started { now } else { now + BACKOFF[0] };
            let entry = due.entry(room_id).or_insert((0, first));
            if entry.1 > now {
                next = Some(next.map_or(entry.1, |next| next.min(entry.1)));
                continue;
            }
            let outcome = tokio::select! {
                () = cancel.cancelled() => return,
                outcome = ask_again(&client, &join) => outcome,
            };
            match outcome {
                Asked::Joined => {
                    let _ = app.store().remove_outgoing_join(room_id);
                    due.remove(&room_id);
                    changed(&app);
                    continue;
                }
                Asked::Declined => {
                    if waiting(&app, room_id) {
                        let declined = RoomScopedOutgoingJoin {
                            declined: true,
                            ..join
                        };
                        if let Err(error) = app.store().put_outgoing_join(room_id, &declined) {
                            tracing::warn!(room = ?room_id, ?error, "scoped join: a refusal is not kept");
                        }
                        changed(&app);
                    }
                    due.remove(&room_id);
                    continue;
                }
                Asked::Unchanged => {
                    entry.0 = entry.0.saturating_add(1);
                    entry.1 = Instant::now() + BACKOFF[(entry.0 - 1).min(BACKOFF.len() - 1)];
                }
            }
            next = Some(next.map_or(entry.1, |next| next.min(entry.1)));
        }
        started = false;
        let wake = app.scoped_room_runtime.outgoing_join_wake();
        tokio::select! {
            () = cancel.cancelled() => return,
            () = wake.notified() => {}
            () = sleep_until(next.unwrap_or(now)), if next.is_some() => {}
            event = invalidations.recv(), if invalidations_open && next.is_some() => {
                match event {
                    Ok(event) if routes_changed(&event) => {
                        let spaced = last_wake.is_none_or(|last| last.elapsed() >= WAKE_SPACING);
                        if spaced {
                            last_wake = Some(Instant::now());
                            for entry in due.values_mut() {
                                entry.1 = Instant::now();
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => invalidations_open = false,
                    _ => {}
                }
            }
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
enum Asked {
    Joined,
    Declined,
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
        Ok(ScopedJoinLinkRedemption::RequestPending(_)) => Asked::Unchanged,
        Err(ScopedJoinLinkRedemptionError::JoinRefused(ScopedJoinError::LinkRefused(code)))
            if code == RoomScopedJoinLinkRefusal::POLICY_CLOSED
                || code == RoomScopedJoinLinkRefusal::NOT_PERMITTED =>
        {
            tracing::info!(room = ?room_id, code = code.code(), "scoped join: a pending request was refused");
            Asked::Declined
        }
        Err(error) => {
            tracing::debug!(room = ?room_id, ?error, "scoped join: asking about a pending request failed");
            Asked::Unchanged
        }
    }
}
