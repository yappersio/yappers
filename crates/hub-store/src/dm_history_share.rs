//! #182: the device-local bookkeeping of a DM-history share.
//!
//! Two tables hold one row per contact: what a friend asked this device
//! ([`IncomingShare`]) and what this device asked a friend
//! ([`OutgoingShare`]). Neither is part of the backup, the export or pairing.
//! A third table remembers when this device first saw each device in a
//! contact's manifest ([`FirstSeenDevice`]).
//!
//! The rows are keyed by the local account and the peer. They are small,
//! framed local records (`crate::canonical_value`), never wire bodies; the
//! signed grant inside an outgoing row is kept as its canonical wire bytes.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    dm_history_share::{
        DmHistoryShareCursor, DmHistoryShareDecision, DmHistoryShareDecisionCode,
        SignedDmHistoryShareGrant,
    },
    ids::{AccountId, DeviceId},
    limits::DM_HISTORY_SHARE_GRANT_BYTES,
    manifest::DeviceManifest,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const ROW_VERSION: u16 = 1;
const INCOMING_VALUE_BYTES: usize = 16 + 4 + DeviceId::BYTE_LEN + 4 + 8 + 1 + 8 + 8;
const OUTGOING_VALUE_BYTES: usize = 16
    + 4
    + 8
    + 1
    + 2
    + DM_HISTORY_SHARE_GRANT_BYTES
    + 1
    + DeviceId::BYTE_LEN
    + 1
    + CURSOR_BYTES
    + 4
    + 1
    + 4;
/// A stored cursor: its time and sequence, then the app position's flag, instance and serial
/// (Yapps lane 2).
const CURSOR_BYTES: usize = 8 + 8 + 1 + 16 + 8;
const FIRST_SEEN_VALUE_BYTES: usize = 8 + 1;
const KEY_BYTES: usize = AccountId::BYTE_LEN * 2;
const FIRST_SEEN_KEY_BYTES: usize = KEY_BYTES + DeviceId::BYTE_LEN + 4;

/// What a friend's request is to this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingShareState {
    Pending,
    Approved,
    Declined,
    Serving,
    Served,
    Stopped,
}

impl IncomingShareState {
    const fn code(self) -> u8 {
        match self {
            Self::Pending => 1,
            Self::Approved => 2,
            Self::Declined => 3,
            Self::Serving => 4,
            Self::Served => 5,
            Self::Stopped => 6,
        }
    }

    fn from_code(code: u8) -> Result<Self, StoreError> {
        match code {
            1 => Ok(Self::Pending),
            2 => Ok(Self::Approved),
            3 => Ok(Self::Declined),
            4 => Ok(Self::Serving),
            5 => Ok(Self::Served),
            6 => Ok(Self::Stopped),
            _ => Err(StoreError::Corrupt("DM history share incoming state")),
        }
    }

    /// Whether the friend's prompt is still waiting for an answer here.
    #[must_use]
    pub const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

/// One friend request this device holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingShare {
    pub account_id: AccountId,
    pub peer_account_id: AccountId,
    pub request_id: [u8; 16],
    pub days: u32,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub received_at_ms: u64,
    pub state: IncomingShareState,
    /// The decision time, once one was made here or learned from a sibling.
    pub decided_at_ms: Option<u64>,
    /// When an approval's grant stops covering the transfer.
    pub grant_expires_at_ms: Option<u64>,
}

/// #182: one approval whose row, decision log entry and grant packet commit together.
#[derive(Clone, Copy, Debug)]
pub struct DmHistoryShareApproval<'a> {
    pub row: &'a IncomingShare,
    pub decision: &'a DmHistoryShareDecision,
}

/// #182: a share row that commits with its friend packet in one outbox write.
#[derive(Clone, Copy, Debug)]
pub enum DmHistoryShareCommit<'a> {
    /// An approval's row and decision join its grant packet.
    Approval(DmHistoryShareApproval<'a>),
    /// An ask's outgoing row joins its request packet.
    Request(&'a OutgoingShare),
}

/// How long an unanswered ask blocks another one to the same contact.
pub const SHARE_ASK_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// Whether an outgoing `row` still blocks a new ask at `at_ms`: `asked` until its seven days
/// pass, `getting` for as long as the pull stands, and never once the request finished.
#[must_use]
pub fn outgoing_share_blocks(row: &OutgoingShare, at_ms: u64) -> bool {
    match row.state {
        OutgoingShareState::Asked => at_ms < row.asked_at_ms.saturating_add(SHARE_ASK_LIFETIME_MS),
        OutgoingShareState::Getting => true,
        OutgoingShareState::Done | OutgoingShareState::Ended | OutgoingShareState::Expired => false,
    }
}

/// Writes the approved row and its decision in `write`. Refuses when the stored row is no
/// longer the pending request this approval was built from, so a concurrent decline or a newer
/// request is never overwritten by a late approval.
pub(crate) fn put_approval_in_write(
    write: &redb::WriteTransaction,
    approval: &DmHistoryShareApproval<'_>,
) -> Result<(), crate::MessageArchiveStoreError> {
    let row = approval.row;
    let existing = write
        .open_table(schema::DM_HISTORY_SHARE_INCOMING)?
        .get(share_key(row.account_id, row.peer_account_id).as_slice())?
        .map(|value| decode_incoming(row.account_id, row.peer_account_id, value.value()))
        .transpose()?;
    let Some(existing) = existing else {
        return Err(crate::MessageArchiveStoreError::ChangeRefused);
    };
    if existing.request_id != row.request_id || existing.state != IncomingShareState::Pending {
        return Err(crate::MessageArchiveStoreError::ChangeRefused);
    }
    write
        .open_table(schema::DM_HISTORY_SHARE_INCOMING)?
        .insert(
            share_key(row.account_id, row.peer_account_id).as_slice(),
            encode_incoming(row)?.as_slice(),
        )?;
    crate::message_archive::append_dm_history_share_decision_in_write(
        write,
        row.account_id,
        row.peer_account_id,
        approval.decision,
    )?;
    Ok(())
}

/// #182: applies a planned request row in its receipt's own commit. The stored row wins: a
/// concurrent request that already owns the contact, or a row that still blocks, leaves the
/// planned row out.
pub(crate) fn apply_share_request_in_write(
    write: &redb::WriteTransaction,
    row: &IncomingShare,
    now_ms: u64,
) -> Result<(), StoreError> {
    let key = share_key(row.account_id, row.peer_account_id);
    let mut table = write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
    let existing = table
        .get(key.as_slice())?
        .map(|value| decode_incoming(row.account_id, row.peer_account_id, value.value()))
        .transpose()?;
    if let Some(stored) = existing
        && (stored.request_id == row.request_id || incoming_share_blocks(&stored, now_ms))
    {
        return Ok(());
    }
    table.insert(key.as_slice(), encode_incoming(row)?.as_slice())?;
    Ok(())
}

/// #182: writes an ask's outgoing row in the outbox write that sends its request. A row that
/// still blocks refuses the whole write, so two racing asks never send two requests.
pub(crate) fn put_request_in_write(
    write: &redb::WriteTransaction,
    row: &OutgoingShare,
) -> Result<(), crate::MessageArchiveStoreError> {
    let key = share_key(row.account_id, row.peer_account_id);
    let mut table = write.open_table(schema::DM_HISTORY_SHARE_OUTGOING)?;
    let existing = table
        .get(key.as_slice())?
        .map(|value| decode_outgoing(row.account_id, row.peer_account_id, value.value()))
        .transpose()?;
    if let Some(existing) = existing
        && outgoing_share_blocks(&existing, row.asked_at_ms)
    {
        return Err(crate::MessageArchiveStoreError::ChangeRefused);
    }
    table.insert(key.as_slice(), encode_outgoing(row)?.as_slice())?;
    Ok(())
}

/// #182: applies a planned grant row in its receipt's own commit. Only the request this device
/// still holds as asked takes the grant; a concurrent cancel or newer request keeps its row.
pub(crate) fn apply_share_grant_in_write(
    write: &redb::WriteTransaction,
    row: &OutgoingShare,
) -> Result<(), StoreError> {
    let key = share_key(row.account_id, row.peer_account_id);
    let mut table = write.open_table(schema::DM_HISTORY_SHARE_OUTGOING)?;
    let existing = table
        .get(key.as_slice())?
        .map(|value| decode_outgoing(row.account_id, row.peer_account_id, value.value()))
        .transpose()?;
    let Some(stored) = existing else {
        return Ok(());
    };
    if stored.request_id != row.request_id || stored.state != OutgoingShareState::Asked {
        return Ok(());
    }
    table.insert(key.as_slice(), encode_outgoing(row)?.as_slice())?;
    Ok(())
}

/// Where this device's own request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutgoingShareState {
    Asked,
    Getting,
    Done,
    Ended,
    Expired,
}

impl OutgoingShareState {
    const fn code(self) -> u8 {
        match self {
            Self::Asked => 1,
            Self::Getting => 2,
            Self::Done => 3,
            Self::Ended => 4,
            Self::Expired => 5,
        }
    }

    fn from_code(code: u8) -> Result<Self, StoreError> {
        match code {
            1 => Ok(Self::Asked),
            2 => Ok(Self::Getting),
            3 => Ok(Self::Done),
            4 => Ok(Self::Ended),
            5 => Ok(Self::Expired),
            _ => Err(StoreError::Corrupt("DM history share outgoing state")),
        }
    }
}

/// One request this device made of a friend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingShare {
    pub account_id: AccountId,
    pub peer_account_id: AccountId,
    pub request_id: [u8; 16],
    pub days: u32,
    pub asked_at_ms: u64,
    pub state: OutgoingShareState,
    pub grant: Option<SignedDmHistoryShareGrant>,
    pub server_device_id: Option<DeviceId>,
    pub cursor: Option<DmHistoryShareCursor>,
    pub imported: u32,
    pub estimate: Option<u32>,
}

/// When this device first saw one device in a contact's manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstSeenDevice {
    pub first_seen_ms: u64,
    /// A device the contact's first manifest here named: never shown as newly added.
    pub baseline: bool,
}

impl Store {
    /// The friend request this device holds for `peer_account`, if any.
    pub fn dm_history_share_incoming(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<Option<IncomingShare>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
        table
            .get(share_key(account_id, peer_account_id).as_slice())?
            .map(|value| decode_incoming(account_id, peer_account_id, value.value()))
            .transpose()
    }

    /// Every pending friend request for `account_id`, oldest first.
    pub fn dm_history_share_pending(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<IncomingShare>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
        let prefix = account_id.as_bytes();
        let mut rows = Vec::new();
        for row in table.range(prefix.as_slice()..)? {
            let (key, value) = row?;
            if !key.value().starts_with(prefix) {
                break;
            }
            let peer = peer_from_key(key.value())?;
            let row = decode_incoming(account_id, peer, value.value())?;
            if row.state.is_pending() {
                rows.push(row);
            }
        }
        rows.sort_by_key(|row| (row.received_at_ms, row.peer_account_id));
        Ok(rows)
    }

    /// Stores `row` as this device's current friend request for its contact.
    pub fn put_dm_history_share_incoming(&self, row: &IncomingShare) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::DM_HISTORY_SHARE_INCOMING)?
            .insert(
                share_key(row.account_id, row.peer_account_id).as_slice(),
                encode_incoming(row)?.as_slice(),
            )?;
        write.commit()?;
        Ok(())
    }

    /// #182: adopts `grant` as the row this device serves, in one write that refuses a row
    /// already declined, stopped or served for this grant. A row of another request is
    /// replaced by a fresh one, never by copying its days or receipt.
    pub fn begin_dm_history_share_serving(
        &self,
        account_id: AccountId,
        grant: &SignedDmHistoryShareGrant,
        now_ms: u64,
    ) -> Result<(), crate::MessageArchiveStoreError> {
        let unsigned = &grant.unsigned;
        let write = crate::durable_write(&self.database())?;
        let key = share_key(account_id, unsigned.requester_account_id);
        let mut table = write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
        let existing = table
            .get(key.as_slice())?
            .map(|value| decode_incoming(account_id, unsigned.requester_account_id, value.value()))
            .transpose()?;
        let mut row = match existing {
            Some(row) if row.request_id == unsigned.grant_id => {
                if matches!(
                    row.state,
                    IncomingShareState::Declined
                        | IncomingShareState::Stopped
                        | IncomingShareState::Served
                ) {
                    return Err(crate::MessageArchiveStoreError::ChangeRefused);
                }
                row
            }
            _ => IncomingShare {
                account_id,
                peer_account_id: unsigned.requester_account_id,
                request_id: unsigned.grant_id,
                days: 0,
                requester_device_id: unsigned.requester_device_id,
                requester_device_generation: unsigned.requester_device_generation,
                received_at_ms: now_ms,
                state: IncomingShareState::Serving,
                decided_at_ms: None,
                grant_expires_at_ms: Some(unsigned.expires_at_ms),
            },
        };
        row.request_id = unsigned.grant_id;
        row.requester_device_id = unsigned.requester_device_id;
        row.requester_device_generation = unsigned.requester_device_generation;
        row.state = IncomingShareState::Serving;
        row.grant_expires_at_ms = Some(unsigned.expires_at_ms);
        table.insert(key.as_slice(), encode_incoming(&row)?.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(())
    }

    /// #182: marks this grant served only from its own `Serving` row, in the same write that
    /// reads it. Any other row, grant or state is left unchanged.
    pub fn mark_dm_history_share_served(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        grant_id: [u8; 16],
    ) -> Result<bool, crate::MessageArchiveStoreError> {
        let write = crate::durable_write(&self.database())?;
        let key = share_key(account_id, peer_account_id);
        let mut table = write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
        let Some(mut row) = table
            .get(key.as_slice())?
            .map(|value| decode_incoming(account_id, peer_account_id, value.value()))
            .transpose()?
        else {
            return Ok(false);
        };
        if row.request_id != grant_id || row.state != IncomingShareState::Serving {
            return Ok(false);
        }
        row.state = IncomingShareState::Served;
        table.insert(key.as_slice(), encode_incoming(&row)?.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(true)
    }

    /// #182: declines a request that is still `Pending`, writing the row and its share-decision
    /// log entry in the same commit that makes the check.
    pub fn decline_dm_history_share_request(
        &self,
        row: &IncomingShare,
        decision: &DmHistoryShareDecision,
    ) -> Result<(), crate::MessageArchiveStoreError> {
        self.write_incoming_with_decision(row, decision, |stored| {
            stored.state == IncomingShareState::Pending
        })
    }

    /// #182: stops a request that is `Approved` or `Serving`, writing the row and its
    /// share-decision log entry in the same commit that makes the check.
    pub fn stop_dm_history_share_request(
        &self,
        row: &IncomingShare,
        decision: &DmHistoryShareDecision,
    ) -> Result<(), crate::MessageArchiveStoreError> {
        self.write_incoming_with_decision(row, decision, |stored| {
            matches!(
                stored.state,
                IncomingShareState::Approved | IncomingShareState::Serving
            )
        })
    }

    fn write_incoming_with_decision(
        &self,
        row: &IncomingShare,
        decision: &DmHistoryShareDecision,
        allowed: impl FnOnce(&IncomingShare) -> bool,
    ) -> Result<(), crate::MessageArchiveStoreError> {
        if row.request_id != decision.request_id {
            return Err(crate::MessageArchiveStoreError::ChangeRefused);
        }
        let write = crate::durable_write(&self.database())?;
        let key = share_key(row.account_id, row.peer_account_id);
        let mut table = write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
        let stored = table
            .get(key.as_slice())?
            .map(|value| decode_incoming(row.account_id, row.peer_account_id, value.value()))
            .transpose()?;
        let Some(stored) = stored.filter(|stored| stored.request_id == row.request_id) else {
            return Err(crate::MessageArchiveStoreError::ChangeRefused);
        };
        if !allowed(&stored) {
            return Err(crate::MessageArchiveStoreError::ChangeRefused);
        }
        table.insert(key.as_slice(), encode_incoming(row)?.as_slice())?;
        drop(table);
        crate::message_archive::append_dm_history_share_decision_in_write(
            &write,
            row.account_id,
            row.peer_account_id,
            decision,
        )?;
        write.commit()?;
        Ok(())
    }

    /// The request this device made of `peer_account`, if any.
    pub fn dm_history_share_outgoing(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<Option<OutgoingShare>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::DM_HISTORY_SHARE_OUTGOING)?;
        table
            .get(share_key(account_id, peer_account_id).as_slice())?
            .map(|value| decode_outgoing(account_id, peer_account_id, value.value()))
            .transpose()
    }

    /// Every request of `account_id` whose pull is still running, in peer order.
    pub fn dm_history_share_getting(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<OutgoingShare>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::DM_HISTORY_SHARE_OUTGOING)?;
        let prefix = account_id.as_bytes();
        let mut rows = Vec::new();
        for row in table.range(prefix.as_slice()..)? {
            let (key, value) = row?;
            if !key.value().starts_with(prefix) {
                break;
            }
            let peer = peer_from_key(key.value())?;
            let row = decode_outgoing(account_id, peer, value.value())?;
            if row.state == OutgoingShareState::Getting {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// Stores `row` as this device's current request to its contact.
    pub fn put_dm_history_share_outgoing(&self, row: &OutgoingShare) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::DM_HISTORY_SHARE_OUTGOING)?
            .insert(
                share_key(row.account_id, row.peer_account_id).as_slice(),
                encode_outgoing(row)?.as_slice(),
            )?;
        write.commit()?;
        Ok(())
    }

    /// #182: commits one page's cursor, imported count and state only while the stored row is
    /// still this request and `Getting`. A Cancel or a newer request refuses the write, so a
    /// pull never brings a row back.
    pub fn commit_dm_history_share_pull(&self, row: &OutgoingShare) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let key = share_key(row.account_id, row.peer_account_id);
        let mut table = write.open_table(schema::DM_HISTORY_SHARE_OUTGOING)?;
        let stored = table
            .get(key.as_slice())?
            .map(|value| decode_outgoing(row.account_id, row.peer_account_id, value.value()))
            .transpose()?;
        let Some(stored) = stored else {
            return Ok(false);
        };
        if stored.request_id != row.request_id || stored.state != OutgoingShareState::Getting {
            return Ok(false);
        }
        table.insert(key.as_slice(), encode_outgoing(row)?.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(true)
    }

    /// Forgets the request to `peer_account` (Cancel).
    pub fn delete_dm_history_share_outgoing(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::DM_HISTORY_SHARE_OUTGOING)?
            .remove(share_key(account_id, peer_account_id).as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Drops the pending request `request_id` of one contact, whose device is no longer theirs. A
    /// decided or newer row stays.
    pub fn drop_pending_dm_history_share_request(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        request_id: [u8; 16],
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
            let key = share_key(account_id, peer_account_id);
            let stored = table
                .get(key.as_slice())?
                .map(|value| decode_incoming(account_id, peer_account_id, value.value()))
                .transpose()?;
            if stored.is_some_and(|row| {
                row.request_id == request_id && row.state == IncomingShareState::Pending
            }) {
                table.remove(key.as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// #182: deletes the share rows, every first-seen row and the share-decision log entry of
    /// one contact, as blocking or unfriending it does.
    pub fn remove_dm_history_share_contact(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<(), StoreError> {
        self.remove_dm_history_share_contacts(account_id, &[peer_account_id])
    }

    /// [`Self::remove_dm_history_share_contact`] for a whole pass, in one write.
    pub fn remove_dm_history_share_contacts(
        &self,
        account_id: AccountId,
        peer_account_ids: &[AccountId],
    ) -> Result<(), StoreError> {
        if peer_account_ids.is_empty() {
            return Ok(());
        }
        let write = crate::durable_write(&self.database())?;
        for peer_account_id in peer_account_ids {
            remove_dm_history_share_contact_in_write(&write, account_id, *peer_account_id)?;
        }
        write.commit()?;
        Ok(())
    }

    /// When this device first saw `device_id` in `peer_account`'s manifest.
    pub fn dm_history_share_first_seen(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<Option<FirstSeenDevice>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PEER_DEVICE_FIRST_SEEN)?;
        table
            .get(
                first_seen_key(account_id, peer_account_id, device_id, device_generation)
                    .as_slice(),
            )?
            .map(|value| decode_first_seen(value.value()))
            .transpose()
    }

    /// #182: applies a sibling's share decision to this device's row. A decision for another
    /// request never replaces a row that still blocks; a decision that arrives before its request
    /// leaves a decided row the request then matches. A stop or decline for the row's own request
    /// always applies, whatever its recorded time, so clock skew cannot keep a grant serving.
    pub fn admit_dm_history_share_decision(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        decision: &DmHistoryShareDecision,
    ) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let changed = admit_share_decision_in_write(&write, account_id, peer_account_id, decision)?;
        write.commit()?;
        Ok(changed)
    }
}

/// Removes every trace of one contact's share handshake inside a caller's write: the incoming,
/// outgoing and first-seen rows and the share-decision log entry. A friendship that ends takes
/// all of them, so a sibling's later read cannot turn the decision back into a row.
pub(crate) fn remove_dm_history_share_contact_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
) -> Result<(), StoreError> {
    let prefix = share_key(account_id, peer_account_id);
    write
        .open_table(schema::DM_HISTORY_SHARE_INCOMING)?
        .remove(prefix.as_slice())?;
    write
        .open_table(schema::DM_HISTORY_SHARE_OUTGOING)?
        .remove(prefix.as_slice())?;
    let mut first_seen = write.open_table(schema::PEER_DEVICE_FIRST_SEEN)?;
    let mut end = prefix.to_vec();
    end.resize(FIRST_SEEN_KEY_BYTES, 0xff);
    let keys = first_seen
        .range(prefix.as_slice()..=end.as_slice())?
        .map(|row| row.map(|(key, _)| key.value().to_vec()))
        .collect::<Result<Vec<_>, _>>()?;
    for key in keys {
        first_seen.remove(key.as_slice())?;
    }
    drop(first_seen);
    crate::message_archive::remove_dm_history_share_decision_in_write(
        write,
        account_id,
        peer_account_id,
    )
    .map_err(|error| match error {
        crate::MessageArchiveStoreError::Store(error) => error,
        _ => StoreError::Corrupt("DM history share contact cleanup failed"),
    })?;
    Ok(())
}

/// Applies `decision` inside an existing write; shared by the live session and the own-history
/// mailbox carrier. Returns whether the row changed.
pub(crate) fn admit_share_decision_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    decision: &DmHistoryShareDecision,
) -> Result<bool, StoreError> {
    let mut table = write.open_table(schema::DM_HISTORY_SHARE_INCOMING)?;
    let key = share_key(account_id, peer_account_id);
    let existing = table
        .get(key.as_slice())?
        .map(|value| decode_incoming(account_id, peer_account_id, value.value()))
        .transpose()?;
    let state = match decision.decision {
        DmHistoryShareDecisionCode::APPROVED => IncomingShareState::Approved,
        DmHistoryShareDecisionCode::DECLINED => IncomingShareState::Declined,
        DmHistoryShareDecisionCode::STOPPED => IncomingShareState::Stopped,
        // An unknown code clears the prompt and does nothing else.
        _ => IncomingShareState::Stopped,
    };
    match existing {
        Some(mut row) if row.request_id == decision.request_id => {
            // A stop or decline from a sibling always wins: clocks between devices may skew,
            // so a decision's own time never orders it. `APPROVED` applies only to a request
            // still waiting for an answer; a declined or stopped row never reopens.
            let applies = match decision.decision {
                DmHistoryShareDecisionCode::APPROVED => row.state == IncomingShareState::Pending,
                _ => !matches!(
                    row.state,
                    IncomingShareState::Declined | IncomingShareState::Stopped
                ),
            };
            if !applies {
                return Ok(false);
            }
            if row.state == state && row.decided_at_ms == Some(decision.decided_at_ms) {
                return Ok(false);
            }
            row.state = state;
            row.decided_at_ms = Some(decision.decided_at_ms);
            table.insert(key.as_slice(), encode_incoming(&row)?.as_slice())?;
            Ok(true)
        }
        Some(row) => {
            // Another request's decision never replaces a row that still blocks. Once the row is
            // finished or no longer blocks, keep the decided row so the request that follows
            // matches it and shows no prompt (spec test 18).
            if incoming_share_blocks(&row, decision.decided_at_ms) {
                return Ok(false);
            }
            let row = decided_row(account_id, peer_account_id, decision, state);
            table.insert(key.as_slice(), encode_incoming(&row)?.as_slice())?;
            Ok(true)
        }
        None => {
            let row = decided_row(account_id, peer_account_id, decision, state);
            table.insert(key.as_slice(), encode_incoming(&row)?.as_slice())?;
            Ok(true)
        }
    }
}

/// The row a sibling decision leaves when this device holds none for its request.
fn decided_row(
    account_id: AccountId,
    peer_account_id: AccountId,
    decision: &DmHistoryShareDecision,
    state: IncomingShareState,
) -> IncomingShare {
    IncomingShare {
        account_id,
        peer_account_id,
        request_id: decision.request_id,
        days: 0,
        requester_device_id: DeviceId::from_bytes([0; DeviceId::BYTE_LEN]),
        requester_device_generation: 0,
        received_at_ms: decision.decided_at_ms,
        state,
        decided_at_ms: Some(decision.decided_at_ms),
        grant_expires_at_ms: None,
    }
}

/// Whether `row` still blocks a new request from the same contact at `at_ms`: the coordinator's
/// 72-hour block for a pending or declined request, and the prompt's seven-day life for an
/// approved one.
#[must_use]
pub fn incoming_share_blocks(row: &IncomingShare, at_ms: u64) -> bool {
    const REQUEST_BLOCK_MS: u64 = 72 * 60 * 60 * 1_000;
    const PROMPT_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
    match row.state {
        IncomingShareState::Pending | IncomingShareState::Declined => {
            at_ms < row.received_at_ms.saturating_add(REQUEST_BLOCK_MS)
        }
        IncomingShareState::Approved | IncomingShareState::Serving => {
            at_ms
                < row
                    .grant_expires_at_ms
                    .unwrap_or_else(|| row.received_at_ms.saturating_add(PROMPT_LIFETIME_MS))
        }
        IncomingShareState::Served | IncomingShareState::Stopped => false,
    }
}

/// Records the active devices of `manifest` as first seen at `now_ms`, and forgets rows of
/// devices the manifest no longer names. `baseline` marks every device of the first manifest
/// this store ever applied for the contact.
pub(crate) fn record_first_seen_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    manifest: &DeviceManifest,
    now_ms: u64,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::PEER_DEVICE_FIRST_SEEN)?;
    let sentinel = first_seen_key(
        account_id,
        peer_account_id,
        DeviceId::from_bytes([0; DeviceId::BYTE_LEN]),
        0,
    );
    let initialized = table.get(sentinel.as_slice())?.is_some();
    let prefix = share_key(account_id, peer_account_id);
    let mut present = Vec::new();
    for entry in manifest.id_body.active_devices.as_slice() {
        present.push((entry.device_id, entry.device_generation));
        let key = first_seen_key(
            account_id,
            peer_account_id,
            entry.device_id,
            entry.device_generation,
        );
        if table.get(key.as_slice())?.is_none() {
            let value = encode_first_seen(FirstSeenDevice {
                first_seen_ms: now_ms,
                baseline: !initialized,
            });
            table.insert(key.as_slice(), value.as_slice())?;
        }
    }
    // Stop exactly at the end of this contact's prefix instead of walking every later row, and
    // propagate a table read error instead of silently treating the row as absent.
    let mut end = prefix.to_vec();
    end.resize(FIRST_SEEN_KEY_BYTES, 0xff);
    let mut stale = Vec::new();
    for row in table.range(prefix.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        let key = key.value().to_vec();
        if key.as_slice() == sentinel.as_slice() {
            continue;
        }
        let Some((device_id, generation)) = decode_first_seen_key_tail(&key) else {
            continue;
        };
        if !present.contains(&(device_id, generation)) {
            stale.push(key);
        }
    }
    for key in stale {
        table.remove(key.as_slice())?;
    }
    if !initialized {
        table.insert(
            sentinel.as_slice(),
            encode_first_seen(FirstSeenDevice {
                first_seen_ms: 0,
                baseline: false,
            })
            .as_slice(),
        )?;
    }
    Ok(())
}

fn share_key(account_id: AccountId, peer_account_id: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(peer_account_id.as_bytes());
    key
}

fn peer_from_key(key: &[u8]) -> Result<AccountId, StoreError> {
    if key.len() != KEY_BYTES {
        return Err(StoreError::Corrupt("DM history share row key"));
    }
    Ok(AccountId::from_bytes(
        key[AccountId::BYTE_LEN..]
            .try_into()
            .map_err(|_| StoreError::Corrupt("DM history share peer"))?,
    ))
}

fn first_seen_key(
    account_id: AccountId,
    peer_account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> [u8; FIRST_SEEN_KEY_BYTES] {
    let mut key = [0; FIRST_SEEN_KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..KEY_BYTES].copy_from_slice(peer_account_id.as_bytes());
    key[KEY_BYTES..KEY_BYTES + DeviceId::BYTE_LEN].copy_from_slice(device_id.as_bytes());
    key[KEY_BYTES + DeviceId::BYTE_LEN..].copy_from_slice(&device_generation.to_be_bytes());
    key
}

fn decode_first_seen_key_tail(key: &[u8]) -> Option<(DeviceId, u32)> {
    if key.len() != FIRST_SEEN_KEY_BYTES {
        return None;
    }
    let device_id = DeviceId::from_bytes(
        key[KEY_BYTES..KEY_BYTES + DeviceId::BYTE_LEN]
            .try_into()
            .ok()?,
    );
    let generation = u32::from_be_bytes(key[KEY_BYTES + DeviceId::BYTE_LEN..].try_into().ok()?);
    Some((device_id, generation))
}

fn encode_incoming(row: &IncomingShare) -> Result<Vec<u8>, StoreError> {
    let mut body = Vec::with_capacity(INCOMING_VALUE_BYTES);
    body.extend_from_slice(&row.request_id);
    body.extend_from_slice(&row.days.to_be_bytes());
    body.extend_from_slice(row.requester_device_id.as_bytes());
    body.extend_from_slice(&row.requester_device_generation.to_be_bytes());
    body.extend_from_slice(&row.received_at_ms.to_be_bytes());
    body.push(row.state.code());
    body.extend_from_slice(&row.decided_at_ms.unwrap_or(0).to_be_bytes());
    body.extend_from_slice(&row.grant_expires_at_ms.unwrap_or(0).to_be_bytes());
    crate::canonical_value::frame(ROW_VERSION, &body, INCOMING_VALUE_BYTES)
        .map_err(|_| StoreError::Corrupt("DM history share incoming row"))
}

fn decode_incoming(
    account_id: AccountId,
    peer_account_id: AccountId,
    encoded: &[u8],
) -> Result<IncomingShare, StoreError> {
    let body = crate::canonical_value::body(encoded, ROW_VERSION, INCOMING_VALUE_BYTES)
        .map_err(|_| StoreError::Corrupt("DM history share incoming row"))?;
    if body.len() != INCOMING_VALUE_BYTES {
        return Err(StoreError::Corrupt("DM history share incoming row"));
    }
    let mut reader = Reader::new(body);
    let request_id = reader.array16()?;
    let days = reader.u32()?;
    let requester_device_id = DeviceId::from_bytes(reader.array32()?);
    let requester_device_generation = reader.u32()?;
    let received_at_ms = reader.u64()?;
    let state = IncomingShareState::from_code(reader.u8()?)?;
    let decided = reader.u64()?;
    let expires = reader.u64()?;
    if account_id == peer_account_id || received_at_ms == 0 {
        return Err(StoreError::Corrupt("DM history share incoming row"));
    }
    Ok(IncomingShare {
        account_id,
        peer_account_id,
        request_id,
        days,
        requester_device_id,
        requester_device_generation,
        received_at_ms,
        state,
        decided_at_ms: (decided != 0).then_some(decided),
        grant_expires_at_ms: (expires != 0).then_some(expires),
    })
}

fn encode_outgoing(row: &OutgoingShare) -> Result<Vec<u8>, StoreError> {
    let grant = row
        .grant
        .as_ref()
        .map(encode_canonical_body)
        .transpose()
        .map_err(|_| StoreError::Corrupt("DM history share grant"))?;
    let mut body = Vec::with_capacity(OUTGOING_VALUE_BYTES);
    body.extend_from_slice(&row.request_id);
    body.extend_from_slice(&row.days.to_be_bytes());
    body.extend_from_slice(&row.asked_at_ms.to_be_bytes());
    body.push(row.state.code());
    match &grant {
        Some(grant) => {
            let len = u16::try_from(grant.len())
                .map_err(|_| StoreError::Corrupt("DM history share grant length"))?;
            body.extend_from_slice(&len.to_be_bytes());
            body.extend_from_slice(grant);
        }
        None => body.extend_from_slice(&0_u16.to_be_bytes()),
    }
    match row.server_device_id {
        Some(device) => {
            body.push(1);
            body.extend_from_slice(device.as_bytes());
        }
        None => {
            body.push(0);
            body.extend_from_slice(&[0; DeviceId::BYTE_LEN]);
        }
    }
    match row.cursor {
        Some(cursor) => {
            body.push(1);
            body.extend_from_slice(&cursor.created_at_ms.to_be_bytes());
            body.extend_from_slice(&cursor.seq.to_be_bytes());
            match cursor.app {
                Some(app) => {
                    body.push(1);
                    body.extend_from_slice(&app.instance);
                    body.extend_from_slice(&app.after_serial.to_be_bytes());
                }
                None => {
                    body.push(0);
                    body.extend_from_slice(&[0; 16 + 8]);
                }
            }
        }
        None => {
            body.push(0);
            body.extend_from_slice(&[0; CURSOR_BYTES]);
        }
    }
    body.extend_from_slice(&row.imported.to_be_bytes());
    match row.estimate {
        Some(estimate) => {
            body.push(1);
            body.extend_from_slice(&estimate.to_be_bytes());
        }
        None => {
            body.push(0);
            body.extend_from_slice(&0_u32.to_be_bytes());
        }
    }
    crate::canonical_value::frame(ROW_VERSION, &body, OUTGOING_VALUE_BYTES)
        .map_err(|_| StoreError::Corrupt("DM history share outgoing row"))
}

fn decode_outgoing(
    account_id: AccountId,
    peer_account_id: AccountId,
    encoded: &[u8],
) -> Result<OutgoingShare, StoreError> {
    let body = crate::canonical_value::body(encoded, ROW_VERSION, OUTGOING_VALUE_BYTES)
        .map_err(|_| StoreError::Corrupt("DM history share outgoing row"))?;
    let mut reader = Reader::new(body);
    let request_id = reader.array16()?;
    let days = reader.u32()?;
    let asked_at_ms = reader.u64()?;
    let state = OutgoingShareState::from_code(reader.u8()?)?;
    let grant_len = usize::from(reader.u16()?);
    let grant = if grant_len == 0 {
        None
    } else {
        Some(
            decode_canonical_body::<SignedDmHistoryShareGrant>(reader.take(grant_len)?)
                .map_err(|_| StoreError::Corrupt("DM history share grant"))?,
        )
    };
    let server_device_id = match reader.u8()? {
        0 => {
            reader.take(DeviceId::BYTE_LEN)?;
            None
        }
        1 => Some(DeviceId::from_bytes(reader.array32()?)),
        _ => return Err(StoreError::Corrupt("DM history share server device")),
    };
    let cursor = match reader.u8()? {
        0 => {
            reader.take(CURSOR_BYTES)?;
            None
        }
        1 => {
            let created_at_ms = reader.u64()?;
            let seq = reader.u64()?;
            let app = match reader.u8()? {
                0 => {
                    reader.take(16 + 8)?;
                    None
                }
                1 => Some(hub_core::dm_history_share::DmHistoryShareAppCursor {
                    instance: reader.array16()?,
                    after_serial: reader.u64()?,
                }),
                _ => return Err(StoreError::Corrupt("DM history share app cursor")),
            };
            Some(DmHistoryShareCursor {
                created_at_ms,
                seq,
                app,
            })
        }
        _ => return Err(StoreError::Corrupt("DM history share cursor")),
    };
    let imported = reader.u32()?;
    let estimate = match reader.u8()? {
        0 => {
            reader.u32()?;
            None
        }
        1 => Some(reader.u32()?),
        _ => return Err(StoreError::Corrupt("DM history share estimate")),
    };
    if account_id == peer_account_id || asked_at_ms == 0 || !reader.is_empty() {
        return Err(StoreError::Corrupt("DM history share outgoing row"));
    }
    Ok(OutgoingShare {
        account_id,
        peer_account_id,
        request_id,
        days,
        asked_at_ms,
        state,
        grant,
        server_device_id,
        cursor,
        imported,
        estimate,
    })
}

fn encode_first_seen(row: FirstSeenDevice) -> Vec<u8> {
    let mut body = Vec::with_capacity(FIRST_SEEN_VALUE_BYTES);
    body.extend_from_slice(&row.first_seen_ms.to_be_bytes());
    body.push(u8::from(row.baseline));
    body
}

fn decode_first_seen(encoded: &[u8]) -> Result<FirstSeenDevice, StoreError> {
    if encoded.len() != FIRST_SEEN_VALUE_BYTES {
        return Err(StoreError::Corrupt("first-seen device row"));
    }
    Ok(FirstSeenDevice {
        first_seen_ms: u64::from_be_bytes(
            encoded[..8]
                .try_into()
                .map_err(|_| StoreError::Corrupt("first-seen device row"))?,
        ),
        baseline: encoded[8] != 0,
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], StoreError> {
        if self.bytes.len() < count {
            return Err(StoreError::Corrupt("DM history share row is short"));
        }
        let (taken, rest) = self.bytes.split_at(count);
        self.bytes = rest;
        Ok(taken)
    }

    fn array16(&mut self) -> Result<[u8; 16], StoreError> {
        self.take(16)?
            .try_into()
            .map_err(|_| StoreError::Corrupt("DM history share row"))
    }

    fn array32(&mut self) -> Result<[u8; 32], StoreError> {
        self.take(32)?
            .try_into()
            .map_err(|_| StoreError::Corrupt("DM history share row"))
    }

    fn u8(&mut self) -> Result<u8, StoreError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, StoreError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().map_err(
            |_| StoreError::Corrupt("DM history share row"),
        )?))
    }

    fn u32(&mut self) -> Result<u32, StoreError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().map_err(
            |_| StoreError::Corrupt("DM history share row"),
        )?))
    }

    fn u64(&mut self) -> Result<u64, StoreError> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().map_err(
            |_| StoreError::Corrupt("DM history share row"),
        )?))
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        dm_history_share::DmHistoryShareGrantUnsigned,
        wire::{Ed25519Signature, WireVersion},
    };

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn incoming() -> IncomingShare {
        IncomingShare {
            account_id: account(1),
            peer_account_id: account(2),
            request_id: [3; 16],
            days: 30,
            requester_device_id: DeviceId::from_bytes([4; 32]),
            requester_device_generation: 2,
            received_at_ms: 1_700_000_000_000,
            state: IncomingShareState::Pending,
            decided_at_ms: None,
            grant_expires_at_ms: None,
        }
    }

    fn outgoing() -> OutgoingShare {
        let unsigned = DmHistoryShareGrantUnsigned {
            version: WireVersion::new(),
            grant_id: [3; 16],
            owner_account_id: account(1),
            signer_device_id: DeviceId::from_bytes([5; 32]),
            signer_device_generation: 1,
            requester_account_id: account(2),
            requester_device_id: DeviceId::from_bytes([4; 32]),
            requester_device_generation: 2,
            since_ms: 1_700_000_000_000 - 30 * 86_400_000,
            until_ms: 1_700_000_000_000,
            issued_at_ms: 1_700_000_000_000,
            expires_at_ms: 1_700_000_000_000 + 604_800_000,
            ext: Default::default(),
        };
        OutgoingShare {
            account_id: account(1),
            peer_account_id: account(2),
            request_id: [3; 16],
            days: 30,
            asked_at_ms: 1_700_000_000_000,
            state: OutgoingShareState::Getting,
            grant: Some(SignedDmHistoryShareGrant {
                version: WireVersion::new(),
                device_signature: Ed25519Signature::from_bytes([9; 64]),
                unsigned,
            }),
            server_device_id: Some(DeviceId::from_bytes([5; 32])),
            cursor: Some(DmHistoryShareCursor {
                created_at_ms: 1_699_999_999_000,
                seq: 17,
                app: None,
            }),
            imported: 12,
            estimate: Some(42),
        }
    }

    #[test]
    fn a_pending_request_round_trips_and_is_listed() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_incoming(&incoming()).unwrap();
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap(),
            Some(incoming())
        );
        assert_eq!(
            store.dm_history_share_pending(account(1)).unwrap(),
            vec![incoming()]
        );
        assert!(
            store
                .dm_history_share_pending(account(2))
                .unwrap()
                .is_empty()
        );
    }

    /// Yapps lane 2: a cursor inside one app's updates survives the outgoing row.
    #[test]
    fn an_outgoing_cursor_inside_an_app_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut row = outgoing();
        row.cursor = Some(DmHistoryShareCursor {
            created_at_ms: 1_699_999_999_000,
            seq: 17,
            app: Some(hub_core::dm_history_share::DmHistoryShareAppCursor {
                instance: [0x42; 16],
                after_serial: 4_096,
            }),
        });
        store.put_dm_history_share_outgoing(&row).unwrap();
        assert_eq!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap(),
            Some(row)
        );
    }

    #[test]
    fn an_outgoing_grant_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_outgoing(&outgoing()).unwrap();
        assert_eq!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap(),
            Some(outgoing())
        );
        store
            .delete_dm_history_share_outgoing(account(1), account(2))
            .unwrap();
        assert_eq!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_pull_write_refuses_a_cancelled_or_changed_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_outgoing(&outgoing()).unwrap();

        let mut page = outgoing();
        page.cursor = Some(DmHistoryShareCursor {
            created_at_ms: 1_699_999_998_000,
            seq: 9,
            app: None,
        });
        page.imported = 24;
        assert!(store.commit_dm_history_share_pull(&page).unwrap());
        assert_eq!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap()
                .unwrap(),
            page
        );

        // Cancel removes the row; the late page write does not bring it back.
        store
            .delete_dm_history_share_outgoing(account(1), account(2))
            .unwrap();
        assert!(!store.commit_dm_history_share_pull(&page).unwrap());
        assert_eq!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap(),
            None
        );

        // A newer request owns the row; the old pull writes nothing over it.
        let mut newer = outgoing();
        newer.request_id = [8; 16];
        store.put_dm_history_share_outgoing(&newer).unwrap();
        assert!(!store.commit_dm_history_share_pull(&page).unwrap());
        assert_eq!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap()
                .unwrap(),
            newer
        );
    }

    #[test]
    fn a_decision_before_its_request_leaves_a_decided_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let decision = DmHistoryShareDecision {
            request_id: [7; 16],
            decision: DmHistoryShareDecisionCode::APPROVED,
            decided_at_ms: 1_700_000_000_000,
            ext: Default::default(),
        };
        assert!(
            store
                .admit_dm_history_share_decision(account(1), account(2), &decision)
                .unwrap()
        );
        let row = store
            .dm_history_share_incoming(account(1), account(2))
            .unwrap()
            .unwrap();
        assert_eq!(row.request_id, [7; 16]);
        assert_eq!(row.state, IncomingShareState::Approved);
        assert_eq!(row.decided_at_ms, Some(1_700_000_000_000));
        assert!(
            store
                .dm_history_share_pending(account(1))
                .unwrap()
                .is_empty()
        );
    }

    fn decision(
        request_id: [u8; 16],
        decision: DmHistoryShareDecisionCode,
        decided_at_ms: u64,
    ) -> DmHistoryShareDecision {
        DmHistoryShareDecision {
            request_id,
            decision,
            decided_at_ms,
            ext: Default::default(),
        }
    }

    #[test]
    fn a_stale_time_never_saves_a_serving_row_from_a_siblings_stop() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut row = incoming();
        row.state = IncomingShareState::Serving;
        row.decided_at_ms = Some(200);
        store.put_dm_history_share_incoming(&row).unwrap();
        assert!(
            store
                .admit_dm_history_share_decision(
                    account(1),
                    account(2),
                    &decision([3; 16], DmHistoryShareDecisionCode::STOPPED, 100),
                )
                .unwrap(),
            "a stop decided earlier by a sibling's skewed clock still applies"
        );
        let stored = store
            .dm_history_share_incoming(account(1), account(2))
            .unwrap()
            .unwrap();
        assert_eq!(stored.state, IncomingShareState::Stopped);
        assert_eq!(stored.decided_at_ms, Some(100));

        let mut row = incoming();
        row.state = IncomingShareState::Approved;
        row.decided_at_ms = Some(200);
        store.put_dm_history_share_incoming(&row).unwrap();
        assert!(
            store
                .admit_dm_history_share_decision(
                    account(1),
                    account(2),
                    &decision([3; 16], DmHistoryShareDecisionCode::DECLINED, 100),
                )
                .unwrap(),
            "a decline decided earlier still wins"
        );
    }

    #[test]
    fn a_declined_or_stopped_row_never_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        for finished in [IncomingShareState::Declined, IncomingShareState::Stopped] {
            let mut row = incoming();
            row.state = finished;
            row.decided_at_ms = Some(100);
            store.put_dm_history_share_incoming(&row).unwrap();
            assert!(
                !store
                    .admit_dm_history_share_decision(
                        account(1),
                        account(2),
                        &decision([3; 16], DmHistoryShareDecisionCode::APPROVED, 200),
                    )
                    .unwrap(),
                "{finished:?} is never reopened by APPROVED"
            );
            assert_eq!(
                store
                    .dm_history_share_incoming(account(1), account(2))
                    .unwrap()
                    .unwrap()
                    .state,
                finished
            );
        }
    }

    fn signed_grant() -> SignedDmHistoryShareGrant {
        outgoing().grant.unwrap()
    }

    #[test]
    fn begin_serving_refuses_a_grant_that_is_declined_stopped_or_served() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        for state in [
            IncomingShareState::Declined,
            IncomingShareState::Stopped,
            IncomingShareState::Served,
        ] {
            let mut row = incoming();
            row.state = state;
            row.decided_at_ms = Some(50);
            store.put_dm_history_share_incoming(&row).unwrap();
            assert!(matches!(
                store.begin_dm_history_share_serving(account(1), &signed_grant(), 500),
                Err(crate::MessageArchiveStoreError::ChangeRefused)
            ));
            assert_eq!(
                store
                    .dm_history_share_incoming(account(1), account(2))
                    .unwrap()
                    .unwrap()
                    .state,
                state
            );
        }
    }

    #[test]
    fn begin_serving_keeps_its_decision_and_replaces_another_requests_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut row = incoming();
        row.received_at_ms = 1_000;
        row.decided_at_ms = Some(200);
        store.put_dm_history_share_incoming(&row).unwrap();
        store
            .begin_dm_history_share_serving(account(1), &signed_grant(), 500)
            .unwrap();
        let stored = store
            .dm_history_share_incoming(account(1), account(2))
            .unwrap()
            .unwrap();
        assert_eq!(stored.state, IncomingShareState::Serving);
        assert_eq!(stored.days, row.days);
        assert_eq!(stored.received_at_ms, row.received_at_ms);
        assert_eq!(stored.decided_at_ms, row.decided_at_ms);

        let mut other = incoming();
        other.request_id = [9; 16];
        other.received_at_ms = 1_000;
        other.decided_at_ms = Some(200);
        store.put_dm_history_share_incoming(&other).unwrap();
        store
            .begin_dm_history_share_serving(account(1), &signed_grant(), 700)
            .unwrap();
        let stored = store
            .dm_history_share_incoming(account(1), account(2))
            .unwrap()
            .unwrap();
        assert_eq!(stored.request_id, signed_grant().unsigned.grant_id);
        assert_eq!(stored.days, 0);
        assert_eq!(stored.received_at_ms, 700);
        assert_eq!(stored.decided_at_ms, None);
        assert_eq!(stored.state, IncomingShareState::Serving);
    }

    #[test]
    fn mark_served_only_changes_this_grants_serving_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut row = incoming();
        store.put_dm_history_share_incoming(&row).unwrap();
        assert!(
            !store
                .mark_dm_history_share_served(account(1), account(2), [3; 16])
                .unwrap()
        );
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap()
                .state,
            IncomingShareState::Pending
        );

        row.request_id = [9; 16];
        row.state = IncomingShareState::Serving;
        store.put_dm_history_share_incoming(&row).unwrap();
        assert!(
            !store
                .mark_dm_history_share_served(account(1), account(2), [3; 16])
                .unwrap()
        );

        row.request_id = [3; 16];
        store.put_dm_history_share_incoming(&row).unwrap();
        assert!(
            store
                .mark_dm_history_share_served(account(1), account(2), [3; 16])
                .unwrap()
        );
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap()
                .state,
            IncomingShareState::Served
        );
    }

    #[test]
    fn decline_checks_the_pending_row_in_its_write() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_incoming(&incoming()).unwrap();
        let mut row = incoming();
        row.state = IncomingShareState::Declined;
        let declined = decision([3; 16], DmHistoryShareDecisionCode::DECLINED, 300);
        store
            .decline_dm_history_share_request(&row, &declined)
            .unwrap();
        assert!(matches!(
            store.decline_dm_history_share_request(&row, &declined),
            Err(crate::MessageArchiveStoreError::ChangeRefused)
        ));
        let mut approved = incoming();
        approved.state = IncomingShareState::Approved;
        store.put_dm_history_share_incoming(&approved).unwrap();
        assert!(matches!(
            store.decline_dm_history_share_request(&row, &declined),
            Err(crate::MessageArchiveStoreError::ChangeRefused)
        ));
    }

    #[test]
    fn stop_checks_an_approved_or_serving_row_in_its_write() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_incoming(&incoming()).unwrap();
        let mut row = incoming();
        row.state = IncomingShareState::Stopped;
        let stopped = decision([3; 16], DmHistoryShareDecisionCode::STOPPED, 300);
        assert!(matches!(
            store.stop_dm_history_share_request(&row, &stopped),
            Err(crate::MessageArchiveStoreError::ChangeRefused)
        ));
        let mut approved = incoming();
        approved.state = IncomingShareState::Approved;
        store.put_dm_history_share_incoming(&approved).unwrap();
        store.stop_dm_history_share_request(&row, &stopped).unwrap();
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap()
                .state,
            IncomingShareState::Stopped
        );
    }

    #[test]
    fn a_served_row_changes_only_to_stopped() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut row = incoming();
        row.state = IncomingShareState::Served;
        row.decided_at_ms = Some(100);
        store.put_dm_history_share_incoming(&row).unwrap();
        assert!(
            !store
                .admit_dm_history_share_decision(
                    account(1),
                    account(2),
                    &decision([3; 16], DmHistoryShareDecisionCode::APPROVED, 200),
                )
                .unwrap()
        );
        assert!(
            store
                .admit_dm_history_share_decision(
                    account(1),
                    account(2),
                    &decision([3; 16], DmHistoryShareDecisionCode::STOPPED, 300),
                )
                .unwrap()
        );
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap()
                .state,
            IncomingShareState::Stopped
        );
    }

    #[test]
    fn another_requests_decision_replaces_only_a_finished_or_expired_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut blocking = incoming();
        blocking.received_at_ms = 10_000;
        store.put_dm_history_share_incoming(&blocking).unwrap();
        assert!(
            !store
                .admit_dm_history_share_decision(
                    account(1),
                    account(2),
                    &decision([8; 16], DmHistoryShareDecisionCode::DECLINED, 10_001),
                )
                .unwrap(),
            "a pending row still blocks the other request's decision"
        );

        for (state, received_at_ms) in [
            (IncomingShareState::Served, 10_000),
            (IncomingShareState::Stopped, 10_000),
            (IncomingShareState::Declined, 1),
        ] {
            let mut row = incoming();
            row.state = state;
            row.received_at_ms = received_at_ms;
            row.decided_at_ms = Some(received_at_ms + 1);
            store.put_dm_history_share_incoming(&row).unwrap();
            assert!(
                store
                    .admit_dm_history_share_decision(
                        account(1),
                        account(2),
                        &decision([8; 16], DmHistoryShareDecisionCode::DECLINED, 1_000_000_000),
                    )
                    .unwrap(),
                "{state:?} no longer blocks, so the sibling's decision is kept"
            );
            let stored = store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap();
            assert_eq!(stored.request_id, [8; 16]);
            assert_eq!(stored.state, IncomingShareState::Declined);
            assert_eq!(stored.decided_at_ms, Some(1_000_000_000));
        }
    }

    #[test]
    fn removing_a_contact_removes_both_rows_and_its_first_seen_rows() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut incoming = incoming();
        incoming.state = IncomingShareState::Pending;
        store.put_dm_history_share_incoming(&incoming).unwrap();
        store.put_dm_history_share_outgoing(&outgoing()).unwrap();
        let device = DeviceId::from_bytes([4; 32]);
        let write = crate::durable_write(&store.database()).unwrap();
        write
            .open_table(schema::PEER_DEVICE_FIRST_SEEN)
            .unwrap()
            .insert(
                first_seen_key(account(1), account(2), device, 2).as_slice(),
                encode_first_seen(FirstSeenDevice {
                    first_seen_ms: 1_000,
                    baseline: false,
                })
                .as_slice(),
            )
            .unwrap();
        write
            .open_table(schema::PEER_DEVICE_FIRST_SEEN)
            .unwrap()
            .insert(
                first_seen_key(account(1), account(3), device, 2).as_slice(),
                encode_first_seen(FirstSeenDevice {
                    first_seen_ms: 1_000,
                    baseline: false,
                })
                .as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
        assert!(
            store
                .dm_history_share_first_seen(account(1), account(2), device, 2)
                .unwrap()
                .is_some()
        );
        let write = crate::durable_write(&store.database()).unwrap();
        crate::message_archive::append_dm_history_share_decision_in_write(
            &write,
            account(1),
            account(2),
            &decision([3; 16], DmHistoryShareDecisionCode::DECLINED, 500),
        )
        .unwrap();
        write.commit().unwrap();
        assert_eq!(
            store
                .message_archive()
                .history_page(account(1), 0, 64, 1 << 20)
                .unwrap()
                .entries
                .iter()
                .filter(|entry| matches!(
                    entry,
                    crate::MessageArchiveHistoryEntry::ShareDecision { .. }
                ))
                .count(),
            1
        );

        store
            .remove_dm_history_share_contact(account(1), account(2))
            .unwrap();
        assert!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .dm_history_share_outgoing(account(1), account(2))
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .dm_history_share_first_seen(account(1), account(2), device, 2)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .message_archive()
                .history_page(account(1), 0, 64, 1 << 20)
                .unwrap()
                .entries
                .iter()
                .all(|entry| !matches!(
                    entry,
                    crate::MessageArchiveHistoryEntry::ShareDecision { .. }
                ))
        );
        assert!(
            store
                .dm_history_share_first_seen(account(1), account(3), device, 2)
                .unwrap()
                .is_some(),
            "another contact's first-seen rows stay"
        );
    }

    #[test]
    fn a_later_decision_replaces_the_earlier_one() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_incoming(&incoming()).unwrap();
        let mut approved_row = incoming();
        approved_row.state = IncomingShareState::Approved;
        approved_row.decided_at_ms = Some(100);
        let approved = decision([3; 16], DmHistoryShareDecisionCode::APPROVED, 100);
        let write = crate::durable_write(&store.database()).unwrap();
        crate::dm_history_share::put_approval_in_write(
            &write,
            &DmHistoryShareApproval {
                row: &approved_row,
                decision: &approved,
            },
        )
        .unwrap();
        write.commit().unwrap();
        let mut stopped_row = approved_row;
        stopped_row.state = IncomingShareState::Stopped;
        stopped_row.decided_at_ms = Some(300);
        let stopped = decision([3; 16], DmHistoryShareDecisionCode::STOPPED, 300);
        store
            .stop_dm_history_share_request(&stopped_row, &stopped)
            .unwrap();
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap()
                .state,
            IncomingShareState::Stopped
        );
        let page = store
            .message_archive()
            .history_page(account(1), 0, 64, 1 << 20)
            .unwrap();
        let decisions = page
            .entries
            .iter()
            .filter_map(|entry| match entry {
                crate::MessageArchiveHistoryEntry::ShareDecision {
                    decision: stored, ..
                } => Some(stored),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(decisions.len(), 1, "one decision per contact");
        assert_eq!(
            decisions[0].decision,
            DmHistoryShareDecisionCode::STOPPED,
            "the newer decision is the stored one"
        );
    }

    fn approve_in_store(store: &Store) {
        store.put_dm_history_share_incoming(&incoming()).unwrap();
        let mut row = incoming();
        row.state = IncomingShareState::Approved;
        row.decided_at_ms = Some(100);
        let write = crate::durable_write(&store.database()).unwrap();
        crate::dm_history_share::put_approval_in_write(
            &write,
            &DmHistoryShareApproval {
                row: &row,
                decision: &decision([3; 16], DmHistoryShareDecisionCode::APPROVED, 100),
            },
        )
        .unwrap();
        write.commit().unwrap();
    }

    #[test]
    fn a_share_decision_passes_the_archive_audit() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        approve_in_store(&store);
        crate::message_archive::audit(&store.database()).unwrap();
    }

    #[test]
    fn repair_restores_a_share_decisions_subject_row_at_its_header_key() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        approve_in_store(&store);

        let mut header = vec![8_u8];
        header.extend_from_slice(account(1).as_bytes());
        header.extend_from_slice(account(2).as_bytes());
        let subject_key = [&[2_u8][..], header.as_slice()].concat();
        let write = crate::durable_write(&store.database()).unwrap();
        assert!(
            write
                .open_table(schema::MESSAGE_ARCHIVE_LOG)
                .unwrap()
                .remove(subject_key.as_slice())
                .unwrap()
                .is_some()
        );
        write.commit().unwrap();

        assert!(crate::message_archive::audit(&store.database()).is_err());
        crate::message_archive::repair(&store).unwrap();
        crate::message_archive::audit(&store.database()).unwrap();

        let read = store.database().begin_read().unwrap();
        let log = read.open_table(schema::MESSAGE_ARCHIVE_LOG).unwrap();
        let mut rows = 0;
        for row in log.iter().unwrap() {
            let (key, value) = row.unwrap();
            let key = key.value();
            if key.first() == Some(&2) && key[1..].starts_with(&header) {
                rows += 1;
                assert_eq!(
                    key[1..].len(),
                    header.len(),
                    "a share decision keys on its header alone"
                );
                assert_eq!(value.value().len(), 8, "a subject row holds its sequence");
            }
        }
        assert_eq!(rows, 1);
    }

    #[test]
    fn a_decision_updates_only_its_own_request() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        store.put_dm_history_share_incoming(&incoming()).unwrap();
        let other = DmHistoryShareDecision {
            request_id: [8; 16],
            decision: DmHistoryShareDecisionCode::DECLINED,
            decided_at_ms: 1_700_000_000_100,
            ext: Default::default(),
        };
        assert!(
            !store
                .admit_dm_history_share_decision(account(1), account(2), &other)
                .unwrap()
        );
        assert_eq!(
            store
                .dm_history_share_incoming(account(1), account(2))
                .unwrap()
                .unwrap()
                .state,
            IncomingShareState::Pending
        );
        let mine = DmHistoryShareDecision {
            request_id: [3; 16],
            decision: DmHistoryShareDecisionCode::DECLINED,
            decided_at_ms: 1_700_000_000_100,
            ext: Default::default(),
        };
        assert!(
            store
                .admit_dm_history_share_decision(account(1), account(2), &mine)
                .unwrap()
        );
        let row = store
            .dm_history_share_incoming(account(1), account(2))
            .unwrap()
            .unwrap();
        assert_eq!(row.state, IncomingShareState::Declined);
        assert_eq!(row.decided_at_ms, Some(1_700_000_000_100));
    }
}
