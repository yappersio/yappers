//! Apple's and Google's push services, behind one call: push this content-free
//! wake to this registration.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use hub_core::push::{
    PushEnvironment, PushPlatform, PushRegistrationPlain, PushWakeClass, PushWakeResult,
};

use crate::{apns::Apns, fcm::Fcm};

/// How long one provider request may take.
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(4);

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
        environment: registration.environment,
        class,
        token,
    }
}
