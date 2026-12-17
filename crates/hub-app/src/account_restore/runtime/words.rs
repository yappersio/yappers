//! One words-only gathering pass keeps the rendezvous live while bounded encrypted
//! mailbox and friend histories arrive. Only complete gathered evidence is installed.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

/// How long friends may still answer once the mailbox failed and no locator
/// is out (LocalOnly, or a failed publication).
const FRIEND_FALLBACK_WINDOW: Duration = Duration::from_secs(10);
/// One friend's history read, connection included; a silent candidate frees
/// its slot after this.
const FRIEND_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a finished restore read waits for friends' backup copies still arriving.
const BACKUP_DRAIN: Duration = Duration::from_secs(5);
/// F2: the bound on the mailbox re-read right before the restore commits.
const MAILBOX_REREAD: Duration = Duration::from_secs(10);
/// How long other friends may still answer after the first verified friend history, never
/// past the locator's lifetime; every complete reached history contributes.
const FRIEND_HISTORY_GRACE: Duration = Duration::from_secs(20);

/// Both initial transports share count and retained-response-byte admission.
struct FetchBudget {
    count: Arc<tokio::sync::Semaphore>,
    bytes: Arc<tokio::sync::Semaphore>,
}
struct FetchPermit {
    _count: tokio::sync::OwnedSemaphorePermit,
    _bytes: tokio::sync::OwnedSemaphorePermit,
}
impl FetchBudget {
    fn new() -> Self {
        Self {
            count: Arc::new(tokio::sync::Semaphore::new(4)),
            bytes: Arc::new(tokio::sync::Semaphore::new(
                4 * hub_net::friend_recovery::MAX_FRIEND_RECOVERY_BYTES,
            )),
        }
    }
    fn admit(&self, count: u32, bytes: usize) -> Result<Arc<FetchPermit>, Reason> {
        let count = Arc::clone(&self.count)
            .try_acquire_many_owned(count)
            .map_err(|_| Reason::DiscoveryUnavailable)?;
        let bytes = Arc::clone(&self.bytes)
            .try_acquire_many_owned(u32::try_from(bytes).map_err(|_| Reason::InvalidHistory)?)
            .map_err(|_| Reason::DiscoveryUnavailable)?;
        Ok(Arc::new(FetchPermit {
            _count: count,
            _bytes: bytes,
        }))
    }
    fn can_admit_friend(&self) -> bool {
        self.count.available_permits() >= 2
            && self.bytes.available_permits() >= FRIEND_RESPONSE_BYTES
    }
}
const FRIEND_RESPONSE_BYTES: usize = hub_net::friend_recovery::MAX_FRIEND_RECOVERY_BYTES
    + hub_core::account_backup::MAX_ACCOUNT_BACKUP_BYTES;

/// Gathers complete sources, closes transport, then invokes the bounded root writer.
pub(super) async fn restore(input: Attempt<'_>) -> Result<(), Reason> {
    let Attempt {
        app,
        keys,
        status,
        mode,
        owner,
        cancel,
        sender,
        transport,
        router,
        listened,
    } = input;
    set_phase(app, owner, cancel, sender, status, Phase::FetchingHistory)?;
    app.account_restore
        .freshness_uncertain
        .store(true, Ordering::Release);
    let floor_identity = crate::run_store_work(|| {
        app.store()
            .account_backup_adoptions()
            .restore_identity(status.account_id)
    })
    .map_err(|_| Reason::MailboxUnavailable)?;
    let evidence_owner = crate::account_restore::mailbox::RecoveryOwner {
        app,
        generation: owner,
        cancel,
    };
    crate::run_store_work(|| {
        crate::account_restore::mailbox::flush_record_anchors(
            evidence_owner,
            status.account_id,
            floor_identity,
        )
    })?;
    // RT-2 (fix 5): whatever the network says, this account's later grants and locators are
    // of a new seal epoch no grant issued before the restore opens.
    crate::account_restore::friends::continue_after_words_restore(app, None);
    // An earlier attempt's locator is not this one's.
    *app.account_restore
        .locator
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    let endpoint = hub_net::EndpointConfig::new(
        crate::local_device::iroh_secret(keys.device.iroh_endpoint_secret()),
        mode,
    )
    .bind()
    .await
    .map_err(|_| Reason::DiscoveryUnavailable)?;
    *transport.lock().unwrap_or_else(PoisonError::into_inner) = Some(endpoint.clone());
    let nonce = keys.nonce;
    let mut request_id = [0; 16];
    OsEntropy
        .fill(&mut request_id)
        .map_err(|_| Reason::InvalidHistory)?;
    // P-ACCOUNT-BACKUP restore locators: everything friends need to find and prove
    // themselves to this restore comes from the recovery words.
    let secrets = Arc::new(
        keys.root
            .restore_rendezvous()
            .map_err(|_| Reason::InvalidHistory)?,
    );
    let (handler, mut candidates) = crate::account_restore::friends::RendezvousHandler::new(
        nonce,
        status.endpoint_id,
        Arc::clone(&secrets),
    );
    let current_candidate = handler.clone();
    let gate = handler.clone();
    // The restored device's own endpoint key serves only the rendezvous until the restore
    // ends; friends dialing it on anything else are told "not now", never "lacks it" (D7).
    let listener = hub_net::HubRouterBuilder::new(endpoint.clone())
        .accept_handler(hub_net::HubProtocol::RestoreRendezvous, handler)
        .map_err(|_| Reason::DiscoveryUnavailable)?
        .decline_unserved_protocols()
        .spawn()
        .map_err(|_| Reason::DiscoveryUnavailable)?;
    *router.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener);
    // The listener and locator share this restore attempt. Friend histories can
    // contribute revocations while encrypted mailbox records are still arriving.
    let registry = crate::account_restore::friends::locator_registry(app, &endpoint, mode);
    let mut listen_until = None;
    // A known friend can answer while an unreachable hosted endpoint is
    // still dialing. Candidate processing must not wait behind that dial.
    // Both sources retain their independent proof/endpoints and bounds.
    // #32: a restore always looks for its trusted friends' backup offers, not only once the
    // mailbox failed: the locator goes out at once, beside the mailbox read, and the search
    // after Ready keeps looking (`super::backup_search`).
    let mut early_locator = registry.clone().map(|registry| {
        let (secrets, endpoint, status) = (Arc::clone(&secrets), endpoint.clone(), status.clone());
        tokio::spawn(async move {
            publish_locator(
                registry.as_ref(),
                &secrets,
                &endpoint,
                (status.account_id, status.endpoint_id),
                nonce,
                RESTORE_LOCATOR_LIFETIME_MS,
                None,
                Some(gate.seal_gate()),
            )
            .await
        })
    });
    let fetched = {
        let account = status.account_id;
        let budget = FetchBudget::new();
        let mailbox_permit =
            budget.admit(1, hub_net::friend_recovery::MAX_FRIEND_RECOVERY_BYTES)?;
        // A4/C4b: the account's sibling locator is read beside the mailbox: its recovery heads
        // refuse an old record a mailbox replays, and its sibling is the first dial after Ready.
        let locator_keys = secrets.sibling_locator_keys();
        let locator_registry = registry.clone();
        let locator_result = std::sync::OnceLock::new();
        let mailbox_read = async {
            let _permit = mailbox_permit;
            let locator = async {
                let read = match locator_registry.as_ref() {
                    Some(registry) => {
                        crate::account_restore::sibling_locator::restore_verified(
                            app,
                            registry.as_ref(),
                            &locator_keys,
                            floor_identity,
                            Some(evidence_owner),
                        )
                        .await
                    }
                    None => Default::default(),
                };
                if read.incomplete {
                    app.account_restore
                        .freshness_uncertain
                        .store(true, Ordering::Release);
                }
                let _ = locator_result.set(read);
            };
            let (stores, ()) = tokio::join!(
                crate::account_restore::mailbox::source_ids(app, account),
                locator
            );
            let deadline = tokio::time::Instant::now() + FRIEND_HISTORY_GRACE;
            crate::account_restore::mailbox::gather_with_floors(
                app,
                keys,
                &endpoint,
                &stores?,
                floor_identity,
                deadline,
                Some(evidence_owner),
            )
            .await
        };
        tokio::pin!(mailbox_read);
        let mut active = tokio::task::JoinSet::new();
        // #7: a friend's backup copy is fetched beside its history, never ahead of it, and
        // is not aborted with the history reads.
        let mut backups = tokio::task::JoinSet::new();
        let mut mailbox_error = None;
        let mut mailbox_done = false;
        let mut mailbox_result: Option<crate::account_restore::mailbox::GatheredMailboxRecovery> =
            None;
        let mut fallback_end = None;
        let mut candidates_closed = false;
        let mut histories = Vec::new();
        let mut grace_end = None;
        // #179 "Start empty": once a complete source is in hand and no friend read is still in
        // flight, the windows that only wait for more answers end. Without one it waits on.
        let mut start_empty = app.account_restore.start_empty.subscribe();
        let result = loop {
            let complete = mailbox_result
                .as_ref()
                .is_some_and(|source| !source.candidates.is_empty())
                || !histories.is_empty();
            if (candidates_closed || (*start_empty.borrow() && complete))
                && active.is_empty()
                && mailbox_done
            {
                break Ok(words_install::gathered(
                    mailbox_result,
                    histories,
                    mailbox_error,
                ));
            }
            let end = grace_end.or(fallback_end);
            tokio::select! {
                // Complete reached sources contribute together; a fast mailbox
                // cannot bypass a friend's already fetched revocation evidence.
                result = &mut mailbox_read, if !mailbox_done => {
                    mailbox_done = true;
                    match result {
                        Ok(source) => {
                            mailbox_error = source.uncertainty();
                            let complete = !source.candidates.is_empty();
                            mailbox_result = Some(source);
                            let now = tokio::time::Instant::now();
                            if complete {
                                grace_end = Some(now + FRIEND_HISTORY_GRACE);
                            } else {
                                let soonest = now + FRIEND_FALLBACK_WINDOW;
                                fallback_end = Some(listen_until.map_or(soonest,
                                    |until: tokio::time::Instant| until.max(soonest)));
                            }
                        }
                        Err(error) => {
                            mailbox_error = Some(error);
                            let soonest = tokio::time::Instant::now() + FRIEND_FALLBACK_WINDOW;
                            fallback_end = Some(listen_until.map_or(soonest,
                                |until: tokio::time::Instant| until.max(soonest)));
                        }
                    }
                },
                // #8: the locator the attempt published at its start is the one friends
                // look up; the listener then stays open for its lifetime.
                published = async {
                    match early_locator.as_mut() {
                        Some(task) => task.await.ok().flatten(),
                        None => std::future::pending().await,
                    }
                },
                if early_locator.is_some() => {
                    early_locator = None;
                    // The restored account continues in the epoch after the one its friends
                    // are on, so its own later grants never fall back to one a former friend
                    // can read.
                    if let Some((_, generation)) = published {
                        crate::account_restore::friends::continue_after_words_restore(
                            app,
                            Some(generation),
                        );
                        // Cross-machine rank 20/38: a friend that read this locator may
                        // answer after Ready; the search then continues it.
                        app.remember_restore_locator_seal(
                            crate::account_restore::backup_search::RestoreLocatorSeal {
                                account: status.account_id,
                                nonce,
                                generation,
                            },
                        );
                    }
                    listen_until = published.map(|(until, _)| until);
                    if let (Some(end), Some(until)) = (fallback_end.as_mut(), listen_until) {
                        *end = (*end).max(until);
                    }
                },
                candidate = candidates.recv(),
                if !candidates_closed
                    && histories.len() + active.len() < 8
                    && budget.can_admit_friend() =>
                {
                    let Some((candidate, holder)) = candidate else {
                        candidates_closed = true;
                        continue;
                    };
                    let candidate = current_candidate
                        .current(holder)
                        .unwrap_or(candidate);
                    // REC-11: a proven friend is re-linked once the account network runs and
                    // the person keeps it (RT-2 fix 3).
                    app.account_restore
                        .proven_holders
                        .note(app.store().data_dir(), candidate.clone(), holder);
                    // RT-12: the grant it answers under may name a newer backup than it holds.
                    if let Some(version) = current_candidate.newest_backup()
                        && let Err(error) = crate::run_store_work(|| {
                            crate::account_restore::mailbox::recovery_write(Some(evidence_owner), || {
                                app.account_restore.backup_anchor.raise(app.store(), status.account_id, version)
                                    .or_else(|_| app.account_restore.backup_anchor.retry_discovery(app.store(), status.account_id))
                                    .map_err(|_| Reason::MailboxUnavailable)
                            })
                        })
                    {
                        tracing::warn!(?error, "restore: could not save the friend backup anchor");
                        break Err(Reason::MailboxUnavailable);
                    }
                    // One pair owns two transport slots and both response bounds until
                    // its last child completes or is aborted and joined. A failed history
                    // cannot free admission while its backup still receives bytes.
                    let permit = budget.admit(2, FRIEND_RESPONSE_BYTES)?;
                    let backup_permit = Arc::clone(&permit);
                    let body = RecoveryReadUnsigned {
                        version: WireVersion::new(),
                        request_id,
                        account_id: status.account_id,
                        service_endpoint_id: IrohEndpointId::from_bytes(
                            *candidate.id.as_bytes(),
                        ),
                        claimant_endpoint_id: status.endpoint_id,
                        nonce,
                        expected: None,
                        after: None,
                        limit: 512,
                        ext: hub_core::friend_recovery::RecoveryReadExt {
                            expires_at_ms: Some(
                                hub_core::time::unix_now_ms_saturating()
                                    + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
                            ),
                            ..Default::default()
                        },
                    };
                    let signed = keys
                        .root
                        .root()
                        .sign_friend_recovery_read(body)
                        .map_err(|_| Reason::InvalidHistory)?;
                    let endpoint = endpoint.clone();
                    let (backup_app, backup_keys, claimant) =
                        (Arc::clone(app), Arc::clone(keys), status.endpoint_id);
                    // P-ACCOUNT-BACKUP: the same friend may hold this account's backup; a
                    // verified copy waits in the adoption journal.
                    let (backup_endpoint, backup_candidate) =
                        (endpoint.clone(), candidate.clone());
                    backups.spawn(async move {
                        let _permit = backup_permit;
                        let _ = tokio::time::timeout(FRIEND_FETCH_TIMEOUT, async {
                            // Retry a failed durable receive on the same route within
                            // the original deadline and permit.
                            let mut delays = crate::account_restore::backup_search::RETRIEVE_RETRY_DELAYS.iter();
                            loop {
                                let result = crate::account_backup_buddies::retrieve_backup_for_restore(
                                    &backup_app, &backup_endpoint, backup_candidate.clone(),
                                    backup_keys.root.root(), claimant,
                                ).await;
                                if result != crate::account_backup_buddies::RetrieveOutcome::Failed {
                                    break;
                                }
                                let Some(delay) = delays.next() else { break };
                                tokio::time::sleep(*delay).await;
                            }
                        }).await;
                    });
                    active.spawn(async move {
                        let _permit = permit;
                        tokio::time::timeout(
                            FRIEND_FETCH_TIMEOUT,
                            FriendRecoveryClient::new().fetch_recovery_closure(
                                &endpoint,
                                candidate,
                                &signed,
                            ),
                        )
                        .await
                        .unwrap_or(Err(RecoveryReadError::Unavailable))
                    });
                },
                _ = backups.join_next(), if !backups.is_empty() => {},
                Ok(()) = start_empty.changed() => {},
                result = active.join_next(), if !active.is_empty() => {
                    match result {
                        Some(Ok(Ok(history))) => {
                            match history_scope(status.account_id, &history) {
                                Some(_) => {
                                    histories.push(history);
                                    if grace_end.is_none() {
                                        let now = tokio::time::Instant::now();
                                        let mut until = now + FRIEND_HISTORY_GRACE;
                                        if let Some(listen) = listen_until {
                                            until = until.min(listen.max(now));
                                        }
                                        grace_end = Some(until);
                                    }
                                }
                                None => tracing::debug!(
                                    "friend recovery history is not this account's"
                                ),
                            }
                        }
                        Some(Ok(Err(error))) => {
                            tracing::debug!(?error, "friend recovery history was not usable")
                        }
                        _ => {}
                    }
                },
                _ = async move {
                    match end {
                        Some(until) => tokio::time::sleep_until(until).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    *listened = listen_until.is_some();
                    // Close discovery and let the finite reads already in flight
                    // return their completed evidence.
                    candidates_closed = true;
                    grace_end = None;
                    fallback_end = None;
                },
            }
        };
        active.abort_all();
        while active.join_next().await.is_some() {}
        // The endpoint closes next: a backup copy still coming gets a short while, and the
        // backup search after Ready finds one cut here. "Start empty" does not wait for it.
        if !app.account_restore_start_empty_requested() {
            let _ = tokio::time::timeout(BACKUP_DRAIN, async {
                while backups.join_next().await.is_some() {}
            })
            .await;
        }
        backups.abort_all();
        while backups.join_next().await.is_some() {}
        // The final pass can find a checkpoint published during gathering. It
        // uses the same binding and any heads the first pass saved.
        match result {
            Ok(mut sources) => {
                if let Some(locator) = locator_result.get() {
                    sources.reread_incomplete |= locator.incomplete;
                }
                let deadline = tokio::time::Instant::now() + MAILBOX_REREAD;
                let stores = match &sources.mailbox {
                    Some(first) => Ok(first.stores.clone()),
                    None => tokio::time::timeout_at(
                        deadline,
                        crate::account_restore::mailbox::source_ids(app, account),
                    )
                    .await
                    .unwrap_or(Err(Reason::MailboxUnavailable)),
                };
                match stores {
                    Ok(stores) => match crate::account_restore::mailbox::gather_with_floors(
                        app,
                        keys,
                        &endpoint,
                        &stores,
                        floor_identity,
                        deadline,
                        Some(evidence_owner),
                    )
                    .await
                    {
                        Ok(fresh) => sources.reread = Some(fresh),
                        Err(_) => sources.reread_incomplete = true,
                    },
                    Err(_) => sources.reread_incomplete = true,
                }
                Ok(sources)
            }
            other => other,
        }
    }; // Dropping the losing read settles its owned request lease first.
    if let Some(early_locator) = early_locator {
        early_locator.abort();
    }
    let listener = router.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(listener) = listener {
        let _ = listener.shutdown().await;
    }
    app.mailbox_resources.close_from(endpoint.id());
    endpoint.close().await;
    transport
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let sources = fetched?;
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    let finalized = words_install::finish(
        Arc::clone(app),
        Arc::clone(keys),
        words_install::Commit {
            status: status.clone(),
            sources,
            floor_identity,
            owner,
            cancel: cancel.clone(),
            sender: sender.clone(),
        },
    )
    .await?;
    *status = finalized.status;
    if !owned(app, owner, cancel) {
        return Err(Reason::ActivationFailed);
    }
    set_phase(app, owner, cancel, sender, status, Phase::Activating)?;
    Ok(())
}

/// Cheap account scope filter only. Full root/governance verification and union
/// run in the bounded words-install worker before any activation effect.
fn history_scope(
    account: hub_core::ids::AccountId,
    fetched: &hub_net::friend_recovery::FetchedRecoveryClosure,
) -> Option<()> {
    (fetched.snapshot().account_id == account).then_some(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_histories_do_not_admit_more_slow_backups() {
        let budget = FetchBudget::new();
        let mut backups = tokio::task::JoinSet::new();
        for _ in 0..2 {
            let history = budget.admit(2, FRIEND_RESPONSE_BYTES).unwrap();
            let backup = Arc::clone(&history);
            let (entered, waiting) = tokio::sync::oneshot::channel();
            backups.spawn(async move {
                let _permit = backup;
                let _ = entered.send(());
                std::future::pending::<()>().await;
            });
            waiting.await.unwrap();
            drop(history); // history failed immediately
        }
        assert!(!budget.can_admit_friend());
        assert_eq!(budget.count.available_permits(), 0);
        assert_eq!(
            budget.bytes.available_permits(),
            4 * hub_net::friend_recovery::MAX_FRIEND_RECOVERY_BYTES - 2 * FRIEND_RESPONSE_BYTES
        );
        backups.abort_all();
        while backups.join_next().await.is_some() {}
        assert!(budget.can_admit_friend());
        assert_eq!(budget.count.available_permits(), 4);
        assert_eq!(
            budget.bytes.available_permits(),
            4 * hub_net::friend_recovery::MAX_FRIEND_RECOVERY_BYTES
        );
    }
}
