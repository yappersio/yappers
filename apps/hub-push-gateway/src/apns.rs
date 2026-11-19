//! APNs over HTTP/2 with a provider token: an alert push for a message, a
//! PushKit VoIP push for a call (the app reports every one to CallKit). A
//! per-wake route tag rides along as `t`; the alert collapse id is constant,
//! so Apple cannot link a device's accounts by their wakes.

use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

use data_encoding::HEXLOWER;
use hub_core::push::{
    PUSH_WAKE_NONCE_BYTES, PushRegistrationPlain, PushWakeClass, PushWakeResult, push_wake_tag_hex,
};
use tokio::sync::Mutex;

use crate::{
    jwt::Es256Key,
    providers::{is_sandbox, push_target},
};

const PRODUCTION_URL: &str = "https://api.push.apple.com";
const SANDBOX_URL: &str = "https://api.sandbox.push.apple.com";
/// Apple takes a provider token between 20 and 60 minutes old. Its age is
/// counted on the monotonic clock, so a wall clock stepped back never keeps
/// an old token in use (L12).
const TOKEN_LIFETIME: Duration = Duration::from_secs(40 * 60);

/// The provider token in use and when it was signed (monotonic).
struct ProviderToken {
    value: String,
    signed: Instant,
}

pub struct ApnsConfig {
    pub key_id: String,
    pub team_id: String,
    pub bundle_id: String,
    /// Replaces both of Apple's hosts, for tests.
    pub base_url: Option<String>,
}

pub struct Apns {
    config: ApnsConfig,
    key: Es256Key,
    http: reqwest::Client,
    token: Mutex<Option<ProviderToken>>,
}

/// One request to APNs, before it is sent.
#[derive(Debug, PartialEq, Eq)]
pub struct ApnsRequest {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: serde_json::Value,
}

/// The request waking `registration` for `class`; `None` for a call to a
/// device without a VoIP token, which goes as a message.
pub fn build_request(
    config: &ApnsConfig,
    registration: &PushRegistrationPlain,
    class: PushWakeClass,
    now: SystemTime,
    nonce: &[u8; PUSH_WAKE_NONCE_BYTES],
) -> ApnsRequest {
    let base = config
        .base_url
        .as_deref()
        .unwrap_or(if is_sandbox(registration) {
            SANDBOX_URL
        } else {
            PRODUCTION_URL
        });
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    // The same choice of token the device's rate counts.
    let target = push_target(registration, class);
    let token = HEXLOWER.encode(target.token);
    let route_tag = registration
        .ext
        .route_key
        .as_ref()
        .map(|key| push_wake_tag_hex(key, nonce));
    match target.class {
        PushWakeClass::CALL => {
            let mut body = serde_json::json!({ "w": 2 });
            if let Some(route_tag) = route_tag {
                body["t"] = route_tag.into();
            }
            ApnsRequest {
                url: format!("{base}/3/device/{token}"),
                headers: vec![
                    ("apns-push-type", "voip".to_owned()),
                    ("apns-topic", format!("{}.voip", config.bundle_id)),
                    ("apns-priority", "10".to_owned()),
                    ("apns-expiration", "0".to_owned()),
                ],
                body,
            }
        }
        _ => {
            let mut body = serde_json::json!({
                "aps": {
                    "alert": { "loc-key": "WAKE_MESSAGE" },
                    "sound": "default",
                    "mutable-content": 1,
                    "content-available": 1,
                    "thread-id": "wake",
                },
                "w": 1,
            });
            if let Some(route_tag) = route_tag {
                body["t"] = route_tag.into();
            }
            ApnsRequest {
                url: format!("{base}/3/device/{token}"),
                headers: vec![
                    ("apns-push-type", "alert".to_owned()),
                    ("apns-topic", config.bundle_id.clone()),
                    ("apns-priority", "10".to_owned()),
                    ("apns-expiration", (now_secs + 3_600).to_string()),
                    ("apns-collapse-id", "wake".to_owned()),
                ],
                body,
            }
        }
    }
}

/// What APNs' answer means for the registration. Only an answer about the
/// device token itself is `GONE`; a fault of the gateway's own key, team,
/// topic or request (`InvalidProviderToken`, `BadTopic`, `TopicDisallowed`,
/// `DeviceTokenNotForTopic` from a wrong bundle id, ...) is `RETRY`, so one
/// configuration error never makes mailboxes forget every registration.
pub fn result_of(status: u16, reason: Option<&str>) -> PushWakeResult {
    match (status, reason) {
        (200, _) => PushWakeResult::SENT,
        (410, _) | (400, Some("BadDeviceToken" | "Unregistered")) => PushWakeResult::GONE,
        (429, _) => PushWakeResult::RATE_LIMITED,
        _ => PushWakeResult::RETRY,
    }
}

impl Apns {
    pub fn new(config: ApnsConfig, key_pem: &str) -> Result<Self, String> {
        Ok(Self {
            key: Es256Key::from_pem(key_pem).map_err(|error| format!("APNs key: {error}"))?,
            http: crate::providers::http_client(&[b"h2"], true)?,
            config,
            token: Mutex::new(None),
        })
    }

    /// The token to send with. `refused` names a token APNs called expired:
    /// it is replaced once, however many pushes saw it refused at the same
    /// time, since the first renewal leaves a different token for the rest.
    async fn provider_token(&self, refused: Option<&str>) -> Option<String> {
        let mut token = self.token.lock().await;
        let now = Instant::now();
        if let Some(current) = token.as_ref()
            && refused != Some(current.value.as_str())
            && now.saturating_duration_since(current.signed) < TOKEN_LIFETIME
        {
            return Some(current.value.clone());
        }
        let iat = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        let value = self
            .key
            .sign(
                &serde_json::json!({ "alg": "ES256", "kid": self.config.key_id }),
                &serde_json::json!({ "iss": self.config.team_id, "iat": iat }),
            )
            .ok()?;
        *token = Some(ProviderToken {
            value: value.clone(),
            signed: now,
        });
        Some(value)
    }

    pub async fn push(
        &self,
        registration: &PushRegistrationPlain,
        class: PushWakeClass,
    ) -> PushWakeResult {
        let request = build_request(
            &self.config,
            registration,
            class,
            SystemTime::now(),
            &crate::providers::wake_nonce(),
        );
        // A refused provider token is renewed once.
        let mut refused: Option<String> = None;
        for renew in [false, true] {
            let Some(token) = self.provider_token(refused.as_deref()).await else {
                eprintln!("push: apns wake not sent: no provider token");
                return PushWakeResult::RETRY;
            };
            let mut builder = self
                .http
                .post(&request.url)
                .bearer_auth(&token)
                .json(&request.body);
            for (name, value) in &request.headers {
                builder = builder.header(*name, value);
            }
            let Ok(response) = builder.send().await else {
                eprintln!("push: apns wake not sent: request failed");
                return PushWakeResult::RETRY;
            };
            let status = response.status().as_u16();
            let reason = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|body| body["reason"].as_str().map(str::to_owned));
            if status == 403 && reason.as_deref() == Some("ExpiredProviderToken") && !renew {
                refused = Some(token);
                continue;
            }
            // Status and Apple's reason only: never the token (m12).
            eprintln!(
                "push: apns status={status} reason={} class={}",
                reason.as_deref().unwrap_or("-"),
                class.0
            );
            return result_of(status, reason.as_deref());
        }
        PushWakeResult::RETRY
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedBytes,
        push::{PushEnvironment, PushPlatform, PushRegistrationPlainExt},
        wire::WireVersion,
    };

    use super::*;

    fn config() -> ApnsConfig {
        ApnsConfig {
            key_id: "KEY1234567".to_owned(),
            team_id: "TEAM123456".to_owned(),
            bundle_id: "io.yappers.app".to_owned(),
            base_url: None,
        }
    }

    fn registration(environment: PushEnvironment) -> PushRegistrationPlain {
        PushRegistrationPlain {
            version: WireVersion::new(),
            platform: PushPlatform::APNS,
            environment,
            token: BoundedBytes::new(vec![0xab; 32]).unwrap(),
            voip_token: Some(BoundedBytes::new(vec![0xcd; 32]).unwrap()),
            created_at_ms: 0,
            ext: PushRegistrationPlainExt::default(),
        }
    }

    #[test]
    fn a_message_is_an_alert_and_a_call_a_voip_push() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let nonce = [0x11; PUSH_WAKE_NONCE_BYTES];
        let message = build_request(
            &config(),
            &registration(PushEnvironment::PRODUCTION),
            PushWakeClass::MESSAGE,
            now,
            &nonce,
        );
        assert_eq!(
            message.url,
            format!("https://api.push.apple.com/3/device/{}", "ab".repeat(32))
        );
        assert!(
            message
                .headers
                .contains(&("apns-push-type", "alert".to_owned()))
        );
        assert!(
            message
                .headers
                .contains(&("apns-topic", "io.yappers.app".to_owned()))
        );
        assert!(
            message
                .headers
                .contains(&("apns-expiration", "1700003600".to_owned()))
        );
        assert_eq!(message.body["aps"]["mutable-content"], 1);
        assert_eq!(message.body["aps"]["content-available"], 1);
        assert_eq!(message.body["aps"]["sound"], "default");
        assert_eq!(message.body["aps"]["alert"]["loc-key"], "WAKE_MESSAGE");

        let call = build_request(
            &config(),
            &registration(PushEnvironment::SANDBOX),
            PushWakeClass::CALL,
            now,
            &nonce,
        );
        assert_eq!(
            call.url,
            format!(
                "https://api.sandbox.push.apple.com/3/device/{}",
                "cd".repeat(32)
            )
        );
        assert!(
            call.headers
                .contains(&("apns-push-type", "voip".to_owned()))
        );
        assert!(
            call.headers
                .contains(&("apns-topic", "io.yappers.app.voip".to_owned()))
        );
        assert_eq!(call.body, serde_json::json!({ "w": 2 }));
    }

    /// A per-wake tag names one registration without repeating itself at the
    /// provider, and the alert collapse id stays constant across registrations.
    #[test]
    fn a_per_wake_tag_changes_every_time_and_the_collapse_id_is_constant() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut tagged = registration(PushEnvironment::PRODUCTION);
        let route_key = [0xab; hub_core::push::PUSH_ROUTE_KEY_BYTES];
        tagged.ext.route_key = Some(route_key);

        let first_nonce = [0x11; PUSH_WAKE_NONCE_BYTES];
        let second_nonce = [0x22; PUSH_WAKE_NONCE_BYTES];
        let first = build_request(
            &config(),
            &tagged,
            PushWakeClass::MESSAGE,
            now,
            &first_nonce,
        );
        let second = build_request(
            &config(),
            &tagged,
            PushWakeClass::MESSAGE,
            now,
            &second_nonce,
        );
        assert_eq!(
            first.body["t"],
            hub_core::push::push_wake_tag_hex(&route_key, &first_nonce)
        );
        let first_tag = hub_core::push::parse_push_wake_tag(first.body["t"].as_str().unwrap())
            .unwrap()
            .1;
        let second_tag = hub_core::push::parse_push_wake_tag(second.body["t"].as_str().unwrap())
            .unwrap()
            .1;
        assert_ne!(first_tag, second_tag, "a stable tag would link the wakes");
        for request in [&first, &second] {
            assert!(
                request
                    .headers
                    .contains(&("apns-collapse-id", "wake".to_owned()))
            );
            assert!(!request.headers.iter().any(|(name, value)| {
                *name == "apns-collapse-id" && value.starts_with("wake-")
            }));
        }

        let call = build_request(&config(), &tagged, PushWakeClass::CALL, now, &first_nonce);
        assert_eq!(
            call.body["t"],
            hub_core::push::push_wake_tag_hex(&route_key, &first_nonce)
        );
        assert!(
            !call
                .headers
                .iter()
                .any(|(name, _)| *name == "apns-collapse-id")
        );
    }

    fn apns() -> Apns {
        Apns::new(config(), &crate::jwt::test_keys::p8_pem()).unwrap()
    }

    /// L12: the token's age is monotonic, so a wall clock stepped back keeps
    /// no token past its lifetime.
    #[tokio::test(start_paused = true)]
    async fn a_provider_token_is_renewed_by_its_monotonic_age() {
        let apns = apns();
        let first = apns.provider_token(None).await.unwrap();
        tokio::time::advance(TOKEN_LIFETIME - Duration::from_secs(1)).await;
        assert_eq!(apns.provider_token(None).await.unwrap(), first);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_ne!(apns.provider_token(None).await.unwrap(), first);
    }

    /// L12: pushes that saw one token refused together renew it once.
    #[tokio::test(start_paused = true)]
    async fn a_refused_token_is_renewed_once_for_every_push_that_saw_it() {
        let apns = apns();
        let refused = apns.provider_token(None).await.unwrap();
        let renewed = apns.provider_token(Some(&refused)).await.unwrap();
        assert_ne!(renewed, refused);
        for _ in 0..8 {
            assert_eq!(apns.provider_token(Some(&refused)).await.unwrap(), renewed);
        }
    }

    #[test]
    fn apns_answers_map_to_wake_results() {
        assert_eq!(result_of(200, None), PushWakeResult::SENT);
        assert_eq!(result_of(410, Some("Unregistered")), PushWakeResult::GONE);
        assert_eq!(result_of(400, Some("BadDeviceToken")), PushWakeResult::GONE);
        assert_eq!(result_of(429, None), PushWakeResult::RATE_LIMITED);
        assert_eq!(result_of(503, None), PushWakeResult::RETRY);
    }

    /// The gateway's own key, team, topic or request faults never answer
    /// `GONE` or `REJECTED`, which make the mailbox forget the registration.
    #[test]
    fn apns_credential_and_config_faults_are_retried() {
        for (status, reason) in [
            (403, Some("InvalidProviderToken")),
            (403, Some("ExpiredProviderToken")),
            (403, Some("MissingProviderToken")),
            (400, Some("BadTopic")),
            (400, Some("TopicDisallowed")),
            (400, Some("MissingTopic")),
            (400, Some("DeviceTokenNotForTopic")),
            (403, Some("BadCertificate")),
            (400, Some("PayloadEmpty")),
            (413, Some("PayloadTooLarge")),
            (405, None),
        ] {
            assert_eq!(
                result_of(status, reason),
                PushWakeResult::RETRY,
                "{status} {reason:?}"
            );
        }
    }
}
