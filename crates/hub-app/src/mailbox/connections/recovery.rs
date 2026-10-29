//! Recovery-reader setup uses configured pins and the existing endpoint only.
//! It never signs up, enrolls a slot, changes a plan or grants membership (I21).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::mailbox::{
    acquisition::{AcquisitionError, PinnedRecordSource, RecordSource},
    fetch::{FetchError, FetchOpportunity, RecordOpportunity},
};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    ids::AccountId,
    mailbox::{
        ids::StoreId,
        ops::{FrameKind, MailboxFrame},
        records::RecordKind,
        requests::RecordGet,
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::{EntropySource, mailbox::MailboxRootSecrets};
use hub_net::{
    AttemptRelayTrust, IrohEndpoint, IrohEndpointAddr,
    mailbox_catalog::ConfiguredMailbox,
    mailbox_probe::verify_probe_description,
    protocols::mailbox::{ClientError, MailboxClient, ReceivedFrames},
};
use tokio::time::{Instant, timeout_at};

/// The caller's unlocked per-store recovery material and explicit service choice.
pub(crate) struct RecoveryConnect<'a> {
    /// Account whose original single-flight recovery opportunity is already held.
    pub(crate) account: AccountId,
    /// Existing privacy-aware account endpoint; no listener is created here.
    pub(crate) endpoint: &'a IrohEndpoint,
    /// Installed configuration; returned introduction hints add no trust.
    pub(crate) configured: &'a ConfiguredMailbox,
    /// Derived inside the root vault for exactly this configured StoreId.
    pub(crate) root: &'a MailboxRootSecrets,
    /// Corrected time at the start of this bounded setup, in Unix milliseconds.
    pub(crate) now_ms: u64,
}

/// Scoped setup failure retains every durably staged encrypted record page.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RecoveryConnectError {
    /// Original account opportunity, transport, pin or response budget failed.
    #[error(transparent)]
    Fetch(#[from] FetchError),
    /// A verified reader/introduced source did not satisfy exact source binding.
    #[error(transparent)]
    Source(#[from] AcquisitionError),
}

/// Recovery-only authenticated page source retaining its exact role pool and relay trust.
pub(crate) struct RecoverySource {
    source: PinnedRecordSource,
    _client: MailboxClient,
    _relay_trust: AttemptRelayTrust,
    opportunity: RecordOpportunity,
}

impl RecoverySource {
    /// Original account admission retained through each acquisition blocking job.
    pub(crate) fn opportunity(&self) -> &RecordOpportunity {
        &self.opportunity
    }
}

/// Performs no-signup Describe and exporter-bound Recovery Auth under one deadline.
/// `client` must be the account's recovery-role pool, separate from its slot pool:
/// the protocol deliberately forbids changing a cached TLS reader's identity.
pub(crate) async fn connect(
    mut opportunity: FetchOpportunity,
    client: &MailboxClient,
    input: RecoveryConnect<'_>,
    entropy: &mut impl EntropySource,
) -> Result<RecoverySource, RecoveryConnectError> {
    if opportunity.account() != input.account {
        return Err(FetchError::Identity.into());
    }
    let began = Instant::now();
    let mut last = None;
    for (index, candidate) in input.configured.endpoints().iter().enumerate() {
        let now = Instant::now();
        let remaining = u32::try_from(input.configured.endpoints().len().saturating_sub(index))
            .map_err(|_| FetchError::Identity)?;
        let allowance = opportunity
            .deadline()
            .saturating_duration_since(now)
            .checked_div(remaining)
            .filter(|time| !time.is_zero())
            .ok_or(FetchError::Deadline)?;
        let until = (now + allowance).min(opportunity.deadline());
        let mut destination = IrohEndpointAddr::new(*candidate);
        for relay in input.configured.trusted_relays() {
            destination = destination.with_relay_url(relay.clone());
        }
        let trust = hub_net::trust_relays_for_attempt(
            input.endpoint.id(),
            *candidate,
            input.configured.trusted_relays().iter().cloned(),
        );
        let result = timeout_at(until, async {
            let session = client
                .connect(input.endpoint, destination)
                .await
                .map_err(FetchError::from)?;
            let mut id = [0; 16];
            entropy.fill(&mut id).map_err(FetchError::from)?;
            let reply = opportunity.describe(&session, id).await?;
            let current = input
                .now_ms
                .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            let route = verify_probe_description(
                input.configured.pin(),
                *session.binding().remote_endpoint(),
                &reply,
                current,
            )
            .map_err(FetchError::from)?;
            entropy.fill(&mut id).map_err(FetchError::from)?;
            let auth = input
                .root
                .recovery_auth(session.binding().exporter(), id)
                .map_err(ClientError::from)
                .map_err(FetchError::from)?;
            let reader = opportunity.authenticate(&session, id, &auth).await?;
            let source = PinnedRecordSource::owner(
                reader,
                route.introduction().clone(),
                route.pin().service_key(),
                input
                    .now_ms
                    .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX)),
            )?;
            Ok::<_, RecoveryConnectError>(source)
        })
        .await;
        match result {
            Ok(Ok(source)) => {
                return Ok(RecoverySource {
                    source,
                    _client: client.clone(),
                    _relay_trust: trust,
                    opportunity: opportunity.into_records(),
                });
            }
            Ok(Err(
                error @ RecoveryConnectError::Fetch(
                    FetchError::Entropy(_) | FetchError::Budget | FetchError::Deadline,
                ),
            )) => return Err(error),
            Ok(Err(error)) => last = Some(error),
            Err(_) => last = Some(RecoveryConnectError::Fetch(FetchError::Deadline)),
        }
    }
    Err(last.unwrap_or(RecoveryConnectError::Fetch(FetchError::Identity)))
}

impl RecordSource for RecoverySource {
    type Reply = ReceivedFrames;
    fn store(&self) -> StoreId {
        self.source.store()
    }
    fn service_key(&self) -> Ed25519PublicKey {
        self.source.service_key()
    }
    async fn fetch(
        &self,
        id: [u8; 16],
        kind: RecordKind,
        record_id: Option<[u8; 32]>,
        page_index: u32,
        wire_bytes: usize,
    ) -> Result<Self::Reply, ClientError> {
        let request = RecordGet {
            kind,
            record_id,
            page_index,
            read_proof: None,
            ext: Default::default(),
        };
        let frame = MailboxFrame {
            kind: FrameKind::RECORD_GET,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(&request)?)
                .map_err(|_| ClientError::Capacity)?,
            ext: Default::default(),
        };
        let allowance = self
            .opportunity
            .reserve(&frame, wire_bytes)
            .map_err(source_error)?;
        let reply = timeout_at(
            self.opportunity.deadline(),
            self.source
                .fetch(id, kind, record_id, page_index, allowance),
        )
        .await
        .map_err(|_| ClientError::Timeout)??;
        self.opportunity
            .complete(allowance, reply.received_bytes())
            .map_err(source_error)?;
        Ok(reply)
    }
}

fn source_error(error: FetchError) -> ClientError {
    match error {
        FetchError::Canonical(error) => ClientError::Canonical(error),
        FetchError::Deadline => ClientError::Timeout,
        FetchError::Protocol => ClientError::UnexpectedReply,
        _ => ClientError::Capacity,
    }
}
