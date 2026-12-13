//! Typed lookup errors; unknown current discovery stays feature-local.
use hub_crypto::ShortCodeError;
use hub_net::short_code_registry::ShortCodeLookupError;
use hub_net::short_code_registry::ShortCodeRegistryError;

/// Local lookup, canonical payload or registry failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeUseError {
    /// A discovery family, critical field, code body version or ticket kind needs a later
    /// interpreter.
    #[error("the friend discovery requires a newer application")]
    UnsupportedDiscovery,
    /// Text does not identify a supported lookup reference.
    #[error("the code is neither a short code nor a lookup code")]
    Malformed,
    /// No published record exists at the derived lookup identity.
    #[error("no record stands under this code")]
    NotFound,
    /// The signed lookup lifetime has ended.
    #[error("the code has expired")]
    Expired,
    /// Ciphertext or shared chunk framing could not be read.
    #[error("the records under this code do not open with it")]
    Unreadable,
    /// Publisher binding failed.
    #[error("the records under this code were not published by its owner")]
    Unbound,
    /// Understood payload bytes are malformed.
    #[error("the ticket is not a valid link or invite")]
    TicketMalformed,
    /// The existing chunk or payload bound was exceeded.
    #[error("the ticket is too large for a short code")]
    TooLarge,
    /// The invite's or the link's codes were revoked while this one was
    /// published; it is retired, not kept.
    #[error("the code was revoked while it was made")]
    Revoked,
    /// The local bound on shared Space codes was reached.
    #[error("this device already shares as many Space codes as it may")]
    TooManyCodes,
    /// The registry could not complete the request.
    #[error("the short-code registry is unreachable")]
    Unreachable,
    /// Local code-book persistence failed.
    #[error("the kept short codes could not be read or written")]
    Storage,
    /// New lookup entropy could not be sampled.
    #[error("entropy is unavailable")]
    EntropyUnavailable,
    /// The existing publisher-bound key derivation failed.
    #[error("a short code's binding could not be computed")]
    BindingUnavailable,
}

impl From<ShortCodeError> for ShortCodeUseError {
    fn from(error: ShortCodeError) -> Self {
        match error {
            ShortCodeError::Unsupported => Self::UnsupportedDiscovery,
            ShortCodeError::Malformed => Self::Malformed,
            ShortCodeError::TooLarge => Self::TooLarge,
            ShortCodeError::Unreadable => Self::Unreadable,
            ShortCodeError::Unbound => Self::Unbound,
            ShortCodeError::Expired => Self::Expired,
            ShortCodeError::EntropyUnavailable => Self::EntropyUnavailable,
            ShortCodeError::BindingUnavailable => Self::BindingUnavailable,
        }
    }
}

impl From<ShortCodeRegistryError> for ShortCodeUseError {
    fn from(error: ShortCodeRegistryError) -> Self {
        match error {
            ShortCodeRegistryError::TooLarge => Self::TooLarge,
            ShortCodeRegistryError::Corrupt => Self::Unreadable,
            ShortCodeRegistryError::Unreachable => Self::Unreachable,
            ShortCodeRegistryError::Expired => Self::Expired,
        }
    }
}

impl From<ShortCodeLookupError> for ShortCodeUseError {
    fn from(error: ShortCodeLookupError) -> Self {
        match error {
            ShortCodeLookupError::NotFound | ShortCodeLookupError::RetiredShortCode => {
                Self::NotFound
            }
            ShortCodeLookupError::Registry(error) => error.into(),
            ShortCodeLookupError::Ticket(error) => error.into(),
        }
    }
}
