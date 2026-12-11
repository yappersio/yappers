use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers,
    },
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    domain::ProfileBannerKey,
    governance::SignedOp,
    ids::{AccountId, OperationId, PacketId},
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    relationship::SignedRelationshipEvent,
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::RelationshipLaneFreezeOpening,
    wire::{ContactState, SyncDocumentDescriptorKind, WireVersion},
};
use hub_store::{
    AccountViewCheckpointStoreError, AccountViewDocumentEvidence, AccountViewEvidenceStoreError,
    AccountViewPeerGovernanceEvidence, Store, UntrustedAccountViewEvidence,
};
use hub_viewbase::{
    AccountReducerInput, AccountRelationshipView, AccountViewBuildError, AppliedAccountCheckpoint,
    CompleteGovernance, CompleteGovernanceError, DocumentCatalog, DocumentCatalogError,
    ManifestCatalog, ManifestCatalogError, PrivateRelationshipPolicyInput,
    RelationshipDirectionInput, RelationshipDocument, RelationshipDocumentError,
    RelationshipLaneInput, RelationshipLaneReduction, RelationshipLaneSelector,
    RelationshipPairInput, SourceReduceError, SourceReduction, ValidatedAccountViewCheckpoint,
    blocked_policy_peers, build_account_view, prepare_account_view_checkpoint_with_intervals,
    project_account_relationship, reduce_account, reduce_private_relationship_policies,
    reduce_relationship_direction, reduce_relationship_lane, reduce_relationship_pair,
    validate_complete_governance,
};

use hub_viewbase::{checkpoint::RotatingCheckpointDocument, reducer::reduce_account_with_rotation};

use crate::HubApp;
use crate::sync::{AccountDocumentDescriptor, DocumentError, DocumentLimits, SignedOpDocument};

/// Plan slice S47, SW-19: one account's view rebuild, run by at most one
/// reader at a time. A reader that finds another's rebuild in flight waits on
/// `finished`, which that rebuild signals as it ends -- a panic included --
/// and reads the stored view again then: it is told, it never polls.
#[derive(Default)]
pub(crate) struct AccountViewRefresh {
    rebuilding: Mutex<bool>,
    finished: Condvar,
}

impl AccountViewRefresh {
    /// Claims the rebuild unless another reader runs one.
    fn try_claim(&self) -> Option<AccountViewRebuildClaim<'_>> {
        let mut rebuilding = self
            .rebuilding
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *rebuilding {
            return None;
        }
        *rebuilding = true;
        Some(AccountViewRebuildClaim(self))
    }

    /// Waits until no reader rebuilds.
    fn wait_idle(&self) {
        let mut rebuilding = self
            .rebuilding
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *rebuilding {
            rebuilding = self
                .finished
                .wait(rebuilding)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// [`Self::wait_idle`] until `deadline` at most: whether no reader
    /// rebuilds by then.
    fn wait_idle_until(&self, deadline: Instant) -> bool {
        let mut rebuilding = self
            .rebuilding
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *rebuilding {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            rebuilding = self
                .finished
                .wait_timeout(rebuilding, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// A claimed rebuild: dropping it -- the rebuild ended, or unwound -- tells
/// every waiting reader.
struct AccountViewRebuildClaim<'refresh>(&'refresh AccountViewRefresh);

impl Drop for AccountViewRebuildClaim<'_> {
    fn drop(&mut self) {
        *self
            .0
            .rebuilding
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = false;
        self.0.finished.notify_all();
    }
}

thread_local! {
    /// MEDIUM-1: set while [`with_stored_account_view`] runs.
    static STORED_ACCOUNT_VIEW_ONLY: Cell<bool> = const { Cell::new(false) };
}

/// MEDIUM-1: runs `authoring` -- a send by a caller holding a lock other work
/// waits on, such as the desktop's `operations` -- with every contact check in
/// it reading the account's stored current view only: none waits for the
/// view's rebuild or runs one, and an enqueue the view's absence refuses in
/// its write (SW-21) is not tried again. Either way the send fails at once
/// as unavailable (`FriendPacketOutboundError::is_account_view_unavailable`);
/// its caller makes the view current with that lock released
/// ([`HubApp::await_current_account_view`]) and sends again, all within one
/// deadline. Best-effort work that must never wait -- typing -- checks its
/// contact under it too.
pub fn with_stored_account_view<T>(authoring: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            STORED_ACCOUNT_VIEW_ONLY.set(self.0);
        }
    }
    let _restore = Restore(STORED_ACCOUNT_VIEW_ONLY.replace(true));
    authoring()
}

/// Whether the work running now is under [`with_stored_account_view`].
pub(crate) fn stored_account_view_only() -> bool {
    STORED_ACCOUNT_VIEW_ONLY.get()
}

/// What one committed refresh changed, for the native route hints: a header rebuild can move
/// every peer's routes; a peer publication names exactly the peers that moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AccountViewRowsChange {
    HeaderChanged,
    PeersChanged(Vec<AccountId>),
}

impl AccountViewRowsChange {
    fn from_parts(header_changed: bool, peers: Vec<AccountId>) -> Self {
        if header_changed {
            Self::HeaderChanged
        } else {
            Self::PeersChanged(peers)
        }
    }
}

impl HubApp {
    /// Reports one committed row publication to the route hints, per peer.
    fn report_view_rows_change(&self, account_id: AccountId, change: AccountViewRowsChange) {
        match change {
            AccountViewRowsChange::HeaderChanged => {
                self.network_route_changes.unknown(account_id);
            }
            AccountViewRowsChange::PeersChanged(peers) => {
                for peer in peers {
                    self.network_route_changes.peer(account_id, peer);
                }
            }
        }
    }
}

pub(crate) struct PreparedAccountViewPublication {
    pub(crate) evidence: UntrustedAccountViewEvidence,
    pub(crate) checkpoint: Arc<ValidatedAccountViewCheckpoint>,
    pub(crate) base: hub_viewbase::AccountReduction,
    pub(crate) relationships: Vec<AccountRelationshipView>,
    /// The account's source chains as the view reduced them, and the account checkpoint they
    /// reduced under (P-ACCOUNT-LOG AL5).
    pub(crate) sources: Vec<SourceReduction>,
    pub(crate) document_catalog: DocumentCatalog,
    pub(crate) applied_checkpoint: Option<AppliedAccountCheckpoint>,
    /// The reducer's checkpoint diagnostics, so a rotation can stop on an unreadable one.
    pub(crate) rotation_diagnostics: Vec<hub_viewbase::checkpoint::RotationDiagnostic>,
    /// H22: the device generations the account's complete governance revoked, with the lowest
    /// sequence a removal froze each at: what a rotation may retire.
    pub(crate) revoked: hub_viewbase::checkpoint::RevokedSelectors,
    #[cfg(test)]
    pub(crate) used_cached_authority: bool,
}

impl PreparedAccountViewPublication {
    /// Rule H (AP-5): the operations of the applied checkpoint's container, as this preparation's
    /// evidence holds them. A head operation the sources no longer accept (a revocation froze it
    /// out) is taken from here, so the next rotation still carries its proof.
    pub(crate) fn applied_container_operations(
        &self,
    ) -> Result<Vec<SignedOp>, AccountViewPublicationError> {
        let Some(applied) = self.applied_checkpoint.as_ref() else {
            return Ok(Vec::new());
        };
        let descriptor = AccountDocumentDescriptor::account_core_generation(
            applied.account_id(),
            applied.core_generation(),
        )?;
        let document = self
            .evidence
            .documents()
            .iter()
            .find(|document| document.document_id == descriptor.document_id)
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        let (extracted, _) = SignedOpDocument::extract_saved(
            descriptor,
            &document.bytes,
            DocumentLimits::production(),
        )?;
        Ok(extracted.operations)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PrepareAcceptedArtifactIngressError {
    #[error(transparent)]
    Store(Box<hub_store::PreparedAcceptedArtifactIngressError>),
    #[error(transparent)]
    Evidence(#[from] AccountViewEvidenceStoreError),
    #[error(transparent)]
    Publication(Box<AccountViewPublicationError>),
}

impl From<hub_store::PreparedAcceptedArtifactIngressError> for PrepareAcceptedArtifactIngressError {
    fn from(error: hub_store::PreparedAcceptedArtifactIngressError) -> Self {
        Self::Store(Box::new(error))
    }
}

impl From<AccountViewPublicationError> for PrepareAcceptedArtifactIngressError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}

/// What a profile shows beside its stored view, which keeps its shape without them: its banner
/// (C25), whether it declares the account automated (a bot), its command list, whether it
/// accepts friend pokes, and whether an AI model operates the bot (docs/design/bot-mcp.md 5.8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProfileFacts {
    pub(crate) banner: Option<ProfileBannerKey>,
    pub(crate) automated: bool,
    /// The command list the profile names (a bot's slash commands).
    pub(crate) commands: Option<hub_core::bot_commands::BotCommandsRef>,
    pub(crate) accepts_pokes: bool,
    pub(crate) ai_operated: bool,
}

/// Per account, its last published view's profile operation and that profile's facts.
pub(crate) type ProfileFactsByAccount = BTreeMap<AccountId, (OperationId, ProfileFacts)>;

impl HubApp {
    pub(crate) fn prepare_accepted_artifact_ingress(
        &self,
        authority: hub_store::PreparedArtifactAuthorityIngress,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<hub_store::PreparedAcceptedArtifactIngress, PrepareAcceptedArtifactIngressError>
    {
        if authority.peer_delta().is_none() {
            return Ok(self
                .store()
                .account_views()
                .prepare_current_accepted_artifact_ingress(
                    authority,
                    local_account,
                    peer_account,
                )?);
        }
        let projected_peer = authority.projected_peer_governance_evidence();
        let evidence = self
            .store()
            .account_views()
            .load_checkpoint_candidate(local_account)?
            .with_projected_peer_governance(projected_peer)?;
        let prepared = prepare_account_view_from_evidence(self.store(), evidence, false, None)?;
        let PreparedAccountViewPublication {
            evidence,
            checkpoint,
            ..
        } = prepared;
        self.store()
            .account_views()
            .prepare_projected_accepted_artifact_ingress(
                authority,
                evidence,
                &checkpoint,
                peer_account,
            )
            .map_err(Into::into)
    }

    /// P-2: the account-only preparation a friend action or profile write needs. It never reads
    /// or reduces a relationship peer.
    pub(crate) fn prepare_account_authoring(
        &self,
        account_id: AccountId,
    ) -> Result<peer_reduction::AccountAuthoring, RebuildAccountViewError> {
        let evidence = self
            .store()
            .account_views()
            .load_account_evidence_in_read(account_id)
            .map_err(|error| {
                RebuildAccountViewError::Prepare(Box::new(AccountViewPublicationError::Store(
                    error,
                )))
            })?;
        let authority = self.cached_current_authority(account_id)?;
        let part =
            peer_reduction::prepare_account_part(account_id, evidence, authority.as_deref())?;
        Ok(peer_reduction::AccountAuthoring { part })
    }

    pub fn rebuild_account_view(
        &self,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        for _ in 0..VIEW_PUBLICATION_ATTEMPTS {
            run_rebuilt_view_pre_publish_hook(self, account_id);
            if let Some(view) =
                peer_reduction::refresh_account_view(self, account_id, PublicationGate::Honour)?
            {
                let checkpoint = view.materialize_checkpoint().map_err(|error| {
                    RebuildAccountViewError::Store(AccountViewCheckpointStoreError::Store(error))
                })?;
                let (validated, receipt) = self
                    .store()
                    .account_views()
                    .validated_view_for_checkpoint(checkpoint.clone())?;
                self.remember_network_route_projection(validated, receipt);
                return Ok(checkpoint);
            }
        }
        Err(RebuildAccountViewError::Store(
            AccountViewCheckpointStoreError::CandidateChanged,
        ))
    }

    /// Plan slice S47: `account_id`'s view as it stands now -- the stored
    /// view while it matches the current evidence, else one refreshed here.
    /// Evidence moves without a rebuild whenever a relationship peer's
    /// governance is stored (a Space member's or a stranger's leaves the view
    /// current, R-SYNC-4), so a reader that presents the account -- its
    /// projection, its contacts, its own profile -- reads it through this.
    /// Concurrent readers of a stale view share one refresh: each waits behind
    /// the account's gate, and every one after the first finds the view the
    /// first published.
    pub(crate) fn current_view(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<hub_store::CurrentAccountView>, RebuildAccountViewError> {
        if let Some(view) = self.stored_current_view(account_id)? {
            return Ok(view);
        }
        // R-DESK-1: waiting for another reader's rebuild, and rebuilding, block
        // on the store; from async code they run without holding a worker.
        crate::run_store_work(|| -> Result<_, RebuildAccountViewError> {
            let refresh = self.account_view_refresh(account_id);
            loop {
                if let Some(_claim) = refresh.try_claim() {
                    // A rebuild that ended just now may have published it.
                    if let Some(view) = self.stored_current_view(account_id)? {
                        return Ok(view);
                    }
                    #[cfg(test)]
                    self.account_view_refresh_count
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    return retry_view_publication(|| self.rebuild_current_view(account_id));
                }
                refresh.wait_idle();
                if let Some(view) = self.stored_current_view_after_wait(account_id)? {
                    return Ok(view);
                }
            }
        })
    }

    /// The view a relationship publication reads while it holds its own gate: the stored view
    /// while current, else the per-peer refresh run past that gate. Every other reader takes
    /// [`Self::current_view`], which refuses while any publication is in flight (SW-23).
    pub(crate) fn current_view_within_own_publication(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<hub_store::CurrentAccountView>, RebuildAccountViewError> {
        if let Some(view) = self.store().account_views().current_view(account_id)? {
            return Ok(Arc::new(view));
        }
        retry_view_publication(|| {
            for _ in 0..VIEW_PUBLICATION_ATTEMPTS {
                if let Some(view) = peer_reduction::refresh_account_view(
                    self,
                    account_id,
                    PublicationGate::OwnPublication,
                )? {
                    return Ok(view);
                }
            }
            Err(RebuildAccountViewError::Store(
                AccountViewCheckpointStoreError::CandidateChanged,
            ))
        })
    }

    /// [`Self::current_view`]'s rebuild step: the per-peer refresh, never a whole checkpoint.
    fn rebuild_current_view(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<hub_store::CurrentAccountView>, RebuildAccountViewError> {
        for _ in 0..VIEW_PUBLICATION_ATTEMPTS {
            run_rebuilt_view_pre_publish_hook(self, account_id);
            if let Some(view) =
                peer_reduction::refresh_account_view(self, account_id, PublicationGate::Honour)?
            {
                return Ok(view);
            }
        }
        Err(RebuildAccountViewError::Store(
            AccountViewCheckpointStoreError::CandidateChanged,
        ))
    }

    /// An explicit whole-body read for callers that need the checkpoint shape (backup, export,
    /// tests). Readers take [`Self::current_view`] instead.
    #[cfg(test)]
    pub(crate) fn current_checkpoint(
        &self,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        self.current_view(account_id)?;
        let checkpoint = self
            .store()
            .account_views()
            .materialize_current_checkpoint(account_id)?
            .ok_or(RebuildAccountViewError::Store(
                AccountViewCheckpointStoreError::CandidateChanged,
            ))?;
        Ok((*checkpoint).clone())
    }

    /// SW-19: [`Self::current_view`] with bounded waiting to join
    /// another reader's rebuild: the stored view while it is current, else the
    /// one rebuild it joins or runs. It waits at most `bound` for another
    /// reader's rebuild, told when that one ends, and answers `None` when the
    /// view is still not current then or its rebuild failed. Its own
    /// synchronous rebuild may exceed `bound`. Never the stale view: the
    /// evidence that made it stale may be a block or an unfriend.
    pub(crate) fn current_view_within(
        &self,
        account_id: AccountId,
        bound: Duration,
    ) -> Result<Option<Arc<hub_store::CurrentAccountView>>, AccountViewCheckpointStoreError> {
        self.current_view_until(account_id, Instant::now() + bound)
    }

    /// [`Self::current_view_within`] waiting until `deadline`.
    fn current_view_until(
        &self,
        account_id: AccountId,
        deadline: Instant,
    ) -> Result<Option<Arc<hub_store::CurrentAccountView>>, AccountViewCheckpointStoreError> {
        if let Some(view) = self.stored_current_view(account_id)? {
            return Ok(Some(view));
        }
        crate::run_store_work(|| {
            let refresh = self.account_view_refresh(account_id);
            loop {
                if let Some(claim) = refresh.try_claim() {
                    if let Some(view) = self.stored_current_view(account_id)? {
                        return Ok(Some(view));
                    }
                    #[cfg(test)]
                    self.account_view_refresh_count
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    let seen = self.relationship_publication_settlement.generation();
                    match self.rebuild_current_view(account_id) {
                        Ok(view) => return Ok(Some(view)),
                        // SW-23: a relationship publication in flight refuses the rebuild
                        // until it publishes its own view, within milliseconds; the read
                        // waits for it until `deadline` and reads again, instead of failing
                        // a send at once (swarm rank 45).
                        Err(error) if error.publication_in_flight() => {
                            drop(claim);
                            if !self.wait_for_relationship_publication(account_id, seen, deadline) {
                                return Ok(None);
                            }
                            continue;
                        }
                        Err(_) => return Ok(None),
                    }
                }
                let idle = refresh.wait_idle_until(deadline);
                if let Some(view) = self.stored_current_view_after_wait(account_id)? {
                    return Ok(Some(view));
                }
                if !idle {
                    return Ok(None);
                }
            }
        })
    }

    /// MEDIUM-1: makes `account_id`'s view current for a send that then
    /// authors holding a lock other work waits on -- the desktop's
    /// `operations` -- under [`with_stored_account_view`]: the stored view
    /// while it is current, else the one rebuild it joins, told when that
    /// ends and waiting until `deadline` at most, or runs. Whether the view is
    /// current. Call it with that lock released.
    pub fn await_current_account_view(&self, account_id: AccountId, deadline: Instant) -> bool {
        matches!(self.current_view_until(account_id, deadline), Ok(Some(_)))
    }

    /// The account's view gate ([`AccountViewRefresh`]).
    fn account_view_refresh(&self, account_id: AccountId) -> Arc<AccountViewRefresh> {
        Arc::clone(
            self.account_view_refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(account_id)
                .or_default(),
        )
    }

    /// The stored view while it is current.
    fn stored_current_view(
        &self,
        account_id: AccountId,
    ) -> Result<Option<Arc<hub_store::CurrentAccountView>>, AccountViewCheckpointStoreError> {
        // SW-23: while a relationship publication is in flight the stored view is not current,
        // as for the whole-view rebuild: its evidence includes the held gate. The read then
        // goes through the refresh, which refuses until that publication publishes its view.
        if self
            .store()
            .account_views()
            .publication_in_flight(account_id)?
        {
            return Ok(None);
        }
        Ok(self
            .store()
            .account_views()
            .current_view(account_id)?
            .map(Arc::new))
    }

    /// [`Self::stored_current_view`], read again after another reader's
    /// rebuild ended.
    fn stored_current_view_after_wait(
        &self,
        account_id: AccountId,
    ) -> Result<Option<Arc<hub_store::CurrentAccountView>>, AccountViewCheckpointStoreError> {
        #[cfg(test)]
        self.account_view_wait_reads
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.stored_current_view(account_id)
    }

    /// P-NO-CAPS D2: the block of `peer_account` standing for `account_id`, from the block
    /// index its last published view wrote. A reader that must see the current blocks reads
    /// [`Self::current_account_view`] first.
    pub(crate) fn account_block(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<OperationId>, RebuildAccountViewError> {
        self.store()
            .account_block(account_id, peer_account)
            .map_err(|error| AccountViewCheckpointStoreError::from(error).into())
    }

    /// Test-only: how many rebuilds [`Self::current_account_view`] ran.
    #[cfg(test)]
    pub(crate) fn account_view_refreshes_for_test(&self) -> u64 {
        self.account_view_refresh_count
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Test-only: how many times a reader waiting on another's rebuild read the stored view.
    #[cfg(test)]
    pub(crate) fn account_view_wait_reads_for_test(&self) -> u64 {
        self.account_view_wait_reads
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn rebuild_account_reduction(
        &self,
        account_id: AccountId,
    ) -> Result<hub_viewbase::AccountReduction, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account_id)?;
        Ok(self.publish_rebuilt_account_view(prepared)?.base)
    }

    /// Publishes a rebuilt checkpoint and returns its preparation.
    fn publish_rebuilt_account_view(
        &self,
        prepared: PreparedAccountViewPublication,
    ) -> Result<PreparedAccountViewPublication, RebuildAccountViewError> {
        let receipt = self
            .store()
            .account_views()
            .publish_rebuilt_checkpoint_with_receipt(&prepared.evidence, &prepared.checkpoint)?;
        self.remember_network_route_projection(Arc::clone(&prepared.checkpoint), receipt);
        self.remember_profile_facts(&prepared.base);
        #[cfg(test)]
        assert_rows_match_oracle(self.store(), prepared.evidence.account_id());
        Ok(prepared)
    }

    pub(crate) fn remember_profile_facts(&self, reduction: &hub_viewbase::AccountReduction) {
        let account_id = reduction.snapshot().id_body.account_id;
        let profile = reduction.profile();
        let mut facts = self
            .profile_facts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &profile.profile {
            Some(selected) => {
                facts.insert(
                    account_id,
                    (selected.operation_id, profile_facts_of(profile)),
                );
            }
            None => {
                facts.remove(&account_id);
            }
        }
    }

    /// C25: the banner of `account_id`'s profile operation `operation_id`, which a view the
    /// caller read selected ([`Self::profile_facts`]).
    pub(crate) fn profile_banner(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<Option<ProfileBannerKey>>, RebuildAccountViewError> {
        Ok(self
            .profile_facts(account_id, operation_id)?
            .map(|facts| facts.banner))
    }

    /// The command list `account_id`'s profile operation `operation_id` names, read like
    /// [`Self::profile_banner`]: `Some(None)` for a profile that names none.
    pub(crate) fn profile_commands(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<Option<hub_core::bot_commands::BotCommandsRef>>, RebuildAccountViewError>
    {
        Ok(self
            .profile_facts(account_id, operation_id)?
            .map(|facts| facts.commands))
    }

    /// Whether `account_id`'s profile operation `operation_id`, which a view the caller read
    /// selected, declares the account automated (a bot); read like [`Self::profile_banner`].
    pub(crate) fn profile_automated(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<bool>, RebuildAccountViewError> {
        Ok(self
            .profile_facts(account_id, operation_id)?
            .map(|facts| facts.automated))
    }

    /// Whether `account_id`'s profile operation `operation_id`, which a view the caller read
    /// selected, declares the bot AI-operated; read like [`Self::profile_banner`].
    pub(crate) fn profile_ai_operated(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<bool>, RebuildAccountViewError> {
        Ok(self
            .profile_facts(account_id, operation_id)?
            .map(|facts| facts.ai_operated))
    }

    /// Whether `account_id`'s profile operation `operation_id`, which a view the caller read
    /// selected, accepts friend pokes; read like [`Self::profile_banner`].
    pub(crate) fn profile_accepts_pokes(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<bool>, RebuildAccountViewError> {
        Ok(self
            .profile_facts(account_id, operation_id)?
            .map(|facts| facts.accepts_pokes))
    }

    /// The facts of `account_id`'s profile operation `operation_id` the stored view does not
    /// carry: kept in memory for each published view's profile, and read here; a cold app
    /// rebuilds the view once. `None` when a newer profile replaced that operation: the caller
    /// reads the view again.
    fn profile_facts(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<ProfileFacts>, RebuildAccountViewError> {
        if let Some(facts) = self
            .profile_facts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account_id)
            .filter(|(selected, _)| *selected == operation_id)
            .map(|(_, facts)| facts.clone())
        {
            return Ok(Some(facts));
        }
        let reduction = retry_view_publication(|| self.rebuild_account_reduction(account_id))?;
        let profile = reduction.profile();
        Ok(profile
            .profile
            .as_ref()
            .filter(|selected| selected.operation_id == operation_id)
            .map(|_| profile_facts_of(profile)))
    }

    pub fn complete_pairing_catch_up(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        account_id: AccountId,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        let prepared = self.prepare_rebuilt_account_view(account_id)?;
        self.complete_prepared_pairing_catch_up(session_id, prepared)
    }

    pub(crate) fn prepare_rebuilt_account_view(
        &self,
        account_id: AccountId,
    ) -> Result<PreparedAccountViewPublication, RebuildAccountViewError> {
        let authority = self.cached_current_authority(account_id)?;
        Ok(prepare_rebuilt_account_view_with_authority(
            self.store(),
            account_id,
            authority.as_deref(),
        )?)
    }

    pub(crate) fn complete_prepared_pairing_catch_up(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        prepared: PreparedAccountViewPublication,
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, RebuildAccountViewError> {
        let checkpoint = prepared.checkpoint.checkpoint().clone();
        let receipt = self
            .store()
            .account_views()
            .publish_pairing_ready_checkpoint_with_receipt(
                session_id,
                &prepared.evidence,
                &prepared.checkpoint,
            )?;
        self.remember_network_route_projection(Arc::clone(&prepared.checkpoint), receipt);
        #[cfg(test)]
        assert_rows_match_oracle(self.store(), prepared.evidence.account_id());
        Ok(checkpoint)
    }
}

mod peer_reduction;
pub(crate) use peer_reduction::read_account_view_unpublished;
#[cfg(test)]
pub(crate) use peer_reduction::{
    take_account_folds_for_test, take_full_peer_folds_for_test, take_pair_views_reduced_for_test,
    take_peer_reductions_for_test, without_pair_view_cache,
};

#[cfg(test)]
#[path = "account_view_publication/peer_context_cache_tests.rs"]
mod peer_context_cache_tests;
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(crate) use test_hooks::*;

#[cfg(not(test))]
fn run_rebuilt_view_pre_publish_hook(_app: &HubApp, _account_id: AccountId) {}

/// How many times [`retry_view_publication`] runs a rebuild. Any write of the account's
/// evidence -- a relationship peer's governance, a sibling's sync, this device declaring itself
/// at runtime start -- that lands between a rebuild's preparation and its publication fails
/// that publication's compare-and-swap (`CandidateChanged`). Each write fails one attempt at
/// most, as the next one loads it; the bound keeps a persistent conflict typed.
pub(crate) const VIEW_PUBLICATION_ATTEMPTS: usize = 4;

#[cfg(test)]
thread_local! {
    static ROW_ORACLE: Cell<bool> = const { Cell::new(true) };
    static ORACLE_RUNS: Cell<usize> = const { Cell::new(0) };
    /// Whole-account relationship folds run on this thread since the last call.
    static WHOLE_ACCOUNT_FOLDS: Cell<usize> = const { Cell::new(0) };
}

/// Test-only: how many whole-account relationship folds ran on this thread since the last call.
#[cfg(test)]
pub(crate) fn take_whole_account_folds_for_test() -> usize {
    WHOLE_ACCOUNT_FOLDS.with(|folds| folds.replace(0))
}

/// Test-only: how many oracle assertions actually ran on this thread.
#[cfg(test)]
pub(crate) fn take_oracle_runs_for_test() -> usize {
    ORACLE_RUNS.with(|runs| runs.replace(0))
}

/// Runs `timed` without the per-publication oracle, for measurements that assert at phase ends.
/// It is thread-local: store work runs inline on the calling thread (`run_store_work`), so one
/// test never suppresses another's oracle.
#[cfg(test)]
pub(crate) fn with_row_oracle_disabled<T>(timed: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ROW_ORACLE.with(|oracle| oracle.set(self.0));
        }
    }
    let previous = ROW_ORACLE.with(|oracle| oracle.replace(false));
    let _restore = Restore(previous);
    timed()
}

/// Asserts the published rows materialise exactly the monolithic rebuild. The oracle stays a
/// test-only second implementation, so a row class that disagrees fails here. A rebuild or a row
/// materialisation that fails is a failure too: the oracle must never pass by not running.
#[cfg(test)]
pub(crate) fn assert_rows_match_oracle(store: &Store, account_id: AccountId) {
    if !ROW_ORACLE.with(Cell::get) {
        return;
    }
    ORACLE_RUNS.with(|runs| runs.set(runs.get() + 1));
    // The rows and the oracle are read one after the other; a concurrent evidence write in
    // between (another thread's accept) leaves the rows stale, not wrong, and the publication
    // that follows it runs its own oracle. Only one evidence revision is compared.
    let Ok(revision) = store.account_views().evidence_revision(account_id) else {
        panic!("account-view oracle could not read the evidence revision");
    };
    // The oracle reduces every pair from its evidence, never from the pair view cache the
    // published rows came through (M19 3.1: incremental equals full).
    let oracle = match peer_reduction::without_pair_view_cache(|| {
        prepare_rebuilt_account_view(store, account_id)
    }) {
        Ok(oracle) => oracle,
        // The oracle reads complete evidence, which a relationship publication still in flight
        // refuses. That is not a row mismatch; the publication that closes the gate publishes
        // the view and runs its own oracle.
        Err(AccountViewPublicationError::Store(
            hub_store::AccountViewEvidenceStoreError::PublicationInFlight,
        )) => return,
        Err(error) => panic!("account-view oracle rebuild failed: {error}"),
    };
    let rows = store
        .account_views()
        .materialize_current_checkpoint(account_id)
        .unwrap_or_else(|error| panic!("account-view oracle rows failed: {error}"));
    if store.account_views().evidence_revision(account_id).ok() != Some(revision) {
        return;
    }
    let rows = rows.expect("account-view oracle has a current view");
    assert_eq!(
        rows.as_ref(),
        oracle.checkpoint.checkpoint(),
        "account-view rows differ from the monolithic rebuild"
    );
}

/// Runs `rebuild`, which rebuilds and publishes an account view, again while its publication
/// loses to another write of the account's evidence, at most [`VIEW_PUBLICATION_ATTEMPTS`]
/// times. The view is derived data, so running it again is always safe; any other error
/// returns at once.
pub(crate) fn retry_view_publication<T>(
    mut rebuild: impl FnMut() -> Result<T, RebuildAccountViewError>,
) -> Result<T, RebuildAccountViewError> {
    for _ in 1..VIEW_PUBLICATION_ATTEMPTS {
        match rebuild() {
            Err(error) if lost_view_publication(&error) => {}
            result => return result,
        }
    }
    rebuild()
}

/// SW-23: whether a per-peer refresh honours the relationship publication gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublicationGate {
    /// An ordinary reader: refused while any publication of the account is in flight.
    Honour,
    /// The publication itself, reading under the gate it holds.
    OwnPublication,
}

/// Whether `error` is a view publication that lost to another write of the account's evidence
/// (`CandidateChanged`), which the same rebuild run again may win. A caller that already loops
/// runs it again itself rather than nesting [`retry_view_publication`].
pub(crate) fn lost_view_publication(error: &RebuildAccountViewError) -> bool {
    matches!(
        error,
        RebuildAccountViewError::Store(AccountViewCheckpointStoreError::CandidateChanged)
    )
}

pub(crate) fn prepare_account_view_publication(
    store: &Store,
    account_id: AccountId,
    packet_id: PacketId,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_publication_candidate(account_id, packet_id)?;
    prepare_account_view_from_evidence(store, evidence, true, None)
}

pub(crate) fn prepare_rebuilt_account_view(
    store: &Store,
    account_id: AccountId,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    prepare_rebuilt_account_view_with_authority(store, account_id, None)
}

pub(crate) fn prepare_rebuilt_account_view_with_authority(
    store: &Store,
    account_id: AccountId,
    authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_checkpoint_candidate(account_id)?;
    let authority = match authority {
        Some(authority) => {
            let durable_frontier = store.governance().persisted_frontier_token(account_id)?;
            (authority.governance().reduction().governance_heads == durable_frontier)
                .then_some(authority)
        }
        None => None,
    };
    prepare_account_view_from_evidence(store, evidence, false, authority)
}

/// SW-23: the account's current view for a read-only fold -- the Space
/// directory -- which publishes nothing. A relationship publication in
/// flight holds a publication gate until its own view is published; a read
/// must not wait on it, so this folds the complete current evidence without
/// publishing.
pub(crate) fn prepare_account_view_for_reading(
    store: &Store,
    account_id: AccountId,
    authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let evidence = store.account_views().load_read_candidate(account_id)?;
    let authority = match authority {
        Some(authority) => {
            let durable_frontier = store.governance().persisted_frontier_token(account_id)?;
            (authority.governance().reduction().governance_heads == durable_frontier)
                .then_some(authority)
        }
        None => None,
    };
    prepare_account_view_from_evidence(store, evidence, false, authority)
}

/// M19 3.4: the account half of the current view for a read that needs only the account's own
/// core -- its domain operations, its Space directory -- and publishes nothing. It reads no
/// relationship and folds no pair, so no relationship publication's gate refuses it (SW-23).
pub(crate) fn prepare_account_reduction_for_reading(
    store: &Store,
    account_id: AccountId,
    authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<hub_viewbase::AccountReduction, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_account_evidence_in_read(account_id)?;
    let authority = match authority {
        Some(authority) => {
            let durable_frontier = store.governance().persisted_frontier_token(account_id)?;
            (authority.governance().reduction().governance_heads == durable_frontier)
                .then_some(authority)
        }
        None => None,
    };
    Ok(peer_reduction::prepare_account_part(account_id, evidence, authority)?.base)
}

pub(crate) fn prepare_checkpoint_candidate_with_peer_governance(
    store: &Store,
    account_id: AccountId,
) -> Result<Option<PreparedAccountViewPublication>, AccountViewPublicationError> {
    let evidence = store
        .account_views()
        .load_checkpoint_candidate(account_id)?;
    if evidence.peer_governance().is_empty() {
        return Ok(None);
    }
    prepare_account_view_from_evidence(store, evidence, false, None).map(Some)
}

fn prepare_account_view_from_evidence(
    store: &Store,
    evidence: UntrustedAccountViewEvidence,
    _finalize_publication: bool,
    cached_authority: Option<&crate::CurrentManifestAuthority>,
) -> Result<PreparedAccountViewPublication, AccountViewPublicationError> {
    let account_id = evidence.account_id();
    let cached_authority = cached_authority.filter(|authority| {
        authority.manifest().id_body.account_id == account_id
            && authority.governance().reduction().governance_heads == evidence.governance_frontier()
            && crate::canonical_governance_set_matches(
                authority.operations(),
                evidence.governance(),
            )
    });
    #[cfg(test)]
    let used_cached_authority = cached_authority.is_some();
    let validated_governance = if cached_authority.is_none() {
        Some(validate_complete_governance(
            account_id,
            evidence.governance(),
        )?)
    } else {
        None
    };
    let local_governance = cached_authority.map_or_else(
        || {
            validated_governance
                .as_ref()
                .expect("uncached governance is validated")
        },
        crate::CurrentManifestAuthority::governance,
    );
    if local_governance.reduction().governance_heads != evidence.governance_frontier() {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    if evidence
        .manifests()
        .iter()
        .any(|manifest| manifest.id_body.account_id != account_id)
    {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    let owned_manifests = match cached_authority {
        Some(authority)
            if evidence
                .manifests()
                .iter()
                .any(|manifest| manifest.manifest_id != authority.manifest().manifest_id) =>
        {
            Some(extend_manifest_catalog(
                account_id,
                authority.catalog().clone(),
                authority.manifest().manifest_id,
                evidence.manifests(),
            )?)
        }
        Some(_) => None,
        None => Some(build_manifest_catalog(
            account_id,
            local_governance,
            evidence.governance(),
            evidence.manifests(),
        )?),
    };
    let local_manifests = owned_manifests.as_ref().map_or_else(
        || {
            cached_authority
                .expect("cached authority without historical manifests")
                .catalog()
        },
        |catalog| catalog,
    );
    let anchor_generation = evidence.reduction_anchor();
    let (applied_checkpoint, source_reductions, account_documents, rotation_diagnostics) =
        reduce_local_account_evidence(
            account_id,
            local_governance,
            local_manifests,
            &evidence,
            anchor_generation,
        )?;
    let document_catalog = DocumentCatalog::new(account_id, &account_documents)?;
    let input = AccountReducerInput {
        account_id,
        governance: local_governance,
        sources: &source_reductions,
        documents: &document_catalog,
    };
    let base = match applied_checkpoint.as_ref() {
        Some(checkpoint) => reduce_account_with_rotation(input, checkpoint)?,
        None => reduce_account(input)?,
    };
    let accepted_source_operations = source_reductions
        .iter()
        .flat_map(SourceReduction::accepted)
        .collect::<Vec<_>>();
    let policies_by_peer =
        hub_viewbase::group_private_policies_by_peer(account_id, &accepted_source_operations);
    let policy_digests = policies_by_peer
        .iter()
        .map(|(peer, policies)| (*peer, peer_policy_digest(policies)))
        .collect::<BTreeMap<_, _>>();
    let peer_contexts = build_peer_contexts(store, account_id, evidence.peer_governance())?;
    let (relationships, unrelated_blocks, unrelated_intervals) = reduce_relationships(
        store,
        account_id,
        &evidence,
        local_governance,
        local_manifests,
        &peer_contexts,
        &accepted_source_operations,
        &policies_by_peer,
    )?;
    let built = build_account_view(&base, &relationships, evidence.evidence_token())?;
    let frontier =
        build_evidence_frontier(&evidence, built.snapshot().id_body.source_heads.clone())?;
    let checkpoint = prepare_account_view_checkpoint_with_intervals(
        &built,
        frontier,
        unrelated_blocks,
        unrelated_intervals,
    )?
    .with_policy_digests(policy_digests)
    .with_anchor_generation(
        applied_checkpoint
            .as_ref()
            .map(hub_viewbase::checkpoint::AppliedAccountCheckpoint::core_generation),
    );
    Ok(PreparedAccountViewPublication {
        evidence,
        checkpoint: Arc::new(checkpoint),
        document_catalog,
        base,
        relationships,
        sources: source_reductions,
        applied_checkpoint,
        rotation_diagnostics,
        revoked: hub_viewbase::checkpoint::revoked_selectors(local_governance),
        #[cfg(test)]
        used_cached_authority,
    })
}

#[expect(
    clippy::type_complexity,
    reason = "Checkpoint loading returns its applied checkpoint, source reductions and document descriptors."
)]
fn reduce_local_account_evidence(
    account_id: AccountId,
    governance: &CompleteGovernance,
    manifests: &ManifestCatalog,
    evidence: &UntrustedAccountViewEvidence,
    anchor_generation: u32,
) -> Result<
    (
        Option<AppliedAccountCheckpoint>,
        Vec<SourceReduction>,
        Vec<hub_core::governance::DocumentIdBody>,
        Vec<hub_viewbase::checkpoint::RotationDiagnostic>,
    ),
    AccountViewPublicationError,
> {
    let mut operations_by_selector =
        BTreeMap::<(hub_core::ids::DeviceId, u32), Vec<SignedOp>>::new();
    let mut canonical = HashSet::new();
    for source in evidence.sources() {
        let selector = (source.selector.device_id, source.selector.device_generation);
        for operation in &source.operations {
            canonical.insert(encode_canonical_body(operation)?);
            operations_by_selector
                .entry(selector)
                .or_default()
                .push(operation.clone());
        }
    }
    let mut descriptors = evidence.origin_descriptors().to_vec();
    let mut rotations = BTreeMap::new();
    for document in evidence.documents().iter().filter(|document| {
        document.descriptor.descriptor_kind == SyncDocumentDescriptorKind::ACCOUNT
    }) {
        let body = document
            .descriptor
            .account
            .clone()
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        let descriptor = AccountDocumentDescriptor::new(account_id, body.clone())?;
        // An account-core container of generation two or more carries original operations of
        // its earlier generations (P-ACCOUNT-LOG AL6 B1); explicit carry keys bind their descriptors.
        let (extracted, heads) = SignedOpDocument::extract_saved(
            descriptor.clone(),
            &document.bytes,
            DocumentLimits::production(),
        )?;
        if heads != document.heads {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        if let Some(container) = RotatingCheckpointDocument::from_extracted(&descriptor, &extracted)
        {
            rotations.insert(container.generation(), container);
        }
        descriptors.push(body);
        descriptors.extend(extracted.origin_descriptors);
        for operation in extracted.operations {
            if !canonical.insert(encode_canonical_body(&operation)?) {
                continue;
            }
            let body = &operation.unsigned.id_body;
            operations_by_selector
                .entry((body.author_device_id, body.author_device_generation))
                .or_default()
                .push(operation);
        }
    }
    descriptors.sort_by_key(|body| {
        hub_core::governance::derive_document_id(body)
            .expect("validated account document descriptor derives")
    });
    descriptors.dedup();
    let catalog = DocumentCatalog::new(account_id, &descriptors)?;
    // Every chain reduces under the account's winning checkpoint, which links a covered selector
    // over its pruned operations (P-ACCOUNT-LOG AL5). A container whose rotating checkpoint does
    // not apply yet leaves the account under the previous checkpoint; it never blocks the view.
    let reduced = hub_viewbase::checkpoint::reduce_verified_account_sources_with_rotation(
        account_id,
        governance,
        &operations_by_selector,
        manifests,
        &catalog,
        &rotations,
        anchor_generation,
    );
    let rotation_diagnostics = reduced.rotation_diagnostics().to_vec();
    let unknown_to_this_build = rotation_diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                diagnostic,
                hub_viewbase::checkpoint::RotationDiagnostic::UnknownToThisBuild { .. }
            )
        })
        .count();
    if unknown_to_this_build > 0 {
        tracing::warn!(
            code = crate::account_checkpoint::AccountCheckpointDiagnostic::CheckpointUnknownToThisBuild.code(),
            count = unknown_to_this_build,
            "account view: a checkpoint carries an extension field this build does not know; update this build"
        );
    }
    for diagnostic in &rotation_diagnostics {
        match diagnostic {
            hub_viewbase::checkpoint::RotationDiagnostic::GenerationBeyondAnchorWindow {
                ..
            } => {
                tracing::warn!(
                    ?diagnostic,
                    code = "account_core_generation_window_exceeded",
                    "account view: this device is beyond its account-core anchor window; pair it again"
                );
            }
            hub_viewbase::checkpoint::RotationDiagnostic::UnknownToThisBuild { .. } => {}
            _ => tracing::debug!(
                ?diagnostic,
                "account view: rotating checkpoint not applied as is"
            ),
        }
    }
    let (applied, by_selector) = reduced.into_parts();
    let mut reductions = Vec::with_capacity(by_selector.len());
    for reduction in by_selector.into_values() {
        reductions.push(reduction?);
    }
    Ok((applied, reductions, descriptors, rotation_diagnostics))
}

/// A peer's validated context as the account view reduces it (H8).
type PeerContext = hub_store::ValidatedPeerContext;
mod request_nodes;
#[cfg(test)]
pub(crate) use request_nodes::take_request_verdicts_computed_for_test;
mod request_parents;
pub(crate) use request_parents::{PairRequestEvidence, accepted_pair_events, requested_parents};
#[cfg(test)]
pub(crate) use request_parents::{evidence_loads_for_test, reset_evidence_loads_for_test};

/// H8: the identity of everything `peer_context` reads for one peer: the governance evidence
/// set's hash (which covers every operation id and envelope digest) with its frontier revision,
/// and the ids of the historical manifests it carries. A rebuild keys its cache by this.
fn peer_context_key(peer: &AccountViewPeerGovernanceEvidence) -> [u8; 32] {
    let frontier = peer
        .frontier
        .as_ref()
        .expect("a cached peer has a frontier");
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-peer-context.v1");
    hasher.update(frontier.evidence_set_hash.as_bytes());
    hasher.update(&frontier.revision.to_le_bytes());
    hasher.update(&(peer.manifests.len() as u64).to_le_bytes());
    for manifest in &peer.manifests {
        hasher.update(manifest.manifest_id.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// H8: the peer contexts of `peers`, reusing the one validated for an unchanged evidence
/// identity and validating only a peer whose governance moved.
fn build_peer_contexts(
    store: &Store,
    local_account: AccountId,
    peers: &[AccountViewPeerGovernanceEvidence],
) -> Result<BTreeMap<AccountId, std::sync::Arc<PeerContext>>, AccountViewPublicationError> {
    let contexts = build_peer_contexts_without_retaining(store, local_account, peers)?;
    let present = peers
        .iter()
        .filter(|peer| peer.frontier.is_some())
        .map(|peer| peer.peer_account)
        .collect::<BTreeSet<_>>();
    store
        .account_views()
        .retain_peer_contexts(local_account, &present);
    Ok(contexts)
}

/// [`build_peer_contexts`] without dropping the contexts of peers outside `peers`: the
/// per-peer refresh builds one peer's context per pass and retains the row set once it commits.
fn build_peer_contexts_without_retaining(
    store: &Store,
    local_account: AccountId,
    peers: &[AccountViewPeerGovernanceEvidence],
) -> Result<BTreeMap<AccountId, std::sync::Arc<PeerContext>>, AccountViewPublicationError> {
    let mut contexts = BTreeMap::new();
    for peer in peers.iter().filter(|peer| peer.frontier.is_some()) {
        let key = peer_context_key(peer);
        let context = match store.account_views().cached_peer_context(
            local_account,
            peer.peer_account,
            &key,
        ) {
            Some(context) => context,
            None => {
                #[cfg(test)]
                hub_store::record_peer_context_validation_for_test();
                // VB-3: a peer whose governance or manifests do not validate -- its manifests'
                // closures past the validation budget, say -- is buffered alone: its
                // relationship reduces as with no authority, and every other peer's view still
                // builds.
                let context = match peer_context(peer) {
                    Ok(context) => context,
                    Err(AccountViewPublicationError::EvidenceMismatch) => {
                        return Err(AccountViewPublicationError::EvidenceMismatch);
                    }
                    Err(error) => {
                        tracing::warn!(
                            peer = ?peer.peer_account,
                            %error,
                            "account view: a peer's governance does not validate; its authority is buffered"
                        );
                        continue;
                    }
                };
                let context = std::sync::Arc::new(context);
                store.account_views().remember_peer_context(
                    local_account,
                    peer.peer_account,
                    key,
                    std::sync::Arc::clone(&context),
                );
                context
            }
        };
        contexts.insert(peer.peer_account, context);
    }
    Ok(contexts)
}

/// The uncached computation: H8's test-only oracle and the cache's miss path.
fn peer_context(
    peer: &AccountViewPeerGovernanceEvidence,
) -> Result<PeerContext, AccountViewPublicationError> {
    let governance = validate_complete_governance(peer.peer_account, &peer.operations)?;
    let current = governance
        .reduction()
        .manifest
        .clone()
        .map_err(hub_viewbase::AccountReduceError::from)?;
    let mut manifests = ManifestCatalog::new();
    manifests.seed_from_complete_governance(&current, &peer.operations, &governance)?;
    let anchor = manifests.trusted_manifest_anchor(current.manifest_id)?;
    let known_operations = peer
        .operations
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    for manifest in &peer.manifests {
        if manifest.id_body.account_id != peer.peer_account {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
    }
    manifests.insert_store_trusted_batch(
        peer.manifests.iter().filter(|manifest| {
            let available = manifest
                .id_body
                .governance_heads
                .as_slice()
                .iter()
                .all(|head| known_operations.contains(head));
            if !available {
                tracing::warn!(
                    peer = ?peer.peer_account,
                    manifest = ?manifest.manifest_id,
                    "account view: peer manifest awaits governance refresh"
                );
            }
            available && manifest.manifest_id != current.manifest_id
        }),
        &anchor,
    )?;
    Ok(PeerContext {
        governance,
        manifests,
    })
}

fn peer_policy_digest(policies: &[&hub_viewbase::AcceptedSourceOperation]) -> [u8; 32] {
    if policies.is_empty() {
        return hub_core::account_view::empty_peer_policy_digest();
    }
    let mut hasher = blake3::Hasher::new_derive_key("hub.account-view-peer-policy.v1");
    hasher.update(&(policies.len() as u64).to_be_bytes());
    for policy in policies {
        hasher.update(policy.operation().unsigned.operation_id.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn build_manifest_catalog(
    account_id: AccountId,
    governance: &CompleteGovernance,
    operations: &[hub_core::governance::GovernanceEnvelope],
    persisted: &[hub_core::manifest::DeviceManifest],
) -> Result<ManifestCatalog, AccountViewPublicationError> {
    let current = governance
        .reduction()
        .manifest
        .clone()
        .map_err(hub_viewbase::AccountReduceError::from)?;
    let mut catalog = ManifestCatalog::new();
    catalog.seed_from_complete_governance(&current, operations, governance)?;
    extend_manifest_catalog(account_id, catalog, current.manifest_id, persisted)
}

fn extend_manifest_catalog(
    account_id: AccountId,
    mut catalog: ManifestCatalog,
    current_manifest_id: hub_core::ids::ManifestId,
    persisted: &[hub_core::manifest::DeviceManifest],
) -> Result<ManifestCatalog, AccountViewPublicationError> {
    let anchor = catalog.trusted_manifest_anchor(current_manifest_id)?;
    for manifest in persisted {
        if manifest.id_body.account_id != account_id {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
    }
    catalog.insert_store_trusted_batch(
        persisted
            .iter()
            .filter(|manifest| manifest.manifest_id != current_manifest_id),
        &anchor,
    )?;
    Ok(catalog)
}

pub(crate) fn validate_synced_relationship_records(
    store: &Store,
    local_account: AccountId,
    descriptor: &RelationshipDocumentIdBody,
    records: &[RelationshipDocumentRecord],
    evidence: &UntrustedAccountViewEvidence,
) -> Result<Vec<RelationshipLaneReduction>, AccountViewPublicationError> {
    if evidence.account_id() != local_account || descriptor.owner_account != local_account {
        return Err(AccountViewPublicationError::SyncedRelationshipDescriptorMismatch);
    }
    let local_governance = validate_complete_governance(local_account, evidence.governance())?;
    if local_governance.reduction().governance_heads != evidence.governance_frontier() {
        return Err(AccountViewPublicationError::SyncedRelationshipGovernanceMismatch);
    }
    let local_manifests = build_manifest_catalog(
        local_account,
        &local_governance,
        evidence.governance(),
        evidence.manifests(),
    )?;
    let peers = build_peer_contexts(store, local_account, evidence.peer_governance())?;
    let grouped = group_relationship_records(descriptor, records)?;
    reduce_relationship_lanes(
        local_account,
        descriptor.peer_account,
        &local_governance,
        &local_manifests,
        &peers,
        grouped,
        MissingPeerAuthority::Reject,
    )
}

#[derive(Default)]
struct GroupedRelationshipRecords {
    events: BTreeMap<RelationshipLaneSelector, Vec<SignedRelationshipEvent>>,
    openings: BTreeMap<RelationshipLaneSelector, Vec<RelationshipLaneFreezeOpening>>,
    requests: Vec<hub_core::mailbox::request::RequestPlain>,
}

impl GroupedRelationshipRecords {
    /// L11: leaves out every record of the `retired` incarnations, so a pair reduces over its
    /// live incarnations alone, on a holder that still holds a retired one's records as on one
    /// that deleted them.
    fn drop_incarnations(
        &mut self,
        retired: &BTreeSet<hub_core::ids::RelationshipEventId>,
    ) -> Result<(), AccountViewPublicationError> {
        if retired.is_empty() {
            return Ok(());
        }
        self.events
            .retain(|selector, _| !retired.contains(&selector.incarnation));
        self.openings
            .retain(|selector, _| !retired.contains(&selector.incarnation));
        let mut kept = Vec::with_capacity(self.requests.len());
        for request in std::mem::take(&mut self.requests) {
            let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                &request,
            )?;
            if !retired.contains(
                &hub_core::relationship_publication::relationship_request_incarnation(
                    &request, node,
                ),
            ) {
                kept.push(request);
            }
        }
        self.requests = kept;
        Ok(())
    }

    /// REL-22: the incarnations of the request records the pair holds. A peer's lane events
    /// count only in an incarnation one of them started, so junk lanes under made-up
    /// incarnations take no selector place and never deny the peer's direction.
    fn request_incarnations(
        &self,
    ) -> Result<BTreeSet<hub_core::ids::RelationshipEventId>, AccountViewPublicationError> {
        let mut incarnations = BTreeSet::new();
        for request in &self.requests {
            let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                request,
            )?;
            incarnations.insert(
                hub_core::relationship_publication::relationship_request_incarnation(request, node),
            );
        }
        Ok(incarnations)
    }

    /// REL-22: leaves out every lane of an incarnation no request node of the pair starts:
    /// `held` names the incarnations of the request records the pair holds and of the request
    /// nodes its reduction kept (current or historical). Retired incarnations are gone already
    /// ([`Self::drop_incarnations`]), on a holder that pruned their nodes as on one that kept
    /// them.
    fn retain_request_incarnations(&mut self, held: &BTreeSet<hub_core::ids::RelationshipEventId>) {
        self.events
            .retain(|selector, _| held.contains(&selector.incarnation));
        self.openings
            .retain(|selector, _| held.contains(&selector.incarnation));
    }

    fn push(&mut self, record: DecodedRelationshipRecord) {
        match record {
            DecodedRelationshipRecord::Event(selector, event) => {
                self.events.entry(selector).or_default().push(event);
            }
            DecodedRelationshipRecord::Opening(selector, opening) => {
                self.openings.entry(selector).or_default().push(opening);
            }
            DecodedRelationshipRecord::Request(request) => self.requests.push(request),
        }
    }

    /// Every freeze opening must open a lane the records hold.
    fn checked(self) -> Result<Self, AccountViewPublicationError> {
        if self
            .openings
            .keys()
            .any(|selector| !self.events.contains_key(selector))
        {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        Ok(self)
    }
}

/// One relationship document record, decoded and checked against its pair.
#[derive(Clone)]
enum DecodedRelationshipRecord {
    Event(RelationshipLaneSelector, SignedRelationshipEvent),
    Opening(RelationshipLaneSelector, RelationshipLaneFreezeOpening),
    Request(hub_core::mailbox::request::RequestPlain),
}

/// Decodes `record` for `descriptor`'s pair; `None` for a request that does not belong to it,
/// which stays inert in the document.
fn decode_relationship_record(
    descriptor: &RelationshipDocumentIdBody,
    record: &RelationshipDocumentRecord,
) -> Result<Option<DecodedRelationshipRecord>, AccountViewPublicationError> {
    if record.validate_for_descriptor(descriptor).is_err() {
        if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            return Ok(None);
        }
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    Ok(Some(
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
            let body = &event.unsigned.id_body;
            DecodedRelationshipRecord::Event(RelationshipLaneSelector::of_body(body), event)
        } else if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
                hub_core::mailbox::request::RequestPlain,
            >(record.value.as_slice())?;
            DecodedRelationshipRecord::Request(request)
        } else {
            let opening =
                decode_canonical_body::<RelationshipLaneFreezeOpening>(record.value.as_slice())?;
            let head = &opening.lane_head;
            DecodedRelationshipRecord::Opening(RelationshipLaneSelector::of_head(head), opening)
        },
    ))
}

fn group_relationship_records(
    descriptor: &RelationshipDocumentIdBody,
    records: &[RelationshipDocumentRecord],
) -> Result<GroupedRelationshipRecords, AccountViewPublicationError> {
    let mut grouped = GroupedRelationshipRecords::default();
    for record in records {
        if let Some(decoded) = decode_relationship_record(descriptor, record)? {
            grouped.push(decoded);
        }
    }
    grouped.checked()
}

/// A record's place in its document: events and requests by event id, freeze openings by
/// evidence id. Grouping in this order gives each lane its records in document order.
type RecordPlace = (u8, [u8; 32]);

fn record_place(record: &RelationshipDocumentRecord) -> RecordPlace {
    if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING {
        (
            2,
            record
                .freeze_evidence_id
                .map_or([0; 32], |id| id.into_bytes()),
        )
    } else {
        (1, record.event_id.map_or([0; 32], |id| id.into_bytes()))
    }
}

/// One pair document's decoded records at some heads.
type DecodedRecords = BTreeMap<RecordPlace, Option<DecodedRelationshipRecord>>;

struct DecodedDocument {
    used: u64,
    /// The estimated memory of the revision decoded: what the entry counts toward the bound.
    weight: usize,
    heads: Vec<[u8; 32]>,
    records: Arc<DecodedRecords>,
    /// Each record's place by its change hash: a newer revision without a change (ADR 0065
    /// pruning) drops that record's place.
    places: Arc<BTreeMap<[u8; 32], RecordPlace>>,
}

/// M19 3.2: each pair document's decoded records at its last heads. Like the loaded documents
/// it is keyed by the exact heads, so a stale entry is never used, and a newer revision decodes
/// only the records past them; a revision pruned of some records drops theirs. A memory cache
/// bounded by the saved bytes of the documents it decoded; the least recently used pair leaves
/// first, in O(log n).
static DECODED_DOCUMENTS: Mutex<DecodedDocuments> = Mutex::new(DecodedDocuments {
    used: 0,
    bytes: 0,
    entries: BTreeMap::new(),
    order: BTreeMap::new(),
});
/// bound: live -- an in-memory cache bounded by the memory it decoded; the least recently used
/// pair leaves first.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const DECODED_DOCUMENTS_BYTES: usize = 128 * 1024 * 1024;
/// bound: live -- an in-memory cache bounded by the memory it decoded; the least recently used
/// pair leaves first. Phones hold a quarter of it.
#[cfg(any(target_os = "android", target_os = "ios"))]
const DECODED_DOCUMENTS_BYTES: usize = 32 * 1024 * 1024;
/// Review of eaf8d5827: decoded records and their index take several times the saved
/// (compressed) bytes they came from; an entry counts this estimate of its memory.
const DECODED_MEMORY_PER_SAVED_BYTE: usize = 4;

struct DecodedDocuments {
    used: u64,
    bytes: usize,
    entries: BTreeMap<[u8; 68], DecodedDocument>,
    /// Every pair held, by when it was last used: the first is the next to leave.
    order: BTreeMap<u64, [u8; 68]>,
}

impl DecodedDocuments {
    fn touch(&mut self, key: &[u8; 68]) -> Option<&DecodedDocument> {
        self.used += 1;
        let used = self.used;
        let decoded = self.entries.get_mut(key)?;
        self.order.remove(&decoded.used);
        self.order.insert(used, *key);
        decoded.used = used;
        Some(decoded)
    }

    fn remove(&mut self, key: &[u8; 68]) {
        if let Some(removed) = self.entries.remove(key) {
            self.order.remove(&removed.used);
            self.bytes = self.bytes.saturating_sub(removed.weight);
        }
    }

    fn insert(&mut self, key: [u8; 68], mut decoded: DecodedDocument) {
        self.remove(&key);
        while self.bytes.saturating_add(decoded.weight) > DECODED_DOCUMENTS_BYTES {
            let Some(oldest) = self.order.first_key_value().map(|(_, key)| *key) else {
                break;
            };
            self.remove(&oldest);
        }
        if decoded.weight > DECODED_DOCUMENTS_BYTES {
            return;
        }
        self.used += 1;
        decoded.used = self.used;
        self.order.insert(decoded.used, key);
        self.bytes += decoded.weight;
        self.entries.insert(key, decoded);
    }
}

/// Drops every pair's decoded records, so nothing of an account that left stays in this
/// process (an account swap).
pub(crate) fn forget_decoded_relationship_records() {
    let mut held = DECODED_DOCUMENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *held = DecodedDocuments {
        used: 0,
        bytes: 0,
        entries: BTreeMap::new(),
        order: BTreeMap::new(),
    };
}

fn decoded_document_key(descriptor: &RelationshipDocumentIdBody) -> [u8; 68] {
    let mut key = [0_u8; 68];
    key[..32].copy_from_slice(descriptor.owner_account.as_bytes());
    key[32..64].copy_from_slice(descriptor.peer_account.as_bytes());
    key[64..].copy_from_slice(&descriptor.generation.to_be_bytes());
    key
}

#[cfg(test)]
thread_local! {
    /// Pair document records decoded on this thread since the last call.
    static RECORDS_DECODED: Cell<usize> = const { Cell::new(0) };
}

/// Test-only: how many pair document records were decoded on this thread since the last call.
#[cfg(test)]
pub(crate) fn take_records_decoded_for_test() -> usize {
    RECORDS_DECODED.with(|decoded| decoded.replace(0))
}

/// M19 3.2: the pair document's records grouped by lane. The document is taken loaded at its
/// heads, and only the records added since the pair's last decoded revision are decoded; the
/// result equals [`group_relationship_records`] over every record in document order.
fn grouped_pair_records(
    descriptor: &RelationshipDocumentIdBody,
    document: &AccountViewDocumentEvidence,
) -> Result<GroupedRelationshipRecords, AccountViewPublicationError> {
    if document.descriptor.relationship.as_ref() != Some(descriptor) {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
    // The oracle decodes every record of the revision, never from what an earlier one decoded.
    #[cfg(test)]
    if peer_reduction::pair_view_cache_bypassed() {
        let mut relationship =
            RelationshipDocument::load_uncached(descriptor.clone(), &document.bytes)?;
        if relationship.heads() != document.heads {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        return group_relationship_records(descriptor, &relationship.records()?);
    }
    let key = decoded_document_key(descriptor);
    let previous = {
        let mut held = DECODED_DOCUMENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        held.touch(&key).map(|decoded| {
            (
                decoded.heads.clone(),
                Arc::clone(&decoded.records),
                Arc::clone(&decoded.places),
            )
        })
    };
    let records = match previous {
        Some((heads, records, _)) if heads == document.heads => records,
        previous => {
            let mut relationship = RelationshipDocument::load_at(
                descriptor.clone(),
                &document.heads,
                &document.bytes,
            )?;
            if relationship.heads() != document.heads {
                return Err(AccountViewPublicationError::EvidenceMismatch);
            }
            // Each change is one standalone record, so the heads are every change: the records
            // of changes the previous heads lack are new, and those of previous heads this
            // revision lacks were pruned away.
            let (previous_heads, mut decoded, mut places) = match previous {
                Some((heads, records, places)) => (heads, (*records).clone(), (*places).clone()),
                None => (Vec::new(), DecodedRecords::new(), BTreeMap::new()),
            };
            for head in &previous_heads {
                if document.heads.binary_search(head).is_err()
                    && let Some(place) = places.remove(head)
                {
                    decoded.remove(&place);
                }
            }
            let added = relationship.records_since(&previous_heads);
            #[cfg(test)]
            RECORDS_DECODED.with(|count| count.set(count.get() + added.len()));
            for (hash, record) in &added {
                let place = record_place(record);
                places.insert(*hash, place);
                decoded.insert(place, decode_relationship_record(descriptor, record)?);
            }
            let decoded = Arc::new(decoded);
            let mut held = DECODED_DOCUMENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            held.insert(
                key,
                DecodedDocument {
                    used: 0,
                    weight: document
                        .bytes
                        .len()
                        .saturating_mul(DECODED_MEMORY_PER_SAVED_BYTE)
                        .max(1),
                    heads: document.heads.clone(),
                    records: Arc::clone(&decoded),
                    places: Arc::new(places),
                },
            );
            decoded
        }
    };
    let mut grouped = GroupedRelationshipRecords::default();
    for record in records.values().flatten() {
        grouped.push(record.clone());
    }
    grouped.checked()
}

#[derive(Clone, Copy)]
enum MissingPeerAuthority {
    Buffer,
    Reject,
}

#[allow(clippy::too_many_arguments)]
fn reduce_relationship_lanes(
    local_account: AccountId,
    peer_account: AccountId,
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, std::sync::Arc<PeerContext>>,
    grouped: GroupedRelationshipRecords,
    missing_peer_authority: MissingPeerAuthority,
) -> Result<Vec<RelationshipLaneReduction>, AccountViewPublicationError> {
    let mut reductions = Vec::new();
    let local_revokes = local_governance
        .reduction()
        .devices
        .iter()
        .flat_map(|device| &device.generations)
        .flat_map(|generation| {
            generation.freezes.iter().chain(
                generation
                    .restatements
                    .iter()
                    .map(|restatement| &restatement.freeze),
            )
        })
        .map(|freeze| freeze.governance_op_id)
        .collect::<BTreeSet<_>>();
    let peer_revokes = peers
        .get(&peer_account)
        .into_iter()
        .flat_map(|peer| &peer.governance.reduction().devices)
        .flat_map(|device| &device.generations)
        .flat_map(|generation| {
            generation.freezes.iter().chain(
                generation
                    .restatements
                    .iter()
                    .map(|restatement| &restatement.freeze),
            )
        })
        .map(|freeze| freeze.governance_op_id)
        .collect::<BTreeSet<_>>();
    for (selector, lane_events) in grouped.events {
        let (governance, manifests) = if selector.event_account == local_account {
            (local_governance, local_manifests)
        } else {
            let Some(peer) = peers.get(&peer_account) else {
                if matches!(missing_peer_authority, MissingPeerAuthority::Buffer) {
                    continue;
                }
                return Err(AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing);
            };
            (&peer.governance, &peer.manifests)
        };
        // The other account's removals never freeze this lane: a removed requester device only
        // commits this lane's acceptance of its request, which the lane keeps as evidence.
        let (foreign_revokes, requester) = if selector.event_account == local_account {
            (
                &peer_revokes,
                peers.get(&peer_account).map(|peer| &peer.governance),
            )
        } else {
            (&local_revokes, Some(local_governance))
        };
        let (acceptor_openings, openings): (Vec<_>, Vec<_>) = grouped
            .openings
            .get(&selector)
            .into_iter()
            .flatten()
            .cloned()
            .partition(|opening| foreign_revokes.contains(&opening.revoke_governance_op_id));
        let mut reduction = reduce_relationship_lane(RelationshipLaneInput {
            selector,
            governance,
            events: &lane_events,
            freeze_openings: &openings,
            manifests,
        })?;
        if let Some(requester) = requester.filter(|_| !acceptor_openings.is_empty()) {
            reduction.admit_acceptor_freeze_openings(requester, &acceptor_openings);
        }
        reductions.push(reduction);
    }
    Ok(reductions)
}

#[expect(
    clippy::type_complexity,
    reason = "The pair projection returns contacts, retirement identities and block intervals together."
)]
#[expect(
    clippy::too_many_arguments,
    reason = "The oracle binds the evidence, its account part, peer contexts and the policy grouping."
)]
fn reduce_relationships(
    store: &Store,
    local_account: AccountId,
    evidence: &UntrustedAccountViewEvidence,
    local_governance: &CompleteGovernance,
    local_manifests: &ManifestCatalog,
    peers: &BTreeMap<AccountId, std::sync::Arc<PeerContext>>,
    source_operations: &[&hub_viewbase::AcceptedSourceOperation],
    policies_by_peer: &BTreeMap<AccountId, Vec<&hub_viewbase::AcceptedSourceOperation>>,
) -> Result<
    (
        Vec<AccountRelationshipView>,
        BTreeMap<AccountId, OperationId>,
        BTreeMap<AccountId, Vec<hub_viewbase::BlockInterval>>,
    ),
    AccountViewPublicationError,
> {
    #[cfg(test)]
    WHOLE_ACCOUNT_FOLDS.with(|folds| folds.set(folds.get() + 1));
    let documents = evidence
        .documents()
        .iter()
        .filter_map(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .map(|descriptor| (descriptor.peer_account, document))
        })
        .collect::<BTreeMap<_, _>>();
    // VB-5: each policy is decoded once and each pair reduced over its own policies.
    let peer_policies = |peer_account: AccountId| {
        policies_by_peer
            .get(&peer_account)
            .map_or(&[][..], Vec::as_slice)
    };
    let authority = peer_reduction::PairAuthority {
        local_account,
        local_operations: evidence.governance(),
        local_governance,
        local_manifests,
        local_dep: peer_reduction::local_dep(evidence.governance_frontier(), evidence.manifests()),
        peers,
    };
    let mut views = Vec::new();
    for reservation in evidence.reservations() {
        let peer_account = reservation.descriptor.peer_account;
        let view = peer_reduction::reduce_pair_view(
            store,
            &authority,
            reservation,
            documents.get(&peer_account).copied(),
            evidence
                .peer_governance()
                .iter()
                .find(|peer| peer.peer_account == peer_account),
            peer_policies(peer_account),
        )?;
        views.push(Arc::unwrap_or_clone(view));
    }
    let reserved: BTreeSet<AccountId> = evidence
        .reservations()
        .iter()
        .map(|reservation| reservation.descriptor.peer_account)
        .collect();
    store
        .account_views()
        .retain_pair_views(local_account, &reserved);
    // P-NO-CAPS D2: an account blocked with nothing else between the two -- no request, so
    // no relationship document reserved -- has its pair reduced over no public event. A block
    // that stands goes to the block index, never to the contacts, so no count refuses it and
    // it takes no relationship slot.
    let mut unrelated_blocks = BTreeMap::new();
    let mut unrelated_intervals = BTreeMap::new();
    for peer_account in blocked_policy_peers(local_account, source_operations) {
        if reserved.contains(&peer_account) {
            continue;
        }
        let (block, intervals) =
            unrelated_block(local_account, peer_account, peer_policies(peer_account))?;
        if !intervals.is_empty() {
            unrelated_intervals.insert(peer_account, intervals);
        }
        if let Some(block) = block {
            unrelated_blocks.insert(peer_account, block);
        }
    }
    Ok((views, unrelated_blocks, unrelated_intervals))
}

/// The block index row and block intervals of `peer_account` when no relationship lies between
/// the two: `peer_account`'s policies alone, reduced over no public event (P-NO-CAPS D2).
fn unrelated_block(
    account_id: AccountId,
    peer_account: AccountId,
    policies: &[&hub_viewbase::AcceptedSourceOperation],
) -> Result<(Option<OperationId>, Vec<hub_viewbase::BlockInterval>), AccountViewPublicationError> {
    let view = policy_only_view(account_id, peer_account, policies)?;
    let block = view
        .contact()
        .map(|contact| {
            contact
                .private_policy_operation_id
                .filter(|_| contact.state == ContactState::BLOCKED)
                .ok_or(AccountViewPublicationError::EvidenceMismatch)
        })
        .transpose()?;
    Ok((block, view.block_intervals().to_vec()))
}

/// `peer_account`'s relationship reduced over no public event: only the account's own policies
/// (a block) count.
fn policy_only_view(
    local_account: AccountId,
    peer_account: AccountId,
    source_operations: &[&hub_viewbase::AcceptedSourceOperation],
) -> Result<AccountRelationshipView, AccountViewPublicationError> {
    let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
        requests: &[],
        event_account: local_account,
        peer_account,
        lanes: &[],
    })?;
    let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
        requests: &[],
        event_account: peer_account,
        peer_account: local_account,
        lanes: &[],
    })?;
    let pair = reduce_relationship_pair(RelationshipPairInput {
        local_account,
        peer_account,
        local_direction: &local_direction,
        peer_direction: &peer_direction,
    })?;
    let policies = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
        local_account,
        peer_account,
        source_operations,
        public_pair: &pair,
    })?;
    Ok(project_account_relationship(&pair, &policies)?)
}

fn build_evidence_frontier(
    evidence: &UntrustedAccountViewEvidence,
    source_heads: hub_core::view::TrustedSourceHeads,
) -> Result<AccountEvidenceFrontier, AccountViewPublicationError> {
    let governance_heads = AccountGovernanceHeads::new(evidence.governance_frontier().to_vec())?;
    let documents = evidence
        .documents()
        .iter()
        .map(|document| {
            Ok::<_, hub_core::bounded::LimitError>(AccountDocumentFrontier {
                document_id: document.document_id,
                descriptor: document.descriptor.clone(),
                revision: document.revision,
                heads: BoundedVec::new(document.heads.clone())?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let peer_governance = evidence
        .peer_governance()
        .iter()
        .map(|peer| {
            peer.frontier.clone().map_or_else(
                || empty_peer_frontier(evidence.account_id(), peer.peer_account),
                Ok,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(AccountEvidenceFrontier {
        version: WireVersion::new(),
        account_id: evidence.account_id(),
        governance_heads,
        source_heads,
        documents: AccountDocumentFrontiers::new(documents)?,
        peer_governance: AccountPeerGovernanceFrontiers::new(peer_governance)?,
    })
}

fn empty_peer_frontier(
    local: AccountId,
    peer: AccountId,
) -> Result<PeerGovernanceFrontier, AccountViewPublicationError> {
    let body = PeerGovernanceEvidenceSetHashBody::new(local, peer, Vec::new())?;
    Ok(PeerGovernanceFrontier {
        version: hub_core::wire::WireVersion::new(),
        local_account: local,
        peer_account: peer,
        revision: 0,
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&body)?,
        record_count: 0,
        canonical_bytes: 0,
        refresh_required: true,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum AccountViewPublicationError {
    #[error(transparent)]
    Store(#[from] AccountViewEvidenceStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestCatalogError),
    #[error(transparent)]
    DocumentCatalog(#[from] DocumentCatalogError),
    #[error(transparent)]
    Source(#[from] SourceReduceError),
    #[error(transparent)]
    Account(#[from] hub_viewbase::AccountReduceError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    RelationshipDocument(#[from] RelationshipDocumentError),
    #[error(transparent)]
    View(#[from] AccountViewBuildError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_core::peer_governance::PeerGovernanceError),
    #[error(transparent)]
    Relationship(#[from] hub_store::RelationshipStoreError),
    #[error(transparent)]
    RelationshipStoreShape(#[from] hub_core::relationship_store::RelationshipStoreShapeError),
    #[error(transparent)]
    RelationshipStoreBuild(#[from] hub_core::relationship_store::RelationshipStoreBuildError),
    #[error(transparent)]
    RelationshipPolicy(#[from] hub_core::relationship_policy::RelationshipPolicyError),
    #[error(transparent)]
    Lane(#[from] hub_viewbase::RelationshipLaneReduceError),
    #[error(transparent)]
    Direction(#[from] hub_viewbase::RelationshipDirectionReduceError),
    #[error(transparent)]
    Pair(#[from] hub_viewbase::RelationshipPairReduceError),
    #[error(transparent)]
    Private(#[from] hub_viewbase::PrivateRelationshipPolicyReduceError),
    #[error("account-view evidence cross references mismatch")]
    EvidenceMismatch,
    #[error("synced relationship evidence targets a different account or descriptor owner")]
    SyncedRelationshipDescriptorMismatch,
    #[error("synced relationship evidence governance frontier changed during validation")]
    SyncedRelationshipGovernanceMismatch,
    #[error("synced relationship lane is by a contact whose authority this device lacks yet")]
    SyncedRelationshipPeerAuthorityMissing,
}

#[derive(Debug, thiserror::Error)]
pub enum RebuildAccountViewError {
    #[error(transparent)]
    Prepare(Box<AccountViewPublicationError>),
    #[error(transparent)]
    Store(#[from] AccountViewCheckpointStoreError),
    #[error(transparent)]
    Authority(#[from] crate::SyncAuthorityStateError),
}

impl From<AccountViewPublicationError> for RebuildAccountViewError {
    fn from(error: AccountViewPublicationError) -> Self {
        Self::Prepare(Box::new(error))
    }
}

fn profile_facts_of(profile: &hub_viewbase::ProfileReduction) -> ProfileFacts {
    ProfileFacts {
        banner: profile.banner.clone(),
        automated: profile.automated,
        commands: profile.commands,
        accepts_pokes: profile.accepts_pokes,
        ai_operated: profile.ai_operated,
    }
}

/// R-SYNC-4: peer governance persisted for a peer without a relationship -- a Space member, a
/// stranger -- never reaches the account view, so no number of them can make it unreadable.
#[cfg(test)]
mod relationship_peer_scope_tests {
    use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

    use super::*;
    use crate::{AccountInitializationOutcome, InitialVaultProtector};

    /// One past the 512 peers the account view used to read every closure of.
    const NON_RELATIONSHIP_PEERS: usize = 513;

    struct CountingEntropy(u64);

    impl EntropySource for CountingEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            let counter = self.0.to_le_bytes();
            for (index, byte) in destination.iter_mut().enumerate() {
                *byte = counter[index % counter.len()] ^ index.to_le_bytes()[0];
            }
            Ok(())
        }
    }

    #[test]
    fn account_view_rebuild_survives_513_non_relationship_peer_closures() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("relationship-peer-scope-test");
        let AccountInitializationOutcome::Ready(initialized) = app
            .create_seeded_account_fixture(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                InitialVaultProtector::Password(&password),
            )
            .unwrap()
        else {
            panic!("fresh store must create account");
        };
        let account_id = initialized.identity().account_id();
        let mut entropy = CountingEntropy(0);
        for _ in 0..NON_RELATIONSHIP_PEERS {
            let root = AccountMnemonic::generate(&mut entropy)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([7; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            app.store()
                .peer_governance()
                .merge_verified_closure(account_id, root.account_id(), &[authorization])
                .unwrap();
        }

        let rebuilt = app.rebuild_account_view(account_id).unwrap();
        assert!(rebuilt.frontier.peer_governance.as_slice().is_empty());
        assert!(rebuilt.snapshot.id_body.contacts.as_slice().is_empty());
        assert_eq!(
            app.store()
                .account_views()
                .materialize_current_checkpoint(account_id)
                .unwrap()
                .as_deref(),
            Some(&rebuilt)
        );
    }
}

/// REL-22: a peer's lane events count only in an incarnation a request node of the pair starts.
#[cfg(test)]
mod request_incarnation_tests {
    use hub_core::ids::{AccountId, DeviceId, RelationshipEventId};

    use super::*;

    fn selector(incarnation: u8) -> RelationshipLaneSelector {
        RelationshipLaneSelector {
            event_account: AccountId::from_bytes([2; 32]),
            peer_account: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([7; 32]),
            device_generation: 1,
            incarnation: RelationshipEventId::from_bytes([incarnation; 32]),
        }
    }

    /// One device's 33 lanes under made-up incarnations take no selector place: with no request
    /// record they all go, and only the lane of a held request's incarnation stays.
    #[test]
    fn lanes_of_an_incarnation_no_request_starts_are_left_out() {
        let mut grouped = GroupedRelationshipRecords::default();
        for incarnation in 1..=33 {
            grouped.events.insert(selector(incarnation), Vec::new());
            grouped.openings.insert(selector(incarnation), Vec::new());
        }
        let mut held = grouped.request_incarnations().unwrap();
        assert!(
            held.is_empty(),
            "a pair without request records starts nothing"
        );
        held.insert(RelationshipEventId::from_bytes([5; 32]));
        grouped.retain_request_incarnations(&held);
        assert_eq!(
            grouped.events.keys().copied().collect::<Vec<_>>(),
            vec![selector(5)]
        );
        assert_eq!(
            grouped.openings.keys().copied().collect::<Vec<_>>(),
            vec![selector(5)]
        );
    }
}
