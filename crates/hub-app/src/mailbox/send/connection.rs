//! Contact send connections reuse the current pooled client and existing endpoint.
//! Only configured service pins/candidates grant trust; a carried ticket never
//! introduces an endpoint, relay, allocation, signup request or anonymous fallback.
use super::{attempt::ContactTransport, transport::ContactSendTransport};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        copy::Copy,
        ids::CopyId,
        replies::{PutReply, StatusReply},
        requests::Describe,
        ticket::StoreTicket,
    },
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    AttemptRelayTrust, IrohEndpoint, IrohEndpointAddr,
    mailbox_catalog::MailboxCatalog,
    mailbox_probe::{DescriptionError, verify_probe_description},
    protocols::mailbox::{ClientError, MailboxClient},
};
use tokio::time::{Instant, timeout_at};

/// Scoped connection setup failure; the frozen capability and deadline stay unchanged.
#[derive(Debug, thiserror::Error)]
pub enum ContactConnectError {
    /// This capability's store has no usable explicit installed configuration.
    #[error("contact mailbox service is not configured")]
    Unconfigured,
    /// The caller's original attempt allowance ended.
    #[error("contact mailbox connection deadline elapsed")]
    Deadline,
    /// Current protocol/session could not finish setup.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// Paired description signatures, current lifetime or actual endpoint differed.
    #[error(transparent)]
    Description(#[from] DescriptionError),
    /// A fresh request identity could not be obtained.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}
/// A pinned current writer whose configured relay authority lasts through its attempt.
pub struct ContactConnection {
    writer: ContactSendTransport,
    _relay_trust: AttemptRelayTrust,
}
impl ContactConnection {
    /// Dials only configured candidates and verifies a no-signup Describe before
    /// constructing the exact ticket writer. All candidates share the supplied
    /// original deadline, with a fair portion reserved for each remaining one.
    pub async fn connect(
        client: &MailboxClient,
        endpoint: &IrohEndpoint,
        catalog: &MailboxCatalog,
        ticket: StoreTicket,
        corrected_now_ms: u64,
        deadline: Instant,
    ) -> Result<Self, ContactConnectError> {
        let configured = catalog
            .route(ticket.store_id)
            .ok_or(ContactConnectError::Unconfigured)?;
        let began = Instant::now();
        let mut last = None;
        for (index, candidate) in configured.endpoints().iter().enumerate() {
            let now = Instant::now();
            let remaining = u32::try_from(configured.endpoints().len().saturating_sub(index))
                .map_err(|_| ContactConnectError::Unconfigured)?;
            let allowance = deadline
                .saturating_duration_since(now)
                .checked_div(remaining)
                .filter(|time| !time.is_zero())
                .ok_or(ContactConnectError::Deadline)?;
            let until = (now + allowance).min(deadline);
            let mut destination = IrohEndpointAddr::new(*candidate);
            for relay in configured.trusted_relays() {
                destination = destination.with_relay_url(relay.clone());
            }
            let trust = hub_net::trust_relays_for_attempt(
                endpoint.id(),
                *candidate,
                configured.trusted_relays().iter().cloned(),
            );
            let result = timeout_at(until, async {
                let session = client.connect(endpoint, destination).await?;
                let mut id = [0; 16];
                OsEntropy.fill(&mut id)?;
                let reply = session
                    .describe(
                        id,
                        &Describe {
                            signup: None,
                            ext: Default::default(),
                        },
                    )
                    .await?;
                let current = corrected_now_ms
                    .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
                let fresh = verify_probe_description(
                    configured.pin(),
                    *session.binding().remote_endpoint(),
                    &reply,
                    current,
                )?;
                let writer = ContactSendTransport::new(
                    session,
                    ticket.clone(),
                    fresh.introduction(),
                    configured.pin().service_key(),
                    current,
                )?;
                Ok::<_, ContactConnectError>(writer)
            })
            .await;
            match result {
                Ok(Ok(writer)) => {
                    return Ok(Self {
                        writer,
                        _relay_trust: trust,
                    });
                }
                Ok(Err(error @ ContactConnectError::Entropy(_))) => return Err(error),
                Ok(Err(error)) => last = Some(error),
                Err(_) => last = Some(ContactConnectError::Deadline),
            }
        }
        Err(last.unwrap_or(ContactConnectError::Unconfigured))
    }
}
impl ContactTransport for ContactConnection {
    fn ticket(&self) -> &StoreTicket {
        self.writer.ticket()
    }
    async fn put(
        &self,
        id: [u8; 16],
        copy: CanonicalBytes<Copy, 278762>,
    ) -> Result<PutReply, ClientError> {
        self.writer.put(id, copy).await
    }
    async fn status(&self, id: [u8; 16], copy: CopyId) -> Result<StatusReply, ClientError> {
        self.writer.status(id, &[copy]).await
    }
}
