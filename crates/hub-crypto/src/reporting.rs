//! Signature checking only; Space membership and device lifetime are app decisions.
use crate::CryptoError;
use hub_core::{
    domains::SignatureDomain,
    reporting::{SignedReport, SignedReportStatus},
    wire::Ed25519PublicKey,
};
pub fn verify_space_report(
    key: Ed25519PublicKey,
    report: &SignedReport,
) -> Result<(), CryptoError> {
    report
        .check()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        key,
        SignatureDomain::SpaceReport,
        &report
            .statement
            .decode()
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
        report.signature,
    )
}
pub fn verify_space_report_status(
    key: Ed25519PublicKey,
    status: &SignedReportStatus,
) -> Result<(), CryptoError> {
    status
        .check()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        key,
        SignatureDomain::SpaceReportStatus,
        &status
            .statement
            .decode()
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
        status.signature,
    )
}
