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
    /// A mailbox body requires a newer supported kind or critical extension.
    #[error("mailbox body is unsupported by this build")]
    UnsupportedMailboxBody,
    /// Mailbox HPKE or authority-page encryption could not produce a seal.
    #[error("mailbox encryption failed")]
    MailboxSealFailed,
    /// A mailbox seal could not be authenticated and opened.
    #[error("mailbox ciphertext authentication failed")]
    MailboxOpenFailed,
    /// Exact artifact bytes differ from the signed offline-authority commitment.
    #[error("mailbox artifact hash does not match its authority")]
    ArtifactHashMismatch,
    /// Corrected current time exceeds the signed admission-offer deadline.
    #[error("mailbox work offer has expired")]
    WorkOfferExpired,
    #[error("signing identity does not match the protocol body")]
    SigningIdentityMismatch,
    #[error("canonical protocol transcript could not be encoded")]
    CanonicalTranscriptFailed,
    #[error("packet payload exceeds the inline V1 limit")]
    PayloadTooLarge,
    #[error("packet has no recipient encryption target")]
    EmptyRecipients,
    #[error("packet has too many recipient encryption targets")]
    TooManyRecipients,
    #[error("packet recipient encryption targets are duplicated")]
    DuplicateRecipient,
    #[error("packet or recipient selector does not match the supplied key")]
    SelectorMismatch,
    #[error("packet key-wrap suite is unsupported")]
    UnsupportedKeyWrapSuite,
    #[error("content-key wrapping failed")]
    KeyWrapFailed,
    #[error("content-key unwrapping failed")]
    KeyUnwrapFailed,
    #[error("pairing confirmation failed")]
    PairingConfirmationFailed,
    #[error("pairing comparison failed")]
    PairingComparisonFailed,
    #[error("pairing recovery cryptographic verification failed")]
    PairingRecoveryFailed,
    #[error("packet payload encryption failed")]
    PayloadEncryptionFailed,
    #[error("packet payload decryption failed")]
    PayloadDecryptionFailed,
    #[error("packet signed expiry has elapsed")]
    PacketExpired,
    #[error("stream resume capability or session has expired")]
    StreamResumeExpired,
    #[error("packet has no key slot for this device")]
    RecipientSlotNotFound,
    #[error("manifest proof contains no signed governance evidence")]
    MissingGovernanceEvidence,
    #[error("live-audio media key-grant lease has expired")]
    MediaKeyGrantExpired,
}

impl From<EntropyError> for CryptoError {
    fn from(_: EntropyError) -> Self {
        Self::EntropyUnavailable
    }
}
