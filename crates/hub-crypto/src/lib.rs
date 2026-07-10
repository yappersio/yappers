//! Account, device, session, and vault cryptography boundary.
//!
//! Phase 00 does not select or simulate cryptographic primitives. Phase 02
//! fills this crate after the crypto ADR and test vectors are approved.

pub const CRATE_ROLE: &str = "keys, signatures, encryption, and vault boundary";
