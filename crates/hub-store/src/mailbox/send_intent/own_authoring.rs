//! The source history transaction stages one author-excluded, sealed own carrier before grace.

use super::*;
use crate::{DmSiblingCarrierIntent, MessageArchiveHistoryEntry};
use hub_core::{
    dm_history::DM_SIBLING_COPY_CONTENT_TYPE,
    mailbox::storage_types::client_control::ClientAuthorityRow,
    manifest::DeviceManifest,
    packet::PacketEnvelope,
    wire::{PacketKind, PayloadClass},
};
use hub_crypto::DeviceKeyBundle;

/// Exactly one newly sealed packet and its independent outer intent seed; never log these inputs.
pub struct ComposedOwnCarrier {
    /// Own-addressed packet whose snapshot omits the author.
    pub packet: PacketEnvelope,
    /// Independent random deterministic-retry seed.
    pub intent_seed: [u8; 32],
}
/// Sealing adapter over the same decrypted semantic entry used by live DM history.
/// It performs no database or network operation; its entropy is prepared before the writer.
pub trait OwnHistoryComposer: Send + Sync {
    /// Seals the actual appended log sequence for every non-author snapshot device.
    fn compose(
        &self,
        manifest: &DeviceManifest,
        intent: &DmSiblingCarrierIntent,
        entry: &MessageArchiveHistoryEntry,
    ) -> MailboxResult<ComposedOwnCarrier>;
}
/// Closed current local/owner snapshot used only during the source history write.
pub struct OwnHistoryAuthor<'a> {
    local: super::super::inbox_state::local::LocalReceiveWitness,
    owner: [u8; 32],
    manifest: DeviceManifest,
    composer: &'a dyn OwnHistoryComposer,
}
impl MailboxRepository<'_> {
    /// Moves a read frontier and stages its exact own-history carrier in that writer.
    pub fn mark_read_with_own_history(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        archive_seq: u64,
        now_ms: u64,
        composer: &dyn OwnHistoryComposer,
    ) -> MailboxResult<(u64, bool)> {
        self.require_own_history_actor(device, account)?;
        let author = self.prepare_own_history_author(device, composer)?;
        self.store
            .message_archive()
            .mark_read_with_author(
                account,
                peer,
                archive_seq,
                now_ms,
                author.is_some(),
                author.as_ref(),
            )
            .map_err(Into::into)
    }
    fn require_own_history_actor(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
    ) -> MailboxResult<()> {
        let identity = self
            .store
            .local_identity()?
            .ok_or(MailboxError::PendingAuthority)?;
        if identity.account_id() != account
            || identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(())
    }
    /// Captures current own authority without root signing material. No other
    /// active device or an unconfigured mailbox needs no own carrier.
    pub fn prepare_own_history_author<'a>(
        &self,
        device: &DeviceKeyBundle,
        composer: &'a dyn OwnHistoryComposer,
    ) -> MailboxResult<Option<OwnHistoryAuthor<'a>>> {
        let identity = self
            .store
            .local_identity()?
            .ok_or(MailboxError::PendingAuthority)?;
        let account = identity.account_id();
        let Some(owner) = self.current_control_image(account)? else {
            return Ok(None);
        };
        let local = self.local_receive_witness(account, device)?;
        let read = self.store.database().begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_AUTHORITIES)?
            .get(super::super::control::meta_key(account, account).as_slice())?
            .map(|raw| decode_canonical_body::<ClientAuthorityRow>(raw.value()))
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        if row.account != account || row.peer != account || row.read_only {
            return Err(MailboxError::PendingAuthority);
        }
        let manifest = row
            .manifest
            .ok_or(MailboxError::PendingAuthority)?
            .decode()?;
        if !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id != device.device_id()
                    || entry.device_generation != device.generation()
            })
        {
            return Ok(None);
        }
        Ok(Some(OwnHistoryAuthor {
            local,
            owner: owner.fingerprint(),
            manifest,
            composer,
        }))
    }
}

/// Shares the source author's writer; optional capacity retains the small unsent carrier intent.
pub(crate) fn stage_own_history_in_write(
    store: &crate::Store,
    tx: &redb::WriteTransaction,
    author: &OwnHistoryAuthor<'_>,
    prepared: &crate::message_archive::PreparedDirectMessage,
) -> MailboxResult<bool> {
    let Some((intent, entry)) =
        crate::message_archive::carrier::mailbox::prepared_carrier_in_write(tx, prepared)?
    else {
        return Ok(false);
    };
    stage_entry_in_write(store, tx, author, &intent, &entry)
}
/// Validates one exact appended semantic entry, admits its sealed bytes and retires its source intent.
pub(crate) fn stage_entry_in_write(
    store: &crate::Store,
    tx: &redb::WriteTransaction,
    author: &OwnHistoryAuthor<'_>,
    intent: &DmSiblingCarrierIntent,
    entry: &MessageArchiveHistoryEntry,
) -> MailboxResult<bool> {
    let draft = match prepare_draft(store, tx, author, intent, entry) {
        Ok(draft) => draft,
        Err(error @ MailboxError::Store(_)) => return Err(error),
        Err(_) => return Ok(false),
    };
    match insert_compact_send_in_write(tx, &draft) {
        Ok(_) => {}
        Err(MailboxError::Capacity(_)) => return Ok(false),
        Err(error) => return Err(error),
    }
    crate::message_archive::carrier::mailbox::settle_in_write(tx, intent)?;
    Ok(true)
}
fn prepare_draft(
    store: &crate::Store,
    tx: &redb::WriteTransaction,
    author: &OwnHistoryAuthor<'_>,
    intent: &DmSiblingCarrierIntent,
    entry: &MessageArchiveHistoryEntry,
) -> MailboxResult<CompactSend> {
    let sequence = match entry {
        MessageArchiveHistoryEntry::Message { history_seq, .. }
        | MessageArchiveHistoryEntry::Edit { history_seq, .. }
        | MessageArchiveHistoryEntry::Delete { history_seq, .. }
        | MessageArchiveHistoryEntry::Reaction { history_seq, .. }
        | MessageArchiveHistoryEntry::Read { history_seq, .. }
        | MessageArchiveHistoryEntry::Pin { history_seq, .. }
        | MessageArchiveHistoryEntry::Poll { history_seq, .. }
        | MessageArchiveHistoryEntry::PollVote { history_seq, .. }
        | MessageArchiveHistoryEntry::PollEnd { history_seq, .. }
        | MessageArchiveHistoryEntry::ShareDecision { history_seq, .. }
        | MessageArchiveHistoryEntry::AppUpdate { history_seq, .. }
        | MessageArchiveHistoryEntry::SpaceReads { history_seq, .. } => *history_seq,
    };
    if sequence != intent.history_seq {
        return Err(MailboxError::ImmutableConflict);
    }
    author.local.check(store, store.database_generation(), tx)?;
    let account = author.local.identity.account_id();
    if intent.subject.account_id() != account {
        return Err(MailboxError::InvalidInput("own carrier account"));
    }
    let owner = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(super::super::control::owner_key(account).as_slice())?
        .map(|raw| *blake3::hash(raw.value()).as_bytes());
    if owner != Some(author.owner) {
        return Err(MailboxError::StateChanged);
    }
    super::super::control::check_current_manifest_in_write(
        tx,
        account,
        account,
        author.manifest.manifest_id.into_bytes(),
    )?;
    let composed = author.composer.compose(&author.manifest, intent, entry)?;
    validate(author, intent, &composed.packet)?;
    let semantic = match entry {
        MessageArchiveHistoryEntry::Message { message, .. } => message.delivery_id(),
        MessageArchiveHistoryEntry::Edit { edit, .. } => edit.target(),
        MessageArchiveHistoryEntry::Delete { target, .. } => *target,
        MessageArchiveHistoryEntry::Reaction { reaction, .. } => reaction.target(),
        MessageArchiveHistoryEntry::Poll { definition, .. } => definition.target(),
        MessageArchiveHistoryEntry::PollVote { vote, .. } => vote.target(),
        MessageArchiveHistoryEntry::PollEnd { end, .. } => end.target(),
        MessageArchiveHistoryEntry::Read { .. }
        | MessageArchiveHistoryEntry::ShareDecision { .. }
        | MessageArchiveHistoryEntry::AppUpdate { .. }
        | MessageArchiveHistoryEntry::SpaceReads { .. } => intent.delivery_id,
        MessageArchiveHistoryEntry::Pin { target, .. } => *target,
    };
    CompactSend::own_history(
        &composed.packet,
        semantic,
        intent.history_seq,
        composed.intent_seed,
    )
}
fn validate(
    author: &OwnHistoryAuthor<'_>,
    intent: &DmSiblingCarrierIntent,
    packet: &PacketEnvelope,
) -> MailboxResult<()> {
    let identity = author.local.identity;
    if packet.from_account != identity.account_id()
        || packet.to_account != identity.account_id()
        || packet.from_device != identity.device_id()
        || packet.from_device_generation != identity.device_generation()
        || packet.delivery_id != intent.delivery_id
        || packet.delivery_revision != intent.revision
        || packet.packet_seq != u64::from(intent.revision)
        || packet.created_at_ms != intent.created_at_ms
        || packet.sender_manifest_id != author.manifest.manifest_id
        || packet.recipient_manifest_id != author.manifest.manifest_id
        || packet.kind != PacketKind::GENERIC
        || packet.payload_class != PayloadClass::INLINE
        || packet.schema_version != 1
        || packet.content_type.as_str() != DM_SIBLING_COPY_CONTENT_TYPE
    {
        return Err(MailboxError::InvalidInput(
            "own carrier immutable authoring scope",
        ));
    }
    let targets = author
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .filter(|entry| {
            entry.device_id != identity.device_id()
                || entry.device_generation != identity.device_generation()
        })
        .collect::<Vec<_>>();
    let expected = targets
        .iter()
        .map(|entry| (entry.device_id, entry.device_generation))
        .collect::<std::collections::BTreeSet<_>>();
    let actual = packet
        .recipient_key_slots
        .as_slice()
        .iter()
        .map(|slot| (slot.target_device, slot.target_device_generation))
        .collect::<std::collections::BTreeSet<_>>();
    if actual != expected
        || packet.recipient_key_slots.len() != targets.len()
        || packet.recipient_key_slots.as_slice().iter().any(|slot| {
            !targets.iter().any(|entry| {
                slot.target_device == entry.device_id
                    && slot.target_device_generation == entry.device_generation
            })
        })
    {
        return Err(MailboxError::InvalidInput(
            "own carrier must exclude author and include the frozen siblings",
        ));
    }
    let own = author
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
        })
        .ok_or(MailboxError::StateChanged)?;
    hub_crypto::verify_packet_signature(own.signing_public_key, packet)?;
    Ok(())
}

#[cfg(test)]
mod tests;
