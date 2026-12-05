//! Scripted authenticated service outcomes retain the actual preparation/fencing/completion path.
//! Compiled only for tests; no production connection or possession proof is replaced.
use super::*;
mod tests;

pub(super) type Hook =
    Arc<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;
struct Scripted {
    ticket: StoreTicket,
    hook: Hook,
}
impl ContactTransport for Scripted {
    fn ticket(&self) -> &StoreTicket {
        &self.ticket
    }
    async fn put(
        &self,
        _: [u8; 16],
        _: CanonicalBytes<Copy, 278762>,
    ) -> Result<PutReply, ClientError> {
        if (self.hook)().await {
            Ok(PutReply {
                state: PutState::COMMITTED,
                ext: Default::default(),
            })
        } else {
            Err(refusal())
        }
    }
    async fn status(&self, _: [u8; 16], _: CopyId) -> Result<StatusReply, ClientError> {
        if !(self.hook)().await {
            return Err(refusal());
        }
        Ok(StatusReply {
            states: hub_core::bounded::BoundedVec::new(vec![StatusState::COMMITTED])
                .map_err(|_| ClientError::UnexpectedReply)?,
            ext: Default::default(),
        })
    }
}
fn refusal() -> ClientError {
    ClientError::Refused {
        code: ErrorCode::RETRY_LATER,
        retry_after_ms: 30_000,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
    }
}

impl ContactAttemptRuntime<'_> {
    /// Runs a test's authenticated outcome through real durable uncertainty, fencing and completion.
    pub(crate) async fn run_scripted(
        &self,
        key: SendKey,
        work: SendWork,
        facts: SendOpportunity,
        deadline: Instant,
        hook: Hook,
    ) -> Result<ContactAttemptReport, ContactAttemptError> {
        let runtime = ContactAttemptRuntime {
            scripted: Some(Arc::clone(&hook)),
            admission: self.admission,
            store: Arc::clone(&self.store),
            device: Arc::clone(&self.device),
            blocking: Arc::clone(&self.blocking),
            client: self.client,
            endpoint: self.endpoint,
            catalog: self.catalog,
            backoff: self.backoff,
        };
        let began = Instant::now();
        let device = Arc::clone(&self.device);
        let retry = self.retry_delay_ms(key);
        let prepared = runtime
            .disk(deadline, move |store| {
                PreparedContactAttempt::prepare(
                    store,
                    &device,
                    key,
                    work,
                    facts,
                    facts.now_ms.saturating_add(retry),
                )
            })
            .await?;
        let transport = Scripted {
            ticket: prepared.ticket().clone(),
            hook,
        };
        let result = runtime
            .execute(Arc::new(prepared), &transport, facts, deadline, began)
            .await;
        Box::pin(runtime.settle(key, &result, facts.now_ms, deadline)).await;
        result
    }
}
