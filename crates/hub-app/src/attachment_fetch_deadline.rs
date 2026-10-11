//! Deadlines for the steps of an attachment fetch (a DM file, a Space file, a
//! Space avatar or a member photo) that have no other bound, so a fetch never
//! hangs: a step that outlives its deadline ends the fetch with an error that
//! names it ([`AttachmentFetchPhase`]), which the desktop shows as an
//! interrupted transfer the person can retry.
//!
//! - Connect: reaching a provider -- asking the Space's sessions who is
//!   connected. Dialing a DM sender and asking a Space holder for a permit
//!   have deadlines where they are made.
//! - Plan: reading what the store already holds of the file. Local; it waits
//!   only while a collection holds the store.
//! - Transfer: a DM file's GET, beyond the idle deadline every GET has
//!   (`hub_net::SPACE_BLOB_GET_IDLE_TIMEOUT`), so a sender that trickles
//!   bytes ends too. A Space file's ranges have a deadline per holder.
//! - Persist: pinning the fetched file and recording its custody, which waits
//!   for the blob barrier.

use std::{future::Future, time::Duration};

/// A step of an attachment fetch with a deadline of its own (see the module
/// doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentFetchPhase {
    Connect,
    Plan,
    Transfer,
    Persist,
}

impl std::fmt::Display for AttachmentFetchPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Connect => "connect",
            Self::Plan => "plan",
            Self::Transfer => "transfer",
            Self::Persist => "persist",
        })
    }
}

pub(crate) const CONNECT_DEADLINE: Duration = Duration::from_secs(15);
pub(crate) const PLAN_DEADLINE: Duration = Duration::from_secs(30);
pub(crate) const PERSIST_DEADLINE: Duration = Duration::from_secs(30);
/// What a DM file's transfer is given at least, and the slowest rate it is
/// given time for beyond that.
const TRANSFER_BASE: Duration = Duration::from_secs(60);
const TRANSFER_FLOOR_BYTES_PER_SECOND: u64 = 32 * 1_024;

/// The deadline of a DM file's whole transfer of `ciphertext_bytes`.
pub(crate) fn transfer_deadline(ciphertext_bytes: u64) -> Duration {
    TRANSFER_BASE.saturating_add(Duration::from_secs(
        ciphertext_bytes / TRANSFER_FLOOR_BYTES_PER_SECOND,
    ))
}

/// Runs `step`, ending it as `stalled(phase)` once `deadline` passes.
pub(crate) async fn within<T, E>(
    phase: AttachmentFetchPhase,
    deadline: Duration,
    step: impl Future<Output = Result<T, E>>,
    stalled: impl FnOnce(AttachmentFetchPhase) -> E,
) -> Result<T, E> {
    if let Ok(result) = tokio::time::timeout(deadline, step).await {
        return result;
    }
    tracing::warn!(%phase, ?deadline, "an attachment fetch step ran past its deadline");
    Err(stalled(phase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_step_that_never_finishes_ends_as_stalled_at_its_deadline() {
        let started = tokio::time::Instant::now();
        let result: Result<(), AttachmentFetchPhase> = within(
            AttachmentFetchPhase::Persist,
            PERSIST_DEADLINE,
            std::future::pending(),
            |phase| phase,
        )
        .await;
        assert_eq!(result, Err(AttachmentFetchPhase::Persist));
        assert_eq!(started.elapsed(), PERSIST_DEADLINE);
    }

    #[test]
    fn a_larger_file_gets_a_longer_transfer_deadline() {
        assert_eq!(transfer_deadline(0), TRANSFER_BASE);
        assert_eq!(
            transfer_deadline(20 * 1_024 * 1_024),
            TRANSFER_BASE + Duration::from_secs(640)
        );
    }
}
