//! Signature checking only; Space membership and device lifetime are app decisions.
use crate::CryptoError;
use hub_core::{
    domains::{SignatureDomain, signature_preimage},
    reporting::{SignedReport, SignedReportStatus},
    wire::{Ed25519PublicKey, Ed25519Signature},
};
/// Both envelopes sign their canonical statement bytes as carried, so nothing is re-encoded.
fn verify(
    key: Ed25519PublicKey,
    domain: SignatureDomain,
    statement: &[u8],
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    let preimage = signature_preimage(domain, statement)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    crate::provider::verify_strict(key, &preimage, signature)
}
pub fn verify_space_report(
    key: Ed25519PublicKey,
    report: &SignedReport,
) -> Result<(), CryptoError> {
    let statement = report.statement.as_bytes();
    verify(
        key,
        SignatureDomain::SpaceReport,
        statement,
        report.signature,
    )
}
pub fn verify_space_report_status(
    key: Ed25519PublicKey,
    status: &SignedReportStatus,
) -> Result<(), CryptoError> {
    let statement = status.statement.as_bytes();
    verify(
        key,
        SignatureDomain::SpaceReportStatus,
        statement,
        status.signature,
    )
}
