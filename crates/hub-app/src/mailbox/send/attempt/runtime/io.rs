//! Exact pre-I/O fencing and durable completion are shared by current transport fixtures.
use super::*;
impl ContactAttemptRuntime<'_> {
    /// Rechecks the exact current actor and prepared generation, then applies only exact-copy results.
    pub(super) async fn execute(
        &self,
        prepared: Arc<PreparedContactAttempt>,
        transport: &impl ContactTransport,
        facts: SendOpportunity,
        deadline: Instant,
        began: Instant,
    ) -> Result<ContactAttemptReport, ContactAttemptError> {
        let retry_ms = self.retry_delay_ms(prepared.key);
        let check = Arc::clone(&prepared);
        let device = Arc::clone(&self.device);
        let endpoint = *self.endpoint.id().as_bytes();
        self.disk(deadline, move |store| {
            let identity = store
                .local_identity()
                .map_err(MailboxError::from)?
                .ok_or(MailboxError::StateChanged)?;
            if identity.iroh_endpoint_id().as_bytes() != &endpoint {
                return Err(MailboxError::StateChanged);
            }
            check.recheck(store, &device)
        })
        .await?;
        let mut id = [0; 16];
        hub_crypto::OsEntropy.fill(&mut id)?;
        let result = timeout_at(deadline, prepared.transmit(transport, id))
            .await
            .map_err(|_| ContactAttemptError::Deadline)?;
        let observed_at = facts
            .now_ms
            .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
        let copy = prepared.copy_id();
        match result {
            Ok(observation) => {
                self.disk(deadline, move |store| {
                    let row = prepared.observe(store, observation, observed_at)?;
                    Ok(ContactAttemptReport {
                        progress: row.progress,
                        copy,
                        observation: Some(observation),
                        reconcile: None,
                    })
                })
                .await
            }
            Err(error) => {
                let refusal = match error {
                    ClientError::Refused {
                        code,
                        retry_after_ms,
                        current_revision,
                        unsupported_kind,
                    } => ErrorReply {
                        code,
                        retry_after_ms,
                        current_revision,
                        unsupported_kind,
                        ext: Default::default(),
                    },
                    ClientError::Unsupported => ErrorReply {
                        code: ErrorCode::UNSUPPORTED,
                        retry_after_ms: 0,
                        current_revision: 0,
                        unsupported_kind: if prepared.body.is_some() {
                            FrameKind::PUT
                        } else {
                            FrameKind::STATUS
                        },
                        ext: Default::default(),
                    },
                    error => return Err(ContactAttemptError::Client(Box::new(error))),
                };
                self.disk(deadline, move |store| {
                    let refused = prepared.refuse(store, &refusal, observed_at, retry_ms)?;
                    Ok(ContactAttemptReport {
                        progress: refused.row.progress,
                        copy,
                        observation: None,
                        reconcile: refused.reconcile,
                    })
                })
                .await
            }
        }
    }
}
