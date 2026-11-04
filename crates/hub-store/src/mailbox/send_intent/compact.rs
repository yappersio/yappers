//! Compact authoring intent is separate from bounded materialized network bytes.
use super::*;
use hub_core::{
    mailbox::{receipt::DeviceReceipt, request::TicketExchange},
    packet::PacketEnvelope,
};
use redb::WriteTransaction;

/// Inputs prepared before the existing outbox's writer begins.
#[derive(Clone, Copy)]
pub struct PacketSendOptions {
    /// Fresh 32-byte intent seed; independent of packet sealing entropy.
    pub intent_seed: [u8; 32],
    /// Whether positive recipient persistence/read evidence is permitted.
    pub receipts_allowed: bool,
}
/// Prepared compact metadata; it grants no network permission before ticket validation.
#[derive(Clone)]
pub struct CompactSend {
    row: ClientSendRow,
    artifact: Option<Vec<u8>>,
}
impl CompactSend {
    /// Creates one ordinary ticket-exchange send for a root-confirmed provider generation.
    pub fn provider_update(
        exchange: &TicketExchange,
        created_at_ms: u64,
        seed: [u8; 32],
        tickets: &[StoreTicket],
        generation: u32,
    ) -> MailboxResult<Self> {
        if exchange.ticket.decode()?.ext.provider_revision != Some(generation)
            || exchange.ext.bootstrap.is_none()
        {
            return Err(MailboxError::InvalidInput("provider update generation"));
        }
        let mut draft =
            Self::ticket_exchange(exchange, created_at_ms, seed)?.with_ticket_snapshot(tickets)?;
        draft.row.ext.mailbox_update = Some(generation);
        Ok(draft)
    }
    /// Retains one complete signed ticket control before any outer materialization.
    /// Its kind separates copy identity from packet/receipt identities, and it emits no receipt.
    pub fn ticket_exchange(
        exchange: &TicketExchange,
        created_at_ms: u64,
        intent_seed: [u8; 32],
    ) -> MailboxResult<Self> {
        let bytes = encode_canonical_body(exchange)?;
        let mut draft = Self::new(
            SendKey {
                account: exchange.sender,
                logical_id: exchange.logical_id,
                revision: 0,
                kind: InnerKind::TICKET_EXCHANGE,
            },
            exchange.recipient,
            exchange.logical_id,
            created_at_ms,
            intent_seed,
        )?;
        draft.row.artifact_hash = *blake3::hash(&bytes).as_bytes();
        draft.row.receipts_allowed = false;
        draft.artifact = Some(bytes);
        Ok(draft)
    }
    /// Binds a ticket follow-up to its same-writer acceptance packet, preserving future metadata.
    pub(crate) fn after_decision(&self, packet: &PacketEnvelope) -> MailboxResult<Self> {
        if self.row.kind != InnerKind::TICKET_EXCHANGE
            || self.row.account != packet.from_account
            || self.row.peer != packet.to_account
            || packet.kind != hub_core::wire::PacketKind::FRIEND_DECISION
        {
            return Err(MailboxError::ImmutableConflict);
        }
        let mut next = self.clone();
        next.row.ext.after_decision = Some(packet.delivery_id);
        Ok(next)
    }
    /// Creates metadata for one semantic intent without allocating frozen-body quota.
    pub fn new(
        key: SendKey,
        peer: AccountId,
        semantic_id: DeliveryId,
        created_at_ms: u64,
        intent_seed: [u8; 32],
    ) -> MailboxResult<Self> {
        let soft = matches!(key.kind, InnerKind::OWN_HISTORY | InnerKind::RECEIPT);
        Ok(Self {
            artifact: None,
            row: ClientSendRow {
                account: key.account,
                peer,
                logical_id: key.logical_id,
                revision: key.revision,
                kind: key.kind,
                semantic_id,
                source_revision: u64::from(key.revision),
                created_at_ms,
                intent_seed,
                artifact_hash: [0; 32],
                target_manifest: [0; 32],
                targets: BoundedVec::new(Vec::new())
                    .map_err(|_| MailboxError::InvalidInput("empty bounded vector"))?,
                confirmed_targets: 0,
                destinations: BoundedVec::new(Vec::new())
                    .map_err(|_| MailboxError::InvalidInput("empty bounded vector"))?,
                phase: SendPhase::WAITING_TICKET,
                progress: DeliveryProgress::SENDING,
                hard_complete: soft,
                soft_pending: u8::from(soft),
                receipts_allowed: !soft,
                intrinsic_expiry_ms: None,
                not_after: None,
                inner_hash: None,
                metadata_reservation: 0,
                generation: 1,
                due_at_ms: created_at_ms.min(hub_core::time::unix_now_ms_saturating()),
                ext: Default::default(),
            },
        })
    }
    /// Prepares the exact already-sealed packet snapshot; no network resealing occurs here.
    pub fn packet(packet: &PacketEnvelope, options: PacketSendOptions) -> MailboxResult<Self> {
        let bytes = encode_canonical_body(packet)?;
        let _: PacketEnvelope = decode_canonical_body(&bytes)?;
        if bytes.len() > hub_core::mailbox::copy::MAX_ARTIFACT_BYTES {
            return Err(MailboxError::InvalidInput(
                "packet exceeds mailbox artifact bound",
            ));
        }
        let mut draft = Self::new(
            SendKey {
                account: packet.from_account,
                logical_id: packet.delivery_id,
                revision: packet.delivery_revision,
                kind: InnerKind::PACKET,
            },
            packet.to_account,
            packet.delivery_id,
            packet.created_at_ms,
            options.intent_seed,
        )?;
        draft.row.artifact_hash = *blake3::hash(&bytes).as_bytes();
        draft.row.target_manifest = *packet.recipient_manifest_id.as_bytes();
        draft.row.intrinsic_expiry_ms = packet.expires_at_ms;
        draft.row.receipts_allowed = options.receipts_allowed;
        let mut targets = packet
            .recipient_key_slots
            .as_slice()
            .iter()
            .map(|slot| (slot.target_device, slot.target_device_generation))
            .collect::<Vec<_>>();
        targets.sort();
        targets.dedup();
        draft.row.targets = BoundedVec::new(
            targets
                .into_iter()
                .map(|(device, generation)| {
                    CanonicalBytes::from_value(&ClientSendTarget {
                        device,
                        generation,
                        ext: Default::default(),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
        .map_err(|_| MailboxError::InvalidInput("too many targets"))?;
        Ok(draft)
    }
    /// Freezes the sealed sibling packet separately from its semantic history subject.
    /// Message/edit/reaction/delete sources name the original message delivery as
    /// `semantic_id`; the exact current log sequence binds conversation markers.
    pub fn own_history(
        packet: &PacketEnvelope,
        semantic_id: DeliveryId,
        source_revision: u64,
        intent_seed: [u8; 32],
    ) -> MailboxResult<Self> {
        if source_revision == 0
            || packet
                .recipient_key_slots
                .as_slice()
                .iter()
                .any(|slot| slot.target_device == packet.from_device)
        {
            return Err(MailboxError::InvalidInput(
                "own history requires a current source and excludes its author",
            ));
        }
        if packet.from_account != packet.to_account {
            return Err(MailboxError::InvalidInput("own-history account mismatch"));
        }
        let mut draft = Self::packet(
            packet,
            PacketSendOptions {
                intent_seed,
                receipts_allowed: false,
            },
        )?;
        draft.row.kind = InnerKind::OWN_HISTORY;
        draft.row.semantic_id = semantic_id;
        draft.row.source_revision = source_revision;
        draft.row.hard_complete = true;
        draft.row.soft_pending = 1;
        draft.artifact = Some(encode_canonical_body(packet)?);
        Ok(draft)
    }
    /// Prepares one coalesced signed receipt batch; receipts never create hard P/S work.
    pub fn receipt(
        receipt: &DeviceReceipt,
        created_at_ms: u64,
        intent_seed: [u8; 32],
    ) -> MailboxResult<Self> {
        let logical_id = DeliveryId::from_bytes(hub_crypto::mailbox::receipt_logical_id(
            &receipt.unsigned_bytes()?,
        )?);
        let mut draft = Self::new(
            SendKey {
                account: receipt.recipient,
                logical_id,
                revision: 0,
                kind: InnerKind::RECEIPT,
            },
            receipt.sender,
            logical_id,
            created_at_ms,
            intent_seed,
        )?;
        draft.row.artifact_hash = *blake3::hash(&encode_canonical_body(receipt)?).as_bytes();
        Ok(draft)
    }
    /// Immutable prepared identity and metadata, without disclosing secrets in Debug output.
    pub const fn row(&self) -> &ClientSendRow {
        &self.row
    }
    /// Exact repository key for this draft.
    pub const fn key(&self) -> SendKey {
        SendKey::of(&self.row)
    }
}
use hub_core::bounded::BoundedVec;
impl CompactSend {
    /// Captures already validated capabilities before the draft's initial insertion.
    /// Caller must hold the same writer as the ticket/authority read; no deadline starts here.
    pub(crate) fn with_ticket_snapshot(&self, tickets: &[StoreTicket]) -> MailboxResult<Self> {
        if self.row.inner_hash.is_some() || !self.row.destinations.is_empty() {
            return Err(MailboxError::ImmutableConflict);
        }
        let mut next = self.clone();
        set_destinations(&mut next.row, tickets)?;
        Ok(next)
    }

    /// Carries exact unfrozen cleanup destinations, including future even metadata.
    /// The caller separately proves this is an authorized revision of the same decision.
    pub(crate) fn with_unfrozen_snapshot(&self, previous: &ClientSendRow) -> MailboxResult<Self> {
        if self.row.account != previous.account
            || self.row.peer != previous.peer
            || self.row.logical_id != previous.logical_id
            || self.row.kind != previous.kind
            || previous.inner_hash.is_some()
            || previous.not_after.is_some()
        {
            return Err(MailboxError::ImmutableConflict);
        }
        for exact in previous.destinations.as_slice() {
            let destination = exact.decode()?;
            if destination.header.is_some()
                || destination.has_uncertainty()?
                || destination.ever_committed
            {
                return Err(MailboxError::ImmutableConflict);
            }
        }
        let mut next = self.clone();
        next.row.ext = previous.ext.clone();
        next.row.destinations = previous.destinations.clone();
        next.row.phase = if next.row.hard_complete {
            SendPhase::HARD_COMPLETE
        } else {
            SendPhase::PENDING
        };
        Ok(next)
    }
}

impl MailboxRepository<'_> {
    /// Inserts an idempotent compact intent; a full frozen pool does not block this write.
    pub fn insert_compact_send(&self, draft: &CompactSend) -> MailboxResult<ClientSendRow> {
        let tx = crate::durable_write(&self.store.database())?;
        let row = insert_compact_send_in_write(&tx, draft)?;
        tx.commit()?;
        Ok(row)
    }
    /// Installs already-verified destination capabilities before the first materialization.
    pub fn prepare_send(
        &self,
        key: SendKey,
        expected: u64,
        tickets: &[StoreTicket],
    ) -> MailboxResult<ClientSendRow> {
        let tx = crate::durable_write(&self.store.database())?;
        let row = prepare_send_in_write(&tx, key, expected, tickets)?;
        tx.commit()?;
        Ok(row)
    }
}
pub(crate) fn insert_compact_send_in_write(
    tx: &WriteTransaction,
    draft: &CompactSend,
) -> MailboxResult<ClientSendRow> {
    let key = draft.key();
    if let Some(bytes) = tx
        .open_table(schema::MAILBOX_SEND_META)?
        .get(key.encode().as_slice())?
        .map(|v| v.value().to_vec())
    {
        let old: ClientSendRow = persistence::decode(&bytes)?;
        if old.account != draft.row.account
            || old.peer != draft.row.peer
            || old.semantic_id != draft.row.semantic_id
            || old.intent_seed != draft.row.intent_seed
            || old.artifact_hash != draft.row.artifact_hash
            || old.target_manifest != draft.row.target_manifest
            || old.targets != draft.row.targets
            || old.created_at_ms != draft.row.created_at_ms
            || old.source_revision != draft.row.source_revision
            || old.receipts_allowed != draft.row.receipts_allowed
            || old.intrinsic_expiry_ms != draft.row.intrinsic_expiry_ms
        {
            return Err(MailboxError::ImmutableConflict);
        }
        return Ok(old);
    }
    let mut row = draft.row.clone();
    capture_provider_revision(tx, &mut row)?;
    persistence::reserve_metadata(&mut row)?;
    if row.kind == InnerKind::OWN_HISTORY && draft.artifact.is_none() {
        return Err(MailboxError::InvalidInput(
            "own history requires its sealed packet",
        ));
    }
    if let Some(artifact) = &draft.artifact {
        material::check_stage_capacity(tx, artifact.len())?;
    }
    persistence::save(tx, None, &row)?;
    if let Some(artifact) = &draft.artifact {
        material::stage(tx, &row, artifact)?;
    }
    Ok(row)
}

pub(crate) fn prepare_send_in_write(
    tx: &WriteTransaction,
    key: SendKey,
    expected: u64,
    tickets: &[StoreTicket],
) -> MailboxResult<ClientSendRow> {
    if tickets.is_empty() || tickets.len() > 2 {
        return Err(MailboxError::InvalidInput("one or two stores required"));
    }
    let old = persistence::load(tx, key)?;
    if old.generation != expected {
        return Err(MailboxError::StateChanged);
    }
    if old.inner_hash.is_some() || !old.destinations.is_empty() {
        return Err(MailboxError::ImmutableConflict);
    }
    let mut row = old.clone();
    set_destinations(&mut row, tickets)?;
    capture_provider_revision(tx, &mut row)?;
    row.generation = expected
        .checked_add(1)
        .ok_or(MailboxError::Integrity("send generation"))?;
    persistence::reserve_metadata(&mut row)?;
    persistence::save(tx, Some(&old), &row)?;
    Ok(row)
}

fn capture_provider_revision(tx: &WriteTransaction, row: &mut ClientSendRow) -> MailboxResult<()> {
    if row.kind == InnerKind::OWN_HISTORY || row.destinations.is_empty() {
        return Ok(());
    }
    if let Some(ticket) = super::super::tickets::load_ticket_in_write(tx, row.account, row.peer)? {
        let current = ticket.stores()?;
        let frozen = row
            .destinations
            .as_slice()
            .iter()
            .map(|destination| destination.decode()?.ticket.decode())
            .collect::<Result<Vec<_>, _>>()?;
        if current == frozen {
            row.ext.provider_revision = ticket.ticket().decode()?.ext.provider_revision;
        }
    }
    Ok(())
}

fn set_destinations(row: &mut ClientSendRow, tickets: &[StoreTicket]) -> MailboxResult<()> {
    if tickets.is_empty() || tickets.len() > 2 {
        return Err(MailboxError::InvalidInput("one or two stores required"));
    }
    let mut destinations = Vec::new();
    for ticket in tickets {
        if ticket.store_id.is_zero()
            || ticket.grant_id.is_zero() != (row.kind == InnerKind::OWN_HISTORY)
        {
            return Err(MailboxError::InvalidInput("invalid store capability scope"));
        }
        destinations.push(CanonicalBytes::from_value(&ClientSendDestination {
            ticket: CanonicalBytes::from_value(ticket)?,
            header: None,
            committed: false,
            ever_committed: false,
            uncertain: false,
            unavailable: false,
            retry_at_ms: row.created_at_ms.min(row.due_at_ms),
            last_status_at_ms: 0,
            incarnation: [0; 16],
            prior: BoundedVec::new(Vec::new())
                .map_err(|_| MailboxError::Integrity("empty prior variants"))?,
            ext: Default::default(),
        })?);
    }
    row.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::InvalidInput("too many stores"))?;
    row.phase = if row.hard_complete {
        SendPhase::HARD_COMPLETE
    } else {
        SendPhase::PENDING
    };
    Ok(())
}
