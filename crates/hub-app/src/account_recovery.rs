use std::sync::Arc;
mod paging;

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, RootGovernanceEnvelope},
    ids::{AccountId, DeviceId, IrohEndpointId},
    recovery::{
        RecoveryClaim, RecoveryClaimBody, RecoveryClaimKind, RecoveryGovernanceEnvelopes,
        RecoveryProbe, RecoveryProbeBody,
    },
    wire::{GovernanceActionKind, WireVersion},
};
use hub_crypto::{
    AccountRecoveryMaterial, EntropySource, create_recovery_probe_proof, create_recovery_proof,
    verify_recovery_probe_proof, verify_recovery_proof, verify_root_governance,
};
use hub_net::{
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint, IrohEndpointAddr,
    ProtocolAcceptError, ProtocolLimits, read_wire_body, write_wire_body,
};

use crate::{
    HubApp,
    pairing_authorization::{GovernanceSnapshot, load_current_governance},
};

#[derive(Clone)]
pub(crate) struct AccountRecoveryContext {
    material: AccountRecoveryMaterial,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance: Vec<RootGovernanceEnvelope>,
    authority_heads: Vec<hub_core::ids::GovernanceOpId>,
}

impl AccountRecoveryContext {
    #[cfg(test)]
    pub(crate) const fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub(crate) fn load(
        app: &HubApp,
        material: AccountRecoveryMaterial,
    ) -> Result<Self, AccountRecoveryError> {
        let identity = app
            .activate_local_account()?
            .ok_or(AccountRecoveryError::AccountNotInitialized)?;
        let governance = load_current_governance(app.store(), identity.account_id())?;
        selected_authorization(
            &governance,
            identity.device_id(),
            identity.device_generation(),
        )?;
        let authority_heads = governance
            .complete()
            .reduction()
            .governance_heads
            .as_slice()
            .to_vec();
        let governance = governance
            .operations()
            .iter()
            .filter(|operation| {
                hub_core::recovery::is_claimant_operation(
                    operation,
                    identity.device_id(),
                    identity.device_generation(),
                )
            })
            .cloned()
            .collect();
        Ok(Self {
            material,
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
            governance,
            authority_heads,
        })
    }

    pub(crate) const fn material(&self) -> AccountRecoveryMaterial {
        self.material
    }

    fn claim(
        &self,
        kind: RecoveryClaimKind,
        endpoint_id: IrohEndpointId,
        nonce: [u8; 32],
    ) -> Result<RecoveryClaim, AccountRecoveryError> {
        let body = RecoveryClaimBody {
            version: WireVersion::new(),
            kind,
            account_id: self.account_id,
            topic_id: self.material.topic_id(),
            device_id: self.device_id,
            device_generation: self.device_generation,
            endpoint_id,
            nonce,
            governance: RecoveryGovernanceEnvelopes::new(self.governance.clone())?,
        };
        let proof = create_recovery_proof(self.material.capability(), &body)?;
        Ok(RecoveryClaim { body, proof })
    }

    fn probe(
        &self,
        endpoint_id: IrohEndpointId,
        nonce: [u8; 32],
    ) -> Result<RecoveryProbe, AccountRecoveryError> {
        let body = RecoveryProbeBody {
            version: WireVersion::new(),
            topic_id: self.material.topic_id(),
            endpoint_id,
            nonce,
        };
        let proof = create_recovery_probe_proof(self.material.capability(), &body)?;
        Ok(RecoveryProbe { body, proof })
    }
}

pub(crate) struct AccountRecoveryHandler {
    app: Arc<HubApp>,
    context: AccountRecoveryContext,
    paged: bool,
}

impl AccountRecoveryHandler {
    pub(crate) fn new(app: Arc<HubApp>, context: AccountRecoveryContext) -> Self {
        Self {
            app,
            context,
            paged: false,
        }
    }
    pub(crate) fn new_paged(app: Arc<HubApp>, context: AccountRecoveryContext) -> Self {
        Self {
            app,
            context,
            paged: true,
        }
    }
}

impl std::fmt::Debug for AccountRecoveryHandler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AccountRecoveryHandler")
            .field("account_id", &self.context.account_id)
            .field("device_id", &self.context.device_id)
            .finish_non_exhaustive()
    }
}

impl HubProtocolHandler for AccountRecoveryHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        if self.paged {
            run_responder(&self.app, &self.context, connection)
                .await
                .map_err(ProtocolAcceptError::from_err)
        } else {
            run_responder_legacy(&self.app, &self.context, connection)
                .await
                .map_err(ProtocolAcceptError::from_err)
        }
    }
}

pub(crate) async fn recover_from_endpoint(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    context: &AccountRecoveryContext,
    destination: IrohEndpointAddr,
    entropy: &mut impl EntropySource,
) -> Result<(), AccountRecoveryError> {
    let mut nonce = [0_u8; 32];
    entropy.fill(&mut nonce)?;
    if nonce.iter().all(|byte| *byte == 0) {
        return Err(AccountRecoveryError::InvalidNonce);
    }
    let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
    let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    let probe = context.probe(local_endpoint_id, nonce)?;
    let dialer = HubDialer::new(HubProtocol::AccountRecoveryPaged);
    let connection = dialer.connect(endpoint, destination).await?;
    if IrohEndpointId::from_bytes(*connection.remote_id().as_bytes()) != destination_id {
        return Err(AccountRecoveryError::EndpointMismatch);
    }
    let mut stream = connection.open_bi().await?;
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged);
    let mut budget = paging::ExchangeBudget::new(&connection)?;
    budget.io.write(stream.send_mut(), &probe).await?;
    let current = AccountRecoveryContext::load(app, context.material)?;
    let mut response = paging::receive_claim(
        &mut stream,
        &mut budget,
        &current,
        RecoveryClaimKind::Response,
        destination_id,
        nonce,
    )
    .await?;
    paging::send_claim(
        &mut stream,
        &mut budget,
        &current,
        RecoveryClaimKind::Request,
        local_endpoint_id,
        nonce,
    )
    .await?;
    paging::request_ancestry(
        &mut stream,
        &mut budget,
        app,
        &current,
        &mut response,
        local_endpoint_id,
        destination_id,
    )
    .await?;
    paging::serve_ancestry(
        &mut stream,
        &mut budget,
        app,
        &current,
        local_endpoint_id,
        destination_id,
        nonce,
    )
    .await?;
    stream.finish_request()?;
    stream
        .require_response_end(limits.frame_read_timeout)
        .await?;
    merge_fragment(app, &current, &response)?;
    connection.close(0_u8.into(), b"account recovery complete");
    Ok(())
}

async fn run_responder(
    app: &Arc<HubApp>,
    context: &AccountRecoveryContext,
    connection: HubConnection,
) -> Result<(), AccountRecoveryError> {
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged);
    let remote_endpoint = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
    let mut budget = paging::ExchangeBudget::new(&connection)?;
    let accept_deadline = (tokio::time::Instant::now() + limits.post_alpn_accept_timeout)
        .min(budget.io.hard_deadline());
    let mut stream = tokio::time::timeout_at(accept_deadline, connection.accept_bi())
        .await
        .map_err(|_| AccountRecoveryError::InvalidClaim)??;
    let probe: RecoveryProbe = budget.io.read(stream.recv_mut()).await?;
    validate_probe(context, &probe, remote_endpoint)?;
    let context = AccountRecoveryContext::load(app, context.material)?;
    let local_endpoint = IrohEndpointId::from_bytes(*connection.local_id().as_bytes());
    paging::send_claim(
        &mut stream,
        &mut budget,
        &context,
        RecoveryClaimKind::Response,
        local_endpoint,
        probe.body.nonce,
    )
    .await?;
    let mut request = paging::receive_claim(
        &mut stream,
        &mut budget,
        &context,
        RecoveryClaimKind::Request,
        remote_endpoint,
        probe.body.nonce,
    )
    .await?;
    paging::serve_ancestry(
        &mut stream,
        &mut budget,
        app,
        &context,
        local_endpoint,
        remote_endpoint,
        probe.body.nonce,
    )
    .await?;
    paging::request_ancestry(
        &mut stream,
        &mut budget,
        app,
        &context,
        &mut request,
        local_endpoint,
        remote_endpoint,
    )
    .await?;
    stream
        .require_request_end(limits.frame_read_timeout)
        .await?;
    merge_fragment(app, &context, &request)?;
    stream.finish_response(limits.frame_write_timeout).await?;
    Ok(())
}

async fn run_responder_legacy(
    app: &Arc<HubApp>,
    context: &AccountRecoveryContext,
    connection: HubConnection,
) -> Result<(), AccountRecoveryError> {
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecovery);
    let remote = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
    let mut stream = connection.accept_bi().await?;
    let probe: RecoveryProbe = read_wire_body(stream.recv_mut(), limits.frame_read_timeout).await?;
    validate_probe(context, &probe, remote)?;
    let context = AccountRecoveryContext::load(app, context.material)?;
    let response = context.claim(
        RecoveryClaimKind::Response,
        IrohEndpointId::from_bytes(*connection.local_id().as_bytes()),
        probe.body.nonce,
    )?;
    write_wire_body(stream.send_mut(), &response, limits.frame_write_timeout).await?;
    let request: RecoveryClaim =
        read_wire_body(stream.recv_mut(), limits.frame_read_timeout).await?;
    stream
        .require_request_end(limits.frame_read_timeout)
        .await?;
    validate_claim(
        &context,
        &request,
        RecoveryClaimKind::Request,
        remote,
        Some(probe.body.nonce),
    )?;
    merge_claim(app, &context, &request)?;
    stream.finish_response(limits.frame_write_timeout).await?;
    Ok(())
}

fn validate_probe(
    context: &AccountRecoveryContext,
    probe: &RecoveryProbe,
    authenticated_endpoint: IrohEndpointId,
) -> Result<(), AccountRecoveryError> {
    probe
        .validate_shape()
        .map_err(|_| AccountRecoveryError::InvalidClaim)?;
    if probe.body.topic_id != context.material.topic_id()
        || probe.body.endpoint_id != authenticated_endpoint
    {
        return Err(AccountRecoveryError::InvalidClaim);
    }
    verify_recovery_probe_proof(context.material.capability(), &probe.body, probe.proof)?;
    Ok(())
}

fn validate_claim(
    context: &AccountRecoveryContext,
    claim: &RecoveryClaim,
    kind: RecoveryClaimKind,
    authenticated_endpoint: IrohEndpointId,
    nonce: Option<[u8; 32]>,
) -> Result<DeviceAuthorizedPayload, AccountRecoveryError> {
    claim
        .validate_shape()
        .map_err(|_| AccountRecoveryError::InvalidClaim)?;
    if claim.body.kind != kind
        || claim.body.account_id != context.account_id
        || claim.body.topic_id != context.material.topic_id()
        || claim.body.endpoint_id != authenticated_endpoint
        || nonce.is_some_and(|nonce| claim.body.nonce != nonce)
    {
        return Err(AccountRecoveryError::InvalidClaim);
    }
    verify_recovery_proof(context.material.capability(), &claim.body, claim.proof)?;
    for operation in claim.body.governance.as_slice() {
        verify_root_governance(context.account_id, operation)?;
    }
    let authorization = claim
        .body
        .governance
        .as_slice()
        .iter()
        .find(|operation| {
            if operation.unsigned.id_body.action_kind != GovernanceActionKind::AUTHORIZE {
                return false;
            }
            decode_canonical_body::<DeviceAuthorizedPayload>(
                operation.unsigned.id_body.action_payload.as_slice(),
            )
            .is_ok_and(|payload| {
                payload.device_id == claim.body.device_id
                    && payload.device_generation == claim.body.device_generation
            })
        })
        .ok_or(AccountRecoveryError::InvalidAuthorization)?;
    let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        authorization.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| AccountRecoveryError::InvalidAuthorization)?;
    if payload.device_id != claim.body.device_id
        || payload.device_generation != claim.body.device_generation
        || payload.mailbox_inbox_id != context.material.mailbox_inbox_id()
        || payload.iroh_endpoint_id != authenticated_endpoint
    {
        return Err(AccountRecoveryError::InvalidAuthorization);
    }
    Ok(payload)
}

fn merge_claim(
    app: &Arc<HubApp>,
    context: &AccountRecoveryContext,
    claim: &RecoveryClaim,
) -> Result<(), AccountRecoveryError> {
    let payload = validate_claim(
        context,
        claim,
        claim.body.kind,
        claim.body.endpoint_id,
        Some(claim.body.nonce),
    )?;
    merge_operations(
        app,
        context,
        &payload,
        claim.body.governance.as_slice(),
        claim.body.endpoint_id,
    )
}

fn merge_fragment(
    app: &HubApp,
    context: &AccountRecoveryContext,
    fragment: &paging::Fragment,
) -> Result<(), AccountRecoveryError> {
    let header = &fragment.header;
    let operation = fragment
        .operations
        .iter()
        .filter(|op| op.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE)
        .find(|op| {
            decode_canonical_body::<DeviceAuthorizedPayload>(
                op.unsigned.id_body.action_payload.as_slice(),
            )
            .is_ok_and(|p| {
                p.device_id == header.device_id
                    && p.device_generation == header.device_generation
                    && p.iroh_endpoint_id == header.endpoint_id
            })
        })
        .ok_or(AccountRecoveryError::InvalidAuthorization)?;
    let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| AccountRecoveryError::InvalidAuthorization)?;
    if payload.mailbox_inbox_id != context.material.mailbox_inbox_id() {
        return Err(AccountRecoveryError::InvalidAuthorization);
    }
    merge_operations(
        app,
        context,
        &payload,
        &fragment.operations,
        header.endpoint_id,
    )
}

fn merge_operations(
    app: &HubApp,
    context: &AccountRecoveryContext,
    payload: &DeviceAuthorizedPayload,
    incoming: &[RootGovernanceEnvelope],
    endpoint: IrohEndpointId,
) -> Result<(), AccountRecoveryError> {
    let current = load_current_governance(app.store(), context.account_id)?;
    let incoming_ids = incoming
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<Vec<_>>();
    let already_member = current
        .complete()
        .authority_snapshot()?
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == payload.device_id
                && entry.device_generation == payload.device_generation
                && entry.signing_public_key == payload.signing_public_key
                && entry.encryption_public_key == payload.encryption_public_key
                && entry.iroh_endpoint_id == payload.iroh_endpoint_id
        })
        && incoming_ids.iter().all(|incoming_id| {
            current
                .operations()
                .iter()
                .any(|operation| operation.unsigned.governance_op_id == *incoming_id)
        });
    let projection_stale = app
        .store()
        .account_views()
        .load_current_checkpoint(context.account_id)?
        .is_none_or(|checkpoint| {
            checkpoint.frontier.governance_heads.as_slice()
                != current.complete().reduction().governance_heads.as_slice()
        });
    if already_member {
        app.rebuild_current_account_authority(context.account_id)?;
        app.rebuild_account_view(context.account_id)?;
        if projection_stale {
            app.notify_account_state_changed(context.account_id);
        }
        return Ok(());
    }
    let mut operations = current.operations().to_vec();
    for incoming in incoming {
        if !operations.iter().any(|operation| {
            operation.unsigned.governance_op_id == incoming.unsigned.governance_op_id
        }) {
            operations.push(incoming.clone());
        }
    }
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = hub_viewbase::validate_complete_governance(context.account_id, &operations)?;
    let manifest = complete.authority_snapshot()?.manifest().clone();
    if manifest.id_body.mailbox_inbox_id != context.material.mailbox_inbox_id()
        || !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == payload.device_id
                    && entry.device_generation == payload.device_generation
                    && entry.iroh_endpoint_id == endpoint
            })
    {
        return Err(AccountRecoveryError::AuthorizationRejected);
    }
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(AccountRecoveryError::AuthorizationRejected)?;
    app.store()
        .merge_governance_with_manifest(&operations, &validated)?;
    app.rebuild_current_account_authority(context.account_id)?;
    app.rebuild_account_view(context.account_id)?;
    app.notify_account_state_changed(context.account_id);
    Ok(())
}

fn selected_authorization(
    governance: &GovernanceSnapshot,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<RootGovernanceEnvelope, AccountRecoveryError> {
    let selected = governance
        .complete()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == device_id)
        .and_then(|device| {
            device
                .generations
                .iter()
                .find(|generation| generation.device_generation == device_generation)
        })
        .filter(|generation| generation.active && !generation.conflicting_authorizations)
        .and_then(|generation| generation.selected_authorization_id)
        .ok_or(AccountRecoveryError::LocalAuthorizationUnavailable)?;
    governance
        .operations()
        .iter()
        .find(|operation| operation.unsigned.governance_op_id == selected)
        .cloned()
        .ok_or(AccountRecoveryError::LocalAuthorizationUnavailable)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountRecoveryError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("local recovery authorization is unavailable")]
    LocalAuthorizationUnavailable,
    #[error("recovery nonce is invalid")]
    InvalidNonce,
    #[error("recovery claim is invalid")]
    InvalidClaim,
    #[error("recovery authorization is invalid")]
    InvalidAuthorization,
    #[error("recovery authorization was rejected")]
    AuthorizationRejected,
    #[error("authenticated recovery endpoint does not match")]
    EndpointMismatch,
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    LocalActivation(#[from] crate::LocalAccountActivationError),
    #[error(transparent)]
    GovernancePlan(#[from] crate::PairingRootAuthorizationError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    GovernanceCommit(#[from] hub_store::GovernanceManifestCommitError),
    #[error(transparent)]
    CurrentAuthority(#[from] crate::CurrentAccountAuthorityError),
    #[error(transparent)]
    RebuildAccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    AccountViewCheckpoint(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    GovernanceValidation(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Connect(#[from] hub_net::HubConnectError),
    #[error(transparent)]
    Stream(#[from] hub_net::HubStreamError),
    #[error(transparent)]
    Frame(#[from] hub_net::FrameIoError),
}

#[cfg(all(test, windows))]
mod tests {
    use std::{sync::Arc, time::Duration};

    use hub_core::wire::RecoveryCapability;
    use hub_crypto::{AccountMnemonic, OsEntropy};
    use hub_net::EndpointMode;

    use super::*;
    use crate::{AccountProtocolServer, DefaultMailboxRoute, InitialVaultProtector};

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[tokio::test]
    async fn merged_recovery_claim_keeps_the_local_hub_card_after_relaunch() {
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let account_id = {
            let first = Arc::new(HubApp::open(Some(first_directory.path())).unwrap());
            let second = Arc::new(HubApp::open(Some(second_directory.path())).unwrap());
            first
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap();
            let second_identity = second
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap()
                .account()
                .identity();
            let first_context = AccountRecoveryContext::load(&first, material).unwrap();
            let second_context = AccountRecoveryContext::load(&second, material).unwrap();
            let claim = second_context
                .claim(
                    RecoveryClaimKind::Response,
                    second_identity.iroh_endpoint_id(),
                    [9; 32],
                )
                .unwrap();
            merge_claim(&first, &first_context, &claim).unwrap();
            first_context.account_id
        };

        let relaunched = HubApp::open(Some(first_directory.path())).unwrap();
        let manifest = load_current_governance(relaunched.store(), account_id)
            .unwrap()
            .complete()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        assert_eq!(manifest.id_body.active_devices.len(), 2);
        let node = relaunched
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let mailbox_address = IrohEndpointAddr::new(node.endpoint().id());
        let mailbox = DefaultMailboxRoute::from_endpoint_addr(mailbox_address).unwrap();
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let prepared = node
            .prepare_local_hub_card(&relaunched, &mailbox, now_ms)
            .unwrap();
        assert_eq!(prepared.card().unsigned.manifest_id, manifest.manifest_id);
        node.shutdown().await;
    }

    #[tokio::test]
    async fn independent_seed_devices_join_once_then_ignore_repeat_recovery() {
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = Arc::new(HubApp::open(Some(first_directory.path())).unwrap());
        let second = Arc::new(HubApp::open(Some(second_directory.path())).unwrap());
        let first_identity = first
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity();
        let second_identity = second
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity();
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let first_context = AccountRecoveryContext::load(&first, material).unwrap();
        let first_server = AccountProtocolServer::start(Arc::clone(&first), EndpointMode::Public)
            .await
            .unwrap();
        let second_server = AccountProtocolServer::start(Arc::clone(&second), EndpointMode::Public)
            .await
            .unwrap();
        let proof_probe = first_context
            .claim(
                RecoveryClaimKind::Request,
                IrohEndpointId::from_bytes(*first_server.endpoint().id().as_bytes()),
                [7; 32],
            )
            .unwrap();
        assert!(
            verify_recovery_proof(
                RecoveryCapability::from_bytes([0x55; 32]),
                &proof_probe.body,
                proof_probe.proof,
            )
            .is_err()
        );
        let mut first_changes = first.subscribe_account_state_changes();
        let mut second_changes = second.subscribe_account_state_changes();
        let mut first_invalidations = first.subscribe_state_invalidations();
        let mut second_invalidations = second.subscribe_state_invalidations();

        recover_from_endpoint(
            &first,
            first_server.endpoint(),
            &first_context,
            second_server.endpoint_addr(),
            &mut OsEntropy,
        )
        .await
        .unwrap();

        let account_id = first_context.account_id;
        for app in [&first, &second] {
            let governance = load_current_governance(app.store(), account_id).unwrap();
            assert_eq!(
                governance
                    .complete()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .id_body
                    .active_devices
                    .len(),
                2
            );
        }
        first_changes.try_recv().unwrap();
        second_changes.try_recv().unwrap();
        for (receiver, account_id) in [
            (&mut first_invalidations, account_id),
            (&mut second_invalidations, account_id),
        ] {
            let invalidation = receiver.try_recv().unwrap();
            assert_eq!(invalidation.account_id, account_id);
            assert_eq!(
                invalidation.scopes.as_ref(),
                &[
                    crate::StateInvalidationScope::AccountProjection,
                    crate::StateInvalidationScope::NetworkRoutes,
                ]
            );
        }
        let first_frontier = first.store().governance().frontier(account_id).unwrap();
        let second_frontier = second.store().governance().frontier(account_id).unwrap();

        recover_from_endpoint(
            &first,
            first_server.endpoint(),
            &first_context,
            second_server.endpoint_addr(),
            &mut OsEntropy,
        )
        .await
        .unwrap();

        assert_eq!(
            first.store().governance().frontier(account_id).unwrap(),
            first_frontier
        );
        assert_eq!(
            second.store().governance().frontier(account_id).unwrap(),
            second_frontier
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), first_changes.recv())
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), second_changes.recv())
                .await
                .is_err()
        );
        assert!(matches!(
            first_invalidations.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            second_invalidations.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        first_server.shutdown().await.unwrap();
        second_server.shutdown().await.unwrap();

        let third_directory = tempfile::tempdir().unwrap();
        let third = Arc::new(HubApp::open(Some(third_directory.path())).unwrap());
        let third_identity = third
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity();
        let third_context = AccountRecoveryContext::load(&third, material).unwrap();
        let second_server = AccountProtocolServer::start(Arc::clone(&second), EndpointMode::Public)
            .await
            .unwrap();
        let third_server = AccountProtocolServer::start(Arc::clone(&third), EndpointMode::Public)
            .await
            .unwrap();
        recover_from_endpoint(
            &third,
            third_server.endpoint(),
            &third_context,
            second_server.endpoint_addr(),
            &mut OsEntropy,
        )
        .await
        .unwrap();
        for app in [&second, &third] {
            let governance = load_current_governance(app.store(), account_id).unwrap();
            assert_eq!(
                governance
                    .complete()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .id_body
                    .active_devices
                    .len(),
                3
            );
        }
        assert_eq!(third_identity.account_id(), first_identity.account_id());
        assert_ne!(third_identity.device_id(), second_identity.device_id());
        third_server.shutdown().await.unwrap();
        second_server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn paged_recovery_after_one_hundred_device_cycles_sends_only_claimant_chain_and_fetches_ancestry()
     {
        let first_dir = tempfile::tempdir().unwrap();
        let second_dir = tempfile::tempdir().unwrap();
        let first = Arc::new(HubApp::open(Some(first_dir.path())).unwrap());
        let second = Arc::new(HubApp::open(Some(second_dir.path())).unwrap());
        let first_identity = first
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity();
        second
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let original = load_current_governance(first.store(), first_identity.account_id()).unwrap();
        let mut operations = original.operations().to_vec();
        let mut head = operations[0].unsigned.governance_op_id;
        let mut height = 0;
        for _ in 0..100 {
            let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
            let retired_endpoint = IrohEndpointId::from_bytes(
                *iroh::SecretKey::from_bytes(device.device_id().as_bytes())
                    .public()
                    .as_bytes(),
            );
            height += 1;
            let authorization = root
                .authorize_device(
                    &device,
                    retired_endpoint,
                    material.mailbox_inbox_id(),
                    hub_core::governance::GovernanceRefs::new(vec![head]).unwrap(),
                    height,
                )
                .unwrap();
            head = authorization.unsigned.governance_op_id;
            operations.push(authorization);
            height += 1;
            let revoke = root
                .revoke_device(
                    device.device_id(),
                    1,
                    0,
                    None,
                    hub_core::governance::GovernanceRefs::new(vec![head]).unwrap(),
                    height,
                )
                .unwrap();
            head = revoke.unsigned.governance_op_id;
            operations.push(revoke);
        }
        let device = first
            .unlock_local_device_windows()
            .unwrap()
            .into_shared_signing_device();
        operations.push(
            root.authorize_device(
                &device,
                first_identity.iroh_endpoint_id(),
                material.mailbox_inbox_id(),
                hub_core::governance::GovernanceRefs::new(vec![head]).unwrap(),
                height + 1,
            )
            .unwrap(),
        );
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let complete =
            hub_viewbase::validate_complete_governance(first_identity.account_id(), &operations)
                .unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        first
            .store()
            .merge_governance_with_manifest(
                &operations,
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
        first
            .rebuild_current_account_authority(first_identity.account_id())
            .unwrap();
        first
            .rebuild_account_view(first_identity.account_id())
            .unwrap();
        let first_context = AccountRecoveryContext::load(&first, material).unwrap();
        assert_eq!(operations.len(), 202);
        assert_eq!(first_context.governance.len(), 2);
        assert!(first_context.governance.iter().all(|operation| {
            hub_core::recovery::is_claimant_operation(
                operation,
                first_identity.device_id(),
                first_identity.device_generation(),
            )
        }));
        let second_context = AccountRecoveryContext::load(&second, material).unwrap();
        let first_server =
            AccountProtocolServer::start(Arc::clone(&first), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let second_server =
            AccountProtocolServer::start(Arc::clone(&second), EndpointMode::LocalOnly)
                .await
                .unwrap();
        recover_from_endpoint(
            &second,
            second_server.endpoint(),
            &second_context,
            first_server.endpoint_addr(),
            &mut OsEntropy,
        )
        .await
        .unwrap();
        for app in [&first, &second] {
            let recovered =
                load_current_governance(app.store(), first_identity.account_id()).unwrap();
            assert_eq!(recovered.operations().len(), 203);
            for operation in &operations {
                assert!(
                    recovered
                        .operations()
                        .iter()
                        .any(|present| present == operation)
                );
            }
            assert_eq!(
                recovered
                    .complete()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .id_body
                    .active_devices
                    .len(),
                2
            );
        }
        second_server.shutdown().await.unwrap();
        first_server.shutdown().await.unwrap();
    }
}
