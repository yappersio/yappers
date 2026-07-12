use std::{
    error::Error,
    fs, io,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_app::{
    DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, FriendPacketIngressV2,
    FriendRequestIngressV2, HubApp, RetryPolicy,
};
use hub_core::{
    codec::encode_canonical_body,
    friend_v2::FriendDisplayNameV2,
    governance::GovernanceRefsV1,
    hub_card::{HubCardUnsignedV1, HubCardV1},
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddressesV1, GovernanceProofOperationsV1, ManifestGovernanceProofV1,
        ManifestProofBytesV1, RelayUrlsV1, TransportBindingUnsignedV1,
    },
    wire::{ContactStateV2, ContentTypeV1, FriendSubmissionSecretV1, WireVersionV1},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropySource, OsEntropy, RootSigningKey,
    verify_receipt_for_manifest,
};
use hub_net::{
    EndpointConfig, EndpointMode, FriendControlBodyV2, FriendPacketHandlerV2,
    FriendRequestClientV2, FriendRequestHandlerV2, HubProtocol, HubRouterBuilder, IrohSecretKey,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProofV1,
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
        let binding = device.sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint_id.as_bytes()),
            addressing_generation: 1,
            direct_addresses: DirectAddressesV1::new(Vec::new())?,
            relay_urls: RelayUrlsV1::new(Vec::new())?,
        })?;
        let mut mailbox_id = [0_u8; 32];
        entropy.fill(&mut mailbox_id)?;
        let authorize = root.authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes(mailbox_id),
            GovernanceRefsV1::new(Vec::new())?,
            0,
        )?;
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))?;
        let proof = ManifestGovernanceProofV1 {
            version: WireVersionV1::new(),
            manifest: governance.authority_snapshot()?.manifest().clone(),
            governance_operations: GovernanceProofOperationsV1::new(vec![authorize])?,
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

    fn proof_bytes(&self) -> Result<ManifestProofBytesV1> {
        Ok(ManifestProofBytesV1::new(encode_canonical_body(
            &self.proof,
        )?)?)
    }

    fn card(&self, entropy: &mut OsEntropy) -> Result<HubCardV1> {
        let entry = &self.proof.manifest.id_body.active_devices.as_slice()[0];
        let mut mailbox_endpoint = [0_u8; 32];
        let mut submission_secret = [0_u8; 16];
        entropy.fill(&mut mailbox_endpoint)?;
        entropy.fill(&mut submission_secret)?;
        Ok(self.device.sign_hub_card(HubCardUnsignedV1 {
            version: WireVersionV1::new(),
            account_id: self.root.account_id(),
            rotation_epoch: 1,
            signer_device_id: self.device.device_id(),
            signer_device_generation: self.device.generation(),
            signer_public_key: self.device.signing_key().public_key(),
            transport_binding: entry.transport_binding.clone(),
            manifest_id: self.proof.manifest.manifest_id,
            manifest_generation: self.proof.manifest.id_body.generation,
            inline_manifest_proof: Some(self.proof_bytes()?),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes(mailbox_endpoint),
            mailbox_service_direct_addresses: DirectAddressesV1::new(Vec::new())?,
            mailbox_service_relay_urls: RelayUrlsV1::new(Vec::new())?,
            mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecretV1::from_bytes(submission_secret),
        })?)
    }
}

pub async fn run(data_root: &Path) -> Result<()> {
    let node_a_dir = data_root.join("node-a");
    let node_b_dir = data_root.join("node-b");
    prepare_node_dir(&node_a_dir)?;
    prepare_node_dir(&node_b_dir)?;

    let mut entropy = OsEntropy;
    let (node_a, node_a_secret) = AccountFixture::generate(&mut entropy)?;
    let (node_b, node_b_secret) = AccountFixture::generate(&mut entropy)?;
    let node_a_account = node_a.root.account_id();
    let node_b_account = node_b.root.account_id();
    let node_a_proof = node_a.proof_bytes()?;
    let node_b_proof = node_b.proof_bytes()?;
    let node_a_card = node_a.card(&mut entropy)?;
    let node_b_card = node_b.card(&mut entropy)?;

    let node_a_app = Arc::new(HubApp::open(Some(&node_a_dir))?);
    let node_b_app = Arc::new(HubApp::open(Some(&node_b_dir))?);
    install_local_account(&node_a_app, &node_a)?;
    install_local_account(&node_b_app, &node_b)?;
    node_a_app.import_hub_card(&node_b_card)?;
    node_b_app.import_hub_card(&node_a_card)?;

    let node_a_device = Arc::new(node_a.device);
    let node_b_device = Arc::new(node_b.device);
    let node_a_ingress = FriendRequestIngressV2::with_clock(
        Arc::clone(&node_a_app),
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        now_ms,
    )?;
    let node_b_ingress = FriendRequestIngressV2::with_clock(
        Arc::clone(&node_b_app),
        Arc::clone(&node_b_device),
        node_b_proof.clone(),
        now_ms,
    )?;
    let node_b_packet_ingress = FriendPacketIngressV2::with_clock(
        Arc::clone(&node_b_app),
        Arc::clone(&node_b_device),
        node_b_proof.clone(),
        now_ms,
    )?;

    let node_a_endpoint = EndpointConfig::new(node_a_secret, EndpointMode::LocalOnly)
        .bind()
        .await?;
    let node_b_endpoint = EndpointConfig::new(node_b_secret, EndpointMode::LocalOnly)
        .bind()
        .await?;
    let node_a_router = HubRouterBuilder::new(node_a_endpoint)
        .accept_handler(
            HubProtocol::FriendRequestV2,
            FriendRequestHandlerV2::new(node_a_ingress),
        )?
        .spawn()?;
    let node_b_router = HubRouterBuilder::new(node_b_endpoint)
        .accept_handler(
            HubProtocol::FriendRequestV2,
            FriendRequestHandlerV2::new(node_b_ingress),
        )?
        .accept_handler(
            HubProtocol::FriendPacketV2,
            FriendPacketHandlerV2::new(node_b_packet_ingress),
        )?
        .spawn()?;

    let authored_request = node_a_app.friend_authoring().request(
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        &node_a_card,
        &node_b_card,
        FriendDisplayNameV2::new("Node A".to_owned())?,
        None,
        now_ms(),
        &mut entropy,
    )?;
    let request_packet_id = authored_request.request.packet.packet_id;
    let request_receipt = FriendRequestClientV2::new()
        .send(
            node_a_router.endpoint(),
            node_b_router.endpoint().addr(),
            &FriendControlBodyV2::Request(authored_request.request.clone()),
        )
        .await?;
    verify_receipt_for_manifest(&request_receipt.receipt, &node_b.proof.manifest)?;
    node_a_app
        .deliveries()
        .apply_receipt_body(&request_receipt, now_ms())?;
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
    let decision_receipt = FriendRequestClientV2::new()
        .send(
            node_b_router.endpoint(),
            node_a_router.endpoint().addr(),
            &FriendControlBodyV2::Decision(accepted.decision),
        )
        .await?;
    verify_receipt_for_manifest(&decision_receipt.receipt, &node_a.proof.manifest)?;
    node_b_app
        .deliveries()
        .apply_receipt_body(&decision_receipt, now_ms())?;
    require(
        pending_count(&node_b_app)? == 0,
        "node B decision outbox remained pending",
    )?;

    let authored_packet = node_a_app.friend_packet_authoring().enqueue(
        Arc::clone(&node_a_device),
        node_a_proof.clone(),
        node_b_account,
        ContentTypeV1::new("application/octet-stream".to_owned())?,
        b"phase-06 direct spike bytes",
        now_ms(),
        &mut entropy,
    )?;
    let packet_id = authored_packet.packet.packet.packet_id;
    let retry = DeliveryRetryRuntime::spawn(
        Arc::clone(&node_a_app),
        node_a_router.endpoint().clone(),
        DeliveryRetryRuntimeConfig::new(Duration::from_secs(3_600), 10, RetryPolicy::new(1, 1)?)?,
    )?;
    retry
        .upsert_route(DeliveryRetryRoute::new(
            &node_a_app,
            node_a_account,
            node_b_account,
            node_b_router.endpoint().addr(),
            node_a_proof,
        )?)
        .await?;
    let delivery_report = retry.flush_now(now_ms()).await?;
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
    node_a_router.shutdown().await?;
    node_b_router.shutdown().await?;

    println!("node_a_account={}", hex_account(node_a_account));
    println!("node_b_account={}", hex_account(node_b_account));
    println!("friend_request_received=true");
    println!("friend_request_receipt_verified=true");
    println!("friend_decision_accepted=true");
    println!("friend_decision_receipt_verified=true");
    println!("generic_packet_delivered=true");
    println!("generic_packet_receipt_verified=true");
    println!("node_a_contact=accepted");
    println!("node_b_contact=accepted");
    println!("node_a_pending_outbox=0");
    println!("node_b_pending_outbox=0");
    println!("routers_shutdown=true");
    Ok(())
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
    app.rebuild_account_view_v2(account.root.account_id())?;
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
        .account_views_v2()
        .load_current_checkpoint(local)?
        .ok_or_else(|| io::Error::other("account checkpoint missing"))?;
    Ok(checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| contact.peer_account == peer && contact.state == ContactStateV2::ACCEPTED))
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
