//! Service-owned identities, native physical headroom and injectable dedicated-server clocks.

use super::ServiceConfigError;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox::ids::StoreId,
};
use hub_crypto::mailbox::MailboxSigningKey;
use hub_mailbox_store::{ClockSample, StoreConfig};
use hub_ops_stats::GeoIp;
use std::{
    io,
    path::Path,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// A server wall/monotonic sample; None means the clock cannot provide a bounded reading.
pub type ClockSource = Arc<dyn Fn() -> Option<ClockSample> + Send + Sync>;

/// Server-owned keys and advertised routing hints; this does not register a product listener.
pub struct ServiceConfig {
    pub(super) process_ownership: Option<Arc<dyn Send + Sync>>,
    pub(super) service_key: Arc<MailboxSigningKey>,
    pub(super) endpoint_key: Arc<MailboxSigningKey>,
    pub(super) clock: ClockSource,
    pub(super) region: BoundedBytes<32>,
    pub(super) relays: BoundedVec<BoundedBytes<512>, 4>,
    pub(super) relay_hint: BoundedBytes<256>,
    pub(super) push_enabled: bool,
    pub(super) stats_enabled: bool,
    pub(super) stats_geoip: Option<Arc<GeoIp>>,
    pub(super) allowed_accounts: std::collections::BTreeSet<hub_core::ids::AccountId>,
}

impl ServiceConfig {
    pub(crate) fn hold_process_lock<T: Send + Sync + 'static>(mut self, owner: Arc<T>) -> Self {
        self.process_ownership = Some(owner);
        self
    }

    /// Uses explicit stable service and transport identities with an injected clock.
    pub fn new(
        service_key: MailboxSigningKey,
        endpoint_key: MailboxSigningKey,
        clock: ClockSource,
    ) -> Result<Self, ServiceConfigError> {
        Ok(Self {
            process_ownership: None,
            service_key: Arc::new(service_key),
            endpoint_key: Arc::new(endpoint_key),
            clock,
            region: BoundedBytes::new(Vec::new()).map_err(|_| ServiceConfigError::Region)?,
            relays: BoundedVec::new(Vec::new()).map_err(|_| ServiceConfigError::RelayCount)?,
            relay_hint: BoundedBytes::new(Vec::new()).map_err(|_| ServiceConfigError::RelayHint)?,
            push_enabled: false,
            stats_enabled: false,
            stats_geoip: None,
            allowed_accounts: Default::default(),
        })
    }

    /// Advertises a bounded UTF-8 region label and routing hints without granting relay trust.
    pub fn routing(
        mut self,
        region: &str,
        relays: Vec<Vec<u8>>,
        relay_hint: Vec<u8>,
    ) -> Result<Self, ServiceConfigError> {
        self.region = BoundedBytes::new(region.as_bytes().to_vec())
            .map_err(|_| ServiceConfigError::Region)?;
        self.relays = BoundedVec::new(
            relays
                .into_iter()
                .map(BoundedBytes::new)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| ServiceConfigError::Relay)?,
        )
        .map_err(|_| ServiceConfigError::RelayCount)?;
        self.relay_hint =
            BoundedBytes::new(relay_hint).map_err(|_| ServiceConfigError::RelayHint)?;
        Ok(self)
    }

    /// Sets the optional R5 hint only when the hosting service has configured its gateway worker.
    pub const fn push_enabled(mut self, enabled: bool) -> Self {
        self.push_enabled = enabled;
        self
    }

    /// Enables the aggregate hot-path observations only when `/stats` is served.
    pub const fn stats_enabled(mut self, enabled: bool) -> Self {
        self.stats_enabled = enabled;
        self
    }

    /// Enables coarse country counts from an already parsed local GeoIP table.
    pub fn stats_geoip(mut self, geoip: Option<Arc<GeoIp>>) -> Self {
        self.stats_geoip = geoip;
        self
    }

    /// Whether this mailbox is public: open signup with the public defences.
    pub fn is_public(&self) -> bool {
        self.allowed_accounts.is_empty()
    }

    /// Restricts allocation owners (a PRIVATE mailbox); friends still use
    /// their existing write grants. Empty keeps the mailbox PUBLIC.
    pub fn allowed_accounts(
        mut self,
        accounts: std::collections::BTreeSet<hub_core::ids::AccountId>,
    ) -> Self {
        self.allowed_accounts = accounts;
        self
    }

    /// Creates the reference store profile with a real native filesystem probe.
    pub fn store_config(&self, store_id: StoreId) -> StoreConfig {
        let mut config = StoreConfig::reference(
            store_id,
            self.service_key.public_key(),
            self.endpoint_key.public_key(),
        );
        let ownership = self.process_ownership.clone();
        config.allowed_accounts = self.allowed_accounts.clone();
        config.capacity_probe = Some(Arc::new(move |path| {
            // Store-only blocking jobs can outlive the service future. Their
            // StoreConfig must retain the same instance lock until the DB closes.
            let _keepalive = ownership.as_ref();
            native_capacity_probe(path)
        }));
        config
    }
}

/// Builds one monotonic origin shared by store opening and every service request.
pub fn system_clock() -> ClockSource {
    let started = Instant::now();
    Arc::new(move || {
        Some(ClockSample {
            wall_ms: u64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()?
                    .as_millis(),
            )
            .ok()?,
            monotonic_ms: u64::try_from(started.elapsed().as_millis()).ok()?,
        })
    })
}

/// Reads available filesystem bytes using the platform APIs already used by the account store.
pub fn native_capacity_probe(path: &Path) -> io::Result<u64> {
    let directory = if path.is_dir() {
        path
    } else {
        path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "database has no parent directory",
            )
        })?
    };
    available_bytes(directory)
}

#[cfg(windows)]
fn available_bytes(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
    let path = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut available = 0;
    // SAFETY: path is NUL terminated and the writable output outlives the synchronous call.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut available), None, None) }
        .map_err(io::Error::other)?;
    Ok(available)
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in filesystem path"))?;
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated and value points to writable storage for one statvfs result.
    if unsafe { libc::statvfs(path.as_ptr(), value.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful statvfs call initialized the complete result.
    let value = unsafe { value.assume_init() };
    let available = u128::from(value.f_bavail);
    let fragment = u128::from(value.f_frsize);
    let bytes = available
        .checked_mul(fragment)
        .ok_or_else(|| io::Error::other("filesystem free byte count overflows"))?;
    u64::try_from(bytes).map_err(io::Error::other)
}

#[cfg(not(any(unix, windows)))]
fn available_bytes(_: &Path) -> io::Result<u64> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "native filesystem probe unavailable",
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn config() -> ServiceConfig {
        ServiceConfig::new(
            MailboxSigningKey::from_seed([1; 32].into()),
            MailboxSigningKey::from_seed([2; 32].into()),
            Arc::new(|| None),
        )
        .unwrap()
    }
    #[test]
    fn routing_bounds_report_specific_configuration_errors() {
        assert!(matches!(
            config().routing(&"a".repeat(33), vec![], vec![]),
            Err(ServiceConfigError::Region)
        ));
        assert!(matches!(
            config().routing("", vec![vec![1; 513]], vec![]),
            Err(ServiceConfigError::Relay)
        ));
        assert!(matches!(
            config().routing("", vec![vec![]; 5], vec![]),
            Err(ServiceConfigError::RelayCount)
        ));
        assert!(matches!(
            config().routing("", vec![], vec![1; 257]),
            Err(ServiceConfigError::RelayHint)
        ));
    }
}
