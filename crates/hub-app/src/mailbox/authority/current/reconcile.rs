//! Resolve immutable candidates before adopting or superseding fully validated current records.
use super::*;
use super::{materialize::Target, source::Remote};
use crate::mailbox::{authority::frozen::FrozenAuthoritySnapshot, connections::SlotConnection};

pub(super) struct Route {
    pub target: Target,
    pub connection: SlotConnection,
    pub current: Option<Remote>,
    pub retry: bool,
    /// The account authority record may be written.
    pub write_ready: bool,
    /// The request policy and the recovery record may be written too.
    pub support_ready: bool,
}

pub(super) async fn resolve(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: SlotConnection,
    mut target: Target,
    now: u64,
) -> Result<Route, AuthorityPublishError> {
    let mut activated = false;
    if let Some(candidate) = target
        .existing
        .as_ref()
        .filter(|candidate| !candidate.dead() && !candidate.published())
    {
        let head = candidate.head().decode()?;
        if let Some(exact) = source::get(
            store,
            resources,
            opportunity,
            &connection,
            Some(head.record_id),
            0,
            now,
        )
        .await?
        {
            if exact.head != *candidate.head() {
                return Err(FetchError::Identity.into());
            }
            let (db, account, job) = (Arc::clone(store), candidate.account(), candidate.job());
            blocking(resources, opportunity, move || {
                let candidate = db
                    .mailbox()
                    .durable_publication(account, job)?
                    .ok_or(MailboxError::StateChanged)?;
                if !candidate.published() {
                    db.mailbox()
                        .record_publication_result(&candidate, 0, true)?;
                }
                Ok(())
            })
            .await?;
            activated = true;
        }
    }
    if activated {
        let account = opportunity.account();
        let job = target
            .existing
            .as_ref()
            .ok_or(AuthorityPublishError::Pending)?
            .job();
        let db = Arc::clone(store);
        target.existing = blocking(resources, opportunity, move || {
            Ok(db.mailbox().durable_publication(account, job)?)
        })
        .await?;
    }
    let current = source::current(store, resources, opportunity, &connection, &target, now).await?;
    let pointer = current
        .as_ref()
        .map(|remote| remote.head.decode().map(|head| head.record_id))
        .transpose()?;
    let mut retry = false;
    if let Some(candidate) = target.existing.as_ref()
        && !activated
        && !candidate.published()
        && !candidate.dead()
    {
        if pointer == candidate.head().decode()?.expected_current {
            retry = true;
        } else {
            let (db, account, job) = (Arc::clone(store), candidate.account(), candidate.job());
            blocking(resources, opportunity, move || {
                let candidate = db
                    .mailbox()
                    .durable_publication(account, job)?
                    .ok_or(MailboxError::StateChanged)?;
                db.mailbox().mark_candidate_dead(&candidate)?;
                Ok(())
            })
            .await?;
        }
    }
    Ok(Route {
        target,
        connection,
        current,
        retry,
        write_ready: true,
        support_ready: true,
    })
}

/// Every byte-equal operation in the remote closure must already be in the local closure.
pub(super) fn contains(
    local: &FrozenAuthoritySnapshot,
    remote: &FrozenAuthoritySnapshot,
) -> Result<bool, AuthorityPublishError> {
    let local = local
        .authority()
        .operations()
        .iter()
        .map(hub_core::codec::encode_canonical_body)
        .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
    for operation in remote.authority().operations() {
        if !local.contains(&hub_core::codec::encode_canonical_body(operation)?) {
            return Ok(false);
        }
    }
    Ok(true)
}
pub(super) fn equal(local: &FrozenAuthoritySnapshot, remote: &FrozenAuthoritySnapshot) -> bool {
    local.authority().fingerprint() == remote.authority().fingerprint()
        && local.start().manifest == remote.start().manifest
}

pub(super) async fn publish_route(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    device: &Arc<DeviceKeyBundle>,
    route: Route,
    snapshot: Arc<FrozenAuthoritySnapshot>,
    now: u64,
) -> Result<(Option<DurablePublication>, usize), AuthorityPublishError> {
    let publication = if route.retry {
        if !route.write_ready {
            return Err(AuthorityPublishError::Pending);
        }
        route
            .target
            .existing
            .ok_or(AuthorityPublishError::Pending)?
    } else {
        let adopt = route.current.as_ref().is_some_and(|remote| {
            remote.head_verified
                && remote.seal_key == route.target.seal_key
                && remote
                    .snapshot
                    .as_ref()
                    .is_some_and(|current| equal(&snapshot, current))
                && remote.head.decode().is_ok_and(|head| {
                    snapshot
                        .plaintext_hash()
                        .is_ok_and(|hash| hash == head.plaintext_hash)
                })
        });
        if !adopt && !route.write_ready {
            return Err(AuthorityPublishError::Pending);
        }
        if route.current.as_ref().is_some_and(|remote| {
            !remote.head_verified
                && !remote.removed_publisher
                && remote
                    .snapshot
                    .as_ref()
                    .is_some_and(|current| equal(&snapshot, current))
        }) {
            return Err(AuthorityPublishError::Pending);
        }
        let (db, key) = (Arc::clone(store), Arc::clone(device));
        blocking(resources, opportunity, move || {
            if adopt {
                let remote = route.current.ok_or(AuthorityPublishError::Pending)?;
                db.mailbox().complete_removed_publication(
                    route.target.ownership.account(),
                    route.target.service,
                )?;
                if let Some(existing) = &route.target.existing
                    && existing.head() == &remote.head
                    && existing.published()
                    && db.mailbox().publication_source_current(existing)?
                {
                    return db
                        .mailbox()
                        .durable_publication(existing.account(), existing.job())?
                        .ok_or(MailboxError::StateChanged)
                        .map_err(Into::into);
                }
                route
                    .target
                    .adopt(&db, &snapshot, remote.head, &remote.pages, now)
            } else {
                let previous = route
                    .current
                    .as_ref()
                    .map(|remote| remote.head.decode())
                    .transpose()?;
                route
                    .target
                    .persist(&db, &key, &snapshot, previous.as_ref(), now)
            }
        })
        .await?
    };
    let (published, pages) = if publication.published() {
        (true, 0)
    } else {
        let account = publication.account();
        let job = publication.job();
        let result = super::turn(
            store,
            resources,
            opportunity,
            &route.connection,
            publication,
        )
        .await?;
        let (db, connection) = (Arc::clone(store), &route.connection);
        // Applied also covers exact RETIRED replays. Selection requires current evidence.
        let current = source::get(store, resources, opportunity, connection, None, 0, now).await?;
        let publication = blocking(resources, opportunity, move || {
            Ok(db
                .mailbox()
                .durable_publication(account, job)?
                .ok_or(MailboxError::StateChanged)?)
        })
        .await?;
        let is_current = result.0 && current.is_some_and(|reply| reply.head == *publication.head());
        if is_current {
            let db = Arc::clone(store);
            let service = publication.store();
            blocking(resources, opportunity, move || {
                db.mailbox()
                    .complete_removed_publication(account, service)?;
                Ok(())
            })
            .await?;
        }
        return Ok((is_current.then_some(publication), result.1));
    };
    Ok((published.then_some(publication), pages))
}

#[cfg(test)]
mod tests;
