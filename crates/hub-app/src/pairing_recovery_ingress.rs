use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hub_core::{
    account_governance::{AccountGovernancePage, AccountGovernanceRequest},
    ids::IrohEndpointId,
    pairing_recovery::{
        PairingRecoveryDeviceSelector, PairingRecoveryInstalled, PairingRecoveryRequest,
    },
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy, PairingRecoveryExporterSecret, seal_pairing_recovery_bootstrap,
    verify_pairing_recovery_request,
};
use hub_net::{
    AuthenticatedTransportPeer, PairingGovernanceProvider, PairingRecoveryService,
    PairingRecoveryServiceError, PreparedPairingRecovery,
};

use crate::{
    HubApp,
    pairing_bootstrap_source::{PairingBootstrapSource, PairingBootstrapSourceError},
};

const RECOVERY_ADMISSION_WINDOW: Duration = Duration::from_secs(60);
const RECOVERY_ADMISSION_GLOBAL_LIMIT: usize = 32;
const RECOVERY_ADMISSION_PER_PEER_LIMIT: usize = 2;
const RECOVERY_ADMISSION_SUBJECT_LIMIT: usize = 64;

// Emit only checked, static error categories. Nested store errors can contain
// paths and protocol errors can contain selectors, so never format them here.
fn recovery_unavailable(stage: &'static str, code: &'static str) -> PairingRecoveryServiceError {
    tracing::info!(stage, code, "pairing recovery refused");
    PairingRecoveryServiceError::Unavailable
}

fn source_unavailable(
    stage: &'static str,
    error: PairingBootstrapSourceError,
) -> PairingRecoveryServiceError {
    let code = match error {
        PairingBootstrapSourceError::Withdrawn => return PairingRecoveryServiceError::Withdrawn,
        PairingBootstrapSourceError::AuthorizationMismatch => "AuthorizationMismatch",
        PairingBootstrapSourceError::ManifestMismatch => "ManifestMismatch",
        PairingBootstrapSourceError::TrustedManifestMismatch => "TrustedManifestMismatch",
        PairingBootstrapSourceError::GovernanceFrontierMismatch => "GovernanceFrontierMismatch",
        PairingBootstrapSourceError::GovernanceChanged => "GovernanceChanged",
        PairingBootstrapSourceError::ApproverMismatch => "ApproverMismatch",
        PairingBootstrapSourceError::InvalidRecoveryRequest => "InvalidRecoveryRequest",
        PairingBootstrapSourceError::SourceMismatch => "SourceMismatch",
        PairingBootstrapSourceError::InvalidBootstrap => "InvalidBootstrap",
        PairingBootstrapSourceError::Authorization(_) => "Authorization",
        PairingBootstrapSourceError::Governance(_) => "Governance",
        PairingBootstrapSourceError::Manifest(_) => "Manifest",
        PairingBootstrapSourceError::ManifestStore(_) => "ManifestStore",
        PairingBootstrapSourceError::Document(_) => "Document",
        PairingBootstrapSourceError::GovernanceStore(_) => "GovernanceStore",
        PairingBootstrapSourceError::HubCardStore(
            hub_store::HubCardStoreError::AuthorityMismatch,
        ) => "HubCardStore::AuthorityMismatch",
        PairingBootstrapSourceError::HubCardStore(_) => "HubCardStore",
        PairingBootstrapSourceError::Crypto(_) => "Crypto",
    };
    recovery_unavailable(stage, code)
}

enum RecoveryEndpoint {
    Bound(hub_net::IrohEndpoint),
    #[cfg(test)]
    Synthetic,
}

/// Product boundary for bounded post-authorization pairing recovery.
pub struct PairingRecoveryIngress {
    endpoint: RecoveryEndpoint,
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    local_endpoint_id: IrohEndpointId,
    admission: RecoveryAdmission,
}

impl PairingRecoveryIngress {
    #[must_use]
    pub fn new(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        endpoint: hub_net::IrohEndpoint,
    ) -> Self {
        let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        Self {
            endpoint: RecoveryEndpoint::Bound(endpoint),
            app,
            local_device,
            local_endpoint_id,
            admission: RecoveryAdmission::new(
                RECOVERY_ADMISSION_WINDOW,
                RECOVERY_ADMISSION_GLOBAL_LIMIT,
                RECOVERY_ADMISSION_PER_PEER_LIMIT,
                RECOVERY_ADMISSION_SUBJECT_LIMIT,
            ),
        }
    }

    #[cfg(test)]
    fn synthetic_source_binding(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        local_endpoint_id: IrohEndpointId,
    ) -> Self {
        Self {
            endpoint: RecoveryEndpoint::Synthetic,
            app,
            local_device,
            local_endpoint_id,
            admission: RecoveryAdmission::new(
                RECOVERY_ADMISSION_WINDOW,
                RECOVERY_ADMISSION_GLOBAL_LIMIT,
                RECOVERY_ADMISSION_PER_PEER_LIMIT,
                RECOVERY_ADMISSION_SUBJECT_LIMIT,
            ),
        }
    }

    fn refresh_source_publication(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<(), PairingRecoveryServiceError> {
        #[cfg_attr(
            not(test),
            expect(
                clippy::infallible_destructuring_match,
                reason = "Tests also exercise a synthetic endpoint; production has only bound endpoints."
            )
        )]
        let endpoint = match &self.endpoint {
            RecoveryEndpoint::Bound(endpoint) => endpoint,
            #[cfg(test)]
            RecoveryEndpoint::Synthetic => return Ok(()),
        };
        let identity = self
            .app
            .store()
            .local_identity()
            .map_err(|_| recovery_unavailable("recovery local publication identity", "Store"))?
            .filter(|identity| identity.account_id() == account_id)
            .ok_or_else(|| {
                recovery_unavailable(
                    "recovery local publication identity",
                    "AccountMismatchOrMissing",
                )
            })?;
        // Only the verified successor preparation path can consume a historical
        // installed card. Normal consumers still demand exact current authority.
        if self
            .app
            .store()
            .hub_cards()
            .local_route_for_authority_refresh(account_id)
            .map_err(|_| {
                recovery_unavailable("recovery local publication predecessor", "HubCardStore")
            })?
            .is_none()
        {
            // Before a local live card exists, the source still validates
            // current membership below without creating publication state.
            return Ok(());
        }
        let now_ms = hub_core::time::unix_now_ms().map_err(|_| {
            recovery_unavailable("recovery local publication clock", "ClockUnavailable")
        })?;
        self.app
            .prepare_local_hub_card_for_active_device(
                identity,
                endpoint,
                &self.local_device,
                now_ms,
            )
            .map_err(|_| {
                recovery_unavailable(
                    "recovery local publication successor",
                    "CurrentAuthorityOrCommitRejected",
                )
            })?;
        Ok(())
    }

    fn prepare_for_peer(
        &self,
        peer_endpoint_id: IrohEndpointId,
        request: PairingRecoveryRequest,
        exporter: PairingRecoveryExporterSecret,
    ) -> Result<PreparedRecovery, PairingRecoveryServiceError> {
        if peer_endpoint_id != request.unsigned.requester_endpoint_id {
            return Err(recovery_unavailable(
                "recovery peer binding",
                "EndpointMismatch",
            ));
        }

        let source_selector = PairingRecoveryDeviceSelector {
            account_id: request.unsigned.source.account_id,
            device_id: self.local_device.device_id(),
            device_generation: self.local_device.generation(),
        };
        let verified = verify_pairing_recovery_request(
            &request,
            source_selector,
            self.local_endpoint_id,
            &exporter,
        )
        .map_err(|error| {
            // CryptoError is explicitly redacted at the crypto boundary.
            crate::pairing_approval::trace_pairing_activation(
                "recovery request verification",
                error,
            );
            PairingRecoveryServiceError::Unavailable
        })?;
        // M-B: the lookup reads and validates the account's complete governance, so the
        // bounded admission is charged before it: a stranger naming this account cannot make
        // the device do that work for free. Requests that fail verification above cost nothing.
        if !self.admission.charge(peer_endpoint_id) {
            return Err(recovery_unavailable(
                "recovery admission",
                "AdmissionLimitOrUnavailable",
            ));
        }
        crate::pairing_approval::trace_pairing_activation(
            "recovery prepare request activation",
            request.unsigned.activation.is_some(),
        );
        // Source preparation checks exact selected authorization and current active
        // source before it reads the card. A stale publication is repaired through
        // current successor signing, never admitted as a current card.
        let mut source = match PairingBootstrapSource::prepare_recovery(
            &request,
            Arc::clone(&self.local_device),
            self.app.store(),
        ) {
            Ok(source) => source,
            Err(PairingBootstrapSourceError::HubCardStore(
                hub_store::HubCardStoreError::AuthorityMismatch,
            )) => {
                self.refresh_source_publication(request.unsigned.source.account_id)?;
                PairingBootstrapSource::prepare_recovery(
                    &request,
                    Arc::clone(&self.local_device),
                    self.app.store(),
                )
                .map_err(|error| {
                    source_unavailable("recovery repaired source preparation", error)
                })?
            }
            Err(error) => {
                return Err(source_unavailable(
                    "recovery initial source preparation",
                    error,
                ));
            }
        };
        if let Some(activation) = &request.unsigned.activation {
            let authority =
                crate::pairing_activation::accept_pairing_activation(self.app.store(), activation)
                    .map_err(|_| {
                        recovery_unavailable(
                            "recovery request activation acceptance",
                            "ActivationRejected",
                        )
                    })?;
            source.admit_target_route(
                self.app.store(),
                &authority,
                crate::PairingClock::now(&crate::SystemPairingClock::new()).wall_ms(),
            );
            self.app
                .install_current_authority(&authority)
                .map_err(|_| {
                    recovery_unavailable(
                        "recovery request authority installation",
                        "AuthorityRejected",
                    )
                })?;
            // A lost response can replay an activation that is already in this
            // verified bundle. No publication or second bootstrap build is needed.
            if source
                .manifest()
                .map_err(|error| source_unavailable("recovery manifest", error))?
                != *authority.manifest()
            {
                self.refresh_source_publication(request.unsigned.source.account_id)?;
                source = PairingBootstrapSource::prepare_recovery(
                    &request,
                    Arc::clone(&self.local_device),
                    self.app.store(),
                )
                .map_err(|error| {
                    source_unavailable("recovery post-activation source preparation", error)
                })?;
            }
        }
        let bootstrap = seal_pairing_recovery_bootstrap(
            &self.local_device,
            &verified,
            source.bundle(),
            &exporter,
            &mut OsEntropy,
        )
        .map_err(|error| {
            crate::pairing_approval::trace_pairing_activation("recovery bootstrap sealing", error);
            PairingRecoveryServiceError::Unavailable
        })?;
        source
            .ensure_current_governance(self.app.store())
            .map_err(|error| source_unavailable("recovery sealed source frontier", error))?;
        crate::pairing_approval::trace_pairing_activation("recovery source prepared", "Ready");

        Ok(PreparedRecovery { bootstrap, source })
    }
}

impl PairingRecoveryService for PairingRecoveryIngress {
    type Pending = PendingRecoveryIngress;

    async fn prepare(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PairingRecoveryRequest,
        exporter: PairingRecoveryExporterSecret,
    ) -> Result<PreparedPairingRecovery<Self::Pending>, PairingRecoveryServiceError> {
        let prepared = self.prepare_for_peer(peer.endpoint_id(), request, exporter)?;
        let bundle = prepared.source.bundle().clone();
        Ok(PreparedPairingRecovery::new(
            prepared.bootstrap,
            bundle,
            PendingRecoveryIngress {
                source: prepared.source,
            },
        ))
    }

    async fn governance_pages(
        &self,
        pending: &mut Self::Pending,
        request: AccountGovernanceRequest,
    ) -> Result<Vec<AccountGovernancePage>, PairingRecoveryServiceError> {
        pending
            .source
            .ensure_current_governance(self.app.store())
            .map_err(|error| source_unavailable("recovery governance pages frontier", error))?;
        pending
            .source
            .governance_pages(&request)
            .await
            .ok_or_else(|| {
                recovery_unavailable("recovery governance pages", "RequestOrClosureRejected")
            })
    }

    fn finalize(
        &self,
        pending: Self::Pending,
        installed: PairingRecoveryInstalled,
    ) -> Result<(), PairingRecoveryServiceError> {
        pending
            .source
            .ensure_current_governance(self.app.store())
            .map_err(|error| source_unavailable("recovery finalize frontier", error))?;
        let authority = crate::pairing_activation::accept_pairing_activation(
            self.app.store(),
            &installed.unsigned.activation,
        )
        .map_err(|_| {
            recovery_unavailable(
                "recovery finalize activation acceptance",
                "ActivationRejected",
            )
        })?;
        pending.source.admit_target_route(
            self.app.store(),
            &authority,
            crate::PairingClock::now(&crate::SystemPairingClock::new()).wall_ms(),
        );
        self.app
            .install_current_authority(&authority)
            .map_err(|_| {
                recovery_unavailable(
                    "recovery finalize authority installation",
                    "AuthorityRejected",
                )
            })?;
        if pending
            .source
            .manifest()
            .map_err(|error| source_unavailable("recovery final manifest", error))?
            != *authority.manifest()
        {
            self.refresh_source_publication(authority.manifest().id_body.account_id)?;
        }
        // SW-17: the new device acknowledged its installed recovery: it holds its credentials.
        let offer = &pending.source.transcript().offer;
        self.app.note_sibling_contact(
            authority.manifest().id_body.account_id,
            (
                self.local_device.device_id(),
                self.local_device.generation(),
            ),
            (offer.initiator_device_id, offer.proposed_device_generation),
        );
        crate::pairing_approval::trace_pairing_activation(
            "recovery finalize",
            "ActivationAccepted",
        );
        Ok(())
    }
}

impl fmt::Debug for PairingRecoveryIngress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingRecoveryIngress")
            .field("local_endpoint_id", &self.local_endpoint_id)
            .finish_non_exhaustive()
    }
}

struct PreparedRecovery {
    bootstrap: hub_core::pairing_recovery::PairingRecoveryBootstrap,
    source: PairingBootstrapSource,
}

pub struct PendingRecoveryIngress {
    source: PairingBootstrapSource,
}

impl fmt::Debug for PendingRecoveryIngress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PendingRecoveryIngress([REDACTED])")
    }
}

struct RecoveryAdmission {
    state: Mutex<RecoveryAdmissionState>,
    window: Duration,
    global_limit: usize,
    per_peer_limit: usize,
    subject_limit: usize,
}

struct RecoveryAdmissionState {
    started_at: Instant,
    global_attempts: usize,
    subjects: BTreeMap<IrohEndpointId, usize>,
}

impl RecoveryAdmission {
    fn new(
        window: Duration,
        global_limit: usize,
        per_peer_limit: usize,
        subject_limit: usize,
    ) -> Self {
        Self {
            state: Mutex::new(RecoveryAdmissionState {
                started_at: Instant::now(),
                global_attempts: 0,
                subjects: BTreeMap::new(),
            }),
            window,
            global_limit,
            per_peer_limit,
            subject_limit,
        }
    }

    fn charge(&self, endpoint_id: IrohEndpointId) -> bool {
        self.charge_at(endpoint_id, Instant::now())
    }

    fn charge_at(&self, endpoint_id: IrohEndpointId, now: Instant) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if now.saturating_duration_since(state.started_at) >= self.window {
            state.started_at = now;
            state.global_attempts = 0;
            state.subjects.clear();
        }
        if state.global_attempts >= self.global_limit {
            return false;
        }
        let Some(attempts) = state.subjects.get_mut(&endpoint_id) else {
            if state.subjects.len() >= self.subject_limit {
                return false;
            }
            state.subjects.insert(endpoint_id, 1);
            state.global_attempts += 1;
            return true;
        };
        if *attempts >= self.per_peer_limit {
            return false;
        }
        *attempts += 1;
        state.global_attempts += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_core::{
        account_governance::AccountGovernanceRequestUnsigned,
        governance::{DeviceAuthorizedPayload, GovernanceRefs},
        ids::IrohEndpointId,
        pairing_recovery::PairingRecoveryDeviceSelector,
        wire::{AccountGovernanceRequestNonce, WireVersion},
    };
    use hub_crypto::{
        DeviceKeyBundle, PairingRecoveryExporterSecret, create_pairing_recovery_request,
        prepare_pairing_recovery_request, verify_account_governance_page_signature,
    };
    use hub_net::{PairingGovernanceProvider, PairingRecoveryServiceError};

    use super::{PairingRecoveryIngress, RecoveryAdmission};
    use crate::{
        HubApp,
        pairing_authorization::{
            authorize_prepared_pairing_device, prepare_pairing_authorization,
            tests::{Fixture, PatternEntropy, unlock_root_session},
        },
    };

    fn authorized_ingress() -> (Fixture, tempfile::TempDir, PairingRecoveryIngress) {
        let fixture = Fixture::new();
        let (directory, store) = fixture.store();
        let ceremony = prepare_pairing_authorization(
            fixture.verified(),
            &store,
            &crate::pairing_comparison::unchecked_authority(),
        )
        .unwrap();
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
        let endpoint = source_endpoint();
        let local_device = Arc::clone(fixture.current_source());
        let app = Arc::new(HubApp::from_shared_store(Arc::new(store)));
        (
            fixture,
            directory,
            PairingRecoveryIngress::synthetic_source_binding(app, local_device, endpoint),
        )
    }

    fn source_endpoint() -> IrohEndpointId {
        IrohEndpointId::from_bytes([21; 32])
    }

    fn request(
        fixture: &Fixture,
        source: PairingRecoveryDeviceSelector,
        source_endpoint_id: IrohEndpointId,
    ) -> hub_core::pairing_recovery::PairingRecoveryRequest {
        let prepared = prepare_pairing_recovery_request(
            fixture.new_device(),
            fixture.transcript(),
            fixture.verified().proposal(),
            source,
            source_endpoint_id,
            &mut PatternEntropy(120),
        )
        .unwrap();
        create_pairing_recovery_request(
            fixture.new_device(),
            prepared,
            &PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
        )
        .unwrap()
    }

    fn source_selector(fixture: &Fixture) -> PairingRecoveryDeviceSelector {
        PairingRecoveryDeviceSelector {
            account_id: fixture.root().account_id(),
            device_id: fixture.current_source().device_id(),
            device_generation: fixture.current_source().generation(),
        }
    }

    fn governance_request(
        source: &crate::pairing_bootstrap_source::PairingBootstrapSource,
        fixture: &Fixture,
        endpoint: IrohEndpointId,
    ) -> hub_core::account_governance::AccountGovernanceRequest {
        let manifest = source.bundle().manifest.decode().unwrap();
        fixture
            .new_device()
            .sign_account_governance_request(AccountGovernanceRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: manifest.id_body.account_id,
                target_manifest_id: manifest.manifest_id,
                target_heads: source.bundle().catch_up.governance_heads.clone(),
                bootstrap_hash: source.bootstrap_hash(),
                requester_device_id: fixture.new_device().device_id(),
                requester_device_generation: fixture.new_device().generation(),
                requester_manifest_id: manifest.manifest_id,
                initiator_endpoint_id: fixture.transcript().offer.initiator_endpoint_id,
                responder_endpoint_id: endpoint,
                request_nonce: AccountGovernanceRequestNonce::from_bytes([91; 32]),
                // The source serves exactly the page size its bootstrap bundle planned.
                limit: source.bundle().catch_up.governance_page_records,
            })
            .unwrap()
    }

    #[tokio::test]
    async fn alternate_source_prepares_and_serves_governance_pages() {
        let (fixture, _directory, ingress) = authorized_ingress();
        let endpoint = source_endpoint();
        let source = ingress
            .prepare_for_peer(
                fixture.transcript().offer.initiator_endpoint_id,
                request(&fixture, source_selector(&fixture), endpoint),
                PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
            )
            .unwrap()
            .source;
        let pages = source
            .governance_pages(&governance_request(&source, &fixture, endpoint))
            .await
            .unwrap();
        assert!(!pages.is_empty());
        for page in pages {
            verify_account_governance_page_signature(
                fixture.current_source().signing_key().public_key(),
                &page,
            )
            .unwrap();
        }
    }

    #[test]
    fn missing_and_nonmatching_authorization_fail_generic() {
        let fixture = Fixture::new();
        let (_directory, store) = fixture.store();
        let ingress = PairingRecoveryIngress::synthetic_source_binding(
            Arc::new(HubApp::from_shared_store(Arc::new(store))),
            Arc::clone(fixture.current_source()),
            source_endpoint(),
        );
        let missing = ingress.prepare_for_peer(
            fixture.transcript().offer.initiator_endpoint_id,
            request(&fixture, source_selector(&fixture), source_endpoint()),
            PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
        );
        assert!(matches!(
            missing,
            Err(PairingRecoveryServiceError::Unavailable)
        ));
        let (fixture, _directory, ingress) = authorized_ingress();
        let conflicting_key = DeviceKeyBundle::generate(1, &mut PatternEntropy(130)).unwrap();
        let conflict = fixture
            .root()
            .authorize_device_payload(
                DeviceAuthorizedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    device_id: fixture.new_device().device_id(),
                    device_generation: fixture.new_device().generation(),
                    signing_public_key: fixture.new_device().signing_key().public_key(),
                    encryption_public_key: conflicting_key.encryption_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([131; 32]),
                },
                GovernanceRefs::new(vec![fixture.current_head()]).unwrap(),
                2,
            )
            .unwrap();
        let frontier = ingress
            .app
            .store()
            .governance()
            .frontier(fixture.root().account_id())
            .unwrap();
        ingress
            .app
            .store()
            .governance()
            .append(&conflict, &frontier)
            .unwrap();
        let result = ingress.prepare_for_peer(
            fixture.transcript().offer.initiator_endpoint_id,
            request(&fixture, source_selector(&fixture), source_endpoint()),
            PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
        );
        assert!(matches!(
            result,
            Err(PairingRecoveryServiceError::Unavailable)
        ));
    }

    #[test]
    fn wrong_source_key_and_endpoint_fail_generic() {
        let (fixture, _directory, ingress) = authorized_ingress();
        let endpoint = source_endpoint();
        let source = source_selector(&fixture);
        let wrong_endpoint = ingress.prepare_for_peer(
            IrohEndpointId::from_bytes([99; 32]),
            request(&fixture, source, endpoint),
            PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
        );
        assert!(matches!(
            wrong_endpoint,
            Err(PairingRecoveryServiceError::Unavailable)
        ));

        let wrong_source_endpoint = ingress.prepare_for_peer(
            fixture.transcript().offer.initiator_endpoint_id,
            request(&fixture, source, IrohEndpointId::from_bytes([98; 32])),
            PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
        );
        assert!(matches!(
            wrong_source_endpoint,
            Err(PairingRecoveryServiceError::Unavailable)
        ));

        let foreign = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(140)).unwrap());
        let foreign_ingress = PairingRecoveryIngress::synthetic_source_binding(
            Arc::clone(&ingress.app),
            foreign,
            endpoint,
        );
        let wrong_key = foreign_ingress.prepare_for_peer(
            fixture.transcript().offer.initiator_endpoint_id,
            request(&fixture, source, endpoint),
            PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
        );
        assert!(matches!(
            wrong_key,
            Err(PairingRecoveryServiceError::Unavailable)
        ));
    }

    #[test]
    fn invalid_requests_do_not_consume_recovery_admission() {
        let (fixture, _directory, ingress) = authorized_ingress();
        let valid = request(&fixture, source_selector(&fixture), source_endpoint());
        let peer = fixture.transcript().offer.initiator_endpoint_id;
        for byte in 1..=80 {
            if IrohEndpointId::from_bytes([byte; 32]) == peer {
                continue;
            }
            assert!(
                ingress
                    .prepare_for_peer(
                        IrohEndpointId::from_bytes([byte; 32]),
                        valid.clone(),
                        PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
                    )
                    .is_err()
            );
            assert!(
                ingress
                    .prepare_for_peer(
                        peer,
                        valid.clone(),
                        PairingRecoveryExporterSecret::try_from_bytes([122; 32]).unwrap(),
                    )
                    .is_err()
            );
        }
        let state = ingress.admission.state.lock().unwrap();
        assert_eq!(state.global_attempts, 0);
        assert!(state.subjects.is_empty());
        drop(state);
        assert!(
            ingress
                .prepare_for_peer(
                    peer,
                    valid,
                    PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
                )
                .is_ok()
        );
        assert_eq!(ingress.admission.state.lock().unwrap().global_attempts, 1);
    }

    /// M-B: a request that verifies but names no authorization still makes this device load
    /// and validate the account's complete governance. That work is bounded by the admission
    /// budget, so the budget is charged before the lookup, not after it.
    #[test]
    fn a_request_naming_no_authorization_spends_recovery_admission() {
        let fixture = Fixture::new();
        let (_directory, store) = fixture.store();
        let ingress = PairingRecoveryIngress::synthetic_source_binding(
            Arc::new(HubApp::from_shared_store(Arc::new(store))),
            Arc::clone(fixture.current_source()),
            source_endpoint(),
        );
        let peer = fixture.transcript().offer.initiator_endpoint_id;
        let request = request(&fixture, source_selector(&fixture), source_endpoint());
        for _ in 0..2 {
            assert!(
                ingress
                    .prepare_for_peer(
                        peer,
                        request.clone(),
                        PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
                    )
                    .is_err(),
                "the lookup finds no matching authorization"
            );
        }
        let state = ingress.admission.state.lock().unwrap();
        assert_eq!(
            state.global_attempts, 2,
            "a stranger's invalid records spend the admission budget"
        );
        assert_eq!(state.subjects.get(&peer), Some(&2));
        drop(state);
        assert!(
            ingress
                .prepare_for_peer(
                    peer,
                    request,
                    PairingRecoveryExporterSecret::try_from_bytes([121; 32]).unwrap(),
                )
                .is_err()
        );
        assert_eq!(
            ingress.admission.state.lock().unwrap().global_attempts,
            2,
            "the peer's spent budget refuses further work"
        );
    }

    #[test]
    fn admission_enforces_peer_global_rollover_and_subject_bounds() {
        let limiter = RecoveryAdmission::new(std::time::Duration::from_secs(10), 10, 2, 2);
        let now = std::time::Instant::now();
        let first = IrohEndpointId::from_bytes([1; 32]);
        let second = IrohEndpointId::from_bytes([2; 32]);
        let third = IrohEndpointId::from_bytes([3; 32]);

        assert!(limiter.charge_at(first, now));
        assert!(limiter.charge_at(first, now));
        assert!(!limiter.charge_at(first, now));
        assert!(limiter.charge_at(second, now));
        assert!(!limiter.charge_at(third, now));

        let rollover = now + std::time::Duration::from_secs(10);
        assert!(limiter.charge_at(third, rollover));
        assert!(limiter.charge_at(IrohEndpointId::from_bytes([4; 32]), rollover));

        let global = RecoveryAdmission::new(std::time::Duration::from_secs(10), 3, 3, 3);
        assert!(global.charge_at(first, now));
        assert!(global.charge_at(second, now));
        assert!(global.charge_at(third, now));
        assert!(!global.charge_at(IrohEndpointId::from_bytes([5; 32]), now));
    }
}
