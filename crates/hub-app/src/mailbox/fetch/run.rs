//! Fair store visits share one budget; only durable receive work authorizes ACKs.

use super::{
    FetchError, FetchIssue, FetchIssueKind, FetchLease, FetchReceiver, FetchReply, FetchReport,
    FetchStop, FetchTransport, budget::Budget, operations,
};
use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    mailbox::{
        frame_decode::PayloadStatus,
        ids::StoreId,
        inbox::{Pending, PendingEntry},
        ops::FrameKind,
        replies::PendingReply,
    },
};
use hub_crypto::EntropySource;
use std::collections::BTreeSet;

mod acknowledgements;
mod bodies;

pub(super) struct Turn {
    pub(super) budget: Budget,
    pub(super) report: FetchReport,
    pub(super) cursors: Vec<(StoreId, u64)>,
    pub(super) pause_get: bool,
}
impl Turn {
    pub(super) fn new<T: FetchTransport>(stores: &[T], old: &[(StoreId, u64)]) -> Self {
        Self {
            budget: Budget::new(),
            report: FetchReport::empty(),
            pause_get: false,
            cursors: stores
                .iter()
                .map(|store| {
                    (
                        store.store_id(),
                        old.iter()
                            .find(|(id, _)| *id == store.store_id())
                            .map_or(0, |(_, seq)| *seq),
                    )
                })
                .collect(),
        }
    }
    pub(super) fn issue(&mut self, store: StoreId, kind: FetchIssueKind) {
        let issue = FetchIssue { store, kind };
        if !self.report.issues.contains(&issue) {
            self.report.issues.push(issue);
        }
    }
    /// Keeps the earliest transient retry hint seen during this turn.
    pub(super) fn retry_after(&mut self, error: &FetchError) {
        if let Some(delay) = error.network_retry_after_ms() {
            self.report.network_retry_after_ms = Some(
                self.report
                    .network_retry_after_ms
                    .map_or(delay, |old| old.min(delay)),
            );
        }
    }
}

pub(super) async fn run<T: FetchTransport, R: FetchReceiver>(
    stores: &[T],
    receiver: &mut R,
    entropy: &mut impl EntropySource,
    lease: &FetchLease,
    preference: usize,
    deadline: tokio::time::Instant,
    turn: &mut Turn,
) -> Result<(), FetchError> {
    let mut finished = BTreeSet::new();
    // Empty pages may advance across skipped rows; do not turn that into an
    // unbounded scan during a wake. Later explicit triggers resume the hint.
    for _ in 0..4 {
        for offset in 0..stores.len() {
            let transport = stores
                .get((preference + offset) % stores.len())
                .ok_or(FetchError::Identity)?;
            let store = transport.store_id();
            if finished.contains(&store) {
                continue;
            }
            if receiver.store_unsupported(store, lease.clone()).await? {
                turn.issue(store, FetchIssueKind::Unsupported);
                finished.insert(store);
                continue;
            }
            if turn.budget.items == 0 {
                turn.report.stop = FetchStop::Items;
                return Ok(());
            }
            let limit = turn
                .budget
                .items
                .min(if stores.len() == 2 { 32 } else { 64 });
            let until = match super::super::resources::store_turn_deadline(
                deadline,
                stores.len() - finished.len(),
            ) {
                Ok(until) => until,
                Err(FetchError::Deadline) => {
                    turn.report.stop = FetchStop::Deadline;
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let visit = tokio::time::timeout_at(
                until,
                visit(
                    transport,
                    receiver,
                    entropy,
                    lease,
                    turn,
                    limit,
                    stores.len() == 2,
                ),
            )
            .await
            .unwrap_or(Err(FetchError::Deadline));
            match visit {
                Ok(false) => {
                    finished.insert(store);
                }
                Ok(true) => {}
                Err(FetchError::Budget) => return Err(FetchError::Budget),
                Err(FetchError::Repository(error)) => return Err(error.into()),
                Err(FetchError::Entropy(error)) => return Err(error.into()),
                Err(FetchError::Deadline) if tokio::time::Instant::now() >= deadline => {
                    turn.report.stop = FetchStop::Deadline;
                    return Ok(());
                }
                Err(error) => {
                    turn.retry_after(&error);
                    turn.issue(
                        store,
                        if matches!(error, FetchError::Client(_) | FetchError::Deadline) {
                            FetchIssueKind::Unavailable
                        } else {
                            FetchIssueKind::Invalid
                        },
                    );
                    finished.insert(store);
                }
            }
        }
        if finished.len() == stores.len() {
            break;
        }
    }
    Ok(())
}

async fn visit<T: FetchTransport, R: FetchReceiver>(
    transport: &T,
    receiver: &mut R,
    entropy: &mut impl EntropySource,
    lease: &FetchLease,
    turn: &mut Turn,
    limit: usize,
    share_bytes: bool,
) -> Result<bool, FetchError> {
    let store = transport.store_id();
    let after_seq = turn
        .cursors
        .iter()
        .find(|(id, _)| *id == store)
        .map_or(0, |(_, seq)| *seq);
    let pending = Pending {
        after_seq,
        limit: u8::try_from(limit).map_err(|_| FetchError::Budget)?,
        ext: Default::default(),
    };
    // The canonical reply type owns both entry and envelope overheads.
    let response = operations::exchange(
        (transport, lease),
        FrameKind::PENDING,
        &pending,
        1,
        PendingReply::wire_bound_for(limit).ok_or(FetchError::Budget)?,
        entropy,
        &mut turn.budget,
    )
    .await?;
    let raw = response.frames().first().ok_or(FetchError::Protocol)?;
    if matches!(raw.payload, PayloadStatus::Unknown { .. }) {
        receiver
            .retain_unknown(
                store,
                None,
                encode_canonical_body(&raw.frame)?,
                lease.clone(),
            )
            .await?;
        turn.issue(store, FetchIssueKind::Unsupported);
        return Ok(false);
    }
    let page: PendingReply = operations::decode(raw)?;
    if page.items.len() > limit
        || page.next_after < after_seq
        || (page.more && page.next_after == after_seq)
    {
        return Err(FetchError::Protocol);
    }
    let mut ids = Vec::with_capacity(page.items.len());
    let mut unknown = Vec::new();
    for item in page.items.as_slice() {
        let (seq, id, part) = PendingEntry::inspect(item)?;
        if seq <= after_seq || seq > page.next_after {
            return Err(FetchError::Protocol);
        }
        if !turn.budget.see(store, id) {
            return Err(FetchError::Protocol);
        }
        if part.is_some() {
            unknown.push(id);
        } else {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let evidence = if unknown.is_empty() {
        Vec::new()
    } else {
        encode_canonical_body(&raw.frame)?
    };
    drop(response);
    // A newer store's entry is parked against its own copy; the page continues.
    // Parking is idempotent per copy and bounded by the fetch-evidence pool.
    for id in unknown {
        match receiver
            .retain_unknown(store, Some(id), evidence.clone(), lease.clone())
            .await
        {
            Ok(()) => turn.issue(store, FetchIssueKind::Unsupported),
            Err(hub_store::mailbox::MailboxError::Capacity(_)) => {
                turn.issue(store, FetchIssueKind::Capacity);
            }
            Err(error) => return Err(error.into()),
        }
    }
    let mut plan = receiver.plan(store, ids.clone(), lease.clone()).await?;
    plan.missing.sort_unstable();
    if plan.missing.len() > ids.len()
        || plan
            .missing
            .windows(2)
            .any(|pair| pair.first() == pair.last())
        || plan.missing.iter().any(|id| ids.binary_search(id).is_err())
    {
        return Err(FetchError::Protocol);
    }
    acknowledgements::send(
        transport,
        receiver,
        entropy,
        lease,
        turn,
        plan.acknowledgements,
    )
    .await?;
    if !plan.missing.is_empty() {
        if plan.can_get && !turn.pause_get {
            bodies::get(
                transport,
                receiver,
                entropy,
                lease,
                turn,
                BoundedVec::new(plan.missing).map_err(|_| FetchError::Protocol)?,
                share_bytes,
            )
            .await?;
            let after = receiver.plan(store, Vec::new(), lease.clone()).await?;
            acknowledgements::send(
                transport,
                receiver,
                entropy,
                lease,
                turn,
                after.acknowledgements,
            )
            .await?;
        } else {
            turn.issue(store, FetchIssueKind::Capacity);
        }
    }
    receiver
        .checkpoint(store, page.next_after, page.more, lease.clone())
        .await?;
    if let Some((_, cursor)) = turn.cursors.iter_mut().find(|(id, _)| *id == store) {
        *cursor = if page.more { page.next_after } else { 0 };
    }
    Ok(page.more)
}
