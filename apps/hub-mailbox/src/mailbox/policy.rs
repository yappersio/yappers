//! Adapter policy from docs/design/mailbox/abuse-and-capacity.md, Server work and Argon2 under load.

use std::time::Duration;

pub(super) const MAX_OPERATIONS: usize = 32;
pub(super) const MAX_QUEUED_OPERATIONS: usize = 32;
pub(super) const MAX_ORDINARY_OPERATIONS: usize = 24;
pub(super) const MAX_CONTROL_OPERATIONS: usize = 4;
pub(super) const MAX_PUBLIC_OPERATIONS: usize = 2;
pub(super) const MAX_INVITATION_OPERATIONS: usize = 1;
pub(super) const MAX_SIGNUP_OPERATIONS: usize = 1;
pub(super) const MAX_SOURCE_OPERATIONS: usize = 4;
pub(super) const MAX_ALLOCATION_OPERATIONS: usize = 3;
/// MS-5: requests not yet authorized (strangers, grant writes before their
/// signature is checked) take at most this many of an allocation's slots, so
/// the account's own authenticated session always finds one free.
pub(super) const MAX_ALLOCATION_UNAUTHENTICATED: usize = MAX_ALLOCATION_OPERATIONS - 1;
pub(super) const MAX_ALLOCATION_STRANGERS: usize = 1;
pub(super) const RETRY_AFTER_MS: u32 = 1_000;
pub(super) const MAINTENANCE_BACKOFF: Duration = Duration::from_secs(1);
pub(super) const DESCRIPTOR_REFRESH_MARGIN_MS: u64 = 300_000;
pub(super) const WORK_OFFER_LIFETIME_MS: u64 = 120_000;
// Disposable pre-Argon2 refusal state; live entries are never evicted to admit new nonces.
pub(super) const MAX_WORK_ATTEMPTS: usize = 4_096;
// Preserve each isolated verification lane's share when the other purpose is attacked.
pub(super) const MAX_WORK_ATTEMPTS_PER_PURPOSE: usize = MAX_WORK_ATTEMPTS / 2;
pub(super) const MAX_INVALID_SOLUTIONS: u8 = 3;
