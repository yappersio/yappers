//! Apple's and Google's push services, behind one call: push this content-free
//! wake to this registration.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use hub_core::push::{
    PUSH_WAKE_NONCE_BYTES, PushEnvironment, PushPlatform, PushRegistrationPlain, PushWakeClass,
    PushWakeResult,
};
use ring::rand::{SecureRandom, SystemRandom};

use crate::{apns::Apns, fcm::Fcm};

/// How long one provider request may take.
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(4);

/// A fresh nonce for one wake's route tag. Freshness is what keeps two wakes
/// of one registration unlinkable at the provider.
pub fn wake_nonce() -> [u8; PUSH_WAKE_NONCE_BYTES] {
    let mut nonce = [0_u8; PUSH_WAKE_NONCE_BYTES];
    SystemRandom::new()
        .fill(&mut nonce)
        .expect("the OS entropy source answers");
    nonce
}

pub type PushFuture<'a> = Pin<Box<dyn Future<Output = PushWakeResult> + Send + 'a>>;

/// Delivers one wake.
pub trait Pusher: Send + Sync + 'static {
    fn push<'a>(
        &'a self,
        registration: &'a PushRegistrationPlain,
        class: PushWakeClass,
    ) -> PushFuture<'a>;
}

/// The configured providers; a platform without one answers `RETRY`, so its
/// registrations stay for when it is configured.
pub struct Providers {
    pub apns: Option<Arc<Apns>>,
    pub fcm: Option<Arc<Fcm>>,
}

impl Pusher for Providers {
    fn push<'a>(
        &'a self,
        registration: &'a PushRegistrationPlain,
        class: PushWakeClass,
    ) -> PushFuture<'a> {
        Box::pin(async move {
            match registration.platform {
                PushPlatform::APNS => match &self.apns {
                    Some(apns) => apns.push(registration, class).await,
                    None => PushWakeResult::RETRY,
                },
                PushPlatform::FCM => match &self.fcm {
                    Some(fcm) => fcm.push(registration, class).await,
                    None => PushWakeResult::RETRY,
                },
                _ => PushWakeResult::REJECTED,
            }
        })
    }
}

/// An HTTP client over the platform's web roots with `ring`, offering `alpn`.
pub fn http_client(alpn: &[&[u8]], http2_only: bool) -> Result<reqwest::Client, String> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|error| error.to_string())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    tls.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    let builder = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROVIDER_TIMEOUT);
    let builder = if http2_only {
        builder.http2_prior_knowledge()
    } else {
        builder
    };
    builder.build().map_err(|error| error.to_string())
}

/// Whether a registration was issued for APNs' sandbox.
pub fn is_sandbox(registration: &PushRegistrationPlain) -> bool {
    registration.environment == PushEnvironment::SANDBOX
}

/// Where one wake really goes: the class the provider sends and the token it
/// sends it to. A call to an iOS device with a PushKit token goes to that
/// token as a VoIP push; one without goes to its alert token as a message.
/// The provider request and the device's rate both use this one choice, so
/// the rate counts the real recipient (review F3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushTarget<'a> {
    pub platform: PushPlatform,
    pub environment: PushEnvironment,
    pub class: PushWakeClass,
    pub token: &'a [u8],
}

impl PushTarget<'_> {
    /// The key of this recipient's rate: its platform, environment, class and token.
    #[must_use]
    pub fn rate_key(&self) -> [u8; 32] {
        *blake3::Hasher::new()
            .update(&[self.platform.0, self.environment.0, self.class.0])
            .update(self.token)
            .finalize()
            .as_bytes()
    }
}

/// The target a wake of `class` for `registration` is sent to.
#[must_use]
pub fn push_target(registration: &PushRegistrationPlain, class: PushWakeClass) -> PushTarget<'_> {
    let call = class == PushWakeClass::CALL;
    let (class, token) = match (registration.platform, call, &registration.voip_token) {
        (PushPlatform::APNS, true, Some(voip)) => (PushWakeClass::CALL, voip.as_slice()),
        (PushPlatform::APNS, _, _) => (PushWakeClass::MESSAGE, registration.token.as_slice()),
        (_, true, _) => (PushWakeClass::CALL, registration.token.as_slice()),
        _ => (PushWakeClass::MESSAGE, registration.token.as_slice()),
    };
    PushTarget {
        platform: registration.platform,
        environment: if registration.platform == PushPlatform::APNS && is_sandbox(registration) {
            PushEnvironment::SANDBOX
        } else {
            PushEnvironment::PRODUCTION
        },
        class,
        token,
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use hub_core::{bounded::BoundedBytes, push::PushRegistrationPlainExt, wire::WireVersion};
    use tokio::time::Instant;

    use super::*;
    use crate::{
        apns::{self, ApnsConfig},
        fcm,
        limits::{Limiter, Rate},
    };

    fn registration(platform: PushPlatform, environment: PushEnvironment) -> PushRegistrationPlain {
        PushRegistrationPlain {
            version: WireVersion::new(),
            platform,
            environment,
            token: BoundedBytes::new(vec![b'a'; 32]).unwrap(),
            voip_token: None,
            created_at_ms: 1,
            ext: PushRegistrationPlainExt::default(),
        }
    }

    /// Whether a wake to `second` right after one to `first` is refused by
    /// the three-second recipient spacing.
    fn second_wake_is_spaced(
        first: &PushRegistrationPlain,
        second: &PushRegistrationPlain,
    ) -> bool {
        let mut limiter = Limiter::new(16);
        let now = Instant::now();
        let rates = [Rate::spaced(Duration::from_secs(3))];
        let key = |registration: &PushRegistrationPlain| {
            push_target(registration, PushWakeClass::MESSAGE).rate_key()
        };
        limiter.take(key(first), &rates, 1.0, now).unwrap();
        limiter.take(key(second), &rates, 1.0, now).is_err()
    }

    /// S4: FCM ignores the environment, so the same token under another one
    /// is the same recipient and shares its rate.
    #[test]
    fn fcm_environment_cannot_reset_the_same_recipient_spacing() {
        let production = registration(PushPlatform::FCM, PushEnvironment::PRODUCTION);
        let sandbox = registration(PushPlatform::FCM, PushEnvironment::SANDBOX);
        production.validate_shape().unwrap();
        sandbox.validate_shape().unwrap();
        let nonce = [0x11; PUSH_WAKE_NONCE_BYTES];
        assert_eq!(
            fcm::message(&production, PushWakeClass::MESSAGE, &nonce),
            fcm::message(&sandbox, PushWakeClass::MESSAGE, &nonce)
        );
        assert!(
            second_wake_is_spaced(&production, &sandbox),
            "the same FCM request must share its recipient bucket regardless of ignored environment"
        );
    }

    /// S4: APNs sends every environment but Sandbox to production, so an
    /// unknown environment is the production recipient and shares its rate.
    #[test]
    fn unknown_apns_environment_cannot_reset_the_production_recipient_spacing() {
        let production = registration(PushPlatform::APNS, PushEnvironment::PRODUCTION);
        let other = registration(PushPlatform::APNS, PushEnvironment(42));
        other.validate_shape().unwrap();
        let config = ApnsConfig {
            key_id: "K".into(),
            team_id: "T".into(),
            bundle_id: "io.yappers.app".into(),
            base_url: None,
        };
        let nonce = [0x11; PUSH_WAKE_NONCE_BYTES];
        assert_eq!(
            apns::build_request(
                &config,
                &production,
                PushWakeClass::MESSAGE,
                UNIX_EPOCH,
                &nonce
            ),
            apns::build_request(&config, &other, PushWakeClass::MESSAGE, UNIX_EPOCH, &nonce)
        );
        assert!(
            second_wake_is_spaced(&production, &other),
            "identical production APNs requests must share their recipient bucket"
        );
    }
}
