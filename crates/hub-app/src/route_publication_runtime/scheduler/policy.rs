//! Finite publication scheduling and startup acknowledgement. Queue admission
//! never claims remote acceptance, and due deadlines are consumed exactly once.
use super::super::{
    MAX_ROUTE_PUBLICATION_ATTEMPTS, PublicationSource, ROUTE_PUBLICATION_REFRESH_HORIZON_MS,
    RoutePublicationReport, RoutePublicationRuntimeError, RoutePublicationTrigger,
};
use crate::backoff::capped_doubling;
use crate::mailbox::authority::current::AuthorityPublishReport;
use std::time::Duration;
use tokio::{sync::oneshot, time::Instant};
/// The failed publications of one route, by its digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::route_publication_runtime) struct FailedAttempts {
    pub(in crate::route_publication_runtime) source: PublicationSource,
    pub(in crate::route_publication_runtime) count: u8,
}

pub(in crate::route_publication_runtime) struct StartupReplyGate {
    reply: Option<oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>>,
}

impl StartupReplyGate {
    pub(in crate::route_publication_runtime) const fn new(
        reply: oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>,
    ) -> Self {
        Self { reply: Some(reply) }
    }

    /// Answers the startup wait once the startup trigger enqueued its
    /// publication to the account's current authority sources.
    pub(in crate::route_publication_runtime) fn observe_enqueued(
        &mut self,
        trigger: RoutePublicationTrigger,
        route_generation: u64,
    ) {
        if trigger != RoutePublicationTrigger::Startup {
            return;
        }
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(Ok(RoutePublicationReport {
                route_generation,
                attempts: 1,
                ..RoutePublicationReport::default()
            }));
        }
    }
}

/// Clears `deadline` once it is due, so a fired deadline never fires again.
pub(in crate::route_publication_runtime) fn consume_due(
    deadline: &mut Option<Instant>,
    now: Instant,
) {
    if deadline.is_some_and(|due| due <= now) {
        *deadline = None;
    }
}

pub(in crate::route_publication_runtime) fn earliest_deadline(
    prepare: Option<Instant>,
    publish: Option<Instant>,
) -> Option<Instant> {
    prepare.into_iter().chain(publish).min()
}

/// Whether the current, not yet published route is to be sent now: nothing
/// is in flight, its failures left attempts, and its retry is due.
pub(in crate::route_publication_runtime) fn publication_due(
    in_flight: Option<PublicationSource>,
    failed: Option<FailedAttempts>,
    retry_deadline: Option<Instant>,
    now: Instant,
) -> bool {
    in_flight.is_none()
        && failed.is_none_or(|failed| failed.count < MAX_ROUTE_PUBLICATION_ATTEMPTS)
        && retry_deadline.is_none_or(|due| due <= now)
}

pub(in crate::route_publication_runtime) fn retry_delay_ms(attempts: u8) -> u64 {
    let nominal = capped_doubling(
        u32::from(attempts),
        Duration::from_secs(1),
        8,
        Duration::from_secs(300),
    );
    u64::try_from(crate::backoff::spread_down(nominal, 5).as_millis()).unwrap_or(u64::MAX)
}

/// When a route that expires at `expires_at_ms` is signed again: the horizon before it,
/// at least a second from now.
pub(in crate::route_publication_runtime) fn refresh_deadline(expires_at_ms: u64) -> Instant {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let wait_ms = expires_at_ms
        .saturating_sub(ROUTE_PUBLICATION_REFRESH_HORIZON_MS)
        .saturating_sub(now_ms)
        .max(1_000);
    Instant::now() + Duration::from_millis(wait_ms)
}

pub(in crate::route_publication_runtime) fn record_prepare_failure(attempts: &mut u8) -> bool {
    *attempts = attempts.saturating_add(1);
    *attempts < MAX_ROUTE_PUBLICATION_ATTEMPTS
}

/// Whether a finite turn may reset its failure budget. An unmergeable sibling authority is not
/// progress: another turn must read it again under the same bounded backoff.
pub(in crate::route_publication_runtime) fn publication_progressed(
    report: &AuthorityPublishReport,
) -> bool {
    (report.pages > 0 || report.control_progress || report.owner_sync_needed)
        && !report.union_pending
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(
        pages: usize,
        control_progress: bool,
        owner_sync_needed: bool,
        union_pending: bool,
    ) -> AuthorityPublishReport {
        AuthorityPublishReport {
            stores: 1,
            published: 1,
            recovered: 1,
            pages,
            authority_pages: 0,
            control_progress,
            authority_changed: false,
            owner_sync_needed,
            union_pending,
            stopped: Vec::new(),
        }
    }

    /// A sibling authority this device cannot merge is a failed attempt, not progress: counting
    /// it as progress skips the backoff and the attempt cap, so the turn repeats forever.
    #[test]
    fn a_pending_sibling_union_is_not_publication_progress() {
        assert!(!publication_progressed(&report(0, false, false, true)));
        assert!(!publication_progressed(&report(1, false, false, true)));
        assert!(publication_progressed(&report(1, false, false, false)));
    }
}
