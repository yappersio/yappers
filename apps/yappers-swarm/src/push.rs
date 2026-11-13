//! A loopback-only real gateway with a recording provider. No provider credentials.
pub mod buckets;
use hub_core::push::{PushRegistrationPlain, PushWakeClass, PushWakeResult};
use hub_push_gateway::{PushFuture, Pusher};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
#[derive(Clone, Serialize, Deserialize)]
pub struct Capability {
    pub address: std::net::SocketAddr,
    pub key: [u8; 32],
    pub catalog_hash: String,
}
pub fn permitted(mode: &str, cap: &Capability, catalog: &[u8]) -> bool {
    mode == "local"
        && cap.address.ip().is_loopback()
        && cap.key != [0; 32]
        && cap.catalog_hash == crate::hex(&Sha256::digest(catalog))
}
#[derive(Default)]
pub struct Recorder {
    pub wakes: Mutex<Vec<(Vec<u8>, u8, bool)>>,
    pub retry_token: Mutex<Option<Vec<u8>>>,
}
impl Pusher for Recorder {
    fn push<'a>(
        &'a self,
        registration: &'a PushRegistrationPlain,
        class: PushWakeClass,
    ) -> PushFuture<'a> {
        let sent = {
            let mut retry = self
                .retry_token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if retry.as_deref() == Some(registration.token.as_slice()) {
                *retry = None;
                false
            } else {
                true
            }
        };
        self.wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((registration.token.as_slice().to_vec(), class.0, sent));
        Box::pin(async move {
            if sent {
                PushWakeResult::SENT
            } else {
                PushWakeResult::RETRY
            }
        })
    }
}
pub struct RecordingGateway {
    pub address: std::net::SocketAddr,
    pub key: [u8; 32],
    pub recorder: Arc<Recorder>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for RecordingGateway {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl RecordingGateway {
    pub async fn start() -> Result<Self, String> {
        // Swarm mailboxes are fresh keys, outside any allowlist.
        let limits = hub_push_gateway::LimitsSection {
            unknown_mailboxes: true,
            ..Default::default()
        };
        Self::with_limits(limits, &[], None).await
    }
    pub async fn with_limits(
        limits: hub_push_gateway::LimitsSection,
        mailboxes: &[(hub_core::ids::IrohEndpointId, hub_push_gateway::MailboxRate)],
        capacity: Option<usize>,
    ) -> Result<Self, String> {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let secret = hub_crypto::push::PushGatewaySecret::generate(&mut hub_crypto::OsEntropy)
            .map_err(|e| e.to_string())?;
        let key = *secret.public_key().as_bytes();
        let recorder = Arc::new(Recorder::default());
        let mut gateway =
            hub_push_gateway::Gateway::new(vec![secret], recorder.clone(), limits, mailboxes);
        if let Some(capacity) = capacity {
            gateway.swarm_mailbox_capacity(capacity);
        }
        let gateway = Arc::new(gateway);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, hub_push_gateway::router(gateway)).await;
        });
        Ok(Self {
            address,
            key,
            recorder,
            task,
        })
    }
    pub fn capability(&self, catalog: &[u8]) -> Capability {
        Capability {
            address: self.address,
            key: self.key,
            catalog_hash: crate::hex(&Sha256::digest(catalog)),
        }
    }
    pub fn attempts(&self, token: &[u8]) -> Vec<(u8, bool)> {
        self.recorder
            .wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(t, _, _)| t == token)
            .map(|(_, class, sent)| (*class, *sent))
            .collect()
    }
    pub fn count(&self, token: &[u8]) -> usize {
        self.recorder
            .wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(t, c, sent)| t == token && *c == PushWakeClass::MESSAGE.0 && *sent)
            .count()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn retry_is_scoped_to_the_rotated_token() {
        let recorder = Recorder::default();
        *recorder.retry_token.lock().unwrap() = Some(b"new".to_vec());
        let registration = |token: &[u8]| PushRegistrationPlain {
            version: hub_core::wire::WireVersion::new(),
            platform: hub_core::push::PushPlatform::FCM,
            environment: hub_core::push::PushEnvironment::SANDBOX,
            token: hub_core::bounded::BoundedBytes::new(token.to_vec()).unwrap(),
            voip_token: None,
            created_at_ms: 1,
            ext: Default::default(),
        };
        assert_eq!(
            recorder
                .push(&registration(b"old"), PushWakeClass::MESSAGE)
                .await,
            PushWakeResult::SENT
        );
        assert_eq!(
            recorder
                .push(&registration(b"new"), PushWakeClass::MESSAGE)
                .await,
            PushWakeResult::RETRY
        );
        assert_eq!(
            recorder
                .push(&registration(b"new"), PushWakeClass::MESSAGE)
                .await,
            PushWakeResult::SENT
        );
    }

    #[test]
    fn production_and_non_loopback_are_rejected_before_registration() {
        let mut cap = Capability {
            address: "127.0.0.1:10".parse().unwrap(),
            key: [1; 32],
            catalog_hash: crate::hex(&Sha256::digest(b"owned")),
        };
        assert!(permitted("local", &cap, b"owned"));
        assert!(!permitted("production", &cap, b"owned"));
        assert!(!permitted("file:other", &cap, b"owned"));
        assert!(!permitted("local", &cap, b"other"));
        cap.address = "192.0.2.1:10".parse().unwrap();
        assert!(!permitted("local", &cap, b"owned"));
    }
}
