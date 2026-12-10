//! Yapp data cleanup on this device.
//!
//! Two kinds of local Yapp data go without the person doing anything:
//!
//! - **The message is gone.** A text channel's app ends with its message and an app room's
//!   epoch with its pin ([`ScopedRoomUseCases::lane_app_live`]); its instance, updates, webview
//!   storage, hosted mark, activity row and update queue go ([`ScopedRoomUseCases::forget_lane_app`]).
//!   A DM's instance already goes in the very write that removes its message
//!   (`hub_store::message_archive`'s removal choke point), and a channel bundle is an attachment
//!   of its message, released with it (`super::attachment_release`). A message that stops showing
//!   notes a pass here ([`note_gone`]), so the cleanup follows the delete within a worker turn
//!   instead of waiting for the app to be opened again.
//! - **Not opened for 30 days.** Only the materialized state of a text channel app, which the
//!   channel builds again from its queued updates; the instance row stays, so the webview storage
//!   is never orphaned ([`hub_store::WebxdcStateRepository::clear_stale`]). The Yapp's own
//!   webview storage (its `localStorage`) is never part of this: it goes only when the person
//!   deletes it in Settings or its message is gone. A DM's state is its history log, an app room
//!   keeps its log, and a Yapp this device hosts is never touched.
//!
//! A pass reads one page of the account's instances by id ([`YAPP_CLEANUP_PAGE`]) per worker turn
//! and does one read per channel instance: no per-member work. A full pass runs at start and then
//! once a day; a message deletion runs a pass that only looks for gone messages, and only in the
//! rooms where a message stopped showing.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hub_core::{ids::RoomId, webxdc::WebxdcInstanceId};

use super::{ScopedRoomError, ScopedRoomUseCases};
use crate::HubApp;

/// The instances one pass page reads at most.
pub const YAPP_CLEANUP_PAGE: usize = 32;
/// How often a full pass (gone messages and stale instances) runs.
const FULL_PASS_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// What one page did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct YappCleanupPage {
    /// Instance rows read.
    pub scanned: usize,
    /// Instances whose message (or app room epoch) is gone, forgotten with all they held.
    pub gone: usize,
    /// Stale channel instances whose rebuildable state was cleared.
    pub cleared: usize,
    /// Stale instances this device hosts, kept.
    pub kept_hosted: usize,
    pub freed_bytes: u64,
    /// Where the next page starts; `None` at the end of the account's instances.
    pub next: Option<WebxdcInstanceId>,
}

/// What the automatic cleanup did since this process started, for Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct YappCleanupStatus {
    /// When the last full pass ended.
    pub last_pass_at_ms: Option<u64>,
    pub freed_bytes: u64,
    /// Instances forgotten or cleared.
    pub cleaned: u64,
}

#[derive(Default)]
pub(crate) struct YappCleanup(Mutex<Schedule>);

#[derive(Default)]
struct Schedule {
    /// A pass is under way and continues after `cursor`.
    running: bool,
    /// The pass under way also clears stale instances.
    stale: bool,
    /// The rooms the pass under way looks in; `None` for every room.
    rooms: Option<BTreeSet<RoomId>>,
    cursor: Option<WebxdcInstanceId>,
    next_full_at: Option<Instant>,
    /// The rooms where a message stopped showing since the last pass began.
    gone_rooms: BTreeSet<RoomId>,
    status: YappCleanupStatus,
}

impl YappCleanup {
    fn schedule(&self) -> std::sync::MutexGuard<'_, Schedule> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A message of `room_id` stopped showing: the next worker turn looks there for Yapps whose
/// message is gone.
pub(crate) fn note_gone(app: &HubApp, room_id: RoomId) {
    app.scoped_room_runtime
        .yapp_cleanup
        .schedule()
        .gone_rooms
        .insert(room_id);
}

/// What the automatic cleanup did since start.
#[must_use]
pub fn yapp_cleanup_status(app: &HubApp) -> YappCleanupStatus {
    app.scoped_room_runtime.yapp_cleanup.schedule().status
}

/// Runs one page of a due pass, if one is due; whether more pages wait.
pub(crate) fn run_due(app: &Arc<HubApp>, now_ms: u64) -> bool {
    let cleanup = &app.scoped_room_runtime.yapp_cleanup;
    let (after, stale, rooms) = {
        let mut schedule = cleanup.schedule();
        if !schedule.running {
            let now = Instant::now();
            if schedule.next_full_at.is_none_or(|at| now >= at) {
                schedule.next_full_at = Some(now + FULL_PASS_EVERY);
                schedule.stale = true;
                schedule.rooms = None;
                schedule.gone_rooms.clear();
            } else if !schedule.gone_rooms.is_empty() {
                schedule.stale = false;
                schedule.rooms = Some(std::mem::take(&mut schedule.gone_rooms));
            } else {
                return false;
            }
            schedule.running = true;
            schedule.cursor = None;
        }
        (schedule.cursor, schedule.stale, schedule.rooms.clone())
    };
    let page = crate::run_store_work(|| {
        app.scoped_rooms().yapp_cleanup_page(
            after.as_ref(),
            YAPP_CLEANUP_PAGE,
            rooms.as_ref(),
            stale,
            now_ms,
        )
    });
    let mut schedule = cleanup.schedule();
    match page {
        Ok(page) => {
            schedule.cursor = page.next;
            schedule.running = page.next.is_some();
            let status = &mut schedule.status;
            status.freed_bytes = status.freed_bytes.saturating_add(page.freed_bytes);
            status.cleaned = status
                .cleaned
                .saturating_add((page.gone + page.cleared) as u64);
            if !schedule.running && stale {
                schedule.status.last_pass_at_ms = Some(now_ms);
            }
            if page.gone + page.cleared > 0 {
                tracing::debug!(
                    gone = page.gone,
                    cleared = page.cleared,
                    freed = page.freed_bytes,
                    "Yapp data cleanup page"
                );
            }
        }
        Err(error) => {
            // No account yet, or a store error: the pass ends; the next one is due as usual.
            tracing::debug!(?error, "Yapp data cleanup deferred");
            schedule.running = false;
        }
    }
    schedule.running
}

/// The room and lane of a channel instance whose updates the queue holds.
fn lane_ids(
    record: &hub_store::WebxdcInstance,
) -> Option<(RoomId, hub_core::ids::RoomOperationId)> {
    match record.place {
        hub_store::WebxdcPlace::Channel {
            room_id,
            create_operation_id,
            ..
        } => Some((room_id, create_operation_id)),
        _ => None,
    }
}

impl ScopedRoomUseCases {
    /// One page of the cleanup (see the module doc): reads at most `limit` instances after
    /// `after`, forgets those whose message or app room epoch is gone (only in `rooms`, when
    /// given) and, with `stale`, clears those not opened for 30 days at `now_ms`.
    pub fn yapp_cleanup_page(
        &self,
        after: Option<&WebxdcInstanceId>,
        limit: usize,
        rooms: Option<&BTreeSet<RoomId>>,
        stale: bool,
        now_ms: u64,
    ) -> Result<YappCleanupPage, ScopedRoomError> {
        let account = self.local_account_id()?;
        let webxdc = self.app.store().webxdc_state();
        let page = webxdc.instances_page(account, after, limit)?;
        let mut done = YappCleanupPage {
            scanned: page.scanned,
            next: page.next,
            ..YappCleanupPage::default()
        };
        let mut kept = Vec::with_capacity(page.instances.len());
        for record in page.instances {
            let looked_at = match record.place {
                // A DM instance goes with its message in the store's own write.
                hub_store::WebxdcPlace::Dm { .. } => false,
                hub_store::WebxdcPlace::Channel { room_id, .. }
                | hub_store::WebxdcPlace::AppRoom { room_id, .. } => {
                    rooms.is_none_or(|rooms| rooms.contains(&room_id))
                }
            };
            if !looked_at {
                kept.push(record.instance);
                continue;
            }
            match self.lane_app_live(&record) {
                Ok(true) => kept.push(record.instance),
                Ok(false) => {
                    let bytes = webxdc.local_bytes(account, &record)?.total();
                    self.forget_lane_app(&record)?;
                    done.gone += 1;
                    done.freed_bytes = done.freed_bytes.saturating_add(bytes);
                }
                // A room this device cannot read now stays for a later pass.
                Err(error) => {
                    tracing::debug!(?error, "a Yapp's place could not be read; kept");
                    kept.push(record.instance);
                }
            }
        }
        if stale {
            let sweep = webxdc.clear_stale(account, &kept, now_ms)?;
            done.cleared = sweep.cleared;
            // The rows stay; their updates wait in the queue for the next open or sync.
            for instance in &sweep.cleared_instances {
                if let Some(record) = webxdc.instance(account, instance)?
                    && let Some((room_id, create_operation_id)) = lane_ids(&record)
                {
                    super::index::requeue_app_updates(
                        self.app.store(),
                        room_id,
                        create_operation_id,
                    )?;
                }
            }
            done.kept_hosted = sweep.kept_hosted;
            done.freed_bytes = done.freed_bytes.saturating_add(sweep.freed_bytes);
        }
        Ok(done)
    }
}
