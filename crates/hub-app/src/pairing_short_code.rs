//! UX-2: a short, typeable code for a device pairing code, on the existing short-code
//! mechanism (`crate::short_codes`, pkarr records, `hub_crypto::short_code`).
//!
//! A pairing code (`hubpair:` shown by a new device, `hubjoin:` shown by an existing one) is a
//! few hundred characters. Its short code is the ten-character `XXXXX-XXXXX` of a fresh,
//! one-off publisher: the long code's text is sealed under it as a
//! [`ShortTicketKind::Pairing`] ticket that expires with the long code, and retired once the
//! pairing ends, so it is single use. Redeeming a short code gives back the long code and
//! nothing else: the device then pairs exactly as with the long code, and both people still
//! compare the four words before anything is authorized. A guessed short code alone can never
//! join a device.
//!
//! Lookups are rate limited per process ([`PairingShortCodeLookups`]): a person who mistypes
//! retries a few times, while a guesser cannot walk the code space from this app.

use std::{
    collections::VecDeque,
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

use hub_crypto::{
    CodeSubject, OsEntropy, ShortCode, ShortCodePublisher, ShortCodeSecret, ShortTicket,
    ShortTicketKind, generate_code_secret, seal_short_ticket,
};
use hub_net::short_code_registry::{ShortCodeLookup, ShortCodeRegistry};
use zeroize::Zeroizing;

use crate::{
    ShortCodeUseError,
    short_codes::{OwedShortDays, publish_short_days, resolve_ticket_for_days},
};

/// How many pairing short-code lookups one process makes in [`LOOKUP_WINDOW`].
pub const PAIRING_SHORT_CODE_LOOKUPS: usize = 5;
/// The window [`PAIRING_SHORT_CODE_LOOKUPS`] counts in.
pub const LOOKUP_WINDOW: Duration = Duration::from_secs(60);
/// How long one publish may take before the long code is shown alone.
pub const PAIRING_SHORT_CODE_PUBLISH_WAIT: Duration = Duration::from_secs(12);
/// What a retirement ticket carries; it stands for no code.
const RETIRED_TICKET: &[u8] = b"retired";

/// Why a pairing short code could not be made or redeemed.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PairingShortCodeError {
    /// Too many lookups in the last minute; the person waits before trying again.
    #[error("too many pairing short-code lookups; wait a minute")]
    RateLimited,
    /// No pairing code stands under this short code (mistyped, never made, used or retired).
    #[error("no pairing code stands under this short code")]
    NotFound,
    /// The short code's pairing code expired.
    #[error("the pairing short code expired")]
    Expired,
    /// The text is not a short code.
    #[error("the text is not a short code")]
    Malformed,
    /// The registry could not be reached.
    #[error("the short-code registry is unreachable")]
    Unreachable,
    /// Making or publishing the code failed.
    #[error(transparent)]
    Code(ShortCodeUseError),
}

impl From<ShortCodeUseError> for PairingShortCodeError {
    fn from(error: ShortCodeUseError) -> Self {
        match error {
            ShortCodeUseError::NotFound
            | ShortCodeUseError::Unreadable
            | ShortCodeUseError::Unbound
            | ShortCodeUseError::TicketMalformed => Self::NotFound,
            ShortCodeUseError::Expired => Self::Expired,
            ShortCodeUseError::Malformed => Self::Malformed,
            ShortCodeUseError::Unreachable => Self::Unreachable,
            other => Self::Code(other),
        }
    }
}

/// The per-process lookup budget (see the module doc).
#[derive(Debug, Default)]
pub struct PairingShortCodeLookups {
    recent: Mutex<VecDeque<Instant>>,
}

impl PairingShortCodeLookups {
    /// Spends one lookup as of `now`, or refuses it while [`PAIRING_SHORT_CODE_LOOKUPS`] were
    /// spent in the last [`LOOKUP_WINDOW`].
    pub fn spend(&self, now: Instant) -> Result<(), PairingShortCodeError> {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        while recent
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= LOOKUP_WINDOW)
        {
            recent.pop_front();
        }
        if recent.len() >= PAIRING_SHORT_CODE_LOOKUPS {
            return Err(PairingShortCodeError::RateLimited);
        }
        recent.push_back(now);
        Ok(())
    }
}

/// This process's lookup budget.
pub static PAIRING_SHORT_CODE_LOOKUP_BUDGET: LazyLock<PairingShortCodeLookups> =
    LazyLock::new(PairingShortCodeLookups::default);

/// A published pairing short code, kept to retire it when the pairing ends.
#[derive(Clone)]
pub struct PublishedPairingShortCode {
    code: ShortCode,
    secret: ShortCodeSecret,
    publisher: ShortCodePublisher,
    expires_at_ms: u64,
    registry: Arc<dyn ShortCodeRegistry>,
}

impl std::fmt::Debug for PublishedPairingShortCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PublishedPairingShortCode")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

impl PublishedPairingShortCode {
    /// The code as shown: `XXXXX-XXXXX`.
    #[must_use]
    pub fn display(&self) -> String {
        self.code.display()
    }

    /// When it stops standing for the pairing code: the long code's own expiry.
    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    /// Writes the code's retirement, so a lookup finds nothing from now on (single use). A
    /// failed write is harmless: the long code it stood for is single use and expires anyway.
    pub async fn retire(&self) {
        let (secret, publisher, expires_at_ms) =
            (self.secret, self.publisher.clone(), self.expires_at_ms);
        // In the background already: every record day is written here.
        let owed = OwedShortDays::default();
        let result = publish_short_days(
            self.registry.as_ref(),
            &owed,
            &self.code,
            hub_core::time::unix_now_ms_saturating(),
            expires_at_ms,
            move |records| {
                seal_short_ticket(
                    records,
                    &secret,
                    &publisher,
                    CodeSubject::None,
                    &ShortTicket {
                        kind: ShortTicketKind::Retired,
                        ticket: RETIRED_TICKET,
                        label: None,
                        expires_at_ms: Some(expires_at_ms),
                        friend_request_work_bits: 0,
                    },
                    &mut OsEntropy,
                )
            },
        )
        .await;
        if let Err(error) = result {
            tracing::debug!(%error, "pairing short code: the retirement was not written");
        } else if !owed.publish(self.registry.as_ref()).await {
            tracing::debug!("pairing short code: a retirement record day was not written");
        }
    }

    /// [`Self::retire`] in the background, on the current runtime if there is one.
    pub fn retire_in_background(&self) {
        let published = self.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move { published.retire().await });
        }
    }
}

/// Publishes `pairing_code` (its whole `hubpair:`/`hubjoin:` text) under a fresh short code
/// that expires with it, at `expires_at_ms`.
pub async fn publish_pairing_short_code(
    registry: Arc<dyn ShortCodeRegistry>,
    pairing_code: &str,
    expires_at_ms: u64,
) -> Result<PublishedPairingShortCode, PairingShortCodeError> {
    hub_core::pairing_code::decode_pairing_code(pairing_code)
        .map_err(|_| PairingShortCodeError::Code(ShortCodeUseError::TicketMalformed))?;
    let mut entropy = OsEntropy;
    let publisher = ShortCodePublisher::generate(&mut entropy)
        .map_err(|error| PairingShortCodeError::Code(error.into()))?;
    let secret = generate_code_secret(&mut entropy)
        .map_err(|error| PairingShortCodeError::Code(error.into()))?;
    let public_key = publisher.public_key();
    // The memory-hard binding runs off the async workers.
    let code = tokio::task::spawn_blocking(move || {
        ShortCode::bind(&public_key, &secret, expires_at_ms, CodeSubject::None)
    })
    .await
    .map_err(|_| PairingShortCodeError::Code(ShortCodeUseError::BindingUnavailable))?
    .map_err(|error| PairingShortCodeError::Code(error.into()))?;
    let (sealer, text) = (publisher.clone(), pairing_code.as_bytes().to_vec());
    let owed = OwedShortDays::default();
    publish_short_days(
        registry.as_ref(),
        &owed,
        &code,
        hub_core::time::unix_now_ms_saturating(),
        expires_at_ms,
        move |records| {
            seal_short_ticket(
                records,
                &secret,
                &sealer,
                CodeSubject::None,
                &ShortTicket {
                    kind: ShortTicketKind::Pairing,
                    ticket: &text,
                    label: None,
                    expires_at_ms: Some(expires_at_ms),
                    friend_request_work_bits: 0,
                },
                &mut OsEntropy,
            )
        },
    )
    .await?;
    // Today's records resolve already; the other record days go out without keeping the
    // caller waiting (REL-19). A pairing code lives minutes, so nothing outlives a restart.
    let background = Arc::clone(&registry);
    tokio::spawn(async move { owed.publish(background.as_ref()).await });
    Ok(PublishedPairingShortCode {
        code,
        secret,
        publisher,
        expires_at_ms,
        registry,
    })
}

/// Redeems the short code `input` for the pairing code text it stands for, as of `now_ms`,
/// spending one lookup of `budget`. Only a [`ShortTicketKind::Pairing`] ticket redeems here: a
/// friend or Space code reads as not found, so this box finds nothing else.
pub async fn resolve_pairing_short_code(
    registry: &dyn ShortCodeRegistry,
    input: &str,
    now_ms: u64,
    budget: &PairingShortCodeLookups,
) -> Result<Zeroizing<String>, PairingShortCodeError> {
    if !ShortCode::is_code_text(input) {
        return Err(PairingShortCodeError::Malformed);
    }
    budget.spend(Instant::now())?;
    let code = ShortCode::parse(input.trim())
        .map_err(|error| PairingShortCodeError::from(ShortCodeUseError::from(error)))?;
    let opened = resolve_ticket_for_days(registry, code, now_ms, |records| {
        ShortCodeLookup::Pairing(records)
    })
    .await?;
    if opened.kind != ShortTicketKind::Pairing || opened.subject != CodeSubject::None {
        return Err(PairingShortCodeError::NotFound);
    }
    let text = Zeroizing::new(
        String::from_utf8(opened.ticket).map_err(|_| PairingShortCodeError::NotFound)?,
    );
    hub_core::pairing_code::decode_pairing_code(&text)
        .map_err(|_| PairingShortCodeError::NotFound)?;
    Ok(text)
}

/// Redeems a short code on a new device, which has no account network yet: through the
/// chosen registry, else the operator's pkarr relay over a short-lived endpoint of `mode`. A
/// local-only device without a chosen registry cannot redeem one (`Unreachable`).
pub async fn resolve_pairing_short_code_for_new_device(
    app: &crate::HubApp,
    mode: hub_net::EndpointMode,
    input: &str,
) -> Result<Zeroizing<String>, PairingShortCodeError> {
    if !ShortCode::is_code_text(input) {
        return Err(PairingShortCodeError::Malformed);
    }
    let now_ms = hub_core::time::unix_now_ms_saturating();
    if let Some(registry) = app.short_codes().chosen_registry() {
        return resolve_pairing_short_code(
            registry.as_ref(),
            input,
            now_ms,
            &PAIRING_SHORT_CODE_LOOKUP_BUDGET,
        )
        .await;
    }
    if mode == hub_net::EndpointMode::LocalOnly {
        return Err(PairingShortCodeError::Unreachable);
    }
    let mut seed = Zeroizing::new([0_u8; 32]);
    hub_crypto::EntropySource::fill(&mut OsEntropy, &mut seed[..])
        .map_err(|_| PairingShortCodeError::Unreachable)?;
    let endpoint = hub_net::EndpointConfig::new(hub_net::IrohSecretKey::from_bytes(&seed), mode)
        .bind_unpublished()
        .await
        .map_err(|_| PairingShortCodeError::Unreachable)?;
    let result = match hub_net::short_code_registry::PkarrShortCodeRegistry::new(&endpoint) {
        Ok(registry) => {
            resolve_pairing_short_code(&registry, input, now_ms, &PAIRING_SHORT_CODE_LOOKUP_BUDGET)
                .await
        }
        Err(_) => Err(PairingShortCodeError::Unreachable),
    };
    endpoint.close().await;
    result
}

/// Whether `input` reads as a short code (ten Crockford base32 characters, dashes allowed).
#[must_use]
pub fn is_pairing_short_code_text(input: &str) -> bool {
    ShortCode::is_code_text(input)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use hub_net::short_code_registry::MemoryShortCodeRegistry;

    use super::*;

    fn now_ms() -> u64 {
        hub_core::time::unix_now_ms().unwrap()
    }

    fn long_code() -> String {
        // A real `hubjoin:` code, as an existing device shows it.
        let invitation = hub_core::pairing::PairingInvitation {
            version: hub_core::wire::WireVersion::new(),
            mode: hub_core::wire::PairingMode::INVITATION,
            session_id: hub_core::ids::PairingSessionId::from_bytes([7; 16]),
            expires_at_ms: now_ms() + 300_000,
            approver_endpoint_id: hub_core::ids::IrohEndpointId::from_bytes([0x40; 32]),
            direct_addresses: hub_core::pairing::PairingDirectAddresses::new(vec![
                hub_core::bounded::BoundedString::new("127.0.0.1:4044".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: hub_core::pairing::PairingRelayUrls::new(Vec::new()).unwrap(),
            session_secret: hub_core::pairing::PairingSessionSecret::from_bytes([0x44; 32]),
            ext: Default::default(),
        };
        hub_core::pairing_code::encode_pairing_invitation(&invitation).unwrap()
    }

    /// UX-2: a short code gives back exactly its long pairing code, which then pairs with the
    /// mandatory word check; retired, it finds nothing (single use).
    #[tokio::test]
    async fn a_pairing_short_code_redeems_its_long_code_once() {
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        let text = long_code();
        let expires = now_ms() + 300_000;
        let published = publish_pairing_short_code(Arc::clone(&registry), &text, expires)
            .await
            .unwrap();
        let shown = published.display();
        assert_eq!(shown.len(), 11, "XXXXX-XXXXX");
        let budget = PairingShortCodeLookups::default();
        let redeemed =
            resolve_pairing_short_code(registry.as_ref(), &shown.to_lowercase(), now_ms(), &budget)
                .await
                .unwrap();
        assert_eq!(redeemed.as_str(), text);
        published.retire().await;
        assert_eq!(
            resolve_pairing_short_code(registry.as_ref(), &shown, now_ms(), &budget).await,
            Err(PairingShortCodeError::NotFound)
        );
    }

    #[tokio::test]
    async fn pairing_short_code_clock_skew_is_bounded_and_retirement_still_wins() {
        use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;

        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        let expires = now_ms() + 300_000;
        let long = long_code();
        let published = publish_pairing_short_code(Arc::clone(&registry), &long, expires)
            .await
            .unwrap();
        let budget = PairingShortCodeLookups::default();
        let shown = published.display();
        let end = expires + ALLOWED_CLOCK_SKEW_MS;
        assert_eq!(
            resolve_pairing_short_code(registry.as_ref(), &shown, end - 1, &budget)
                .await
                .unwrap()
                .as_str(),
            long
        );
        assert_eq!(
            resolve_pairing_short_code(registry.as_ref(), &shown, end, &budget).await,
            Err(PairingShortCodeError::Expired)
        );
        published.retire().await;
        assert_eq!(
            resolve_pairing_short_code(registry.as_ref(), &shown, end - 1, &budget).await,
            Err(PairingShortCodeError::NotFound)
        );
    }

    /// UX-2: a wrong code finds nothing, and lookups beyond the budget are refused before any
    /// network work, so this app cannot walk the code space.
    #[tokio::test]
    async fn wrong_codes_find_nothing_and_lookups_are_rate_limited() {
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        let budget = PairingShortCodeLookups::default();
        for guess in [
            "4XH2K-9MQ7R",
            "4XH2K-9MQ7S",
            "4XH2K-9MQ7T",
            "4XH2K-9MQ7V",
            "4XH2K-9MQ7W",
        ] {
            assert_eq!(
                resolve_pairing_short_code(registry.as_ref(), guess, now_ms(), &budget).await,
                Err(PairingShortCodeError::NotFound)
            );
        }
        assert_eq!(
            resolve_pairing_short_code(registry.as_ref(), "4XH2K-9MQ7X", now_ms(), &budget).await,
            Err(PairingShortCodeError::RateLimited)
        );
        let later = Instant::now() + LOOKUP_WINDOW + Duration::from_millis(1);
        assert!(
            budget.spend(later).is_ok(),
            "the budget refills after the window"
        );
        assert_eq!(
            resolve_pairing_short_code(registry.as_ref(), "not a code", now_ms(), &budget).await,
            Err(PairingShortCodeError::Malformed)
        );
    }

    /// UX-2: a friend's short code typed into the pairing box finds nothing here.
    #[tokio::test]
    async fn another_kind_of_short_code_is_not_a_pairing_code() {
        let registry: Arc<dyn ShortCodeRegistry> = Arc::new(MemoryShortCodeRegistry::default());
        let mut entropy = OsEntropy;
        let publisher = ShortCodePublisher::generate(&mut entropy).unwrap();
        let secret = generate_code_secret(&mut entropy).unwrap();
        let expires = now_ms() + 300_000;
        let code =
            ShortCode::bind(&publisher.public_key(), &secret, expires, CodeSubject::None).unwrap();
        let sealer = publisher.clone();
        publish_short_days(
            registry.as_ref(),
            &OwedShortDays::default(),
            &code,
            now_ms(),
            expires,
            move |records| {
                seal_short_ticket(
                    records,
                    &secret,
                    &sealer,
                    CodeSubject::None,
                    &ShortTicket {
                        kind: ShortTicketKind::SpaceJoin,
                        ticket: b"space",
                        label: None,
                        expires_at_ms: Some(expires),
                        friend_request_work_bits: 0,
                    },
                    &mut OsEntropy,
                )
            },
        )
        .await
        .unwrap();
        assert_eq!(
            resolve_pairing_short_code(
                registry.as_ref(),
                &code.display(),
                now_ms(),
                &PairingShortCodeLookups::default()
            )
            .await,
            Err(PairingShortCodeError::NotFound)
        );
    }
}
