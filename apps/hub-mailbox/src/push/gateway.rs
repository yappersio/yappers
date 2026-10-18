//! The mailbox's side of the push gateway's one call, `POST /v1/wake`: a
//! batch of wakes signed by the mailbox's endpoint key, answered with what the
//! gateway did with each.

use std::time::Duration;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    push::{
        PushWake, PushWakeBatchBody, PushWakeBatchBodyExt, PushWakeBatchResponse, PushWakeResult,
        SignedPushWakeBatch,
    },
    wire::{Ed25519Signature, WireVersion},
};

/// How long one batch may take, the connection included.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest `Retry-After` the mailbox honours, and the wait it takes for a
/// `429` without one.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(30);
pub(crate) const CONTENT_TYPE: &str = "application/x-hub-postcard";

/// Why a batch got no per-wake answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchError {
    /// The gateway did not answer, or failed: worth a later retry.
    Retry,
    /// The gateway asks the mailbox to wait this long.
    RateLimited(Duration),
    /// The gateway refused the batch itself: retrying it would not help.
    Refused,
}

/// Where wakes go: the gateway, or a test's recorder.
pub(crate) trait WakeSink: Send + Sync + 'static {
    fn send(
        &self,
        wakes: Vec<PushWake>,
    ) -> impl Future<Output = Result<Vec<PushWakeResult>, BatchError>> + Send;
}

/// The gateway at one URL, called as this mailbox.
pub(crate) struct GatewayClient {
    http: reqwest::Client,
    url: reqwest::Url,
    signer: iroh::SecretKey,
}

impl std::fmt::Debug for GatewayClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GatewayClient")
            .field("url", &self.url.as_str())
            .finish_non_exhaustive()
    }
}

impl GatewayClient {
    /// The gateway at `base` (`https`, or `http` to a loopback address only),
    /// signing as `signer`.
    pub(crate) fn new(base: &str, signer: iroh::SecretKey) -> Result<Self, String> {
        let base = reqwest::Url::parse(base).map_err(|error| format!("{base}: {error}"))?;
        let loopback = match base.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(domain)) => domain == "localhost",
            None => false,
        };
        if base.scheme() != "https" && !(base.scheme() == "http" && loopback) {
            return Err(format!(
                "{base}: a push gateway is https, or http on a loopback address"
            ));
        }
        let url = base
            .join("v1/wake")
            .map_err(|error| format!("{base}: {error}"))?;
        let tls = hub_net::endpoint::web_tls_client_config()
            .map_err(|error| format!("push gateway TLS: {error}"))?;
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| format!("push gateway client: {error}"))?;
        Ok(Self { http, url, signer })
    }

    fn signed_batch(&self, wakes: Vec<PushWake>) -> Option<Vec<u8>> {
        let mut nonce = [0_u8; 16];
        getrandom::fill(&mut nonce).ok()?;
        let body = PushWakeBatchBody {
            version: WireVersion::new(),
            mailbox_endpoint_id: IrohEndpointId::from_bytes(*self.signer.public().as_bytes()),
            issued_at_ms: crate::protocol::system_now_ms()?,
            nonce,
            wakes: BoundedVec::new(wakes).ok()?,
            ext: PushWakeBatchBodyExt::default(),
        };
        let body = encode_canonical_body(&body).ok()?;
        let signature = self
            .signer
            .sign(&hub_crypto::push::push_wake_batch_signing_message(&body));
        encode_canonical_body(&SignedPushWakeBatch {
            version: WireVersion::new(),
            body: BoundedBytes::new(body).ok()?,
            signature: Ed25519Signature::from_bytes(signature.to_bytes()),
        })
        .ok()
    }
}

impl WakeSink for GatewayClient {
    async fn send(&self, wakes: Vec<PushWake>) -> Result<Vec<PushWakeResult>, BatchError> {
        let count = wakes.len();
        let Some(batch) = self.signed_batch(wakes) else {
            return Err(BatchError::Refused);
        };
        let response = self
            .http
            .post(self.url.clone())
            .header(reqwest::header::CONTENT_TYPE, CONTENT_TYPE)
            .body(batch)
            .send()
            .await
            .map_err(|_| BatchError::Retry)?;
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let wait = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok())
                .map_or(DEFAULT_RETRY_AFTER, Duration::from_secs)
                .min(MAX_RETRY_AFTER);
            return Err(BatchError::RateLimited(wait));
        }
        if status.is_server_error() {
            return Err(BatchError::Retry);
        }
        if !status.is_success() {
            return Err(BatchError::Refused);
        }
        let bytes = response.bytes().await.map_err(|_| BatchError::Retry)?;
        let answer: PushWakeBatchResponse =
            decode_canonical_body(&bytes).map_err(|_| BatchError::Refused)?;
        let results = answer.results.into_inner();
        if results.len() != count {
            return Err(BatchError::Refused);
        }
        Ok(results)
    }
}
