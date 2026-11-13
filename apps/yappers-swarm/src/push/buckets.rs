//! Signed HTTP requests against the real router and a recording-only provider.
use super::RecordingGateway;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    push::*,
    wire::{Ed25519Signature, WireVersion, X25519PublicKey},
};
use hub_crypto::{
    OsEntropy,
    push::{push_wake_batch_signing_message, seal_push_registration},
};
use serde_json::{Value, json};

pub async fn run() -> Result<Value, String> {
    // Refuse before creating keys, tokens, a listener or registration ciphertext.
    if std::env::var("HUB_SWARM_MAILBOX_MODE").as_deref() != Ok("local") {
        return Err("synthetic_push_local_only".into());
    }
    let allowed = iroh::SecretKey::from_bytes(&[91; 32]);
    let fresh_allowed = iroh::SecretKey::from_bytes(&[92; 32]);
    let allowlist = [&allowed, &fresh_allowed].map(|signer| {
        (
            IrohEndpointId::from_bytes(*signer.public().as_bytes()),
            hub_push_gateway::MailboxRate {
                per_second: 100,
                burst: 100,
            },
        )
    });
    let limits = hub_push_gateway::LimitsSection {
        unknown_mailboxes: true,
        message_spacing_ms: 60_000,
        unknown_mailbox_per_day: 1,
        ..Default::default()
    };
    let gateway = RecordingGateway::with_limits(limits, &allowlist, Some(4)).await?;
    let mut failures = Vec::new();
    for (platform, token, environment) in [
        (PushPlatform::FCM, 1, PushEnvironment::SANDBOX),
        (PushPlatform::APNS, 2, PushEnvironment(42)),
    ] {
        let first = send(
            &gateway,
            &allowed,
            platform,
            token,
            PushEnvironment::PRODUCTION,
        )
        .await?;
        let alias = send(&gateway, &allowed, platform, token, environment).await?;
        if first != json!([PushWakeResult::SENT.0])
            || alias != json!([PushWakeResult::RATE_LIMITED.0])
        {
            failures.push(format!(
                "platform {} destination aliases: {first}, {alias}",
                platform.0
            ));
        }
    }
    for marker in 1..=4 {
        let signer = iroh::SecretKey::from_bytes(&[marker; 32]);
        let result = send(
            &gateway,
            &signer,
            PushPlatform::FCM,
            marker + 10,
            PushEnvironment::PRODUCTION,
        )
        .await?;
        if result != json!([PushWakeResult::SENT.0]) {
            return Err(format!("pressure not admitted: {result}"));
        }
    }
    let overflow = send(
        &gateway,
        &iroh::SecretKey::from_bytes(&[5; 32]),
        PushPlatform::FCM,
        20,
        PushEnvironment::PRODUCTION,
    )
    .await?;
    if overflow != json!(429) {
        return Err(format!("unknown table was not full: {overflow}"));
    }
    let trusted = send(
        &gateway,
        &fresh_allowed,
        PushPlatform::FCM,
        21,
        PushEnvironment::PRODUCTION,
    )
    .await?;
    if trusted != json!([PushWakeResult::SENT.0]) {
        return Err(format!("allowlisted mailbox starved: {trusted}"));
    }
    if !failures.is_empty() {
        return Err(failures.join("; "));
    }
    Ok(json!({"aliasesShareBucket":true,"unknownTableFull":true,"allowlistedDelivered":true}))
}

async fn send(
    gateway: &RecordingGateway,
    signer: &iroh::SecretKey,
    platform: PushPlatform,
    token: u8,
    environment: PushEnvironment,
) -> Result<Value, String> {
    let mailbox = IrohEndpointId::from_bytes(*signer.public().as_bytes());
    let plain = PushRegistrationPlain {
        version: WireVersion::new(),
        platform,
        environment,
        token: BoundedBytes::new(vec![
            token;
            if platform == PushPlatform::APNS {
                32
            } else {
                40
            }
        ])
        .map_err(|e| e.to_string())?,
        voip_token: None,
        created_at_ms: crate::now_ms(),
        ext: Default::default(),
    };
    let registration = seal_push_registration(
        X25519PublicKey::from_bytes(gateway.key),
        mailbox,
        &plain,
        &mut OsEntropy,
    )
    .map_err(|e| e.to_string())?;
    let mut nonce = [0; 16];
    hub_crypto::EntropySource::fill(&mut OsEntropy, &mut nonce).map_err(|e| e.to_string())?;
    let body = encode_canonical_body(&PushWakeBatchBody {
        version: WireVersion::new(),
        mailbox_endpoint_id: mailbox,
        issued_at_ms: crate::now_ms(),
        nonce,
        wakes: BoundedVec::new(vec![PushWake {
            class: PushWakeClass::MESSAGE,
            registration,
        }])
        .map_err(|e| e.to_string())?,
        ext: Default::default(),
    })
    .map_err(|e| e.to_string())?;
    let signature = signer.sign(&push_wake_batch_signing_message(&body));
    let signed = encode_canonical_body(&SignedPushWakeBatch {
        version: WireVersion::new(),
        body: BoundedBytes::new(body).map_err(|e| e.to_string())?,
        signature: Ed25519Signature::from_bytes(signature.to_bytes()),
    })
    .map_err(|e| e.to_string())?;
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/wake", gateway.address))
        .timeout(std::time::Duration::from_secs(5))
        .body(signed)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if response.status().as_u16() != 200 {
        return Ok(json!(response.status().as_u16()));
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    let result: PushWakeBatchResponse = decode_canonical_body(&bytes).map_err(|e| e.to_string())?;
    Ok(json!(
        result
            .results
            .as_slice()
            .iter()
            .map(|r| r.0)
            .collect::<Vec<_>>()
    ))
}
