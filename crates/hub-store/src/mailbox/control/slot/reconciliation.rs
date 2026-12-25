//! Auth reconciliation keeps exact roster/control floors and grant-set commitments.
//! The complete local digest is prepared only in foreground work. Observation
//! rechecks its source revision through point reads, including after restart.

#![deny(warnings)]

use super::*;
use hub_core::mailbox::{
    replies::{AuthReply, AuthState},
    storage_types::client_control::ClientStoreControlRow,
};

mod digest;
#[cfg(test)]
mod forward_tests;
#[cfg(test)]
mod tests;

/// Foreground commitment to the exact local grant ledger at one source revision.
/// It conveys no remote custody and exposes no grant seeds or contact identities.
pub struct OwnGrantSnapshot {
    account: AccountId,
    store: StoreId,
    generation: u64,
    revision: u64,
    digest: [u8; 32],
}
impl OwnGrantSnapshot {
    /// Exact current grant-set commitment, including revoked and opaque decisions.
    pub const fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

/// Owner work required by authenticated store hints; none proves message delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerReconciliation {
    /// Exact roster, plan, digest and ready state match this local source.
    Ready,
    /// Store has an older roster and can receive the exact current signed roster.
    ReplayRoster,
    /// Complete exact grant decisions must be republished; no defaults are reconstructed.
    ReplayGrants,
    /// The store reports a higher/conflicting control floor; obtain current own authority.
    RefreshControl,
    /// Roster, plan and control floor match exactly, every decision of this ledger was sent, and
    /// the store's grant set still differs: it holds a grant decision only a sibling knows.
    /// [`PreparedSlot::observe_auth`] never answers this; only a finished replay can tell.
    GrantsDiffer,
    /// The store explicitly reports rebuilding; replay current owner control first.
    Rebuilding,
}

impl PreparedSlot {
    /// Reads one exact replay page only while the foreground snapshot remains current.
    pub fn grant_page(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        snapshot: &OwnGrantSnapshot,
        after: Option<&[u8]>,
    ) -> MailboxResult<crate::mailbox::control::OwnGrantPage> {
        self.check_grant_snapshot(store, device, snapshot)?;
        let page = store
            .mailbox()
            .own_grant_page(self.account, self.store, after, 64)?;
        self.check_grant_snapshot(store, device, snapshot)?;
        Ok(page)
    }

    fn check_grant_snapshot(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        snapshot: &OwnGrantSnapshot,
    ) -> MailboxResult<()> {
        self.recheck(store, device)?;
        let read = store.database().begin_read()?;
        if snapshot.account != self.account
            || snapshot.store != self.store
            || snapshot.generation != self.database_generation
            || digest::revision_in_read(&read, self.account)? != snapshot.revision
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(())
    }

    /// Computes a foreground grant commitment from one immutable bounded read.
    /// Never call this full-ledger scan inside a phone download opportunity.
    pub fn own_grant_snapshot(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
    ) -> MailboxResult<OwnGrantSnapshot> {
        self.recheck(store, device)?;
        let read = store.database().begin_read()?;
        let revision = digest::revision_in_read(&read, self.account)?;
        let digest = digest::calculate(&read, self.account, self.store, self.allocation)?;
        self.recheck(store, device)?;
        Ok(OwnGrantSnapshot {
            account: self.account,
            store: self.store,
            generation: self.database_generation,
            revision,
            digest,
        })
    }

    /// Records hints from Auth on this exact prepared slot's authenticated session.
    /// The transport owner supplies that binding; this method checks local sources
    /// again in the writer. A stale digest snapshot cannot mark a store ready.
    /// Finalized accounts read only fixed-size source/identity rows, never the grant
    /// ledger. Explicit foreground pairing also rechecks its bounded journal/bootstrap.
    pub fn observe_auth(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        snapshot: &OwnGrantSnapshot,
        reply: &AuthReply,
    ) -> MailboxResult<OwnerReconciliation> {
        let reply: AuthReply = decode_canonical_body(&encode_canonical_body(reply)?)?;
        if snapshot.account != self.account
            || snapshot.store != self.store
            || snapshot.generation != self.database_generation
            || reply.incarnation == [0; 16]
        {
            return Err(MailboxError::InvalidInput("Auth reconciliation binding"));
        }
        self.recheck(store, device)?;
        let local = if self.local_identity.is_ready() {
            Some(
                store
                    .mailbox()
                    .local_receive_witness(self.account, device)?,
            )
        } else {
            None
        };
        let _guard = store
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        let database = store.database();
        let tx = crate::durable_write(&database)?;
        // The writer is held before this immutable read, so its source cannot
        // change between validation and the following point-row update.
        self.recheck_sources(store, device)?;
        if let Some(local) = local {
            local.check(store, database.generation(), &tx)?;
        }
        if digest::revision_in_write(&tx, self.account)? != snapshot.revision {
            return Err(MailboxError::StateChanged);
        }
        let key = store_key(self.account, self.store);
        let mut row = tx
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(key.as_slice())?
            .map(|bytes| decode_canonical_body::<ClientStoreControlRow>(bytes.value()))
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = self.roster.decode()?;
        let action = if reply.control_revision < row.control_revision
            || reply.control_revision > roster.revision
            || reply.control_revision == roster.revision
                && (reply.roster_hash != self.roster_hash || reply.plan != roster.plan)
        {
            OwnerReconciliation::RefreshControl
        } else if reply.control_revision < roster.revision {
            OwnerReconciliation::ReplayRoster
        } else if reply.state == AuthState::REBUILDING {
            OwnerReconciliation::Rebuilding
        } else if reply.grant_digest != snapshot.digest {
            OwnerReconciliation::ReplayGrants
        } else {
            OwnerReconciliation::Ready
        };
        row.incarnation = reply.incarnation;
        row.control_revision = row.control_revision.max(reply.control_revision);
        row.grant_digest = reply.grant_digest;
        row.ready = action == OwnerReconciliation::Ready;
        persistence::put(
            &tx,
            schema::MAILBOX_STORE_CONTROL,
            &key,
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(action)
    }
}
