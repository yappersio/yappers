//! All owner record kinds resolve persisted candidates from exact store evidence before replacement.
use super::*;
use crate::mailbox::connections::SlotConnection;
use hub_core::mailbox::{
    ids::StoreId,
    records::{RecordHead, RecordKind},
};

pub(super) enum Plan {
    Confirmed(usize),
    Pending(usize),
    Publish(Box<(Option<DurablePublication>, Option<RecordHead>)>),
}

pub(super) async fn plan(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &SlotConnection,
    device: &DeviceKeyBundle,
    service: StoreId,
    kind: RecordKind,
) -> Result<Plan, AuthorityPublishError> {
    let account = opportunity.account();
    let anchor = hub_store::mailbox::restore::publication_job(
        account,
        device.device_id(),
        device.generation(),
        service,
        kind,
    );
    let db = Arc::clone(store);
    let mut previous = blocking(resources, opportunity, move || {
        Ok(db.mailbox().current_publication(account, anchor)?)
    })
    .await?;
    let mut pages = 0;
    if let Some(candidate) = &previous
        && !candidate.published()
        && !candidate.dead()
    {
        let head = candidate.head().decode()?;
        let exact = match connection
            .owned_record(opportunity, kind, Some(head.record_id), 0)
            .await
        {
            Ok(reply) => Some(reply),
            Err(error) if source::not_found(&error) => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(reply) = exact {
            if reply.head != *candidate.head() {
                return Err(FetchError::Identity.into());
            }
            let (db, job) = (Arc::clone(store), candidate.job());
            blocking(resources, opportunity, move || {
                let candidate = db
                    .mailbox()
                    .durable_publication(account, job)?
                    .ok_or(MailboxError::StateChanged)?;
                db.mailbox()
                    .record_publication_result(&candidate, 0, true)?;
                Ok(())
            })
            .await?;
        } else {
            let current = current(opportunity, connection, kind).await?;
            if current.as_ref().map(|head| head.record_id) != head.expected_current {
                let (db, job) = (Arc::clone(store), candidate.job());
                blocking(resources, opportunity, move || {
                    let candidate = db
                        .mailbox()
                        .durable_publication(account, job)?
                        .ok_or(MailboxError::StateChanged)?;
                    db.mailbox().mark_candidate_dead(&candidate)?;
                    Ok(())
                })
                .await?;
                return Ok(Plan::Publish(Box::new((previous, current))));
            }
            let candidate = previous.take().ok_or(AuthorityPublishError::Pending)?;
            let job = candidate.job();
            let result = super::turn(store, resources, opportunity, connection, candidate).await?;
            pages = result.1;
            if !result.0 {
                return Ok(Plan::Pending(pages));
            }
            let db = Arc::clone(store);
            previous = blocking(resources, opportunity, move || {
                Ok(db.mailbox().durable_publication(account, job)?)
            })
            .await?;
        }
    }
    if let Some(candidate) = &previous
        && !candidate.dead()
    {
        let (db, job) = (Arc::clone(store), candidate.job());
        let current_source = blocking(resources, opportunity, move || {
            let candidate = db
                .mailbox()
                .durable_publication(account, job)?
                .ok_or(MailboxError::StateChanged)?;
            Ok(db.mailbox().publication_source_current(&candidate)?)
        })
        .await?;
        if current_source {
            return Ok(Plan::Confirmed(pages));
        }
    }
    if pages > 0 {
        return Ok(Plan::Pending(pages));
    }
    Ok(Plan::Publish(Box::new((
        previous,
        current(opportunity, connection, kind).await?,
    ))))
}
async fn current(
    opportunity: &mut FetchOpportunity,
    connection: &SlotConnection,
    kind: RecordKind,
) -> Result<Option<RecordHead>, AuthorityPublishError> {
    match connection.owned_record(opportunity, kind, None, 0).await {
        Ok(reply) => Ok(Some(reply.head.decode()?)),
        Err(error) if source::not_found(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
