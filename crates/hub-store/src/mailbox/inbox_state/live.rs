//! Live friend admission records computed mailbox identities in the same existing inbox writer.

use super::{ack_key, acknowledgements, held_key, identity, persist_received_held, storage};
use crate::mailbox::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{
        copy::InnerKind,
        inbox::AckDisposition,
        provisioning::MAX_RETENTION_MS,
        storage_types::client_receive::{
            ClientAckRow, ClientHeldIdentity, HeldIdentityExtensions, ReceiveAckState,
        },
    },
};
use hub_crypto::{
    DeviceKeyBundle, VerifiedPacket,
    mailbox::{MailboxSecret, copy_id},
};
use redb::{ReadableTable, WriteTransaction};

/// Closed optional live-admission bookkeeping; it grants no outward receipt or network work.
pub struct PreparedLiveHeld {
    local: super::local::LocalReceiveWitness,
    owner: [u8; 32],
    held: ClientHeldIdentity,
    acks: Vec<ClientAckRow>,
}
impl MailboxRepository<'_> {
    /// Prepares friend-only identity indexes. A disabled/unconfigured mailbox
    /// needs no row; Space and own-account handlers do not use this adapter.
    pub fn prepare_live_held(
        &self,
        verified: &VerifiedPacket,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> MailboxResult<Option<PreparedLiveHeld>> {
        let packet = verified.envelope();
        if packet.from_account == packet.to_account
            || packet.kind != hub_core::wire::PacketKind::GENERIC
        {
            return Ok(None);
        }
        let account = packet.to_account;
        let peer = packet.from_account;
        let Some(current) = self.current_control_image(account)? else {
            return Ok(None);
        };
        let local = self.local_receive_witness(account, device)?;
        if verified.receiving_device() != device.device_id()
            || verified.receiving_device_generation() != device.generation()
        {
            return Err(MailboxError::StateChanged);
        }
        // A compliant sender can wait at most one local ticket horizon before
        // its first store attempt, followed by at most one retention horizon.
        let horizon = now_ms
            .saturating_add(super::super::send_intent::MAX_UNFROZEN_AGE_MS)
            .saturating_add(MAX_RETENTION_MS)
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        let held = ClientHeldIdentity {
            account,
            peer,
            logical_id: packet.delivery_id,
            revision: packet.delivery_revision,
            kind: InnerKind::PACKET,
            packet_id: Some(packet.packet_id),
            artifact_hash: *blake3::hash(&encode_canonical_body(packet)?).as_bytes(),
            not_after: horizon,
            received_at_ms: now_ms,
            ext: HeldIdentityExtensions {
                live_received: Some(true),
                ..Default::default()
            },
        };
        let secret = MailboxSecret::from_bytes(current.row().mrs.into());
        let mut acks = Vec::new();
        for route in current.row().own_authority.decode()?.routes.as_slice() {
            let store = route.decode()?.store.decode()?.store_id;
            let Some(control) = self.store_control(account, store)? else {
                continue;
            };
            let _grant = secret.grant_id(store, control.roster.decode()?.allocation, peer)?;
            let key = secret.copy_key(store, peer)?;
            acks.push(ClientAckRow {
                account,
                store,
                copy_id: copy_id(
                    &key,
                    store,
                    packet.delivery_id.as_bytes(),
                    packet.delivery_revision,
                    InnerKind::PACKET.code(),
                )?,
                identity: identity(
                    account,
                    peer,
                    packet.delivery_id,
                    packet.delivery_revision,
                    InnerKind::PACKET,
                ),
                not_after: horizon,
                disposition: AckDisposition::STORED,
                state: ReceiveAckState::LIVE_HELD,
                catchup_pending: false,
                ext: Default::default(),
            });
        }
        if acks.is_empty() {
            return Ok(None);
        }
        Ok(Some(PreparedLiveHeld {
            local,
            owner: current.fingerprint(),
            held,
            acks,
        }))
    }
}

/// Adds only private-inbox-proven live identities; optional quota refuses before any metadata write.
pub(crate) fn note_live_held_in_write(
    store: &crate::Store,
    tx: &WriteTransaction,
    plan: &PreparedLiveHeld,
    verified: &VerifiedPacket,
) -> MailboxResult<bool> {
    let packet = verified.envelope();
    let account = plan.held.account;
    plan.local.check(store, store.database_generation(), tx)?;
    if plan.held.peer != packet.from_account
        || account != packet.to_account
        || plan.held.packet_id != Some(packet.packet_id)
        || plan.held.artifact_hash != *blake3::hash(&encode_canonical_body(packet)?).as_bytes()
    {
        return Err(MailboxError::ImmutableConflict);
    }
    let owner = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(super::super::control::owner_key(account).as_slice())?
        .map(|raw| *blake3::hash(raw.value()).as_bytes());
    if owner != Some(plan.owner) {
        return Err(MailboxError::StateChanged);
    }
    crate::inbox::require_accepted_contact_only(tx, account, plan.held.peer)?;
    if crate::account_blocks::sent_while_blocked_in_write(
        tx,
        account,
        plan.held.peer,
        packet.created_at_ms,
    )? {
        return Ok(false);
    }
    if !crate::inbox::content::held_receipt_matches_in_write(
        tx,
        account,
        plan.held.peer,
        packet.packet_id,
        packet.delivery_id,
        packet.delivery_revision,
    )? {
        return Err(MailboxError::Integrity(
            "live holder requires committed private inbox evidence",
        ));
    }
    let key = held_key(
        account,
        &identity(
            account,
            plan.held.peer,
            packet.delivery_id,
            packet.delivery_revision,
            InnerKind::PACKET,
        ),
    );
    let existing = tx
        .open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?
        .get(key.as_slice())?
        .map(|raw| decode_canonical_body::<ClientHeldIdentity>(raw.value()))
        .transpose()?;
    let mut held = plan.held.clone();
    if let Some(old) = &existing {
        if old.account != held.account
            || old.peer != held.peer
            || old.logical_id != held.logical_id
            || old.revision != held.revision
            || old.kind != held.kind
            || old.packet_id != held.packet_id
            || old.artifact_hash != held.artifact_hash
        {
            return Err(MailboxError::ImmutableConflict);
        }
        held = old.clone();
    }
    let mut rows = u32::from(existing.is_none());
    let mut charged = held.clone();
    charged.ext.peer_share = Some(true);
    let held_bytes = if existing.is_none() {
        key.len() + encode_canonical_body(&charged)?.len()
    } else {
        0
    };
    let mut bytes = held_bytes;
    let mut wanted = Vec::new();
    for ack in &plan.acks {
        let mut ack = ack.clone();
        ack.not_after = held.not_after;
        let key = ack_key(account, ack.store, ack.copy_id);
        let old = tx
            .open_table(schema::MAILBOX_RECEIVE_ACKS)?
            .get(key.as_slice())?
            .map(|raw| decode_canonical_body::<ClientAckRow>(raw.value()))
            .transpose()?;
        if let Some(old) = old {
            if old.account != ack.account
                || old.store != ack.store
                || old.copy_id != ack.copy_id
                || old.identity != ack.identity
                || old.disposition != ack.disposition
            {
                return Err(MailboxError::ImmutableConflict);
            }
            continue;
        }
        rows = rows
            .checked_add(1)
            .ok_or(MailboxError::Integrity("live identity row count"))?;
        bytes = bytes
            .checked_add(key.len() + encode_canonical_body(&ack)?.len())
            .ok_or(MailboxError::Integrity("live identity bytes"))?;
        wanted.push(ack);
    }
    let (share, share_key) = storage::peer_share(held.account, held.peer);
    if !storage::can_add(
        tx,
        storage::RECEIVE,
        rows,
        u64::try_from(bytes).map_err(|_| MailboxError::Integrity("live identity bytes"))?,
    )? || existing.is_none()
        && !storage::can_add_at(
            tx,
            share,
            &share_key,
            1,
            u64::try_from(held_bytes)
                .map_err(|_| MailboxError::Integrity("live identity bytes"))?,
        )?
    {
        return Ok(false);
    }
    persist_received_held(tx, &held)?;
    for ack in wanted {
        acknowledgements::persist_ack(tx, &ack)?;
    }
    Ok(true)
}
