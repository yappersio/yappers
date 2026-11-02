//! Adapter scheduling choices within abuse-and-capacity.md transport ceilings.

use std::time::Duration;

// These bounds limit local scheduling state independently of byte reservations.
pub(super) const MAX_ACTIVE_REQUESTS: usize = 32;
pub(super) const MAX_LIVE_SESSIONS: usize = 32;
pub(super) const MAX_GET_RESULTS: usize = 64;
pub(super) const ACCEPTED_STREAMS: usize = crate::ProtocolLimits::mailbox_service().max_bi_streams;
pub(super) const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const RETRY_AFTER_MS: u32 = 1_000;
