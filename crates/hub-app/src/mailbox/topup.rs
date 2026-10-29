//! Explicit Quit top-up selection over actual sibling-history evidence, with one shared budget.
use hub_core::mailbox::{
    copy::{InnerKind, Wake},
    storage_types::client_send::{ClientSendRow, SendPhase},
};
use hub_store::mailbox::{MailboxError, MailboxResult, send_intent::SendKey};
mod runner;
pub use runner::{TopUpIo, TopUpReport, TopUpStop, run_quit_topup};

/// Whole Quit opportunity, including candidate selection, persistence and networking.
pub const QUIT_TOPUP_MS: u64 = 3000;
/// At most this many oldest eligible locally held items are selected for Quit.
pub const QUIT_TOPUP_ITEMS: usize = 64;
/// Actual sibling-history knowledge; a store commitment is deliberately not an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiblingPossession {
    /// Every current sibling is confirmed to hold the semantic item.
    Complete,
    /// At least one current sibling is known to lack it.
    Missing,
    /// No durable sibling progress establishes complete possession.
    Unknown,
}
/// Current local source evidence supplied by the existing history adapter.
#[derive(Clone, Copy, Debug)]
pub struct TopUpEvidence {
    /// This device durably holds the original semantic history item.
    pub held: bool,
    /// Current source revision; stale prepared rows cannot be carried.
    pub source_revision: u64,
    /// Exact original target snapshot; changed snapshots need new intents.
    pub target_manifest: [u8; 32],
    /// Actual sibling history evidence, never a server bitmap guess.
    pub siblings: SiblingPossession,
}
/// Existing immutable top-up binding, checked again by the repository before commit.
pub use hub_store::mailbox::topup::TopUpCandidate;
/// Injected monotonic Quit clock; the same start is used across every scan/network action.
pub struct TopUpWindow {
    started_ms: u64,
    selected: std::collections::BTreeSet<SendKey>,
}
impl TopUpWindow {
    /// Starts before the first repository scan, not after selecting candidates.
    pub const fn new(monotonic_ms: u64) -> Self {
        Self {
            started_ms: monotonic_ms,
            selected: std::collections::BTreeSet::new(),
        }
    }
    /// Whether another bounded step may start within the original three-second window.
    pub fn remaining(&self, monotonic_ms: u64) -> u64 {
        monotonic_ms
            .checked_sub(self.started_ms)
            .map_or(0, |elapsed| QUIT_TOPUP_MS.saturating_sub(elapsed))
    }
    /// Considers one candidate from the repository's oldest-first bounded index page.
    pub fn consider(
        &mut self,
        row: &ClientSendRow,
        evidence: TopUpEvidence,
        monotonic_ms: u64,
        now_ms: u64,
    ) -> MailboxResult<Option<TopUpCandidate>> {
        if self.selected.len() >= QUIT_TOPUP_ITEMS
            || self.selected.contains(&SendKey::of(row))
            || self.remaining(monotonic_ms) == 0
            || !evidence.held
            || evidence.siblings == SiblingPossession::Complete
            || evidence.source_revision != row.source_revision
            || evidence.target_manifest != row.target_manifest
            || row.kind != InnerKind::OWN_HISTORY
            || matches!(
                row.phase,
                SendPhase::CANCEL_PENDING
                    | SendPhase::CANCELED
                    | SendPhase::EXPIRED
                    | SendPhase::PROTECTION_INCOMPLETE
                    | SendPhase::FEATURE_UNAVAILABLE
                    | SendPhase::INTEGRITY_BLOCKED
            )
        {
            return Ok(None);
        }
        let (Some(not_after), Some(inner_hash)) = (row.not_after, row.inner_hash) else {
            return Ok(None);
        };
        if now_ms >= not_after {
            return Ok(None);
        }
        let Some(secondary) = row.destinations.as_slice().get(1) else {
            return Ok(None);
        };
        let secondary = secondary.decode()?;
        if secondary.has_custody()? || secondary.unavailable {
            return Ok(None);
        }
        let header = secondary
            .header
            .ok_or(MailboxError::Integrity("top-up header missing"))?
            .decode()?;
        if header.wake != Wake::NONE || header.not_after != not_after {
            return Err(MailboxError::ImmutableConflict);
        }
        self.selected.insert(SendKey::of(row));
        Ok(Some(TopUpCandidate {
            key: SendKey::of(row),
            expected_generation: row.generation,
            target_manifest: row.target_manifest,
            semantic_id: row.semantic_id,
            source_revision: row.source_revision,
            store: secondary.ticket.decode()?.store_id,
            not_after,
            inner_hash,
        }))
    }
}
/// Commits resumable S work through the source-checking repository before networking.
pub fn begin_topup(
    repository: &hub_store::mailbox::MailboxRepository<'_>,
    candidate: TopUpCandidate,
    current_target_manifest: [u8; 32],
    now_ms: u64,
) -> MailboxResult<ClientSendRow> {
    repository.begin_topup(candidate, current_target_manifest, now_ms)
}
#[cfg(test)]
mod tests;
