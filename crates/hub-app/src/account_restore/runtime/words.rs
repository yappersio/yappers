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

/// Existing restore-owner resources borrowed for one finite gathering opportunity.
pub(super) struct Opportunity<'a> {
    /// Existing application and shared mailbox resources.
    pub(super) app: &'a Arc<crate::HubApp>,
    /// Already opened root/device journal credentials.
    pub(super) keys: &'a Arc<RestoreCredentials>,
    /// Pending journal progress; no phase implies remote freshness.
    pub(super) status: &'a mut hub_store::AccountRestoreJournalStatus,
    /// Existing privacy transport policy for this temporary restore endpoint.
    pub(super) mode: EndpointMode,
    /// Existing cancellation owner generation.
    pub(super) owner: u64,
    /// Existing owner cancellation fence.
    pub(super) cancel: &'a CancellationToken,
    /// Existing local progress notifications.
    pub(super) sender: &'a watch::Sender<AccountRestoreStatus>,
    /// Endpoint tracked by the existing runtime shutdown owner.
    pub(super) transport: &'a Arc<Mutex<Option<IrohEndpoint>>>,
    /// Rendezvous router tracked by the same shutdown owner.
    pub(super) router: &'a Arc<Mutex<Option<hub_net::HubRouter>>>,
    /// Whether this pass already waited through its locator window.
    pub(super) listened: &'a mut bool,
}

/// Gathers complete sources, closes transport, then invokes the bounded root writer.
pub(super) async fn restore(input: Opportunity<'_>) -> Result<(), Reason> {
    let Opportunity {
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
                mode,
                (status.account_id, status.endpoint_id),
                nonce,
                RESTORE_LOCATOR_LIFETIME_MS,
            )
            .await
        })
    });
    let fetched = {
        let account = status.account_id;
        let mailbox_read = async {
            let stores = crate::account_restore::mailbox::source_ids(app, account).await?;
            crate::account_restore::mailbox::gather(app, keys, &endpoint, &stores).await
        };
        tokio::pin!(mailbox_read);
        let mut active = tokio::task::JoinSet::new();
        // #7: a friend's backup copy is fetched beside its history, never ahead of it, and
        // is not aborted with the history reads.
        let mut backups = tokio::task::JoinSet::new();
        let mut mailbox_error = None;
        let mut mailbox_done = false;
        let mut mailbox_result = None;
        let mut fallback_end = None;
        let mut candidates_closed = false;
        let mut histories = Vec::new();
        let mut grace_end = None;
        let result = loop {
            if candidates_closed && active.is_empty() && mailbox_done {
                break words_install::gathered(mailbox_result, histories, mailbox_error);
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
                    listen_until = published;
                    if let (Some(end), Some(until)) = (fallback_end.as_mut(), listen_until) {
                        *end = (*end).max(until);
                    }
                },
                candidate = candidates.recv(),
                if !candidates_closed
                    && histories.len() + active.len() < 8
                    && active.len() + usize::from(!mailbox_done) < 4 =>
                {
                    let Some((candidate, _holder)) = candidate else {
                        candidates_closed = true;
                        continue;
                    };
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
                        ext: Default::default(),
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
                        let _ = tokio::time::timeout(
                            FRIEND_FETCH_TIMEOUT,
                            crate::account_backup_buddies::retrieve_backup_for_restore(
                                &backup_app,
                                &backup_endpoint,
                                backup_candidate,
                                backup_keys.root.root(),
                                claimant,
                            ),
                        )
                        .await;
                    });
                    active.spawn(async move {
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
                    break words_install::gathered(mailbox_result, histories, mailbox_error);
                },
            }
        };
        active.abort_all();
        while active.join_next().await.is_some() {}
        // The endpoint closes next: a backup copy still coming gets a short while, and the
        // backup search after Ready finds one cut here.
        let _ = tokio::time::timeout(BACKUP_DRAIN, async {
            while backups.join_next().await.is_some() {}
        })
        .await;
        backups.abort_all();
        while backups.join_next().await.is_some() {}
        result
    }; // Dropping the losing read settles its owned request lease first.
    if let Some(early_locator) = early_locator {
        early_locator.abort();
    }
    let listener = router.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(listener) = listener {
        let _ = listener.shutdown().await;
    }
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
