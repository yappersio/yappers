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
