//! Immutable small-avatar blobs, retained by account and BLAKE3 hash.

use std::{
    collections::BTreeMap,
    fmt,
    io::{Read, Write},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use hub_core::{
    domain::ProfileSmallAvatar,
    ids::{AccountId, IrohEndpointId, ProfilePhotoHash},
    limits::PROFILE_SMALL_AVATAR_BYTES,
    profile_avatar::{ProfileAvatarBlobRef, inspect_small_avatar},
    wire::ContactState,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, endpoint_addr_from_device_route};

use crate::HubApp;

pub(crate) const PROFILE_PHOTO_ALPN: &[u8] = hub_core::ALPN_PROFILE_PHOTO;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(15);
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(3);

#[cfg(test)]
type BeforePhotoSendHook = Box<dyn FnOnce() + Send>;
#[cfg(test)]
fn before_send_hooks()
-> &'static std::sync::Mutex<std::collections::BTreeMap<usize, BeforePhotoSendHook>> {
    // Independent fixtures can deliberately use the same recovery words.
    // Bind hooks to their exact App, not that shared account identity. Each
    // hook owns an Arc to its App, preventing pointer reuse while registered.
    static HOOKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<usize, BeforePhotoSendHook>>,
    > = std::sync::OnceLock::new();
    HOOKS.get_or_init(Default::default)
}

/// The photo providers each App dialed, by the App's address, as the
/// before-send hooks are bound: a test reads whom an App asked for a photo.
#[cfg(test)]
fn photo_dial_counts() -> &'static std::sync::Mutex<std::collections::BTreeMap<usize, u64>> {
    static DIALS: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<usize, u64>>> =
        std::sync::OnceLock::new();
    DIALS.get_or_init(Default::default)
}

#[cfg(test)]
fn note_photo_dial(app: &Arc<HubApp>) {
    *photo_dial_counts()
        .lock()
        .unwrap()
        .entry(Arc::as_ptr(app) as usize)
        .or_default() += 1;
}

/// How many photo providers `app` dialed.
#[cfg(test)]
fn photo_dials(app: &Arc<HubApp>) -> u64 {
    photo_dial_counts()
        .lock()
        .unwrap()
        .get(&(Arc::as_ptr(app) as usize))
        .copied()
        .unwrap_or(0)
}

#[derive(Debug, thiserror::Error)]
pub enum ProfilePhotoError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("profile photo is invalid or does not match its hash and length")]
    Invalid,
    #[error("profile photo participant is not currently authorized")]
    Unauthorized,
    #[error("profile photo authority is unavailable")]
    Authority(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("profile photo clock is unavailable")]
    Clock,
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    Frame(#[from] hub_net::FrameIoError),
    #[error(transparent)]
    Connect(#[from] hub_net::HubConnectError),
    #[error(transparent)]
    Stream(#[from] hub_net::HubStreamError),
    #[error("profile photo transport failed")]
    Transport,
}

mod custody;
mod protocol;
mod recovery;
#[cfg(test)]
mod tests;

#[cfg(test)]
use custody::PHOTO_VERIFICATIONS;
#[cfg(test)]
use custody::hex;
use custody::{photo_path, verify};
pub(crate) use custody::{read_photo, store_photo};
pub(crate) use protocol::ProfilePhotoHandler;
pub use protocol::fetch_profile_photo;
// The account-backup exchange authorizes and dials friends exactly as photo transfers do.
pub(crate) use protocol::{authorize, participants, provider_address};
pub(crate) use recovery::ProfilePhotoRuntime;
#[cfg(test)]
use recovery::*;
#[cfg(test)]
#[path = "profile_photo/recovery_scheduler_tests.rs"]
mod recovery_scheduler_tests;
#[cfg(test)]
#[path = "profile_photo/retention_tests.rs"]
mod retention_tests;
