//! Unlocking the app password's device vault with a fingerprint or face (Android).
//!
//! The device vault's data key, which the app password wraps (`app_password.rs`), is wrapped a
//! second time by a platform key that releases it only after a strong biometric check
//! (`AndroidBiometricEngine.kt`). That wrap lives here, in a small sidecar file beside the vault,
//! bound to the exact vault record: any re-seal (a new or removed password) makes it stale, and
//! it is deleted then too. The platform key is invalidated by a newly enrolled biometric, which
//! turns the unlock off. The data key itself never rests unwrapped and never reaches the webview.
//!
//! The biometric unlock is offered only when all of these hold (see [`offer`]):
//! - an app password is set and the sidecar matches this account and the current vault record;
//! - the app password was entered since the phone last booted;
//! - fewer than [`MAX_BIOMETRIC_FAILURES`] biometric failures since that entry.
//!
//! Otherwise the app password is required, exactly as without this feature. A biometric unlock
//! carries no password, so the deadhand's duress password stays password-only.

use std::path::{Path, PathBuf};

use hub_core::ids::AccountId;
use hub_crypto::{VaultPassword, VaultProtectorKind, VaultRecordKind};
use hub_store::{LocalIdentity, VaultKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{HubApp, app_password::AppPasswordError, local_device};

const SIDECAR_FILE: &str = "device-vault-biometric.v1";
const SIDECAR_VERSION: u16 = 1;
/// Failed biometric attempts after which the app password is required again.
pub const MAX_BIOMETRIC_FAILURES: u8 = 5;

/// The data key wrapped by the biometric-bound platform key (AES-256-GCM: 32 bytes and a tag).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BiometricWrap {
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

/// What the platform needs to unwrap the key: the wrap and the additional data it is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiometricMaterial {
    pub aad: [u8; 32],
    pub wrap: BiometricWrap,
}

/// Whether the biometric unlock may be offered now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiometricOffer {
    /// Not turned on, or its wrap no longer matches this vault.
    Off,
    /// Turned on, but the app password is needed first (a reboot, too many failures).
    PasswordRequired,
    Offered,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Sidecar {
    pub(crate) version: u16,
    pub(crate) account: [u8; 32],
    pub(crate) binding: [u8; 32],
    pub(crate) wrap: BiometricWrap,
    /// The boot the app password was last entered in.
    pub(crate) password_boot: String,
    pub(crate) failures: u8,
}

/// The rule of the module doc, on plain facts.
pub(crate) fn offer(
    sidecar: Option<&Sidecar>,
    account: &[u8; 32],
    binding: &[u8; 32],
    boot: Option<&str>,
    password_set: bool,
) -> BiometricOffer {
    let Some(sidecar) = sidecar.filter(|_| password_set) else {
        return BiometricOffer::Off;
    };
    if sidecar.version != SIDECAR_VERSION
        || &sidecar.account != account
        || &sidecar.binding != binding
    {
        return BiometricOffer::Off;
    }
    if boot.is_none_or(|boot| boot != sidecar.password_boot)
        || sidecar.failures >= MAX_BIOMETRIC_FAILURES
    {
        return BiometricOffer::PasswordRequired;
    }
    BiometricOffer::Offered
}

/// The additional data the platform wrap is bound to: this account and this vault record.
pub(crate) fn wrap_aad(account: &[u8; 32], binding: &[u8; 32]) -> [u8; 32] {
    let mut input = [0_u8; 64];
    input[..32].copy_from_slice(account);
    input[32..].copy_from_slice(binding);
    blake3::derive_key("hub.device-vault-biometric-aad.v1", &input)
}

/// This boot's identity; `None` where the system does not tell one (no biometric unlock there).
pub(crate) fn current_boot() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        use std::ffi::{c_char, c_int, c_long, c_void};
        unsafe extern "C" {
            fn sysctlbyname(
                name: *const c_char,
                old: *mut c_void,
                len: *mut usize,
                new: *mut c_void,
                new_len: usize,
            ) -> c_int;
        }
        // Darwin timeval: time_t is long, suseconds_t is int (including on arm64).
        #[repr(C)]
        struct BootTime {
            seconds: c_long,
            microseconds: c_int,
        }
        let mut boot = BootTime {
            seconds: 0,
            microseconds: 0,
        };
        let mut length = std::mem::size_of::<BootTime>();
        // iOS 18 removed apps' access to kern.bootsessionuuid. Use the public boot
        // timestamp, without rounding or tolerance. Clock corrections can require the
        // password again; never guess that two different timestamps mean the same boot.
        let result = unsafe {
            sysctlbyname(
                c"kern.boottime".as_ptr(),
                (&mut boot as *mut BootTime).cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        if result != 0 || length != std::mem::size_of::<BootTime>() {
            tracing::warn!(result, length, "iOS biometric boot time unavailable");
            return None;
        }
        return ios_boot_stamp(boot.seconds, boot.microseconds);
    }
    #[cfg(target_os = "android")]
    {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|boot| boot.trim().to_owned())
            .filter(|boot| !boot.is_empty() && boot.len() <= 64)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        None
    }
}

#[cfg(any(target_os = "ios", test))]
fn ios_boot_stamp(seconds: i64, microseconds: i32) -> Option<String> {
    (seconds > 0 && (0..1_000_000).contains(&microseconds))
        .then(|| format!("ios-boot:{seconds}:{microseconds}"))
}

fn sidecar_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SIDECAR_FILE)
}

pub(crate) fn read_sidecar(data_dir: &Path) -> Option<Sidecar> {
    let bytes = std::fs::read(sidecar_path(data_dir)).ok()?;
    if bytes.len() > 1024 {
        return None;
    }
    postcard::from_bytes(&bytes).ok()
}

pub(crate) fn write_sidecar(data_dir: &Path, sidecar: &Sidecar) -> std::io::Result<()> {
    let path = sidecar_path(data_dir);
    if let Some(existing) = read_sidecar(data_dir)
        && existing.version > SIDECAR_VERSION
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "biometric settings were written by a newer app",
        ));
    }
    let bytes = postcard::to_allocvec(sidecar).map_err(std::io::Error::other)?;
    let staged = path.with_extension("tmp");
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, &path)
}

pub(crate) fn remove_sidecar(data_dir: &Path) {
    let _ = std::fs::remove_file(sidecar_path(data_dir));
}

fn device_key(identity: LocalIdentity) -> VaultKey {
    VaultKey::new(identity.account_id(), VaultRecordKind::Device)
}

fn account_bytes(account: AccountId) -> [u8; 32] {
    *account.as_bytes()
}

impl HubApp {
    /// The current vault record's binding, and whether it is password-sealed.
    fn biometric_binding(
        &self,
        identity: LocalIdentity,
    ) -> Result<([u8; 32], bool), AppPasswordError> {
        let record = self
            .store()
            .vault()
            .load(device_key(identity))
            .map_err(AppPasswordError::Store)?;
        let binding = record
            .record()
            .biometric_binding()
            .map_err(AppPasswordError::Vault)?;
        Ok((
            binding,
            record.protector_kind() == VaultProtectorKind::PasswordArgon2id,
        ))
    }

    /// Whether the biometric unlock may be offered now (module doc).
    pub fn biometric_unlock_offer(&self) -> Result<BiometricOffer, AppPasswordError> {
        let identity = self.app_password_identity()?;
        let (binding, password_set) = self.biometric_binding(identity)?;
        let sidecar = read_sidecar(self.store().data_dir());
        Ok(offer(
            sidecar.as_ref(),
            &account_bytes(identity.account_id()),
            &binding,
            current_boot().as_deref(),
            password_set,
        ))
    }

    /// Turning the unlock on, step one: the app password gives the data key (its throttle counts
    /// the attempt), with the additional data the platform must bind its wrap to.
    pub async fn begin_biometric_unlock(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(Zeroizing<[u8; 32]>, [u8; 32]), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        let identity = self.app_password_identity()?;
        let (binding, password_set) = self.biometric_binding(identity)?;
        if !password_set {
            return Err(AppPasswordError::NotSet);
        }
        let key = device_key(identity);
        let store = std::sync::Arc::clone(&self.store);
        let dek = crate::app_password::blocking(move || {
            store
                .vault()
                .device_dek_with_password(key, &password, now_ms)
        })
        .await?
        .map_err(|error| self.password_unlock_error(key, error, now_ms))?;
        Ok((
            dek,
            wrap_aad(&account_bytes(identity.account_id()), &binding),
        ))
    }

    /// Step two: keeps the platform's wrap, bound to the current record, as entered this boot.
    pub fn finish_biometric_unlock(&self, wrap: BiometricWrap) -> Result<(), AppPasswordError> {
        if wrap.ciphertext.len() != 48 {
            return Err(AppPasswordError::KeystoreFailed);
        }
        let identity = self.app_password_identity()?;
        let (binding, password_set) = self.biometric_binding(identity)?;
        if !password_set {
            return Err(AppPasswordError::NotSet);
        }
        let boot = current_boot().ok_or(AppPasswordError::KeystoreUnavailable)?;
        let sidecar = Sidecar {
            version: SIDECAR_VERSION,
            account: account_bytes(identity.account_id()),
            binding,
            wrap,
            password_boot: boot,
            failures: 0,
        };
        write_sidecar(self.store().data_dir(), &sidecar)
            .map_err(|_| AppPasswordError::KeystoreFailed)
    }

    /// The wrap to unlock with, only while the unlock is offered.
    pub fn biometric_unlock_material(&self) -> Result<Option<BiometricMaterial>, AppPasswordError> {
        if self.biometric_unlock_offer()? != BiometricOffer::Offered {
            return Ok(None);
        }
        let identity = self.app_password_identity()?;
        let Some(sidecar) = read_sidecar(self.store().data_dir()) else {
            return Ok(None);
        };
        Ok(Some(BiometricMaterial {
            aad: wrap_aad(&sidecar.account, &sidecar.binding),
            wrap: sidecar.wrap,
        })
        .filter(|_| sidecar.account == account_bytes(identity.account_id())))
    }

    /// Opens the device vault with the data key the biometric check released, as a correct
    /// password entry would (the vault stays open for the process). Only while it is offered.
    pub async fn unlock_app_with_biometric(
        &self,
        dek: Zeroizing<[u8; 32]>,
        now_ms: u64,
    ) -> Result<(), AppPasswordError> {
        let _operation = self.app_password.operations.lock().await;
        if self.biometric_unlock_offer()? != BiometricOffer::Offered {
            return Err(AppPasswordError::CurrentRequired);
        }
        let identity = self.app_password_identity()?;
        let record = self
            .store()
            .vault()
            .load(device_key(identity))
            .map_err(AppPasswordError::Store)?;
        let vault = record
            .record()
            .unlock_device_with_dek(&dek)
            .map_err(AppPasswordError::Vault)?;
        drop(dek);
        let device = local_device::validate_unlocked(identity, vault)?;
        self.record_deadhand_unlock(now_ms)?;
        self.replace_app_password_open(Some(device));
        if let Some(previous) = self.replace_app_password_open_root(None) {
            previous.lock();
        }
        Ok(())
    }

    /// Counts failed biometric attempts toward [`MAX_BIOMETRIC_FAILURES`].
    pub fn record_biometric_failures(&self, failures: u8) {
        let data_dir = self.store().data_dir();
        if let Some(mut sidecar) = read_sidecar(data_dir) {
            sidecar.failures = sidecar
                .failures
                .saturating_add(failures)
                .min(MAX_BIOMETRIC_FAILURES);
            let _ = write_sidecar(data_dir, &sidecar);
        }
    }

    /// Turns the unlock off: the wrap is gone (the platform key goes with the native side).
    pub fn disable_biometric_unlock(&self) {
        remove_sidecar(self.store().data_dir());
    }

    /// A correct app password entry: this boot may offer the unlock again, failures reset.
    pub(crate) fn biometric_password_entered(&self) {
        let data_dir = self.store().data_dir();
        let (Some(mut sidecar), Some(boot)) = (read_sidecar(data_dir), current_boot()) else {
            return;
        };
        sidecar.password_boot = boot;
        sidecar.failures = 0;
        let _ = write_sidecar(data_dir, &sidecar);
    }
}

#[cfg(test)]
#[path = "biometric_unlock_tests.rs"]
mod tests;
