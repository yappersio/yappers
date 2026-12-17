use std::{collections::BTreeSet, sync::Arc};
mod paging;
#[cfg(test)]
mod responder_negative_tests;

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    ids::{AccountId, DeviceId, IrohEndpointId},
    recovery::{RecoveryClaimKind, RecoveryProbe, RecoveryProbeBody},
    wire::{GovernanceActionKind, WireVersion},
};
use hub_crypto::{
    AccountRecoveryMaterial, EntropySource, create_recovery_probe_proof,
    verify_recovery_probe_proof,
};
use hub_net::{
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint, IrohEndpointAddr,
    ProtocolAcceptError, ProtocolLimits,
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
    governance: Vec<GovernanceEnvelope>,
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
        let reduction = governance.complete().reduction();
        let authority_heads = reduction.governance_heads.as_slice().to_vec();
        // The claim: this device's own operations and the checkpoint parts that state its
        // generation. Once the governance has a base checkpoint, only those at or above it:
        // a peer that pruned below the base cannot take an operation from under it (two roots),
        // and the base's parts stand for what was pruned.
        let governance = governance
            .operations()
            .iter()
            .filter(|operation| {
                reduction.base_checkpoint.is_none()
                    || reduction
                        .above_base
                        .contains(&operation.unsigned.governance_op_id)
            })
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

    pub(crate) fn material(&self) -> AccountRecoveryMaterial {
        self.material.clone()
    }

    fn probe(
        &self,
        endpoint_id: IrohEndpointId,
        nonce: [u8; 32],
    ) -> Result<RecoveryProbe, AccountRecoveryError> {
        let body = RecoveryProbeBody {
            ext: Default::default(),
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
}

impl AccountRecoveryHandler {
    pub(crate) fn new(app: Arc<HubApp>, context: AccountRecoveryContext) -> Self {
        Self { app, context }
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
        run_responder(&self.app, &self.context, connection)
            .await
            .map_err(ProtocolAcceptError::from_err)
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
    // #11: governance loads, validation and rebuilds are store work, off the async worker.
    let current = crate::run_store_work(|| AccountRecoveryContext::load(app, context.material()))?;
    let mut response = paging::receive_claim(
        &mut stream,
        &mut budget,
        &current,
        RecoveryClaimKind::RESPONSE,
        destination_id,
        nonce,
    )
    .await?;
    paging::send_claim(
        &mut stream,
        &mut budget,
        &current,
        RecoveryClaimKind::REQUEST,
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
    crate::run_store_work(|| merge_fragment(app, &current, &response))?;
    connection.close(0_u8.into(), b"account recovery complete");
    Ok(())
}

async fn run_responder(
    app: &Arc<HubApp>,
    context: &AccountRecoveryContext,
    connection: HubConnection,
) -> Result<(), AccountRecoveryError> {
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged);
    let mut budget = paging::ExchangeBudget::new(&connection)?;
    let accept_deadline = (tokio::time::Instant::now() + limits.post_alpn_accept_timeout)
        .min(budget.io.hard_deadline());
    let mut stream = tokio::time::timeout_at(accept_deadline, connection.accept_bi())
        .await
        .map_err(|_| AccountRecoveryError::InvalidClaim)??;
    let responded = respond(app, context, &connection, &mut stream, &mut budget).await;
    reset_on_refusal(&mut stream, responded)
}

async fn respond(
    app: &Arc<HubApp>,
    context: &AccountRecoveryContext,
    connection: &HubConnection,
    stream: &mut hub_net::HubBiStream,
    budget: &mut paging::ExchangeBudget,
) -> Result<(), AccountRecoveryError> {
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged);
    let remote_endpoint = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
    let probe: RecoveryProbe = budget.io.read(stream.recv_mut()).await?;
    validate_probe(context, &probe, remote_endpoint)?;
    let context = crate::run_store_work(|| AccountRecoveryContext::load(app, context.material()))?;
    let local_endpoint = IrohEndpointId::from_bytes(*connection.local_id().as_bytes());
    paging::send_claim(
        stream,
        budget,
        &context,
        RecoveryClaimKind::RESPONSE,
        local_endpoint,
        probe.body.nonce,
    )
    .await?;
    let mut request = paging::receive_claim(
        stream,
        budget,
        &context,
        RecoveryClaimKind::REQUEST,
        remote_endpoint,
        probe.body.nonce,
    )
    .await?;
    paging::serve_ancestry(
        stream,
        budget,
        app,
        &context,
        local_endpoint,
        remote_endpoint,
        probe.body.nonce,
    )
    .await?;
    paging::request_ancestry(
        stream,
        budget,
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
    crate::run_store_work(|| merge_fragment(app, &context, &request))?;
    stream.finish_response(limits.frame_write_timeout).await?;
    Ok(())
}

/// A refused exchange resets its stream: dropped, the stream would be finished, and a peer
/// that read that end before the connection's close would take the refusal for a completed
/// exchange (seen under load in the responder's negative tests).
fn reset_on_refusal(
    stream: &mut hub_net::HubBiStream,
    result: Result<(), AccountRecoveryError>,
) -> Result<(), AccountRecoveryError> {
    if result.is_err() {
        let _ = stream.send_mut().reset(1_u8.into());
    }
    result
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

/// The device a recovery fragment claims for: the header's generation and authenticated
/// endpoint, and the keys its AUTHORIZE states when the fragment carries one.
struct ClaimedDevice {
    device_id: DeviceId,
    device_generation: u32,
    endpoint: IrohEndpointId,
    /// Signing and encryption keys from the fragment's AUTHORIZE; `None` when the claimant's
    /// authorization was pruned below its base checkpoint and the checkpoint states it.
    keys: Option<(
        hub_core::wire::Ed25519PublicKey,
        hub_core::wire::X25519PublicKey,
    )>,
}

impl ClaimedDevice {
    fn is(&self, entry: &hub_core::manifest::ActiveDeviceEntry) -> bool {
        entry.device_id == self.device_id
            && entry.device_generation == self.device_generation
            && entry.iroh_endpoint_id == self.endpoint
            && self.keys.as_ref().is_none_or(|(signing, encryption)| {
                entry.signing_public_key == *signing && entry.encryption_public_key == *encryption
            })
    }
}

fn merge_fragment(
    app: &HubApp,
    context: &AccountRecoveryContext,
    fragment: &paging::Fragment,
) -> Result<(), AccountRecoveryError> {
    let header = &fragment.header;
    let authorization = fragment
        .operations
        .iter()
        .filter(|op| op.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE)
        .find_map(|op| {
            decode_canonical_body::<DeviceAuthorizedPayload>(
                op.unsigned.id_body.action_payload.as_slice(),
            )
            .ok()
            .filter(|p| {
                p.device_id == header.device_id
                    && p.device_generation == header.device_generation
                    && p.iroh_endpoint_id == header.endpoint_id
            })
        });
    let claimed = ClaimedDevice {
        device_id: header.device_id,
        device_generation: header.device_generation,
        endpoint: header.endpoint_id,
        keys: authorization
            .as_ref()
            .map(|payload| (payload.signing_public_key, payload.encryption_public_key)),
    };
    if authorization.is_none() {
        // A claim without its AUTHORIZE: the claimant pruned it below its base checkpoint, and
        // the checkpoint part in the claim states it. Only an existing member may claim so: this
        // device's own governance must already list the generation at that endpoint; a newcomer
        // always carries its AUTHORIZE.
        let current = load_current_governance(app.store(), context.account_id)?;
        let member = current
            .complete()
            .authority_snapshot()?
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| claimed.is(entry));
        if !member {
            return Err(AccountRecoveryError::InvalidAuthorization);
        }
    }
    merge_operations(app, context, &claimed, &fragment.operations)
}

fn merge_operations(
    app: &HubApp,
    context: &AccountRecoveryContext,
    claimed: &ClaimedDevice,
    incoming: &[GovernanceEnvelope],
) -> Result<(), AccountRecoveryError> {
    let current = load_current_governance(app.store(), context.account_id)?;
    let current_ids = current
        .operations()
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    let already_member = current
        .complete()
        .authority_snapshot()?
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| claimed.is(entry))
        && incoming
            .iter()
            .all(|operation| current_ids.contains(&operation.unsigned.governance_op_id));
    let projection_stale = app
        .store()
        .account_views()
        .current_header(context.account_id)?
        .is_none_or(|header| {
            header.governance_heads.as_slice()
                != current.complete().reduction().governance_heads.as_slice()
        });
    if already_member {
        app.rebuild_current_account_authority(context.account_id)?;
        crate::account_view_publication::retry_view_publication(|| {
            app.rebuild_account_view(context.account_id)
        })?;
        if projection_stale {
            app.notify_account_state_changed(context.account_id);
        }
        return Ok(());
    }
    let mut operations = current.operations().to_vec();
    let mut known = current_ids;
    for incoming in incoming {
        if known.insert(incoming.unsigned.governance_op_id) {
            operations.push(incoming.clone());
        }
    }
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = hub_viewbase::validate_complete_governance(context.account_id, &operations)?;
    let manifest = complete.authority_snapshot()?.manifest().clone();
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| claimed.is(entry))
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
    crate::account_view_publication::retry_view_publication(|| {
        app.rebuild_account_view(context.account_id)
    })?;
    app.notify_account_state_changed(context.account_id);
    Ok(())
}

/// Whether this device's generation is authorized to take part in recovery: the reduction
/// selected an active, unconflicted authorization for it, and the device either still holds
/// that operation or, once it was pruned below the base checkpoint, the checkpoint states it
/// (the option C rule: [`hub_viewbase::GovernanceReduction::checkpoint_author`]).
fn selected_authorization(
    governance: &GovernanceSnapshot,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<(), AccountRecoveryError> {
    let reduction = governance.complete().reduction();
    let selected = reduction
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
    let held = governance
        .operations()
        .iter()
        .any(|operation| operation.unsigned.governance_op_id == selected);
    let stated = || {
        reduction.base_checkpoint.is_some()
            && reduction
                .checkpoint_author(device_id, device_generation)
                .is_some_and(|author| author.active_now)
    };
    if held || stated() {
        Ok(())
    } else {
        Err(AccountRecoveryError::LocalAuthorizationUnavailable)
    }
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
    /// The governance history to transfer is larger than one recovery exchange holds. Refused
    /// before the transfer starts.
    #[error(
        "this account's history ({declared} bytes) is larger than one recovery can carry \
         ({limit} bytes); recover from a device that synced more recently, which holds a newer \
         checkpoint of it"
    )]
    HistoryTooLarge { declared: u64, limit: u64 },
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_recovery_fragment_over_the_exchange_direction_is_refused_before_transfer() {
        use super::paging::check_declared_fragment;
        let limit = hub_net::ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES;
        assert!(check_declared_fragment(0, limit as u32).is_ok());
        assert!(matches!(
            check_declared_fragment(0, limit as u32 + 1),
            Err(super::AccountRecoveryError::HistoryTooLarge { declared, limit: l })
                if declared == limit as u64 + 1 && l == limit as u64
        ));
        // A claim already carried shrinks what the ancestry fragment may declare.
        assert!(matches!(
            check_declared_fragment(1_000, (limit - 999) as u32),
            Err(super::AccountRecoveryError::HistoryTooLarge { .. })
        ));
        assert!(check_declared_fragment(1_000, (limit - 1_000) as u32).is_ok());
        assert!(matches!(
            check_declared_fragment(0, u32::MAX),
            Err(super::AccountRecoveryError::HistoryTooLarge { .. })
        ));
    }

    use std::sync::Arc;

    use hub_crypto::{AccountMnemonic, OsEntropy};
    use hub_net::EndpointMode;

    use super::*;
    use crate::AccountProtocolServer;
    use hub_crypto::VaultPassword;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const PASSWORD: &str = "recovery test password";

    /// #20: a password vault opens on every platform, so these tests run off Windows too.
    fn seeded(app: &HubApp) -> crate::AccountInitializationOutcome {
        app.short_codes().use_registry(Arc::new(
            hub_net::short_code_registry::MemoryShortCodeRegistry::default(),
        ));
        app.create_seeded_password_account_fixture(MNEMONIC, &VaultPassword::new(PASSWORD))
    }

    async fn public_server(app: Arc<HubApp>) -> AccountProtocolServer {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let relays = hub_net::RelayChoice::Custom(
            hub_net::CustomRelays::parse(&[format!("https://127.0.0.1:{port}")]).unwrap(),
        );
        hub_net::EndpointConfig::with_local_test_network(
            Some(relays),
            AccountProtocolServer::start(app, EndpointMode::Public),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn recovered_device_keeps_the_local_hub_card_after_relaunch() {
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let account_id = {
            let first = Arc::new(HubApp::open(Some(first_directory.path())).unwrap());
            let second = Arc::new(HubApp::open(Some(second_directory.path())).unwrap());
            for app in [&first, &second] {
                seeded(app);
            }
            let first_context = AccountRecoveryContext::load(&first, material.clone()).unwrap();
            let first_server =
                AccountProtocolServer::start(Arc::clone(&first), EndpointMode::LocalOnly)
                    .await
                    .unwrap();
            let second_server =
                AccountProtocolServer::start(Arc::clone(&second), EndpointMode::LocalOnly)
                    .await
                    .unwrap();
            recover_from_endpoint(
                &first,
                first_server.endpoint(),
                &first_context,
                second_server.endpoint_addr(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
            first_server.shutdown().await.unwrap();
            second_server.shutdown().await.unwrap();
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
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), 0)
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let prepared = node.prepare_local_hub_card(&relaunched, now_ms).unwrap();
        assert_eq!(prepared.card().unsigned.manifest_id, manifest.manifest_id);
        node.shutdown().await;
    }

    #[tokio::test]
    async fn independent_seed_devices_join_once_then_ignore_repeat_recovery() {
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = Arc::new(HubApp::open(Some(first_directory.path())).unwrap());
        let second = Arc::new(HubApp::open(Some(second_directory.path())).unwrap());
        let first_identity = seeded(&first).account().identity();
        let second_identity = seeded(&second).account().identity();
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let first_context = AccountRecoveryContext::load(&first, material.clone()).unwrap();
        let first_server = public_server(Arc::clone(&first)).await;
        let second_server = public_server(Arc::clone(&second)).await;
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
        // Recovery completed its publication phase; neither state bus publishes a replay.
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
        let third_identity = seeded(&third).account().identity();
        let third_context = AccountRecoveryContext::load(&third, material).unwrap();
        let second_server = public_server(Arc::clone(&second)).await;
        let third_server = public_server(Arc::clone(&third)).await;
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
        let first_identity = seeded(&first).account().identity();
        seeded(&second);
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
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), 0)
            .unwrap()
            .into_shared_signing_device();
        operations.push(
            root.authorize_device(
                &device,
                first_identity.iroh_endpoint_id(),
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
        let first_context = AccountRecoveryContext::load(&first, material.clone()).unwrap();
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

    /// Commits `operations` (the app's own governance and whatever it is handed) as one
    /// validated merge, then rebuilds the account authority and view.
    fn commit_governance(app: &HubApp, account_id: AccountId, operations: &[GovernanceEnvelope]) {
        let mut operations = operations.to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        operations.dedup_by_key(|operation| operation.unsigned.governance_op_id);
        let complete = hub_viewbase::validate_complete_governance(account_id, &operations).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        app.store()
            .merge_governance_with_manifest(
                &operations,
                &catalog.validated_manifest(manifest.manifest_id).unwrap(),
            )
            .unwrap();
        app.rebuild_current_account_authority(account_id).unwrap();
        app.rebuild_account_view(account_id).unwrap();
    }

    /// `cycles` root authorize + revoke pairs of throwaway devices over `app`'s current heads.
    fn device_cycles(
        app: &HubApp,
        account_id: AccountId,
        cycles: usize,
    ) -> Vec<GovernanceEnvelope> {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let reduction = load_current_governance(app.store(), account_id).unwrap();
        let reduction = reduction.complete().reduction();
        let mut heads = reduction.governance_heads.as_slice().to_vec();
        let mut height = reduction
            .accepted
            .iter()
            .map(|node| node.logical_height)
            .max()
            .unwrap();
        let mut operations = Vec::new();
        for _ in 0..cycles {
            let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
            height += 1;
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes(
                        *iroh::SecretKey::from_bytes(device.device_id().as_bytes())
                            .public()
                            .as_bytes(),
                    ),
                    hub_core::governance::GovernanceRefs::new(heads).unwrap(),
                    height,
                )
                .unwrap();
            height += 1;
            let revoke = root
                .revoke_device(
                    device.device_id(),
                    1,
                    0,
                    None,
                    hub_core::governance::GovernanceRefs::new(vec![
                        authorization.unsigned.governance_op_id,
                    ])
                    .unwrap(),
                    height,
                )
                .unwrap();
            heads = vec![revoke.unsigned.governance_op_id];
            operations.push(authorization);
            operations.push(revoke);
        }
        operations
    }

    fn governance_of(app: &HubApp, account_id: AccountId) -> Vec<GovernanceEnvelope> {
        load_current_governance(app.store(), account_id)
            .unwrap()
            .operations()
            .to_vec()
    }

    async fn exchange(claimant: &Arc<HubApp>, holder: &Arc<HubApp>) {
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let context = AccountRecoveryContext::load(claimant, material).unwrap();
        let claimant_server =
            AccountProtocolServer::start(Arc::clone(claimant), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let holder_server =
            AccountProtocolServer::start(Arc::clone(holder), EndpointMode::LocalOnly)
                .await
                .unwrap();
        assert!(
            holder_server.recovery_context().is_some(),
            "the holder offers recovery"
        );
        recover_from_endpoint(
            claimant,
            claimant_server.endpoint(),
            &context,
            holder_server.endpoint_addr(),
            &mut OsEntropy,
        )
        .await
        .unwrap();
        holder_server.shutdown().await.unwrap();
        claimant_server.shutdown().await.unwrap();
    }

    fn assert_same_authority(apps: [&Arc<HubApp>; 2], account_id: AccountId) {
        let [first, second] = apps.map(|app| {
            let governance = load_current_governance(app.store(), account_id).unwrap();
            (
                governance.frontier().to_vec(),
                governance
                    .complete()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .clone(),
            )
        });
        assert_eq!(first.1.id_body.active_devices.len(), 2);
        assert_eq!(first, second);
    }

    /// Two members of one account that share a base: `first` checkpoints a long history, and
    /// with `prune` the second device sees the checkpoint and `first` prunes below it (its own
    /// authorization included). Then `first` goes on (one more cycle) and `second` lags.
    async fn members_over_a_checkpoint(
        prune: bool,
    ) -> (Arc<HubApp>, Arc<HubApp>, AccountId, [tempfile::TempDir; 2]) {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let first = Arc::new(HubApp::open(Some(dirs[0].path())).unwrap());
        let second = Arc::new(HubApp::open(Some(dirs[1].path())).unwrap());
        let account_id = seeded(&first).account().identity().account_id();
        seeded(&second);
        // Both become members of one history before any checkpoint: from here on they share
        // its base like a paired device does.
        exchange(&second, &first).await;
        assert_same_authority([&first, &second], account_id);

        let cycles = device_cycles(&first, account_id, 40);
        let mut operations = governance_of(&first, account_id);
        operations.extend(cycles);
        commit_governance(&first, account_id, &operations);
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first_device = first
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), 0)
            .unwrap()
            .into_shared_signing_device();
        let snapshot = load_current_governance(first.store(), account_id).unwrap();
        assert!(
            crate::governance_checkpoint_writer::write_checkpoint_if_due(
                &root,
                &first_device,
                first.store(),
                &snapshot,
            )
            .unwrap()
        );
        first.rebuild_current_account_authority(account_id).unwrap();
        first.rebuild_account_view(account_id).unwrap();
        if prune {
            let mut operations = governance_of(&second, account_id);
            operations.extend(governance_of(&first, account_id));
            commit_governance(&second, account_id, &operations);
            let second_device = second
                .unlock_local_device_password(&VaultPassword::new(PASSWORD), 0)
                .unwrap()
                .into_shared_signing_device();
            assert!(
                crate::governance_checkpoint_writer::sign_checkpoint_seen_if_due(
                    second.store(),
                    &second_device,
                    account_id,
                )
                .unwrap()
            );
            second
                .rebuild_current_account_authority(account_id)
                .unwrap();
            second.rebuild_account_view(account_id).unwrap();
            // `first` takes only the second device's SEEN, which lets it prune.
            let held = governance_of(&first, account_id)
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect::<BTreeSet<_>>();
            // The second device prunes as its SEEN lands; take its ops from there.
            let full = governance_of(&second, account_id);
            let mut operations = governance_of(&first, account_id);
            let before = operations.len();
            operations.extend(
                full.iter()
                    .filter(|operation| {
                        operation.unsigned.id_body.action_kind
                            == GovernanceActionKind::CHECKPOINT_SEEN
                            && !held.contains(&operation.unsigned.governance_op_id)
                    })
                    .cloned(),
            );
            commit_governance(&first, account_id, &operations);
            let pruned = load_current_governance(first.store(), account_id).unwrap();
            assert!(pruned.complete().reduction().prunable_base.is_some());
            assert!(
                pruned.operations().len() < before,
                "the holder pruned below its checkpoint"
            );
            let first_identity = first.store().local_identity().unwrap().unwrap();
            let own = pruned
                .complete()
                .reduction()
                .devices
                .iter()
                .find(|device| device.device_id == first_identity.device_id())
                .and_then(|device| device.generations.first())
                .and_then(|generation| generation.selected_authorization_id)
                .unwrap();
            assert!(
                pruned
                    .operations()
                    .iter()
                    .all(|operation| operation.unsigned.governance_op_id != own),
                "the holder's own authorization is below the checkpoint"
            );
        }
        // `first` goes on above the checkpoint; `second` lags behind it.
        let more = device_cycles(&first, account_id, 1);
        let mut operations = governance_of(&first, account_id);
        operations.extend(more);
        commit_governance(&first, account_id, &operations);
        (first, second, account_id, dirs)
    }

    /// A holder that pruned its governance below a checkpoint, its own authorization included,
    /// still offers recovery and proves itself through the checkpoint; a lagging member that
    /// shares its base recovers from it, the pruned holder recovers from that member too, and
    /// both end on the same authority while the holder stays pruned.
    #[tokio::test]
    async fn recovery_from_a_holder_that_pruned_below_a_checkpoint() {
        let (first, second, account_id, _dirs) = members_over_a_checkpoint(true).await;
        let held = governance_of(&first, account_id).len();
        exchange(&second, &first).await;
        assert_same_authority([&first, &second], account_id);
        exchange(&first, &second).await;
        assert_same_authority([&first, &second], account_id);
        assert!(
            load_current_governance(first.store(), account_id)
                .unwrap()
                .complete()
                .reduction()
                .base_checkpoint
                .is_some()
        );
        assert!(governance_of(&first, account_id).len() <= held);
    }

    /// The same over a holder that wrote a checkpoint but cannot prune yet (the lagging member
    /// has not seen it): the holder keeps its whole history and the member below the base
    /// recovers the checkpoint and everything above it.
    #[tokio::test]
    async fn recovery_from_a_holder_that_has_not_pruned_its_checkpoint() {
        let (first, second, account_id, _dirs) = members_over_a_checkpoint(false).await;
        let held = governance_of(&first, account_id).len();
        exchange(&second, &first).await;
        assert_same_authority([&first, &second], account_id);
        assert_eq!(governance_of(&first, account_id).len(), held);
        assert_eq!(governance_of(&second, account_id).len(), held);
    }

    /// Friend-held restore from a friend whose peer store pruned the account below a
    /// checkpoint: the friend held the whole history, then took the checkpointed one and
    /// pruned. What it serves is checkpoint-rooted, and a word restore authorizes over its heads
    /// (one root: the restoring device brings no genesis of its own), so the restore installs.
    #[test]
    fn a_friend_that_pruned_its_copy_below_a_checkpoint_still_restores_the_account() {
        let (target, account_id, _dirs) = restored_from_a_pruned_friend_copy();
        assert_eq!(
            target
                .activate_local_account()
                .unwrap()
                .unwrap()
                .account_id(),
            account_id
        );
        let installed = load_current_governance(target.store(), account_id).unwrap();
        assert!(installed.complete().reduction().base_checkpoint.is_some());
        assert_eq!(
            installed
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

    /// A device restored from the words whose account recovery context fails to load still
    /// runs its trusted-friend backup search: the search scope does not depend on the recovery
    /// service.
    #[tokio::test]
    async fn a_failed_recovery_context_still_runs_the_backup_search() {
        let (target, account_id, _dirs) = restored_from_a_pruned_friend_copy();
        let target = Arc::new(target);
        let identity = target.activate_local_account().unwrap().unwrap();
        assert_eq!(identity.kind(), hub_store::LocalIdentityKind::Restored);
        let now_ms = hub_core::time::unix_now_ms_saturating();
        assert!(target.open_restore_backup_search(now_ms));
        assert!(target.restore_backup_search_open(identity));
        let recovery = hub_crypto::DeviceRecoveryMaterial::derive_from_mnemonic(
            &AccountMnemonic::import(MNEMONIC).unwrap(),
        )
        .unwrap();
        let (context, _grants, search) = crate::AccountProtocolServer::load_recovery_context(
            &target,
            account_id,
            Some(&recovery),
            EndpointMode::LocalOnly,
            |_, _| Err(AccountRecoveryError::LocalAuthorizationUnavailable),
        )
        .await
        .expect("a failed recovery context is not a failure of the other services");
        assert!(context.is_none(), "the recovery service is off");
        let secrets = search.expect("the open backup search keeps its secrets");
        assert!(
            crate::account_restore::backup_search::PreparedRestoreBackupSearch::new(
                identity, secrets
            )
            .is_some(),
            "the backup search is prepared and its rendezvous handler serves"
        );
    }

    /// A word restore that installs the history a friend held for the account after pruning
    /// its copy below a checkpoint (the friend held the whole history first). Returns the
    /// restored device's app.
    fn restored_from_a_pruned_friend_copy() -> (HubApp, AccountId, [tempfile::TempDir; 3]) {
        use hub_core::{
            friend_recovery::{RecoveryReadSnapshot, RecoveryRoutes},
            governance::{DeviceActivatedPayload, GovernanceRefs},
            hub_card::HubCardUnsigned,
            manifest_authority::ManifestAuthorityCommitment,
        };
        let dirs = [
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        ];
        let source = HubApp::open(Some(dirs[0].path())).unwrap();
        let friend = HubApp::open(Some(dirs[1].path())).unwrap();
        let target = HubApp::open(Some(dirs[2].path())).unwrap();
        let identity = seeded(&source).account().identity();
        let account_id = identity.account_id();
        let friend_account = friend
            .create_account(crate::InitialVaultProtector::Password(&VaultPassword::new(
                "friend password",
            )))
            .unwrap()
            .account()
            .identity()
            .account_id();
        let cycles = device_cycles(&source, account_id, 40);
        let mut operations = governance_of(&source, account_id);
        operations.extend(cycles);
        commit_governance(&source, account_id, &operations);
        let full = governance_of(&source, account_id);
        // The friend holds the whole history first.
        friend
            .store()
            .peer_governance()
            .merge_verified_closure(friend_account, account_id, &full)
            .unwrap();
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let unlocked = source
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), 1000)
            .unwrap();
        let snapshot = load_current_governance(source.store(), account_id).unwrap();
        assert!(
            crate::governance_checkpoint_writer::write_checkpoint_if_due(
                &root,
                unlocked.signing_device(),
                source.store(),
                &snapshot,
            )
            .unwrap()
        );
        source
            .rebuild_current_account_authority(account_id)
            .unwrap();
        source.rebuild_account_view(account_id).unwrap();
        let pruned = governance_of(&source, account_id);
        assert!(pruned.len() < full.len(), "the source pruned");
        // Then it takes the checkpointed closure and prunes its own copy below the base.
        friend
            .store()
            .peer_governance()
            .merge_verified_closure(friend_account, account_id, &pruned)
            .unwrap();
        let held = friend
            .store()
            .peer_governance()
            .snapshot(friend_account, account_id)
            .unwrap()
            .unwrap()
            .operations;
        assert_eq!(
            held.iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect::<Vec<_>>(),
            pruned
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect::<Vec<_>>(),
            "the friend's copy is the pruned closure"
        );

        // A word restore reads it (the snapshot the friend's service builds) and installs.
        let authority = hub_viewbase::validate_complete_governance(account_id, &held)
            .unwrap()
            .authority_snapshot()
            .unwrap();
        let manifest = authority.manifest().clone();
        target
            .import_account(
                MNEMONIC,
                crate::InitialVaultProtector::Password(&VaultPassword::new(PASSWORD)),
            )
            .unwrap();
        let pending = target.store().pending_restore_material().unwrap().unwrap();
        let card = unlocked
            .signing_device()
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id,
                rotation_epoch: 1,
                signer_device_id: identity.device_id(),
                signer_device_generation: identity.device_generation(),
                signer_public_key: unlocked.signing_device().signing_key().public_key(),
                iroh_endpoint_id: identity.iroh_endpoint_id(),
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
            })
            .unwrap();
        let read = RecoveryReadSnapshot {
            version: WireVersion::new(),
            request_id: [185; 16],
            account_id,
            service_endpoint_id: IrohEndpointId::from_bytes([7; 32]),
            claimant_endpoint_id: pending.status().endpoint_id,
            nonce: pending.nonce(),
            commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &held)
                .unwrap(),
            manifest: manifest.clone(),
            card,
            routes: RecoveryRoutes::new(vec![]).unwrap(),
            ext: Default::default(),
        };
        let history = target
            .store()
            .prepare_account_restore_history(&read, &held)
            .unwrap();
        let restored = target
            .store()
            .vault()
            .unlock_device_password(
                hub_store::VaultKey::new(account_id, hub_crypto::VaultRecordKind::Device),
                &VaultPassword::new(PASSWORD),
                1001,
            )
            .unwrap();
        let device = restored.device();
        let height = held
            .iter()
            .map(|operation| operation.unsigned.id_body.logical_height)
            .max()
            .unwrap();
        let authorization = root
            .authorize_pending_device_payload(
                DeviceAuthorizedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    signing_public_key: device.signing_key().public_key(),
                    encryption_public_key: device.encryption_key().public_key(),
                    iroh_endpoint_id: pending.status().endpoint_id,
                },
                manifest.id_body.governance_heads.clone(),
                height + 1,
            )
            .unwrap();
        let activation = device
            .signing_key()
            .activate_device(
                DeviceActivatedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    authorization_op_id: authorization.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                        &authorization,
                        &read.commitment,
                    )
                    .unwrap(),
                },
                GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap(),
                height + 2,
            )
            .unwrap();
        target
            .store()
            .finalize_account_restore(
                pending.status().attempt_generation,
                &history,
                &authorization,
                &activation,
                restored.opened_binding().unwrap(),
                1002,
            )
            .unwrap();
        drop((source, friend));
        (target, account_id, dirs)
    }

    /// m5: a reconcile that finds no checkpoint seen due records the frontier it checked; the
    /// next one over the same frontier skips the governance load, and a changed frontier loads
    /// again.
    #[test]
    fn a_checkpoint_seen_check_over_an_unchanged_frontier_loads_nothing() {
        use crate::governance_checkpoint_writer::{SEEN_DUE_LOADS, sign_checkpoint_seen_if_due};
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let account_id = seeded(&app).account().identity().account_id();
        let device = app
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), 0)
            .unwrap()
            .into_shared_signing_device();
        let loads = || SEEN_DUE_LOADS.with(std::cell::Cell::get);
        let start = loads();
        assert!(!sign_checkpoint_seen_if_due(app.store(), &device, account_id).unwrap());
        assert_eq!(loads(), start + 1);
        for _ in 0..3 {
            assert!(!sign_checkpoint_seen_if_due(app.store(), &device, account_id).unwrap());
        }
        assert_eq!(loads(), start + 1, "an unchanged frontier loads nothing");
        let mut operations = governance_of(&app, account_id);
        operations.extend(device_cycles(&app, account_id, 1));
        commit_governance(&app, account_id, &operations);
        assert!(!sign_checkpoint_seen_if_due(app.store(), &device, account_id).unwrap());
        assert_eq!(loads(), start + 2, "a changed frontier is checked again");
    }
}
