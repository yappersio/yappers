use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES, MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES,
        MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES, assemble_account_governance_pages,
        derive_account_governance_closure_id,
    },
    codec::{decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    governance::{DeviceAuthorizedPayload, RootGovernanceEnvelope},
    limits::{PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS, PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS},
    pairing::{PairingPreAuthorizationTranscript, derive_pairing_transcript_digest},
    pairing_bootstrap::{
        PairingBootstrapAccountRoute, PairingBootstrapBundle, PairingBootstrapCatchUpPlan,
        PairingBootstrapDocumentHint, PairingBootstrapDocuments, PairingBootstrapHash,
        derive_pairing_bootstrap_hash,
    },
    pairing_recovery::{PairingRecoveryDeviceSelector, PairingRecoveryRequest},
    wire::WireVersion,
};
use hub_crypto::{
    CryptoError, DeviceEncryptionKey, DeviceKeyBundle, verify_account_governance_page_signature,
    verify_account_governance_request_signature, verify_pairing_authorization_proposal,
    verify_transport_binding,
};
use hub_net::PairingGovernanceProvider;
use hub_store::{
    DocumentStoreError, GovernanceStoreError, HubCardStoreError, ManifestStoreError, Store,
    TransportBindingSelector, TransportBindingStoreError,
};
use hub_viewbase::{CompleteGovernanceError, ManifestError, validate_complete_governance};

use crate::pairing_authorization::{
    GovernanceSnapshot, PairingRootAuthorizationError, QuarantinedDeviceAuthorization,
    load_current_governance, selected_active_device_authorization,
    selected_authorization_for_proposal,
};

const MAX_BOOTSTRAP_GOVERNANCE_PAGES: usize = 256;

pub(crate) struct PairingBootstrapSource {
    transcript: PairingPreAuthorizationTranscript,
    bundle: PairingBootstrapBundle,
    bootstrap_hash: PairingBootstrapHash,
    governance: GovernanceSnapshot,
    source: Arc<DeviceKeyBundle>,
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
        let governance = load_current_governance(store, account_id)?;
        if governance.frontier() != authorization.manifest().id_body.governance_heads.as_slice() {
            return Err(PairingBootstrapSourceError::GovernanceFrontierMismatch);
        }

        let complete = validate_complete_governance(account_id, governance.operations())?;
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
        let source_transport_binding = load_active_source_binding(
            &derived_manifest,
            &approver,
            PairingRecoveryDeviceSelector {
                account_id,
                device_id: transcript.challenge.approver_device_id,
                device_generation: transcript.challenge.approver_device_generation,
            },
            transcript.challenge.approver_endpoint_id,
            store,
        )
        .map_err(PairingBootstrapSourceError::for_qr_approver)?;
        let bundle = build_bundle(
            authorization.session_id(),
            authorization.transcript_digest(),
            authorization.operation().clone(),
            derived_manifest,
            source_transport_binding,
            store,
        )?;
        bundle
            .validate_for_transcript(&transcript)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;
        let bootstrap_hash = derive_pairing_bootstrap_hash(&bundle)
            .map_err(|_| PairingBootstrapSourceError::InvalidBootstrap)?;

        let source = Self {
            transcript,
            bundle,
            bootstrap_hash,
            governance,
            source: approver,
        };
        source.ensure_current_governance(store)?;
        Ok(source)
    }

    #[allow(dead_code)]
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
        let complete = validate_complete_governance(account_id, governance.operations())?;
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
        let source_transport_binding = load_active_source_binding(
            &derived_manifest,
            &source,
            request.unsigned.source,
            request.unsigned.source_endpoint_id,
            store,
        )?;
        let bundle = build_bundle(
            proposal.session_id,
            proposal.transcript_digest,
            authorization,
            derived_manifest,
            source_transport_binding,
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

    pub(crate) fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    pub(crate) fn approver_encryption_key(&self) -> &DeviceEncryptionKey {
        self.source.encryption_key()
    }

    pub(crate) fn ensure_current_governance(
        &self,
        store: &Store,
    ) -> Result<(), PairingBootstrapSourceError> {
        let account_id = self.bundle.manifest.id_body.account_id;
        if store.governance().persisted_frontier_token(account_id)? != self.governance.frontier() {
            return Err(PairingBootstrapSourceError::GovernanceChanged);
        }
        Ok(())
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
        self.validate_request(request)?;
        let envelopes = exact_ancestor_closure(
            self.governance.operations(),
            request.unsigned.target_heads.as_slice(),
        )?;
        let complete =
            validate_complete_governance(request.unsigned.account_id, &envelopes).ok()?;
        if !complete.reduction().rejected.is_empty()
            || complete.reduction().accepted.len() != envelopes.len()
            || complete.authority_snapshot().ok()?.manifest() != &self.bundle.manifest
        {
            return None;
        }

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
        if assembled.envelopes != envelopes || assembled.closure != closure {
            return None;
        }
        let assembled_complete =
            validate_complete_governance(request.unsigned.account_id, &assembled.envelopes).ok()?;
        if assembled_complete.authority_snapshot().ok()?.manifest() != &self.bundle.manifest {
            return None;
        }
        Some(pages)
    }

    fn validate_request(&self, request: &AccountGovernanceRequest) -> Option<()> {
        request.validate_shape().ok()?;
        let unsigned = &request.unsigned;
        if unsigned.account_id != self.bundle.manifest.id_body.account_id
            || unsigned.target_manifest_id != self.bundle.manifest.manifest_id
            || unsigned.target_heads != self.bundle.catch_up.governance_heads
            || unsigned.bootstrap_hash != self.bootstrap_hash
            || unsigned.requester_device_id != self.transcript.offer.initiator_device_id
            || unsigned.requester_device_generation
                != self.transcript.offer.proposed_device_generation
            || unsigned.requester_manifest_id != self.bundle.manifest.manifest_id
            || unsigned.initiator_endpoint_id != self.transcript.offer.initiator_endpoint_id
            || unsigned.responder_endpoint_id
                != self
                    .bundle
                    .source_transport_binding
                    .unsigned
                    .iroh_endpoint_id
            || usize::from(unsigned.limit)
                > usize::from(self.bundle.catch_up.governance_page_records)
        {
            return None;
        }
        let requester = self
            .bundle
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == unsigned.requester_device_id
                    && entry.device_generation == unsigned.requester_device_generation
                    && entry.transport_binding.unsigned.iroh_endpoint_id
                        == unsigned.initiator_endpoint_id
            })?;
        verify_account_governance_request_signature(requester.signing_public_key, request).ok()?;
        Some(())
    }

    fn paginate(
        &self,
        request: &AccountGovernanceRequest,
        closure: &AccountGovernanceClosureBody,
        envelopes: &[RootGovernanceEnvelope],
    ) -> Option<Vec<AccountGovernancePage>> {
        let per_page =
            usize::from(request.unsigned.limit).min(MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES);
        let closure_id = derive_account_governance_closure_id(closure).ok()?;
        let mut pages = Vec::new();
        let mut offset = 0;
        let mut total_bytes = 0usize;

        while offset < envelopes.len() {
            if pages.len() == MAX_BOOTSTRAP_GOVERNANCE_PAGES {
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
                            version: WireVersion::new(),
                            request_id: request.request_id,
                            request_nonce: request.unsigned.request_nonce,
                            account_id: request.unsigned.account_id,
                            target_manifest_id: request.unsigned.target_manifest_id,
                            target_heads: request.unsigned.target_heads.clone(),
                            bootstrap_hash: request.unsigned.bootstrap_hash,
                            responder_device_id: self.source.device_id(),
                            responder_device_generation: self.source.generation(),
                            responder_manifest_id: self.bundle.manifest.manifest_id,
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
            total_bytes = total_bytes.checked_add(encoded_len)?;
            if total_bytes > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES {
                return None;
            }
            verify_account_governance_page_signature(self.source.signing_key().public_key(), &page)
                .ok()?;
            pages.push(page);
            offset = end;
        }
        Some(pages)
    }
}

fn build_bundle(
    session_id: hub_core::ids::PairingSessionId,
    transcript_digest: hub_core::wire::PairingTranscriptDigest,
    authorization_operation: RootGovernanceEnvelope,
    manifest: hub_core::manifest::DeviceManifest,
    source_transport_binding: hub_core::manifest::TransportBinding,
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
    let local_route = store
        .hub_cards()
        .local_route_card(account_id)?
        .as_ref()
        .map(account_route);
    let current_route = store
        .hub_cards()
        .current(account_id)?
        .and_then(|snapshot| snapshot.cards().first().map(account_route));
    let account_route = select_account_route(local_route, current_route)?;

    Ok(PairingBootstrapBundle {
        version: WireVersion::new(),
        session_id,
        transcript_digest,
        authorization_operation_id: authorization_operation.unsigned.governance_op_id,
        authorization_operation,
        manifest,
        source_transport_binding,
        account_route,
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

fn load_active_source_binding(
    manifest: &hub_core::manifest::DeviceManifest,
    source: &DeviceKeyBundle,
    selector: PairingRecoveryDeviceSelector,
    endpoint_id: hub_core::ids::IrohEndpointId,
    store: &Store,
) -> Result<hub_core::manifest::TransportBinding, PairingBootstrapSourceError> {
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
        || entry.transport_binding.unsigned.iroh_endpoint_id != endpoint_id
    {
        return Err(PairingBootstrapSourceError::SourceMismatch);
    }
    let binding = store
        .transport_bindings()
        .get(TransportBindingSelector {
            account_id: selector.account_id,
            device_id: selector.device_id,
            device_generation: selector.device_generation,
        })?
        .ok_or(PairingBootstrapSourceError::SourceRouteMissing)?;
    if binding.unsigned.account_id != selector.account_id
        || binding.unsigned.device_id != selector.device_id
        || binding.unsigned.device_generation != selector.device_generation
        || binding.unsigned.iroh_endpoint_id != endpoint_id
    {
        return Err(PairingBootstrapSourceError::SourceMismatch);
    }
    verify_transport_binding(entry.signing_public_key, &binding)?;
    Ok(binding)
}

fn account_route(card: &hub_core::hub_card::HubCard) -> PairingBootstrapAccountRoute {
    PairingBootstrapAccountRoute {
        rotation_epoch: card.unsigned.rotation_epoch,
        mailbox_service_endpoint_id: card.unsigned.mailbox_service_endpoint_id,
        mailbox_service_direct_addresses: card.unsigned.mailbox_service_direct_addresses.clone(),
        mailbox_service_relay_urls: card.unsigned.mailbox_service_relay_urls.clone(),
        mailbox_inbox_id: card.unsigned.mailbox_inbox_id,
        friend_submission_secret: card.unsigned.friend_submission_secret,
    }
}

fn select_account_route(
    local: Option<PairingBootstrapAccountRoute>,
    current: Option<PairingBootstrapAccountRoute>,
) -> Result<Option<PairingBootstrapAccountRoute>, PairingBootstrapSourceError> {
    match (local, current) {
        (Some(local), Some(current)) => match local.rotation_epoch.cmp(&current.rotation_epoch) {
            std::cmp::Ordering::Greater => Ok(Some(local)),
            std::cmp::Ordering::Less => Ok(Some(current)),
            std::cmp::Ordering::Equal if local == current => Ok(Some(local)),
            std::cmp::Ordering::Equal => Err(PairingBootstrapSourceError::AccountRouteConflict),
        },
        (Some(route), None) | (None, Some(route)) => Ok(Some(route)),
        (None, None) => Ok(None),
    }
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
            .field("manifest_id", &self.bundle.manifest.manifest_id)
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
        || entry.transport_binding.unsigned.iroh_endpoint_id != challenge.approver_endpoint_id
    {
        return Err(PairingBootstrapSourceError::ApproverMismatch);
    }
    Ok(())
}

fn exact_ancestor_closure(
    governance: &[RootGovernanceEnvelope],
    target_heads: &[hub_core::ids::GovernanceOpId],
) -> Option<Vec<RootGovernanceEnvelope>> {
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
                .unsigned
                .id_body
                .parents
                .as_slice()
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
    #[error("approver transport route is missing")]
    ApproverRouteMissing,
    #[error("recovery request is invalid")]
    InvalidRecoveryRequest,
    #[error("recovery source is not an active current manifest device")]
    SourceMismatch,
    #[error("recovery source transport route is missing")]
    SourceRouteMissing,
    #[error("local account mailbox routes conflict at the same rotation epoch")]
    AccountRouteConflict,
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
    TransportBindingStore(#[from] TransportBindingStoreError),
    #[error(transparent)]
    HubCardStore(#[from] HubCardStoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

impl PairingBootstrapSourceError {
    fn for_qr_approver(self) -> Self {
        match self {
            Self::SourceMismatch => Self::ApproverMismatch,
            Self::SourceRouteMissing => Self::ApproverRouteMissing,
            error => error,
        }
    }
}

#[cfg(test)]
mod tests;
