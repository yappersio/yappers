//! Foreground publication uses exact locally frozen pages on current slot sessions.
//! Every trigger shares account admission; partial progress never claims custody.
use super::AuthorityError;
use crate::mailbox::{
    connections::AccountMailboxConnections,
    fetch::{FetchError, FetchOpportunity},
    resources::{AccountResources, store_turn_deadline},
};
use hub_core::hub_card::HubCard;
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, mailbox_catalog::MailboxCatalog};
use hub_store::{
    Store,
    mailbox::{MailboxError, restore::DurablePublication},
};
use std::sync::Arc;
use tokio::time::timeout_at;
mod materialize;
mod policy;
mod recovery;
pub(crate) use materialize::job_id;
pub(crate) use materialize::pages::build as governance_pages;

/// Exposes the real local preparation step to product transport fixtures.
/// Tests still record each exact page result; preparation alone proves no publication.
#[cfg(test)]
pub(crate) fn prepare_for_test(
    store: &Store,
    device: &DeviceKeyBundle,
    card: &HubCard,
    now_ms: u64,
) -> Result<Vec<DurablePublication>, AuthorityPublishError> {
    materialize::prepare(store, device, card, now_ms)
}

/// Complete current authority publication remains separate from live-card routing.
#[derive(Debug, thiserror::Error)]
pub enum AuthorityPublishError {
    /// The exact original account opportunity is unavailable or exhausted.
    #[error(transparent)]
    Fetch(#[from] Box<FetchError>),
    /// Current local identity/control or frozen immutable pages changed.
    #[error(transparent)]
    Repository(#[from] Box<MailboxError>),
    /// Signed canonical stream or complete root governance verification failed.
    #[error(transparent)]
    Authority(#[from] Box<AuthorityError>),
    /// Current setup or remaining publication work needs a later opportunity.
    #[error("account authority publication is pending")]
    Pending,
    /// An authenticated current record differs from this device's frozen candidate.
    #[error("current account authority differs from the frozen publication")]
    AuthorityChanged,
    /// The original supersession retention horizon could not be represented.
    #[error(transparent)]
    Retirement(#[from] hub_core::mailbox::storage_types::retirement::RetirementError),
}
impl From<FetchError> for AuthorityPublishError {
    fn from(error: FetchError) -> Self {
        Self::Fetch(Box::new(error))
    }
}
impl From<MailboxError> for AuthorityPublishError {
    fn from(error: MailboxError) -> Self {
        Self::Repository(Box::new(error))
    }
}
impl From<AuthorityError> for AuthorityPublishError {
    fn from(error: AuthorityError) -> Self {
        Self::Authority(Box::new(error))
    }
}
impl From<hub_core::codec::CanonicalWireError> for AuthorityPublishError {
    fn from(error: hub_core::codec::CanonicalWireError) -> Self {
        AuthorityError::from(error).into()
    }
}
impl From<hub_crypto::CryptoError> for AuthorityPublishError {
    fn from(error: hub_crypto::CryptoError) -> Self {
        AuthorityError::from(error).into()
    }
}
/// One finite opportunity's actual service confirmations.
pub(crate) struct AuthorityPublishReport {
    /// Named current sources; no anonymous fallback is introduced.
    pub(crate) stores: usize,
    /// Sources whose current exact snapshot was confirmed during this opportunity.
    pub(crate) published: usize,
    /// Sources whose complete current recovery snapshot was confirmed in this opportunity.
    pub(crate) recovered: usize,
    /// Frozen pages with bound successful RecordPut replies.
    pub(crate) pages: usize,
    /// Acknowledged grant continuation progressed without claiming publication complete.
    pub(crate) control_progress: bool,
    /// At least one authenticated current head requires current-authority acquisition.
    pub(crate) authority_changed: bool,
}
impl AuthorityPublishReport {
    /// Whether every named source supplied an actual current confirmation.
    pub(crate) fn complete(&self) -> bool {
        self.stores > 0 && self.stores == self.published && self.stores == self.recovered
    }
}

/// Publishes a current manifest snapshot, preserving exact prefix/page bytes on retries.
/// Call only from foreground/setup or the existing bounded publication worker.
pub(crate) async fn publish(
    store: Arc<Store>,
    catalog: Arc<MailboxCatalog>,
    resources: Arc<AccountResources>,
    endpoint: &IrohEndpoint,
    device: Arc<DeviceKeyBundle>,
    card: HubCard,
    now_ms: u64,
) -> Result<AuthorityPublishReport, AuthorityPublishError> {
    let account = card.unsigned.account_id;
    let began = tokio::time::Instant::now();
    let mut opportunity = resources.fetch.begin()?;
    let (db, key) = (Arc::clone(&store), Arc::clone(&device));
    let publications = blocking(&resources, &opportunity, move || {
        materialize::prepare(&db, &key, &card, now_ms)
    })
    .await?;
    let mut report = AuthorityPublishReport {
        stores: publications.len(),
        published: 0,
        recovered: 0,
        pages: 0,
        control_progress: false,
        authority_changed: false,
    };
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        Arc::clone(&store),
        Arc::clone(&device),
        Arc::clone(&catalog),
        &resources,
        false,
    );
    for (index, publication) in publications.into_iter().enumerate() {
        let until = match store_turn_deadline(
            opportunity.deadline(),
            report.stores.saturating_sub(index),
        ) {
            Ok(until) => until,
            Err(_) => break,
        };
        let result = timeout_at(until, async {
            let pin = catalog
                .pin(publication.store())
                .ok_or(FetchError::Identity)?;
            let (db, key, service) = (Arc::clone(&store), Arc::clone(&device), publication.store());
            let grants = blocking(&resources, &opportunity, move || {
                let slot =
                    db.mailbox()
                        .prepare_slot(account, &key, service, pin.service_key(), None)?;
                Ok(Arc::new(slot.own_grant_snapshot(&db, &key)?))
            })
            .await?;
            let now = now_ms
                .saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            let mut connection = connections
                .connect_configured_slot(
                    &mut opportunity,
                    endpoint,
                    publication.store(),
                    None,
                    now,
                    &mut OsEntropy,
                )
                .await?;
            let (reconciled, progressed) = connection
                .reconcile_foreground(&mut opportunity, grants, &resources, &mut OsEntropy)
                .await?;
            if reconciled != hub_store::mailbox::control::OwnerReconciliation::Ready {
                return Ok((false, false, 0, progressed));
            }
            let service = publication.store();
            let (published, mut pages) = turn(
                &store,
                &resources,
                &mut opportunity,
                &connection,
                publication,
            )
            .await?;
            let mut recovered = false;
            if published {
                let (enabled, written) = policy::turn(
                    &store,
                    &resources,
                    &mut opportunity,
                    &connection,
                    &device,
                    service,
                    now,
                )
                .await?;
                pages += written;
                if !enabled {
                    return Ok((false, false, pages, progressed));
                }
                let result = recovery::turn(
                    &store,
                    &resources,
                    &mut opportunity,
                    &connection,
                    &device,
                    service,
                    pin.service_key(),
                    now,
                )
                .await;
                match result {
                    Ok((complete, written)) => {
                        recovered = complete;
                        pages += written;
                    }
                    Err(_) => tracing::debug!("recovery publication remains pending"),
                }
            }
            Ok((published, recovered, pages, progressed))
        })
        .await;
        if let Ok(Ok((published, recovered, pages, progressed))) = result {
            report.published += usize::from(published);
            report.recovered += usize::from(recovered);
            report.pages += pages;
            report.control_progress |= progressed;
        } else if matches!(result, Ok(Err(AuthorityPublishError::AuthorityChanged))) {
            report.authority_changed = true;
        } else if let Ok(Err(error)) = result {
            tracing::debug!(?error, "account publication remains pending");
        }
    }
    Ok(report)
}

async fn turn(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &crate::mailbox::connections::SlotConnection,
    mut publication: DurablePublication,
) -> Result<(bool, usize), AuthorityPublishError> {
    if publication.published() {
        let mut id = [0; 16];
        OsEntropy.fill(&mut id).map_err(FetchError::from)?;
        let current = connection
            .current_owned_record(opportunity, id, publication.head().decode()?.kind)
            .await?;
        let db = Arc::clone(store);
        let matches = blocking(resources, opportunity, move || {
            let first = db.mailbox().publication_page(&publication, 0)?;
            Ok(current.head == first.head && current.page_index == 0 && current.page == first.page)
        })
        .await?;
        return if matches {
            Ok((true, 0))
        } else {
            Err(AuthorityPublishError::AuthorityChanged)
        };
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

/// Keeps one original account lease and bounded worker permit through cancellation.
pub(super) async fn blocking<T: Send + 'static>(
    resources: &Arc<AccountResources>,
    opportunity: &FetchOpportunity,
    work: impl FnOnce() -> Result<T, AuthorityPublishError> + Send + 'static,
) -> Result<T, AuthorityPublishError> {
    let permit = timeout_at(
        opportunity.deadline(),
        Arc::clone(&resources.setup).acquire_owned(),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| FetchError::Poisoned)?;
    let lease = opportunity.lease();
    timeout_at(
        opportunity.deadline(),
        tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            work()
        }),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| FetchError::Poisoned)?
}
