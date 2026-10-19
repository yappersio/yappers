use super::{LastPushRegistration, PushAttemptError, PushUnsupported};
use crate::{
    DmCallDirection, DmCallPhase, DmCallView, HubApp, MailboxInbox,
    mailbox_poll_runtime::MailboxPollHandle,
};
use hub_core::{
    ids::{IrohEndpointId, MailboxRequestId},
    push::{
        MailboxPushRegisterIntent, MailboxPushRegisterIntentExt, PushRegistrationPlain,
        PushWakeClass,
    },
    wire::{MailboxOperation, MailboxOutcome, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy, push::seal_push_registration};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, MailboxClient, MailboxClientError,
    push::{PushGatewayDescriptor, YAPPERS_PUSH_GATEWAYS},
};
use std::{sync::Arc, time::Duration};

/// An owned, current account-network capture: callers release desktop locks before I/O.
#[derive(Clone)]
pub struct PushNetwork {
    pub(crate) app: Arc<HubApp>,
    pub(crate) endpoint: IrohEndpoint,
    pub(crate) device: Arc<DeviceKeyBundle>,
    pub(crate) account_id: hub_core::ids::AccountId,
    pub(crate) destination: IrohEndpointAddr,
    pub(crate) poll: Option<MailboxPollHandle>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PushWakeOutcome {
    pub fetched_items: u32,
    pub incoming_call: Option<DmCallView>,
    pub timed_out: bool,
}

pub(crate) fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl PushNetwork {
    pub fn mailbox_endpoint_id(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.destination.id.as_bytes())
    }

    pub async fn register(
        &self,
        tokens: Option<PushRegistrationPlain>,
        issued_at_ms: u64,
    ) -> Result<Option<LastPushRegistration>, PushAttemptError> {
        self.register_with_gateways(tokens, issued_at_ms, YAPPERS_PUSH_GATEWAYS)
            .await
    }

    /// Pin configuration is injectable without test switches or mailbox-supplied keys.
    pub async fn register_with_gateways(
        &self,
        tokens: Option<PushRegistrationPlain>,
        issued_at_ms: u64,
        gateways: &[PushGatewayDescriptor],
    ) -> Result<Option<LastPushRegistration>, PushAttemptError> {
        let mailbox = self.mailbox_endpoint_id();
        let (request, registered) = crate::run_store_work(|| {
            let (registration, registered) = match tokens {
                Some(mut plain) => {
                    let gateway = gateways
                        .first()
                        .ok_or(PushAttemptError::Unsupported(PushUnsupported::NoGateway))?;
                    let hash = postcard::to_allocvec(&(
                        plain.platform,
                        plain.environment,
                        &plain.token,
                        &plain.voip_token,
                    ))
                    .map_err(|_| PushAttemptError::Retry)?;
                    plain.created_at_ms = issued_at_ms;
                    let sealed =
                        seal_push_registration(gateway.public_key, mailbox, &plain, &mut OsEntropy)
                            .map_err(|_| PushAttemptError::Retry)?;
                    if sealed.gateway_key_id != gateway.key_id {
                        return Err(PushAttemptError::Unsupported(PushUnsupported::NoGateway));
                    }
                    (
                        Some(sealed),
                        Some(LastPushRegistration {
                            mailbox_endpoint_id: mailbox,
                            gateway_key_id: gateway.key_id,
                            token_hash: *blake3::hash(&hash).as_bytes(),
                            at_ms: 0,
                        }),
                    )
                }
                None => (None, None),
            };
            let authority = self
                .app
                .current_manifest_authority(self.account_id)
                .map_err(|_| PushAttemptError::Retry)?;
            let inbox = MailboxInbox::new_with_authority(
                Arc::clone(&self.app),
                Arc::clone(&self.device),
                authority,
            )
            .map_err(|_| PushAttemptError::Retry)?;
            inbox
                .validate_current(&self.endpoint)
                .map_err(|_| PushAttemptError::Retry)?;
            let mut id = [0; 16];
            OsEntropy
                .fill(&mut id)
                .map_err(|_| PushAttemptError::Retry)?;
            let intent = MailboxPushRegisterIntent {
                version: WireVersion::new(),
                registration,
                ext: MailboxPushRegisterIntentExt::default(),
            };
            let request = inbox
                .authorized_request(
                    MailboxOperation::PUSH_REGISTER,
                    MailboxRequestId::from_bytes(id),
                    issued_at_ms,
                    &intent,
                )
                .map_err(|_| PushAttemptError::Retry)?;
            Ok((request, registered))
        })?;
        let result = MailboxClient::new()
            .push_register(&self.endpoint, self.destination.clone(), &request)
            .await;
        match result {
            Ok(response) if response.outcome == MailboxOutcome::ACCEPTED => {
                Ok(registered.map(|mut r| {
                    r.at_ms = wall_ms();
                    r
                }))
            }
            Ok(response) if response.outcome == MailboxOutcome::RETRY_LATER => Err(
                PushAttemptError::Unsupported(PushUnsupported::MailboxNoPush),
            ),
            Ok(_) => Err(PushAttemptError::Retry),
            Err(
                MailboxClientError::Connect(_)
                | MailboxClientError::Timeout
                | MailboxClientError::Frame(
                    hub_net::FrameIoError::ReadTimeout | hub_net::FrameIoError::WriteTimeout,
                ),
            ) => Err(PushAttemptError::Retry),
            // A reachable old mailbox closes/refuses op 17's request. No ext/key negotiation exists.
            Err(_) => Err(PushAttemptError::Unsupported(
                PushUnsupported::MailboxNoPush,
            )),
        }
    }

    /// One request to the existing fetch/ingress owner; no second fetch loop.
    pub async fn handle_push_wake(
        &self,
        class: PushWakeClass,
        budget: Duration,
    ) -> PushWakeOutcome {
        let Some(poll) = &self.poll else {
            return PushWakeOutcome::default();
        };
        let (fetched_items, timed_out) = bounded_fetch(poll.poll_now(), budget).await;
        let incoming_call = (class == PushWakeClass::CALL)
            .then(|| self.app.dm_calls().current())
            .flatten()
            .filter(|call| {
                call.owner.account_id == self.account_id
                    && call.direction == DmCallDirection::Incoming
                    && call.phase == DmCallPhase::Ringing
            });
        PushWakeOutcome {
            fetched_items,
            incoming_call,
            timed_out,
        }
    }
}

pub(super) async fn bounded_fetch(
    fetch: impl std::future::Future<
        Output = Result<crate::MailboxPollReport, crate::MailboxPollRuntimeError>,
    >,
    budget: Duration,
) -> (u32, bool) {
    match tokio::time::timeout(budget, fetch).await {
        Ok(Ok(report)) => (u32::from(report.fetched), false),
        Ok(Err(_)) => (0, false),
        Err(_) => (0, true),
    }
}
