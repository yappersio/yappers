//! Mailbox cryptographic boundary; no I/O or persistence. MB-KEYS, MB-RETRY,
//! MB-AUTH: caller-owned canonical bytes retain extensions in every transcript.

#![deny(missing_docs)]
#![deny(warnings)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![deny(clippy::panic, clippy::indexing_slicing)]

mod account_card;
mod artifact;
mod contact_verify;
mod request_author;
pub use request_author::{RequestSigner, verify_live_request_signature};
mod copy_id;
mod enrollment;
mod governance_crypto;
mod hpke;
mod issue;
pub use issue::{verify_roster_account_binding, verify_signup_account};
mod issue_control;
mod issue_device;
mod keys;
pub use governance_crypto::verify_mailbox_governance_operation;
mod mrs;
mod nested_proof;
mod opaque;
mod record_context;
mod record_signatures;
mod records;
mod recovery_pages;
mod request_seal;
mod root_auth;
mod roster_verify;
mod seal;
mod service;
mod signatures;
mod slot_proposals;
mod verify;
mod work_admission;

pub use account_card::{verify_account_card_for_current_manifest, verify_account_card_signature};
pub use artifact::{
    AuthenticatedArtifact, AuthenticatedUnknownArtifact, VerifiedPacketArtifact,
    VerifiedReceiptArtifact, verify_packet_artifact, verify_receipt_artifact,
};
pub use contact_verify::{
    VerifiedPeerMailboxAccess, verify_bootstrap_access, verify_contact_ticket,
    verify_exchange_for_current_manifest, verify_peer_mailbox_access,
    verify_received_ticket_for_current_manifest, verify_request_author,
    verify_request_for_current_manifest, verify_ticket_for_current_manifest,
};
pub use copy_id::{authority_access_hash, authority_read_id, copy_id, receipt_logical_id, slot_id};
pub use enrollment::{EnrollmentReadiness, enrollment_readiness};
pub use issue_control::verify_catalog_entry;
pub use keys::{
    MailboxRecipientKey, MailboxRootSecrets, MailboxSigningKey, MailboxSigningSeed, derive_slot_key,
};
pub use mrs::MailboxSecret;
pub use nested_proof::{verify_record_get, verify_signup_describe};
pub use opaque::verify_opaque_inner;
pub use record_context::RecordPageContext;
pub use record_signatures::{
    verify_account_authority_start, verify_record_head, verify_recovery_start,
};
pub use records::{open_authority_page, record_digest, seal_authority_page};
pub use recovery_pages::{
    RECOVERY_CHUNK_BYTES, RecoveryPages, open_recovery_page, open_recovery_pages,
    seal_recovery_page, seal_recovery_pages,
};
pub use request_seal::{REQUEST_LIFETIME_MS, RequestReceiver, request_header, seal_request};
pub use roster_verify::verify_roster;
pub use seal::{SealedOuter, open_outer, retry_entropy, seal_outer};
pub use service::{DESCRIPTOR_LIFETIME_MS, verify_service_description};
pub use signatures::{
    PersistentDomain, command_transcript, session_context, verify_command,
    verify_device_certificate, verify_persistent, verify_request_bootstrap, verify_signup,
};
pub use slot_proposals::{
    EnrollmentSigner, SlotProposalContext, VerifiedSlotProposals, verify_enrollment_offer,
    verify_pairing_slot_proposals, verify_slot_proposal_batch,
};
pub use verify::{
    VerifiedDeviceCertificate, VerifiedOfflineAuthority, verify_activation, verify_certificate,
    verify_offline_authority,
};
pub use work_admission::{
    VerifiedWorkOffer, WorkBinding, evaluate_work_solution, request_work_binding,
    signup_work_binding, verify_work_offer_bindings,
};

use crate::CryptoError;

fn tx(domain: &str, fields: &[&[u8]]) -> Result<Vec<u8>, CryptoError> {
    hub_core::mailbox::transcript::transcript(domain, fields)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

fn scalar(value: impl serde::Serialize) -> Result<Vec<u8>, CryptoError> {
    postcard::to_allocvec(&value).map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

// Encoding deliberately preserves unknown critical fields. Typed authority must
// additionally pass the current reader, including each bounded nested child.

#[cfg(test)]
mod tests;

#[cfg(test)]
mod verification_tests;

#[cfg(test)]
mod contact_tests;

#[cfg(test)]
mod roster_tests;

#[cfg(test)]
mod artifact_tests;

#[cfg(test)]
mod critical_tests;
#[cfg(test)]
mod request_seal_goldens;
#[cfg(test)]
mod request_seal_tests;
#[cfg(test)]
mod request_tamper_tests;
#[cfg(test)]
mod seal_nonce_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod signature_domain_tests;
#[cfg(test)]
mod typed_control_tests;
#[cfg(test)]
mod typed_device_tests;
#[cfg(test)]
mod typed_record_fixtures;
#[cfg(test)]
mod typed_record_tests;
#[cfg(test)]
mod typed_vectors;

#[cfg(test)]
mod transcript_vectors;

#[cfg(test)]
mod opaque_tests;

#[cfg(test)]
mod unknown_artifact_tests;
