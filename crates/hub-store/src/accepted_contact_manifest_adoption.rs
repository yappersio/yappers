//! Atomic accepted-contact manifest refresh adoption.

use hub_core::{
    governance::RootGovernanceEnvelope,
    ids::{AccountId, IrohEndpointId, ManifestId},
    manifest::{DeviceRouteEnvelope, derive_device_route_envelope_digest},
    peer_governance::PeerGovernanceFrontier,
};
use hub_crypto::CryptographicallyVerifiedHubCard;
use hub_viewbase::{ValidatedManifest, validate_complete_governance};
use redb::ReadableDatabase;

use crate::{
    DeviceRouteCommitToken, DeviceRouteInstallOutcome, DeviceRouteSelector, HubCardPutOutcome,
    HubCardStoreError, ManifestStoreError, PeerGovernanceStoreError, Store, StoreError,
    account_view,
    device_route::prepared::{
        PreparedExactRouteDisposition, PreparedRouteAdmission,
        apply_checked_route_admission_in_write,
        check_route_admission_for_scoped_authority_in_write, prepare_exact_route_admission_in_read,
        prepare_route_admission_in_read, prove_accepted_contact_route_authority_in_write,
    },
    hub_card, peer_governance,
};

struct PreparedAcceptedContactAdoption {
    local_account: AccountId,
    peer_account: AccountId,
    manifest_id: ManifestId,
    governance: peer_governance::PreparedPeerGovernanceDelta,
    refresh_cleanup: crate::peer_governance_refresh::PreparedContactRefreshCleanup,
    hub_cards: hub_card::PreparedHubCardBatch,
    hub_card_outcome: HubCardPutOutcome,
    route_authority: hub_viewbase::GovernanceAuthoritySnapshot,
    route: Option<PreparedRouteAdmission>,
    exact_route: Option<PreparedAcceptedContactExactRoute>,
    current_contact: account_view::PreparedCurrentAcceptedContact,
    digest: [u8; 32],
    _seal: PreparedAcceptedContactSeal,
}

struct PreparedAcceptedContactSeal;

struct PreparedAcceptedContactExactRoute {
    response_route: DeviceRouteEnvelope,
    disposition: PreparedExactRouteDisposition,
    selector: DeviceRouteSelector,
    stable_endpoint: IrohEndpointId,
    observed_now_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcceptedContactExactRouteOutcome {
    Applied(DeviceRouteInstallOutcome),
    RetainedHigher {
        response_generation: u64,
        retained_generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedContactExactRouteAdoption {
    adoption: AcceptedContactManifestAdoption,
    authority_adopted: bool,
    exact_route_outcome: AcceptedContactExactRouteOutcome,
}

impl AcceptedContactExactRouteAdoption {
    #[must_use]
    pub const fn adoption(&self) -> &AcceptedContactManifestAdoption {
        &self.adoption
    }

    #[must_use]
    pub const fn authority_adopted(&self) -> bool {
        self.authority_adopted
    }

    #[must_use]
    pub const fn exact_route_outcome(&self) -> &AcceptedContactExactRouteOutcome {
        &self.exact_route_outcome
    }
}

struct AppliedAcceptedContactAdoption {
    adoption: AcceptedContactManifestAdoption,
    authority_adopted: bool,
    exact_route_outcome: Option<AcceptedContactExactRouteOutcome>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedContactManifestAdoption {
    local_account: AccountId,
    peer_account: AccountId,
    manifest_id: ManifestId,
    peer_governance_frontier: PeerGovernanceFrontier,
    hub_card_outcome: HubCardPutOutcome,
    governance_changed: bool,
    route_changed: bool,
    changed: bool,
}

impl AcceptedContactManifestAdoption {
    #[must_use]
    pub const fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub const fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub const fn peer_governance_frontier(&self) -> &PeerGovernanceFrontier {
        &self.peer_governance_frontier
    }

    #[must_use]
    pub const fn hub_card_outcome(&self) -> HubCardPutOutcome {
        self.hub_card_outcome
    }

    #[must_use]
    pub const fn changed(&self) -> bool {
        self.changed
    }

    #[must_use]
    pub const fn governance_changed(&self) -> bool {
        self.governance_changed
    }

    #[must_use]
    pub const fn route_changed(&self) -> bool {
        self.route_changed
    }
}

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub fn adopt_accepted_contact_manifest_with_exact_route(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        embedded_route: &DeviceRouteEnvelope,
        observed_now_ms: u64,
    ) -> Result<AcceptedContactExactRouteAdoption, AcceptedContactManifestAdoptionError> {
        if local_account == peer_account
            || validated_manifest.manifest().id_body.account_id != peer_account
            || verified_card.card().unsigned.account_id != peer_account
            || verified_card.resolved_manifest() != validated_manifest.manifest()
        {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        peer_governance::validate_closure(local_account, peer_account, governance)?;
        let authority = validate_complete_governance(peer_account, governance)
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?
            .authority_snapshot()
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        if authority.manifest() != validated_manifest.manifest() {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        let prepared = prepare_accepted_contact_adoption_inner(
            self,
            local_account,
            peer_account,
            governance,
            validated_manifest,
            verified_card,
            observed_now_ms,
            Some(embedded_route),
        )?;
        let applied = apply_prepared_accepted_contact_adoption_inner(self, &prepared, false, None)?;
        Ok(AcceptedContactExactRouteAdoption {
            adoption: applied.adoption,
            authority_adopted: applied.authority_adopted,
            exact_route_outcome: applied
                .exact_route_outcome
                .ok_or(AcceptedContactManifestAdoptionError::InvalidPrepared)?,
        })
    }

    pub fn adopt_accepted_contact_manifest(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        observed_now_ms: u64,
    ) -> Result<AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError> {
        self.adopt_accepted_contact_manifest_inner(
            local_account,
            peer_account,
            governance,
            validated_manifest,
            verified_card,
            observed_now_ms,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn adopt_accepted_contact_manifest_for_publication(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        observed_now_ms: u64,
        local_authority: &hub_viewbase::GovernanceAuthoritySnapshot,
        local_route_token: &DeviceRouteCommitToken,
        local_endpoint_id: IrohEndpointId,
    ) -> Result<AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError> {
        if local_authority.account_id() != local_account {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        self.adopt_accepted_contact_manifest_inner(
            local_account,
            peer_account,
            governance,
            validated_manifest,
            verified_card,
            observed_now_ms,
            Some(LocalPublicationGuard {
                authority: local_authority,
                route_token: local_route_token,
                endpoint_id: local_endpoint_id,
                observed_now_ms,
            }),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn adopt_accepted_contact_manifest_with_detached_route_for_publication(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        detached_route: &DeviceRouteEnvelope,
        observed_now_ms: u64,
        local_authority: &hub_viewbase::GovernanceAuthoritySnapshot,
        local_route_token: &DeviceRouteCommitToken,
        local_endpoint_id: IrohEndpointId,
    ) -> Result<AcceptedContactExactRouteAdoption, AcceptedContactManifestAdoptionError> {
        if local_authority.account_id() != local_account {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        if local_account == peer_account
            || validated_manifest.manifest().id_body.account_id != peer_account
            || verified_card.card().unsigned.account_id != peer_account
            || verified_card.resolved_manifest() != validated_manifest.manifest()
        {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        peer_governance::validate_closure(local_account, peer_account, governance)?;
        let complete = validate_complete_governance(peer_account, governance)
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        if authority.manifest() != validated_manifest.manifest() {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        let prepared = prepare_accepted_contact_adoption_inner(
            self,
            local_account,
            peer_account,
            governance,
            validated_manifest,
            verified_card,
            observed_now_ms,
            Some(detached_route),
        )?;
        let applied = apply_prepared_accepted_contact_adoption_inner(
            self,
            &prepared,
            false,
            Some(LocalPublicationGuard {
                authority: local_authority,
                route_token: local_route_token,
                endpoint_id: local_endpoint_id,
                observed_now_ms,
            }),
        )?;
        Ok(AcceptedContactExactRouteAdoption {
            adoption: applied.adoption,
            authority_adopted: applied.authority_adopted,
            exact_route_outcome: applied
                .exact_route_outcome
                .ok_or(AcceptedContactManifestAdoptionError::InvalidPrepared)?,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn adopt_accepted_contact_manifest_inner(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        governance: &[RootGovernanceEnvelope],
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        observed_now_ms: u64,
        publication_guard: Option<LocalPublicationGuard<'_>>,
    ) -> Result<AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError> {
        if local_account == peer_account
            || validated_manifest.manifest().id_body.account_id != peer_account
            || verified_card.card().unsigned.account_id != peer_account
            || verified_card.resolved_manifest() != validated_manifest.manifest()
        {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        peer_governance::validate_closure(local_account, peer_account, governance)?;
        let complete = validate_complete_governance(peer_account, governance)
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
        if authority.manifest() != validated_manifest.manifest() {
            return Err(AcceptedContactManifestAdoptionError::AuthorityMismatch);
        }
        let prepared = prepare_accepted_contact_adoption(
            self,
            local_account,
            peer_account,
            governance,
            validated_manifest,
            verified_card,
            observed_now_ms,
        )?;
        apply_prepared_accepted_contact_adoption(self, &prepared, false, publication_guard)
    }
}

struct LocalPublicationGuard<'authority> {
    authority: &'authority hub_viewbase::GovernanceAuthoritySnapshot,
    route_token: &'authority DeviceRouteCommitToken,
    endpoint_id: IrohEndpointId,
    observed_now_ms: u64,
}

fn prepare_accepted_contact_adoption(
    store: &Store,
    local_account: AccountId,
    peer_account: AccountId,
    governance: &[RootGovernanceEnvelope],
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    observed_now_ms: u64,
) -> Result<PreparedAcceptedContactAdoption, AcceptedContactManifestAdoptionError> {
    prepare_accepted_contact_adoption_inner(
        store,
        local_account,
        peer_account,
        governance,
        validated_manifest,
        verified_card,
        observed_now_ms,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_accepted_contact_adoption_inner(
    store: &Store,
    local_account: AccountId,
    peer_account: AccountId,
    governance: &[RootGovernanceEnvelope],
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    observed_now_ms: u64,
    detached_route: Option<&DeviceRouteEnvelope>,
) -> Result<PreparedAcceptedContactAdoption, AcceptedContactManifestAdoptionError> {
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let refresh_cleanup = crate::peer_governance_refresh::prepare_contact_refresh_cleanup_in_read(
        &read,
        local_account,
        peer_account,
    )
    .map_err(map_refresh_cleanup_error)?;
    let prepared_governance = store
        .peer_governance()
        .prepare_contact_refresh_merge_in_read(&read, local_account, peer_account, governance)
        .map_err(map_governance_prepare_error)?;
    refresh_cleanup
        .require_covered_governance(prepared_governance.proposed_governance())
        .map_err(map_refresh_cleanup_error)?;
    let route_authority = validate_complete_governance(peer_account, governance)
        .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?
        .authority_snapshot()
        .map_err(|_| AcceptedContactManifestAdoptionError::InvalidGovernance)?;
    let (route, exact_route) = match detached_route {
        Some(detached) => {
            let (prepared, disposition) = prepare_exact_route_admission_in_read(
                &read,
                &route_authority,
                detached,
                observed_now_ms,
            )?;
            let selector = prepared.selector();
            let stable_endpoint = route_authority
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| {
                    entry.device_id == selector.device_id
                        && entry.device_generation == selector.device_generation
                })
                .map(|entry| entry.iroh_endpoint_id)
                .ok_or(AcceptedContactManifestAdoptionError::AuthorityMismatch)?;
            (
                Some(prepared),
                Some(PreparedAcceptedContactExactRoute {
                    response_route: detached.clone(),
                    disposition,
                    selector,
                    stable_endpoint,
                    observed_now_ms,
                }),
            )
        }
        None => (
            verified_card
                .card()
                .unsigned
                .route
                .as_ref()
                .map(|route| {
                    prepare_route_admission_in_read(&read, &route_authority, route, observed_now_ms)
                })
                .transpose()?,
            None,
        ),
    };
    let current_contact =
        account_view::prepare_current_accepted_contact_in_read(&read, local_account, peer_account)
            .map_err(map_current_contact_error)?;
    let prepared_cards = hub_card::prepare_accepted_contacts_batch_in_read(
        &read,
        local_account,
        &[hub_card::AcceptedContactBatchInput {
            validated_manifest,
            verified_card,
            governance,
        }],
    )?;
    let hub_card_outcome = prepared_cards
        .singleton_outcome()
        .filter(|(account, _)| *account == peer_account)
        .map(|(_, outcome)| outcome)
        .ok_or(AcceptedContactManifestAdoptionError::InvalidPrepared)?;
    drop(read);
    let mut prepared = PreparedAcceptedContactAdoption {
        local_account,
        peer_account,
        manifest_id: validated_manifest.manifest_id(),
        governance: prepared_governance,
        refresh_cleanup,
        hub_cards: prepared_cards,
        hub_card_outcome,
        route_authority,
        route,
        exact_route,
        current_contact,
        digest: [0; 32],
        _seal: PreparedAcceptedContactSeal,
    };
    prepared.digest = accepted_contact_digest(&prepared)?;
    Ok(prepared)
}

fn apply_prepared_accepted_contact_adoption(
    store: &Store,
    prepared: &PreparedAcceptedContactAdoption,
    inject_fault: bool,
    publication_guard: Option<LocalPublicationGuard<'_>>,
) -> Result<AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError> {
    Ok(apply_prepared_accepted_contact_adoption_inner(
        store,
        prepared,
        inject_fault,
        publication_guard,
    )?
    .adoption)
}

fn apply_prepared_accepted_contact_adoption_inner(
    store: &Store,
    prepared: &PreparedAcceptedContactAdoption,
    inject_fault: bool,
    publication_guard: Option<LocalPublicationGuard<'_>>,
) -> Result<AppliedAcceptedContactAdoption, AcceptedContactManifestAdoptionError> {
    verify_prepared_accepted_contact(prepared)?;
    #[cfg(test)]
    let _writer_activity = crate::peer_governance::begin_prepared_writer_activity();
    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);

    if let Some(guard) = publication_guard {
        crate::device_route::recheck_token_in_write(
            &write,
            guard.authority,
            guard.route_token,
            guard.endpoint_id,
            guard.observed_now_ms,
        )?;
    }

    account_view::check_prepared_current_accepted_contact_in_write(
        &write,
        &prepared.current_contact,
    )
    .map_err(map_current_contact_error)?;
    let checked_cards =
        hub_card::check_prepared_hub_card_batch_in_write(&write, &prepared.hub_cards)?;
    crate::peer_governance_refresh::check_contact_refresh_cleanup_in_write(
        &write,
        &prepared.refresh_cleanup,
    )
    .map_err(map_refresh_cleanup_error)?;
    let route_authority = prepared
        .route
        .as_ref()
        .map(|_| {
            prove_accepted_contact_route_authority_in_write(
                &write,
                prepared.local_account,
                prepared.peer_account,
                &prepared.governance,
                &prepared.route_authority,
            )
        })
        .transpose()?;
    let governance_outcome =
        peer_governance::prepared_delta::apply_prepared_in_write(&write, &prepared.governance)
            .map_err(map_governance_apply_error)?;
    crate::peer_governance_refresh::apply_contact_refresh_cleanup_in_write(
        &write,
        &prepared.refresh_cleanup,
    )
    .map_err(map_refresh_cleanup_error)?;
    let checked_route = prepared
        .route
        .as_ref()
        .map(|route| {
            check_route_admission_for_scoped_authority_in_write(
                route_authority
                    .as_ref()
                    .expect("route authority proof exists for a prepared route"),
                route,
            )
        })
        .transpose()?;
    let frontier = prepared.governance.proposed_frontier().clone();
    let outcomes = hub_card::apply_checked_hub_card_batch_in_write(checked_cards)?;
    let hub_card_outcome = match outcomes.as_slice() {
        [(account, outcome)]
            if *account == prepared.peer_account && *outcome == prepared.hub_card_outcome =>
        {
            *outcome
        }
        _ => return Err(AcceptedContactManifestAdoptionError::InvalidPrepared),
    };
    let route_report = checked_route
        .map(apply_checked_route_admission_in_write)
        .transpose()?;
    let exact_route_outcome = match &prepared.exact_route {
        Some(exact) => match &exact.disposition {
            PreparedExactRouteDisposition::Candidate => {
                let report = route_report
                    .as_ref()
                    .ok_or(AcceptedContactManifestAdoptionError::InvalidPrepared)?;
                Some(AcceptedContactExactRouteOutcome::Applied(report.outcome()))
            }
            PreparedExactRouteDisposition::RetainedHigher {
                response_generation,
                retained_generation,
                ..
            } => Some(AcceptedContactExactRouteOutcome::RetainedHigher {
                response_generation: *response_generation,
                retained_generation: *retained_generation,
            }),
        },
        None => None,
    };
    let route_changed = route_report.as_ref().is_some_and(|report| report.changed());
    let governance_changed = governance_outcome == crate::PeerGovernanceDeltaApplyOutcome::Applied;
    let authority_adopted =
        governance_changed || hub_card_outcome != HubCardPutOutcome::AlreadyPresent;
    if governance_changed {
        account_view::invalidate_in_write(&write, prepared.local_account)?;
    }
    if inject_fault {
        return Err(AcceptedContactManifestAdoptionError::InjectedWriteFault);
    }
    write.commit().map_err(StoreError::from)?;

    let adoption = AcceptedContactManifestAdoption {
        local_account: prepared.local_account,
        peer_account: prepared.peer_account,
        manifest_id: prepared.manifest_id,
        peer_governance_frontier: frontier,
        hub_card_outcome,
        governance_changed,
        route_changed,
        changed: authority_adopted || route_changed,
    };
    Ok(AppliedAcceptedContactAdoption {
        adoption,
        authority_adopted,
        exact_route_outcome,
    })
}

fn verify_prepared_accepted_contact(
    prepared: &PreparedAcceptedContactAdoption,
) -> Result<(), AcceptedContactManifestAdoptionError> {
    if prepared.local_account == prepared.peer_account
        || prepared.manifest_id != prepared.governance.proposed_manifest().manifest_id
        || prepared.governance.local_account() != prepared.local_account
        || prepared.governance.peer_account() != prepared.peer_account
        || prepared.route_authority.manifest() != prepared.governance.proposed_manifest()
        || prepared.hub_cards.singleton_outcome()
            != Some((prepared.peer_account, prepared.hub_card_outcome))
        || prepared
            .route
            .as_ref()
            .is_some_and(|route| route.digest() == &[0; 32])
        || prepared.digest != accepted_contact_digest(prepared)?
    {
        return Err(AcceptedContactManifestAdoptionError::InvalidPrepared);
    }
    account_view::verify_prepared_current_accepted_contact(
        &prepared.current_contact,
        prepared.local_account,
        prepared.peer_account,
    )
    .map_err(map_current_contact_error)?;
    if let Some(exact) = &prepared.exact_route {
        let active = prepared
            .route_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == exact.selector.device_id
                    && entry.device_generation == exact.selector.device_generation
            })
            .ok_or(AcceptedContactManifestAdoptionError::InvalidPrepared)?;
        if prepared
            .route
            .as_ref()
            .map(PreparedRouteAdmission::selector)
            != Some(exact.selector)
            || exact.response_route.unsigned.account_id != prepared.peer_account
            || exact.response_route.unsigned.device_id != exact.selector.device_id
            || exact.response_route.unsigned.device_generation != exact.selector.device_generation
            || active.iroh_endpoint_id != exact.stable_endpoint
            || exact.observed_now_ms == 0
            || matches!(
                &exact.disposition,
                PreparedExactRouteDisposition::RetainedHigher {
                    response_generation,
                    retained_generation,
                    retained_route,
                } if *retained_generation <= *response_generation
                    || retained_route.unsigned.route_generation != *retained_generation
                    || retained_route.unsigned.device_id != exact.selector.device_id
                    || retained_route.unsigned.device_generation != exact.selector.device_generation
            )
        {
            return Err(AcceptedContactManifestAdoptionError::InvalidPrepared);
        }
    }
    Ok(())
}

fn accepted_contact_digest(
    prepared: &PreparedAcceptedContactAdoption,
) -> Result<[u8; 32], AcceptedContactManifestAdoptionError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.accepted-contact-adoption.v1");
    hasher.update(prepared.local_account.as_bytes());
    hasher.update(prepared.peer_account.as_bytes());
    hasher.update(prepared.manifest_id.as_bytes());
    hasher.update(prepared.governance.digest());
    hasher.update(prepared.refresh_cleanup.digest());
    hasher.update(&prepared.hub_cards.digest());
    hasher.update(prepared.route_authority.manifest().manifest_id.as_bytes());
    match &prepared.route {
        Some(route) => {
            hasher.update(&[1]);
            hasher.update(route.digest());
        }
        None => {
            hasher.update(&[0]);
        }
    }
    match &prepared.exact_route {
        Some(exact) => {
            hasher.update(&[1]);
            hasher.update(
                derive_device_route_envelope_digest(&exact.response_route)
                    .map_err(crate::DeviceRouteStoreError::from)?
                    .as_bytes(),
            );
            hasher.update(exact.selector.device_id.as_bytes());
            hasher.update(&exact.selector.device_generation.to_be_bytes());
            hasher.update(exact.stable_endpoint.as_bytes());
            hasher.update(&exact.observed_now_ms.to_be_bytes());
            match &exact.disposition {
                PreparedExactRouteDisposition::Candidate => {
                    hasher.update(&[1]);
                }
                PreparedExactRouteDisposition::RetainedHigher {
                    response_generation,
                    retained_generation,
                    retained_route,
                } => {
                    hasher.update(&[2]);
                    hasher.update(&response_generation.to_be_bytes());
                    hasher.update(&retained_generation.to_be_bytes());
                    hasher.update(
                        derive_device_route_envelope_digest(retained_route)
                            .map_err(crate::DeviceRouteStoreError::from)?
                            .as_bytes(),
                    );
                }
            }
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&prepared.current_contact.digest());
    hasher.update(&[match prepared.hub_card_outcome {
        HubCardPutOutcome::Inserted => 1,
        HubCardPutOutcome::Updated => 2,
        HubCardPutOutcome::AlreadyPresent => 3,
    }]);
    Ok(*hasher.finalize().as_bytes())
}

fn map_governance_prepare_error(
    error: crate::PeerGovernanceDeltaPrepareError,
) -> AcceptedContactManifestAdoptionError {
    use crate::PeerGovernanceDeltaPrepareError;
    match error {
        PeerGovernanceDeltaPrepareError::Store(error) => error.into(),
        PeerGovernanceDeltaPrepareError::Corrupt => PeerGovernanceStoreError::Corrupt.into(),
        PeerGovernanceDeltaPrepareError::QuotaExceeded => {
            PeerGovernanceStoreError::QuotaExceeded.into()
        }
        PeerGovernanceDeltaPrepareError::RevisionExhausted => {
            PeerGovernanceStoreError::RevisionExhausted.into()
        }
        _ => AcceptedContactManifestAdoptionError::InvalidGovernance,
    }
}

fn map_governance_apply_error(
    error: crate::PeerGovernanceDeltaApplyError,
) -> AcceptedContactManifestAdoptionError {
    use crate::PeerGovernanceDeltaApplyError;
    match error {
        PeerGovernanceDeltaApplyError::Store(error) => error.into(),
        PeerGovernanceDeltaApplyError::Manifest(error) => error.into(),
        PeerGovernanceDeltaApplyError::Corrupt => PeerGovernanceStoreError::Corrupt.into(),
        PeerGovernanceDeltaApplyError::QuotaExceeded => {
            PeerGovernanceStoreError::QuotaExceeded.into()
        }
        PeerGovernanceDeltaApplyError::CasChanged
        | PeerGovernanceDeltaApplyError::EvidenceChanged => {
            AcceptedContactManifestAdoptionError::PreparedStateChanged
        }
        PeerGovernanceDeltaApplyError::InvalidPrepared => {
            AcceptedContactManifestAdoptionError::InvalidPrepared
        }
        #[cfg(test)]
        PeerGovernanceDeltaApplyError::InjectedWriteFault => {
            AcceptedContactManifestAdoptionError::InjectedWriteFault
        }
    }
}

fn map_refresh_cleanup_error(
    error: crate::PeerGovernanceRefreshStoreError,
) -> AcceptedContactManifestAdoptionError {
    use crate::PeerGovernanceRefreshStoreError;
    match error {
        PeerGovernanceRefreshStoreError::Store(error) => error.into(),
        PeerGovernanceRefreshStoreError::PeerGovernance(error) => error.into(),
        PeerGovernanceRefreshStoreError::ManifestStore(error) => error.into(),
        PeerGovernanceRefreshStoreError::ConflictingEvidence => {
            AcceptedContactManifestAdoptionError::PreparedStateChanged
        }
        PeerGovernanceRefreshStoreError::InvalidEvidence => {
            AcceptedContactManifestAdoptionError::InvalidGovernance
        }
        PeerGovernanceRefreshStoreError::QuotaExceeded => {
            PeerGovernanceStoreError::QuotaExceeded.into()
        }
        _ => PeerGovernanceStoreError::Corrupt.into(),
    }
}

fn map_current_contact_error(
    error: account_view::PreparedCurrentAcceptedContactError,
) -> AcceptedContactManifestAdoptionError {
    match error {
        account_view::PreparedCurrentAcceptedContactError::Store(error) => {
            AcceptedContactManifestAdoptionError::Store(error)
        }
        account_view::PreparedCurrentAcceptedContactError::AccountViewUnavailable => {
            AcceptedContactManifestAdoptionError::AccountViewUnavailable
        }
        account_view::PreparedCurrentAcceptedContactError::InvalidAccountView => {
            AcceptedContactManifestAdoptionError::InvalidAccountView
        }
        account_view::PreparedCurrentAcceptedContactError::ContactNotAccepted => {
            AcceptedContactManifestAdoptionError::ContactNotAccepted
        }
        account_view::PreparedCurrentAcceptedContactError::PreparedStateChanged => {
            AcceptedContactManifestAdoptionError::PreparedStateChanged
        }
        account_view::PreparedCurrentAcceptedContactError::InvalidPrepared => {
            AcceptedContactManifestAdoptionError::InvalidPrepared
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptedContactManifestAdoptionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    DeviceRoute(#[from] crate::DeviceRouteStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceStoreError),
    #[error(transparent)]
    HubCard(#[from] HubCardStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error("current account-view checkpoint is unavailable")]
    AccountViewUnavailable,
    #[error("current account-view checkpoint is invalid")]
    InvalidAccountView,
    #[error("peer is not an accepted contact in the current account view")]
    ContactNotAccepted,
    #[error("peer governance closure is invalid")]
    InvalidGovernance,
    #[error("manifest refresh authority does not match the accepted contact")]
    AuthorityMismatch,
    #[error("accepted-contact prepared state changed before commit")]
    PreparedStateChanged,
    #[error("accepted-contact prepared transition is invalid")]
    InvalidPrepared,
    #[error("injected accepted-contact write fault")]
    InjectedWriteFault,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::schema;
    use hub_core::{
        account_view::{
            AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
            AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
            AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
            derive_account_view_id,
        },
        bounded::{BoundedBytes, BoundedString, BoundedVec},
        codec::encode_canonical_body,
        device_sync::SyncHeads,
        document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
        governance::{
            DocumentIdBody, GovernanceRefs, OperationIdBody, RootGovernanceEnvelope, ScopeIdBody,
            SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
        },
        hub_card::HubCardUnsigned,
        ids::{
            AccountId, DeviceId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId,
            RelationshipEventId,
        },
        manifest::{
            ActiveDevices, DeviceManifest, DeviceRouteDirectAddresses, DeviceRouteHintMode,
            DeviceRouteUnsigned, DirectAddresses, GovernanceProofOperations,
            ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, RelayUrls,
            derive_manifest_id,
        },
        relationship::{
            RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
            RelationshipEventUnsigned, SignedRelationshipEvent, derive_relationship_event_id,
        },
        relationship_policy::RelationshipLaneOverflowWitnessHash,
        relationship_publication::RelationshipDocumentRecord,
        relationship_store::{
            RelationshipLaneQuarantineState, RelationshipQuarantineEntry,
            RelationshipQuarantineFrontier, RelationshipQuarantineSetHashBody,
            StoredRelationshipLaneQuarantine, derive_relationship_quarantine_set_hash,
        },
        view::{
            ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
            RelationshipGovernanceHeads,
        },
        wire::{
            ContactState, DeviceOperationKind, DocumentKind, FriendSubmissionSecret,
            RelationshipEventKind, WireVersion,
        },
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, verify_hub_card,
    };
    use hub_viewbase::{
        ManifestCatalog, RelationshipDocument, RelationshipLaneInput, RelationshipLaneQuarantine,
        RelationshipLaneSelector, reduce_relationship_lane, validate_complete_governance,
    };

    const PEER_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const LOCAL_MNEMONIC: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    struct ScriptEntropy {
        values: [[u8; 32]; 3],
        index: usize,
    }

    impl EntropySource for ScriptEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.values[self.index]);
            self.index += 1;
            Ok(())
        }
    }

    fn device_route(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        route_generation: u64,
    ) -> hub_core::manifest::DeviceRouteEnvelope {
        device
            .sign_device_route(DeviceRouteUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
                route_generation,
                issued_at_ms: 1,
                expires_at_ms: 600_000,
                hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap()
    }

    struct LocalRouteFixture {
        account: AccountId,
        authority: hub_viewbase::GovernanceAuthoritySnapshot,
        token: DeviceRouteCommitToken,
        endpoint: IrohEndpointId,
        selector: DeviceRouteSelector,
    }

    fn local_route_fixture(store: &Store) -> LocalRouteFixture {
        let root = AccountMnemonic::import(LOCAL_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[41; 32], [42; 32], [43; 32]],
                index: 0,
            },
        )
        .unwrap();
        let account = root.account_id();
        let endpoint = IrohEndpointId::from_bytes([44; 32]);
        let authorization = root
            .authorize_device(
                &device,
                endpoint,
                MailboxInboxId::from_bytes([45; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        store.governance().append(&authorization, &[]).unwrap();
        let authority = validate_complete_governance(account, std::slice::from_ref(&authorization))
            .unwrap()
            .authority_snapshot()
            .unwrap();
        let route = device_route(account, &device, 1);
        store.device_routes().admit(&authority, &route, 2).unwrap();
        let selector = DeviceRouteSelector {
            account_id: account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let (_, token) = store
            .device_routes()
            .selected_with_token(&authority, selector, endpoint, 2)
            .unwrap();
        LocalRouteFixture {
            account,
            authority,
            token,
            endpoint,
            selector,
        }
    }

    fn local_route_fixture_account() -> AccountId {
        AccountMnemonic::import(LOCAL_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap()
            .account_id()
    }

    struct PeerFixture {
        account: AccountId,
        current_device: DeviceKeyBundle,
        target_device: DeviceKeyBundle,
        target_route: DeviceRouteEnvelope,
        governance: Vec<RootGovernanceEnvelope>,
        old_manifest: ValidatedManifest,
        old_card: CryptographicallyVerifiedHubCard,
        manifest: ValidatedManifest,
        card: CryptographicallyVerifiedHubCard,
        inline_card: CryptographicallyVerifiedHubCard,
    }

    impl PeerFixture {
        fn new() -> Self {
            let root = AccountMnemonic::import(PEER_MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let old_device = DeviceKeyBundle::generate(
                1,
                &mut ScriptEntropy {
                    values: [[10; 32], [11; 32], [12; 32]],
                    index: 0,
                },
            )
            .unwrap();
            let current_device = DeviceKeyBundle::generate(
                1,
                &mut ScriptEntropy {
                    values: [[13; 32], [14; 32], [15; 32]],
                    index: 0,
                },
            )
            .unwrap();
            let target_device = DeviceKeyBundle::generate(
                1,
                &mut ScriptEntropy {
                    values: [[16; 32], [17; 32], [18; 32]],
                    index: 0,
                },
            )
            .unwrap();
            let mailbox = MailboxInboxId::from_bytes([20; 32]);
            let old_endpoint = IrohEndpointId::from_bytes([21; 32]);
            let current_endpoint = IrohEndpointId::from_bytes([24; 32]);
            let target_endpoint = IrohEndpointId::from_bytes([25; 32]);
            let old_route = device_route(root.account_id(), &old_device, 1);
            let current_route = device_route(root.account_id(), &current_device, 1);
            let target_route = device_route(root.account_id(), &target_device, 1);
            let authorize_old = root
                .authorize_device(
                    &old_device,
                    old_endpoint,
                    mailbox,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let old_governance = vec![authorize_old.clone()];
            let authorize_current = root
                .authorize_device(
                    &current_device,
                    current_endpoint,
                    mailbox,
                    GovernanceRefs::new(vec![authorize_old.unsigned.governance_op_id]).unwrap(),
                    1,
                )
                .unwrap();
            let authorize_target = root
                .authorize_device(
                    &target_device,
                    target_endpoint,
                    mailbox,
                    GovernanceRefs::new(vec![authorize_current.unsigned.governance_op_id]).unwrap(),
                    2,
                )
                .unwrap();
            let revoke_old = root
                .revoke_device(
                    old_device.device_id(),
                    old_device.generation(),
                    0,
                    None,
                    GovernanceRefs::new(vec![authorize_target.unsigned.governance_op_id]).unwrap(),
                    3,
                )
                .unwrap();
            let governance = vec![
                authorize_old,
                authorize_current,
                authorize_target,
                revoke_old,
            ];
            let old_complete =
                validate_complete_governance(root.account_id(), &old_governance).unwrap();
            let old_manifest = old_complete
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
            let complete = validate_complete_governance(root.account_id(), &governance).unwrap();
            let manifest = complete.authority_snapshot().unwrap().manifest().clone();
            let old_validated = validated_manifest(&old_manifest, &old_governance);
            let validated = validated_manifest(&manifest, &governance);
            let mut proof_operations = old_governance.clone();
            proof_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
            let old_proof = ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: old_manifest.clone(),
                governance_operations: GovernanceProofOperations::new(proof_operations).unwrap(),
                checkpoint: None,
            };
            let old_card = old_device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 1,
                    signer_device_id: old_device.device_id(),
                    signer_device_generation: old_device.generation(),
                    signer_public_key: old_device.signing_key().public_key(),
                    iroh_endpoint_id: old_endpoint,
                    route: Some(old_route),
                    manifest_id: old_manifest.manifest_id,
                    manifest_generation: old_manifest.id_body.generation,
                    inline_manifest_proof: Some(
                        ManifestProofBytes::new(encode_canonical_body(&old_proof).unwrap())
                            .unwrap(),
                    ),
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([22; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([23; 16]),
                })
                .unwrap();
            let card = current_device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 2,
                    signer_device_id: current_device.device_id(),
                    signer_device_generation: current_device.generation(),
                    signer_public_key: current_device.signing_key().public_key(),
                    iroh_endpoint_id: current_endpoint,
                    route: Some(current_route.clone()),
                    manifest_id: manifest.manifest_id,
                    manifest_generation: manifest.id_body.generation,
                    inline_manifest_proof: None,
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([22; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([23; 16]),
                })
                .unwrap();
            let mut current_proof_operations = governance.clone();
            current_proof_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
            let current_proof = ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest: manifest.clone(),
                governance_operations: GovernanceProofOperations::new(current_proof_operations)
                    .unwrap(),
                checkpoint: None,
            };
            let inline_card = current_device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 2,
                    signer_device_id: current_device.device_id(),
                    signer_device_generation: current_device.generation(),
                    signer_public_key: current_device.signing_key().public_key(),
                    iroh_endpoint_id: current_endpoint,
                    route: Some(current_route),
                    manifest_id: manifest.manifest_id,
                    manifest_generation: manifest.id_body.generation,
                    inline_manifest_proof: Some(
                        ManifestProofBytes::new(encode_canonical_body(&current_proof).unwrap())
                            .unwrap(),
                    ),
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([22; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([23; 16]),
                })
                .unwrap();
            Self {
                account: root.account_id(),
                current_device,
                target_device,
                target_route,
                governance,
                old_manifest: old_validated,
                old_card: verify_hub_card(&old_card, &old_manifest).unwrap(),
                manifest: validated,
                card: verify_hub_card(&card, &manifest).unwrap(),
                inline_card: verify_hub_card(&inline_card, &manifest).unwrap(),
            }
        }
    }

    #[test]
    fn pairing_contact_install_accepts_synced_inline_authority() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([2; 32]);
        let peer = PeerFixture::new();
        {
            let store = Store::open(Some(temp.path())).unwrap();
            let read = store.database().begin_read().unwrap();
            let prepared = crate::hub_card::prepare_pairing_contact_in_read(
                &read,
                local,
                &peer.manifest,
                &peer.inline_card,
                &peer.governance,
            )
            .unwrap();
            drop(read);
            let write = store.database().begin_write().unwrap();
            let checked =
                crate::hub_card::check_prepared_hub_card_in_write(&write, &prepared).unwrap();
            crate::hub_card::apply_checked_hub_card_in_write(checked).unwrap();
            write.commit().unwrap();
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        let current = reopened.hub_cards().current(peer.account).unwrap().unwrap();
        assert_eq!(current.manifest(), peer.manifest.manifest());
        assert!(current.cards()[0].unsigned.inline_manifest_proof.is_some());
    }

    fn validated_manifest(
        manifest: &DeviceManifest,
        governance: &[RootGovernanceEnvelope],
    ) -> ValidatedManifest {
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(manifest, governance).unwrap();
        catalog.validated_manifest(manifest.manifest_id).unwrap()
    }

    #[test]
    fn accepted_contact_adoption_is_atomic_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([1; 32]);
        let peer = PeerFixture::new();
        let mut canonical_governance = peer.governance.clone();
        canonical_governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        {
            let store = Store::open(Some(temp.path())).unwrap();
            store
                .hub_cards()
                .put(&peer.old_manifest, &peer.old_card)
                .unwrap();
            install_checkpoint(
                &store,
                local,
                &peer,
                peer.account,
                peer.old_manifest.manifest_id(),
                ContactState::ACCEPTED,
            );
            let adopted = store
                .adopt_accepted_contact_manifest(
                    local,
                    peer.account,
                    &peer.governance,
                    &peer.manifest,
                    &peer.card,
                    2,
                )
                .unwrap();
            assert_eq!(adopted.local_account(), local);
            assert_eq!(adopted.peer_account(), peer.account);
            assert_eq!(adopted.manifest_id(), peer.manifest.manifest_id());
            assert_eq!(adopted.hub_card_outcome(), HubCardPutOutcome::Updated);
            assert!(adopted.governance_changed());
            assert!(
                store
                    .account_views()
                    .load_current_checkpoint(local)
                    .unwrap()
                    .is_none()
            );
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        let current = reopened.hub_cards().current(peer.account).unwrap().unwrap();
        assert_eq!(current.manifest(), peer.manifest.manifest());
        assert!(current.cards()[0].unsigned.inline_manifest_proof.is_none());
        assert_eq!(
            reopened
                .manifests()
                .get_trusted(peer.account, peer.old_manifest.manifest_id())
                .unwrap(),
            Some(peer.old_manifest.manifest().clone())
        );
        assert_eq!(
            reopened
                .manifests()
                .get_trusted(peer.account, peer.manifest.manifest_id())
                .unwrap(),
            Some(peer.manifest.manifest().clone())
        );
        assert_eq!(
            reopened
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .unwrap()
                .operations,
            canonical_governance
        );
        let advertised = &current.cards()[0].unsigned;
        assert_eq!(advertised.signer_device_id, peer.current_device.device_id());
        assert_eq!(
            advertised.iroh_endpoint_id,
            IrohEndpointId::from_bytes([24; 32])
        );
        assert_eq!(advertised.route, peer.card.card().unsigned.route);
    }

    #[test]
    fn accepted_contact_refresh_adopts_route_only_while_currently_accepted() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([18; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        let checkpoint = install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );

        let adopted = store
            .adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            )
            .unwrap();
        restore_checkpoint_after_adoption(&store, checkpoint, &adopted);
        let replay = store
            .adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            )
            .unwrap();
        assert!(!replay.governance_changed());
        assert!(!replay.route_changed());
        assert!(
            store
                .account_views()
                .load_current_checkpoint(local)
                .unwrap()
                .is_some()
        );

        let route = peer.card.card().unsigned.route.as_ref().unwrap();
        let canonical = store
            .device_routes()
            .state(crate::DeviceRouteSelector {
                account_id: peer.account,
                device_id: peer.current_device.device_id(),
                device_generation: peer.current_device.generation(),
            })
            .unwrap()
            .unwrap();
        assert_eq!(canonical.selected_envelope(), Some(route));
        assert_eq!(
            store
                .hub_cards()
                .current(peer.account)
                .unwrap()
                .unwrap()
                .device_routes(),
            std::slice::from_ref(route)
        );
    }

    fn interrupted_refresh(
        store: &Store,
        local: AccountId,
        peer: &PeerFixture,
        nonce: u8,
    ) -> crate::PeerGovernanceRefresh {
        interrupted_refresh_with_envelope(
            store,
            local,
            peer,
            nonce,
            peer.governance.last().unwrap().clone(),
        )
    }

    fn interrupted_refresh_with_envelope(
        store: &Store,
        local: AccountId,
        peer: &PeerFixture,
        nonce: u8,
        envelope: RootGovernanceEnvelope,
    ) -> crate::PeerGovernanceRefresh {
        use hub_core::peer_governance_exchange::{
            PeerGovernancePageUnsigned, PeerGovernanceRequestUnsigned,
        };
        let request = peer
            .current_device
            .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
                version: WireVersion::new(),
                local_account: local,
                peer_account: peer.account,
                target_manifest_id: peer.manifest.manifest_id(),
                target_governance_op_ids: BoundedVec::new(
                    peer.manifest
                        .manifest()
                        .id_body
                        .governance_heads
                        .as_slice()
                        .to_vec(),
                )
                .unwrap(),
                requester_device_id: peer.current_device.device_id(),
                requester_device_generation: peer.current_device.generation(),
                requester_manifest_id: ManifestId::from_bytes([221; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([222; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([223; 32]),
                request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes([nonce; 32]),
                limit: 512,
            })
            .unwrap();
        store
            .peer_governance_refresh()
            .begin(request.clone())
            .unwrap();
        let page = peer
            .current_device
            .sign_peer_governance_page(PeerGovernancePageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                local_account: local,
                peer_account: peer.account,
                target_manifest_id: peer.manifest.manifest_id(),
                responder_device_id: peer.current_device.device_id(),
                responder_device_generation: peer.current_device.generation(),
                responder_manifest_id: request.unsigned.requester_manifest_id,
                initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                responder_endpoint_id: request.unsigned.responder_endpoint_id,
                closure_id: hub_core::ids::PeerGovernanceClosureId::from_bytes([224; 32]),
                page_index: 0,
                next_cursor: Some(envelope.unsigned.governance_op_id),
                envelopes: BoundedVec::new(vec![envelope]).unwrap(),
                complete: false,
            })
            .unwrap();
        store.peer_governance_refresh().stage_page(&page).unwrap()
    }

    #[test]
    fn interrupted_contact_refresh_abort_keeps_old_authority_and_staging() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([225; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .hub_cards()
            .put(&peer.old_manifest, &peer.old_card)
            .unwrap();
        store
            .peer_governance()
            .merge_verified_closure(local, peer.account, &peer.governance[..1])
            .unwrap();
        let marker = interrupted_refresh(&store, local, &peer, 226);
        let old = store
            .peer_governance()
            .snapshot(local, peer.account)
            .unwrap()
            .unwrap();
        install_interrupted_refresh_checkpoint(&store, local, &peer);
        let prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        assert!(matches!(
            apply_prepared_accepted_contact_adoption(&store, &prepared, true, None),
            Err(AcceptedContactManifestAdoptionError::InjectedWriteFault)
        ));
        assert_eq!(
            store
                .peer_governance_refresh()
                .marker(local, peer.account)
                .unwrap(),
            Some(marker.clone())
        );
        assert_eq!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap(),
            Some(old.clone())
        );
        assert_eq!(
            store
                .hub_cards()
                .current(peer.account)
                .unwrap()
                .unwrap()
                .manifest(),
            peer.old_manifest.manifest()
        );
        drop(store);
        let reopened = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            reopened
                .peer_governance_refresh()
                .marker(local, peer.account)
                .unwrap(),
            Some(marker)
        );
        assert_eq!(
            reopened
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap(),
            Some(old)
        );
    }

    #[test]
    fn interrupted_contact_refresh_rechecks_marker_before_commit() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([227; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .peer_governance()
            .merge_verified_closure(local, peer.account, &peer.governance[..1])
            .unwrap();
        interrupted_refresh(&store, local, &peer, 228);
        install_interrupted_refresh_checkpoint(&store, local, &peer);
        let prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        let newer = interrupted_refresh(&store, local, &peer, 229);
        assert!(matches!(
            apply_prepared_accepted_contact_adoption(&store, &prepared, false, None),
            Err(AcceptedContactManifestAdoptionError::PreparedStateChanged)
        ));
        assert_eq!(
            store
                .peer_governance_refresh()
                .marker(local, peer.account)
                .unwrap(),
            Some(newer)
        );
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required
        );
    }

    fn install_interrupted_refresh_checkpoint(store: &Store, local: AccountId, peer: &PeerFixture) {
        let mut checkpoint = install_checkpoint(
            store,
            local,
            peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        checkpoint.frontier.peer_governance = AccountPeerGovernanceFrontiers::new(vec![
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .unwrap()
                .frontier,
        ])
        .unwrap();
        checkpoint.validate_integrity().unwrap();
        account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
    }

    #[test]
    fn contact_refresh_cannot_discard_a_staged_revocation_missing_from_its_closure() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = AccountId::from_bytes([230; 32]);
        let peer = PeerFixture::new();
        store
            .peer_governance()
            .merge_verified_closure(local, peer.account, &peer.governance[..1])
            .unwrap();
        let root = AccountMnemonic::import(PEER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let revocation = root
            .revoke_device(
                peer.current_device.device_id(),
                peer.current_device.generation(),
                0,
                None,
                GovernanceRefs::new(vec![peer.governance[2].unsigned.governance_op_id]).unwrap(),
                3,
            )
            .unwrap();
        let marker = interrupted_refresh_with_envelope(&store, local, &peer, 231, revocation);
        install_interrupted_refresh_checkpoint(&store, local, &peer);
        assert!(matches!(
            store.adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2
            ),
            Err(AcceptedContactManifestAdoptionError::InvalidGovernance)
        ));
        assert_eq!(
            store
                .peer_governance_refresh()
                .marker(local, peer.account)
                .unwrap(),
            Some(marker)
        );
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required
        );
    }

    #[test]
    fn accepted_contact_resolver_fallback_adopts_current_route_after_restart() {
        let peer = PeerFixture::new();
        for (marker, card) in [(19_u8, &peer.card), (20_u8, &peer.inline_card)] {
            let temp = tempfile::tempdir().unwrap();
            let local = AccountId::from_bytes([marker; 32]);
            {
                let store = Store::open(Some(temp.path())).unwrap();
                install_checkpoint(
                    &store,
                    local,
                    &peer,
                    peer.account,
                    peer.old_manifest.manifest_id(),
                    ContactState::ACCEPTED,
                );
            }
            {
                let reopened = Store::open(Some(temp.path())).unwrap();
                reopened
                    .adopt_accepted_contact_manifest(
                        local,
                        peer.account,
                        &peer.governance,
                        &peer.manifest,
                        card,
                        2,
                    )
                    .unwrap();
            }
            let reopened = Store::open(Some(temp.path())).unwrap();
            let route = card.card().unsigned.route.as_ref().unwrap();
            assert_eq!(
                reopened
                    .device_routes()
                    .state(crate::DeviceRouteSelector {
                        account_id: peer.account,
                        device_id: peer.current_device.device_id(),
                        device_generation: peer.current_device.generation(),
                    })
                    .unwrap()
                    .unwrap()
                    .selected_envelope(),
                Some(route)
            );
        }
    }

    #[test]
    fn detached_exact_route_adopts_non_card_signer_atomically_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let peer = PeerFixture::new();
        let selector = DeviceRouteSelector {
            account_id: peer.account,
            device_id: peer.target_device.device_id(),
            device_generation: peer.target_device.generation(),
        };
        {
            let store = Store::open(Some(temp.path())).unwrap();
            let local = local_route_fixture(&store);
            let checkpoint = install_checkpoint(
                &store,
                local.account,
                &peer,
                peer.account,
                peer.old_manifest.manifest_id(),
                ContactState::ACCEPTED,
            );
            let adopted = store
                .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                    local.account,
                    peer.account,
                    &peer.governance,
                    &peer.manifest,
                    &peer.card,
                    &peer.target_route,
                    2,
                    &local.authority,
                    &local.token,
                    local.endpoint,
                )
                .unwrap();
            assert!(adopted.authority_adopted());
            assert_eq!(
                adopted.exact_route_outcome(),
                &AcceptedContactExactRouteOutcome::Applied(DeviceRouteInstallOutcome::Inserted)
            );
            restore_checkpoint_after_adoption(&store, checkpoint, adopted.adoption());
            let authority = store
                .prepare_accepted_contact_route_authority(
                    local.account,
                    peer.account,
                    peer.card.card(),
                    selector,
                    2,
                )
                .unwrap();
            assert_eq!(authority.route(), &peer.target_route);
            assert_eq!(
                store
                    .revalidate_accepted_contact_route_authority(&authority, 2)
                    .unwrap(),
                peer.target_route
            );
            assert_ne!(
                peer.card.card().unsigned.signer_device_id,
                peer.target_route.unsigned.device_id
            );
            assert_eq!(
                store
                    .device_routes()
                    .state(selector)
                    .unwrap()
                    .unwrap()
                    .selected_envelope(),
                Some(&peer.target_route)
            );
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        let authority = reopened
            .prepare_accepted_contact_route_authority(
                local_route_fixture_account(),
                peer.account,
                peer.card.card(),
                selector,
                3,
            )
            .unwrap();
        assert_eq!(
            reopened
                .revalidate_accepted_contact_route_authority(&authority, 3)
                .unwrap(),
            peer.target_route
        );
        assert_eq!(
            reopened
                .device_routes()
                .state(selector)
                .unwrap()
                .unwrap()
                .selected_envelope(),
            Some(&peer.target_route)
        );
    }

    #[test]
    fn detached_exact_lower_response_retains_guarded_higher_route() {
        let temp = tempfile::tempdir().unwrap();
        let peer = PeerFixture::new();
        let route_n_plus_one = device_route(peer.account, &peer.target_device, 2);
        let store = Store::open(Some(temp.path())).unwrap();
        let local = local_route_fixture(&store);
        let checkpoint = install_checkpoint(
            &store,
            local.account,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let first = store
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &route_n_plus_one,
                2,
                &local.authority,
                &local.token,
                local.endpoint,
            )
            .unwrap();
        let checkpoint = restore_checkpoint_after_adoption(&store, checkpoint, first.adoption());
        let (_, refreshed_local_token) = store
            .device_routes()
            .selected_with_token(&local.authority, local.selector, local.endpoint, 3)
            .unwrap();

        let retained = store
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &peer.target_route,
                3,
                &local.authority,
                &refreshed_local_token,
                local.endpoint,
            )
            .unwrap();
        assert_eq!(
            retained.exact_route_outcome(),
            &AcceptedContactExactRouteOutcome::RetainedHigher {
                response_generation: 1,
                retained_generation: 2,
            }
        );
        assert_eq!(
            store
                .account_views()
                .load_current_checkpoint(local.account)
                .unwrap(),
            Some(checkpoint.clone())
        );
        let route_n_plus_two = device_route(peer.account, &peer.target_device, 3);
        let advanced = store
            .adopt_accepted_contact_manifest_with_exact_route(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &route_n_plus_two,
                3,
            )
            .unwrap();
        assert_eq!(
            advanced.exact_route_outcome(),
            &AcceptedContactExactRouteOutcome::Applied(DeviceRouteInstallOutcome::Updated)
        );
        assert!(!advanced.adoption().governance_changed());
        assert!(advanced.adoption().route_changed());
        assert_eq!(
            store
                .account_views()
                .load_current_checkpoint(local.account)
                .unwrap(),
            Some(checkpoint.clone())
        );
        let authority = store
            .prepare_accepted_contact_route_authority(
                local.account,
                peer.account,
                peer.card.card(),
                DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.target_device.device_id(),
                    device_generation: peer.target_device.generation(),
                },
                3,
            )
            .unwrap();
        assert_eq!(authority.route(), &route_n_plus_two);
        assert_eq!(
            store
                .revalidate_accepted_contact_route_authority(&authority, 3)
                .unwrap(),
            route_n_plus_two
        );
        assert_eq!(
            store
                .device_routes()
                .state(DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.target_device.device_id(),
                    device_generation: peer.target_device.generation(),
                })
                .unwrap()
                .unwrap()
                .selected_envelope(),
            Some(&route_n_plus_two)
        );
        drop(store);
        let reopened = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            reopened
                .account_views()
                .load_current_checkpoint(local.account)
                .unwrap(),
            Some(checkpoint)
        );
        assert_eq!(
            reopened
                .device_routes()
                .state(DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.target_device.device_id(),
                    device_generation: peer.target_device.generation(),
                })
                .unwrap()
                .unwrap()
                .selected_envelope(),
            Some(&route_n_plus_two)
        );
    }

    #[test]
    fn detached_exact_equal_conflict_commits_zero_selectable_effect() {
        let temp = tempfile::tempdir().unwrap();
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = local_route_fixture(&store);
        let checkpoint = install_checkpoint(
            &store,
            local.account,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let first = store
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &peer.target_route,
                2,
                &local.authority,
                &local.token,
                local.endpoint,
            )
            .unwrap();
        let checkpoint = restore_checkpoint_after_adoption(&store, checkpoint, first.adoption());
        let (_, refreshed_local_token) = store
            .device_routes()
            .selected_with_token(&local.authority, local.selector, local.endpoint, 3)
            .unwrap();
        let mut conflict_unsigned = peer.target_route.unsigned.clone();
        conflict_unsigned.expires_at_ms -= 1;
        let conflict = peer
            .target_device
            .sign_device_route(conflict_unsigned)
            .unwrap();

        let conflicted = store
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &conflict,
                3,
                &local.authority,
                &refreshed_local_token,
                local.endpoint,
            )
            .unwrap();
        assert_eq!(
            conflicted.exact_route_outcome(),
            &AcceptedContactExactRouteOutcome::Applied(DeviceRouteInstallOutcome::Conflicted)
        );
        assert!(conflicted.adoption().route_changed());
        assert_eq!(
            store
                .account_views()
                .load_current_checkpoint(local.account)
                .unwrap(),
            Some(checkpoint)
        );
        assert!(matches!(
            store.prepare_accepted_contact_route_authority(
                local.account,
                peer.account,
                peer.card.card(),
                DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.target_device.device_id(),
                    device_generation: peer.target_device.generation(),
                },
                3,
            ),
            Err(crate::AcceptedContactRouteAuthorityError::DeviceRoute(
                crate::DeviceRouteStoreError::RouteGenerationConflicted { generation: 1 }
            ))
        ));
        let state = store
            .device_routes()
            .state(DeviceRouteSelector {
                account_id: peer.account,
                device_id: peer.target_device.device_id(),
                device_generation: peer.target_device.generation(),
            })
            .unwrap()
            .unwrap();
        assert_eq!(state.conflict_digests().len(), 2);
        assert!(state.selected_envelope().is_none());
    }

    #[test]
    fn detached_exact_route_requires_current_accepted_contact_before_effect() {
        let temp = tempfile::tempdir().unwrap();
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        let local = local_route_fixture(&store);
        install_checkpoint(
            &store,
            local.account,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::PENDING,
        );

        assert!(matches!(
            store.adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &peer.target_route,
                2,
                &local.authority,
                &local.token,
                local.endpoint,
            ),
            Err(AcceptedContactManifestAdoptionError::ContactNotAccepted)
        ));
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
        assert!(
            store
                .peer_governance()
                .snapshot(local.account, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .device_routes()
                .state(DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.target_device.device_id(),
                    device_generation: peer.target_device.generation(),
                })
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn detached_exact_post_commit_proof_rejects_route_interleaving() {
        let temp = tempfile::tempdir().unwrap();
        let peer = PeerFixture::new();
        let route_n_plus_one = device_route(peer.account, &peer.target_device, 2);
        let selector = DeviceRouteSelector {
            account_id: peer.account,
            device_id: peer.target_device.device_id(),
            device_generation: peer.target_device.generation(),
        };
        let store = Store::open(Some(temp.path())).unwrap();
        let local = local_route_fixture(&store);
        let checkpoint = install_checkpoint(
            &store,
            local.account,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let first = store
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &peer.target_route,
                2,
                &local.authority,
                &local.token,
                local.endpoint,
            )
            .unwrap();
        let checkpoint = restore_checkpoint_after_adoption(&store, checkpoint, first.adoption());
        let proof_n = store
            .prepare_accepted_contact_route_authority(
                local.account,
                peer.account,
                peer.card.card(),
                selector,
                2,
            )
            .unwrap();
        let (_, refreshed_local_token) = store
            .device_routes()
            .selected_with_token(&local.authority, local.selector, local.endpoint, 3)
            .unwrap();
        let advanced = store
            .adopt_accepted_contact_manifest_with_detached_route_for_publication(
                local.account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                &route_n_plus_one,
                3,
                &local.authority,
                &refreshed_local_token,
                local.endpoint,
            )
            .unwrap();
        restore_checkpoint_after_adoption(&store, checkpoint, advanced.adoption());

        assert!(matches!(
            store.revalidate_accepted_contact_route_authority(&proof_n, 3),
            Err(crate::AcceptedContactRouteAuthorityError::PreparedStateChanged)
        ));
        let proof_n_plus_one = store
            .prepare_accepted_contact_route_authority(
                local.account,
                peer.account,
                peer.card.card(),
                selector,
                3,
            )
            .unwrap();
        assert_eq!(proof_n_plus_one.route(), &route_n_plus_one);
    }

    #[test]
    fn contact_snapshot_cannot_select_n_after_canonical_n_plus_one() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([6; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        store
            .adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            )
            .unwrap();
        for operation in &peer.governance {
            store
                .governance()
                .append(operation, operation.unsigned.id_body.parents.as_slice())
                .unwrap();
        }
        let authority = validate_complete_governance(peer.account, &peer.governance)
            .unwrap()
            .authority_snapshot()
            .unwrap();
        let route_n = peer.card.card().unsigned.route.clone().unwrap();
        let route_n_plus_one = device_route(peer.account, &peer.current_device, 2);
        store
            .device_routes()
            .admit(&authority, &route_n_plus_one, 2)
            .unwrap();

        let current = store.hub_cards().current(peer.account).unwrap().unwrap();
        assert!(
            !current
                .device_routes()
                .iter()
                .any(|route| route == &route_n)
        );
        if let Some(route) = current.device_routes().first() {
            assert_eq!(route, &route_n_plus_one);
        }
    }

    #[test]
    fn contact_scope_reverse_order_and_restart_preserve_canonical_high_water() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([7; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        for operation in &peer.governance {
            store
                .governance()
                .append(operation, operation.unsigned.id_body.parents.as_slice())
                .unwrap();
        }
        let authority = validate_complete_governance(peer.account, &peer.governance)
            .unwrap()
            .authority_snapshot()
            .unwrap();
        let route_n_plus_one = device_route(peer.account, &peer.current_device, 2);
        store
            .device_routes()
            .admit(&authority, &route_n_plus_one, 2)
            .unwrap();
        assert!(matches!(
            store.adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            ),
            Err(AcceptedContactManifestAdoptionError::DeviceRoute(
                crate::DeviceRouteStoreError::RouteGenerationRollback { .. }
            ))
        ));
        drop(store);

        let reopened = Store::open(Some(temp.path())).unwrap();
        assert!(
            reopened
                .hub_cards()
                .current(peer.account)
                .unwrap()
                .is_none()
        );
        let canonical = reopened
            .device_routes()
            .selected_for_dial(
                &authority,
                crate::DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.current_device.device_id(),
                    device_generation: peer.current_device.generation(),
                },
                3,
            )
            .unwrap();
        assert_eq!(canonical.route(), &route_n_plus_one);
    }

    #[test]
    fn non_accepted_contact_leaves_peer_state_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([2; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::PENDING,
        );
        assert!(matches!(
            store.adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            ),
            Err(AcceptedContactManifestAdoptionError::ContactNotAccepted)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
    }

    #[test]
    fn identical_card_is_idempotent_across_local_accounts() {
        let temp = tempfile::tempdir().unwrap();
        let first = AccountId::from_bytes([3; 32]);
        let second = AccountId::from_bytes([4; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            first,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let first_adoption = store
            .adopt_accepted_contact_manifest(
                first,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            )
            .unwrap();
        assert!(first_adoption.changed());
        install_checkpoint(
            &store,
            second,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let adopted = store
            .adopt_accepted_contact_manifest(
                second,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            )
            .unwrap();
        assert_eq!(
            adopted.hub_card_outcome(),
            HubCardPutOutcome::AlreadyPresent
        );
        assert!(adopted.changed());
        assert!(
            store
                .peer_governance()
                .snapshot(second, peer.account)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn quarantine_frontier_advance_before_prepare_denies_accepted_contact_adoption() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([5; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        advance_quarantine_frontier(&store, local, peer.account);

        assert!(matches!(
            store.adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            ),
            Err(AcceptedContactManifestAdoptionError::AccountViewUnavailable)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
    }

    #[test]
    fn quarantine_frontier_advance_after_prepare_aborts_without_peer_or_card_effects() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([6; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        advance_quarantine_frontier(&store, local, peer.account);
        assert!(matches!(
            apply_prepared_accepted_contact_adoption(&store, &prepared, false, None),
            Err(AcceptedContactManifestAdoptionError::PreparedStateChanged)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
    }

    #[test]
    fn source_frontier_advance_before_prepare_denies_accepted_contact_adoption() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([11; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        advance_source_frontier(&store, local, &peer);

        assert!(matches!(
            store.adopt_accepted_contact_manifest(
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            ),
            Err(AcceptedContactManifestAdoptionError::AccountViewUnavailable)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
    }

    #[test]
    fn source_frontier_advance_after_prepare_aborts_without_peer_or_card_effects() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([12; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        advance_source_frontier(&store, local, &peer);
        assert!(matches!(
            apply_prepared_accepted_contact_adoption(&store, &prepared, false, None),
            Err(AcceptedContactManifestAdoptionError::PreparedStateChanged)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
    }

    #[test]
    fn accepted_contact_writer_uses_only_prepared_point_reads() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([7; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        crate::peer_governance::reset_prepared_writer_activity();
        apply_prepared_accepted_contact_adoption(&store, &prepared, false, None).unwrap();
        let activity = crate::peer_governance::prepared_writer_activity();
        assert!(activity.point_reads > 0);
        assert_eq!(activity.closure_iterations, 0);
        assert_eq!(activity.closure_decodes, 0);
        assert_eq!(activity.trust_reductions, 0);
        assert_eq!(activity.manifest_scans, 0);
        assert_eq!(activity.manifest_decodes, 0);
        assert_eq!(activity.manifest_trust_reductions, 0);
        assert_eq!(activity.manifest_quota_computations, 0);
        assert_eq!(activity.hub_card_scans, 0);
        assert_eq!(activity.hub_card_decodes, 0);
        assert_eq!(activity.hub_card_trust_reductions, 0);
    }

    #[test]
    fn accepted_contact_tampered_outer_digest_has_no_writer_effects() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([8; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let mut prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        prepared.digest[0] ^= 0xff;
        assert_invalid_prepared_has_no_writer_effects(&store, local, peer.account, &prepared);
    }

    #[test]
    fn accepted_contact_tampered_hub_card_scope_has_no_writer_effects() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([9; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let mut prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        prepared.hub_card_outcome = match prepared.hub_card_outcome {
            HubCardPutOutcome::Inserted => HubCardPutOutcome::Updated,
            HubCardPutOutcome::Updated | HubCardPutOutcome::AlreadyPresent => {
                HubCardPutOutcome::Inserted
            }
        };
        prepared.digest = accepted_contact_digest(&prepared).unwrap();
        assert_invalid_prepared_has_no_writer_effects(&store, local, peer.account, &prepared);
    }

    #[test]
    fn accepted_contact_tampered_current_contact_digest_has_no_writer_effects() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([10; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let mut prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        prepared.current_contact.corrupt_digest_for_test();
        prepared.digest = accepted_contact_digest(&prepared).unwrap();
        assert_invalid_prepared_has_no_writer_effects(&store, local, peer.account, &prepared);
    }

    #[test]
    fn accepted_contact_injected_abort_survives_restart_without_partial_state() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([7; 32]);
        let peer = PeerFixture::new();
        {
            let store = Store::open(Some(temp.path())).unwrap();
            store
                .hub_cards()
                .put(&peer.old_manifest, &peer.old_card)
                .unwrap();
            install_checkpoint(
                &store,
                local,
                &peer,
                peer.account,
                peer.old_manifest.manifest_id(),
                ContactState::ACCEPTED,
            );
            let prepared = prepare_accepted_contact_adoption(
                &store,
                local,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                2,
            )
            .unwrap();
            assert!(matches!(
                apply_prepared_accepted_contact_adoption(&store, &prepared, true, None),
                Err(AcceptedContactManifestAdoptionError::InjectedWriteFault)
            ));
        }
        let reopened = Store::open(Some(temp.path())).unwrap();
        assert!(
            reopened
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        let current = reopened.hub_cards().current(peer.account).unwrap().unwrap();
        assert_eq!(current.manifest(), peer.old_manifest.manifest());
        assert!(
            reopened
                .manifests()
                .get_trusted(peer.account, peer.manifest.manifest_id())
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .device_routes()
                .state(crate::DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.current_device.device_id(),
                    device_generation: peer.current_device.generation(),
                })
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn deauthorized_transmitted_route_has_zero_adoption_and_wake() {
        let temp = tempfile::tempdir().unwrap();
        let local = AccountId::from_bytes([17; 32]);
        let peer = PeerFixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        install_checkpoint(
            &store,
            local,
            &peer,
            peer.account,
            peer.manifest.manifest_id(),
            ContactState::ACCEPTED,
        );
        let prepared = prepare_accepted_contact_adoption(
            &store,
            local,
            peer.account,
            &peer.governance,
            &peer.manifest,
            &peer.card,
            2,
        )
        .unwrap();
        let write = store.database().begin_write().unwrap();
        account_view::invalidate_in_write(&write, local).unwrap();
        write.commit().unwrap();

        assert!(matches!(
            apply_prepared_accepted_contact_adoption(&store, &prepared, false, None),
            Err(AcceptedContactManifestAdoptionError::PreparedStateChanged)
                | Err(AcceptedContactManifestAdoptionError::ContactNotAccepted)
        ));
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
        assert!(
            store
                .device_routes()
                .state(crate::DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.current_device.device_id(),
                    device_generation: peer.current_device.generation(),
                })
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn in_flight_n_completion_cannot_adopt_after_local_n_plus_one() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let peer = PeerFixture::new();
        let local_root = AccountMnemonic::import(LOCAL_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let local_device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[41; 32], [42; 32], [43; 32]],
                index: 0,
            },
        )
        .unwrap();
        let local_account = local_root.account_id();
        let local_endpoint = IrohEndpointId::from_bytes([44; 32]);
        let authorization = local_root
            .authorize_device(
                &local_device,
                local_endpoint,
                MailboxInboxId::from_bytes([45; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        store.governance().append(&authorization, &[]).unwrap();
        let local_authority =
            validate_complete_governance(local_account, std::slice::from_ref(&authorization))
                .unwrap()
                .authority_snapshot()
                .unwrap();
        let local_n = device_route(local_account, &local_device, 1);
        store
            .device_routes()
            .admit(&local_authority, &local_n, 2)
            .unwrap();
        let (_, token_n) = store
            .device_routes()
            .selected_with_token(
                &local_authority,
                crate::DeviceRouteSelector {
                    account_id: local_account,
                    device_id: local_device.device_id(),
                    device_generation: local_device.generation(),
                },
                local_endpoint,
                2,
            )
            .unwrap();
        let local_n_plus_one = device_route(local_account, &local_device, 2);
        store
            .device_routes()
            .admit(&local_authority, &local_n_plus_one, 3)
            .unwrap();
        install_checkpoint(
            &store,
            local_account,
            &peer,
            peer.account,
            peer.old_manifest.manifest_id(),
            ContactState::ACCEPTED,
        );

        let error = store
            .adopt_accepted_contact_manifest_for_publication(
                local_account,
                peer.account,
                &peer.governance,
                &peer.manifest,
                &peer.card,
                3,
                &local_authority,
                &token_n,
                local_endpoint,
            )
            .unwrap_err();
        assert!(
            matches!(
                error,
                AcceptedContactManifestAdoptionError::DeviceRoute(
                    crate::DeviceRouteStoreError::RouteChanged
                )
            ),
            "unexpected guarded adoption error: {error:?}"
        );
        assert!(
            store
                .peer_governance()
                .snapshot(local_account, peer.account)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer.account).unwrap().is_none());
        assert!(
            store
                .device_routes()
                .state(crate::DeviceRouteSelector {
                    account_id: peer.account,
                    device_id: peer.current_device.device_id(),
                    device_generation: peer.current_device.generation(),
                })
                .unwrap()
                .is_none()
        );
    }

    fn install_checkpoint(
        store: &Store,
        local: AccountId,
        peer_fixture: &PeerFixture,
        peer: AccountId,
        peer_manifest: ManifestId,
        state: ContactState,
    ) -> AccountViewCheckpoint {
        let local_frontier = store.governance().frontier(local).unwrap();
        let local_manifest = if local_frontier.is_empty() {
            empty_manifest(local)
        } else {
            let local_governance = {
                let read = store.database().begin_read().unwrap();
                crate::governance::snapshot_in_read(&read, local).unwrap()
            };
            validate_complete_governance(local, &local_governance.operations)
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone()
        };
        let relationship = RelationshipDocumentIdBody {
            version: WireVersion::new(),
            owner_account: local,
            peer_account: peer,
            generation: 1,
        };
        let descriptor = SyncDocumentDescriptor::relationship(relationship.clone());
        let document_id = descriptor.derive_document_id().unwrap();
        let event = relationship_fixture_event(peer_fixture, local);
        let governance = validate_complete_governance(peer, &peer_fixture.governance).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(peer_fixture.manifest.manifest(), &peer_fixture.governance)
            .unwrap();
        let reduction = reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: peer,
                peer_account: local,
                device_id: peer_fixture.current_device.device_id(),
                device_generation: peer_fixture.current_device.generation(),
            },
            governance: &governance,
            events: std::slice::from_ref(&event),
            freeze_openings: &[],
            manifests: &catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap();
        store
            .relationships()
            .append_verified_lane(local, &reduction)
            .unwrap();
        let relationship_descriptor =
            crate::RelationshipDocumentDescriptor::new(relationship.clone()).unwrap();
        let mut document = RelationshipDocument::new(relationship.clone()).unwrap();
        document
            .apply_record(&RelationshipDocumentRecord::relationship_event(&event).unwrap())
            .unwrap();
        let document_snapshot = document.save().unwrap();
        let mut write = store.database().begin_write().unwrap();
        crate::relationship::durable_write(&mut write).unwrap();
        crate::relationship::reservation::install_materialized_for_test(&write, &relationship);
        crate::documents::replace_relationship_document_in_transaction(
            &write,
            &relationship_descriptor,
            None,
            &document_snapshot.heads,
            &document_snapshot.bytes,
        )
        .unwrap();
        let mut account_usage = crate::relationship::read_account_usage(&write, local).unwrap();
        let mut directory_usage = crate::relationship::read_directory_usage(&write).unwrap();
        crate::relationship::apply_document_usage(
            &mut account_usage,
            &mut directory_usage,
            0,
            document.metrics().change_count,
            0,
            document_snapshot.bytes.len(),
            true,
        )
        .unwrap();
        crate::relationship::persist_usage(&write, &account_usage, &directory_usage).unwrap();
        let requested = provenance(30, peer, peer_manifest);
        let accepted = (state == ContactState::ACCEPTED)
            .then(|| provenance(31, local, local_manifest.manifest_id));
        let id_body = AccountViewIdBody {
            version: WireVersion::new(),
            account_id: local,
            manifest: local_manifest.clone(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
            profile: None,
            contacts: ContactViews::new(vec![ContactView {
                version: WireVersion::new(),
                peer_account: peer,
                state,
                request_id: Some(FriendRequestId::from_bytes([32; 16])),
                requested: Some(requested),
                accepted,
                private_policy_operation_id: None,
            }])
            .unwrap(),
            space_directory: BoundedVec::new(Vec::new()).unwrap(),
            activity_retention: None,
            activity: BoundedVec::new(Vec::new()).unwrap(),
        };
        let peer_frontier =
            peer_governance::build_frontier(local, peer, 0, true, &BTreeMap::new()).unwrap();
        let checkpoint = AccountViewCheckpoint {
            version: WireVersion::new(),
            account_id: local,
            frontier: AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: local,
                governance_heads: AccountGovernanceHeads::new(local_frontier).unwrap(),
                source_heads: BoundedVec::new(Vec::new()).unwrap(),
                quarantine: RelationshipQuarantineFrontier::empty(local).unwrap(),
                documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                    document_id,
                    descriptor,
                    revision: 1,
                    heads: SyncHeads::new(document_snapshot.heads.clone()).unwrap(),
                }])
                .unwrap(),
                peer_governance: AccountPeerGovernanceFrontiers::new(vec![peer_frontier]).unwrap(),
            },
            snapshot: AccountViewSnapshot {
                version: WireVersion::new(),
                view_id: derive_account_view_id(&id_body).unwrap(),
                id_body,
            },
        };
        checkpoint.validate_integrity().unwrap();
        write.commit().unwrap();
        account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
        checkpoint
    }

    fn restore_checkpoint_after_adoption(
        store: &Store,
        mut checkpoint: AccountViewCheckpoint,
        adoption: &AcceptedContactManifestAdoption,
    ) -> AccountViewCheckpoint {
        checkpoint.frontier.peer_governance =
            AccountPeerGovernanceFrontiers::new(vec![adoption.peer_governance_frontier().clone()])
                .unwrap();
        checkpoint.validate_integrity().unwrap();
        account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
        checkpoint
    }

    fn relationship_fixture_event(peer: &PeerFixture, local: AccountId) -> SignedRelationshipEvent {
        let payload = RelationshipContactRequested {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([32; 16]),
            peer_account: local,
            display_name: BoundedString::new("Peer".to_owned()).unwrap(),
            avatar_included: false,
        };
        let id_body = RelationshipEventIdBody {
            version: WireVersion::new(),
            account_id: peer.account,
            peer_account: local,
            author_device_id: peer.current_device.device_id(),
            author_device_generation: peer.current_device.generation(),
            author_manifest_id: peer.manifest.manifest_id(),
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
            created_at_ms: 1,
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        peer.current_device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    fn advance_quarantine_frontier(store: &Store, local: AccountId, peer: AccountId) {
        let device = DeviceId::from_bytes([91; 32]);
        let record = StoredRelationshipLaneQuarantine::new(
            local,
            local,
            peer,
            device,
            1,
            RelationshipLaneOverflowWitnessHash::from_bytes([92; 32]),
            RelationshipLaneQuarantineState::UNPUBLISHED,
            None,
        )
        .unwrap();
        let body = RelationshipQuarantineSetHashBody::from_entries(
            local,
            vec![RelationshipQuarantineEntry::lane(record.clone())],
        )
        .unwrap();
        let frontier = RelationshipQuarantineFrontier::new(
            local,
            1,
            derive_relationship_quarantine_set_hash(&body).unwrap(),
            1,
            0,
            0,
        )
        .unwrap();
        let mut lane_key = [0_u8; 132];
        lane_key[..32].copy_from_slice(local.as_bytes());
        lane_key[32..64].copy_from_slice(local.as_bytes());
        lane_key[64..96].copy_from_slice(peer.as_bytes());
        lane_key[96..128].copy_from_slice(device.as_bytes());
        lane_key[128..].copy_from_slice(&1_u32.to_be_bytes());
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::RELATIONSHIP_LANE_QUARANTINE)
            .unwrap()
            .insert(
                lane_key.as_slice(),
                encode_canonical_body(&record).unwrap().as_slice(),
            )
            .unwrap();
        write
            .open_table(schema::RELATIONSHIP_QUARANTINE_FRONTIER)
            .unwrap()
            .insert(
                local.as_bytes().as_slice(),
                encode_canonical_body(&frontier).unwrap().as_slice(),
            )
            .unwrap();
        write.commit().unwrap();
    }

    fn advance_source_frontier(store: &Store, local: AccountId, peer: &PeerFixture) {
        let scope_id = derive_scope_id(&ScopeIdBody::account(local)).unwrap();
        let document_id = derive_document_id(&DocumentIdBody {
            version: WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        })
        .unwrap();
        let manifest_id = empty_manifest(local).manifest_id;
        let id_body = OperationIdBody {
            version: WireVersion::new(),
            account_id: local,
            scope_id,
            document_id,
            author_device_id: peer.current_device.device_id(),
            author_device_generation: peer.current_device.generation(),
            author_manifest_id: manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 1,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![1]).unwrap(),
        };
        let operation = peer
            .current_device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        let canonical = encode_canonical_body(&operation).unwrap();
        let mut source_value = Vec::with_capacity(6 + canonical.len());
        source_value.extend_from_slice(&1_u16.to_be_bytes());
        source_value.extend_from_slice(&u32::try_from(canonical.len()).unwrap().to_be_bytes());
        source_value.extend_from_slice(&canonical);
        let selector = [
            local.as_bytes().as_slice(),
            peer.current_device.device_id().as_bytes(),
            &peer.current_device.generation().to_be_bytes(),
        ]
        .concat();
        let mut operation_key = selector.clone();
        operation_key.extend_from_slice(&1_u64.to_be_bytes());
        let mut head = Vec::with_capacity(42);
        head.extend_from_slice(&1_u16.to_be_bytes());
        head.extend_from_slice(&1_u64.to_be_bytes());
        head.extend_from_slice(operation.unsigned.operation_id.as_bytes());
        let mut usage = Vec::with_capacity(26);
        usage.extend_from_slice(&1_u16.to_be_bytes());
        usage.extend_from_slice(&1_u64.to_be_bytes());
        usage.extend_from_slice(&1_u64.to_be_bytes());
        usage.extend_from_slice(&u64::try_from(source_value.len()).unwrap().to_be_bytes());

        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::LOCAL_SOURCE_LOG)
            .unwrap()
            .insert(operation_key.as_slice(), source_value.as_slice())
            .unwrap();
        write
            .open_table(schema::LOCAL_SOURCE_HEADS)
            .unwrap()
            .insert(selector.as_slice(), head.as_slice())
            .unwrap();
        write
            .open_table(schema::LOCAL_SOURCE_USAGE)
            .unwrap()
            .insert(local.as_bytes().as_slice(), usage.as_slice())
            .unwrap();
        write.commit().unwrap();
    }

    fn assert_invalid_prepared_has_no_writer_effects(
        store: &Store,
        local: AccountId,
        peer: AccountId,
        prepared: &PreparedAcceptedContactAdoption,
    ) {
        crate::peer_governance::reset_prepared_writer_activity();
        assert!(matches!(
            apply_prepared_accepted_contact_adoption(store, prepared, false, None),
            Err(AcceptedContactManifestAdoptionError::InvalidPrepared)
        ));
        let activity = crate::peer_governance::prepared_writer_activity();
        assert_eq!(activity.point_reads, 0);
        assert!(
            store
                .peer_governance()
                .snapshot(local, peer)
                .unwrap()
                .is_none()
        );
        assert!(store.hub_cards().current(peer).unwrap().is_none());
        assert!(
            store
                .account_views()
                .load_current_checkpoint(local)
                .unwrap()
                .is_some()
        );
    }

    fn empty_manifest(account: AccountId) -> DeviceManifest {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: account,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([40; 32]),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn provenance(
        marker: u8,
        event_account: AccountId,
        author_manifest_id: ManifestId,
    ) -> RelationshipEventProvenance {
        RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([marker; 32]),
            event_account,
            author_manifest_id,
            governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
            freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
        }
    }
}
