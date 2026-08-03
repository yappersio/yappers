mod stream;

use std::{
    error::Error,
    fs, io,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_app::{
    DeliveryMailboxTarget, DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig,
    DeliveryRetryTarget, FriendPacketIngress, FriendRequestIngress, HubApp, LocalDiagnosticRuntime,
    MailboxInbox, MailboxPollReport, MailboxPollRuntime, MailboxPollRuntimeConfig,
    MailboxPollRuntimeOutcome, MailboxPollTrigger, RetryPolicy,
};
use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    mailbox::{
        MailboxAuthorizedRequest, MailboxDeviceCommandUnsigned, MailboxResolveRequest,
        MailboxResolverUpdateIntent, derive_mailbox_payload_hash,
    },
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls, TransportBindingUnsigned,
    },
    wire::{
        ContactState, ContentType, FriendSubmissionSecret, MailboxOperation, MailboxOutcome,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropySource, OsEntropy, RootSigningKey,
    verify_receipt_for_manifest,
};
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{
    EndpointConfig, EndpointMode, FriendControlBody, FriendPacketHandler, FriendRequestClient,
    FriendRequestHandler, HubProtocol, HubRouterBuilder, HubTransportDiagnosticEvents,
    IrohEndpointAddr, IrohSecretKey, MailboxClient,
};
use hub_viewbase::{ExternalContactEvidenceCatalog, ManifestCatalog, validate_complete_governance};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProof,
}

impl AccountFixture {
    fn generate(entropy: &mut OsEntropy) -> Result<(Self, IrohSecretKey)> {
        let mnemonic = AccountMnemonic::generate(entropy)?;
        let root = mnemonic.derive_root_signing_key()?;
        let device = DeviceKeyBundle::generate(1, entropy)?;
        let mut endpoint_secret = [0_u8; 32];
        entropy.fill(&mut endpoint_secret)?;
        let endpoint_secret = IrohSecretKey::from_bytes(&endpoint_secret);
        let endpoint_id = endpoint_secret.public();
        let binding = device.sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint_id.as_bytes()),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new())?,
            relay_urls: RelayUrls::new(Vec::new())?,
        })?;
        let mut mailbox_id = [0_u8; 32];
        entropy.fill(&mut mailbox_id)?;
        let authorize = root.authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes(mailbox_id),
            GovernanceRefs::new(Vec::new())?,
            0,
        )?;
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))?;
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: governance.authority_snapshot()?.manifest().clone(),
            governance_operations: GovernanceProofOperations::new(vec![authorize])?,
            checkpoint: None,
        };
        Ok((
            Self {
                root,
                device,
                proof,
            },
            endpoint_secret,
        ))
    }

    fn proof_bytes(&self) -> Result<ManifestProofBytes> {
        Ok(ManifestProofBytes::new(encode_canonical_body(
            &self.proof,
        )?)?)
    }

    fn card(&self, entropy: &mut OsEntropy, mailbox: &IrohEndpointAddr) -> Result<HubCard> {
        let entry = &self.proof.manifest.id_body.active_devices.as_slice()[0];
        let mut submission_secret = [0_u8; 16];
        entropy.fill(&mut submission_secret)?;
        let direct_addresses = mailbox
            .ip_addrs()
            .map(|address| BoundedString::new(address.to_string()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(self.device.sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            rotation_epoch: 1,
            signer_device_id: self.device.device_id(),
            signer_device_generation: self.device.generation(),
            signer_public_key: self.device.signing_key().public_key(),
            transport_binding: entry.transport_binding.clone(),
            manifest_id: self.proof.manifest.manifest_id,
            manifest_generation: self.proof.manifest.id_body.generation,
            inline_manifest_proof: Some(self.proof_bytes()?),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes(*mailbox.id.as_bytes()),
            mailbox_service_direct_addresses: DirectAddresses::new(direct_addresses)?,
            mailbox_service_relay_urls: RelayUrls::new(Vec::new())?,
            mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes(submission_secret),
        })?)
    }

    fn resolver_update_request(
        &self,
        card: &HubCard,
        marker: u8,
        issued_at_ms: u64,
    ) -> Result<MailboxAuthorizedRequest> {
        let intent = MailboxResolverUpdateIntent {
            version: WireVersion::new(),
            hub_card_hash: derive_mailbox_payload_hash(&encode_canonical_body(card)?),
            authority: hub_core::mailbox::MailboxResolverAuthority::Inline,
        };
        let payload = encode_canonical_body(&intent)?;
        let entry = &self.proof.manifest.id_body.active_devices.as_slice()[0];
        let command = self
            .device
            .sign_mailbox_device_command(MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::RESOLVER_UPDATE,
                request_id: hub_core::ids::MailboxRequestId::from_bytes([marker; 16]),
                account_id: self.root.account_id(),
                device_id: self.device.device_id(),
                device_generation: self.device.generation(),
                manifest_id: self.proof.manifest.manifest_id,
                client_endpoint_id: entry.transport_binding.unsigned.iroh_endpoint_id,
                mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
                issued_at_ms,
                expires_at_ms: issued_at_ms.saturating_add(60_000),
                payload_hash: derive_mailbox_payload_hash(&payload),
            })?;
        Ok(MailboxAuthorizedRequest::new(
            command,
            self.proof_bytes()?,
            &intent,
        )?)
    }
}

pub async fn run(data_root: &Path) -> Result<()> {
    let node_a_dir = data_root.join("node-a");
    let node_b_dir = data_root.join("node-b");
    prepare_node_dir(&node_a_dir)?;
    prepare_node_dir(&node_b_dir)?;
    let mailbox_dir = data_root.join("mailbox");
    prepare_node_dir(&mailbox_dir)?;
    let mailbox_service = MailboxService::start(MailboxServiceConfig::load_or_create(
        Some(&mailbox_dir),
        EndpointMode::LocalOnly,
    )?)
    .await?;
    let mailbox_addr = mailbox_service.endpoint_addr();

    let mut entropy = OsEntropy;
    let (node_a, node_a_secret) = AccountFixture::generate(&mut entropy)?;
    let (node_b, node_b_secret) = AccountFixture::generate(&mut entropy)?;
    let node_a_account = node_a.root.account_id();
    let node_b_account = node_b.root.account_id();
    let node_a_proof = node_a.proof_bytes()?;
    let node_b_proof = node_b.proof_bytes()?;
    let node_a_card = node_a.card(&mut entropy, &mailbox_addr)?;
    let node_b_card = node_b.card(&mut entropy, &mailbox_addr)?;
    let resolver_now_ms = now_ms();
    let node_a_resolver_update =
        node_a.resolver_update_request(&node_a_card, 41, resolver_now_ms)?;
    let node_b_resolver_update =
        node_b.resolver_update_request(&node_b_card, 42, resolver_now_ms)?;

    let node_a_app = Arc::new(HubApp::open(Some(&node_a_dir))?);
    let node_b_app = Arc::new(HubApp::open(Some(&node_b_dir))?);
    let node_a_diagnostic_events = HubTransportDiagnosticEvents::channel();
    let node_b_diagnostic_events = HubTransportDiagnosticEvents::channel();
    let node_a_diagnostic_runtime = LocalDiagnosticRuntime::spawn(
        Arc::clone(&node_a_app),
        node_a_account,
        &node_a_diagnostic_events,
    );
    let node_b_diagnostic_runtime = LocalDiagnosticRuntime::spawn(
        Arc::clone(&node_b_app),
        node_b_account,
        &node_b_diagnostic_events,
    );
    install_local_account(&node_a_app, &node_a)?;
    install_local_account(&node_b_app, &node_b)?;
    let cards_installed_at_ms = now_ms();
    node_a_app.install_local_hub_card(&node_a_card, cards_installed_at_ms)?;
    node_b_app.install_local_hub_card(&node_b_card, cards_installed_at_ms)?;
    node_a_app.import_hub_card(&node_b_card)?;
    node_b_app.import_hub_card(&node_a_card)?;

    let node_a_device = Arc::new(node_a.device);
    let node_b_device = Arc::new(node_b.device);
    let node_a_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&node_a_app),
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        now_ms,
    )?;
    let node_b_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&node_b_app),
        Arc::clone(&node_b_device),
        node_b_proof.clone(),
        now_ms,
    )?;
    let node_b_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&node_b_app),
        Arc::clone(&node_b_device),
        node_b_proof.clone(),
        now_ms,
    )?;
    let node_a_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&node_a_app),
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        now_ms,
    )?;
    let (stream_result_send, stream_result_receive) = tokio::sync::oneshot::channel();

    let node_a_endpoint = EndpointConfig::new(node_a_secret, EndpointMode::LocalOnly)
        .bind()
        .await?;
    let node_b_endpoint = EndpointConfig::new(node_b_secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await?;
    let node_a_router = HubRouterBuilder::new(node_a_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(node_a_ingress)
                .with_diagnostics(node_a_diagnostic_events.clone()),
        )?
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(node_a_packet_ingress)
                .with_diagnostics(node_a_diagnostic_events.clone()),
        )?
        .spawn()?;
    let node_b_router = HubRouterBuilder::new(node_b_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(node_b_ingress)
                .with_diagnostics(node_b_diagnostic_events.clone()),
        )?
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(node_b_packet_ingress)
                .with_diagnostics(node_b_diagnostic_events.clone()),
        )?
        .accept_handler(
            HubProtocol::ByteStream,
            stream::receiver_handler(
                node_b.proof.manifest.id_body.active_devices.as_slice()[0]
                    .transport_binding
                    .unsigned
                    .iroh_endpoint_id,
                Arc::clone(&node_b_app),
                node_b_account,
                Arc::clone(&node_b_device),
                stream_result_send,
            ),
        )?
        .spawn()?;

    let resolver_client = MailboxClient::new();
    for (endpoint, request, card) in [
        (
            node_a_router.endpoint(),
            node_a_resolver_update,
            &node_a_card,
        ),
        (
            node_b_router.endpoint(),
            node_b_resolver_update,
            &node_b_card,
        ),
    ] {
        let outcome = resolver_client
            .resolver_update(endpoint, mailbox_addr.clone(), &request, card)
            .await?;
        require(
            outcome.outcome == MailboxOutcome::ACCEPTED,
            "mailbox resolver update was rejected",
        )?;
    }

    let authored_request = node_a_app.friend_authoring().request(
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        &node_a_card,
        &node_b_card,
        FriendDisplayName::new("Node A".to_owned())?,
        None,
        now_ms(),
        &mut entropy,
    )?;
    let request_packet_id = authored_request.request.packet.packet_id;
    let request_receipt = FriendRequestClient::new()
        .send_with_authority_pages(
            node_a_router.endpoint(),
            node_b_router.endpoint().addr(),
            &FriendControlBody::Request(authored_request.request.clone()),
            &authored_request.authority_pages,
        )
        .await?;
    verify_receipt_for_manifest(&request_receipt.body.receipt, &node_b.proof.manifest)?;
    node_a_app
        .deliveries()
        .apply_receipt_exchange(&request_receipt, now_ms())?;
    require(
        node_b_app
            .store()
            .inbox()
            .lookup_receipt(request_packet_id)?
            .is_some(),
        "node B did not durably receive friend request",
    )?;
    require(
        pending_count(&node_a_app)? == 0,
        "node A request outbox remained pending",
    )?;

    let accepted = node_b_app.friend_authoring().accept(
        Arc::clone(&node_b_device),
        node_b_proof.clone(),
        &node_b_card,
        node_a_account,
        authored_request.request_id,
        now_ms(),
        &mut entropy,
    )?;
    let decision_receipt = FriendRequestClient::new()
        .send_with_authority_pages(
            node_b_router.endpoint(),
            node_a_router.endpoint().addr(),
            &FriendControlBody::Decision(accepted.decision),
            &accepted.authority_pages,
        )
        .await?;
    verify_receipt_for_manifest(&decision_receipt.body.receipt, &node_a.proof.manifest)?;
    node_b_app
        .deliveries()
        .apply_receipt_exchange(&decision_receipt, now_ms())?;
    require(
        pending_count(&node_b_app)? == 0,
        "node B decision outbox remained pending",
    )?;

    let authored_packet = node_a_app.friend_packet_authoring().enqueue(
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        node_b_account,
        ContentType::new("application/octet-stream".to_owned())?,
        b"phase-06 direct spike bytes",
        now_ms(),
        &mut entropy,
    )?;
    let packet_id = authored_packet.packet.packet.packet_id;
    let retry_route = DeliveryRetryRoute::new(
        &node_a_app,
        Arc::clone(&node_a_device),
        node_a_account,
        node_b_account,
        node_b_router.endpoint().addr(),
    )?;
    let mut retry = DeliveryRetryRuntime::spawn_generic_only(
        Arc::clone(&node_a_app),
        node_a_router.endpoint().clone(),
        vec![retry_route],
        DeliveryRetryRuntimeConfig::new(Duration::from_secs(3_600), 10, RetryPolicy::new(1, 1)?)?,
    )?;
    let delivery_report = retry.wait_startup().await?;
    require(
        delivery_report.attempted == 1 && delivery_report.delivered == 1,
        "durable retry route did not deliver packet",
    )?;
    let packet_receipt = node_b_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)?
        .ok_or_else(|| io::Error::other("node B did not persist packet receipt"))?;
    verify_receipt_for_manifest(&packet_receipt, &node_b.proof.manifest)?;

    require(
        contact_is_accepted(&node_a_app, node_a_account, node_b_account)?,
        "node A contact is not accepted",
    )?;
    require(
        contact_is_accepted(&node_b_app, node_b_account, node_a_account)?,
        "node B contact is not accepted",
    )?;
    require(
        pending_count(&node_a_app)? == 0,
        "node A packet outbox remained pending",
    )?;
    require(
        pending_count(&node_b_app)? == 0,
        "node B outbox remained pending",
    )?;

    retry.shutdown().await?;
    let mailbox_before_stream = mailbox_service.store().health_snapshot()?;
    stream::run(
        stream::StreamSpikeNode {
            app: Arc::clone(&node_a_app),
            account_id: node_a_account,
            device: Arc::clone(&node_a_device),
            manifest_proof: node_a_proof.clone(),
            manifest_id: node_a.proof.manifest.manifest_id,
            endpoint: node_a_router.endpoint().clone(),
            destination: node_b_router.endpoint().addr(),
        },
        stream::StreamSpikeNode {
            app: Arc::clone(&node_b_app),
            account_id: node_b_account,
            device: Arc::clone(&node_b_device),
            manifest_proof: node_b_proof.clone(),
            manifest_id: node_b.proof.manifest.manifest_id,
            endpoint: node_b_router.endpoint().clone(),
            destination: node_a_router.endpoint().addr(),
        },
        stream_result_receive,
        &mut entropy,
    )
    .await?;
    let mailbox_after_stream = mailbox_service.store().health_snapshot()?;
    require(
        mailbox_after_stream.queue_count == mailbox_before_stream.queue_count
            && mailbox_after_stream.queue_bytes == mailbox_before_stream.queue_bytes,
        "stream bytes entered mailbox storage",
    )?;
    let offline_node_b_addr = node_b_router.endpoint().addr();
    node_b_router.shutdown().await?;
    let node_b_mailbox_endpoint = EndpointConfig::new(node_b_secret, EndpointMode::LocalOnly)
        .bind()
        .await?;

    let node_a_mailbox = Arc::new(MailboxInbox::new(
        Arc::clone(&node_a_app),
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
    )?);
    let mut node_a_poll = MailboxPollRuntime::spawn_many(
        node_a_mailbox,
        node_a_router.endpoint().clone(),
        node_a_app.mailbox_poll_destinations(node_a_account, now_ms())?,
        MailboxPollRuntimeConfig::new(Duration::from_secs(3_600), 16)?,
    )?;
    let sender_startup = node_a_poll.wait_startup().await?;
    require(
        sender_startup.fetched == 0,
        "sender mailbox was not empty before receipt return",
    )?;

    let mailbox_packet = node_a_app.friend_packet_authoring().enqueue(
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        node_b_account,
        ContentType::new("application/octet-stream".to_owned())?,
        b"phase-07 mailbox spike bytes",
        now_ms(),
        &mut entropy,
    )?;
    let mailbox_target = DeliveryMailboxTarget::new(
        &node_a_app,
        node_a_account,
        node_b_account,
        mailbox_addr.clone(),
        Arc::clone(&node_a_device),
    )?;
    let queued = node_a_app
        .delivery_retry()
        .with_policy(RetryPolicy::new(1, 1)?)
        .flush_route(
            node_a_router.endpoint(),
            DeliveryRetryTarget {
                destination: &offline_node_b_addr,
                mailbox: Some(&mailbox_target),
                local_device: &node_a_device,
                local_account: node_a_account,
                peer_account: node_b_account,
            },
            now_ms(),
            10,
        )
        .await?;
    require(
        queued.delivered == 0 && queued.mailbox_acknowledged == 1,
        "mailbox fallback did not retain pending delivery",
    )?;
    require(
        pending_count(&node_a_app)? == 1,
        "mailbox acceptance incorrectly cleared sender outbox",
    )?;

    let node_b_mailbox = Arc::new(MailboxInbox::new(
        Arc::clone(&node_b_app),
        Arc::clone(&node_b_device),
        node_b_proof.clone(),
    )?);
    let mut node_b_poll = MailboxPollRuntime::spawn_many(
        node_b_mailbox,
        node_b_mailbox_endpoint.clone(),
        node_b_app.mailbox_poll_destinations(node_b_account, now_ms())?,
        MailboxPollRuntimeConfig::new(Duration::from_secs(3_600), 16)?,
    )?;
    let mailbox_received = node_b_poll.wait_startup().await?;
    node_b_poll.shutdown().await?;
    require(
        mailbox_received.fetched == 1
            && mailbox_received.packets_admitted == 1
            && mailbox_received.receipt_returns_acknowledged == 1
            && mailbox_received.lease_items_acknowledged == 1,
        "recipient mailbox runtime did not durably admit and acknowledge packet",
    )?;

    let mut node_a_poll_completions = node_a_poll.subscribe_completions();
    let reconnect_probe = MailboxClient::with_connection_events(node_a_poll.connection_events());
    reconnect_probe
        .resolve(
            node_a_router.endpoint(),
            mailbox_addr.clone(),
            hub_core::ids::MailboxRequestId::from_bytes([43; 16]),
            &MailboxResolveRequest {
                version: WireVersion::new(),
                friend_submission_secret: node_a_card.unsigned.friend_submission_secret,
            },
        )
        .await?;
    let receipt_received = wait_for_poll(
        &mut node_a_poll_completions,
        MailboxPollTrigger::ConnectionEstablished,
    )
    .await?;
    node_a_poll.shutdown().await?;
    require(
        receipt_received.fetched == 1
            && receipt_received.receipts_applied == 1
            && receipt_received.lease_items_acknowledged == 1,
        "sender mailbox runtime did not apply verified receipt",
    )?;
    require(
        pending_count(&node_a_app)? == 0,
        "verified mailbox receipt did not clear sender outbox",
    )?;
    require(
        node_b_app
            .store()
            .inbox()
            .lookup_receipt(mailbox_packet.packet.packet.packet_id)?
            .is_some(),
        "recipient did not persist mailbox packet receipt",
    )?;

    node_a_router.shutdown().await?;
    node_a_diagnostic_runtime.shutdown().await;
    node_b_diagnostic_runtime.shutdown().await;
    node_b_mailbox_endpoint.close().await;
    mailbox_service.shutdown().await?;

    println!("node_a_account={}", hex_account(node_a_account));
    println!("node_b_account={}", hex_account(node_b_account));
    println!("friend_request_received=true");
    println!("friend_request_receipt_verified=true");
    println!("friend_decision_accepted=true");
    println!("friend_decision_receipt_verified=true");
    println!("generic_packet_delivered=true");
    println!("generic_packet_receipt_verified=true");
    println!("reliable_stream_exact_bytes=true");
    println!("reliable_stream_complete_verified=true");
    println!("reliable_stream_outbox_isolated=true");
    println!("reliable_stream_persistence_isolated=true");
    println!("mailbox_packet_queued=true");
    println!("mailbox_poll_started=true");
    println!("mailbox_packet_delivered=true");
    println!("mailbox_receipt_verified=true");
    println!("node_a_contact=accepted");
    println!("node_b_contact=accepted");
    println!("node_a_pending_outbox=0");
    println!("node_b_pending_outbox=0");
    println!("routers_shutdown=true");
    Ok(())
}

async fn wait_for_poll(
    completions: &mut tokio::sync::broadcast::Receiver<hub_app::MailboxPollRuntimeSnapshot>,
    trigger: MailboxPollTrigger,
) -> Result<MailboxPollReport> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = completions
                .recv()
                .await
                .map_err(|_| io::Error::other("mailbox poll completion stream closed"))?;
            if snapshot.trigger == trigger {
                match snapshot.outcome {
                    MailboxPollRuntimeOutcome::Completed(report) => return Ok(report),
                    MailboxPollRuntimeOutcome::Failed(_) => {
                        return Err(io::Error::other("mailbox triggered poll failed").into());
                    }
                    MailboxPollRuntimeOutcome::Running => {}
                }
            }
        }
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "mailbox triggered poll timed out"))?
}

fn install_local_account(app: &HubApp, account: &AccountFixture) -> Result<()> {
    let authorize = account.proof.governance_operations.as_slice()[0].clone();
    app.store().governance().append(&authorize, &[])?;
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(
        &account.proof.manifest,
        account.proof.governance_operations.as_slice(),
    )?;
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)?;
    app.rebuild_account_view(account.root.account_id())?;
    app.rebuild_account(
        account.root.account_id(),
        &[],
        &ExternalContactEvidenceCatalog::empty(),
    )?;
    Ok(())
}

fn prepare_node_dir(path: &Path) -> Result<()> {
    if path.exists() && fs::read_dir(path)?.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("data directory must be fresh: {}", path.display()),
        )
        .into());
    }
    fs::create_dir_all(path)?;
    Ok(())
}

fn pending_count(app: &HubApp) -> Result<usize> {
    Ok(app.deliveries().pending_due(u64::MAX, 100)?.len())
}

fn contact_is_accepted(app: &HubApp, local: AccountId, peer: AccountId) -> Result<bool> {
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local)?
        .ok_or_else(|| io::Error::other("account checkpoint missing"))?;
    Ok(checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| contact.peer_account == peer && contact.state == ContactState::ACCEPTED))
}

fn require(condition: bool, message: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::other(message).into())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn hex_account(account: AccountId) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(AccountId::BYTE_LEN * 2);
    for byte in account.as_bytes() {
        encoded.push(HEX[usize::from(byte >> 4)] as char);
        encoded.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    encoded
}
