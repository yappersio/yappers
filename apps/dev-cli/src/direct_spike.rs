//! Two real fresh accounts exercise direct friendship, packet receipts and reliable streams.
//! The local dedicated host supplies independently pinned current signup and durable request custody.
mod stream;

use hub_app::{FriendPacketIngress, FriendRequestIngress, HubApp, LocalDeviceNode};
use hub_core::{
    codec::CanonicalBytes, friend::FriendDisplayName, mailbox::ids::StoreId, wire::ContentType,
};
use hub_crypto::OsEntropy;
use hub_mailbox::hosting::{HostIdentity, HostedService, ServeOptions};
use hub_net::{
    EndpointMode, FriendPacketHandler, FriendRequestHandler, HubProtocol, HubRouterBuilder,
    mailbox_catalog::MailboxCatalog, mailbox_probe::StorePin,
};
use std::{error::Error, fs, io, path::Path, sync::Arc};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

pub async fn run(data_root: &Path) -> Result<()> {
    prepare_node_dir(data_root)?;
    let identity = Arc::new(HostIdentity::open(
        &data_root.join("mailbox"),
        StoreId::from_bytes([97; 16]),
    )?);
    let host = HostedService::start(
        Arc::clone(&identity),
        ServeOptions {
            mode: EndpointMode::LocalOnly,
            ..ServeOptions::default()
        },
    )
    .await?;
    let catalog = MailboxCatalog::from_configuration(vec![(
        StorePin::configured(identity.store_id(), host.service().service_key()),
        CanonicalBytes::from_value(&host.service().catalog_entry()?)?,
    )])?
    .catalog;
    let (a, a_node) = create(&data_root.join("node-a"), &host, catalog.clone()).await?;
    let (b, b_node) = create(&data_root.join("node-b"), &host, catalog).await?;
    let a_id = a_node.identity().account_id();
    let b_id = b_node.identity().account_id();
    let a_proof = a.current_manifest_proof(a_id)?;
    let b_proof = b.current_manifest_proof(b_id)?;
    let (send, received) = tokio::sync::oneshot::channel();
    let a_router = HubRouterBuilder::new(a_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(FriendRequestIngress::with_clock(
                Arc::clone(&a),
                a_node.shared_signing_device(),
                a_proof.clone(),
                now_ms,
            )?),
        )?
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FriendPacketIngress::with_clock(
                Arc::clone(&a),
                a_node.shared_signing_device(),
                a_proof.clone(),
                now_ms,
            )?),
        )?
        .spawn()?;
    let b_router = HubRouterBuilder::new(b_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(FriendRequestIngress::with_clock(
                Arc::clone(&b),
                b_node.shared_signing_device(),
                b_proof.clone(),
                now_ms,
            )?),
        )?
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FriendPacketIngress::with_clock(
                Arc::clone(&b),
                b_node.shared_signing_device(),
                b_proof.clone(),
                now_ms,
            )?),
        )?
        .accept_handler(
            HubProtocol::ByteStream,
            stream::receiver_handler(
                b_node.identity().iroh_endpoint_id(),
                Arc::clone(&b),
                b_id,
                b_node.shared_signing_device(),
                send,
            ),
        )?
        .spawn()?;
    let invite = b.current_friend_invite(b_node.shared_signing_device().as_ref(), "Node B")?;
    let retries = hub_app::DeliveryRetryRuntime::spawn(
        Arc::clone(&a),
        a_node.endpoint().clone(),
        a_node.shared_signing_device(),
        Vec::new(),
        hub_app::DeliveryRetryRuntimeConfig::default(),
    )?;
    let peer =
        hub_app::import_friend_invite_on_endpoint(&a, a_node.endpoint(), a_id, &invite).await?;
    let request = hub_app::send_friend_request(
        &a,
        &a_node,
        peer.imported().card(),
        FriendDisplayName::new("Node A".to_owned())?,
        None,
        now_ms(),
    )
    .await?;
    require(
        request.delivery_id.is_none() && request.packet_id.is_none(),
        "request acquired a packet identity",
    )?;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let intent = a.store().mailbox().request_intent(a_id, request.request_id.into_bytes())?;
            if intent.is_some_and(|intent| intent.destinations.as_slice().iter().any(|copy| {
                copy.decode().is_ok_and(|copy| copy.state == hub_core::mailbox::storage_types::client_request::RequestDeliveryState::COMMITTED)
            })) {
                return Ok::<(), Box<dyn Error + Send + Sync>>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }).await??;
    b.complete_incoming_controls(b_node.endpoint(), b_id, b_node.shared_signing_device())
        .await?;
    let accepted = hub_app::send_friend_accept(&b, &b_node, request.request_id, now_ms()).await?;
    require(
        accepted.path == hub_app::FriendDeliveryPath::DirectReceipt,
        "decision receipt was not verified",
    )?;
    let packet = hub_app::send_friend_packet(
        &a,
        &a_node,
        b_id,
        ContentType::new("application/octet-stream".to_owned())?,
        b"direct smoke bytes",
        now_ms(),
    )
    .await?;
    require(
        packet.path == hub_app::FriendDeliveryPath::DirectReceipt,
        "packet receipt was not verified",
    )?;
    stream::run(
        stream::StreamSpikeNode {
            app: Arc::clone(&a),
            account_id: a_id,
            device: a_node.shared_signing_device(),
            manifest_proof: a_proof,
            manifest_id: a.current_manifest_authority(a_id)?.manifest().manifest_id,
            endpoint: a_node.endpoint().clone(),
            destination: b_node.endpoint().addr(),
        },
        stream::StreamSpikeNode {
            app: Arc::clone(&b),
            account_id: b_id,
            device: b_node.shared_signing_device(),
            manifest_proof: b_proof,
            manifest_id: b.current_manifest_authority(b_id)?.manifest().manifest_id,
            endpoint: b_node.endpoint().clone(),
            destination: a_node.endpoint().addr(),
        },
        received,
        &mut OsEntropy,
    )
    .await?;
    retries.shutdown().await?;
    a_router.shutdown().await?;
    b_router.shutdown().await?;
    a_node.shutdown().await;
    b_node.shutdown().await;
    host.shutdown().await?;
    println!("friend_request_durable_custody=true");
    println!("friend_decision_receipt_verified=true");
    println!("generic_packet_receipt_verified=true");
    println!("reliable_stream_exact_bytes=true");
    println!("routers_shutdown=true");
    Ok(())
}

async fn create(
    path: &Path,
    host: &HostedService,
    catalog: MailboxCatalog,
) -> Result<(Arc<HubApp>, LocalDeviceNode)> {
    let app = Arc::new(HubApp::open(Some(path))?);
    app.configure_mailbox_catalog(catalog)?;
    app.create_account_platform_user(None).await?;
    let node = app
        .unlock_local_device_platform_user()
        .await?
        .bind(EndpointMode::LocalOnly)
        .await?;
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    lookup.add_endpoint_info(host.endpoint_addr());
    node.endpoint().address_lookup()?.add(lookup);
    let root = app.unlock_local_root_platform_user().await?;
    hub_app::mailbox::initial_setup::initialize(&app, &root, &node, now_ms()).await?;
    root.lock();
    let card = node.prepare_local_hub_card(&app, now_ms())?;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            node.publish_local_hub_card(&app, &card, now_ms()).await?;
            if app
                .store()
                .mailbox()
                .discovery_publication_confirmed(node.identity().account_id())?
            {
                return Ok::<(), Box<dyn Error + Send + Sync>>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await??;
    Ok((app, node))
}

fn prepare_node_dir(path: &Path) -> Result<()> {
    if path.exists() && fs::read_dir(path)?.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "smoke data directory must be fresh",
        )
        .into());
    }
    fs::create_dir_all(path)?;
    Ok(())
}
fn require(value: bool, message: &'static str) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(io::Error::other(message).into())
    }
}
fn now_ms() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}
