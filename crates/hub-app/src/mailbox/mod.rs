//! Mailbox client reducers and bounded orchestration; no Space delivery,
//! separate runtime or phone polling loop is introduced here (I02, I03, I18).

#![deny(missing_docs)]
#![deny(warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

/// Account-owned current fetch setup using shared admission and the existing receiver.
pub mod account_fetch;
/// Bounded resumable record acquisition over existing trusted sessions.
pub mod acquisition;
/// Paged current authority publication and complete verified assembly.
pub mod authority;
/// Current friend discovery and short/permanent code adapters.
pub mod codes;
/// Explicit application catalog ownership and current public discovery composition.
pub mod configuration;
/// Account-owned bounded slot connection and Auth setup on the shared transport.
pub mod connections;
/// Foreground current discovery import through configured pinned services.
pub(crate) mod discovery;
mod discovery_binding;
/// Later-store signup and independently collected current-device slot proofs.
pub mod enrollment;
/// One account-wide finite receive opportunity shared by existing lifecycle triggers.
pub mod fetch;
/// Fresh control composition from explicitly verified signup admissions.
pub mod initial_setup;
pub(crate) mod maintenance;
/// One-use author-excluded own-history composition in the existing history writer.
pub mod own_carrier;
/// Bounded grant-zero transmission on the existing account slot transport.
pub(crate) mod own_send;
/// Advisory pairing targets and slot proposals released at the authenticated handoff.
pub(crate) mod pairing;
/// In-memory proof-of-work progress for mailbox signup readers.
pub mod progress;
/// Optional delivery/read receipt batching without receipt feedback loops.
pub mod receipts;
/// Durable category-specific receive preparation behind bounded blocking work.
pub mod receive;
/// Foreground admission of verified requests into the existing relationship documents.
pub mod request_admission;
/// First-contact control completion outside notification wake budgets.
pub mod requests;
/// Shared account admission and transport resources across lifecycle owners.
pub(crate) mod resources;
/// Verified paged recovery assembly and atomic current-control restoration.
pub mod restore;
/// Option B send decisions and bounded retry pacing over durable repository state.
pub mod send;
/// Bounded ordinary own-history protection during explicit Quit.
pub mod topup;

/// Finite proof-preserving startup and foreground semantic replay.
pub mod parked;

/// Main-device verification, typed confirmation and provider replacement.
pub mod switching;
/// Device-held contact ticket issuance and exact control composition.
pub mod tickets;
