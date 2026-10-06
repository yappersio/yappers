//! DM file network fetch (test round 1, T29h): fetching one file of a DM
//! this device received from the sender's device that holds it, through the
//! attachment fetcher `network/scoped_attachment.rs` hands out (R-DESK-2).

use hub_app::{AccountNetworkSupervisorError, DirectMessageAttachmentFetchError};

/// Test round 1, T29h.
#[derive(Debug, thiserror::Error)]
pub enum DesktopDmAttachmentFetchNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Fetch(#[from] DirectMessageAttachmentFetchError),
}
