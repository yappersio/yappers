//! Exact account mailbox state and its bounded DeviceSync page carrier.

use std::collections::BTreeSet;

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalShapeError,
    ids::AccountId,
};

use super::authority::AuthorityLocator;
use super::grants::StoreGrantState;
use super::mailbox_body;
use super::provisioning::RootSlotRoster;
use super::request::RequestBootstrap;
use super::ticket::ContactTicket;
use super::ticket::DeviceCertificate;
use crate::codec::CanonicalBytes;

/// Bounded owned namespaces, including closed credentials needed for a device's final read.
///
/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
pub const MAX_OWNED_STORES: usize = 64;
/// Received contact tickets one synchronized state carries: one per relationship peer, so
/// mailbox sync never fails for a large circle (decision 2026-11-22).
///
/// bound: live -- live received tickets; revoked rows are skipped before counting (R7).
pub const MAX_RECEIVED_TICKETS: usize = crate::limits::MAX_RELATIONSHIP_PEERS;

crate::codec::extensions! {
    /// Separates authority-access ordering from the KDF generation when a store is added.
    pub struct AuthorityKeyGeneration {
        /// Explicit preserved/rotated generation. Absent uses the authority content epoch.
        1 => key_epoch: u32,
        /// Original creation selection, only used to finish initially unavailable default providers.
        60 => initial_selection: [u8;32],
    }
}
impl AuthorityKeyGeneration {
    /// Resolves the key generation independently of a later additive content version.
    pub fn key_epoch(&self, authority_epoch: u32) -> u32 {
        self.key_epoch.unwrap_or(authority_epoch)
    }
}

mailbox_body! {
    /// Retained mailbox secret needed until its last frozen copy deadline.
    RetainedSecret, max = 111, ext = 64, {
        /// Previous mailbox root secret; never logged or exposed as Debug.
        mrs: [u8; 32],
        /// Encryption epoch associated with the retained secret.
        epoch: u32,
        /// Greatest original deadline of a copy still requiring this secret.
        last_not_after: u64,
    }
}

mailbox_body! {
    /// Authenticated peer ticket and its current authority access.
    ReceivedTicket, max = 2551, ext = 512, ext_type=super::request::TicketExchangeExtensions, {
        /// Account that issued the ticket.
        peer: AccountId,
        /// Exact complete signed contact ticket.
        ticket: CanonicalBytes<ContactTicket, 584>,
        /// Authority locator needed for validated outbound setup.
        authority: CanonicalBytes<AuthorityLocator, 1419>,
    }
}

mailbox_body! {
    /// Complete mailbox state transferred after bootstrap by DeviceSync kind 5.
    MailboxSyncState, max = 64*1024*1024, ext = 256, ext_type=AuthorityKeyGeneration, {
        /// Owning account authenticated by the DeviceSync session.
        account: AccountId,
        /// Publication revision; it does not override individual contact policy.
        publisher_revision: u64,
        /// Current mailbox root secret, with no root signing seed.
        mrs: [u8; 32],
        /// Current outer encryption epoch.
        epoch: u32,
        /// Monotonic authority-access content version.
        authority_epoch: u32,
        /// Explicit request-key derivation epoch.
        request_epoch: u32,
        /// Prior secrets retained through their dependent copy deadlines.
        retained: BoundedVec<CanonicalBytes<RetainedSecret, 111>, 4096>,
        /// Latest complete root-signed roster for each configured store.
        rosters: BoundedVec<CanonicalBytes<RootSlotRoster, 11368>, MAX_OWNED_STORES>,
        /// One preferred validated certificate per device, at most 32 devices.
        certificates: BoundedVec<CanonicalBytes<DeviceCertificate, 262>, 32>,
        /// Exact grant ledgers including retired decisions for each store.
        grants: BoundedVec<CanonicalBytes<StoreGrantState, { super::grants::STORE_GRANT_STATE_MAX_BYTES }>, MAX_OWNED_STORES>,
        /// Exact authenticated received contact tickets.
        received: BoundedVec<CanonicalBytes<ReceivedTicket, 2551>, MAX_RECEIVED_TICKETS>,
        /// Owning account's authority publication locator.
        own_authority: CanonicalBytes<AuthorityLocator, 1419>,
        /// Root-signed current request bootstrap.
        root_bootstrap: CanonicalBytes<RequestBootstrap, 456>,
    }; validate = validate_state
}

mailbox_body! {
    /// Bounded chunk of a complete state verified before atomic installation.
    MailboxStatePage, max = 240156, ext = 64, {
        /// Stable identity of the exact state being transferred.
        state_id: [u8; 32],
        /// Publication revision of the assembled state.
        publisher_revision: u64,
        /// Zero-based position within the declared page count.
        index: u32,
        /// Total number of pages in this transfer.
        count: u32,
        /// Exact complete state byte length, capped at 64 MiB.
        total_bytes: u32,
        /// Digest of the complete canonical state bytes.
        digest: [u8; 32],
        /// Up to 240,000 canonical state bytes for this page.
        payload: BoundedBytes<240000>,
    }; validate = validate_page
}

fn validate_state(state: &MailboxSyncState) -> Result<(), CanonicalShapeError> {
    let mut devices = BTreeSet::new();
    for bytes in state.certificates.as_slice() {
        let certificate = bytes.decode().map_err(super::validation::child_error)?;
        if !devices.insert(certificate.device_id) {
            return Err(CanonicalShapeError::new(
                "one preferred certificate per device required",
            ));
        }
    }
    let mut roster_stores = BTreeSet::new();
    for bytes in state.rosters.as_slice() {
        if !roster_stores.insert(
            bytes
                .decode()
                .map_err(super::validation::child_error)?
                .store_id,
        ) {
            return Err(CanonicalShapeError::new("duplicate roster store"));
        }
    }
    let mut grant_stores = BTreeSet::new();
    for bytes in state.grants.as_slice() {
        if !grant_stores.insert(
            bytes
                .decode()
                .map_err(super::validation::child_error)?
                .store_id,
        ) {
            return Err(CanonicalShapeError::new("duplicate grant store"));
        }
    }
    let mut peers = BTreeSet::new();
    for bytes in state.received.as_slice() {
        if !peers.insert(bytes.decode().map_err(super::validation::child_error)?.peer) {
            return Err(CanonicalShapeError::new("duplicate received peer"));
        }
    }
    let mut epochs = BTreeSet::new();
    for bytes in state.retained.as_slice() {
        if !epochs.insert(
            bytes
                .decode()
                .map_err(super::validation::child_error)?
                .epoch,
        ) {
            return Err(CanonicalShapeError::new("duplicate retained epoch"));
        }
    }
    Ok(())
}

fn validate_page(page: &MailboxStatePage) -> Result<(), CanonicalShapeError> {
    if page.count == 0
        || page.index >= page.count
        || page.total_bytes > 64 * 1024 * 1024
        || page.payload.is_empty()
        || page.payload.len() > page.total_bytes as usize
        || page.count > page.total_bytes
    {
        return Err(CanonicalShapeError::new(
            "invalid mailbox state page bounds",
        ));
    }
    Ok(())
}
