//! Closed current ticket state and exact capability CAS; no anonymous downgrade.

use super::{MailboxError, MailboxRepository, MailboxResult, control, schema};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        authority::AuthorityLocator,
        ids::StoreId,
        request::TicketExchange,
        storage_types::{
            client_control::ClientAuthorityRow,
            client_ticket::{ClientTicketRow, ClientTicketStatus},
        },
        ticket::{DeviceCertificate, StoreTicket},
    },
    wire::Ed25519PublicKey,
};
use hub_viewbase::ValidatedMailboxAuthority;
use redb::{ReadableDatabase, ReadableTable};

mod prepare;
#[cfg(test)]
mod tests;
pub(in crate::mailbox) use prepare::apply_ticket_in_write;
pub use prepare::{PreparedRequestAcceptance, PreparedTicket, RequestAcceptance};
pub(crate) use prepare::{apply_request_acceptance_in_write, check_request_acceptance_in_write};

/// Verified current capability; construction checks its exact issuer against cached current authority.
pub struct TicketState {
    pub(super) row: ClientTicketRow,
    pub(super) fingerprint: [u8; 32],
}
impl TicketState {
    /// Revalidates the persisted root service binding after reload, before using peer-scoped routes.
    pub fn mailbox_access(
        &self,
    ) -> MailboxResult<Option<hub_crypto::mailbox::VerifiedPeerMailboxAccess>> {
        self.row
            .ext
            .bootstrap
            .as_ref()
            .map(|bootstrap| {
                hub_crypto::mailbox::verify_peer_mailbox_access(
                    self.row.peer,
                    &bootstrap.decode()?,
                    &self.row.authority.decode()?,
                )
                .map_err(Into::into)
            })
            .transpose()
    }
    /// Exact state/control commitment checked at the writer boundary.
    pub const fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    /// Ordered primary/secondary store capabilities, retaining each complete child.
    pub fn stores(&self) -> MailboxResult<Vec<StoreTicket>> {
        Ok(self
            .row
            .ticket
            .decode()?
            .stores
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<_, _>>()?)
    }
    /// Latest validated authority access; this is not a pinned membership proof.
    pub fn authority(&self) -> &CanonicalBytes<AuthorityLocator, 1419> {
        &self.row.authority
    }
    /// Carried issuer certificate; recovered tickets may instead have verified complete current governance.
    pub fn certificate(&self) -> Option<&CanonicalBytes<DeviceCertificate, 262>> {
        self.row.certificate.as_ref()
    }
    /// Account that issued the capability.
    pub const fn peer(&self) -> AccountId {
        self.row.peer
    }
    /// Exact signed capability for canonical forwarding.
    pub fn ticket(&self) -> &CanonicalBytes<hub_core::mailbox::ticket::ContactTicket, 584> {
        &self.row.ticket
    }
}
impl MailboxRepository<'_> {
    /// Retires a local capability after the existing contact owner removes/blocks that peer.
    /// Remote signed refreshes cannot undo this explicit local decision.
    pub fn retire_ticket(&self, account: AccountId, peer: AccountId) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let key = key(account, peer);
        let Some(bytes) = tx
            .open_table(schema::MAILBOX_TICKETS)?
            .get(key.as_slice())?
            .map(|v| v.value().to_vec())
        else {
            return Ok(());
        };
        let mut row = decode_canonical_body::<ClientTicketRow>(&bytes)?;
        validate_identity(&row, account, peer)?;
        if row.state != ClientTicketStatus::REVOKED {
            control::revision::bump(&tx, account)?;
        }
        row.state = ClientTicketStatus::REVOKED;
        row.revision = row
            .revision
            .checked_add(1)
            .ok_or(MailboxError::Integrity("ticket revision"))?;
        control::persistence::put(
            &tx,
            schema::MAILBOX_TICKETS,
            &key,
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Point-reads a ticket and current authority header; no closure fetch/reduction occurs.
    pub fn load_ticket(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> MailboxResult<Option<TicketState>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let Some(bytes) = read
            .open_table(schema::MAILBOX_TICKETS)?
            .get(key(account, peer).as_slice())?
            .map(|v| v.value().to_vec())
        else {
            return Ok(None);
        };
        let row = decode_canonical_body::<ClientTicketRow>(&bytes)?;
        validate_identity(&row, account, peer)?;
        if row.state != ClientTicketStatus::CURRENT {
            return Ok(None);
        }
        let authority = read
            .open_table(schema::MAILBOX_AUTHORITIES)?
            .get(control::meta_key(account, peer).as_slice())?
            .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        finish_loaded_ticket(&bytes, row, authority, account, peer)
    }
}

/// Reads a currently valid ticket in the same writer that authors a decision.
/// The same issuer/signature checks as ordinary reads apply; retired state returns None.
pub(crate) fn load_ticket_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<Option<TicketState>> {
    let Some(bytes) = tx
        .open_table(schema::MAILBOX_TICKETS)?
        .get(key(account, peer).as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(None);
    };
    let row = decode_canonical_body::<ClientTicketRow>(&bytes)?;
    validate_identity(&row, account, peer)?;
    if row.state != ClientTicketStatus::CURRENT {
        return Ok(None);
    }
    let authority = tx
        .open_table(schema::MAILBOX_AUTHORITIES)?
        .get(control::meta_key(account, peer).as_slice())?
        .map(|value| decode_canonical_body::<ClientAuthorityRow>(value.value()))
        .transpose()?
        .ok_or(MailboxError::PendingAuthority)?;
    finish_loaded_ticket(&bytes, row, authority, account, peer)
}

fn finish_loaded_ticket(
    bytes: &[u8],
    row: ClientTicketRow,
    authority: ClientAuthorityRow,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<Option<TicketState>> {
    require_authority(&authority, account, peer)?;
    let manifest = authority
        .manifest
        .as_ref()
        .ok_or(MailboxError::PendingAuthority)?
        .decode()?;
    if let Some(certificate) = &row.certificate {
        let certificate = certificate.decode()?;
        let verified = hub_crypto::mailbox::verify_certificate(peer, &certificate)?;
        if !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == certificate.device_id
                    && entry.device_generation == certificate.device_generation
                    && entry.signing_public_key.as_bytes() == &certificate.signing_key
                    && entry.encryption_public_key.as_bytes() == &certificate.encryption_key
            })
        {
            return Ok(None);
        }
        hub_crypto::mailbox::verify_contact_ticket(&verified, account, &row.ticket.decode()?)?;
    }
    hub_crypto::mailbox::verify_ticket_for_current_manifest(
        peer,
        account,
        &row.ticket.decode()?,
        &manifest,
    )?;
    Ok(Some(TicketState {
        fingerprint: commitment(bytes, authority.fingerprint),
        row,
    }))
}

pub(crate) fn check_ticket_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    expected: [u8; 32],
) -> MailboxResult<()> {
    let bytes = tx
        .open_table(schema::MAILBOX_TICKETS)?
        .get(key(account, peer).as_slice())?
        .map(|v| v.value().to_vec())
        .ok_or(MailboxError::StateChanged)?;
    let row = decode_canonical_body::<ClientTicketRow>(&bytes)?;
    validate_identity(&row, account, peer)?;
    if row.state != ClientTicketStatus::CURRENT {
        return Err(MailboxError::StateChanged);
    }
    let authority = tx
        .open_table(schema::MAILBOX_AUTHORITIES)?
        .get(control::meta_key(account, peer).as_slice())?
        .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
        .transpose()?
        .ok_or(MailboxError::StateChanged)?;
    require_authority(&authority, account, peer)?;
    if commitment(&bytes, authority.fingerprint) != expected {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}
fn require_authority(
    row: &ClientAuthorityRow,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<()> {
    if row.account != account || row.peer != peer {
        return Err(MailboxError::Integrity("ticket authority identity"));
    }
    if row.read_only {
        return Err(MailboxError::PendingAuthority);
    }
    Ok(())
}
fn validate_identity(
    row: &ClientTicketRow,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<()> {
    if row.account != account || row.peer != peer || !row.authority.decode()?.is_latest() {
        return Err(MailboxError::Integrity("ticket identity or latest locator"));
    }
    Ok(())
}
fn key(account: AccountId, peer: AccountId) -> Vec<u8> {
    [account.as_bytes().as_slice(), peer.as_bytes()].concat()
}
fn commitment(bytes: &[u8], authority: [u8; 32]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("hub.mailbox.local-ticket-state.v1");
    hash.update(&authority);
    hash.update(bytes);
    *hash.finalize().as_bytes()
}
