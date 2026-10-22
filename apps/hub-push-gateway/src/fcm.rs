//! FCM's HTTP v1 API with a service account: a high-priority data message,
//! `{"w": "1"}` for a message and `{"w": "2"}` for a call.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hub_core::push::{PushRegistrationPlain, PushWakeClass, PushWakeResult};
use serde::Deserialize;
use tokio::sync::Mutex;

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
    key: Rs256Key,
    http: reqwest::Client,
    /// Replaces Google's send host, for tests.
    send_url: String,
    token: Mutex<Option<(String, SystemTime)>>,
}

/// The message waking `registration` for `class`.
pub fn message(registration: &PushRegistrationPlain, class: PushWakeClass) -> serde_json::Value {
    let token = String::from_utf8_lossy(registration.token.as_slice()).into_owned();
    let (wake, ttl) = if class == PushWakeClass::CALL {
        ("2", "30s")
    } else {
        ("1", "3600s")
    };
    let mut android = serde_json::json!({ "priority": "HIGH", "ttl": ttl });
    if class != PushWakeClass::CALL {
        android["collapse_key"] = "wake".into();
    }
    serde_json::json!({
        "message": { "token": token, "data": { "w": wake }, "android": android }
    })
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
            key: Rs256Key::from_pem(&account.private_key)
                .map_err(|error| format!("FCM service account key: {error}"))?,
            http: crate::providers::http_client(&[b"h2", b"http/1.1"], false)?,
            project_id,
            account,
            send_url: send_url.unwrap_or_else(|| SEND_URL.to_owned()),
            token: Mutex::new(None),
        })
    }

    async fn access_token(&self, renew: bool) -> Option<String> {
        let mut token = self.token.lock().await;
        let now = SystemTime::now();
        if let Some((value, expires)) = token.as_ref()
            && !renew
            && now + TOKEN_MARGIN < *expires
        {
            return Some(value.clone());
        }
        let iat = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let assertion = self
            .key
            .sign(
                &serde_json::json!({ "alg": "RS256", "typ": "JWT" }),
                &serde_json::json!({
                    "iss": self.account.client_email,
                    "scope": SCOPE,
                    "aud": self.account.token_uri,
                    "iat": iat,
                    "exp": iat + 3_600,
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
        let granted: Granted = self
            .http
            .post(&self.account.token_uri)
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
        let expires = now + Duration::from_secs(granted.expires_in);
        *token = Some((granted.access_token.clone(), expires));
        Some(granted.access_token)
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
        let body = message(registration, class);
        // A refused access token is renewed once.
        for renew in [false, true] {
            let Some(token) = self.access_token(renew).await else {
                return PushWakeResult::RETRY;
            };
            let Ok(response) = self
                .http
                .post(&url)
                .bearer_auth(token)
                .json(&body)
                .send()
                .await
            else {
                return PushWakeResult::RETRY;
            };
            let status = response.status().as_u16();
            if status == 401 && !renew {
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
        assert_eq!(
            message(&registration(), PushWakeClass::MESSAGE),
            serde_json::json!({ "message": {
                "token": "fcm-token",
                "data": { "w": "1" },
                "android": { "priority": "HIGH", "ttl": "3600s", "collapse_key": "wake" },
            }})
        );
        assert_eq!(
            message(&registration(), PushWakeClass::CALL)["message"]["android"],
            serde_json::json!({ "priority": "HIGH", "ttl": "30s" })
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
