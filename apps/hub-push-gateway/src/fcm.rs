//! FCM's HTTP v1 API with a service account: a high-priority data message,
//! `{"w": "1"}` for a message and `{"w": "2"}` for a call. A per-wake route
//! tag rides along as `t`; the message collapse key is constant, so Google
//! cannot link a device's accounts by their wakes.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::push::{
    PUSH_WAKE_NONCE_BYTES, PushRegistrationPlain, PushWakeClass, PushWakeResult, push_wake_tag_hex,
};
use serde::Deserialize;
use tokio::{sync::watch, time::Instant};

use crate::jwt::Rs256Key;

const SEND_URL: &str = "https://fcm.googleapis.com";
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// An access token is renewed this long before Google's expiry.
const TOKEN_MARGIN: Duration = Duration::from_secs(5 * 60);

/// The fields of a service account file the gateway uses.
#[derive(Deserialize)]
pub struct ServiceAccount {
    pub client_email: String,
    pub private_key: String,
    pub token_uri: String,
}

pub struct Fcm {
    project_id: String,
    account: ServiceAccount,
    key: Arc<Rs256Key>,
    http: reqwest::Client,
    /// Replaces Google's send host, for tests.
    send_url: String,
    token: Arc<Mutex<TokenState>>,
}

const RENEWAL_BACKOFF: Duration = Duration::from_secs(5);
#[derive(Default)]
struct TokenState {
    cached: Option<(String, SystemTime)>,
    failed_until: Option<Instant>,
    renewal: Option<watch::Receiver<Option<Option<String>>>>,
}

/// The message waking `registration` for `class`.
pub fn message(
    registration: &PushRegistrationPlain,
    class: PushWakeClass,
    nonce: &[u8; PUSH_WAKE_NONCE_BYTES],
) -> serde_json::Value {
    let token = String::from_utf8_lossy(registration.token.as_slice()).into_owned();
    let route_tag = registration
        .ext
        .route_key
        .as_ref()
        .map(|key| push_wake_tag_hex(key, nonce));
    let (wake, ttl) = if class == PushWakeClass::CALL {
        ("2", "30s")
    } else {
        ("1", "3600s")
    };
    let mut android = serde_json::json!({ "priority": "HIGH", "ttl": ttl });
    if class != PushWakeClass::CALL {
        android["collapse_key"] = "wake".into();
    }
    let mut body = serde_json::json!({
        "message": { "token": token, "data": { "w": wake }, "android": android }
    });
    if let Some(route_tag) = route_tag {
        body["message"]["data"]["t"] = route_tag.into();
    }
    body
}

/// What FCM's answer means for the registration. Only an unregistered token
/// is `GONE`; a fault of the gateway's own service account, project or
/// request (`PERMISSION_DENIED`, `SENDER_ID_MISMATCH` from a wrong project,
/// `INVALID_ARGUMENT`, a refused access token) is `RETRY`, so one
/// configuration error never makes mailboxes forget every registration.
pub fn result_of(status: u16, error_code: Option<&str>) -> PushWakeResult {
    match (status, error_code) {
        (200, _) => PushWakeResult::SENT,
        (404, _) | (_, Some("UNREGISTERED")) => PushWakeResult::GONE,
        (429, _) => PushWakeResult::RATE_LIMITED,
        _ => PushWakeResult::RETRY,
    }
}

impl Fcm {
    pub fn new(
        project_id: String,
        account: ServiceAccount,
        send_url: Option<String>,
    ) -> Result<Self, String> {
        Ok(Self {
            key: Arc::new(
                Rs256Key::from_pem(&account.private_key)
                    .map_err(|error| format!("FCM service account key: {error}"))?,
            ),
            http: crate::providers::http_client(&[b"h2", b"http/1.1"], false)?,
            project_id,
            account,
            send_url: send_url.unwrap_or_else(|| SEND_URL.to_owned()),
            token: Arc::new(Mutex::new(TokenState::default())),
        })
    }

    // A 401 invalidates only the token actually rejected, not a newer renewal.
    async fn access_token(&self, rejected: Option<&str>) -> Option<String> {
        let mut changed = {
            let mut state = self
                .token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((value, expires)) = &state.cached
                && rejected != Some(value.as_str())
                && SystemTime::now() + TOKEN_MARGIN < *expires
            {
                return Some(value.clone());
            }
            if state
                .failed_until
                .is_some_and(|until| Instant::now() < until)
            {
                return None;
            }
            if let Some(receiver) = &state.renewal {
                receiver.clone()
            } else {
                let (done, receiver) = watch::channel(None);
                state.cached = None;
                state.renewal = Some(receiver.clone());
                let state = Arc::clone(&self.token);
                let http = self.http.clone();
                let key = Arc::clone(&self.key);
                let (email, uri) = (
                    self.account.client_email.clone(),
                    self.account.token_uri.clone(),
                );
                // One bounded shared job survives cancellation of any one waiter.
                tokio::spawn(async move {
                    let result = tokio::time::timeout(
                        crate::providers::PROVIDER_TIMEOUT,
                        Self::renew(&http, &key, &email, &uri),
                    )
                    .await
                    .ok()
                    .flatten();
                    let mut state = state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let answer = result.as_ref().map(|(value, _)| value.clone());
                    state.failed_until = result.is_none().then(|| Instant::now() + RENEWAL_BACKOFF);
                    state.cached = result;
                    state.renewal = None;
                    let _ = done.send(Some(answer));
                });
                receiver
            }
        };
        changed
            .wait_for(|value| value.is_some())
            .await
            .ok()
            .and_then(|result| result.clone().flatten())
    }

    async fn renew(
        http: &reqwest::Client,
        key: &Rs256Key,
        email: &str,
        uri: &str,
    ) -> Option<(String, SystemTime)> {
        let now = SystemTime::now();
        let iat = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let assertion = key
            .sign(
                &serde_json::json!({ "alg": "RS256", "typ": "JWT" }),
                &serde_json::json!({
                    "iss": email,
                    "scope": SCOPE,
                    "aud": uri,
                    "iat": iat,
                    "exp": iat.checked_add(3_600)?,
                }),
            )
            .ok()?;
        // The assertion is base64url and dots only: no form encoding needed.
        let body = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"
        );
        #[derive(Deserialize)]
        struct Granted {
            access_token: String,
            expires_in: u64,
        }
        let granted: Granted = http
            .post(uri)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        let expires = now.checked_add(Duration::from_secs(granted.expires_in))?;
        Some((granted.access_token, expires))
    }

    pub async fn push(
        &self,
        registration: &PushRegistrationPlain,
        class: PushWakeClass,
    ) -> PushWakeResult {
        let url = format!(
            "{}/v1/projects/{}/messages:send",
            self.send_url, self.project_id
        );
        let body = message(registration, class, &crate::providers::wake_nonce());
        // A refused access token is renewed once.
        let mut rejected = None;
        for renew in [false, true] {
            let Some(token) = self.access_token(rejected.as_deref()).await else {
                eprintln!("push: fcm wake not sent: no OAuth access token");
                return PushWakeResult::RETRY;
            };
            let Ok(response) = self
                .http
                .post(&url)
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await
            else {
                eprintln!("push: fcm wake not sent: request failed");
                return PushWakeResult::RETRY;
            };
            let status = response.status().as_u16();
            if status == 401 && !renew {
                rejected = Some(token);
                continue;
            }
            let error_code = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|body| {
                    body["error"]["details"].as_array().and_then(|details| {
                        details
                            .iter()
                            .find_map(|detail| detail["errorCode"].as_str().map(str::to_owned))
                    })
                });
            // Status and Google's error code only: never the token (m12).
            eprintln!(
                "push: fcm status={status} error={}",
                error_code.as_deref().unwrap_or("-")
            );
            return result_of(status, error_code.as_deref());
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

    fn registration() -> PushRegistrationPlain {
        PushRegistrationPlain {
            version: WireVersion::new(),
            platform: PushPlatform::FCM,
            environment: PushEnvironment::PRODUCTION,
            token: BoundedBytes::new(b"fcm-token".to_vec()).unwrap(),
            voip_token: None,
            created_at_ms: 0,
            ext: PushRegistrationPlainExt::default(),
        }
    }

    #[test]
    fn a_wake_is_a_high_priority_data_message() {
        let nonce = [0x11; PUSH_WAKE_NONCE_BYTES];
        assert_eq!(
            message(&registration(), PushWakeClass::MESSAGE, &nonce),
            serde_json::json!({ "message": {
                "token": "fcm-token",
                "data": { "w": "1" },
                "android": { "priority": "HIGH", "ttl": "3600s", "collapse_key": "wake" },
            }})
        );
        assert_eq!(
            message(&registration(), PushWakeClass::CALL, &nonce)["message"]["android"],
            serde_json::json!({ "priority": "HIGH", "ttl": "30s" })
        );
    }

    /// A per-wake tag names one registration without repeating itself at the
    /// provider, and the message collapse key stays constant.
    #[test]
    fn a_per_wake_tag_changes_every_time_and_the_collapse_key_is_constant() {
        let mut tagged = registration();
        let route_key = [0xab; hub_core::push::PUSH_ROUTE_KEY_BYTES];
        tagged.ext.route_key = Some(route_key);
        let first_nonce = [0x11; PUSH_WAKE_NONCE_BYTES];
        let second_nonce = [0x22; PUSH_WAKE_NONCE_BYTES];
        let first = message(&tagged, PushWakeClass::MESSAGE, &first_nonce);
        let second = message(&tagged, PushWakeClass::MESSAGE, &second_nonce);
        assert_eq!(
            first["message"]["data"]["t"],
            hub_core::push::push_wake_tag_hex(&route_key, &first_nonce)
        );
        let first_tag =
            hub_core::push::parse_push_wake_tag(first["message"]["data"]["t"].as_str().unwrap())
                .unwrap()
                .1;
        let second_tag =
            hub_core::push::parse_push_wake_tag(second["message"]["data"]["t"].as_str().unwrap())
                .unwrap()
                .1;
        assert_ne!(first_tag, second_tag, "a stable tag would link the wakes");
        assert_eq!(first["message"]["android"]["collapse_key"], "wake");
        assert_eq!(second["message"]["android"]["collapse_key"], "wake");
        assert_eq!(
            message(&tagged, PushWakeClass::CALL, &first_nonce)["message"]["data"]["t"],
            hub_core::push::push_wake_tag_hex(&route_key, &first_nonce)
        );
    }

    #[test]
    fn fcm_answers_map_to_wake_results() {
        assert_eq!(result_of(200, None), PushWakeResult::SENT);
        assert_eq!(result_of(404, None), PushWakeResult::GONE);
        assert_eq!(result_of(400, Some("UNREGISTERED")), PushWakeResult::GONE);
        assert_eq!(result_of(429, None), PushWakeResult::RATE_LIMITED);
        assert_eq!(result_of(500, None), PushWakeResult::RETRY);
    }

    /// The gateway's own service account, project or request faults never
    /// answer `GONE` or `REJECTED`, which make the mailbox forget the
    /// registration.
    #[test]
    fn fcm_credential_and_config_faults_are_retried() {
        for (status, error_code) in [
            (403, Some("PERMISSION_DENIED")),
            (403, Some("SENDER_ID_MISMATCH")),
            (403, None),
            (401, None),
            (400, Some("INVALID_ARGUMENT")),
            (400, None),
        ] {
            assert_eq!(
                result_of(status, error_code),
                PushWakeResult::RETRY,
                "{status} {error_code:?}"
            );
        }
    }
}
