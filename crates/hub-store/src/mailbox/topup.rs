//! Durable secondary top-up claims recheck current held history under the same writer.

use super::send_intent::{SendKey, transition_send_in_write};
use super::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, decode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        copy::{InnerKind, Wake},
        ids::StoreId,
        storage_types::client_send::{ClientSendRow, SendPhase},
    },
};
use redb::{ReadableDatabase, ReadableTable};

/// Existing immutable own-history candidate selected by a bounded Quit opportunity.
#[derive(Clone, Copy, Debug)]
pub struct TopUpCandidate {
    /// Frozen transport identity; never the semantic message dedup key.
    pub key: SendKey,
    /// Compact generation selected before the committing writer.
    pub expected_generation: u64,
    /// Existing semantic history subject identity.
    pub semantic_id: DeliveryId,
    /// Exact current history log sequence; superseded/deleted sources are refused.
    pub source_revision: u64,
    /// Frozen recipient manifest snapshot; current evidence must still select it.
    pub target_manifest: [u8; 32],
    /// Originally named secondary store.
    pub store: StoreId,
    /// Original immutable retention deadline in corrected milliseconds.
    pub not_after: u64,
    /// Exact persisted full Inner hash, including authority and extensions.
    pub inner_hash: [u8; 32],
}

impl MailboxRepository<'_> {
    /// Checkpoints secondary soft work before any network attempt. The caller
    /// supplies the freshly verified own target snapshot; the source is rechecked
    /// from the house history while this writer excludes concurrent history changes.
    pub fn begin_topup(
        &self,
        candidate: TopUpCandidate,
        current_target_manifest: [u8; 32],
        now_ms: u64,
    ) -> MailboxResult<ClientSendRow> {
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        let raw = write
            .open_table(schema::MAILBOX_SEND_META)?
            .get(candidate.key.encode().as_slice())?
            .ok_or(MailboxError::NotFound)?
            .value()
            .to_vec();
        let row: ClientSendRow = decode_canonical_body(&raw)?;
        let mut next = validate_candidate(&row, candidate, current_target_manifest, now_ms)?;
        super::control::check_current_manifest_in_write(
            &write,
            row.account,
            row.account,
            current_target_manifest,
        )?;
        let read = database.begin_read()?;
        let source = crate::message_archive::current_history_source(
            &read,
            row.account,
            row.source_revision,
            now_ms,
        )?
        .ok_or(MailboxError::StateChanged)?;
        if !matches_subject(&source, row.semantic_id) {
            return Err(MailboxError::StateChanged);
        }
        let inner = write
            .open_table(schema::MAILBOX_SEND_INNER)?
            .get(candidate.key.encode().as_slice())?
            .ok_or(MailboxError::Integrity("top-up frozen inner is absent"))?
            .value()
            .to_vec();
        if *blake3::hash(&inner).as_bytes() != candidate.inner_hash {
            return Err(MailboxError::Integrity("top-up frozen inner hash"));
        }
        next.soft_pending |= 2;
        next.due_at_ms = now_ms;
        let row =
            transition_send_in_write(&write, candidate.key, candidate.expected_generation, &next)?;
        write.commit()?;
        Ok(row)
    }
}

fn matches_subject(source: &crate::MessageArchiveHistoryEntry, semantic: DeliveryId) -> bool {
    use crate::MessageArchiveHistoryEntry;
    match source {
        MessageArchiveHistoryEntry::Message { message, .. } => message.delivery_id() == semantic,
        MessageArchiveHistoryEntry::Edit { edit, .. } => edit.target() == semantic,
        MessageArchiveHistoryEntry::Reaction { reaction, .. } => reaction.target() == semantic,
        MessageArchiveHistoryEntry::Poll { definition, .. } => definition.target() == semantic,
        MessageArchiveHistoryEntry::PollVote { vote, .. } => vote.target() == semantic,
        MessageArchiveHistoryEntry::PollEnd { end, .. } => end.target() == semantic,
        MessageArchiveHistoryEntry::Delete { target, .. } => *target == semantic,
        // Conversation markers have no delivery subject. Their exact current
        // log sequence is the source binding; do not invent a message identity.
        MessageArchiveHistoryEntry::Read { .. }
        | MessageArchiveHistoryEntry::ShareDecision { .. }
        | MessageArchiveHistoryEntry::AppUpdate { .. }
        | MessageArchiveHistoryEntry::SpaceReads { .. } => true,
        MessageArchiveHistoryEntry::Pin { target, .. } => *target == semantic,
    }
}

fn validate_candidate(
    row: &ClientSendRow,
    candidate: TopUpCandidate,
    current_target_manifest: [u8; 32],
    now_ms: u64,
) -> MailboxResult<ClientSendRow> {
    if SendKey::of(row) != candidate.key
        || row.generation != candidate.expected_generation
        || row.semantic_id != candidate.semantic_id
        || row.source_revision != candidate.source_revision
        || row.target_manifest != candidate.target_manifest
        || row.target_manifest != current_target_manifest
        || row.not_after != Some(candidate.not_after)
        || row.inner_hash != Some(candidate.inner_hash)
        || now_ms >= candidate.not_after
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
        return Err(MailboxError::StateChanged);
    }
    let mut destinations = row.destinations.as_slice().to_vec();
    let secondary = destinations
        .get_mut(1)
        .ok_or(MailboxError::InvalidInput("no named secondary"))?;
    let mut value = secondary.decode()?;
    let ticket = value.ticket.decode()?;
    let header = value
        .header
        .as_ref()
        .ok_or(MailboxError::Integrity("top-up header absent"))?
        .decode()?;
    if ticket.store_id != candidate.store
        || !ticket.grant_id.is_zero()
        || header.wake != Wake::NONE
        || header.not_after != candidate.not_after
    {
        return Err(MailboxError::ImmutableConflict);
    }
    if value.has_custody()? || value.unavailable {
        return Err(MailboxError::StateChanged);
    }
    value.retry_at_ms = now_ms;
    *secondary = CanonicalBytes::from_value(&value)?;
    let mut next = row.clone();
    next.destinations = BoundedVec::new(destinations)
        .map_err(|_| MailboxError::Integrity("top-up destinations"))?;
    Ok(next)
}

#[cfg(test)]
mod tests;
