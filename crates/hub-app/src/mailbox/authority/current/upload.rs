//! Bounded exact-page uploads; candidate identity and retirement remain frozen.
use super::*;
pub(super) async fn turn(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &crate::mailbox::connections::SlotConnection,
    mut publication: DurablePublication,
) -> Result<(bool, usize), AuthorityPublishError> {
    if publication.published() {
        return Ok((true, 0));
    }
    let mut pages = 0;
    for _ in 0..2 {
        let (db, account, job) = (Arc::clone(store), publication.account(), publication.job());
        let index = publication.next_page();
        let request = blocking(resources, opportunity, move || {
            let current = db
                .mailbox()
                .durable_publication(account, job)?
                .ok_or(MailboxError::StateChanged)?;
            Ok(db.mailbox().publication_page(&current, index)?)
        })
        .await?;
        let mut id = [0; 16];
        OsEntropy.fill(&mut id).map_err(FetchError::from)?;
        let reply = connection.publish_record(opportunity, id, &request).await?;
        let db = Arc::clone(store);
        publication = blocking(resources, opportunity, move || {
            db.mailbox()
                .record_publication_result(&publication, index, reply.complete)?;
            db.mailbox()
                .durable_publication(account, job)?
                .ok_or(MailboxError::StateChanged)
                .map_err(Into::into)
        })
        .await?;
        pages += 1;
        if publication.published() {
            return Ok((true, pages));
        }
    }
    Ok((false, pages))
}
