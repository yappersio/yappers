//! One contact operation consumes durable immutable inputs and records uncertainty
//! before network I/O. Results name exact copy IDs across epoch/cancellation races.
//! The existing caller owns contact consent, live hedging and publication readiness.
use super::{SendOpportunity, SendWork, next_work, transport::ContactSendTransport};
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        copy::{Copy, InnerKind},
        ids::{CopyId, StoreId},
        replies::{PutReply, PutState, StatusReply, StatusState},
        ticket::StoreTicket,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_net::protocols::mailbox::ClientError;
use hub_store::mailbox::{
    MailboxError, MailboxResult,
    send_intent::{SendEvidence, SendKey, reduce_evidence},
};
pub(crate) mod backoff;
mod completion;
mod own;
pub use own::PreparedOwnAttempt;
mod runtime;
pub use runtime::{ContactAttemptError, ContactAttemptReport, ContactAttemptRuntime};
#[cfg(test)]
pub(crate) mod tests;

/// Exact contact writer seam; it cannot substitute another grant or epoch.
pub trait ContactTransport: Sync {
    /// Original complete capability bound to the authenticated service session.
    fn ticket(&self) -> &StoreTicket;
    /// Sends exact persisted deterministic bytes, with a fresh possession proof.
    fn put(
        &self,
        id: [u8; 16],
        copy: CanonicalBytes<Copy, 278762>,
    ) -> impl Future<Output = Result<PutReply, ClientError>> + Send;
    /// Queries this exact identity without creating new storage or renewing expiry.
    fn status(
        &self,
        id: [u8; 16],
        copy: CopyId,
    ) -> impl Future<Output = Result<StatusReply, ClientError>> + Send;
}
impl ContactTransport for ContactSendTransport {
    fn ticket(&self) -> &StoreTicket {
        self.ticket()
    }
    async fn put(
        &self,
        id: [u8; 16],
        copy: CanonicalBytes<Copy, 278762>,
    ) -> Result<PutReply, ClientError> {
        self.put(id, copy).await
    }
    async fn status(&self, id: [u8; 16], copy: CopyId) -> Result<StatusReply, ClientError> {
        self.status(id, &[copy]).await
    }
}

/// One committed attempt; no public constructor can supply an unrecorded copy.
pub struct PreparedContactAttempt {
    key: SendKey,
    store: StoreId,
    copy: CopyId,
    ticket: StoreTicket,
    body: Option<CanonicalBytes<Copy, 278762>>,
    generation: u64,
    database_generation: u64,
}
impl PreparedContactAttempt {
    /// Loads the exact current/prior capability and records a lost-result obligation
    /// before any dial/PUT. Run in the caller's bounded blocking lane. The caller
    /// supplies its verified publication readiness and existing live attempt timing.
    pub fn prepare(
        store: &hub_store::Store,
        device: &DeviceKeyBundle,
        key: SendKey,
        work: SendWork,
        opportunity: SendOpportunity,
        retry_at_ms: u64,
    ) -> MailboxResult<Self> {
        Self::prepare_scoped(store, device, key, work, opportunity, retry_at_ms, false)
    }

    fn prepare_scoped(
        store: &hub_store::Store,
        device: &DeviceKeyBundle,
        key: SendKey,
        work: SendWork,
        opportunity: SendOpportunity,
        retry_at_ms: u64,
        own: bool,
    ) -> MailboxResult<Self> {
        if (key.kind == InnerKind::OWN_HISTORY) != own {
            return Err(MailboxError::InvalidInput("send actor scope"));
        }
        store.mailbox().check_current_device(key.account, device)?;
        if key.kind == InnerKind::RECEIPT
            && !store.mailbox().receipt_emission_enabled(key.account)?
        {
            return Err(MailboxError::StateChanged);
        }
        let intent = store
            .mailbox()
            .load_send(key)?
            .ok_or(MailboxError::NotFound)?;
        if !next_work(&intent.row, opportunity)?.contains(&work) {
            return Err(MailboxError::StateChanged);
        }
        let (service, prior) = match work {
            SendWork::Put(service) | SendWork::Status(service) => (service, None),
            SendWork::StatusVariant { store, copy_id } => (store, Some(copy_id)),
            _ => {
                return Err(MailboxError::InvalidInput(
                    "contact attempt requires Put or Status",
                ));
            }
        };
        let destination = intent
            .row
            .destinations
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|v| v.ticket.decode().is_ok_and(|t| t.store_id == service))
            .ok_or(MailboxError::NotFound)?;
        let (ticket, header) = if let Some(copy) = prior {
            let previous = destination
                .prior
                .as_slice()
                .iter()
                .map(|v| v.decode())
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .find(|v| v.header.decode().is_ok_and(|h| h.copy_id == copy))
                .ok_or(MailboxError::StateChanged)?;
            (destination.ticket, previous.header)
        } else {
            (
                destination.ticket,
                destination.header.ok_or(MailboxError::PendingAuthority)?,
            )
        };
        let ticket = ticket.decode()?;
        if ticket.grant_id.is_zero() != own {
            return Err(MailboxError::InvalidInput("send grant scope"));
        }
        let copy = header.decode()?.copy_id;
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_delivery_copy(key.logical_id, service, copy);
        let body = if matches!(work, SendWork::Put(_)) {
            Some(CanonicalBytes::from_value(
                &store.mailbox().sealed_send_copy(key, service)?,
            )?)
        } else {
            None
        };
        let evidence = SendEvidence::Uncertain {
            store: service,
            retry_at_ms,
        };
        let next = if prior.is_some() {
            hub_store::mailbox::send_intent::reduce_variant_evidence(
                &intent.row,
                service,
                copy,
                hub_store::mailbox::send_intent::VariantEvidence::Uncertain { retry_at_ms },
            )?
        } else {
            reduce_evidence(&intent.row, evidence)?
        };
        let current = store
            .mailbox()
            .transition_send(key, intent.row.generation, &next)?;
        Ok(Self {
            key,
            store: service,
            copy,
            ticket,
            body,
            generation: current.generation,
            database_generation: store.database_generation(),
        })
    }
    /// Frozen writer capability used to select a configured service connection.
    pub fn ticket(&self) -> &StoreTicket {
        &self.ticket
    }
    /// Exact current or retained previous copy; never a store-wide completion key.
    pub const fn copy_id(&self) -> CopyId {
        self.copy
    }
    /// Last local fence immediately before network I/O. Cancellation, receipt,
    /// epoch replacement, identity loss or database replacement refuses the attempt.
    pub fn recheck(&self, store: &hub_store::Store, device: &DeviceKeyBundle) -> MailboxResult<()> {
        store
            .mailbox()
            .check_current_device(self.key.account, device)?;
        if self.key.kind == InnerKind::RECEIPT
            && !store.mailbox().receipt_emission_enabled(self.key.account)?
        {
            return Err(MailboxError::StateChanged);
        }
        if store.database_generation() != self.database_generation
            || store
                .mailbox()
                .load_send(self.key)?
                .ok_or(MailboxError::NotFound)?
                .row
                .generation
                != self.generation
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(())
    }
    /// Performs one operation on the caller's already pinned connection. No dial,
    /// retry, root control or clock change occurs here. The caller retains its
    /// original deadline around this future and commits the result in its worker lane.
    pub async fn transmit(
        &self,
        transport: &impl ContactTransport,
        id: [u8; 16],
    ) -> Result<ContactObservation, ClientError> {
        if id == [0; 16] {
            return Err(ClientError::RequestIdentity);
        }
        if encode_canonical_body(transport.ticket())? != encode_canonical_body(&self.ticket)? {
            return Err(ClientError::Authentication);
        }
        if let Some(copy) = &self.body {
            let reply = transport.put(id, copy.clone()).await?;
            if reply.state != PutState::COMMITTED {
                return Err(ClientError::Unsupported);
            }
            Ok(ContactObservation::Committed)
        } else {
            let reply = transport.status(id, self.copy).await?;
            match reply.states.as_slice() {
                [StatusState::COMMITTED] => Ok(ContactObservation::Committed),
                [StatusState::GONE] => Ok(ContactObservation::Gone),
                _ => Err(ClientError::UnexpectedReply),
            }
        }
    }
}
/// Understood transport observation; application receipt evidence is separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactObservation {
    /// Store retains the exact body or its original tombstone.
    Committed,
    /// Status confirms neither body nor tombstone remains for this exact identity.
    Gone,
}
