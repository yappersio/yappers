//! Redacted errors crossing the crypto boundary.

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EntropyError {
    #[error("operating-system entropy is unavailable")]
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("mnemonic is invalid")]
    InvalidMnemonic,
    #[error("mnemonic word count is not supported: {word_count}")]
    UnsupportedMnemonicWordCount { word_count: usize },
    #[error("account root derivation failed")]
    RootDerivationFailed,
    #[error("device generation must be at least one")]
    InvalidDeviceGeneration,
    #[error("public key is invalid")]
    InvalidPublicKey,
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("encryption key construction failed")]
    EncryptionKeyConstructionFailed,
    #[error("protocol body is invalid")]
    InvalidProtocolBody,
    #[error("signing identity does not match the protocol body")]
    SigningIdentityMismatch,
    #[error("canonical protocol transcript could not be encoded")]
    CanonicalTranscriptFailed,
}

impl From<EntropyError> for CryptoError {
    fn from(_: EntropyError) -> Self {
        Self::EntropyUnavailable
    }
}
