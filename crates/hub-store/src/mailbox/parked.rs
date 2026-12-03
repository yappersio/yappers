//! Bounded proof-preserving replay over the existing house parked-content category.
//! Initial custody uses house per-peer policy; replay changes only an exact CAS row.

mod page;
pub use page::{ParkedMailboxIssue, ParkedMailboxPage};

use super::{MailboxError, MailboxRepository, MailboxResult, inbox_state::ReceiveInput};
use hub_core::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBytes, UnknownPart, decode_canonical_body_preserving_unknown,
        encode_canonical_body,
    },
    ids::{AccountId, PacketId},
    mailbox::{
        copy::CopyHeader,
        ids::StoreId,
        inspect::{InspectedInner, inspect_inner},
        storage_types::client_parked::ClientParkedMailbox,
    },
};
use redb::{ReadableTable, WriteTransaction};

/// Maximum scanned rows in one startup replay page.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_PARKED_MAILBOX_ROWS: usize = 64;
/// Maximum encoded key/value bytes inspected in one replay page.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_PARKED_MAILBOX_BYTES: usize = 1024 * 1024;

/// Closed snapshot of one existing house parked row, including exact CAS bytes.
/// It grants no semantic effects; preparation must revalidate crypto and held custody.
pub struct ParkedMailbox {
    original: crate::ParkedUnknown,
    body: ClientParkedMailbox,
    unknown: Option<UnknownPart>,
    generation: u64,
}
impl ParkedMailbox {
    /// Receiving local account retained at initial acceptance.
    pub const fn account(&self) -> AccountId {
        self.body.account
    }
    /// Original author account, already bound before the carrier was parked.
    pub const fn peer(&self) -> AccountId {
        self.body.peer
    }
    /// Source store of the retained exact header.
    pub const fn store(&self) -> StoreId {
        self.body.store
    }
    /// Original accepted time; replay must not renew artifact admission or expiry.
    pub const fn accepted_at_ms(&self) -> u64 {
        self.original.key.parked_at_ms
    }
    /// Packet identity that initial authenticated parking committed.
    pub const fn packet_id(&self) -> PacketId {
        PacketId::from_bytes(self.original.key.item)
    }
    /// Format level at which this exact row last remained unsupported.
    pub const fn format_level(&self) -> u32 {
        self.original.format_level
    }
    /// Canonical header with all original ignorable fields retained.
    pub fn header(&self) -> MailboxResult<CopyHeader> {
        self.understood()?;
        Ok(self.body.header.decode()?)
    }
    /// Exact original Inner, including its signed evidence and original purpose.
    pub fn inner(&self) -> MailboxResult<InspectedInner> {
        self.understood()?;
        Ok(inspect_inner(self.body.inner.as_slice())?)
    }
    /// Exact encoded parked body; unsupported semantics remain available for preservation.
    pub fn exact_bytes(&self) -> &[u8] {
        &self.original.bytes
    }
    fn understood(&self) -> MailboxResult<()> {
        if let Some(part) = &self.unknown {
            return Err(MailboxError::Unsupported(*part));
        }
        Ok(())
    }
    pub(crate) fn replay_witness(&self) -> MailboxResult<ParkedReplayWitness> {
        if self.format_level() >= hub_core::FORMAT_LEVEL {
            return Err(MailboxError::StateChanged);
        }
        Ok(ParkedReplayWitness {
            key: self.original.key,
            expected: crate::parked_unknown::encode_value(
                self.original.format_level,
                &self.original.bytes,
            ),
            generation: self.generation,
        })
    }
}

/// Exact local row authorization, never constructible from a caller's arbitrary raw packet.
pub(crate) struct ParkedReplayWitness {
    key: crate::ParkedUnknownKey,
    expected: Vec<u8>,
    generation: u64,
}
impl ParkedReplayWitness {
    pub(crate) const fn accepted_at_ms(&self) -> u64 {
        self.key.parked_at_ms
    }
    pub(crate) const fn packet_id(&self) -> PacketId {
        PacketId::from_bytes(self.key.item)
    }
}

/// Creates house parking only after the caller authenticated and decrypted this input.
/// Stored bytes contain the complete encrypted artifact and portable proof, never plaintext.
pub(crate) fn prepare_parked_mailbox(
    input: &ReceiveInput<'_>,
    packet: PacketId,
) -> MailboxResult<crate::ParkedUnknown> {
    let body = ClientParkedMailbox {
        account: input.account,
        peer: input.peer,
        store: input.store,
        header: CanonicalBytes::from_value(input.header)?,
        inner: BoundedBytes::new(input.inner.exact_bytes().to_vec())
            .map_err(|_| MailboxError::InvalidInput("parked Inner bound"))?,
        ext: Default::default(),
    };
    Ok(crate::ParkedUnknown {
        key: crate::ParkedUnknownKey {
            category: crate::ParkedUnknownCategory::MailboxContent,
            peer: input.peer,
            parked_at_ms: input.now_ms,
            item: packet.into_bytes(),
        },
        format_level: hub_core::FORMAT_LEVEL,
        bytes: encode_canonical_body(&body)?,
    })
}

pub(crate) fn check_replay_in_write(
    generation: u64,
    tx: &WriteTransaction,
    witness: &ParkedReplayWitness,
) -> MailboxResult<()> {
    if generation != witness.generation {
        return Err(MailboxError::StateChanged);
    }
    let table = tx.open_table(crate::schema::PARKED_UNKNOWN)?;
    let actual = table
        .get(witness.key.encode().as_slice())?
        .ok_or(MailboxError::StateChanged)?;
    if actual.value() != witness.expected {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}

pub(crate) fn settle_replay_in_write(
    generation: u64,
    tx: &WriteTransaction,
    witness: &ParkedReplayWitness,
    known: bool,
) -> MailboxResult<()> {
    check_replay_in_write(generation, tx, witness)?;
    let mut table = tx.open_table(crate::schema::PARKED_UNKNOWN)?;
    if known {
        table.remove(witness.key.encode().as_slice())?;
    } else {
        let (_, bytes) = crate::parked_unknown::decode_value(&witness.expected)
            .ok_or(MailboxError::Integrity("parked value header"))?;
        table.insert(
            witness.key.encode().as_slice(),
            crate::parked_unknown::encode_value(hub_core::FORMAT_LEVEL, &bytes).as_slice(),
        )?;
    }
    Ok(())
}

/// Accepted future content retains its original custody witness beyond transport expiry.
pub(crate) fn holds_identity_in_write(
    tx: &WriteTransaction,
    held: &hub_core::mailbox::storage_types::client_receive::ClientHeldIdentity,
) -> MailboxResult<bool> {
    let Some(packet) = held.packet_id else {
        return Ok(false);
    };
    let key = crate::ParkedUnknownKey {
        category: crate::ParkedUnknownCategory::MailboxContent,
        peer: held.peer,
        parked_at_ms: held.received_at_ms,
        item: packet.into_bytes(),
    };
    let table = tx.open_table(crate::schema::PARKED_UNKNOWN)?;
    let Some(value) = table.get(key.encode().as_slice())? else {
        return Ok(false);
    };
    let (_, bytes) = crate::parked_unknown::decode_value(value.value())
        .ok_or(MailboxError::Integrity("parked custody value"))?;
    let (body, unknown) = decode_canonical_body_preserving_unknown::<ClientParkedMailbox>(&bytes)?;
    if body.account != held.account || body.peer != held.peer {
        return Err(MailboxError::Integrity("parked custody account"));
    }
    if unknown.is_some() {
        return Ok(true);
    }
    let inner = match inspect_inner(body.inner.as_slice()) {
        Ok(inner) => inner,
        Err(hub_core::codec::CanonicalWireError::Unknown(_)) => return Ok(true),
        Err(error) => return Err(error.into()),
    };
    if inner.kind() != held.kind
        || inner.not_after() != held.not_after
        || *blake3::hash(inner.artifact()).as_bytes() != held.artifact_hash
    {
        return Err(MailboxError::Integrity("parked custody artifact"));
    }
    Ok(true)
}

impl MailboxRepository<'_> {
    /// Marks one still-unsupported exact row at this build's format level without erasing it.
    pub fn retain_parked_mailbox(&self, row: &ParkedMailbox) -> MailboxResult<()> {
        let witness = row.replay_witness()?;
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        settle_replay_in_write(database.generation(), &write, &witness, false)?;
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
