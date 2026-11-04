//! Bounded Describe refresh from explicit configured candidates on the existing endpoint.
//! Configured relay trust is scoped to that candidate/attempt; returned hints add none.

use super::*;
use hub_core::mailbox::ids::StoreId;
use hub_net::{IrohEndpointAddr, mailbox_probe::verify_probe_description};
use tokio::time::{Instant, timeout_at};

impl AccountMailboxConnections {
    /// Resolves only configured candidates, then prepares this account's current slot.
    /// Describe, dial and Auth consume one already admitted opportunity. There is
    /// no signup, lookup directory, root key, new endpoint or automatic retry loop.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keeps the caller's store window inside the original account opportunity."
    )]
    pub async fn connect_configured_slot(
        &self,
        deadline: Instant,
        opportunity: &mut FetchOpportunity,
        endpoint: &IrohEndpoint,
        store: StoreId,
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
        corrected_now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<SlotConnection, FetchError> {
        if opportunity.account() != self.account {
            return Err(FetchError::Identity);
        }
        let configured = self.catalog.route(store).ok_or(FetchError::Identity)?;
        let began = Instant::now();
        let mut last = None;
        let deadline = deadline.min(opportunity.deadline());
        for (index, candidate) in configured.endpoints().iter().enumerate() {
            let until = super::super::resources::store_turn_deadline(
                deadline,
                configured.endpoints().len() - index,
            )?;
            let mut destination = IrohEndpointAddr::new(*candidate);
            for relay in configured.trusted_relays() {
                destination = destination.with_relay_url(relay.clone());
            }
            let _trust = hub_net::trust_relays_for_attempt(
                endpoint.id(),
                *candidate,
                configured.trusted_relays().iter().cloned(),
            );
            let result = timeout_at(until, async {
                let session = self.client.connect(endpoint, destination).await?;
                let mut id = [0; 16];
                entropy.fill(&mut id)?;
                let reply = opportunity.describe(&session, id).await?;
                Ok::<_, FetchError>(verify_probe_description(
                    configured.pin(),
                    *session.binding().remote_endpoint(),
                    &reply,
                    advanced(corrected_now_ms, began),
                )?)
            })
            .await
            .unwrap_or(Err(FetchError::Deadline));
            match result {
                Ok(route) => {
                    match timeout_at(
                        until,
                        self.connect_slot(
                            opportunity,
                            endpoint,
                            &route,
                            activation.clone(),
                            advanced(corrected_now_ms, began),
                            entropy,
                        ),
                    )
                    .await
                    {
                        // An authenticated refusal keeps its original meaning; only silence falls through.
                        Ok(result) => return result,
                        Err(_) => last = Some(FetchError::Deadline),
                    }
                }
                Err(error @ (FetchError::Budget | FetchError::Entropy(_))) => {
                    return Err(error);
                }
                Err(error) => last = Some(error),
            }
        }
        Err(last.unwrap_or(FetchError::Identity))
    }
}

fn advanced(now: u64, began: Instant) -> u64 {
    now.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX))
}
