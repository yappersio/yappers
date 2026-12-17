//! Current slot PushSet wraps the unchanged R5 provider envelope separately for
//! each selected store. Tokens never appear in logs, returned status or mailbox plaintext.
use super::{LastPushRegistration, PushAttemptError, PushUnsupported, transport::PushNetwork};
use crate::mailbox::{
    connections::AccountMailboxConnections,
    fetch::{FetchError, FetchOpportunity},
    resources::{AccountResources, store_turn_deadline},
};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    mailbox::{ids::StoreId, replies::PushState},
    push::PushRegistrationPlain,
};
use hub_crypto::{EntropySource, OsEntropy, push::seal_push_registration};
use hub_net::push::PushGatewayDescriptor;
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};

pub(super) async fn selected(
    network: &PushNetwork,
    resources: &Arc<AccountResources>,
    opportunity: &FetchOpportunity,
) -> Result<Vec<StoreId>, PushAttemptError> {
    let permit = timeout_at(
        opportunity.deadline(),
        Arc::clone(&resources.setup).acquire_owned(),
    )
    .await
    .map_err(|_| PushAttemptError::Retry)?
    .map_err(|_| PushAttemptError::Retry)?;
    let lease = opportunity.lease();
    let app = Arc::clone(&network.app);
    let account = network.account_id;
    let key = Arc::clone(&network.device);
    let endpoint = *network.endpoint.id().as_bytes();
    let load = tokio::task::spawn_blocking(move || {
        let (_permit, _lease) = (permit, lease);
        let identity = app
            .store()
            .local_identity()
            .map_err(|_| PushAttemptError::Retry)?
            .ok_or(PushAttemptError::Retry)?;
        if identity.account_id() != account || identity.iroh_endpoint_id().as_bytes() != &endpoint {
            return Err(PushAttemptError::Retry);
        }
        app.store()
            .mailbox()
            .check_current_device(account, &key)
            .map_err(|_| PushAttemptError::Retry)?;
        let image = app
            .store()
            .mailbox()
            .current_control_image(account)
            .map_err(|_| PushAttemptError::Retry)?
            .ok_or(PushAttemptError::Retry)?;
        image
            .row()
            .own_authority
            .decode()
            .map_err(|_| PushAttemptError::Retry)?
            .routes
            .as_slice()
            .iter()
            .map(|route| {
                route
                    .decode()
                    .and_then(|route| route.store.decode())
                    .map(|intro| intro.store_id)
                    .map_err(|_| PushAttemptError::Retry)
            })
            .collect()
    });
    timeout_at(opportunity.deadline(), load)
        .await
        .map_err(|_| PushAttemptError::Retry)?
        .map_err(|_| PushAttemptError::Retry)?
}

pub(super) fn outcome(result: Result<PushState, FetchError>) -> Result<(), PushAttemptError> {
    match result {
        Ok(PushState::ACCEPTED) => Ok(()),
        Ok(PushState::UNSUPPORTED) => Err(PushAttemptError::Unsupported(
            PushUnsupported::MailboxNoPush,
        )),
        _ => Err(PushAttemptError::Retry),
    }
}

pub(super) fn ensure_member_route(
    app: &crate::HubApp,
    account: hub_core::ids::AccountId,
    candidate: [u8; 8],
) -> Result<[u8; 8], PushAttemptError> {
    let route = app
        .store()
        .ensure_space_wake_route(account, candidate)
        .map_err(|_| PushAttemptError::Retry)?;
    // The waker consumes incoming messages on a different Notify. A member
    // waiting for its first route must retain this permit even between passes.
    app.sibling_wake.member_policy_changed.notify_one();
    Ok(route)
}

pub(super) async fn register(
    network: &PushNetwork,
    tokens: Option<PushRegistrationPlain>,
    decision_version: u64,
    gateways: &[PushGatewayDescriptor],
) -> Result<Option<LastPushRegistration>, PushAttemptError> {
    let issued_at_ms = super::transport::wall_ms();
    let resources = network
        .app
        .mailbox_resources
        .get(network.account_id)
        .map_err(|_| PushAttemptError::Retry)?;
    let mut opportunity = resources
        .fetch
        .begin_wait()
        .await
        .map_err(|_| PushAttemptError::Retry)?;
    let stores = selected(network, &resources, &opportunity).await?;
    if stores.is_empty() {
        return Err(PushAttemptError::Retry);
    }
    let catalog = network
        .app
        .mailbox_catalog()
        .map_err(|_| PushAttemptError::Retry)?;
    let connections = AccountMailboxConnections::with_account_resources(
        network.account_id,
        network.app.shared_store(),
        Arc::clone(&network.device),
        catalog,
        &resources,
        false,
    );
    let began = Instant::now();
    let mut accepted = 0;
    let mut unsupported = 0;
    let mut retry = false;
    let mut representative = None;
    for (index, service) in stores.iter().copied().enumerate() {
        let until = store_turn_deadline(opportunity.deadline(), stores.len().saturating_sub(index))
            .map_err(|_| PushAttemptError::Retry)?;
        let result = timeout_at(until, async {
            let now = issued_at_ms
                .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            let connection = connections
                .connect_configured_slot(
                    until,
                    &mut opportunity,
                    &network.endpoint,
                    service,
                    None,
                    now,
                    &mut OsEntropy,
                )
                .await
                .map_err(|_| PushAttemptError::Retry)?;
            let mailbox = connection.endpoint();
            let (registration, proof) = match &tokens {
                Some(tokens) => {
                    let gateway = gateways
                        .first()
                        .ok_or(PushAttemptError::Unsupported(PushUnsupported::NoGateway))?;
                    let mut plain = tokens.clone();
                    plain.created_at_ms = issued_at_ms;
                    let mut candidate = [0; 8];
                    OsEntropy
                        .fill(&mut candidate)
                        .map_err(|_| PushAttemptError::Retry)?;
                    let route = ensure_member_route(&network.app, network.account_id, candidate)?;
                    // Keep the host's route key when it supplied one, so a native wake
                    // names the same registration; otherwise derive it from the stored route.
                    plain.ext.route_key = Some(
                        plain
                            .ext
                            .route_key
                            .unwrap_or_else(|| hub_core::push::push_route_key(route)),
                    );
                    let hash = postcard::to_allocvec(&(
                        plain.platform,
                        plain.environment,
                        &plain.token,
                        &plain.voip_token,
                    ))
                    .map_err(|_| PushAttemptError::Retry)?;
                    let sealed =
                        seal_push_registration(gateway.public_key, mailbox, &plain, &mut OsEntropy)
                            .map_err(|_| PushAttemptError::Retry)?;
                    if sealed.gateway_key_id != gateway.key_id {
                        return Err(PushAttemptError::Unsupported(PushUnsupported::NoGateway));
                    }
                    let bytes =
                        encode_canonical_body(&sealed).map_err(|_| PushAttemptError::Retry)?;
                    (
                        Some(BoundedBytes::new(bytes).map_err(|_| PushAttemptError::Retry)?),
                        Some(LastPushRegistration {
                            mailbox_endpoint_id: mailbox,
                            gateway_key_id: gateway.key_id,
                            token_hash: *blake3::hash(&hash).as_bytes(),
                            at_ms: super::transport::wall_ms(),
                        }),
                    )
                }
                None => (None, None),
            };
            let mut id = [0; 16];
            OsEntropy
                .fill(&mut id)
                .map_err(|_| PushAttemptError::Retry)?;
            outcome(
                connection
                    .set_push(&mut opportunity, id, decision_version, registration)
                    .await
                    .map(|reply| reply.state),
            )?;
            Ok::<_, PushAttemptError>(proof)
        })
        .await;
        match result {
            Ok(Ok(proof)) => {
                accepted += 1;
                if representative.is_none() {
                    representative = proof;
                }
            }
            Ok(Err(PushAttemptError::Unsupported(PushUnsupported::MailboxNoPush))) => {
                unsupported += 1
            }
            Ok(Err(error @ PushAttemptError::Unsupported(_))) => return Err(error),
            _ => retry = true,
        }
    }
    if retry {
        Err(PushAttemptError::Retry)
    } else if accepted > 0 {
        Ok(representative)
    } else if unsupported == stores.len() {
        Err(PushAttemptError::Unsupported(
            PushUnsupported::MailboxNoPush,
        ))
    } else {
        Err(PushAttemptError::Retry)
    }
}
