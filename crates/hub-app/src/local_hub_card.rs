use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::{BoundedString, LimitError},
    codec::{CanonicalWireError, encode_canonical_body},
    friend_code::FriendCode,
    governance::GovernanceEnvelope,
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapPath, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_evidence_set_hash, hub_card_governance_bootstrap_path,
    },
    ids::{AccountId, IrohEndpointId, MailboxRequestId},
    limits::{INLINE_HUB_CARD_BYTES, MANIFEST_PROOF_OPERATIONS},
    mailbox::{
        MAX_MAILBOX_COMMAND_LIFETIME_MS, MailboxAuthorizedRequest, MailboxError,
        MailboxResolverAuthority, MailboxResolverGovernancePage,
        MailboxResolverGovernancePageEnvelopes, MailboxResolverUpdateIntent,
        derive_mailbox_payload_hash,
    },
    manifest::{
        DeviceRouteEnvelope, DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes, RelayUrls,
    },
    pairing_bootstrap::PairingBootstrapAccountRoute,
    wire::{FriendSubmissionSecret, MailboxOperation, MailboxOutcome, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy};
use hub_net::{
    EndpointHintError, IrohEndpoint, IrohEndpointAddr, MailboxClient, MailboxClientError,
    endpoint_addr_from_hints,
};
use hub_store::{
    GovernanceStoreError, HubCardStoreError, LocalIdentity, PairingBootstrapStage,
    PairingBootstrapStoreError, PairingWriterAuthority, StoreError,
};
use hub_viewbase::{CompleteGovernanceError, ManifestError, validate_complete_governance};

use crate::{
    AccountRebuildError, HubApp, ImportHubCardError, LocalDeviceNode,
    LocalDeviceRouteEnvelopeError, rebuild::load_governance,
};

#[derive(Clone, Debug)]
pub struct DefaultMailboxRoute {
    destination: IrohEndpointAddr,
    endpoint_id: IrohEndpointId,
    direct_addresses: DirectAddresses,
    relay_urls: RelayUrls,
}

impl DefaultMailboxRoute {
    pub fn from_endpoint_addr(destination: IrohEndpointAddr) -> Result<Self, LocalHubCardError> {
        let endpoint_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        let direct_addresses =
            bounded_addresses(destination.ip_addrs().map(|address| address.to_string()))?;
        let relay_urls = bounded_relays(destination.relay_urls().map(|relay| relay.to_string()))?;
        Ok(Self {
            destination,
            endpoint_id,
            direct_addresses,
            relay_urls,
        })
    }

    pub(crate) fn from_hub_card(card: &HubCard) -> Result<Self, LocalHubCardError> {
        let endpoint_id = card.unsigned.mailbox_service_endpoint_id;
        Ok(Self {
            destination: endpoint_addr_from_hints(
                endpoint_id,
                &card.unsigned.mailbox_service_direct_addresses,
                &card.unsigned.mailbox_service_relay_urls,
            )?,
            endpoint_id,
            direct_addresses: card.unsigned.mailbox_service_direct_addresses.clone(),
            relay_urls: card.unsigned.mailbox_service_relay_urls.clone(),
        })
    }

    fn from_pairing_account_route(
        route: &PairingBootstrapAccountRoute,
    ) -> Result<Self, LocalHubCardError> {
        let endpoint_id = route.mailbox_service_endpoint_id;
        Ok(Self {
            destination: endpoint_addr_from_hints(
                endpoint_id,
                &route.mailbox_service_direct_addresses,
                &route.mailbox_service_relay_urls,
            )?,
            endpoint_id,
            direct_addresses: route.mailbox_service_direct_addresses.clone(),
            relay_urls: route.mailbox_service_relay_urls.clone(),
        })
    }

    #[must_use]
    pub fn destination(&self) -> IrohEndpointAddr {
        self.destination.clone()
    }
}

#[derive(Clone)]
pub struct PreparedLocalHubCard {
    card: HubCard,
    friend_code: FriendCode,
}

impl PreparedLocalHubCard {
    #[must_use]
    pub const fn card(&self) -> &HubCard {
        &self.card
    }

    #[must_use]
    pub fn friend_code(&self) -> FriendCode {
        self.friend_code.clone()
    }
}

impl std::fmt::Debug for PreparedLocalHubCard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedLocalHubCard")
            .field("account_id", &self.card.unsigned.account_id)
            .field("rotation_epoch", &self.card.unsigned.rotation_epoch)
            .field("friend_code", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct PublishedLocalHubCard {
    prepared: PreparedLocalHubCard,
}

impl PublishedLocalHubCard {
    #[must_use]
    pub const fn prepared(&self) -> &PreparedLocalHubCard {
        &self.prepared
    }
}

impl HubApp {
    pub(crate) fn preferred_local_mailbox_route(
        &self,
        fallback: &DefaultMailboxRoute,
    ) -> Result<DefaultMailboxRoute, LocalHubCardError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(fallback.clone());
        };
        match self
            .store()
            .hub_cards()
            .local_route_card(identity.account_id())
        {
            Ok(Some(card)) => {
                return preferred_mailbox_route(Some(&card), None, fallback);
            }
            Ok(None) | Err(HubCardStoreError::AuthorityMismatch) => {}
            Err(error) => return Err(error.into()),
        }

        let loaded = load_governance(self.store(), identity.account_id())?;
        let governance = validate_complete_governance(identity.account_id(), &loaded.operations)?;
        if governance.reduction().governance_heads != loaded.frontier {
            return Err(LocalHubCardError::GovernanceFrontierMismatch);
        }
        let manifest = governance.authority_snapshot()?.manifest().clone();
        let route = inherited_pairing_account_route(self, identity, manifest.manifest_id)?
            .filter(|route| route.mailbox_inbox_id == manifest.id_body.mailbox_inbox_id);
        preferred_mailbox_route(None, route.as_ref(), fallback)
    }

    pub fn prepared_local_hub_card(
        &self,
        now_ms: u64,
    ) -> Result<Option<PreparedLocalHubCard>, LocalHubCardError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        Ok(current_local_card(self, identity.account_id(), now_ms)?.map(prepared))
    }
}

fn preferred_mailbox_route(
    current: Option<&HubCard>,
    pairing: Option<&PairingBootstrapAccountRoute>,
    fallback: &DefaultMailboxRoute,
) -> Result<DefaultMailboxRoute, LocalHubCardError> {
    if let Some(card) = current {
        return DefaultMailboxRoute::from_hub_card(card);
    }
    if let Some(route) = pairing {
        return DefaultMailboxRoute::from_pairing_account_route(route);
    }
    Ok(fallback.clone())
}

impl LocalDeviceNode {
    pub(crate) fn refresh_local_hub_card_route(
        &self,
        app: &HubApp,
        now_ms: u64,
    ) -> Result<Option<PreparedLocalHubCard>, LocalHubCardError> {
        let Some(card) = refreshable_local_card(app, self.identity().account_id())? else {
            self.refresh_device_route(app, now_ms)?;
            return Ok(None);
        };
        let mailbox = DefaultMailboxRoute::from_hub_card(&card)?;
        self.prepare_local_hub_card(app, &mailbox, now_ms).map(Some)
    }

    pub fn prepare_local_hub_card(
        &self,
        app: &HubApp,
        mailbox: &DefaultMailboxRoute,
        now_ms: u64,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        let mut entropy = OsEntropy;
        self.prepare_local_hub_card_with_entropy(app, mailbox, now_ms, &mut entropy)
    }

    pub async fn publish_local_hub_card(
        &self,
        app: &HubApp,
        mailbox: &DefaultMailboxRoute,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<PublishedLocalHubCard, LocalHubCardError> {
        app.publish_local_hub_card_for_active_device(
            self.identity(),
            self.endpoint(),
            self.signing_device(),
            mailbox,
            prepared,
            now_ms,
        )
        .await
    }

    fn prepare_local_hub_card_with_entropy(
        &self,
        app: &HubApp,
        mailbox: &DefaultMailboxRoute,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        app.prepare_local_hub_card_for_active_device(
            self.identity(),
            self.endpoint(),
            self.signing_device(),
            mailbox,
            now_ms,
            entropy,
        )
    }
}

impl HubApp {
    pub(crate) async fn publish_local_hub_card_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        mailbox: &DefaultMailboxRoute,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<PublishedLocalHubCard, LocalHubCardError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalHubCardError::LocalIdentityMismatch);
        }
        let current = current_local_card(self, identity.account_id(), now_ms)?
            .ok_or(LocalHubCardError::LocalRouteUnavailable)?;
        if current != prepared.card || !card_uses_mailbox(&current, mailbox) {
            return Err(LocalHubCardError::PreparedCardStale);
        }

        let mut request_id = [0_u8; 16];
        OsEntropy.fill(&mut request_id)?;
        let request_id = MailboxRequestId::from_bytes(request_id);
        let (intent, pages) =
            resolver_update_authority(self, identity.account_id(), &current, request_id)?;
        let payload = encode_canonical_body(&intent)?;
        let command = device.sign_mailbox_device_command(
            hub_core::mailbox::MailboxDeviceCommandUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                operation: MailboxOperation::RESOLVER_UPDATE,
                request_id,
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
                manifest_id: current.unsigned.manifest_id,
                client_endpoint_id: identity.iroh_endpoint_id(),
                mailbox_inbox_id: current.unsigned.mailbox_inbox_id,
                issued_at_ms: now_ms,
                expires_at_ms: now_ms
                    .checked_add(MAX_MAILBOX_COMMAND_LIFETIME_MS)
                    .ok_or(LocalHubCardError::CommandExpiryOverflow)?,
                payload_hash: derive_mailbox_payload_hash(&payload),
            },
        )?;
        let request = match current.unsigned.inline_manifest_proof.clone() {
            Some(proof) => MailboxAuthorizedRequest::new(command, proof, &intent)?,
            None => MailboxAuthorizedRequest::new_without_manifest_proof(command, &intent)?,
        };
        let client = MailboxClient::new();
        let outcome = if pages.is_empty() {
            client
                .resolver_update(endpoint, mailbox.destination(), &request, &current)
                .await?
        } else {
            client
                .resolver_update_with_governance(
                    endpoint,
                    mailbox.destination(),
                    &request,
                    &current,
                    &pages,
                )
                .await?
        };
        if outcome.outcome != MailboxOutcome::ACCEPTED {
            if outcome.outcome == MailboxOutcome::REJECTED {
                self.request_root_reconcile_restore(identity);
            }
            return Err(LocalHubCardError::ResolverRejected(outcome.outcome));
        }
        Ok(PublishedLocalHubCard {
            prepared: prepared.clone(),
        })
    }

    pub(crate) fn prepare_local_hub_card_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        mailbox: &DefaultMailboxRoute,
        now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        let minimum_selection_expires_at_ms = now_ms
            .checked_add(1)
            .ok_or(LocalDeviceRouteEnvelopeError::ExpiryOverflow)?;
        self.prepare_local_hub_card_for_active_device_through(
            identity,
            endpoint,
            device,
            mailbox,
            now_ms,
            minimum_selection_expires_at_ms,
            entropy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_local_hub_card_for_active_device_through(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        mailbox: &DefaultMailboxRoute,
        now_ms: u64,
        minimum_selection_expires_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<PreparedLocalHubCard, LocalHubCardError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalHubCardError::LocalIdentityMismatch);
        }
        #[cfg(test)]
        crate::local_device::run_before_local_device_route_operation_hook(identity.account_id());
        let _route_operation = self
            .local_device_route_operations
            .lock()
            .map_err(|_| LocalDeviceRouteEnvelopeError::OperationUnavailable)?;
        let route = self.prepare_local_device_route_through(
            identity,
            endpoint,
            device,
            now_ms,
            minimum_selection_expires_at_ms,
        )?;
        let account_id = identity.account_id();
        let current = refreshable_local_card(self, account_id)?;
        let loaded = load_governance(self.store(), account_id)?;
        let governance = validate_complete_governance(account_id, &loaded.operations)?;
        if governance.reduction().governance_heads != loaded.frontier {
            return Err(LocalHubCardError::GovernanceFrontierMismatch);
        }
        let manifest = governance.authority_snapshot()?.manifest().clone();

        if let Some(card) = current
            .as_ref()
            .filter(|card| card_matches_current(card, identity, device, mailbox, &route, &manifest))
        {
            return Ok(prepared(card.clone()));
        }

        let previous_route = match current.as_ref() {
            Some(card) => Some(account_route_from_card(card)),
            None => inherited_pairing_account_route(self, identity, manifest.manifest_id)?,
        };
        let rotation_epoch = match &previous_route {
            Some(route) if account_route_matches(route, mailbox, &manifest) => route.rotation_epoch,
            Some(route) => route
                .rotation_epoch
                .checked_add(1)
                .ok_or(LocalHubCardError::RotationEpochExhausted)?,
            None => 1,
        };
        let friend_submission_secret = match previous_route {
            Some(route) => route.friend_submission_secret.clone(),
            None => {
                let mut bytes = [0_u8; 16];
                entropy.fill(&mut bytes)?;
                FriendSubmissionSecret::from_bytes(bytes)
            }
        };
        let inline_manifest_proof = inline_card_proof(&manifest, &loaded.operations)?;
        let unsigned = HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            rotation_epoch,
            signer_device_id: identity.device_id(),
            signer_device_generation: identity.device_generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: identity.iroh_endpoint_id(),
            route: Some(route),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof,
            mailbox_service_endpoint_id: mailbox.endpoint_id,
            mailbox_service_direct_addresses: mailbox.direct_addresses.clone(),
            mailbox_service_relay_urls: mailbox.relay_urls.clone(),
            mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            friend_submission_secret,
        };
        let card = device.sign_hub_card(unsigned.clone())?;
        let card = match hub_card_governance_bootstrap_path(
            loaded.operations.len(),
            unsigned.inline_manifest_proof.as_ref(),
            encode_canonical_body(&card)?.len(),
        )
        .map_err(|_| LocalHubCardError::ManifestProofUnavailable)?
        {
            HubCardGovernanceBootstrapPath::Inline => card,
            HubCardGovernanceBootstrapPath::PublicPages => {
                device.sign_hub_card(HubCardUnsigned {
                    inline_manifest_proof: None,
                    ..unsigned
                })?
            }
        };
        self.install_local_hub_card(&card, now_ms)?;
        Ok(prepared(card))
    }

    pub(crate) fn refresh_local_hub_card_route_through_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        now_ms: u64,
        minimum_selection_expires_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<DeviceRouteEnvelope, LocalHubCardError> {
        let Some(card) = refreshable_local_card(self, identity.account_id())? else {
            return self
                .refresh_local_device_route_through(
                    identity,
                    endpoint,
                    device,
                    now_ms,
                    minimum_selection_expires_at_ms,
                )
                .map_err(Into::into);
        };
        let mailbox = DefaultMailboxRoute::from_hub_card(&card)?;
        let prepared = self.prepare_local_hub_card_for_active_device_through(
            identity,
            endpoint,
            device,
            &mailbox,
            now_ms,
            minimum_selection_expires_at_ms,
            entropy,
        )?;
        prepared
            .card()
            .unsigned
            .route
            .clone()
            .ok_or(LocalHubCardError::LocalRouteUnavailable)
    }
}

const RESOLVER_PAGE_FIXED_MARGIN_BYTES: usize = 16 * 1024;

fn resolver_update_authority(
    app: &HubApp,
    account_id: AccountId,
    card: &HubCard,
    request_id: MailboxRequestId,
) -> Result<
    (
        MailboxResolverUpdateIntent,
        Vec<MailboxResolverGovernancePage>,
    ),
    LocalHubCardError,
> {
    let hub_card_hash = derive_mailbox_payload_hash(&encode_canonical_body(card)?);
    if card.unsigned.inline_manifest_proof.is_some() {
        return Ok((
            MailboxResolverUpdateIntent {
                ext: Default::default(),
                version: WireVersion::new(),
                hub_card_hash,
                authority: MailboxResolverAuthority::Inline,
            },
            Vec::new(),
        ));
    }
    let loaded = load_governance(app.store(), account_id)?;
    if loaded.frontier.as_slice()
        != app
            .store()
            .governance()
            .persisted_frontier_token(account_id)?
            .as_slice()
    {
        return Err(LocalHubCardError::GovernanceFrontierMismatch);
    }
    let complete = validate_complete_governance(account_id, &loaded.operations)?;
    let manifest = complete.authority_snapshot()?.manifest().clone();
    if complete.reduction().governance_heads != loaded.frontier
        || manifest.manifest_id != card.unsigned.manifest_id
        || manifest.id_body.generation != card.unsigned.manifest_generation
        || manifest.id_body.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
    {
        return Err(LocalHubCardError::GovernanceFrontierMismatch);
    }
    let governance = governance_ancestor_closure(
        &loaded.operations,
        manifest.id_body.governance_heads.as_slice(),
    )?;
    let evidence_set_hash =
        derive_hub_card_governance_bootstrap_evidence_set_hash(account_id, &governance)
            .map_err(|_| LocalHubCardError::ManifestProofUnavailable)?;
    let aggregate_closure_byte_count =
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(&governance)
            .map_err(|_| LocalHubCardError::ManifestProofUnavailable)?;
    let operation_count =
        u32::try_from(governance.len()).map_err(|_| LocalHubCardError::ManifestProofUnavailable)?;
    let authority = MailboxResolverAuthority::PagedClosure {
        evidence_set_hash,
        operation_count,
        aggregate_closure_byte_count,
        target_governance_heads: manifest.id_body.governance_heads.clone(),
    };
    let pages = paginate_resolver_governance(
        request_id,
        &manifest,
        &governance,
        evidence_set_hash,
        operation_count,
        aggregate_closure_byte_count,
    )?;
    Ok((
        MailboxResolverUpdateIntent {
            ext: Default::default(),
            version: WireVersion::new(),
            hub_card_hash,
            authority,
        },
        pages,
    ))
}

fn governance_ancestor_closure(
    operations: &[GovernanceEnvelope],
    heads: &[hub_core::ids::GovernanceOpId],
) -> Result<Vec<GovernanceEnvelope>, LocalHubCardError> {
    let by_id = operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    if by_id.len() != operations.len() {
        return Err(LocalHubCardError::GovernanceFrontierMismatch);
    }
    let mut selected = heads.iter().copied().collect::<BTreeSet<_>>();
    let mut pending = selected.iter().copied().collect::<Vec<_>>();
    while let Some(operation_id) = pending.pop() {
        let operation = by_id
            .get(&operation_id)
            .ok_or(LocalHubCardError::GovernanceFrontierMismatch)?;
        for parent in operation.unsigned.id_body.parents.as_slice() {
            if selected.insert(*parent) {
                pending.push(*parent);
            }
        }
    }
    Ok(selected
        .into_iter()
        .map(|operation_id| by_id[&operation_id].clone())
        .collect())
}

fn paginate_resolver_governance(
    request_id: MailboxRequestId,
    manifest: &hub_core::manifest::DeviceManifest,
    governance: &[GovernanceEnvelope],
    evidence_set_hash: hub_core::ids::HubCardGovernanceBootstrapEvidenceSetHash,
    operation_count: u32,
    aggregate_closure_byte_count: u32,
) -> Result<Vec<MailboxResolverGovernancePage>, LocalHubCardError> {
    let envelope_budget = MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES
        .checked_sub(RESOLVER_PAGE_FIXED_MARGIN_BYTES)
        .ok_or(LocalHubCardError::ManifestProofUnavailable)?;
    let encoded_lengths = governance
        .iter()
        .map(|operation| encode_canonical_body(operation).map(|bytes| bytes.len()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut pages = Vec::new();
    let mut start = 0_usize;
    while start < governance.len() {
        let maximum = start
            .saturating_add(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES)
            .min(governance.len());
        let mut end = start;
        let mut encoded_bytes = 0_usize;
        while end < maximum {
            let next = encoded_bytes
                .checked_add(encoded_lengths[end])
                .ok_or(LocalHubCardError::ManifestProofUnavailable)?;
            if next > envelope_budget {
                break;
            }
            encoded_bytes = next;
            end += 1;
        }
        if end == start {
            return Err(LocalHubCardError::ManifestProofUnavailable);
        }
        let complete = end == governance.len();
        let envelopes = governance[start..end].to_vec();
        pages.push(MailboxResolverGovernancePage {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id,
            account_id: manifest.id_body.account_id,
            target_manifest_id: manifest.manifest_id,
            target_manifest_generation: manifest.id_body.generation,
            target_governance_heads: manifest.id_body.governance_heads.clone(),
            operation_count,
            aggregate_closure_byte_count,
            evidence_set_hash,
            page_index: pages.len() as u32,
            next_cursor: (!complete).then(|| {
                envelopes
                    .last()
                    .expect("non-empty resolver governance page")
                    .unsigned
                    .governance_op_id
            }),
            envelopes: MailboxResolverGovernancePageEnvelopes::new(envelopes)?,
            complete,
        });
        start = end;
    }
    Ok(pages)
}

fn account_route_from_card(card: &HubCard) -> PairingBootstrapAccountRoute {
    PairingBootstrapAccountRoute {
        rotation_epoch: card.unsigned.rotation_epoch,
        mailbox_service_endpoint_id: card.unsigned.mailbox_service_endpoint_id,
        mailbox_service_direct_addresses: card.unsigned.mailbox_service_direct_addresses.clone(),
        mailbox_service_relay_urls: card.unsigned.mailbox_service_relay_urls.clone(),
        mailbox_inbox_id: card.unsigned.mailbox_inbox_id,
        friend_submission_secret: card.unsigned.friend_submission_secret.clone(),
    }
}

fn inherited_pairing_account_route(
    app: &HubApp,
    identity: LocalIdentity,
    manifest_id: hub_core::ids::ManifestId,
) -> Result<Option<PairingBootstrapAccountRoute>, PairingBootstrapStoreError> {
    let Some(snapshot) = app
        .store()
        .pairing_bootstraps()
        .get(identity.account_id())?
    else {
        return Ok(None);
    };
    let Some(ready) = snapshot.ready else {
        return Ok(None);
    };
    if snapshot.stage != PairingBootstrapStage::Ready
        || ready.writer_device_id != identity.device_id()
        || ready.writer_device_generation != identity.device_generation()
        || ready.writer_authority != PairingWriterAuthority::Enabled(manifest_id)
    {
        return Ok(None);
    }
    Ok(snapshot.bundle.account_route)
}

fn account_route_matches(
    route: &PairingBootstrapAccountRoute,
    mailbox: &DefaultMailboxRoute,
    manifest: &hub_core::manifest::DeviceManifest,
) -> bool {
    route.mailbox_service_endpoint_id == mailbox.endpoint_id
        && route.mailbox_service_direct_addresses == mailbox.direct_addresses
        && route.mailbox_service_relay_urls == mailbox.relay_urls
        && route.mailbox_inbox_id == manifest.id_body.mailbox_inbox_id
}

fn prepared(card: HubCard) -> PreparedLocalHubCard {
    PreparedLocalHubCard {
        friend_code: FriendCode::new(card.unsigned.friend_submission_secret.clone()),
        card,
    }
}

fn current_local_card(
    app: &HubApp,
    account_id: AccountId,
    now_ms: u64,
) -> Result<Option<HubCard>, HubCardStoreError> {
    Ok(app
        .store()
        .hub_cards()
        .mailbox_poll_routes(account_id, now_ms)?
        .map(|routes| routes.current().clone()))
}

fn refreshable_local_card(
    app: &HubApp,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError> {
    app.store()
        .hub_cards()
        .local_route_for_authority_refresh(account_id)
}

fn card_matches_current(
    card: &HubCard,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    mailbox: &DefaultMailboxRoute,
    route: &DeviceRouteEnvelope,
    manifest: &hub_core::manifest::DeviceManifest,
) -> bool {
    card.unsigned.account_id == identity.account_id()
        && card.unsigned.signer_device_id == identity.device_id()
        && card.unsigned.signer_device_generation == identity.device_generation()
        && card.unsigned.signer_public_key == device.signing_key().public_key()
        && card.unsigned.iroh_endpoint_id == identity.iroh_endpoint_id()
        && card.unsigned.route.as_ref() == Some(route)
        && card.unsigned.manifest_id == manifest.manifest_id
        && card.unsigned.manifest_generation == manifest.id_body.generation
        && card.unsigned.mailbox_inbox_id == manifest.id_body.mailbox_inbox_id
        && card_uses_mailbox(card, mailbox)
}

fn card_uses_mailbox(card: &HubCard, mailbox: &DefaultMailboxRoute) -> bool {
    card.unsigned.mailbox_service_endpoint_id == mailbox.endpoint_id
        && card.unsigned.mailbox_service_direct_addresses == mailbox.direct_addresses
        && card.unsigned.mailbox_service_relay_urls == mailbox.relay_urls
}

fn bounded_addresses(values: impl Iterator<Item = String>) -> Result<DirectAddresses, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    DirectAddresses::new(values)
}

fn bounded_relays(values: impl Iterator<Item = String>) -> Result<RelayUrls, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    RelayUrls::new(values)
}

#[derive(Debug, thiserror::Error)]
pub enum LocalHubCardError {
    #[error("local node and application identity differ")]
    LocalIdentityMismatch,
    #[error("local HubCard route is unavailable")]
    LocalRouteUnavailable,
    #[error("prepared HubCard is no longer the current local route")]
    PreparedCardStale,
    #[error("current governance frontier changed during HubCard preparation")]
    GovernanceFrontierMismatch,
    #[error("current governance proof does not fit the inline HubCard limit")]
    ManifestProofUnavailable,
    #[error("HubCard rotation epoch is exhausted")]
    RotationEpochExhausted,
    #[error("mailbox command expiry overflow")]
    CommandExpiryOverflow,
    #[error("mailbox resolver rejected HubCard publication with outcome {0:?}")]
    ResolverRejected(MailboxOutcome),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Mailbox(#[from] MailboxError),
    #[error(transparent)]
    MailboxClient(#[from] MailboxClientError),
    #[error(transparent)]
    EndpointHint(#[from] EndpointHintError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    GovernanceStore(#[from] GovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    LocalBinding(#[from] LocalDeviceRouteEnvelopeError),
    #[error(transparent)]
    HubCardStore(#[from] HubCardStoreError),
    #[error(transparent)]
    PairingBootstrapStore(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    Import(#[from] ImportHubCardError),
}

#[cfg(test)]
mod tests;

/// A card carries the account's governance inline only while it takes at most half the card.
/// A longer history goes through the governance bootstrap pages, which peers already use for
/// an account past [`MANIFEST_PROOF_OPERATIONS`]; a fixed operation count alone let the proof
/// outgrow the card at about 150 operations.
fn inline_card_proof(
    manifest: &hub_core::manifest::DeviceManifest,
    operations: &[GovernanceEnvelope],
) -> Result<Option<ManifestProofBytes>, LocalHubCardError> {
    if operations.len() > MANIFEST_PROOF_OPERATIONS {
        return Ok(None);
    }
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: manifest.clone(),
        governance_operations: GovernanceProofOperations::new(operations.to_vec())?,
        checkpoint: None,
    };
    let encoded = match encode_canonical_body(&proof) {
        Ok(encoded) => encoded,
        Err(CanonicalWireError::BodyTooLarge { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if encoded.len() > INLINE_HUB_CARD_BYTES / 2 {
        return Ok(None);
    }
    Ok(Some(ManifestProofBytes::new(encoded)?))
}
