//! The mailbox's side of the push gateway: `POST /v1/introduce`, the store's
//! signed service description, which lets the gateway take its wakes; and
//! `POST /v1/wake`, a batch of wakes signed by the mailbox's endpoint key,
//! answered with what the gateway did with each.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    push::{
        PushWake, PushWakeBatchBody, PushWakeBatchBodyExt, PushWakeBatchResponse, PushWakeResult,
        SignedPushWakeBatch,
    },
    wire::{Ed25519Signature, WireVersion},
};

/// How long one batch may take, the connection included.
/// Longer than the gateway works on one batch (10 s): giving up sooner sends all of it again.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
/// The longest `Retry-After` the mailbox honours, and the wait it takes for a
/// `429` without one.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(30);
/// How long before its description expires the store introduces itself
/// again: inside the service's own five-minute descriptor refresh margin, so
/// the description it sends is the renewed one.
const REINTRODUCE_BEFORE_EXPIRY_MS: u64 = 120_000;
/// How long a failed introduction waits before the next try. A gateway that
/// pins this mailbox serves it without one.
const INTRODUCE_RETRY_MS: u64 = 60_000;
pub(crate) const CONTENT_TYPE: &str = "application/x-hub-postcard";
/// The largest answer the mailbox reads: a canonical wake batch response.
/// Reading stops one byte past it (review F4), so a gateway can never make the
/// mailbox hold more than this in memory.
const MAX_RESPONSE_BYTES: usize = PushWakeBatchResponse::MAX_BODY_BYTES;

fn system_now_ms() -> Option<u64> {
    hub_core::time::unix_now_ms().ok()
}

/// Why a batch got no per-wake answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchError {
    /// The gateway did not answer, or failed: worth a later retry.
    Retry,
    /// The gateway asks the mailbox to wait this long.
    RateLimited(Duration),
    /// The gateway refused the batch itself: retrying it would not help.
    Refused,
    /// The gateway does not know this store yet: introduce it, then retry.
    Unintroduced,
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
    introduce_url: reqwest::Url,
    signer: iroh::SecretKey,
    /// Unix milliseconds at which the store next introduces itself; zero
    /// when it has to before its next batch.
    next_introduction_ms: AtomicU64,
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
        let introduce_url = base
            .join("v1/introduce")
            .map_err(|error| format!("{base}: {error}"))?;
        let tls = hub_net::endpoint::web_tls_client_config()
            .map_err(|error| format!("push gateway TLS: {error}"))?;
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| format!("push gateway client: {error}"))?;
        Ok(Self {
            http,
            url,
            introduce_url,
            signer,
            next_introduction_ms: AtomicU64::new(0),
        })
    }

    /// Whether the store should introduce itself before its next batch.
    pub(crate) fn introduction_due(&self) -> bool {
        system_now_ms().is_some_and(|now| now >= self.next_introduction_ms.load(Ordering::Relaxed))
    }

    /// The store's canonical Describe answer in an introduction envelope
    /// this mailbox's endpoint key signs, so only it can introduce itself.
    fn signed_introduction(&self, description: &[u8]) -> Option<Vec<u8>> {
        let mut nonce = [0_u8; 16];
        getrandom::fill(&mut nonce).ok()?;
        let introduction = hub_crypto::push::PushIntroduction {
            endpoint: IrohEndpointId::from_bytes(*self.signer.public().as_bytes()),
            issued_at_ms: system_now_ms()?,
            nonce,
            description,
        };
        let signature = self
            .signer
            .sign(&hub_crypto::push::push_introduction_signing_message(
                introduction.endpoint,
                introduction.issued_at_ms,
                nonce,
                description,
            ));
        Some(hub_crypto::push::encode_push_introduction(
            introduction,
            Ed25519Signature::from_bytes(signature.to_bytes()),
        ))
    }

    /// Sends the store's canonical Describe answer, whose descriptor expires
    /// at `expires_at_ms`. A failure waits a minute before the next try.
    pub(crate) async fn introduce(&self, description: &[u8], expires_at_ms: u64) -> bool {
        let introduced = match self.signed_introduction(description) {
            Some(body) => self
                .http
                .post(self.introduce_url.clone())
                .header(reqwest::header::CONTENT_TYPE, CONTENT_TYPE)
                .body(body)
                .send()
                .await
                .is_ok_and(|response| response.status().is_success()),
            None => false,
        };
        let now = system_now_ms().unwrap_or(0);
        let next = if introduced {
            expires_at_ms.saturating_sub(REINTRODUCE_BEFORE_EXPIRY_MS)
        } else {
            now.saturating_add(INTRODUCE_RETRY_MS)
        };
        self.next_introduction_ms.store(next, Ordering::Relaxed);
        introduced
    }

    fn signed_batch(&self, wakes: Vec<PushWake>) -> Option<Vec<u8>> {
        let mut nonce = [0_u8; 16];
        getrandom::fill(&mut nonce).ok()?;
        let body = PushWakeBatchBody {
            version: WireVersion::new(),
            mailbox_endpoint_id: IrohEndpointId::from_bytes(*self.signer.public().as_bytes()),
            issued_at_ms: system_now_ms()?,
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
        if status == reqwest::StatusCode::UNAUTHORIZED {
            self.next_introduction_ms.store(0, Ordering::Relaxed);
            return Err(BatchError::Unintroduced);
        }
        if !status.is_success() {
            return Err(BatchError::Refused);
        }
        let bytes = read_bounded(response, MAX_RESPONSE_BYTES).await?;
        let answer: PushWakeBatchResponse =
            decode_canonical_body(&bytes).map_err(|_| BatchError::Refused)?;
        let results = answer.results.into_inner();
        if results.len() != count {
            return Err(BatchError::Refused);
        }
        Ok(results)
    }
}

/// `response`'s body, refused once it is past `limit`: at once by its declared
/// length, else after at most `limit + 1` bytes of it.
async fn read_bounded(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, BatchError> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(BatchError::Refused);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| BatchError::Retry)? {
        if body.len() + chunk.len() > limit {
            return Err(BatchError::Refused);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A raw HTTP server answering every connection with `head` then, while
    /// the client reads, `chunk` again and again (or once with `repeat` off).
    async fn serve(head: String, chunk: Vec<u8>, repeat: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let head = head.clone();
                let chunk = chunk.clone();
                tokio::spawn(async move {
                    let mut request = [0_u8; 4096];
                    let _ = stream.read(&mut request).await;
                    if stream.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    loop {
                        if stream.write_all(&chunk).await.is_err() || !repeat {
                            return;
                        }
                    }
                });
            }
        });
        url
    }

    fn sealed_wake() -> PushWake {
        PushWake {
            class: hub_core::push::PushWakeClass::MESSAGE,
            registration: hub_core::push::SealedPushRegistration {
                version: WireVersion::new(),
                gateway_key_id: hub_core::push::PushGatewayKeyId([1; 8]),
                hpke_enc: [2; 32],
                ciphertext: BoundedBytes::new(vec![
                    3;
                    hub_core::push::SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES
                ])
                .unwrap(),
                ext: hub_core::push::SealedPushRegistrationExt::default(),
            },
        }
    }

    async fn answer_of(url: &str) -> Result<Vec<PushWakeResult>, BatchError> {
        let client = GatewayClient::new(url, iroh::SecretKey::from_bytes(&[7; 32])).unwrap();
        tokio::time::timeout(Duration::from_secs(10), client.send(vec![sealed_wake()]))
            .await
            .expect("an oversized answer ends the read at once")
    }

    /// review F4: an answer declaring one byte past the limit is refused
    /// before its body is read.
    #[tokio::test]
    async fn a_declared_oversized_answer_is_refused() {
        let length = MAX_RESPONSE_BYTES + 1;
        let url = serve(
            format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"),
            vec![0; length],
            false,
        )
        .await;
        assert_eq!(answer_of(&url).await, Err(BatchError::Refused));
    }

    /// review F4: an endless chunked answer is cut one byte past the limit.
    #[tokio::test]
    async fn an_endless_chunked_answer_is_cut_at_the_limit() {
        let mut chunk = b"100\r\n".to_vec();
        chunk.extend_from_slice(&[0; 256]);
        chunk.extend_from_slice(b"\r\n");
        let url = serve(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_owned(),
            chunk,
            true,
        )
        .await;
        assert_eq!(answer_of(&url).await, Err(BatchError::Refused));
    }

    /// A gateway that does not know the store answers 401: the batch waits
    /// for a retry and the store introduces itself first; a failed
    /// introduction waits a minute.
    #[tokio::test]
    async fn an_unknown_store_answer_asks_for_an_introduction() {
        let url = serve(
            "HTTP/1.1 401 Unauthorized
Content-Length: 0

"
            .to_owned(),
            Vec::new(),
            false,
        )
        .await;
        let client = GatewayClient::new(&url, iroh::SecretKey::from_bytes(&[7; 32])).unwrap();
        client
            .next_introduction_ms
            .store(u64::MAX, Ordering::Relaxed);
        assert!(!client.introduction_due());
        assert_eq!(
            client.send(vec![sealed_wake()]).await,
            Err(BatchError::Unintroduced)
        );
        assert!(client.introduction_due());
        assert!(!client.introduce(&[1], u64::MAX).await);
        assert!(!client.introduction_due());
    }
}
