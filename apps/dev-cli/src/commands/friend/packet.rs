use std::{
    io::{self, IsTerminal, Read},
    path::PathBuf,
};

use hub_app::{FriendDeliveryPath, HubApp, retry_friend_deliveries, send_friend_packet};
use hub_core::{ids::AccountId, wire::ContentType};
use hub_net::EndpointMode;
use zeroize::Zeroizing;

use super::{FriendCommandError, delivery_path};
use crate::commands::{
    OutputMode, encode_id,
    hub_key::{current_time_ms, load_mailbox_route},
    write_json,
};

const MAX_PAYLOAD_INPUT_BYTES: u64 =
    (hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES.div_ceil(3) * 4 + 1) as u64;

pub(super) async fn send(
    peer_account_id: String,
    content_type: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let peer_account = parse_account_id(&peer_account_id)?;
    let encoded_payload = read_payload()?;
    let payload = data_encoding::BASE64URL_NOPAD
        .decode(encoded_payload.trim().as_bytes())
        .map_err(|_| FriendCommandError::InvalidPayloadBase64)?;
    let payload_bytes = payload.len();
    let content_type = ContentType::new(content_type)?;
    let route = load_mailbox_route(mailbox_config.as_deref())?;
    let app = HubApp::open(None)?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = current_time_ms()?;
        let local = node.prepare_local_hub_card(&app, &route, now_ms)?;
        node.publish_local_hub_card(&app, &route, &local, now_ms)
            .await?;
        send_friend_packet(&app, &node, peer_account, content_type, &payload, now_ms)
            .await
            .map_err(FriendCommandError::from)
    }
    .await;
    node.shutdown().await;
    let delivery = result?;
    let path = delivery_path(delivery.path);
    if output.is_json() {
        write_json(&serde_json::json!({
            "peer_account_id": encode_id(delivery.peer_account.as_bytes()),
            "delivery_id": encode_id(delivery.delivery_id.as_bytes()),
            "packet_id": encode_id(delivery.packet_id.as_bytes()),
            "payload_bytes": payload_bytes,
            "delivery_path": path,
            "receipt_verified": delivery.path == FriendDeliveryPath::DirectReceipt,
            "outbox_pending": delivery.path != FriendDeliveryPath::DirectReceipt,
        }))?;
    } else {
        println!(
            "peer_account_id={}",
            encode_id(delivery.peer_account.as_bytes())
        );
        println!("delivery_id={}", encode_id(delivery.delivery_id.as_bytes()));
        println!("packet_id={}", encode_id(delivery.packet_id.as_bytes()));
        println!("payload_bytes={payload_bytes}");
        println!("delivery_path={path}");
        println!(
            "receipt_verified={}",
            delivery.path == FriendDeliveryPath::DirectReceipt
        );
        println!(
            "outbox_pending={}",
            delivery.path != FriendDeliveryPath::DirectReceipt
        );
    }
    Ok(())
}

fn read_payload() -> Result<Zeroizing<String>, FriendCommandError> {
    let stdin = io::stdin();
    let input = if stdin.is_terminal() {
        Zeroizing::new(rpassword::prompt_password("Payload (base64url): ")?)
    } else {
        let mut input = Zeroizing::new(String::new());
        stdin
            .lock()
            .take(MAX_PAYLOAD_INPUT_BYTES + 1)
            .read_to_string(&mut input)?;
        input
    };
    if input.len() as u64 > MAX_PAYLOAD_INPUT_BYTES {
        return Err(FriendCommandError::PayloadTooLarge);
    }
    if input.trim().is_empty() {
        return Err(FriendCommandError::PayloadMissing);
    }
    Ok(input)
}

pub(super) async fn retry(
    peer_account_id: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let peer_account = parse_account_id(&peer_account_id)?;
    let route = load_mailbox_route(mailbox_config.as_deref())?;
    let app = HubApp::open(None)?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = current_time_ms()?;
        let local = node.prepare_local_hub_card(&app, &route, now_ms)?;
        node.publish_local_hub_card(&app, &route, &local, now_ms)
            .await?;
        retry_friend_deliveries(&app, &node, peer_account, now_ms)
            .await
            .map_err(FriendCommandError::from)
    }
    .await;
    node.shutdown().await;
    let report = result?;
    if output.is_json() {
        write_json(&serde_json::json!({
            "attempted": report.attempted,
            "delivered": report.delivered,
            "deferred": report.deferred,
            "unsupported": report.unsupported,
            "mailbox_acknowledged": report.mailbox_acknowledged,
            "mailbox_failed": report.mailbox_failed,
        }))?;
    } else {
        println!("attempted={}", report.attempted);
        println!("delivered={}", report.delivered);
        println!("deferred={}", report.deferred);
        println!("unsupported={}", report.unsupported);
        println!("mailbox_acknowledged={}", report.mailbox_acknowledged);
        println!("mailbox_failed={}", report.mailbox_failed);
    }
    Ok(())
}

pub(super) fn outbox(output: OutputMode) -> Result<(), FriendCommandError> {
    let app = HubApp::open(None)?;
    app.activate_local_account()?
        .ok_or(FriendCommandError::AccountNotInitialized)?;
    let deliveries = app.store().outbox().pending_due(u64::MAX, 100)?;
    let values = deliveries
        .iter()
        .map(|delivery| {
            serde_json::json!({
                "delivery_id": encode_id(delivery.envelope.delivery_id.as_bytes()),
                "packet_id": encode_id(delivery.envelope.packet_id.as_bytes()),
                "peer_account_id": encode_id(delivery.envelope.to_account.as_bytes()),
                "kind": packet_kind(delivery.envelope.kind),
                "content_type": delivery.envelope.content_type.as_str(),
                "ciphertext_bytes": delivery.envelope.ciphertext.as_slice().len(),
                "attempt_count": delivery.attempt_count,
                "next_retry_at_ms": delivery.next_retry_at_ms,
                "mailbox_submission_acknowledged": delivery.mailbox_copy.is_some(),
            })
        })
        .collect::<Vec<_>>();
    if output.is_json() {
        write_json(&serde_json::json!({"pending_count": values.len(), "deliveries": values}))?;
    } else {
        println!("pending_count={}", values.len());
        for value in values {
            println!("{}", serde_json::to_string(&value)?);
        }
    }
    Ok(())
}

fn parse_account_id(value: &str) -> Result<AccountId, FriendCommandError> {
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| FriendCommandError::InvalidAccountId)?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| FriendCommandError::InvalidAccountId)?;
    Ok(AccountId::from_bytes(bytes))
}

fn packet_kind(kind: hub_core::wire::PacketKind) -> &'static str {
    if kind == hub_core::wire::PacketKind::GENERIC {
        "generic"
    } else if kind == hub_core::wire::PacketKind::FRIEND_REQUEST {
        "friend_request"
    } else if kind == hub_core::wire::PacketKind::FRIEND_DECISION {
        "friend_decision"
    } else {
        "unknown"
    }
}
