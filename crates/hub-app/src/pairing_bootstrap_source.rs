use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES, MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES,
        MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES, account_governance_closure_byte_count,
        assemble_account_governance_pages, checked_account_governance_page_transfer_bytes,
        derive_account_governance_closure_id,
    },
    codec::{decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    limits::{PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS, PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS},
    pairing::{PairingPreAuthorizationTranscript, derive_pairing_transcript_digest},
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapBundleExt, PairingBootstrapCatchUpPlan,
        PairingBootstrapDocumentHint, PairingBootstrapDocuments, PairingBootstrapHash,
        derive_pairing_bootstrap_hash,
    },
    pairing_recovery::{PairingRecoveryDeviceSelector, PairingRecoveryRequest},
    wire::WireVersion,
};
use hub_crypto::{
    CryptoError, DeviceEncryptionKey, DeviceKeyBundle, verify_account_governance_page_signature,
    verify_account_governance_request_signature, verify_device_route_signature,
    verify_pairing_authorization_proposal,
};
use hub_net::PairingGovernanceProvider;
use hub_store::{
    DocumentStoreError, GovernanceStoreError, HubCardStoreError, ManifestStoreError, Store,
};
use hub_viewbase::{CompleteGovernanceError, ManifestError};

use crate::pairing_authorization::{
    GovernanceSnapshot, PairingRootAuthorizationError, QuarantinedDeviceAuthorization,
    load_current_governance, selected_active_device_authorization,
    selected_authorization_for_proposal,
};

pub(crate) struct PairingBootstrapSource {
    transcript: PairingPreAuthorizationTranscript,
    bundle: PairingBootstrapBundle,
    bootstrap_hash: PairingBootstrapHash,
    governance: GovernanceSnapshot,
    source: Arc<DeviceKeyBundle>,
    target_route: Option<hub_core::manifest::DeviceRouteEnvelope>,
}

impl PairingBootstrapSource {
    pub(crate) fn prepare(
        authorization: &QuarantinedDeviceAuthorization,
        transcript: PairingPreAuthorizationTranscript,
        approver: Arc<DeviceKeyBundle>,
        store: &Store,
    ) -> Result<Self, PairingBootstrapSourceError> {
        let transcript_digest = derive_pairing_transcript_digest(&transcript)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
        if authorization.session_id() != transcript.offer.session_id
            || authorization.transcript_digest() != transcript_digest
        {
            return Err(PairingBootstrapSourceError::AuthorizationMismatch);
        }

        let account_id = authorization.manifest().id_body.account_id;
        let governance = authorization.governance().clone();
        if store.governance().persisted_frontier_token(account_id)? != governance.frontier() {
            return Err(PairingBootstrapSourceError::GovernanceFrontierMismatch);
        }
        if governance.frontier() != authorization.manifest().id_body.governance_heads.as_slice() {
            return Err(PairingBootstrapSourceError::GovernanceFrontierMismatch);
        }

        let complete = governance.complete();
        let operation_id = authorization.operation().unsigned.governance_op_id;
        if !governance.operations().iter().any(|operation| {
            operation.unsigned.governance_op_id == operation_id
                && operation == authorization.operation()
        }) || !complete
            .reduction()
            .accepted
            .iter()
            .any(|node| node.governance_op_id == operation_id)
        {
            return Err(PairingBootstrapSourceError::AuthorizationMismatch);
        }
        let derived_manifest = complete.authority_snapshot()?.manifest().clone();
        if &derived_manifest != authorization.manifest() {
            return Err(PairingBootstrapSourceError::ManifestMismatch);
        }
        if store
            .manifests()
            .get_trusted(account_id, derived_manifest.manifest_id)?
            .as_ref()
            != Some(&derived_manifest)
        {
            return Err(PairingBootstrapSourceError::TrustedManifestMismatch);
        }
        let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
            authorization
                .operation()
                .unsigned
                .id_body
                .action_payload
                .as_slice(),
        )
        .map_err(|_| PairingBootstrapSourceError::AuthorizationMismatch)?;
        if selected_active_device_authorization(
            complete.reduction(),
            &payload,
            governance.operations(),
        )?
        .as_ref()
            != Some(authorization.operation())
        {
            return Err(PairingBootstrapSourceError::AuthorizationMismatch);
        }
        validate_approver(&transcript, &derived_manifest, &approver)?;
        validate_active_source(
            &derived_manifest,
            &approver,
            PairingRecoveryDeviceSelector {
                account_id,
                device_id: transcript.challenge.approver_device_id,
                device_generation: transcript.challenge.approver_device_generation,
            },
            transcript.challenge.approver_endpoint_id,
        )
        .map_err(PairingBootstrapSourceError::for_qr_approver)?;
        let bundle = build_bundle(
            authorization.session_id(),
            authorization.transcript_digest(),
            authorization.operation().clone(),
            derived_manifest,
            transcript.challenge.approver_device_id,
            transcript.challenge.approver_device_generation,
            transcript.challenge.approver_endpoint_id,
            transcript.challenge.approver_route.clone(),
            store,
        )?;
        bundle
            .validate_for_transcript(&transcript)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
        let bootstrap_hash = derive_pairing_bootstrap_hash(&bundle)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;

        let source = Self {
            target_route: authorization.initial_route().cloned(),
            transcript,
            bundle,
            bootstrap_hash,
            governance,
            source: approver,
        };
        source.ensure_current_governance(store)?;
        Ok(source)
    }

    pub(crate) fn prepare_recovery(
        request: &PairingRecoveryRequest,
        source: Arc<DeviceKeyBundle>,
        store: &Store,
    ) -> Result<Self, PairingBootstrapSourceError> {
        request
            .validate_shape()
            .map_err(|_| PairingBootstrapSourceError::InvalidRecoveryRequest)?;
        let transcript = request.unsigned.transcript.clone();
        let proposal = &request.unsigned.authorization_proposal;
        verify_pairing_authorization_proposal(proposal, &transcript)
            .map_err(|_| PairingBootstrapSourceError::InvalidRecoveryRequest)?;
        let account_id = proposal.requested_account_id;
        let governance = load_current_governance(store, account_id)?;
        let complete = governance.complete();
        // Only an authenticated proposal whose exact keys, endpoint and
        // generation appear in signed, revoked governance gets this notice.
        // Missing and conflicting authorizations remain indistinguishable.
        let removed = complete
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == proposal.initiator_device_id)
            .and_then(|device| {
                device.generations.iter().find(|generation| {
                    generation.device_generation == proposal.proposed_device_generation
                })
            })
            .is_some_and(|generation| {
                !generation.freezes.is_empty()
                    && !generation.conflicting_authorizations
                    && generation.authorization.as_ref().is_some_and(|entry| {
                        entry.signing_public_key == proposal.signing_public_key
                            && entry.encryption_public_key == proposal.encryption_public_key
                            && entry.iroh_endpoint_id
                                == proposal.stable_device_proof.unsigned.iroh_endpoint_id
                    })
            });
        if removed {
            validate_active_source(
                complete.authority_snapshot()?.manifest(),
                &source,
                request.unsigned.source,
                request.unsigned.source_endpoint_id,
            )?;
            return Err(PairingBootstrapSourceError::Withdrawn);
        }
        let authorization = selected_authorization_for_proposal(
            complete.reduction(),
            proposal,
            governance.operations(),
        )?
        .ok_or(PairingBootstrapSourceError::AuthorizationMismatch)?;
        let derived_manifest = complete.authority_snapshot()?.manifest().clone();
        if store
            .manifests()
            .get_trusted(account_id, derived_manifest.manifest_id)?
            .as_ref()
            != Some(&derived_manifest)
        {
            return Err(PairingBootstrapSourceError::TrustedManifestMismatch);
        }
        validate_active_source(
            &derived_manifest,
            &source,
            request.unsigned.source,
            request.unsigned.source_endpoint_id,
        )?;
        let bundle = build_bundle(
            proposal.session_id,
            proposal.transcript_digest,
            authorization,
            derived_manifest,
            request.unsigned.source.device_id,
            request.unsigned.source.device_generation,
            request.unsigned.source_endpoint_id,
            None,
            store,
        )?;
        bundle
            .validate_for_recovery(
                &transcript,
                proposal,
                request.unsigned.source,
                request.unsigned.source_endpoint_id,
            )
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
        let bootstrap_hash = derive_pairing_bootstrap_hash(&bundle)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
        let prepared = Self {
            target_route: proposal.initial_route.clone(),
            transcript,
            bundle,
            bootstrap_hash,
            governance,
            source,
        };
        prepared.ensure_current_governance(store)?;
        Ok(prepared)
    }

    #[must_use]
    pub(crate) fn bundle(&self) -> &PairingBootstrapBundle {
        &self.bundle
    }

    /// Strict current interpretation of the frozen manifest child; no fallback reader.
    pub(crate) fn manifest(
        &self,
    ) -> Result<hub_core::manifest::DeviceManifest, PairingBootstrapSourceError> {
        self.bundle
            .manifest
            .decode()
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)
    }

    pub(crate) fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    pub(crate) fn approver_encryption_key(&self) -> &DeviceEncryptionKey {
        self.source.encryption_key()
    }

    pub(crate) fn admit_target_route(
        &self,
        store: &Store,
        authority: &crate::CurrentManifestAuthority,
        now_ms: u64,
    ) {
        let Some(route) = &self.target_route else {
            return;
        };
        let Ok(snapshot) = authority.governance().authority_snapshot() else {
            return;
        };
        let _ = store.device_routes().admit(&snapshot, route, now_ms);
    }

    /// Whether this source's bundle may still be delivered. Governance can move on after the
    /// source froze -- another pairing, an activation, a removal elsewhere -- and the frozen
    /// closure still answers the joiner's exact request. Delivery stays valid while current
    /// governance still selects this exact authorization for the target, pending or activated
    /// by it, and still holds this source device active; anything else is `GovernanceChanged`.
    pub(crate) fn ensure_current_governance(
        &self,
        store: &Store,
    ) -> Result<(), PairingBootstrapSourceError> {
        let account_id = self.manifest()?.id_body.account_id;
        if store.governance().persisted_frontier_token(account_id)? == self.governance.frontier() {
            return Ok(());
        }
        let current = load_current_governance(store, account_id)
            .map_err(|_| PairingBootstrapSourceError::GovernanceChanged)?;
        let target = self
            .target_generation(&current)
            .ok_or(PairingBootstrapSourceError::GovernanceChanged)?;
        if !(target.pending || target.active) {
            return Err(PairingBootstrapSourceError::GovernanceChanged);
        }
        let manifest = current
            .complete()
            .authority_snapshot()
            .map_err(|_| PairingBootstrapSourceError::GovernanceChanged)?
            .manifest()
            .clone();
        validate_active_source(
            &manifest,
            &self.source,
            PairingRecoveryDeviceSelector {
                account_id,
                device_id: self.bundle.source_device_id,
                device_generation: self.bundle.source_device_generation,
            },
            self.bundle.source_endpoint_id,
        )
        .map_err(|_| PairingBootstrapSourceError::GovernanceChanged)
    }

    /// Whether the target already activated itself under this exact authorization: it holds
    /// its credentials, so there is nothing left to deliver.
    pub(crate) fn target_activated(
        &self,
        store: &Store,
    ) -> Result<bool, PairingBootstrapSourceError> {
        let account_id = self.manifest()?.id_body.account_id;
        let current = load_current_governance(store, account_id)?;
        Ok(self
            .target_generation(&current)
            .is_some_and(|generation| generation.active && generation.activation_id.is_some()))
    }

    /// The target's newest generation in `current`, while it is this exact unfrozen,
    /// unconflicted authorization.
    fn target_generation<'current>(
        &self,
        current: &'current GovernanceSnapshot,
    ) -> Option<&'current hub_viewbase::DeviceGenerationState> {
        let offer = &self.transcript.offer;
        current
            .complete()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == offer.initiator_device_id)
            .and_then(|device| device.generations.last())
            .filter(|generation| {
                generation.device_generation == offer.proposed_device_generation
                    && generation.selected_authorization_id
                        == Some(self.bundle.authorization_operation_id)
                    && generation.freezes.is_empty()
                    && !generation.conflicting_authorizations
            })
    }

    #[must_use]
    #[cfg(test)]
    pub(crate) const fn bootstrap_hash(&self) -> PairingBootstrapHash {
        self.bootstrap_hash
    }

    fn build_governance_pages(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Option<Vec<AccountGovernancePage>> {
        if self.validate_request(request).is_none() {
            crate::pairing_approval::trace_pairing_activation(
                "governance request",
                "binding or requester signature rejected",
            );
            return None;
        }
        let envelopes = exact_ancestor_closure(
            self.governance.operations(),
            request.unsigned.target_heads.as_slice(),
        )?;
        // `prepare` root-validated this frozen closure. The request is pinned to
        // its exact manifest heads, so only its exact stored closure may be paged.
        if envelopes != self.governance.operations() {
            return None;
        }
        account_governance_closure_byte_count(request.unsigned.account_id, &envelopes).ok()?;

        let evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
            request.unsigned.account_id,
            &envelopes,
        )
        .ok()?;
        let closure = AccountGovernanceClosureBody::from_evidence(
            request.unsigned.account_id,
            request.unsigned.target_manifest_id,
            request.unsigned.target_heads.clone(),
            request.unsigned.bootstrap_hash,
            &evidence,
        )
        .ok()?;
        let pages = self.paginate(request, &closure, &envelopes)?;
        let assembled = assemble_account_governance_pages(request, &pages).ok()?;
        if assembled.envelopes.as_slice() != envelopes.as_slice() || assembled.closure != closure {
            return None;
        }
        Some(pages)
    }

    fn validate_request(&self, request: &AccountGovernanceRequest) -> Option<()> {
        request.validate_shape().ok()?;
        let manifest = self.manifest().ok()?;
        let unsigned = &request.unsigned;
        if unsigned.account_id != manifest.id_body.account_id
            || unsigned.target_manifest_id != manifest.manifest_id
            || unsigned.target_heads != self.bundle.catch_up.governance_heads
            || unsigned.bootstrap_hash != self.bootstrap_hash
            || unsigned.requester_device_id != self.transcript.offer.initiator_device_id
            || unsigned.requester_device_generation
                != self.transcript.offer.proposed_device_generation
            || unsigned.requester_manifest_id != manifest.manifest_id
            || unsigned.initiator_endpoint_id != self.transcript.offer.initiator_endpoint_id
            || unsigned.responder_endpoint_id != self.bundle.source_endpoint_id
            || unsigned.limit != self.bundle.catch_up.governance_page_records
        {
            return None;
        }
        let requester = self.bundle.authorized_target().ok()?;
        if requester.device_id != unsigned.requester_device_id
            || requester.device_generation != unsigned.requester_device_generation
            || requester.iroh_endpoint_id != unsigned.initiator_endpoint_id
        {
            return None;
        }
        verify_account_governance_request_signature(requester.signing_public_key, request).ok()?;
        Some(())
    }

    fn paginate(
        &self,
        request: &AccountGovernanceRequest,
        closure: &AccountGovernanceClosureBody,
        envelopes: &[GovernanceEnvelope],
    ) -> Option<Vec<AccountGovernancePage>> {
        let per_page =
            usize::from(request.unsigned.limit).min(MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES);
        let manifest = self.manifest().ok()?;
        let closure_id = derive_account_governance_closure_id(closure).ok()?;
        let mut pages = Vec::new();
        let mut offset = 0;
        let mut total_bytes = 0usize;

        while offset < envelopes.len() {
            if pages.len() == MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES {
                return None;
            }
            let mut end = (offset + per_page).min(envelopes.len());
            let page = loop {
                let complete = end == envelopes.len();
                let selected =
                    AccountGovernancePageEnvelopes::new(envelopes[offset..end].to_vec()).ok()?;
                let next_cursor = (!complete).then(|| {
                    selected
                        .as_slice()
                        .last()
                        .expect("non-empty governance page")
                        .unsigned
                        .governance_op_id
                });
                let candidate =
                    self.source
                        .sign_account_governance_page(AccountGovernancePageUnsigned {
                            ext: Default::default(),
                            version: WireVersion::new(),
                            request_id: request.request_id,
                            request_nonce: request.unsigned.request_nonce,
                            account_id: request.unsigned.account_id,
                            target_manifest_id: request.unsigned.target_manifest_id,
                            target_heads: request.unsigned.target_heads.clone(),
                            bootstrap_hash: request.unsigned.bootstrap_hash,
                            responder_device_id: self.source.device_id(),
                            responder_device_generation: self.source.generation(),
                            responder_manifest_id: manifest.manifest_id,
                            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                            responder_endpoint_id: request.unsigned.responder_endpoint_id,
                            closure: closure.clone(),
                            closure_id,
                            page_index: u32::try_from(pages.len()).ok()?,
                            envelopes: selected,
                            next_cursor,
                            complete,
                        });
                if let Ok(page) = candidate
                    && let Ok(encoded) = encode_canonical_body(&page)
                    && encoded.len() <= MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
                {
                    break page;
                }
                if end == offset + 1 {
                    return None;
                }
                end -= 1;
            };
            let encoded_len = encode_canonical_body(&page).ok()?.len();
            total_bytes = checked_account_governance_page_transfer_bytes(total_bytes, encoded_len)?;
            verify_account_governance_page_signature(self.source.signing_key().public_key(), &page)
                .ok()?;
            pages.push(page);
            offset = end;
        }
        Some(pages)
    }
}

// Keep the transcript, authorization and exact source route explicit in the bootstrap binding.
#[allow(clippy::too_many_arguments)]
fn build_bundle(
    session_id: hub_core::ids::PairingSessionId,
    transcript_digest: hub_core::wire::PairingTranscriptDigest,
    authorization_operation: GovernanceEnvelope,
    manifest: hub_core::manifest::DeviceManifest,
    source_device_id: hub_core::ids::DeviceId,
    source_device_generation: u32,
    source_endpoint_id: hub_core::ids::IrohEndpointId,
    source_route: Option<hub_core::manifest::DeviceRouteEnvelope>,
    store: &Store,
) -> Result<PairingBootstrapBundle, PairingBootstrapSourceError> {
    let account_id = manifest.id_body.account_id;
    let governance_heads = manifest.id_body.governance_heads.clone();
    let catalog =
        store
            .documents()
            .catalog_page(account_id, None, PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS)?;
    let hints = catalog
        .documents
        .into_iter()
        .map(|entry| {
            Ok(PairingBootstrapDocumentHint {
                document_id: entry.document_id,
                document: entry.descriptor,
                heads: SyncHeads::new(entry.heads)
                    .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?,
            })
        })
        .collect::<Result<Vec<_>, PairingBootstrapSourceError>>()?;
    let document_hints = PairingBootstrapDocuments::new(hints)
        .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
    let target = decode_canonical_body::<DeviceAuthorizedPayload>(
        authorization_operation
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
    let account_route = match store.mailbox().pairing_bootstrap_fragment(
        account_id,
        target.device_id,
        target.device_generation,
        authorization_operation.unsigned.governance_op_id,
    ) {
        Ok(fragment) => fragment,
        Err(_) => {
            tracing::warn!(
                "pairing mailbox fragment unavailable; device enrollment remains pending"
            );
            None
        }
    };

    Ok(PairingBootstrapBundle {
        // Rule G (AP-5): the joiner starts from this device's sticky anchor, so it applies the
        // account's current checkpoints rather than refusing them at generation one.
        ext: PairingBootstrapBundleExt {
            anchor_core_generation: Some(
                store
                    .account_views()
                    .anchor_generation(account_id)
                    .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?,
            ),
            ..Default::default()
        },
        version: WireVersion::new(),
        session_id,
        transcript_digest,
        authorization_operation_id: authorization_operation.unsigned.governance_op_id,
        authorization_operation,
        manifest: hub_core::codec::CanonicalBytes::from_value(&manifest)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?,
        source_device_id,
        source_device_generation,
        source_endpoint_id,
        source_route,
        account_route: account_route
            .map(|route| hub_core::codec::CanonicalBytes::from_value(&route))
            .transpose()
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?,
        catch_up: PairingBootstrapCatchUpPlan {
            governance_heads,
            governance_page_records: PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS as u16,
            document_catalog_page_records: PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS as u16,
            require_complete_governance: true,
            require_complete_document_catalog: true,
        },
        document_hints,
    })
}

fn validate_active_source(
    manifest: &hub_core::manifest::DeviceManifest,
    source: &DeviceKeyBundle,
    selector: PairingRecoveryDeviceSelector,
    endpoint_id: hub_core::ids::IrohEndpointId,
) -> Result<(), PairingBootstrapSourceError> {
    if selector.account_id != manifest.id_body.account_id
        || selector.device_id != source.device_id()
        || selector.device_generation != source.generation()
    {
        return Err(PairingBootstrapSourceError::SourceMismatch);
    }
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == selector.device_id
                && entry.device_generation == selector.device_generation
        })
        .ok_or(PairingBootstrapSourceError::SourceMismatch)?;
    if entry.signing_public_key != source.signing_key().public_key()
        || entry.encryption_public_key != source.encryption_key().public_key()
        || entry.iroh_endpoint_id != endpoint_id
    {
        return Err(PairingBootstrapSourceError::SourceMismatch);
    }
    Ok(())
}

impl PairingGovernanceProvider for PairingBootstrapSource {
    async fn governance_pages(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Option<Vec<AccountGovernancePage>> {
        self.build_governance_pages(request)
    }
}

impl fmt::Debug for PairingBootstrapSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingBootstrapSource")
            .field("session_id", &self.bundle.session_id)
            .field(
                "manifest_id",
                &self.manifest().ok().map(|manifest| manifest.manifest_id),
            )
            .field("source_device_id", &self.source.device_id())
            .field("governance_operations", &self.governance.operations().len())
            .field("document_hints", &self.bundle.document_hints.len())
            .finish()
    }
}

fn validate_approver(
    transcript: &PairingPreAuthorizationTranscript,
    manifest: &hub_core::manifest::DeviceManifest,
    approver: &DeviceKeyBundle,
) -> Result<(), PairingBootstrapSourceError> {
    let challenge = &transcript.challenge;
    if challenge.approver_device_id != approver.device_id()
        || challenge.approver_device_generation != approver.generation()
        || challenge.approver_encryption_public_key != approver.encryption_key().public_key()
    {
        return Err(PairingBootstrapSourceError::ApproverMismatch);
    }
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == approver.device_id()
                && entry.device_generation == approver.generation()
        })
        .ok_or(PairingBootstrapSourceError::ApproverMismatch)?;
    if entry.signing_public_key != approver.signing_key().public_key()
        || entry.encryption_public_key != approver.encryption_key().public_key()
        || entry.iroh_endpoint_id != challenge.approver_endpoint_id
    {
        return Err(PairingBootstrapSourceError::ApproverMismatch);
    }
    transcript
        .challenge
        .validate_approver_route_shape()
        .map_err(|_| PairingBootstrapSourceError::ApproverMismatch)?;
    if let Some(route) = &transcript.challenge.approver_route {
        verify_device_route_signature(entry.signing_public_key, route)
            .map_err(|_| PairingBootstrapSourceError::ApproverMismatch)?;
    }
    Ok(())
}

fn exact_ancestor_closure(
    governance: &[GovernanceEnvelope],
    target_heads: &[hub_core::ids::GovernanceOpId],
) -> Option<Vec<GovernanceEnvelope>> {
    let mut by_id = BTreeMap::new();
    for operation in governance {
        if by_id
            .insert(operation.unsigned.governance_op_id, operation)
            .is_some()
        {
            return None;
        }
    }
    let mut pending = target_heads.to_vec();
    let mut selected = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !selected.insert(operation_id) {
            continue;
        }
        let operation = by_id.get(&operation_id)?;
        pending.extend(
            operation
                .closure_parents(|parent| by_id.contains_key(parent))
                .iter()
                .copied(),
        );
    }
    selected
        .into_iter()
        .map(|operation_id| {
            by_id
                .get(&operation_id)
                .map(|operation| (*operation).clone())
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum PairingBootstrapSourceError {
    #[error("pairing approval withdrawn")]
    Withdrawn,
    #[error("pairing authorization does not match the transcript or durable governance")]
    AuthorizationMismatch,
    #[error("pairing authorization manifest does not match complete governance")]
    ManifestMismatch,
    #[error("durable trusted manifest does not exactly match pairing authorization")]
    TrustedManifestMismatch,
    #[error("durable governance frontier does not match the authorization manifest")]
    GovernanceFrontierMismatch,
    #[error("durable governance changed while bootstrap source was prepared")]
    GovernanceChanged,
    #[error("approver device does not match transcript and current manifest")]
    ApproverMismatch,
    #[error("recovery request is invalid")]
    InvalidRecoveryRequest,
    #[error("recovery source is not an active current manifest device")]
    SourceMismatch,
    #[error("pairing bootstrap bundle is invalid")]
    InvalidBootstrap,
    #[error(transparent)]
    Authorization(#[from] PairingRootAuthorizationError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    ManifestStore(#[from] ManifestStoreError),
    #[error(transparent)]
    Document(#[from] DocumentStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] GovernanceStoreError),
    #[error(transparent)]
    HubCardStore(#[from] HubCardStoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

impl PairingBootstrapSourceError {
    fn for_qr_approver(self) -> Self {
        match self {
            Self::SourceMismatch => Self::ApproverMismatch,
            error => error,
        }
    }
}

#[cfg(test)]
mod tests;
