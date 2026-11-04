//! Explicit foreground live-request verification shares current record budgets.
//! It produces verified local evidence only, with no transport/source fabrication.
use super::*;
use hub_core::mailbox::storage_types::client_ticket::ClientControlSemanticRow;

/// One exact local live event and the corrected start of this finite opportunity.
pub(crate) struct LiveControlRequest {
    /// Shared admission held from before dialing through the actual verification jobs.
    pub(crate) admission: crate::mailbox::acquisition::Lease,
    /// Raw device-local evidence, never a contact projection or received ticket.
    pub event: ClientControlSemanticRow,
    /// Corrected time at admission, in Unix milliseconds.
    pub now_ms: u64,
}
impl ControlCoordinator {
    /// Processes one live R outside notification wakes, reusing the application
    /// acquisition coordinator and a durable primitive continuation pointer.
    /// Installed means verified local evidence; document admission is separate.
    pub(crate) async fn opportunity_live<S: RecordSource>(
        &self,
        store: Arc<hub_store::Store>,
        input: LiveControlRequest,
        sources: &[S],
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
        entropy: &mut impl hub_crypto::EntropySource,
    ) -> Result<ControlTurn, ControlError> {
        let started = std::time::Instant::now();
        let admission = input.admission;
        let event = input.event;
        if !self.acquisition.owns(&admission, event.account, event.peer) {
            return Err(ControlError::TrustBinding);
        }
        let now = input.now_ms;
        let permit = Arc::clone(&self.verification)
            .try_acquire_owned()
            .map_err(|_| ControlError::Busy)?;
        let db = Arc::clone(&store);
        let claim = event.clone();
        let held = admission.clone();
        let (request, resume) = tokio::task::spawn_blocking(move || {
            let (_permit, _held) = (permit, held);
            let request =
                hub_core::codec::decode_canonical_body::<RequestPlain>(claim.body.as_slice())?;
            let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                &request,
            )?;
            let actual = db
                .mailbox()
                .live_request_event(claim.account, node)?
                .ok_or(hub_store::mailbox::MailboxError::NotFound)?;
            if actual != claim || actual.handled {
                return Err(hub_store::mailbox::MailboxError::StateChanged);
            }
            let certificate = request.mailbox()?.certificate.decode()?;
            hub_crypto::mailbox::verify_request_author(&request, claim.account, &certificate)?;
            Ok::<_, hub_store::mailbox::MailboxError>((
                request,
                db.mailbox().live_request_authority_job(&claim)?,
            ))
        })
        .await
        .map_err(|_| ControlError::Blocking)??;
        if event.not_after <= now {
            tokio::task::spawn_blocking(move || {
                let _admission = admission;
                store.mailbox().mark_live_request_handled(&event)
            })
            .await
            .map_err(|_| ControlError::Blocking)??;
            return Ok(ControlTurn::Expired);
        }
        let locator = request.mailbox()?.authority.decode()?;
        let pins = super::trust::pinned_sources(&locator, sources, pins)?;
        let mut attempt = [0; 16];
        attempt.copy_from_slice(event.identity.get(..16).ok_or(ControlError::TrustBinding)?);
        if attempt == [0; 16] {
            return Err(ControlError::TrustBinding);
        }
        let result = self
            .acquisition
            .opportunity_admitted(
                Arc::clone(&store),
                AcquisitionRequest {
                    account: event.account,
                    peer: event.peer,
                    attempt,
                    resume,
                    family: AcquisitionFamily::LatestAuthority(locator),
                    mode: AcquisitionMode::Automatic,
                },
                sources,
                now,
                entropy,
                admission.clone(),
            )
            .await;
        let turn = match result {
            Ok(turn) => turn,
            Err(error @ AcquisitionError::Binding) => {
                let db = Arc::clone(&store);
                let event = event.clone();
                tokio::task::spawn_blocking(move || {
                    db.mailbox().clear_live_request_authority_job(&event)
                })
                .await
                .map_err(|_| ControlError::Blocking)??;
                return Err(error.into());
            }
            Err(error) => return Err(error.into()),
        };
        let permit = Arc::clone(&self.verification)
            .try_acquire_owned()
            .map_err(|_| ControlError::Busy)?;
        tokio::task::spawn_blocking(move || {
            let (_permit, _admission) = (permit, admission);
            let current = now
                .saturating_add(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            if current >= event.not_after {
                store.mailbox().mark_live_request_handled(&event)?;
                return Ok(ControlTurn::Expired);
            }
            store
                .mailbox()
                .set_live_request_authority_job(&event, turn.job)?;
            match turn.state {
                AcquisitionState::Latest(latest) => {
                    let prepared = store.mailbox().prepare_live_control(
                        &event,
                        latest.into_authority(),
                        current,
                        |source| {
                            pins.iter()
                                .find(|(id, _)| *id == source)
                                .map(|(_, pin)| *pin)
                        },
                    )?;
                    store.mailbox().commit_live_control(prepared)?;
                    Ok::<_, ControlError>(ControlTurn::Installed)
                }
                AcquisitionState::Pending | AcquisitionState::Staged => Ok(ControlTurn::Pending),
            }
        })
        .await
        .map_err(|_| ControlError::Blocking)?
    }
}

#[cfg(test)]
mod tests;
