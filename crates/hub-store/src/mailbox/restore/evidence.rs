//! Exact recovered contacts/retirements/tickets are retained independently; no publisher LWW.
use super::*;
use hub_core::mailbox::{
    records::{RecoveryContactSummary, RetiredContact},
    storage_types::client_restore::{
        ClientRecoveredTicketRow, ClientRecoveryContactRow, ClientRecoveryRetiredRow,
    },
    sync_types::ReceivedTicket,
};

/// Exact recovery evidence family, usable only after its category-specific validation.
pub enum RecoveredEvidence {
    /// Contact summary is not current peer membership or a local acceptance decision.
    Contact(ClientRecoveryContactRow),
    /// Retired evidence dominates incompatible active contact claims.
    Retired(ClientRecoveryRetiredRow),
    /// Signed capability requires latest complete peer governance before use.
    Ticket(ClientRecoveredTicketRow),
}
/// Bounded exact-evidence page; no unknown signed child is silently projected away.
pub struct RecoveredEvidencePage {
    /// At most 64 small evidence rows, bounded by one MiB.
    pub entries: Vec<RecoveredEvidence>,
    /// Exclusive kind/peer/evidence-hash cursor for later pages.
    pub after: Option<[u8; 65]>,
}
fn key(account: AccountId, kind: u8, peer: AccountId, exact: &[u8]) -> Vec<u8> {
    [
        b"recovered/".as_slice(),
        account.as_bytes(),
        &[kind],
        peer.as_bytes(),
        blake3::hash(exact).as_bytes(),
    ]
    .concat()
}
fn put(
    tx: &redb::WriteTransaction,
    account: AccountId,
    stored_key: &[u8],
    bytes: &[u8],
) -> MailboxResult<()> {
    if let Some(old) = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(stored_key)?
        .map(|v| v.value().to_vec())
    {
        // Existing future fields are retained exactly; immutable signed evidence is the key.
        let kind = *stored_key
            .get(b"recovered/".len() + 32)
            .ok_or(MailboxError::Integrity("recovery evidence key"))?;
        let expected = match kind {
            0 => {
                let row = decode_canonical_body::<ClientRecoveryContactRow>(&old)?;
                key(row.account, kind, row.peer, row.summary.as_bytes())
            }
            1 => {
                let row = decode_canonical_body::<ClientRecoveryRetiredRow>(&old)?;
                key(row.account, kind, row.peer, row.decision.as_bytes())
            }
            2 => {
                let row = decode_canonical_body::<ClientRecoveredTicketRow>(&old)?;
                key(row.account, kind, row.peer, row.received.as_bytes())
            }
            _ => return Err(MailboxError::PendingAuthority),
        };
        if expected.as_slice() != stored_key {
            return Err(MailboxError::Integrity("recovery evidence content key"));
        }
        return Ok(());
    }
    super::super::control::persistence::put(tx, schema::MAILBOX_CONTROL, stored_key, bytes)?;
    super::super::control::revision::bump(tx, account)
}
pub(in crate::mailbox) fn retain_received(
    tx: &redb::WriteTransaction,
    account: AccountId,
    received: &CanonicalBytes<ReceivedTicket, 2551>,
) -> MailboxResult<()> {
    let peer = received.decode()?.peer;
    let row = ClientRecoveredTicketRow {
        account,
        peer,
        received: received.clone(),
        ext: Default::default(),
    };
    put(
        tx,
        account,
        &key(account, 2, peer, received.as_bytes()),
        &encode_canonical_body(&row)?,
    )
}
pub(super) fn retain_metadata(
    tx: &redb::WriteTransaction,
    account: AccountId,
    contacts: &[CanonicalBytes<RecoveryContactSummary, 688>],
    retired: &[CanonicalBytes<RetiredContact, 104>],
) -> MailboxResult<()> {
    for exact in contacts {
        let (summary, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
            hub_core::mailbox::records::RecoveryContactSummary,
        >(exact.as_bytes())?;
        let row = ClientRecoveryContactRow {
            account,
            peer: summary.peer,
            summary: exact.clone(),
            ext: Default::default(),
        };
        put(
            tx,
            account,
            &key(account, 0, summary.peer, exact.as_bytes()),
            &encode_canonical_body(&row)?,
        )?;
    }
    for exact in retired {
        let (decision, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
            hub_core::mailbox::records::RetiredContact,
        >(exact.as_bytes())?;
        let row = ClientRecoveryRetiredRow {
            account,
            peer: decision.account,
            decision: exact.clone(),
            ext: Default::default(),
        };
        put(
            tx,
            account,
            &key(account, 1, decision.account, exact.as_bytes()),
            &encode_canonical_body(&row)?,
        )?;
    }
    Ok(())
}
impl MailboxRepository<'_> {
    /// Returns unambiguous synchronized capability evidence for one peer, without granting consent.
    pub fn recovered_peer_ticket(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> MailboxResult<Option<ReceivedTicket>> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let prefix = [
            b"recovered/".as_slice(),
            account.as_bytes(),
            &[2],
            peer.as_bytes(),
        ]
        .concat();
        let end = [prefix.as_slice(), &[255; 33]].concat();
        let mut rows = table.range(prefix.as_slice()..end.as_slice())?;
        let Some(item) = rows.next() else {
            return Ok(None);
        };
        let (stored, bytes) = item?;
        let row: ClientRecoveredTicketRow = decode_canonical_body(bytes.value())?;
        if row.account != account
            || row.peer != peer
            || key(account, 2, peer, row.received.as_bytes()) != stored.value()
            || row.received.decode()?.peer != peer
        {
            return Err(MailboxError::Integrity("recovered ticket identity"));
        }
        if let Some(other) = rows.next() {
            other?;
            return Err(MailboxError::PendingAuthority);
        }
        Ok(Some(row.received.decode()?))
    }

    /// Reads retained evidence only; callers must not turn an opaque/retired row into contact permission.
    pub fn recovered_evidence(
        &self,
        account: AccountId,
        after: Option<[u8; 65]>,
        limit: usize,
    ) -> MailboxResult<RecoveredEvidencePage> {
        if !(1..=64).contains(&limit) {
            return Err(MailboxError::InvalidInput("recovered evidence page bound"));
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let prefix = [b"recovered/".as_slice(), account.as_bytes()].concat();
        let start = after
            .as_ref()
            .map_or_else(|| prefix.clone(), |v| [prefix.as_slice(), v].concat());
        let end = [prefix.as_slice(), &[255; 66]].concat();
        let mut entries = Vec::new();
        let mut size = 0_usize;
        let mut cursor = None;
        let mut more = false;
        for item in table.range(start.as_slice()..end.as_slice())? {
            let (stored, value) = item?;
            if after.is_some() && stored.value() == start {
                continue;
            }
            if entries.len() == limit || size.saturating_add(value.value().len()) > 1024 * 1024 {
                more = true;
                break;
            }
            let suffix: [u8; 65] = stored
                .value()
                .get(prefix.len()..)
                .ok_or(MailboxError::Integrity("recovery evidence key"))?
                .try_into()
                .map_err(|_| MailboxError::Integrity("recovery evidence key"))?;
            let kind = *suffix
                .first()
                .ok_or(MailboxError::Integrity("recovery evidence kind"))?;
            let (entry, expected) = match kind {
                0 => {
                    let row = decode_canonical_body::<ClientRecoveryContactRow>(value.value())?;
                    let k = key(row.account, kind, row.peer, row.summary.as_bytes());
                    (RecoveredEvidence::Contact(row), k)
                }
                1 => {
                    let row = decode_canonical_body::<ClientRecoveryRetiredRow>(value.value())?;
                    let k = key(row.account, kind, row.peer, row.decision.as_bytes());
                    (RecoveredEvidence::Retired(row), k)
                }
                2 => {
                    let row = decode_canonical_body::<ClientRecoveredTicketRow>(value.value())?;
                    let k = key(row.account, kind, row.peer, row.received.as_bytes());
                    (RecoveredEvidence::Ticket(row), k)
                }
                _ => return Err(MailboxError::PendingAuthority),
            };
            if expected.as_slice() != stored.value() {
                return Err(MailboxError::Integrity("recovery evidence identity"));
            }
            size += value.value().len();
            cursor = Some(suffix);
            entries.push(entry);
        }
        Ok(RecoveredEvidencePage {
            entries,
            after: if more { cursor } else { None },
        })
    }
}
