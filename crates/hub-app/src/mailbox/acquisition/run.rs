//! One bounded turn stages exact pinned pages and rechecks latest before granting membership.
use super::wire::{PageSelection, fetch_page};
use super::*;
use hub_core::{
    mailbox::{
        ids::StoreId, records::RecordKind, storage_types::client_restore::RecordDownloadState,
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::EntropySource;

impl AcquisitionCoordinator {
    /// Acquires at most four pages using up to two already connected sources.
    /// Call only from foreground/setup work; completion never installs or overwrites account state.
    pub async fn opportunity<S: RecordSource>(
        &self,
        store: Arc<hub_store::Store>,
        request: AcquisitionRequest,
        sources: &[S],
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<AcquisitionTurn, AcquisitionError> {
        let lease = self.enter(request.account, request.peer)?;
        self.opportunity_admitted(store, request, sources, now_ms, entropy, lease)
            .await
    }
    /// Continues an application admission held since before its bounded dial setup.
    pub(crate) async fn opportunity_admitted<S: RecordSource>(
        &self,
        store: Arc<hub_store::Store>,
        request: AcquisitionRequest,
        sources: &[S],
        now_ms: u64,
        entropy: &mut impl EntropySource,
        lease: Lease,
    ) -> Result<AcquisitionTurn, AcquisitionError> {
        self.opportunity_limited(
            store,
            request,
            sources,
            now_ms,
            entropy,
            lease,
            MAX_ACQUISITION_PAGES,
        )
        .await
    }

    /// Uses a stricter caller limit when setup consumes the same opportunity's wire budget.
    #[expect(
        clippy::too_many_arguments,
        reason = "Carries the admitted source turn and its explicit lower page limit."
    )]
    pub(crate) async fn opportunity_limited<S: RecordSource>(
        &self,
        store: Arc<hub_store::Store>,
        request: AcquisitionRequest,
        sources: &[S],
        now_ms: u64,
        entropy: &mut impl EntropySource,
        lease: Lease,
        maximum_pages: usize,
    ) -> Result<AcquisitionTurn, AcquisitionError> {
        if !(1..=MAX_ACQUISITION_PAGES).contains(&maximum_pages) {
            return Err(AcquisitionError::Binding);
        }
        if !self.owns(&lease, request.account, request.peer) {
            return Err(AcquisitionError::Binding);
        }
        if request.attempt == [0; 16] || sources.is_empty() || sources.len() > 2 {
            return Err(AcquisitionError::Binding);
        }
        validate_family(&request)?;
        let account = request.account;
        let resume = request.resume;
        let progress = blocking(Arc::clone(&store), lease.clone(), move |store| {
            resume
                .map(|job| store.mailbox().record_progress(account, job))
                .transpose()
                .map(Option::flatten)
                .map_err(Into::into)
        })
        .await?;
        if progress.as_ref().is_some_and(|progress| {
            progress.row().account != request.account || progress.row().peer != request.peer
        }) {
            return Err(AcquisitionError::Binding);
        }
        let preferred = progress.as_ref().map(|progress| progress.row().store);
        let mut order = sources.iter().collect::<Vec<_>>();
        order.sort_by_key(|source| u8::from(Some(source.store()) != preferred));
        let mut unique = BTreeSet::new();
        let mut attempted = 0;
        let mut last = None;
        let sources_remaining = order.len();
        for (index, source) in order.into_iter().enumerate() {
            if !unique.insert(source.store()) {
                return Err(AcquisitionError::Binding);
            }
            if attempted >= maximum_pages {
                break;
            }
            let candidate = if Some(source.store()) == preferred {
                progress.as_ref().map(|p| p.row().clone())
            } else {
                None
            };
            let until = super::super::resources::store_turn_deadline(
                lease.deadline,
                sources_remaining - index,
            )
            .map_err(|_| hub_net::protocols::mailbox::ClientError::Timeout)?;
            match tokio::time::timeout_at(
                until,
                run_source(
                    Arc::clone(&store),
                    lease.clone(),
                    &request,
                    source,
                    candidate,
                    now_ms,
                    entropy,
                    &mut attempted,
                    maximum_pages,
                ),
            )
            .await
            .unwrap_or_else(|_| Err(hub_net::protocols::mailbox::ClientError::Timeout.into()))
            {
                Ok(turn) => return Ok(turn),
                Err(error @ (AcquisitionError::Transport(_) | AcquisitionError::Unsupported)) => {
                    last = Some(error)
                }
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or(AcquisitionError::Binding))
    }
}

fn validate_family(request: &AcquisitionRequest) -> Result<(), AcquisitionError> {
    match &request.family {
        AcquisitionFamily::LatestAuthority(locator) if !locator.is_latest() => {
            Err(AcquisitionError::Binding)
        }
        AcquisitionFamily::PinnedAuthority(locator) if locator.is_latest() => {
            Err(AcquisitionError::Binding)
        }
        AcquisitionFamily::Recovery { .. }
            if request.account != request.peer || request.mode == AcquisitionMode::Automatic =>
        {
            Err(AcquisitionError::Binding)
        }
        AcquisitionFamily::Recovery { .. }
            if !matches!(request.mode, AcquisitionMode::ExplicitRecovery(_)) =>
        {
            Err(AcquisitionError::Binding)
        }
        AcquisitionFamily::LatestAuthority(_) | AcquisitionFamily::PinnedAuthority(_)
            if matches!(request.mode, AcquisitionMode::ExplicitRecovery(_)) =>
        {
            Err(AcquisitionError::Binding)
        }
        _ => Ok(()),
    }
}
fn family_binding(
    request: &AcquisitionRequest,
    source: &impl RecordSource,
) -> Result<(RecordKind, Option<[u8; 32]>, bool), AcquisitionError> {
    let (locator, latest) = match &request.family {
        AcquisitionFamily::LatestAuthority(locator) => (locator, true),
        AcquisitionFamily::PinnedAuthority(locator) => (locator, false),
        AcquisitionFamily::Recovery { record_id } => {
            return Ok((RecordKind::RECOVERY, *record_id, record_id.is_none()));
        }
    };
    let route = locator
        .routes
        .as_slice()
        .iter()
        .map(|bytes| bytes.decode())
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|route| {
            route
                .store
                .decode()
                .is_ok_and(|intro| intro.store_id == source.store())
        })
        .ok_or(AcquisitionError::Binding)?;
    if route.store.decode()?.service_key != source.service_key().into_bytes() {
        return Err(AcquisitionError::Binding);
    }
    Ok((
        RecordKind::ACCOUNT_AUTHORITY,
        if latest { None } else { Some(route.record_id) },
        latest,
    ))
}
#[expect(
    clippy::too_many_arguments,
    reason = "One bounded source turn explicitly carries its durable candidate and shared lease/budget."
)]
async fn run_source<S: RecordSource>(
    store: Arc<hub_store::Store>,
    lease: Lease,
    request: &AcquisitionRequest,
    source: &S,
    candidate: Option<hub_core::mailbox::storage_types::client_restore::ClientRestoreJob>,
    now: u64,
    entropy: &mut impl EntropySource,
    attempted: &mut usize,
    maximum_pages: usize,
) -> Result<AcquisitionTurn, AcquisitionError> {
    let (kind, pinned, latest) = family_binding(request, source)?;
    let mut pages = 0;
    let mut row = match candidate {
        Some(row) => {
            let head = row.head.decode()?;
            if row.latest != latest
                || head.kind != kind
                || pinned.is_some_and(|id| id != head.record_id)
            {
                return Err(AcquisitionError::Binding);
            }
            if row.state == RecordDownloadState::UNSUPPORTED
                && row.format_level >= hub_core::FORMAT_LEVEL
            {
                return Err(MailboxError::PendingAuthority.into());
            }
            row
        }
        None => {
            let reply = fetch_page(
                Arc::clone(&store),
                lease.clone(),
                request,
                source,
                PageSelection {
                    kind,
                    record: pinned,
                    index: 0,
                    now,
                    limit: maximum_pages,
                },
                entropy,
                attempted,
            )
            .await?;
            pages += 1;
            let head = reply.head.decode()?;
            if head.kind != kind
                || reply.page_index != 0
                || pinned.is_some_and(|id| id != head.record_id)
            {
                return Err(AcquisitionError::Binding);
            }
            if let AcquisitionFamily::PinnedAuthority(locator) = &request.family
                && head.plaintext_hash != locator.plaintext_hash
            {
                return Err(AcquisitionError::Binding);
            }
            let job = job_id(request.attempt, source.store(), &head.record_id);
            let (account, peer, mode, source_id) =
                (request.account, request.peer, request.mode, source.store());
            blocking(Arc::clone(&store), lease.clone(), move |store| {
                if kind == RecordKind::ACCOUNT_AUTHORITY {
                    store.mailbox().admit_authority_snapshot(
                        account,
                        peer,
                        head.plaintext_hash,
                        now,
                        mode,
                    )?;
                }
                store.mailbox().begin_record_download(
                    account, peer, source_id, job, reply.head, latest, now,
                )?;
                Ok(store
                    .mailbox()
                    .stage_record_page(account, job, 0, reply.page.as_slice(), now)?
                    .row()
                    .clone())
            })
            .await?
        }
    };
    let head = row.head.decode()?;
    while row.next_page < head.page_count && *attempted < maximum_pages {
        let reply = fetch_page(
            Arc::clone(&store),
            lease.clone(),
            request,
            source,
            PageSelection {
                kind,
                record: Some(head.record_id),
                index: row.next_page,
                now,
                limit: maximum_pages,
            },
            entropy,
            attempted,
        )
        .await?;
        pages += 1;
        if reply.head != row.head || reply.page_index != row.next_page {
            return Err(AcquisitionError::Binding);
        }
        let (account, job, index) = (request.account, row.job, row.next_page);
        row = blocking(Arc::clone(&store), lease.clone(), move |store| {
            Ok(store
                .mailbox()
                .stage_record_page(account, job, index, reply.page.as_slice(), now)?
                .row()
                .clone())
        })
        .await?;
    }
    if row.next_page < head.page_count || (latest && *attempted >= maximum_pages) {
        return Ok(AcquisitionTurn {
            job: row.job,
            pages,
            state: AcquisitionState::Pending,
        });
    }
    if latest {
        let reply = fetch_page(
            Arc::clone(&store),
            lease.clone(),
            request,
            source,
            PageSelection {
                kind,
                record: None,
                index: 0,
                now,
                limit: maximum_pages,
            },
            entropy,
            attempted,
        )
        .await?;
        pages += 1;
        if reply.head != row.head || reply.page_index != 0 {
            return Err(AcquisitionError::Binding);
        }
        let (account, job) = (request.account, row.job);
        blocking(Arc::clone(&store), lease.clone(), move |store| {
            if store.mailbox().staged_record_page(account, job, 0)? != reply.page.as_slice() {
                return Err(AcquisitionError::Binding);
            }
            Ok(())
        })
        .await?;
    }
    let (account, job) = (request.account, row.job);
    let latest_locator = match &request.family {
        AcquisitionFamily::LatestAuthority(locator) => Some(locator.clone()),
        _ => None,
    };
    let (source_id, pin): (StoreId, Ed25519PublicKey) = (source.store(), source.service_key());
    let state = blocking(Arc::clone(&store), lease, move |store| {
        store.mailbox().complete_record_download(account, job)?;
        if let Some(locator) = latest_locator {
            let latest =
                super::super::authority::read_latest_staged(store, account, job, &locator, |id| {
                    if id == source_id { Some(pin) } else { None }
                })?;
            Ok(AcquisitionState::Latest(Box::new(latest)))
        } else {
            Ok(AcquisitionState::Staged)
        }
    })
    .await?;
    Ok(AcquisitionTurn { job, pages, state })
}
pub(super) fn job_id(attempt: [u8; 16], store: StoreId, record: &[u8; 32]) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("hub.mailbox.local-acquisition-job.v1");
    hash.update(&attempt);
    hash.update(store.as_bytes());
    hash.update(record);
    let mut job = [0; 16];
    for (out, byte) in job.iter_mut().zip(hash.finalize().as_bytes()) {
        *out = *byte;
    }
    job
}
