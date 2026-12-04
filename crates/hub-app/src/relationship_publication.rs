use hub_core::{
    ids::{AccountId, PacketId},
    relationship::SignedRelationshipEvent,
    relationship_proof::RelationshipProofCarrierError,
    relationship_publication::{RelationshipPublication, RelationshipPublicationState},
    relationship_store::RelationshipPeerHoldReason,
};
use hub_store::{
    AccountViewCheckpointStoreError, MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS,
    PeerGovernanceSnapshot, PublishedRelationshipPublication, RelationshipStoreError,
    StagedRelationshipPublication, Store,
};
use hub_viewbase::{
    CompleteGovernanceError, ManifestCatalog, ManifestCatalogError, RelationshipDocumentBaseline,
    RelationshipDocumentError, RelationshipLaneInput, RelationshipLaneReduceError,
    RelationshipLaneReduction, RelationshipLaneSelector, prepare_relationship_document_publication,
    reduce_relationship_lane, validate_complete_governance,
};

use crate::account_view_publication::{
    AccountViewPublicationError, prepare_account_view_publication, prepare_rebuilt_account_view,
};

const MAX_RECONCILE_RACE_RETRIES: usize = 3;
/// F9: a marker waiting on peer governance ends with a hold only after this many completed
/// online refresh attempts for its peer ...
const WAITING_HOLD_COMPLETED_REFRESHES: u32 = 3;
/// ... and this long since it first waited.
const WAITING_HOLD_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
pub const ACTIVATION_RECOVERY_PAGE_LIMIT: usize = 32;
pub const MAX_ACTIVATION_RECOVERY_PAGES: usize = 4;
pub const MAX_ACTIVATION_RECOVERY_MARKERS: usize =
    ACTIVATION_RECOVERY_PAGE_LIMIT * MAX_ACTIVATION_RECOVERY_PAGES;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationshipPublicationActivationRecoveryReport {
    pub pages: usize,
    pub markers: usize,
    pub completed: usize,
    pub terminal: usize,
    /// Markers left for the full network: only it can bring their peer's governance (AP-4).
    pub deferred: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum RelationshipPublicationActivationRecoveryError {
    #[error("relationship publication activation recovery owner is unavailable")]
    OwnerUnavailable,
    #[error(
        "relationship publication activation recovery is already running for marker {packet_id:?}"
    )]
    RecoveryInProgress { packet_id: PacketId },
    #[error("relationship publication marker {packet_id:?} appeared during account activation")]
    MarkerAppeared { packet_id: PacketId },
    #[error("relationship publication marker {packet_id:?} remained after bounded recovery")]
    UnresolvedMarker { packet_id: PacketId },
    #[error("relationship publication activation recovery page failed: {0}")]
    Page(#[source] Box<RelationshipStoreError>),
    #[error("relationship publication activation recovery deferred marker {packet_id:?}: {error}")]
    Retryable { packet_id: PacketId, error: String },
    #[error("relationship publication activation recovery rejected marker {packet_id:?}: {error}")]
    Fatal { packet_id: PacketId, error: String },
    #[error("relationship publication activation recovery exceeded bounded work")]
    WorkLimitExceeded,
}

impl RelationshipPublicationActivationRecoveryError {
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::RecoveryInProgress { .. }
            | Self::MarkerAppeared { .. }
            | Self::UnresolvedMarker { .. }
            | Self::Retryable { .. }
            | Self::WorkLimitExceeded => true,
            Self::Page(error) => relationship_store_retryable(error),
            Self::OwnerUnavailable | Self::Fatal { .. } => false,
        }
    }
}

pub(crate) fn recover_pending_for_activation(
    app: &crate::HubApp,
    local_account: AccountId,
) -> Result<
    RelationshipPublicationActivationRecoveryReport,
    RelationshipPublicationActivationRecoveryError,
> {
    let store = app.store();
    let recovery = RelationshipPublicationRecovery::new(app);
    let mut report = RelationshipPublicationActivationRecoveryReport::default();
    let mut waiting = std::collections::BTreeSet::new();
    let mut cursor = None;
    loop {
        if report.pages >= MAX_ACTIVATION_RECOVERY_PAGES {
            return Err(RelationshipPublicationActivationRecoveryError::WorkLimitExceeded);
        }
        let page = store
            .relationships()
            .page_publications(local_account, cursor, ACTIVATION_RECOVERY_PAGE_LIMIT)
            .map_err(|error| {
                RelationshipPublicationActivationRecoveryError::Page(Box::new(error))
            })?;
        report.pages += 1;
        for record in page.records {
            report.markers = report
                .markers
                .checked_add(1)
                .filter(|count| *count <= MAX_ACTIVATION_RECOVERY_MARKERS)
                .ok_or(RelationshipPublicationActivationRecoveryError::WorkLimitExceeded)?;
            match recovery.reconcile_one_disposition_offline(local_account, record.packet_id) {
                RelationshipPublicationRecoveryDisposition::Completed(_) => {
                    report.completed += 1;
                }
                RelationshipPublicationRecoveryDisposition::Terminal(_) => {
                    report.terminal += 1;
                }
                RelationshipPublicationRecoveryDisposition::Retryable(error) => {
                    return Err(RelationshipPublicationActivationRecoveryError::Retryable {
                        packet_id: record.packet_id,
                        error: error.to_string(),
                    });
                }
                // AP-4: only the full network can bring this peer's governance. The marker
                // stays with the publication runtime instead of holding the account.
                RelationshipPublicationRecoveryDisposition::Waiting => {
                    report.deferred += 1;
                    waiting.insert(record.packet_id);
                    if let Err(error) = store.relationships().mark_publication_waiting(
                        local_account,
                        record.packet_id,
                        hub_core::time::unix_now_ms_saturating(),
                    ) {
                        tracing::warn!(
                            packet_id = ?record.packet_id,
                            %error,
                            "relationship publication: the first wait could not be recorded"
                        );
                    }
                }
                // Startup goes on: the marker stays with the publication runtime, and the
                // check below reports it as unresolved, which a start recovers from.
                RelationshipPublicationRecoveryDisposition::Fatal(error) => {
                    tracing::warn!(
                        packet_id = ?record.packet_id,
                        %error,
                        "relationship publication: activation could not recover or end a marker"
                    );
                }
            }
        }
        let Some(next_cursor) = page.next_cursor else {
            // F8: the runtime's record is the one source of truth for which markers may stay
            // for the network. Replace it with exactly this run's waiting markers.
            app.set_network_waiting_publications(local_account, waiting);
            if let Some(packet_id) = first_blocking_for_activation(app, local_account)? {
                return Err(
                    RelationshipPublicationActivationRecoveryError::UnresolvedMarker { packet_id },
                );
            }
            return Ok(report);
        };
        cursor = Some(next_cursor);
    }
}

pub(crate) fn first_pending_for_activation(
    store: &Store,
    local_account: AccountId,
) -> Result<Option<PacketId>, RelationshipPublicationActivationRecoveryError> {
    store
        .relationships()
        .page_publications(local_account, None, 1)
        .map(|page| page.records.first().map(|record| record.packet_id))
        .map_err(|error| RelationshipPublicationActivationRecoveryError::Page(Box::new(error)))
}

/// The first marker activation cannot leave for the network: every marker except the ones the
/// publication runtime recorded as waiting for peer governance (F8).
pub(crate) fn first_blocking_for_activation(
    app: &crate::HubApp,
    local_account: AccountId,
) -> Result<Option<PacketId>, RelationshipPublicationActivationRecoveryError> {
    let waiting = app.network_waiting_publications(local_account);
    let mut cursor = None;
    loop {
        let page = app
            .store()
            .relationships()
            .page_publications(local_account, cursor, ACTIVATION_RECOVERY_PAGE_LIMIT)
            .map_err(|error| {
                RelationshipPublicationActivationRecoveryError::Page(Box::new(error))
            })?;
        for record in &page.records {
            if !waiting.contains(&record.packet_id) {
                return Ok(Some(record.packet_id));
            }
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(None),
        }
    }
}

pub(crate) struct RelationshipPublicationRecovery<'app> {
    app: &'app crate::HubApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelationshipPublicationRecoveryOutcome {
    StagedCompleted,
    PublishedCompleted,
    TerminalHoldInstalled,
    AlreadyReconciled,
}

#[derive(Debug)]
pub(crate) enum RelationshipPublicationRecoveryDisposition {
    Completed(RelationshipPublicationRecoveryOutcome),
    Retryable(RelationshipPublicationError),
    Terminal(RelationshipPublicationRecoveryOutcome),
    Fatal(RelationshipPublicationError),
    /// Only the full network can complete this marker: its peer's governance is not stored.
    /// Activation leaves it in place (AP-4).
    Waiting,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RelationshipPublicationRecoveryPage {
    pub(crate) scanned: usize,
    pub(crate) staged_completed: usize,
    pub(crate) published_completed: usize,
    pub(crate) terminal_holds: usize,
    pub(crate) already_reconciled: usize,
    pub(crate) next_cursor: Option<PacketId>,
}

impl<'app> RelationshipPublicationRecovery<'app> {
    pub(crate) const fn new(app: &'app crate::HubApp) -> Self {
        Self { app }
    }

    pub(crate) fn reconcile_one(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<RelationshipPublicationRecoveryOutcome, RelationshipPublicationError> {
        for _ in 0..MAX_RECONCILE_RACE_RETRIES {
            match self.reconcile_once(local_account, packet_id) {
                Err(error) if error.is_publication_race() => continue,
                Ok(outcome) => return Ok(outcome),
                Err(error) => return Err(error),
            }
        }
        Err(RelationshipPublicationError::PublicationChanged)
    }

    pub(crate) fn reconcile_one_disposition(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> RelationshipPublicationRecoveryDisposition {
        self.reconcile_one_disposition_with_hold(local_account, packet_id, true)
    }

    /// The online disposition, or without F9's waiting bound when only recovery runs.
    fn reconcile_one_disposition_with_hold(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
        allow_waiting_hold: bool,
    ) -> RelationshipPublicationRecoveryDisposition {
        match self.reconcile_one(local_account, packet_id) {
            Ok(outcome @ RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled) => {
                RelationshipPublicationRecoveryDisposition::Terminal(outcome)
            }
            Ok(outcome) => RelationshipPublicationRecoveryDisposition::Completed(outcome),
            Err(error) if error.is_retryable() => {
                // F9: a marker that has waited seven days while at least three online refreshes
                // for its peer completed still lacks governance. End it with the existing hold.
                if allow_waiting_hold
                    && matches!(
                        error,
                        RelationshipPublicationError::PeerGovernanceUnavailable
                    )
                    && self.waiting_hold_rule_met(local_account, packet_id)
                    && let Ok(Some(outcome)) = self.end_with_hold(local_account, packet_id)
                {
                    tracing::warn!(
                        ?packet_id,
                        "relationship publication: a waiting marker reached its refresh and time bound; the marker ended with a hold"
                    );
                    return match outcome {
                        RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled => {
                            RelationshipPublicationRecoveryDisposition::Terminal(outcome)
                        }
                        _ => RelationshipPublicationRecoveryDisposition::Completed(outcome),
                    };
                }
                RelationshipPublicationRecoveryDisposition::Retryable(error)
            }
            // A marker that can never complete would hold its gate, and so every friend
            // operation and the next start, for good: it ends with a hold as a terminal one
            // does. Only when even that fails (the local store) does it stay fatal.
            Err(error) => match self.end_with_hold(local_account, packet_id) {
                Ok(Some(outcome)) => {
                    tracing::warn!(
                        ?packet_id,
                        %error,
                        "relationship publication: recovery failed for good; the marker ended                          with a hold"
                    );
                    match outcome {
                        RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled => {
                            RelationshipPublicationRecoveryDisposition::Terminal(outcome)
                        }
                        _ => RelationshipPublicationRecoveryDisposition::Completed(outcome),
                    }
                }
                Ok(None) | Err(_) => RelationshipPublicationRecoveryDisposition::Fatal(error),
            },
        }
    }

    /// F9: both bounds hold: at least [`WAITING_HOLD_COMPLETED_REFRESHES`] completed online
    /// refreshes for the peer since the marker first waited, and [`WAITING_HOLD_MS`] since then.
    fn waiting_hold_rule_met(&self, local_account: AccountId, packet_id: PacketId) -> bool {
        let Ok(Some((first_waited_at_ms, completed_refresh_attempts))) = self
            .app
            .store()
            .relationships()
            .publication_waiting(local_account, packet_id)
        else {
            return false;
        };
        completed_refresh_attempts >= WAITING_HOLD_COMPLETED_REFRESHES
            && hub_core::time::unix_now_ms_saturating().saturating_sub(first_waited_at_ms)
                >= WAITING_HOLD_MS
    }

    /// [`Self::reconcile_one_disposition`] where no network runs: the desktop's recovery
    /// before the account activates (AP-4, T8). A marker waiting on its peer's governance waits
    /// for a refresh only the network brings, so it is left in place and activation goes on; it
    /// completes when the full network has brought the governance, and only a marker the online
    /// path rejects ends with a hold. An interrupted refresh of that peer is local and is
    /// aborted, which reopens the governance it held, and the marker is tried again.
    pub(crate) fn reconcile_one_disposition_offline(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> RelationshipPublicationRecoveryDisposition {
        let waits_on_peer = |disposition: &RelationshipPublicationRecoveryDisposition| {
            matches!(
                disposition,
                RelationshipPublicationRecoveryDisposition::Retryable(
                    RelationshipPublicationError::PeerGovernanceUnavailable
                )
            )
        };
        let disposition = self.reconcile_one_disposition_with_hold(local_account, packet_id, false);
        if !waits_on_peer(&disposition) {
            return disposition;
        }
        match self.abort_peer_refresh(local_account, packet_id) {
            Ok(true) => {
                let disposition =
                    self.reconcile_one_disposition_with_hold(local_account, packet_id, false);
                if !waits_on_peer(&disposition) {
                    return disposition;
                }
            }
            Ok(false) => {}
            Err(error) => return RelationshipPublicationRecoveryDisposition::Fatal(error),
        }
        // T8: no network runs, so the peer's governance cannot come now. The marker stays
        // for the full network; holding it here would lose the interrupted friend action.
        RelationshipPublicationRecoveryDisposition::Waiting
    }

    /// Aborts an interrupted governance refresh of `packet_id`'s staged peer; whether one was.
    fn abort_peer_refresh(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<bool, RelationshipPublicationError> {
        let Some(staged) = self
            .app
            .store()
            .relationships()
            .load_staged_publication(local_account, packet_id)?
        else {
            return Ok(false);
        };
        let peer = staged.staging.relationship_descriptor.peer_account;
        let refreshes = self.app.store().peer_governance_refresh();
        let Some(marker) = refreshes
            .marker(local_account, peer)
            .map_err(|_| RelationshipPublicationError::PeerGovernanceUnavailable)?
        else {
            return Ok(false);
        };
        refreshes
            .abort(local_account, peer, marker.request.request_id)
            .map_err(|_| RelationshipPublicationError::PeerGovernanceUnavailable)
    }

    /// Ends `packet_id`'s marker, staged or published, with a hold; `None` when it is gone.
    fn end_with_hold(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<Option<RelationshipPublicationRecoveryOutcome>, RelationshipPublicationError> {
        let store = self.app.store();
        let relationships = store.relationships();
        let (marker, peer) = match publication_state(store, local_account, packet_id)? {
            Some(RelationshipPublicationState::STAGED) => {
                let Some(staged) =
                    relationships.load_staged_publication(local_account, packet_id)?
                else {
                    return Ok(None);
                };
                let peer = staged.staging.relationship_descriptor.peer_account;
                (staged.marker, peer)
            }
            Some(RelationshipPublicationState::PUBLISHED) => {
                let Some(published) =
                    relationships.load_published_publication(local_account, packet_id)?
                else {
                    return Ok(None);
                };
                let peer = published.document.descriptor.id_body.peer_account;
                (published.marker, peer)
            }
            _ => return Ok(None),
        };
        terminate_with_hold(self.app, &marker, peer).map(Some)
    }

    pub(crate) fn reconcile_page(
        &self,
        local_account: AccountId,
        after: Option<PacketId>,
        limit: usize,
    ) -> Result<RelationshipPublicationRecoveryPage, RelationshipPublicationError> {
        let page =
            self.app
                .store()
                .relationships()
                .page_publications(local_account, after, limit)?;
        let mut report = RelationshipPublicationRecoveryPage {
            scanned: page.records.len(),
            next_cursor: page.next_cursor,
            ..RelationshipPublicationRecoveryPage::default()
        };
        for record in page.records {
            match self.reconcile_one(local_account, record.packet_id)? {
                RelationshipPublicationRecoveryOutcome::StagedCompleted => {
                    report.staged_completed += 1;
                }
                RelationshipPublicationRecoveryOutcome::PublishedCompleted => {
                    report.published_completed += 1;
                }
                RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled => {
                    report.terminal_holds += 1;
                }
                RelationshipPublicationRecoveryOutcome::AlreadyReconciled => {
                    report.already_reconciled += 1;
                }
            }
        }
        Ok(report)
    }

    fn reconcile_once(
        &self,
        local_account: AccountId,
        packet_id: PacketId,
    ) -> Result<RelationshipPublicationRecoveryOutcome, RelationshipPublicationError> {
        let store = self.app.store();
        match publication_state(store, local_account, packet_id)? {
            Some(RelationshipPublicationState::STAGED) => {
                let candidate = match self
                    .app
                    .store()
                    .relationships()
                    .load_staged_publication(local_account, packet_id)
                {
                    Ok(Some(candidate)) => candidate,
                    Ok(None) => return Err(RelationshipPublicationError::PublicationChanged),
                    Err(_error)
                        if publication_state(store, local_account, packet_id)?
                            != Some(RelationshipPublicationState::STAGED) =>
                    {
                        return Err(RelationshipPublicationError::PublicationChanged);
                    }
                    Err(error) => return Err(error.into()),
                };
                self.reconcile_staged(candidate)
            }
            Some(RelationshipPublicationState::PUBLISHED) => {
                let published = finalize_account_view(self.app, local_account, packet_id)?;
                self.app
                    .remember_network_route_projection(published.projection, published.receipt);
                reconcile_peer_retirement(self.app, local_account, published.peer)?;
                self.app
                    .notify_peer_account_state_changed(local_account, published.peer);
                Ok(RelationshipPublicationRecoveryOutcome::PublishedCompleted)
            }
            Some(_) => Err(RelationshipPublicationError::InvalidPublicationState),
            None => {
                let projection = reconcile_rebuilt_checkpoint(store, local_account)?;
                self.app
                    .remember_network_route_projection(projection.0, projection.1);
                Ok(RelationshipPublicationRecoveryOutcome::AlreadyReconciled)
            }
        }
    }

    fn reconcile_staged(
        &self,
        candidate: StagedRelationshipPublication,
    ) -> Result<RelationshipPublicationRecoveryOutcome, RelationshipPublicationError> {
        let store = self.app.store();
        let recovered = match reconstruct_current_lane(store, &candidate) {
            Ok(recovered) => recovered,
            Err(error) if error.is_retryable() => return Err(error),
            Err(error) if error.is_terminal_authority() => {
                return terminate_with_hold(
                    self.app,
                    &candidate.marker,
                    candidate.staging.relationship_descriptor.peer_account,
                );
            }
            Err(error) => return Err(error),
        };
        let publication = staged_document_publication(&candidate)?;
        let growth = staged_growth_admission(self.app, &candidate)?;
        #[cfg(test)]
        crate::friend_test_hooks::reached(
            crate::friend_test_hooks::Keyed::RecoveryAfterGrowthAdmission,
            crate::friend_test_hooks::packet(candidate.marker.packet_id),
            self.app,
        );
        match self
            .app
            .store()
            .relationships()
            .publish_recovered_staged_relationship_with_growth_admission(
                &candidate,
                &recovered.peer_governance,
                &recovered.proof_lane,
                &recovered.lane,
                &publication,
                &growth,
            ) {
            Ok(_) => {
                let published = finalize_account_view(
                    self.app,
                    candidate.marker.local_account,
                    candidate.marker.packet_id,
                )?;
                self.app
                    .remember_network_route_projection(published.projection, published.receipt);
                self.app.notify_peer_account_state_changed(
                    candidate.marker.local_account,
                    published.peer,
                );
                Ok(RelationshipPublicationRecoveryOutcome::StagedCompleted)
            }
            Err(RelationshipStoreError::InvalidStagingAuthority) => terminate_with_hold(
                self.app,
                &candidate.marker,
                candidate.staging.relationship_descriptor.peer_account,
            ),
            Err(error) => Err(error.into()),
        }
    }
}

fn publication_state(
    store: &Store,
    local_account: AccountId,
    packet_id: PacketId,
) -> Result<Option<RelationshipPublicationState>, RelationshipPublicationError> {
    Ok(store
        .relationships()
        .page_publications(
            local_account,
            None,
            MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS,
        )?
        .records
        .into_iter()
        .find(|record| record.packet_id == packet_id)
        .map(|record| record.state))
}

pub(crate) fn publish_staged_relationship(
    app: &crate::HubApp,
    local_account: AccountId,
    packet_id: PacketId,
    verified_lane: &RelationshipLaneReduction,
) -> Result<Option<PublishedRelationshipPublication>, RelationshipPublicationError> {
    let store = app.store();
    let repository = store.relationships();
    let Some(candidate) = repository.load_staged_publication(local_account, packet_id)? else {
        let Some(recovery) = repository.load_published_publication(local_account, packet_id)?
        else {
            return Ok(None);
        };
        let projection = finalize_account_view(app, local_account, packet_id)?;
        app.remember_network_route_projection(projection.projection, projection.receipt);
        reconcile_peer_retirement(
            app,
            local_account,
            recovery.document.descriptor.id_body.peer_account,
        )?;
        let published = PublishedRelationshipPublication {
            marker: recovery.marker,
            document: recovery.document,
        };
        app.notify_peer_account_state_changed(
            local_account,
            published.document.descriptor.id_body.peer_account,
        );
        return Ok(Some(published));
    };
    let publication = staged_document_publication(&candidate)?;
    let growth = staged_growth_admission(app, &candidate)?;
    let published = repository
        .publish_staged_relationship_with_growth_admission(
            &candidate,
            verified_lane,
            &publication,
            &growth,
        )
        .map_err(RelationshipPublicationError::from)?;
    let projection = finalize_account_view(app, local_account, packet_id)?;
    app.remember_network_route_projection(projection.projection, projection.receipt);
    reconcile_peer_retirement(
        app,
        local_account,
        published.document.descriptor.id_body.peer_account,
    )?;
    app.notify_peer_account_state_changed(
        local_account,
        published.document.descriptor.id_body.peer_account,
    );
    Ok(Some(published))
}

/// The relationship document publication `candidate`'s staged records make.
fn staged_document_publication(
    candidate: &StagedRelationshipPublication,
) -> Result<hub_viewbase::ValidatedRelationshipDocumentPublication, RelationshipPublicationError> {
    let baseline = candidate
        .document
        .as_ref()
        .map(|document| RelationshipDocumentBaseline {
            revision: document.revision,
            heads: &document.heads,
            bytes: &document.bytes,
        });
    Ok(prepare_relationship_document_publication(
        candidate.staging.relationship_descriptor.clone(),
        baseline,
        candidate.staging.records.as_slice(),
    )?)
}

/// The growth admission publishing `candidate` needs, from the account's current rows.
fn staged_growth_admission(
    app: &crate::HubApp,
    candidate: &StagedRelationshipPublication,
) -> Result<hub_store::PreparedRelationshipGrowthAdmission, RelationshipPublicationError> {
    let store = app.store();
    let local = candidate.marker.local_account;
    let peer = candidate.staging.relationship_descriptor.peer_account;
    // The account core carries the evidence revision the write checks; the current view's
    // counters answer growth, so no relationship peer's rows are read.
    // It holds its own gate here, so it reads past it.
    let view = app.current_view_within_own_publication(local)?;
    let evidence = store
        .account_views()
        .load_account_evidence_in_read(local)
        .map_err(|error| {
            RelationshipPublicationError::from(AccountViewPublicationError::Store(error))
        })?;
    Ok(store
        .relationships()
        .prepare_growth_admission(&evidence, Some(&view), peer)?)
}

/// A normal peer event pays one derived flag lookup. Full trusted evidence is
/// needed only for a genuinely retired peer whose new public heads supersede
/// its old retirement; unrelated peers never trigger a history reduction.
pub(crate) fn reconcile_peer_retirement(
    app: &crate::HubApp,
    account: AccountId,
    peer: AccountId,
) -> Result<(), RelationshipPublicationError> {
    if !app.store().relationships().peer_is_retired(account, peer)? {
        return Ok(());
    }
    let prepared = prepare_rebuilt_account_view(app.store(), account)?;
    if prepared.checkpoint.retirements().contains_key(&peer) {
        return Ok(());
    }
    let proof = app.store().relationships().prepare_retirement(
        &prepared.evidence,
        &prepared.checkpoint,
        peer,
    )?;
    if matches!(
        app.store().relationships().apply_retirement(&proof)?,
        hub_store::RelationshipRetirementOutcome::Reactivated
    ) {
        let refreshed = prepare_rebuilt_account_view(app.store(), account)?;
        let receipt = app
            .store()
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&refreshed.evidence, &refreshed.checkpoint)?;
        app.remember_network_route_projection(refreshed.checkpoint, receipt);
    }
    Ok(())
}

/// [`reconcile_peer_retirement`] after a write that already committed (a local request or
/// acceptance, a synced relationship document): a failure is logged and left for the pair's
/// next relationship write, never returned over a commit that stands. Until it runs, the pair
/// stays retired here and out of this device's catalog, so its siblings never fetch the new
/// friendship.
pub(crate) fn reconcile_peer_retirement_after_write(
    app: &crate::HubApp,
    account: AccountId,
    peer: AccountId,
) {
    let mut attempts = 0;
    loop {
        attempts += 1;
        match reconcile_peer_retirement(app, account, peer) {
            Ok(()) => return,
            // Another write moved the account evidence between the proof and its apply (the
            // peer's own request publishing beside the acceptance, real-network swarm): read
            // it again rather than leave the pair retired.
            Err(error) if error.is_publication_race() && attempts < RECONCILE_ATTEMPTS => {}
            Err(error) => {
                tracing::warn!(
                    ?error,
                    attempts,
                    "relationship: a re-friended peer's retirement was not reconciled"
                );
                return;
            }
        }
    }
}

/// How often [`reconcile_peer_retirement_after_write`] reads the evidence again after another
/// write raced it.
const RECONCILE_ATTEMPTS: u32 = 4;

fn reconstruct_current_lane(
    store: &Store,
    candidate: &StagedRelationshipPublication,
) -> Result<RecoveredRelationshipLane, RelationshipPublicationError> {
    let staging = &candidate.staging;
    let peer_account = staging.relationship_descriptor.peer_account;
    let snapshot = store
        .peer_governance()
        .snapshot(staging.local_account, peer_account)?
        .ok_or(RelationshipPublicationError::PeerGovernanceUnavailable)?;
    if snapshot.frontier.refresh_required {
        return Err(RelationshipPublicationError::PeerGovernanceUnavailable);
    }
    let governance = validate_complete_governance(peer_account, &snapshot.operations)?;
    let current_manifest = governance.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.seed_from_complete_governance(&current_manifest, &snapshot.operations, &governance)?;

    let target_id = staging.proof.target_event_id()?;
    if target_id != staging.target_event_id {
        return Err(RelationshipPublicationError::TargetMismatch);
    }
    let (events, freeze_openings) = proof_parts(&staging.proof)?;
    let target = events
        .iter()
        .find(|event| event.unsigned.event_id == target_id)
        .ok_or(RelationshipPublicationError::TargetMissing)?;
    let body = &target.unsigned.id_body;
    let selector = RelationshipLaneSelector {
        event_account: body.account_id,
        peer_account: body.peer_account,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    };
    if body.account_id != peer_account
        || body.peer_account != staging.local_account
        || staging.relationship_descriptor.owner_account != staging.local_account
        || staging.relationship_descriptor.peer_account != body.account_id
    {
        return Err(RelationshipPublicationError::SelectorMismatch);
    }
    if catalog.manifest(body.author_manifest_id).is_none() {
        if candidate
            .staging
            .governance
            .as_slice()
            .iter()
            .any(|staged| !snapshot.operations.iter().any(|durable| durable == staged))
        {
            return Err(RelationshipPublicationError::TargetAuthorityChanged);
        }
        let historical_governance =
            validate_complete_governance(peer_account, candidate.staging.governance.as_slice())
                .map_err(|_| RelationshipPublicationError::HistoricalManifestUnavailable)?;
        let historical_manifest = historical_governance
            .authority_snapshot()
            .map_err(|_| RelationshipPublicationError::HistoricalManifestUnavailable)?
            .manifest()
            .clone();
        // Blocker 2, option C: a target naming a manifest below the peer's base checkpoint was
        // carried with checkpoint-rooted evidence, and the lane reducer checks its author against
        // the checkpoint; only a manifest at or above the base enters the catalog.
        let reduction = governance.reduction();
        if historical_manifest.manifest_id == body.author_manifest_id {
            if !reduction.below_base(historical_manifest.id_body.governance_heads.as_slice()) {
                catalog
                    .validate_and_insert_from_trusted_anchor(
                        &historical_manifest,
                        current_manifest.manifest_id,
                    )
                    .map_err(|_| RelationshipPublicationError::TargetAuthorityChanged)?;
            }
        } else if reduction.base_checkpoint.is_none() {
            return Err(RelationshipPublicationError::TargetAuthorityChanged);
        }
    }
    let proof_lane = reduce_relationship_lane(RelationshipLaneInput {
        selector,
        governance: &governance,
        events,
        freeze_openings,
        manifests: &catalog,
    })?;
    // A later packet may have published more of this lane while this marker waited.
    let mut union = events
        .iter()
        .cloned()
        .map(|event| (event.unsigned.event_id, event))
        .collect::<std::collections::BTreeMap<_, _>>();
    if let Some(retained) = store
        .relationships()
        .load_lane_recent(staging.local_account, selector)?
    {
        for event in retained.events {
            if let Some(previous) = union.insert(event.unsigned.event_id, event.clone())
                && previous != event
            {
                return Err(RelationshipPublicationError::TargetMismatch);
            }
        }
    }
    let extends_proof = union.len() > events.len();
    let events = union.into_values().collect::<Vec<_>>();
    for event in &events {
        let anchor = event.unsigned.id_body.author_manifest_id;
        if catalog.manifest(anchor).is_none() {
            let reduction = governance.reduction();
            let manifest = store
                .manifests()
                .get_trusted(peer_account, anchor)
                .map_err(|_| RelationshipPublicationError::PeerGovernanceUnavailable)?
                .filter(|manifest| {
                    !reduction.below_base(manifest.id_body.governance_heads.as_slice())
                });
            match manifest {
                Some(manifest) => catalog.validate_and_insert_from_trusted_anchor(
                    &manifest,
                    current_manifest.manifest_id,
                )?,
                // Below the base checkpoint: the lane reducer checks it against the checkpoint.
                None if reduction.base_checkpoint.is_some() => {}
                None => return Err(RelationshipPublicationError::PeerGovernanceUnavailable),
            }
        }
    }
    let lane = if extends_proof {
        reduce_relationship_lane(RelationshipLaneInput {
            selector,
            governance: &governance,
            events: &events,
            freeze_openings,
            manifests: &catalog,
        })?
    } else {
        proof_lane.clone()
    };
    if !lane
        .accepted()
        .iter()
        .any(|event| event.unsigned.event_id == target_id)
    {
        return Err(RelationshipPublicationError::TargetRejected);
    }
    Ok(RecoveredRelationshipLane {
        peer_governance: snapshot,
        proof_lane,
        lane,
    })
}

struct RecoveredRelationshipLane {
    peer_governance: PeerGovernanceSnapshot,
    proof_lane: RelationshipLaneReduction,
    lane: RelationshipLaneReduction,
}

fn proof_parts(
    proof: &hub_core::relationship_proof::RelationshipLaneProofCarrier,
) -> Result<
    (
        &[SignedRelationshipEvent],
        &[hub_core::relationship_smt::RelationshipLaneFreezeOpening],
    ),
    RelationshipPublicationError,
> {
    if let Some(active) = proof.active.as_ref() {
        Ok((active.events.as_slice(), &[]))
    } else if let Some(frozen) = proof.frozen.as_ref() {
        Ok((frozen.events.as_slice(), frozen.freeze_openings.as_slice()))
    } else {
        Err(RelationshipPublicationError::InvalidProof)
    }
}

fn terminate_with_hold(
    app: &crate::HubApp,
    marker: &RelationshipPublication,
    peer: AccountId,
) -> Result<RelationshipPublicationRecoveryOutcome, RelationshipPublicationError> {
    let store = app.store();
    if store
        .relationships()
        .terminate_publication_with_hold(marker, RelationshipPeerHoldReason::AUTHORITY_CHANGED)?
    {
        // The hold closed the publication's gate.
        app.relationship_publication_settlement.notify();
        let projection = reconcile_rebuilt_checkpoint(store, marker.local_account)?;
        app.remember_network_route_projection(projection.0, projection.1);
        app.notify_peer_account_state_changed(marker.local_account, peer);
        Ok(RelationshipPublicationRecoveryOutcome::TerminalHoldInstalled)
    } else {
        let projection = reconcile_rebuilt_checkpoint(store, marker.local_account)?;
        app.remember_network_route_projection(projection.0, projection.1);
        Ok(RelationshipPublicationRecoveryOutcome::AlreadyReconciled)
    }
}

fn reconcile_rebuilt_checkpoint(
    store: &Store,
    local_account: AccountId,
) -> Result<
    (
        std::sync::Arc<hub_viewbase::ValidatedAccountViewCheckpoint>,
        hub_store::PublishedAccountViewReceipt,
    ),
    RelationshipPublicationError,
> {
    let prepared = prepare_rebuilt_account_view(store, local_account)?;
    let receipt = store
        .account_views()
        .publish_rebuilt_checkpoint_with_receipt(&prepared.evidence, &prepared.checkpoint)?;
    #[cfg(test)]
    crate::account_view_publication::assert_rows_match_oracle(store, local_account);
    Ok((prepared.checkpoint, receipt))
}

struct PublishedRouteProjection {
    projection: std::sync::Arc<hub_viewbase::ValidatedAccountViewCheckpoint>,
    peer: AccountId,
    receipt: hub_store::PublishedAccountViewReceipt,
}

/// Publishes the account view of `packet_id`'s publication, which closes its gate; a friend
/// operation waiting on that gate reads the view again
/// (`crate::relationship_publication_settlement`).
fn finalize_account_view(
    app: &crate::HubApp,
    local_account: AccountId,
    packet_id: PacketId,
) -> Result<PublishedRouteProjection, RelationshipPublicationError> {
    let store = app.store();
    let published = store
        .relationships()
        .load_published_publication(local_account, packet_id)?
        .ok_or(RelationshipPublicationError::PublicationChanged)?;
    #[cfg(test)]
    if crate::friend_test_hooks::here(crate::friend_test_hooks::Here::UnrelatedAccountViewFailure) {
        return Err(AccountViewPublicationError::EvidenceMismatch.into());
    }
    let prepared = prepare_account_view_publication(store, local_account, packet_id)?;
    let receipt = store
        .account_views()
        .publish_validated_checkpoint_with_receipt(&prepared.evidence, &prepared.checkpoint)?;
    #[cfg(test)]
    crate::account_view_publication::assert_rows_match_oracle(store, local_account);
    app.relationship_publication_settlement.notify();
    Ok(PublishedRouteProjection {
        receipt,
        projection: prepared.checkpoint,
        peer: published.document.descriptor.id_body.peer_account,
    })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RelationshipPublicationError {
    #[error(transparent)]
    Document(#[from] RelationshipDocumentError),
    #[error(transparent)]
    Store(#[from] RelationshipStoreError),
    #[error("account-view publication failed: {0}")]
    AccountView(Box<AccountViewPublicationError>),
    #[error(transparent)]
    Checkpoint(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestCatalogError),
    #[error(transparent)]
    AuthorityManifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Proof(#[from] RelationshipProofCarrierError),
    #[error(transparent)]
    Lane(#[from] RelationshipLaneReduceError),
    #[error("current durable peer governance is unavailable")]
    PeerGovernanceUnavailable,
    #[error("relationship staging proof has no selected branch")]
    InvalidProof,
    #[error("relationship staging target does not match its proof")]
    TargetMismatch,
    #[error("relationship staging target is missing from its proof")]
    TargetMissing,
    #[error("relationship staging selectors mismatch current authority")]
    SelectorMismatch,
    #[error("relationship staging target is rejected by current authority")]
    TargetRejected,
    #[error("historical target manifest cannot be reconstructed from durable authority")]
    HistoricalManifestUnavailable,
    #[error("relationship target authority changed in current durable governance")]
    TargetAuthorityChanged,
    #[error("relationship publication has an unsupported state")]
    InvalidPublicationState,
    #[error("relationship publication changed during recovery")]
    PublicationChanged,
    #[error("relationship authority became unavailable; permanent peer hold installed")]
    TerminalHoldInstalled,
}

impl From<AccountViewPublicationError> for RelationshipPublicationError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::AccountView(Box::new(error))
    }
}

impl From<crate::RebuildAccountViewError> for RelationshipPublicationError {
    fn from(error: crate::RebuildAccountViewError) -> Self {
        match error {
            crate::RebuildAccountViewError::Store(error) => Self::Checkpoint(error),
            crate::RebuildAccountViewError::Prepare(error) => Self::AccountView(error),
            crate::RebuildAccountViewError::Authority(_) => Self::PeerGovernanceUnavailable,
        }
    }
}

impl RelationshipPublicationError {
    pub(crate) fn is_retryable(&self) -> bool {
        match self {
            Self::AccountView(error) => account_view_publication_retryable(error),
            Self::Checkpoint(error) => checkpoint_store_retryable(error),
            Self::Store(error) => relationship_store_retryable(error),
            Self::PeerGovernanceUnavailable => true,
            Self::PeerGovernance(error) => peer_governance_store_retryable(error),
            Self::PublicationChanged => true,
            _ => false,
        }
    }

    fn is_publication_race(&self) -> bool {
        matches!(
            self,
            Self::PublicationChanged
                | Self::Store(hub_store::RelationshipStoreError::PublicationCasConflict)
                // SW-26: the growth admission's evidence CAS reports an account
                // evidence revision that moved after it was prepared this way.
                | Self::Store(hub_store::RelationshipStoreError::RetirementCasConflict)
                | Self::Checkpoint(AccountViewCheckpointStoreError::CandidateChanged)
        )
    }

    fn is_terminal_authority(&self) -> bool {
        matches!(
            self,
            Self::Governance(_)
                | Self::Manifest(_)
                | Self::AuthorityManifest(_)
                | Self::Proof(_)
                | Self::Lane(_)
                | Self::InvalidProof
                | Self::TargetMismatch
                | Self::TargetMissing
                | Self::SelectorMismatch
                | Self::TargetRejected
                | Self::TargetAuthorityChanged
                | Self::Store(hub_store::RelationshipStoreError::InvalidStagingAuthority)
        )
    }
}

fn account_view_publication_retryable(error: &AccountViewPublicationError) -> bool {
    match error {
        AccountViewPublicationError::Store(error) => account_view_evidence_retryable(error),
        AccountViewPublicationError::GovernanceStore(error) => governance_store_retryable(error),
        _ => false,
    }
}

fn account_view_evidence_retryable(error: &hub_store::AccountViewEvidenceStoreError) -> bool {
    match error {
        hub_store::AccountViewEvidenceStoreError::Store(error) => transient_store_error(error),
        hub_store::AccountViewEvidenceStoreError::Governance(error) => {
            governance_store_retryable(error)
        }
        hub_store::AccountViewEvidenceStoreError::Source(error) => source_store_retryable(error),
        hub_store::AccountViewEvidenceStoreError::Manifest(error) => {
            manifest_store_retryable(error)
        }
        hub_store::AccountViewEvidenceStoreError::Document(error) => {
            document_store_retryable(error)
        }
        hub_store::AccountViewEvidenceStoreError::Relationship(error) => {
            relationship_store_retryable(error)
        }
        _ => false,
    }
}

fn checkpoint_store_retryable(error: &AccountViewCheckpointStoreError) -> bool {
    match error {
        AccountViewCheckpointStoreError::CandidateChanged => true,
        AccountViewCheckpointStoreError::Store(error) => transient_store_error(error),
        AccountViewCheckpointStoreError::Governance(error) => governance_store_retryable(error),
        AccountViewCheckpointStoreError::Source(error) => source_store_retryable(error),
        AccountViewCheckpointStoreError::Manifest(error) => manifest_store_retryable(error),
        AccountViewCheckpointStoreError::Document(error) => document_store_retryable(error),
        AccountViewCheckpointStoreError::Relationship(error) => relationship_store_retryable(error),
        AccountViewCheckpointStoreError::PairingCatchUp(error) => {
            pairing_catch_up_store_retryable(error)
        }
        _ => false,
    }
}

fn relationship_store_retryable(error: &RelationshipStoreError) -> bool {
    match error {
        RelationshipStoreError::PublicationCasConflict
        | RelationshipStoreError::PeerGovernanceUnavailable => true,
        RelationshipStoreError::Store(error) => transient_store_error(error),
        RelationshipStoreError::Document(error) => document_store_retryable(error),
        RelationshipStoreError::Governance(error) => governance_store_retryable(error),
        RelationshipStoreError::PairingBootstrap(error) => pairing_bootstrap_store_retryable(error),
        _ => false,
    }
}

fn peer_governance_store_retryable(error: &hub_store::PeerGovernanceStoreError) -> bool {
    match error {
        hub_store::PeerGovernanceStoreError::RefreshInProgress
        | hub_store::PeerGovernanceStoreError::FrontierChanged => true,
        hub_store::PeerGovernanceStoreError::Store(error) => transient_store_error(error),
        hub_store::PeerGovernanceStoreError::Manifest(error) => manifest_store_retryable(error),
        _ => false,
    }
}

fn governance_store_retryable(error: &hub_store::GovernanceStoreError) -> bool {
    matches!(error, hub_store::GovernanceStoreError::Store(error) if transient_store_error(error))
}

fn source_store_retryable(error: &hub_store::SourceStoreError) -> bool {
    match error {
        hub_store::SourceStoreError::Store(error) => transient_store_error(error),
        hub_store::SourceStoreError::Document(error) => document_store_retryable(error),
        hub_store::SourceStoreError::Governance(error) => governance_store_retryable(error),
        hub_store::SourceStoreError::PairingBootstrap(error) => {
            pairing_bootstrap_store_retryable(error)
        }
        _ => false,
    }
}

fn manifest_store_retryable(error: &hub_store::ManifestStoreError) -> bool {
    matches!(error, hub_store::ManifestStoreError::Store(error) if transient_store_error(error))
}

fn document_store_retryable(error: &hub_store::DocumentStoreError) -> bool {
    match error {
        hub_store::DocumentStoreError::DocumentConflict { .. }
        | hub_store::DocumentStoreError::DocumentRevisionConflict { .. } => true,
        hub_store::DocumentStoreError::Store(error) => transient_store_error(error),
        hub_store::DocumentStoreError::Governance(error) => governance_store_retryable(error),
        _ => false,
    }
}

fn pairing_bootstrap_store_retryable(error: &hub_store::PairingBootstrapStoreError) -> bool {
    match error {
        hub_store::PairingBootstrapStoreError::Store(error) => transient_store_error(error),
        hub_store::PairingBootstrapStoreError::Governance(error) => {
            governance_store_retryable(error)
        }
        hub_store::PairingBootstrapStoreError::ManifestStore(error) => {
            manifest_store_retryable(error)
        }
        _ => false,
    }
}

fn pairing_catch_up_store_retryable(error: &hub_store::PairingCatchUpStoreError) -> bool {
    match error {
        hub_store::PairingCatchUpStoreError::Store(error) => transient_store_error(error),
        hub_store::PairingCatchUpStoreError::Bootstrap(error) => {
            pairing_bootstrap_store_retryable(error)
        }
        hub_store::PairingCatchUpStoreError::Governance(error) => governance_store_retryable(error),
        hub_store::PairingCatchUpStoreError::Manifest(error) => manifest_store_retryable(error),
        hub_store::PairingCatchUpStoreError::PeerGovernance(error) => {
            peer_governance_store_retryable(error)
        }
        hub_store::PairingCatchUpStoreError::Relationship(error) => {
            relationship_store_retryable(error)
        }
        _ => false,
    }
}

fn transient_store_error(error: &hub_store::StoreError) -> bool {
    match error {
        hub_store::StoreError::DataDir(error) => transient_io_error(error),
        hub_store::StoreError::LockOpen { source, .. }
        | hub_store::StoreError::LockAcquire { source, .. } => transient_io_error(source),
        hub_store::StoreError::DatabaseOpen { source, .. } => database_error_retryable(source),
        hub_store::StoreError::Transaction(error) => transaction_error_retryable(error),
        hub_store::StoreError::Durability(_) => false,
        hub_store::StoreError::Table(error) => table_error_retryable(error),
        hub_store::StoreError::Storage(error) => storage_error_retryable(error),
        hub_store::StoreError::Commit(error) => commit_error_retryable(error),
        _ => false,
    }
}

fn database_error_retryable(error: &redb::DatabaseError) -> bool {
    match error {
        redb::DatabaseError::DatabaseAlreadyOpen | redb::DatabaseError::TransactionInProgress => {
            true
        }
        redb::DatabaseError::Storage(error) => storage_error_retryable(error),
        redb::DatabaseError::RepairAborted | redb::DatabaseError::UpgradeRequired(_) => false,
        _ => false,
    }
}

fn transaction_error_retryable(error: &redb::TransactionError) -> bool {
    match error {
        redb::TransactionError::Storage(error) => storage_error_retryable(error),
        redb::TransactionError::ReadTransactionStillInUse(_) => false,
        _ => false,
    }
}

fn table_error_retryable(error: &redb::TableError) -> bool {
    match error {
        redb::TableError::Storage(error) => storage_error_retryable(error),
        redb::TableError::TableTypeMismatch { .. }
        | redb::TableError::TableIsMultimap(_)
        | redb::TableError::TableIsNotMultimap(_)
        | redb::TableError::TypeDefinitionChanged { .. }
        | redb::TableError::TableDoesNotExist(_)
        | redb::TableError::TableExists(_)
        | redb::TableError::TableAlreadyOpen(_, _) => false,
        _ => false,
    }
}

fn commit_error_retryable(error: &redb::CommitError) -> bool {
    match error {
        redb::CommitError::Storage(error) => storage_error_retryable(error),
        _ => false,
    }
}

fn storage_error_retryable(error: &redb::StorageError) -> bool {
    match error {
        redb::StorageError::Io(error) => transient_io_error(error),
        redb::StorageError::Corrupted(_)
        | redb::StorageError::ValueTooLarge(_)
        | redb::StorageError::PreviousIo
        | redb::StorageError::DatabaseClosed
        | redb::StorageError::LockPoisoned(_) => false,
        _ => false,
    }
}

fn transient_io_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
    )
}

#[cfg(test)]
#[path = "relationship_publication/recovery_tests.rs"]
mod recovery_tests;

#[cfg(test)]
mod re_friend_tests {
    #[test]
    fn a_live_peer_needs_no_retirement_repair() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let account = fixture.local.account_id();
        let peer = fixture.peer.account_id();
        super::reconcile_peer_retirement(&fixture.app, account, peer).unwrap();
    }
}
