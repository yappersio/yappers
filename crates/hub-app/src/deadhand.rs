//! The deadhand pack (test round 1, T44): three ways to wipe everything this
//! app keeps on this device, as Briar's panic button, GrapheneOS's duress PIN
//! and Telegram's "delete my account if away for" do. Each needs an app
//! password (`app_password.rs`): without one, none can be turned on, and
//! removing the password turns every one off first.
//!
//! - The panic shortcut: the desktop registers it system-wide and asks for
//!   the app password; the right one wipes ([`HubApp::confirm_deadhand_wipe`]).
//!   A wrong one counts toward the password's backoff.
//! - The duress password: a second password. Entered where the app password
//!   unlocks the app, it wipes instead ([`crate::AppPasswordEntry::Duress`]).
//!   Every entry derives both (the vault's Argon2id and this verifier's, at
//!   the same parameters) in one blocking task under the vault's backoff, so
//!   neither the time taken nor a refusal tells them apart.
//! - The inactivity timer: 3, 7, 14, 30 or 90 days without the app unlocked
//!   wipes at the next start, before the store opens ([`deadhand_start`]),
//!   or while the app runs locked ([`HubApp::deadhand_inactivity_due`]). It
//!   counts from the last time the app was known unlocked: a password entry,
//!   a password set or changed, a trigger changed, or a presence the desktop
//!   records while unlocked and when it locks. The settings file is plain so
//!   the check needs no key: moving the clock back, or deleting the file,
//!   defeats it. An independent plain activity record commits before an unlock is
//!   acknowledged and survives settings staging failures. Startup reads it too.
//!   A file that does not read counts as no trigger.
//!
//!   The clock alone never wipes: the first check past the period only arms
//!   the wipe ([`WIPE_GRACE_MS`]), and a check at least that long after it
//!   wipes. A clock that jumped forward (a dead RTC battery, a time set by
//!   hand) so leaves a day of real time, and a second start, to unlock in;
//!   any unlock disarms.
//!
//!   CLK-A7: the period is the inactive time this device counted, not the
//!   distance between two wall readings ([`Progress`]), measured with the
//!   shared elapsed counter ([`ElapsedCounter`]). While the app runs, each
//!   check counts the monotonic time since the last one; where the wall
//!   clock ran further (a suspend, where the monotonic clock stops, or a
//!   jump), and between runs (the device off, the app closed), the wall
//!   clock's lead counts too, kept apart as counted by the wall alone. A wall
//!   clock seen moving back takes back at most that wall-only part, never
//!   time the monotonic clock counted, and the counter starts anew at its
//!   reading, so the wall clock counts on from there: a jump corrected
//!   before the grace ends never wipes, a clock set back again and again
//!   never postpones the wipe, and an activity signed on a clock since set
//!   back postpones it by one period at most.
//!   A clock that booted in the past and is set right later (a dead CMOS
//!   battery, an hour offline, then NTP, in the same run or after a restart)
//!   earns no wall-only time for the years it returns over: after the counter
//!   recovers from a reading it held for too long, a rise up to that old
//!   reading counts only the monotonic time, the ceiling is kept in the
//!   counter's file so a restart honours it too, and wall-only time is at most
//!   one step per real hour.
//!   Residual threat: two forward jumps with a restart between them can still
//!   arm and then wipe, since between runs only wall time exists.
//!
//! Turning a trigger on needs proof that the account outlives the wipe:
//! three recovery words from this device's root vault, or another active
//! device of the account. Settings are per device: another device of the
//! account keeps its own, and a wipe here touches only this data directory
//! and the folders Start fresh moved aside from it ([`is_moved_aside_name`]).
//!
//! ## The wipe
//!
//! A marker file makes the wipe durable: once it is written, the next start
//! finishes the wipe whatever happened in between ([`deadhand_start`]). The
//! keys go first: every OS keystore credential a vault record names, then the
//! vault files, so a crash from there on leaves nothing this device can open.
//! The same goes for every folder Start fresh moved aside next to the data
//! directory (`<name>.moved-<stamp>`): its credentials and vault files go with
//! the live ones, and the whole folder is deleted with the rest.
//! The WebView profile is staged into the data directory first, so the same
//! deletion takes the device inbox and UI storage after the keys are gone. A
//! profile that cannot move never keeps the wipe incomplete and never
//! quarantines the store: the desktop retries the profile alone before any
//! window opens, and a platform without such a point leaves it as a residual
//! (`docs/security/data-at-rest.md`).
//! The rest of the data directory goes at the next start, before the store
//! opens (the running process holds it open): the desktop restarts itself
//! right after [`HubApp::begin_deadhand_wipe`], and the app then starts at
//! onboarding as if newly installed.
//!
//! The store is encrypted at rest (ADR 0067): the databases, documents,
//! stickers, photos and logs are ciphertext under one data-at-rest key that
//! the OS keystore seals, and the wipe removes that key together with the
//! device key. Deleting a file on an SSD can still leave its blocks readable
//! to forensic tools until the drive reuses them. Other
//! people keep their copies: DMs on the friend's devices, Space histories on
//! the members'. No device revocation goes out: governance has no
//! self-revocation a device key can sign (only a root key revokes).

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use hub_core::time::elapsed::{ElapsedCounter, Sample};
use hub_crypto::{
    MAX_PASSWORD_VERIFIER_BYTES, OsEntropy, PasswordVerifier, UnlockThrottle, VaultError,
    VaultPassword, VaultRecordKind,
};
use hub_store::{LocalIdentity, StoreError, VaultKey, read_vault_records, remove_vault_directory};

use crate::{
    AccountDeviceList, AppPasswordError, BACKUP_VERIFICATION_WORDS, DeviceAuthorityStatus, HubApp,
    app_password::{PasswordCheck, blocking},
};

/// The periods the inactivity timer offers, in days.
pub const DEADHAND_INACTIVITY_DAYS: [u16; 5] = [3, 7, 14, 30, 90];
/// The longest panic shortcut, in bytes.
pub const MAX_PANIC_SHORTCUT_BYTES: usize = 64;

const SETTINGS_FILE: &str = "deadhand.bin";
const STAGED_SETTINGS_FILE: &str = "deadhand.bin.tmp";
// Independent of the settings staging/rename path. Plain metadata, like deadhand.bin.
const ACTIVITY_FILE: &str = "deadhand.activity";
const STAGED_ACTIVITY_FILE: &str = "deadhand.activity.tmp";
const ACTIVITY_MAGIC: &[u8; 8] = b"HUBDHA1\0";
/// The activity record's layout, after its magic. A newer version is good data this build does
/// not read: it never treats it as "no activity" and never disarms the timer.
const ACTIVITY_VERSION: u16 = 1;
const ACTIVITY_WRITE_ATTEMPTS: u8 = 5;
const ACTIVITY_RETRY_DELAY: Duration = Duration::from_millis(50);
const WIPE_MARKER_FILE: &str = "deadhand.wipe";
/// S7: a wipe that could not delete every entry after the keys were gone leaves this marker, so
/// every later start retries the leftovers before the store opens.
const WIPE_INCOMPLETE_FILE: &str = "deadhand.wipe-incomplete";
/// S7: what an entry that survives a wipe is renamed to, so its live name never opens again.
const WIPE_LEFTOVER_PREFIX: &str = "wipe-leftover.";
/// What Start fresh puts between the data directory's name and its stamp.
const MOVED_ASIDE_INFIX: &[u8] = b".moved-";
/// The folder a staged WebView profile moves to inside the data directory, so the
/// move or wipe that takes the data directory takes it too.
pub const STAGED_WEBVIEW_PROFILE: &str = "webview-profile";
/// A profile-only marker: a wipe that could not stage the WebView profile leaves
/// it for the next start, which retries the profile alone, before any window.
/// It never keeps the wipe incomplete and never quarantines the store.
pub const WEBVIEW_PROFILE_PENDING_FILE: &str = "webview-profile.pending";
/// The inactivity timer's counted progress ([`Progress`]).
const PROGRESS_FILE: &str = "deadhand.progress";
const PROGRESS_MAGIC: &[u8; 8] = b"HUBDHP1\0";
/// The elapsed time the inactivity timer counts with ([`RunCounter`]).
const ELAPSED_FILE: &str = "deadhand.elapsed";
const ELAPSED_CONTEXT: &str = "hub.deadhand-elapsed.v1";
/// How far a wall clock may read behind the time counted since the last check before the
/// difference counts as the wall clock moving back.
const CLOCK_STEP_TOLERANCE_MS: u64 = 60_000;
/// How long after the inactivity wipe is armed a check may wipe.
pub const WIPE_GRACE_MS: u64 = DAY_MS;
const SETTINGS_MAGIC: &[u8; 8] = b"HUBDHD1\0";
/// The settings layout, after its magic. A newer version is never read as "all triggers off".
const SETTINGS_VERSION: u16 = 1;
const WIPE_MARKER: &[u8; 8] = b"HUBWIPE1";
const MAX_SETTINGS_BYTES: usize = 512;
const FLAG_PANIC: u8 = 1;
const FLAG_DURESS: u8 = 2;
const FLAG_INACTIVITY: u8 = 4;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// How long the wipe waits for the OS keystore to delete one credential. A
/// keystore that does not answer in time leaves its credential orphaned: the
/// vault file it opened is deleted right after.
const KEYSTORE_DISCARD_TIMEOUT: Duration = Duration::from_secs(3);
/// The process that began a wipe can hold its files for a moment after it
/// restarted the app: deleting them is retried this often, this far apart.
const DELETE_ATTEMPTS: u32 = 50;
const DELETE_RETRY_DELAY: Duration = Duration::from_millis(100);

/// The deadhand settings as the settings screen shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeadhandSettings {
    panic_shortcut: Option<String>,
    duress_set: bool,
    inactivity_days: Option<u16>,
    last_unlocked_ms: Option<u64>,
}

impl DeadhandSettings {
    /// Records use of another account while the caller holds the account switch lock.
    pub fn record_closed_slot_presence(data_dir: &Path, now_ms: u64) -> Result<(), DeadhandError> {
        if wipe_marker_present(data_dir)? || wipe_incomplete_present(data_dir)? {
            return Ok(());
        }
        let mut stored = load_settings(data_dir)?;
        if stored.inactivity_days.is_none() {
            return Ok(());
        }
        stored.last_unlocked_ms = now_ms.max(stored.last_unlocked_ms);
        store_activity(data_dir, stored.last_unlocked_ms)?;
        run_counters().remove(data_dir);
        store_settings(data_dir, &stored)
    }

    /// The system-wide shortcut that asks for the password and wipes; `None`
    /// while the panic trigger is off.
    #[must_use]
    pub fn panic_shortcut(&self) -> Option<&str> {
        self.panic_shortcut.as_deref()
    }

    #[must_use]
    pub const fn duress_set(&self) -> bool {
        self.duress_set
    }

    #[must_use]
    pub const fn inactivity_days(&self) -> Option<u16> {
        self.inactivity_days
    }

    /// While the inactivity timer is on: the last time the app was known
    /// unlocked, which the timer counts from.
    #[must_use]
    pub const fn last_unlocked_ms(&self) -> Option<u64> {
        self.last_unlocked_ms
    }

    /// While the inactivity timer is on: when it wipes, unless the app is
    /// unlocked before.
    #[must_use]
    pub fn wipe_due_at_ms(&self) -> Option<u64> {
        let days = self.inactivity_days?;
        Some(due_at_ms(self.last_unlocked_ms?, days).saturating_add(WIPE_GRACE_MS))
    }
}

/// What the start of a process found ([`deadhand_start`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadhandStart {
    /// Nothing to wipe: the store may open.
    Continue,
    /// A wipe begun earlier (or cut short by a crash) was finished.
    FinishedWipe,
    /// The inactivity timer's period had passed: everything was wiped.
    InactivityWipe,
}

/// What proves that the account outlives a wipe, for turning a trigger on.
#[derive(Clone, Copy)]
pub enum DeadhandRecoveryProof<'a> {
    /// Another active device of the account.
    OtherDevice,
    /// Three recovery words and their zero-based positions in the phrase,
    /// checked against this device's root vault.
    Words([(usize, &'a str); BACKUP_VERIFICATION_WORDS]),
}

#[derive(Debug, thiserror::Error)]
pub enum DeadhandError {
    #[error(transparent)]
    Password(#[from] AppPasswordError),
    #[error("turning a trigger on needs proof that the account outlives the wipe")]
    RecoveryProofRequired,
    #[error("the recovery words do not match")]
    RecoveryWordsWrong,
    #[error("this device holds no recovery words to check")]
    RecoveryWordsUnavailable,
    #[error("the account has no other active device")]
    NoOtherDevice,
    #[error("the account's devices could not be read")]
    DevicesUnavailable,
    #[error("the duress password must differ from the app password")]
    DuressSameAsPassword,
    #[error("the panic shortcut is invalid")]
    ShortcutInvalid,
    #[error("the inactivity period is not one of the offered ones")]
    PeriodInvalid,
    #[error("the panic trigger is off")]
    PanicOff,
    #[error("the deadhand settings file is corrupt")]
    Corrupt,
    /// A newer app wrote the deadhand settings or activity record. The data is good; update the
    /// app. This build never reads it as "triggers off" and never rewrites it.
    #[error("{0} was written by a newer app; update the app to open it")]
    NeedsNewerApp(&'static str),
    #[error("deadhand {operation} failed for {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Store(StoreError),
    #[error(transparent)]
    Vault(VaultError),
}

impl HubApp {
    /// The settings view tolerates damaged metadata so panic remains available and
    /// password-verified changes can reset corrupt settings. Wipe decisions stay strict.
    pub fn deadhand_settings(&self) -> Result<DeadhandSettings, DeadhandError> {
        let mut pending = self
            .app_password
            .deadhand_pending_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let data_dir = self.store().data_dir();
        let stored = settings_for_edit(data_dir)?;
        match settings_with_activity(data_dir, &mut pending, stored.clone()) {
            Ok(stored) => Ok(stored.view()),
            Err(error) => {
                tracing::warn!(%error, "deadhand view is using settings without activity");
                Ok(stored.view())
            }
        }
    }

    /// Whether the inactivity timer's period has passed since the app was
    /// last known unlocked, and its wipe was armed a grace ago (see the module
    /// doc; a first check past the period arms it). The caller wipes
    /// ([`HubApp::begin_deadhand_wipe`]).
    #[must_use]
    pub fn deadhand_inactivity_due(&self, now_ms: u64) -> bool {
        let mut pending = self
            .app_password
            .deadhand_pending_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let data_dir = self.store().data_dir();
        load_settings_file(data_dir)
            .and_then(|stored| settings_with_activity(data_dir, &mut pending, stored))
            .is_ok_and(|stored| inactivity_wipe_due(data_dir, &stored, now_ms))
    }

    /// Records that the app is unlocked at `now_ms`, which the inactivity
    /// timer counts from: the desktop records it while the app is unlocked
    /// and when an unlocked app locks. Unreadable settings still permit an activity
    /// write; the record is used only if readable settings enable the timer.
    pub fn record_deadhand_presence(&self, now_ms: u64) -> Result<(), DeadhandError> {
        let mut pending = self
            .app_password
            .deadhand_pending_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Retain activity before any fallible I/O. Retries must keep this timestamp,
        // never substitute the retry time, which could extend a locked app's deadline.
        let activity = pending.unwrap_or(0).max(now_ms);
        *pending = Some(activity);
        let data_dir = self.store().data_dir();
        let mut stored = match load_settings_file(data_dir) {
            Ok(stored) => stored,
            Err(DeadhandError::Corrupt) => {
                // Corrupt settings cannot authorize an inactivity wipe or prevent access.
                *pending = None;
                return Ok(());
            }
            Err(error) => {
                tracing::warn!(%error, "deadhand settings unreadable; saving activity separately");
                store_activity(data_dir, activity)?;
                *pending = None;
                return Ok(());
            }
        };
        if stored.inactivity_days.is_none() {
            *pending = None;
            return Ok(());
        }
        stored.last_unlocked_ms = activity;
        store_activity(data_dir, activity)?;
        // The independent record resolved the pending write, even if settings still fail.
        *pending = None;
        if let Err(error) = store_settings(data_dir, &stored) {
            tracing::warn!(%error, "deadhand activity is durable; settings will retry");
        }
        Ok(())
    }

    /// One final persistence attempt on graceful quit; never renews at the retry time.
    pub fn flush_deadhand_activity(&self) -> Result<(), DeadhandError> {
        let mut pending = self
            .app_password
            .deadhand_pending_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let data_dir = self.store().data_dir();
        let mut stored = load_settings_file(data_dir)?;
        if stored.inactivity_days.is_none() {
            *pending = None;
            return Ok(());
        }
        if let Some(activity) = pending_activity(data_dir, *pending)? {
            stored.last_unlocked_ms = activity;
            store_activity(data_dir, stored.last_unlocked_ms)?;
            persist_settings(data_dir, &stored)?;
            *pending = None;
        }
        Ok(())
    }

    /// Turns the panic trigger on with `shortcut`, changes its shortcut, or
    /// turns it off (`None`), once `password` is checked. Turning it on needs
    /// `proof`.
    pub async fn set_deadhand_panic(
        &self,
        password: VaultPassword,
        shortcut: Option<String>,
        proof: Option<DeadhandRecoveryProof<'_>>,
        now_ms: u64,
    ) -> Result<DeadhandSettings, DeadhandError> {
        if let Some(shortcut) = &shortcut {
            validate_panic_shortcut(shortcut)?;
        }
        let _operation = self.app_password.operations.lock().await;
        self.check_deadhand_password(&password, now_ms).await?;
        let mut next = settings_for_edit(self.store().data_dir())?;
        let enabling = next.panic_shortcut.is_none() && shortcut.is_some();
        next.panic_shortcut = shortcut;
        self.store_deadhand_change(next, enabling, proof, Some(&password), now_ms)
            .await
    }

    /// Sets the duress password, changes it, or turns it off (`None`), once
    /// `password` is checked. The app password itself is refused as a duress
    /// password. Turning it on needs `proof`.
    pub async fn set_deadhand_duress(
        &self,
        password: VaultPassword,
        duress: Option<VaultPassword>,
        proof: Option<DeadhandRecoveryProof<'_>>,
        now_ms: u64,
    ) -> Result<DeadhandSettings, DeadhandError> {
        let _operation = self.app_password.operations.lock().await;
        let identity = self.check_deadhand_password(&password, now_ms).await?;
        let verifier = match duress {
            Some(duress) => Some(self.duress_verifier(identity, duress).await?),
            None => None,
        };
        let mut next = settings_for_edit(self.store().data_dir())?;
        let enabling = next.duress.is_none() && verifier.is_some();
        next.duress = verifier;
        self.store_deadhand_change(next, enabling, proof, Some(&password), now_ms)
            .await
    }

    /// Turns the inactivity timer on for `days` (one of
    /// [`DEADHAND_INACTIVITY_DAYS`]), changes its period, or turns it off
    /// (`None`), once `password` is checked. Turning it on needs `proof`. It
    /// counts from this change.
    pub async fn set_deadhand_inactivity(
        &self,
        password: VaultPassword,
        days: Option<u16>,
        proof: Option<DeadhandRecoveryProof<'_>>,
        now_ms: u64,
    ) -> Result<DeadhandSettings, DeadhandError> {
        if days.is_some_and(|days| !DEADHAND_INACTIVITY_DAYS.contains(&days)) {
            return Err(DeadhandError::PeriodInvalid);
        }
        let _operation = self.app_password.operations.lock().await;
        self.check_deadhand_password(&password, now_ms).await?;
        let mut next = settings_for_edit(self.store().data_dir())?;
        let enabling = next.inactivity_days.is_none() && days.is_some();
        next.inactivity_days = days;
        self.store_deadhand_change(next, enabling, proof, Some(&password), now_ms)
            .await
    }

    /// The panic prompt's check: the app password, or the duress password,
    /// confirms the wipe; a wrong one counts toward the password's backoff.
    /// Refused while the panic trigger is off.
    pub async fn confirm_deadhand_wipe(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<(), DeadhandError> {
        let _operation = self.app_password.operations.lock().await;
        let settings = load_settings_file(self.store().data_dir())?;
        if settings.panic_shortcut.is_none() {
            return Err(DeadhandError::PanicOff);
        }
        let identity = self.app_password_identity()?;
        match self.check_app_password(identity, password, now_ms).await? {
            PasswordCheck::App { device } => device.lock(),
            PasswordCheck::Duress { .. } => {}
        }
        Ok(())
    }

    /// Begins the wipe: writes its marker, closes the vault the app password
    /// opened, then destroys every keystore credential and vault file. The
    /// caller restarts the process, whose start deletes the rest before the
    /// store opens ([`deadhand_start`]). Only a marker that could not be
    /// written fails it: whatever fails after it is finished at that start.
    pub async fn begin_deadhand_wipe(&self) -> Result<(), DeadhandError> {
        let _operation = self.app_password.operations.lock().await;
        let data_dir = self.store().data_dir();
        write_wipe_marker(data_dir)?;
        if let Some(open) = self.replace_app_password_open(None) {
            open.lock();
        }
        if let Some(root) = self.replace_app_password_open_root(None) {
            root.lock();
        }
        if let Err(error) = destroy_keys(data_dir).await {
            tracing::warn!(%error, "the deadhand wipe destroys the keys at the next start");
        }
        match moved_aside_siblings(data_dir) {
            Ok(siblings) => {
                for sibling in siblings {
                    destroy_moved_aside_keys(&sibling).await;
                }
            }
            Err(error) => {
                tracing::warn!(%error, "the deadhand wipe finds moved-aside folders at the next start");
            }
        }
        // T3: the mobile build's old root goes too, keys first.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if let Some(old) = old_mobile_store_root(data_dir) {
            destroy_moved_aside_keys(&old).await;
        }
        Ok(())
    }

    /// An unlock needs durable activity before it is acknowledged. Settings failures
    /// leave an independent activity record for startup and locked checks to retry.
    pub(crate) fn record_deadhand_unlock(&self, now_ms: u64) -> Result<(), AppPasswordError> {
        self.record_deadhand_presence(now_ms).map_err(|error| {
            tracing::warn!(%error, "the deadhand's unlock activity could not be made durable");
            AppPasswordError::ActivityNotSaved
        })
    }

    /// Turns every trigger off, for the removal of the app password.
    pub(crate) fn remove_deadhand_settings(&self) -> std::io::Result<()> {
        let mut pending = self
            .app_password
            .deadhand_pending_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        remove_settings_file(self.store().data_dir())?;
        *pending = None;
        Ok(())
    }

    async fn check_deadhand_password(
        &self,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<LocalIdentity, DeadhandError> {
        let identity = self.app_password_identity()?;
        self.unlock_with_app_password(identity, password.clone(), now_ms)
            .await?
            .lock();
        Ok(identity)
    }

    /// A verifier of `duress`, refused when `duress` opens the device vault:
    /// it is the app password then. That check is no unlock attempt, so it
    /// leaves the vault's backoff alone.
    async fn duress_verifier(
        &self,
        identity: LocalIdentity,
        duress: VaultPassword,
    ) -> Result<PasswordVerifier, DeadhandError> {
        let sealed = self
            .store()
            .vault()
            .load(VaultKey::new(
                identity.account_id(),
                VaultRecordKind::Device,
            ))
            .map_err(DeadhandError::Store)?;
        let derived = blocking(move || {
            let opened =
                sealed
                    .record()
                    .unlock_device_password(&duress, &mut UnlockThrottle::default(), 0);
            match opened {
                Ok(vault) => {
                    vault.lock();
                    None
                }
                Err(_) => Some(PasswordVerifier::derive(&duress, &mut OsEntropy)),
            }
        })
        .await?;
        derived
            .ok_or(DeadhandError::DuressSameAsPassword)?
            .map_err(DeadhandError::Vault)
    }

    async fn store_deadhand_change(
        &self,
        mut next: StoredDeadhand,
        enabling: bool,
        proof: Option<DeadhandRecoveryProof<'_>>,
        root_password: Option<&VaultPassword>,
        now_ms: u64,
    ) -> Result<DeadhandSettings, DeadhandError> {
        if enabling {
            let proof = proof.ok_or(DeadhandError::RecoveryProofRequired)?;
            self.verify_recovery_proof(proof, root_password, now_ms)
                .await?;
        }
        // The password entry that allowed the change is an unlock too.
        let mut pending = self
            .app_password
            .deadhand_pending_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let activity = pending.unwrap_or(0).max(now_ms);
        *pending = Some(activity);
        next.last_unlocked_ms = activity;
        let data_dir = self.store().data_dir();
        // F3: file writes and their retry sleeps belong off the runtime worker.
        crate::run_store_work(|| {
            if next.inactivity_days.is_some()
                || settings_for_edit(data_dir)?.inactivity_days.is_some()
            {
                store_activity(data_dir, activity)?;
                *pending = None;
            }
            store_settings(data_dir, &next)?;
            *pending = None;
            Ok::<(), DeadhandError>(())
        })?;
        Ok(next.view())
    }

    async fn verify_recovery_proof(
        &self,
        proof: DeadhandRecoveryProof<'_>,
        root_password: Option<&VaultPassword>,
        now_ms: u64,
    ) -> Result<(), DeadhandError> {
        let words = match proof {
            DeadhandRecoveryProof::OtherDevice => {
                let devices = self
                    .devices()
                    .list()
                    .map_err(|_| DeadhandError::DevicesUnavailable)?;
                return if has_other_active_device(&devices) {
                    Ok(())
                } else {
                    Err(DeadhandError::NoOtherDevice)
                };
            }
            DeadhandRecoveryProof::Words(words) => words,
        };
        let mut positions = words.map(|(position, _)| position);
        positions.sort_unstable();
        if positions.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(DeadhandError::RecoveryWordsWrong);
        }
        let root = match self.unlock_local_root_platform_user().await {
            Ok(root) => root,
            Err(crate::LocalRootUnlockError::AppPasswordRequired) => {
                // The caller already checked this password under the same
                // operations lock; the root is sealed with it.
                let password = root_password.ok_or(DeadhandError::RecoveryWordsUnavailable)?;
                let identity = self.app_password_identity()?;
                self.store()
                    .vault()
                    .unlock_root_password(
                        hub_store::VaultKey::new(
                            identity.account_id(),
                            hub_crypto::VaultRecordKind::Root,
                        ),
                        password,
                        now_ms,
                    )
                    .map_err(|_| DeadhandError::RecoveryWordsUnavailable)?
            }
            Err(_) => return Err(DeadhandError::RecoveryWordsUnavailable),
        };
        let phrase = root.backup_words();
        root.lock();
        let matches = words.iter().all(|(position, word)| {
            phrase
                .split_whitespace()
                .nth(*position)
                .is_some_and(|expected| expected.eq_ignore_ascii_case(word.trim()))
        });
        if matches {
            Ok(())
        } else {
            Err(DeadhandError::RecoveryWordsWrong)
        }
    }
}

/// Whether a wipe is pending at `now_ms`, without arming or writing anything but the
/// inactivity timer's elapsed count, which only moves on with the clocks: a
/// begun wipe, a wipe cut short, or one the inactivity timer armed and whose grace
/// passed. The desktop stages the WebView profile before its window opens when this
/// answers true, so the wipe that takes the data directory takes the profile too.
#[must_use]
pub fn deadhand_wipe_pending(data_dir: &Path, now_ms: u64) -> bool {
    wipe_marker_present(data_dir).unwrap_or(false)
        || wipe_incomplete_present(data_dir).unwrap_or(false)
        || inactivity_wipe_pending(data_dir, now_ms)
}

/// Wipes a data directory whose store is already closed, as removing an
/// account slot does: the keys go first, then every file, every folder Start
/// fresh moved aside beside it, and finally the directory itself. The wipe
/// marker makes it crash-safe: a start that finds the marker finishes the
/// wipe through [`deadhand_start`], and a directory that cannot be removed
/// keeps its incomplete marker for that start to retry.
///
/// A missing directory is already wiped. Anything that is not a real
/// directory -- a file, a symlink or a junction -- is refused and never
/// followed. A store still open in this process or another one is refused
/// before anything changes: the directory's instance lock is held until its
/// keys are gone, so no open store can lose its credentials.
pub async fn wipe_closed_data_dir(data_dir: &Path) -> Result<(), DeadhandError> {
    match fs::symlink_metadata(data_dir) {
        Ok(metadata) if is_real_directory(&metadata) => {}
        Ok(_) => {
            return Err(io_error(
                "wipe a closed data directory",
                data_dir,
                std::io::Error::new(ErrorKind::InvalidInput, "not a real directory"),
            ));
        }
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error("read a closed data directory", data_dir, source)),
    }
    let instance_lock = hub_store::lock_instance(data_dir).map_err(DeadhandError::Store)?;
    write_wipe_marker(data_dir)?;
    destroy_keys(data_dir).await?;
    drop(instance_lock);
    finish_wipe_after_keys(data_dir, &[], false).await?;
    match fs::remove_dir(data_dir) {
        Ok(()) => {}
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error("remove a wiped data directory", data_dir, source)),
    }
    if let Some(parent) = data_dir.parent() {
        sync_directory(parent).map_err(|source| io_error("sync directory", parent, source))?;
    }
    Ok(())
}

/// Runs at the start of a process, before the store in `data_dir` opens: it
/// retries a wipe that could not delete everything after the keys were gone,
/// finishes a wipe that was begun (by any trigger, or cut short by a crash),
/// or wipes when the inactivity timer's period has passed. Everything in
/// `data_dir` is deleted except the entries named in `keep` (files the
/// calling process holds, such as its startup lock). D9b: once the keys are
/// gone, an entry that still cannot be deleted is renamed among the leftovers
/// and logged; S7: a durable marker keeps the retry going at every later
/// start, and no leftover store or identity file ever opens as live data.
/// `webview_profile`, when set, is moved into `data_dir` before the keys go, so
/// the wipe deletes it with everything else after they are gone. A profile that
/// cannot move never keeps the wipe incomplete and never quarantines the store:
/// the desktop records the profile-only marker and retries it alone before any
/// window at the next start, and a platform with no such point leaves it as a
/// documented residual.
pub async fn deadhand_start(
    data_dir: &Path,
    now_ms: u64,
    keep: &[&str],
    webview_profile: Option<&Path>,
) -> Result<DeadhandStart, DeadhandError> {
    // A process start begins a new run: the counter an earlier run kept open no longer counts
    // as this run's.
    run_counters().remove(data_dir);
    if wipe_incomplete_present(data_dir)? {
        retry_incomplete_wipe(data_dir, keep, webview_profile).await?;
        return Ok(DeadhandStart::FinishedWipe);
    }
    if wipe_marker_present(data_dir)? {
        finish_wipe(data_dir, keep, webview_profile).await?;
        return Ok(DeadhandStart::FinishedWipe);
    }
    let stored = match load_settings(data_dir) {
        Ok(stored) => stored,
        Err(DeadhandError::NeedsNewerApp(_)) => {
            return Err(DeadhandError::NeedsNewerApp(
                "the deadhand settings or activity record",
            ));
        }
        // Damaged metadata is not a newer app: the timer cannot prove a wipe is due, and the
        // settings screen offers the password-checked reset. It must never be read as newly off.
        Err(_) => return Ok(DeadhandStart::Continue),
    };
    if !inactivity_wipe_due(data_dir, &stored, now_ms) {
        return Ok(DeadhandStart::Continue);
    }
    write_wipe_marker(data_dir)?;
    finish_wipe(data_dir, keep, webview_profile).await?;
    Ok(DeadhandStart::InactivityWipe)
}

/// How many staged-profile names a staging tries before it refuses.
const STAGED_PROFILE_ATTEMPTS: u32 = 100;

/// Moves the WebView profile folder into `data_dir`, so the data directory's own
/// move (Start fresh) or deletion (the deadhand) takes it too. Only a real directory
/// moves; a link or junction is never followed and is left where it is, and a
/// missing profile is already clean. Answers the staged folder, if one moved.
pub fn stage_webview_profile(data_dir: &Path, profile: &Path) -> std::io::Result<Option<PathBuf>> {
    let metadata = match fs::symlink_metadata(profile) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !is_real_directory(&metadata) {
        tracing::warn!(
            path = %profile.display(),
            "the WebView profile is not a real directory; it is left where it is"
        );
        return Ok(None);
    }
    let target = unique_staged_profile(data_dir, hub_core::time::unix_now_ms_saturating())?;
    fs::rename(profile, &target)?;
    sync_directory(data_dir)?;
    // The live profile is gone: an earlier wipe's profile-only marker has served
    // its purpose. The staged folder leaves with the data directory.
    if let Err(error) = clear_webview_profile_pending(data_dir) {
        tracing::warn!(%error, "a served WebView profile marker could not be removed");
    }
    Ok(Some(target))
}

/// A staged profile's name carries the time and a counter, so it can never be a
/// name an earlier stage used: `webview-profile-<ms>`, then `-<ms>-2`, `-3` and
/// on. An exhausted set answers `AlreadyExists`; it never falls back to a name
/// that may exist.
fn unique_staged_profile(data_dir: &Path, now_ms: u64) -> std::io::Result<PathBuf> {
    for attempt in 1..=STAGED_PROFILE_ATTEMPTS {
        let mut name = format!("{STAGED_WEBVIEW_PROFILE}-{now_ms}");
        if attempt > 1 {
            name.push_str(&format!("-{attempt}"));
        }
        let candidate = data_dir.join(name);
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::from(ErrorKind::AlreadyExists))
}

/// Whether a wipe left a WebView profile it could not stage.
fn webview_profile_pending(data_dir: &Path) -> std::io::Result<bool> {
    match fs::symlink_metadata(data_dir.join(WEBVIEW_PROFILE_PENDING_FILE)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Records a profile a wipe could not take, once its deletion pass is over.
/// Desktop retries it before any window opens; mobile builds have no such
/// point, so there the profile stays and the data-at-rest doc names it a known
/// residual. Never a marker that loops into the wipe or the store.
fn record_pending_webview_profile(data_dir: &Path) {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = data_dir;
        tracing::warn!(
            "this platform has no point before the WebView opens; the profile stays after the wipe"
        );
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Err(error) = write_synced(&data_dir.join(WEBVIEW_PROFILE_PENDING_FILE), &[])
        .and_then(|()| sync_directory(data_dir))
    {
        tracing::warn!(%error, "the WebView profile pending marker could not be written");
    }
}

fn clear_webview_profile_pending(data_dir: &Path) -> std::io::Result<()> {
    match fs::remove_file(data_dir.join(WEBVIEW_PROFILE_PENDING_FILE)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    sync_directory(data_dir)
}

/// Before any window opens: takes the WebView profile a wipe could not stage,
/// deletes it there, and clears the profile-only marker. It never touches the
/// store or the identity file. A profile that still cannot move keeps its
/// marker for the next start; the store opens regardless.
pub fn retry_pending_webview_profile(data_dir: &Path, profile: &Path) -> std::io::Result<()> {
    if !webview_profile_pending(data_dir)? {
        return Ok(());
    }
    if let Some(staged) = stage_webview_profile(data_dir, profile)? {
        // The staged folder is the one just renamed, a real directory this call
        // owns: delete it rather than leave the old inbox in the data folder.
        if let Err(error) = fs::remove_dir_all(&staged) {
            tracing::warn!(
                %error,
                path = %staged.display(),
                "a staged WebView profile could not be deleted; it leaves with the next Start fresh or wipe"
            );
        }
    }
    clear_webview_profile_pending(data_dir)
}

/// Whether a start must finish a wipe of `data_dir`: the wipe marker or the
/// incomplete marker is present. A directory a removal left behind is never
/// adopted as an account again; an unreadable marker counts as present.
#[must_use]
pub fn wipe_pending(data_dir: &Path) -> bool {
    match (
        wipe_marker_present(data_dir),
        wipe_incomplete_present(data_dir),
    ) {
        (Ok(true), _) | (_, Ok(true)) => true,
        (Err(error), _) | (_, Err(error)) => {
            tracing::warn!(%error, "a wipe marker could not be read; treating the directory as pending a wipe");
            true
        }
        (Ok(false), Ok(false)) => false,
    }
}

/// Whether `password` is the duress password set in `data_dir`: derives the
/// verifier when one is set, and nothing without one.
pub(crate) fn duress_matches(data_dir: &Path, password: &VaultPassword) -> bool {
    load_settings_file(data_dir)
        .ok()
        .and_then(|stored| stored.duress)
        .is_some_and(|verifier| verifier.matches(password).unwrap_or(false))
}

/// The settings as the file holds them.
#[derive(Clone, Default)]
struct StoredDeadhand {
    panic_shortcut: Option<String>,
    duress: Option<PasswordVerifier>,
    inactivity_days: Option<u16>,
    last_unlocked_ms: u64,
}

impl StoredDeadhand {
    fn is_off(&self) -> bool {
        self.panic_shortcut.is_none() && self.duress.is_none() && self.inactivity_days.is_none()
    }

    fn view(&self) -> DeadhandSettings {
        DeadhandSettings {
            panic_shortcut: self.panic_shortcut.clone(),
            duress_set: self.duress.is_some(),
            inactivity_days: self.inactivity_days,
            last_unlocked_ms: self.inactivity_days.map(|_| self.last_unlocked_ms),
        }
    }

    /// The magic, the trigger flags, the period in days, the last unlock,
    /// then the shortcut and the duress verifier, each after its length; all
    /// big-endian.
    fn encode(&self) -> Result<Vec<u8>, DeadhandError> {
        let shortcut = self
            .panic_shortcut
            .as_deref()
            .unwrap_or_default()
            .as_bytes();
        let shortcut_len =
            u8::try_from(shortcut.len()).map_err(|_| DeadhandError::ShortcutInvalid)?;
        let duress = match &self.duress {
            Some(verifier) => verifier.encode().map_err(DeadhandError::Vault)?,
            None => Vec::new(),
        };
        let duress_len = u16::try_from(duress.len()).map_err(|_| DeadhandError::Corrupt)?;
        let mut flags = 0;
        if self.panic_shortcut.is_some() {
            flags |= FLAG_PANIC;
        }
        if self.duress.is_some() {
            flags |= FLAG_DURESS;
        }
        if self.inactivity_days.is_some() {
            flags |= FLAG_INACTIVITY;
        }
        let mut encoded = Vec::with_capacity(MAX_SETTINGS_BYTES);
        encoded.extend_from_slice(SETTINGS_MAGIC);
        encoded.extend_from_slice(&SETTINGS_VERSION.to_be_bytes());
        encoded.push(flags);
        encoded.extend_from_slice(&self.inactivity_days.unwrap_or(0).to_be_bytes());
        encoded.extend_from_slice(&self.last_unlocked_ms.to_be_bytes());
        encoded.push(shortcut_len);
        encoded.extend_from_slice(shortcut);
        encoded.extend_from_slice(&duress_len.to_be_bytes());
        encoded.extend_from_slice(&duress);
        Ok(encoded)
    }

    fn decode(encoded: &[u8]) -> Result<Self, DeadhandError> {
        if encoded.len() > MAX_SETTINGS_BYTES {
            return Err(DeadhandError::Corrupt);
        }
        let mut cursor = Cursor(encoded);
        if cursor.take(SETTINGS_MAGIC.len())? != SETTINGS_MAGIC {
            return Err(DeadhandError::Corrupt);
        }
        let version = u16::from_be_bytes(cursor.array()?);
        if version > SETTINGS_VERSION {
            return Err(DeadhandError::NeedsNewerApp("the deadhand settings file"));
        }
        if version != SETTINGS_VERSION {
            return Err(DeadhandError::Corrupt);
        }
        let flags = cursor.byte()?;
        let days = u16::from_be_bytes(cursor.array()?);
        let last_unlocked_ms = u64::from_be_bytes(cursor.array()?);
        let shortcut_len = usize::from(cursor.byte()?);
        let shortcut = cursor.take(shortcut_len)?;
        let duress_len = usize::from(u16::from_be_bytes(cursor.array()?));
        if duress_len > MAX_PASSWORD_VERIFIER_BYTES {
            return Err(DeadhandError::Corrupt);
        }
        let duress = cursor.take(duress_len)?;
        if !cursor.0.is_empty() || flags & !(FLAG_PANIC | FLAG_DURESS | FLAG_INACTIVITY) != 0 {
            return Err(DeadhandError::Corrupt);
        }
        let panic_shortcut = match flags & FLAG_PANIC {
            0 if shortcut.is_empty() => None,
            0 => return Err(DeadhandError::Corrupt),
            _ => {
                let shortcut = std::str::from_utf8(shortcut).map_err(|_| DeadhandError::Corrupt)?;
                validate_panic_shortcut(shortcut).map_err(|_| DeadhandError::Corrupt)?;
                Some(shortcut.to_owned())
            }
        };
        let duress = match flags & FLAG_DURESS {
            0 if duress.is_empty() => None,
            0 => return Err(DeadhandError::Corrupt),
            _ => Some(PasswordVerifier::decode(duress).map_err(|_| DeadhandError::Corrupt)?),
        };
        let inactivity_days = match flags & FLAG_INACTIVITY {
            0 if days == 0 => None,
            0 => return Err(DeadhandError::Corrupt),
            _ if DEADHAND_INACTIVITY_DAYS.contains(&days) => Some(days),
            _ => return Err(DeadhandError::Corrupt),
        };
        Ok(Self {
            panic_shortcut,
            duress,
            inactivity_days,
            last_unlocked_ms,
        })
    }
}

/// Reads a settings file front to back; running out is corruption.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], DeadhandError> {
        if self.0.len() < count {
            return Err(DeadhandError::Corrupt);
        }
        let (head, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, DeadhandError> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DeadhandError> {
        self.take(N)?.try_into().map_err(|_| DeadhandError::Corrupt)
    }
}

/// #16, CLK-A7: whether `stored`'s inactivity wipe may run at `now_ms`: the inactive time
/// counted since the last unlock ([`Progress`]) reached the period, the wipe was armed then, and
/// at least [`WIPE_GRACE_MS`] more was counted since. A first check past the period arms it and
/// does not wipe; a progress of an earlier unlock (or unreadable) counts anew.
fn inactivity_wipe_due(data_dir: &Path, stored: &StoredDeadhand, now_ms: u64) -> bool {
    let Some(days) = stored.inactivity_days else {
        return false;
    };
    let now = clock_sample(now_ms);
    let mut counters = run_counters();
    let run = counters
        .entry(data_dir.to_path_buf())
        .or_insert_with(|| RunCounter::open(data_dir, now));
    let elapsed = run.advance(now);
    let checked = Progress::load(data_dir, stored.last_unlocked_ms).advance(days, now_ms, elapsed);
    let mut progress = checked.progress;
    if checked.rebase {
        *run = RunCounter::restart(data_dir, now);
        progress.counter_ms = Some(run.counter.total_ms());
    } else {
        run.claim();
    }
    drop(counters);
    if let Err(error) = progress.store(data_dir) {
        tracing::warn!(%error, "the deadhand's inactivity progress could not be saved");
    }
    checked.wipe
}

/// [`inactivity_wipe_due`] without counting: true exactly when a later check at the
/// same `now_ms` would wipe. It moves the elapsed counter on, which every later check counts
/// from, and keeps nothing else. Read errors count as no pending wipe, as startup does.
fn inactivity_wipe_pending(data_dir: &Path, now_ms: u64) -> bool {
    let Ok(stored) = load_settings(data_dir) else {
        return false;
    };
    let Some(days) = stored.inactivity_days else {
        return false;
    };
    let now = clock_sample(now_ms);
    let elapsed = run_counters()
        .entry(data_dir.to_path_buf())
        .or_insert_with(|| RunCounter::open(data_dir, now))
        .advance(now);
    Progress::load(data_dir, stored.last_unlocked_ms)
        .advance(days, now_ms, elapsed)
        .wipe
}

/// CLK-A7: how much inactive time the timer counted since the unlock at `anchor_ms`, and the
/// wall time and elapsed count ([`RunCounter`]) it last counted to. The first check of an unlock
/// counts the wall clock since it; every later one counts what the elapsed counter credited
/// since: the monotonic clock within a run, and as wall-only time the wall clock's lead above it
/// (a suspend, a jump) and the time between runs. A wall clock seen moving back takes back what
/// it counted wall-only, at most all of it. The wipe arms when the count first reaches the
/// period, and wipes a grace of counted time later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Progress {
    anchor_ms: u64,
    counted_ms: u64,
    /// The part of `counted_ms` only the wall clock vouches for: between runs, and where it ran
    /// ahead of the monotonic clock within one. A wall clock moving back takes back this alone.
    wall_only_ms: u64,
    seen_ms: u64,
    /// The elapsed counter's total at the last check; `None` before the unlock's first check.
    counter_ms: Option<u64>,
    /// While armed, how much grace has passed since: on the monotonic clock within a run, on the
    /// wall clock between runs, never by a wall clock's lead within one (CLK-A7 re-review).
    grace_ms: Option<u64>,
}

/// What a run's elapsed counter credited ([`RunCounter::advance`]): its total now, and the
/// monotonic time and the wall clock's lead within this run it credited since the last kept
/// check. The rest of what it credited since then fell between runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Elapsed {
    total_ms: u64,
    monotonic_ms: u64,
    lead_ms: u64,
}

/// One check of a [`Progress`]: the progress after it, whether it wipes, and whether the elapsed
/// counter starts anew at the check's wall time (the unlock's first check, or a wall clock seen
/// moving back), so a highest wall time it saw never withholds what the wall clock counts on.
struct Checked {
    progress: Progress,
    wipe: bool,
    rebase: bool,
}

impl Progress {
    /// A count starting at the unlock at `anchor_ms`.
    const fn new(anchor_ms: u64) -> Self {
        Self {
            anchor_ms,
            counted_ms: 0,
            wall_only_ms: 0,
            seen_ms: anchor_ms,
            counter_ms: None,
            grace_ms: None,
        }
    }

    /// The saved progress of the unlock at `anchor_ms`; any other, or none readable, starts
    /// anew from the unlock.
    fn load(data_dir: &Path, anchor_ms: u64) -> Self {
        fs::read(data_dir.join(PROGRESS_FILE))
            .ok()
            .and_then(|bytes| Self::decode(&bytes))
            .filter(|progress| progress.anchor_ms == anchor_ms)
            .unwrap_or_else(|| Self::new(anchor_ms))
    }

    fn store(&self, data_dir: &Path) -> std::io::Result<()> {
        write_synced(&data_dir.join(PROGRESS_FILE), &self.encode())
    }

    fn encode(&self) -> [u8; 56] {
        let mut bytes = [0; 56];
        bytes[..8].copy_from_slice(PROGRESS_MAGIC);
        bytes[8..16].copy_from_slice(&self.anchor_ms.to_be_bytes());
        bytes[16..24].copy_from_slice(&self.counted_ms.to_be_bytes());
        bytes[24..32].copy_from_slice(&self.wall_only_ms.to_be_bytes());
        bytes[32..40].copy_from_slice(&self.seen_ms.to_be_bytes());
        bytes[40..48].copy_from_slice(&self.counter_ms.unwrap_or(u64::MAX).to_be_bytes());
        bytes[48..].copy_from_slice(&self.grace_ms.unwrap_or(u64::MAX).to_be_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; 56] = bytes.try_into().ok()?;
        if &bytes[..8] != PROGRESS_MAGIC {
            return None;
        }
        let read = |at: usize| u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap_or_default());
        let progress = Self {
            anchor_ms: read(8),
            counted_ms: read(16),
            wall_only_ms: read(24),
            seen_ms: read(32),
            counter_ms: Some(read(40)).filter(|total| *total != u64::MAX),
            grace_ms: Some(read(48)).filter(|grace| *grace != u64::MAX),
        };
        (progress.wall_only_ms <= progress.counted_ms).then_some(progress)
    }

    /// Counts `ms` the wall clock alone vouches for.
    fn count_wall_only(&mut self, ms: u64) {
        self.counted_ms = self.counted_ms.saturating_add(ms);
        self.wall_only_ms = self.wall_only_ms.saturating_add(ms);
    }

    /// Takes back up to `ms` of the wall-only count: the wall clock moved back by `ms`.
    fn take_back(&mut self, ms: u64) {
        let taken = ms.min(self.wall_only_ms);
        self.counted_ms -= taken;
        self.wall_only_ms -= taken;
    }

    /// The check at `now_ms` of a timer of `days`, given what the elapsed counter credited.
    fn advance(mut self, days: u16, now_ms: u64, elapsed: Elapsed) -> Checked {
        // The time a grace may count: the monotonic clock within a run, the wall clock between
        // runs; a wall clock's lead within a run (a jump, a suspend) counts toward the period
        // but never toward the grace, so jumps alone never wipe.
        let (graced, rebase) = match self.counter_ms {
            None => {
                // The unlock's first check: the wall clock since it, as between runs.
                let since = now_ms.saturating_sub(self.seen_ms);
                self.count_wall_only(since);
                (since, true)
            }
            Some(counter_ms) => {
                // A counter that lost its file counts on from zero: what it lost is not counted.
                let credited = elapsed.total_ms.saturating_sub(counter_ms);
                let monotonic = elapsed.monotonic_ms.min(credited);
                let lead = elapsed.lead_ms.min(credited - monotonic);
                self.counted_ms = self.counted_ms.saturating_add(monotonic);
                self.count_wall_only(credited - monotonic);
                // The counter credits a wall clock moving back no more than the monotonic time:
                // a wall clock reading behind what was counted moved back, and takes back as
                // much of the wall-only count.
                let expected = self.seen_ms.saturating_add(credited);
                let moved_back = expected > now_ms.saturating_add(CLOCK_STEP_TOLERANCE_MS);
                if moved_back {
                    self.take_back(expected - now_ms);
                }
                (credited - lead, moved_back)
            }
        };
        self.seen_ms = now_ms;
        self.counter_ms = Some(elapsed.total_ms);
        let period = u64::from(days).saturating_mul(DAY_MS);
        let wipe = if self.counted_ms < period {
            self.grace_ms = None;
            false
        } else if let Some(grace) = self.grace_ms {
            let grace = grace.saturating_add(graced);
            self.grace_ms = Some(grace);
            grace >= WIPE_GRACE_MS
        } else {
            self.grace_ms = Some(0);
            false
        };
        Checked {
            progress: self,
            wipe,
            rebase,
        }
    }
}

/// CLK-A7: the elapsed counter ([`ElapsedCounter`]) a data directory's inactivity timer counts
/// with, open for this run, and what its advances credited since the last kept check on the
/// monotonic clock and by the wall clock's lead within this run.
struct RunCounter {
    counter: ElapsedCounter,
    monotonic_ms: u64,
    lead_ms: u64,
}

impl RunCounter {
    /// `data_dir`'s counter as kept, opened at `now`. It has no step bound: a device off for the
    /// whole period counts all of it, and a jump ahead counts too; the grace and the take-back
    /// keep a jump alone from wiping.
    fn open(data_dir: &Path, now: Sample) -> Self {
        Self {
            counter: ElapsedCounter::open(
                data_dir.join(ELAPSED_FILE),
                ELAPSED_CONTEXT,
                u64::MAX,
                now,
                None,
            ),
            monotonic_ms: 0,
            lead_ms: 0,
        }
    }

    /// A counter started anew at `now`: the kept one goes first.
    fn restart(data_dir: &Path, now: Sample) -> Self {
        let path = data_dir.join(ELAPSED_FILE);
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(%error, "the deadhand's elapsed counter could not be started anew");
        }
        Self::open(data_dir, now)
    }

    /// Credits the time up to `now` ([`Elapsed`]).
    fn advance(&mut self, now: Sample) -> Elapsed {
        let advance = self.counter.advance(now);
        if let Some(kind) = advance.kept {
            tracing::warn!(?kind, "the deadhand's elapsed count could not be saved");
        }
        self.monotonic_ms = self.monotonic_ms.saturating_add(advance.monotonic_ms);
        // A sample with no monotonic instant (a unit test's wall-clock check) is a run of its
        // own: what the wall clock credits then fell between runs.
        if now.monotonic.is_some() {
            self.lead_ms = self.lead_ms.saturating_add(advance.wall_only_ms);
        }
        Elapsed {
            total_ms: advance.total_ms,
            monotonic_ms: self.monotonic_ms,
            lead_ms: self.lead_ms,
        }
    }

    /// A check kept what this run credited so far.
    const fn claim(&mut self) {
        self.monotonic_ms = 0;
        self.lead_ms = 0;
    }
}

/// The clocks at `now_ms`: the caller's wall reading and this process's monotonic instant.
fn clock_sample(now_ms: u64) -> Sample {
    Sample {
        wall_ms: now_ms,
        monotonic: monotonic_now(),
    }
}

/// This process's monotonic instant; in a unit test, the one it set (`TEST_MONOTONIC_MS`) or
/// `None`, which reads every check as a run of its own, as the wall-clock tests expect.
fn monotonic_now() -> Option<Instant> {
    #[cfg(test)]
    {
        TEST_MONOTONIC_MS
            .with(std::cell::Cell::get)
            .map(|ms| TEST_MONOTONIC_START.with(|start| *start) + Duration::from_millis(ms))
    }
    #[cfg(not(test))]
    {
        // A dependent crate's test (`test-hooks`) may set the clock; unset, it is the real one.
        #[cfg(feature = "test-hooks")]
        if let Some(ms) = TEST_MONOTONIC_MS.with(std::cell::Cell::get) {
            return Some(TEST_MONOTONIC_START.with(|start| *start) + Duration::from_millis(ms));
        }
        Some(Instant::now())
    }
}

/// Runs this thread's deadhand checks on a monotonic clock `ms` after a fixed start, or on the
/// real one again with `None`: a dependent crate's test drives a whole inactivity period and
/// its grace within one run. Only the `test-hooks` feature (a dev-dependency) compiles it.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn set_deadhand_test_monotonic_ms(ms: Option<u64>) {
    TEST_MONOTONIC_MS.with(|cell| cell.set(ms));
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    /// The monotonic time a test runs at, in ms after `TEST_MONOTONIC_START`.
    static TEST_MONOTONIC_MS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    static TEST_MONOTONIC_START: Instant = Instant::now();
}

/// This run's elapsed counters, per data directory.
fn run_counters() -> MutexGuard<'static, BTreeMap<PathBuf, RunCounter>> {
    static COUNTERS: Mutex<BTreeMap<PathBuf, RunCounter>> = Mutex::new(BTreeMap::new());
    COUNTERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Disarms the inactivity wipe: the app was known unlocked, or the triggers changed.
fn disarm(data_dir: &Path) -> std::io::Result<()> {
    match fs::remove_file(data_dir.join(PROGRESS_FILE)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

const fn due_at_ms(last_unlocked_ms: u64, days: u16) -> u64 {
    last_unlocked_ms.saturating_add(days as u64 * DAY_MS)
}

/// A shortcut the settings file can hold: 1 to [`MAX_PANIC_SHORTCUT_BYTES`]
/// printable ASCII bytes. Its shape is the desktop's to check.
fn validate_panic_shortcut(shortcut: &str) -> Result<(), DeadhandError> {
    if shortcut.is_empty()
        || shortcut.len() > MAX_PANIC_SHORTCUT_BYTES
        || !shortcut.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(DeadhandError::ShortcutInvalid);
    }
    Ok(())
}

fn has_other_active_device(devices: &AccountDeviceList) -> bool {
    devices
        .devices
        .iter()
        .any(|device| !device.is_local && device.status == DeviceAuthorityStatus::Active)
}

fn load_settings_file(data_dir: &Path) -> Result<StoredDeadhand, DeadhandError> {
    let path = data_dir.join(SETTINGS_FILE);
    match fs::read(&path) {
        Ok(encoded) => StoredDeadhand::decode(&encoded),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(StoredDeadhand::default()),
        Err(source) => Err(io_error("read settings", &path, source)),
    }
}

/// Only views and password-verified changes may treat corrupt settings as off.
/// I/O errors remain errors, and startup and inactivity decisions never use this fallback.
fn settings_for_edit(data_dir: &Path) -> Result<StoredDeadhand, DeadhandError> {
    match load_settings_file(data_dir) {
        Err(DeadhandError::Corrupt) => {
            tracing::warn!("deadhand settings are corrupt; showing all triggers off");
            Ok(StoredDeadhand::default())
        }
        // A newer app's settings are not damage and must never show every trigger off.
        Err(error @ DeadhandError::NeedsNewerApp(_)) => Err(error),
        result => result,
    }
}

fn load_settings(data_dir: &Path) -> Result<StoredDeadhand, DeadhandError> {
    let mut stored = load_settings_file(data_dir)?;
    if stored.inactivity_days.is_some()
        && let Some(activity) = load_activity(data_dir)?
    {
        stored.last_unlocked_ms = activity;
    }
    Ok(stored)
}

fn load_activity(data_dir: &Path) -> Result<Option<u64>, DeadhandError> {
    let path = data_dir.join(ACTIVITY_FILE);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("read activity", &path, error)),
    };
    let mut bytes = Vec::with_capacity(19);
    file.take(19)
        .read_to_end(&mut bytes)
        .map_err(|error| io_error("read activity", &path, error))?;
    if bytes.len() != 18 || &bytes[..8] != ACTIVITY_MAGIC {
        return Err(DeadhandError::Corrupt);
    }
    let version = u16::from_be_bytes(bytes[8..10].try_into().expect("activity version"));
    if version > ACTIVITY_VERSION {
        return Err(DeadhandError::NeedsNewerApp("the deadhand activity record"));
    }
    if version != ACTIVITY_VERSION {
        return Err(DeadhandError::Corrupt);
    }
    Ok(Some(u64::from_be_bytes(
        bytes[10..].try_into().expect("activity timestamp"),
    )))
}

fn store_activity(data_dir: &Path, activity: u64) -> Result<(), DeadhandError> {
    retry_activity_write(|| store_activity_once(data_dir, activity))
}

fn store_activity_once(data_dir: &Path, activity: u64) -> Result<(), DeadhandError> {
    let mut bytes = [0; 18];
    bytes[..8].copy_from_slice(ACTIVITY_MAGIC);
    bytes[8..10].copy_from_slice(&ACTIVITY_VERSION.to_be_bytes());
    bytes[10..].copy_from_slice(&activity.to_be_bytes());
    let staged = data_dir.join(STAGED_ACTIVITY_FILE);
    let path = data_dir.join(ACTIVITY_FILE);
    remove_non_file(&staged)
        .map_err(|error| io_error("clear activity staging path", &staged, error))?;
    write_staged_synced(&staged, &bytes)
        .map_err(|error| io_error("stage activity", &staged, error))?;
    // Keep regular-file targets until the atomic replacement. Never follow links or
    // recursively delete unexpected profile contents; a non-empty directory refuses unlock.
    remove_non_file(&path).map_err(|error| io_error("clear activity target", &path, error))?;
    fs::rename(&staged, &path).map_err(|error| io_error("replace activity", &path, error))?;
    sync_directory(data_dir).map_err(|error| io_error("sync activity", data_dir, error))
}

/// Removes empty directories and links, leaving regular files and non-empty directories alone.
fn remove_non_file(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            let directory = metadata.is_dir();
            #[cfg(windows)]
            let directory = {
                use std::os::windows::fs::FileTypeExt;
                directory || metadata.file_type().is_symlink_dir()
            };
            if directory {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            }
        }
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn retry_activity_write(
    mut write: impl FnMut() -> Result<(), DeadhandError>,
) -> Result<(), DeadhandError> {
    let mut remaining = ACTIVITY_WRITE_ATTEMPTS;
    loop {
        let result = write();
        remaining -= 1;
        if result.is_ok() || remaining == 0 {
            return result;
        }
        std::thread::sleep(ACTIVITY_RETRY_DELAY);
    }
}

fn remove_activity(data_dir: &Path) -> std::io::Result<()> {
    match fs::remove_file(data_dir.join(ACTIVITY_FILE)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => sync_directory(data_dir),
    }
}

/// Applies pending or durable activity even when its settings retry fails. Activity read
/// errors propagate: only the settings view may fall back, never an inactivity decision.
/// The caller holds `deadhand_pending_activity` and supplies settings read under that lock.
fn settings_with_activity(
    data_dir: &Path,
    pending: &mut Option<u64>,
    mut stored: StoredDeadhand,
) -> Result<StoredDeadhand, DeadhandError> {
    if stored.inactivity_days.is_none() {
        *pending = None;
        return Ok(stored);
    }
    let Some(activity) = pending_activity(data_dir, *pending)? else {
        return Ok(stored);
    };
    stored.last_unlocked_ms = activity;
    *pending = Some(activity);
    // Retrying is not new activity and must not restart an already-valid grace period.
    match store_activity(data_dir, activity).and_then(|()| {
        *pending = None;
        persist_settings(data_dir, &stored)
    }) {
        Ok(()) => *pending = None,
        Err(error) => tracing::warn!(%error, "the deadhand's pending activity write will retry"),
    }
    Ok(stored)
}

/// Unsaved authenticated activity takes precedence; do not read a possibly broken old record.
fn pending_activity(data_dir: &Path, pending: Option<u64>) -> Result<Option<u64>, DeadhandError> {
    match pending {
        Some(activity) => Ok(Some(activity)),
        None => load_activity(data_dir),
    }
}

/// Replaces the settings file whole: a staged copy is on the disk before it
/// is renamed over the old one. Settings with every trigger off leave no
/// file.
fn store_settings(data_dir: &Path, stored: &StoredDeadhand) -> Result<(), DeadhandError> {
    disarm(data_dir).map_err(|source| io_error("disarm", data_dir, source))?;
    persist_settings(data_dir, stored)
}

fn persist_settings(data_dir: &Path, stored: &StoredDeadhand) -> Result<(), DeadhandError> {
    if stored.is_off() {
        return remove_settings_file(data_dir)
            .map_err(|source| io_error("remove settings", data_dir, source));
    }
    let encoded = stored.encode()?;
    let staged = data_dir.join(STAGED_SETTINGS_FILE);
    let path = data_dir.join(SETTINGS_FILE);
    write_staged_synced(&staged, &encoded)
        .map_err(|source| io_error("stage settings", &staged, source))?;
    fs::rename(&staged, &path).map_err(|source| io_error("replace settings", &path, source))?;
    sync_directory(data_dir).map_err(|source| io_error("sync directory", data_dir, source))?;
    // The settings now hold the same activity. An unremoved record remains safe to read.
    if let Err(error) = remove_activity(data_dir) {
        tracing::warn!(%error, "the committed deadhand activity record could not be removed");
    }
    Ok(())
}

fn remove_settings_file(data_dir: &Path) -> std::io::Result<()> {
    disarm(data_dir)?;
    // With every trigger off no timer counts: its elapsed counter goes too.
    run_counters().remove(data_dir);
    for name in [ELAPSED_FILE, SETTINGS_FILE] {
        match fs::remove_file(data_dir.join(name)) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    sync_directory(data_dir)?;
    remove_activity(data_dir)
}

fn write_wipe_marker(data_dir: &Path) -> Result<(), DeadhandError> {
    write_wipe_marker_using(data_dir, |file| file.write_all(WIPE_MARKER))
}

fn write_wipe_marker_using(
    data_dir: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<(), DeadhandError> {
    let path = data_dir.join(WIPE_MARKER_FILE);
    let mut file =
        File::create(&path).map_err(|source| io_error("create wipe marker", &path, source))?;
    let result = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| sync_directory(data_dir));
    drop(file);
    if let Err(source) = result {
        // No keys were destroyed. A failed write/sync must not commit a wipe on restart.
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(%error, "the failed wipe marker could not be removed");
        }
        if let Err(error) = sync_directory(data_dir) {
            tracing::warn!(%error, "the failed wipe marker removal could not be synced");
        }
        return Err(io_error("write wipe marker", &path, source));
    }
    Ok(())
}

fn wipe_marker_present(data_dir: &Path) -> Result<bool, DeadhandError> {
    let path = data_dir.join(WIPE_MARKER_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error("read wipe marker", &path, source)),
    }
}

/// S7: whether a finished wipe still owes leftovers a retry.
fn wipe_incomplete_present(data_dir: &Path) -> Result<bool, DeadhandError> {
    let path = data_dir.join(WIPE_INCOMPLETE_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error("read the wipe-incomplete marker", &path, source)),
    }
}

fn write_wipe_incomplete(data_dir: &Path) -> Result<(), DeadhandError> {
    let path = data_dir.join(WIPE_INCOMPLETE_FILE);
    write_synced(&path, WIPE_MARKER)
        .map_err(|source| io_error("write the wipe-incomplete marker", &path, source))?;
    sync_directory(data_dir).map_err(|source| io_error("sync directory", data_dir, source))
}

fn clear_wipe_incomplete(data_dir: &Path) -> Result<(), DeadhandError> {
    let path = data_dir.join(WIPE_INCOMPLETE_FILE);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(source) if source.kind() == ErrorKind::NotFound => {}
        Err(source) => return Err(io_error("remove the wipe-incomplete marker", &path, source)),
    }
    sync_directory(data_dir).map_err(|source| io_error("sync directory", data_dir, source))
}

/// Destroys the keys (again, for a wipe cut short) of the data directory and
/// of every folder Start fresh moved aside from it, deletes everything else
/// and those folders, and lasts the wipe marker. S7: an entry that cannot be
/// deleted after the keys are gone is renamed among the leftovers, and a
/// durable incomplete marker keeps retrying it at every later start; the wipe
/// itself still finishes, so this start is never a dead end. S8: an old mobile
/// root that cannot be cleaned follows the same path instead of failing.
async fn finish_wipe(
    data_dir: &Path,
    keep: &[&str],
    webview_profile: Option<&Path>,
) -> Result<(), DeadhandError> {
    let profile_pending = stage_profile_for_wipe(data_dir, webview_profile);
    destroy_keys(data_dir).await?;
    finish_wipe_after_keys(data_dir, keep, profile_pending).await
}

/// Stages the WebView profile for a wipe, logging a failure. `true` means the
/// caller records the profile-only marker after its deletion pass: a profile
/// never keeps the wipe incomplete and never causes the store's quarantine.
fn stage_profile_for_wipe(data_dir: &Path, profile: Option<&Path>) -> bool {
    let Some(profile) = profile else {
        return false;
    };
    match stage_webview_profile(data_dir, profile) {
        Ok(_) => false,
        Err(error) => {
            tracing::warn!(%error, "the WebView profile could not be staged for the wipe");
            true
        }
    }
}

/// [`finish_wipe`] once the live directory's keys are gone: the remaining
/// moved-aside keys, every file and sibling, and the marker.
async fn finish_wipe_after_keys(
    data_dir: &Path,
    keep: &[&str],
    profile_pending: bool,
) -> Result<(), DeadhandError> {
    let mut incomplete = false;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if let Some(old) = old_mobile_store_root(data_dir) {
        // T3: the keys of the old root's vault records, then the known entries.
        destroy_moved_aside_keys(&old).await;
        if let Err(error) = remove_old_mobile_store(data_dir) {
            // The live store moved away from this root (H3), but a leftover there is still this
            // device's data and must not survive a wipe.
            tracing::warn!(
                %error,
                "the deadhand wipe could not delete the old mobile store; the next start retries"
            );
            incomplete = true;
        }
    }
    let siblings = moved_aside_siblings(data_dir)?;
    for sibling in &siblings {
        destroy_moved_aside_keys(sibling).await;
    }
    let mut attempt = 1;
    while let Err(error) = delete_data(data_dir, keep).and(delete_moved_aside(&siblings)) {
        if attempt == DELETE_ATTEMPTS {
            // The keys are already gone, so nothing this device can open survives. A file another
            // process still holds must not dead-end every start: keep the incomplete marker and
            // retry the leftovers at the next start (S7).
            tracing::warn!(%error, "the deadhand wipe could not delete every entry; the keys are gone");
            incomplete = true;
            break;
        }
        attempt += 1;
        tokio::time::sleep(DELETE_RETRY_DELAY).await;
    }
    if profile_pending {
        record_pending_webview_profile(data_dir);
    } else if let Err(error) = clear_webview_profile_pending(data_dir) {
        tracing::warn!(%error, "a served WebView profile marker could not be removed");
    }
    if incomplete {
        write_wipe_incomplete(data_dir)?;
    } else {
        clear_wipe_incomplete(data_dir)?;
    }
    let marker = data_dir.join(WIPE_MARKER_FILE);
    match fs::remove_file(&marker) {
        Ok(()) => {}
        Err(source) if source.kind() == ErrorKind::NotFound => {}
        Err(source) => return Err(io_error("remove wipe marker", &marker, source)),
    }
    sync_directory(data_dir).map_err(|source| io_error("sync directory", data_dir, source))
}

/// S7: retries the leftovers a finished wipe could not delete, before the store opens. A live
/// `hub.redb` or `identity.current` is moved among the leftovers first, so the store always starts
/// empty; until every entry is gone the incomplete marker stays for the next start.
async fn retry_incomplete_wipe(
    data_dir: &Path,
    keep: &[&str],
    webview_profile: Option<&Path>,
) -> Result<(), DeadhandError> {
    quarantine_live_store_files(data_dir)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let mut incomplete =
        old_mobile_store_root(data_dir).is_some_and(|_| remove_old_mobile_store(data_dir).is_err());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut incomplete = false;
    let profile_pending = stage_profile_for_wipe(data_dir, webview_profile);
    let siblings = moved_aside_siblings(data_dir)?;
    if let Err(error) = delete_data(data_dir, keep).and(delete_moved_aside(&siblings)) {
        tracing::warn!(%error, "the deadhand wipe still cannot delete an entry; the next start retries");
        incomplete = true;
    }
    if profile_pending {
        record_pending_webview_profile(data_dir);
    }
    if incomplete {
        write_wipe_incomplete(data_dir)
    } else {
        clear_wipe_incomplete(data_dir)
    }
}

/// S7: with an incomplete wipe pending, the live store and identity must never open again: their
/// keys are gone, and any content they still hold is a survivor. Renames them among the leftovers
/// (deleted with the rest later); a rename that fails refuses the start rather than opening them.
fn quarantine_live_store_files(data_dir: &Path) -> Result<(), DeadhandError> {
    for name in ["hub.redb", "identity.current"] {
        let path = data_dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let leftover = leftover_path(data_dir, OsStr::new(name));
                fs::rename(&path, &leftover).map_err(|source| {
                    io_error("move a wipe survivor among the leftovers", &path, source)
                })?;
            }
            Err(source) if source.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(io_error("read a wipe survivor", &path, source)),
        }
    }
    sync_directory(data_dir).map_err(|source| io_error("sync directory", data_dir, source))
}

/// Deletes every OS keystore credential a vault record in `data_dir` names,
/// then every vault file.
async fn destroy_keys(data_dir: &Path) -> Result<(), DeadhandError> {
    let mut records = read_vault_records(data_dir).map_err(DeadhandError::Store)?;
    // The data-at-rest key goes with the vault keys (ADR 0067): without it nothing left in the
    // folder opens.
    records.extend(hub_store::data_key::read_data_key_record(data_dir));
    for record in &records {
        let discarded = tokio::time::timeout(
            KEYSTORE_DISCARD_TIMEOUT,
            record.discard_platform_credential(),
        )
        .await;
        if !matches!(discarded, Ok(Ok(()))) {
            tracing::warn!("the deadhand wipe left an OS keystore credential behind");
        }
    }
    // A re-seal journal holds frozen copies of vault records, and its records
    // name OS keystore credentials too; both go with the keys, before the
    // files.
    if let Err(error) = crate::app_password::discard_reseal_journal(data_dir).await {
        tracing::warn!(%error, "the deadhand wipe left a re-seal journal for the next start");
    }
    match std::fs::remove_file(data_dir.join(hub_store::data_key::DATA_KEY_FILE)) {
        Ok(()) => {}
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(io_error(
                "remove the data key",
                &data_dir.join(hub_store::data_key::DATA_KEY_FILE),
                source,
            ));
        }
    }
    remove_vault_directory(data_dir).map_err(DeadhandError::Store)
}

/// The known entries the mobile app kept at its old data root before H3: files and folders with
/// literal, app-created names (T3). Anything else in that root is not ours and stays.
const OLD_MOBILE_ROOT_FILES: &[&str] = &[
    "hub.redb",
    ".hub.lock",
    "identity.current",
    "connection-privacy.json",
    "relay-settings.json",
    "presence-settings.json",
    "push-settings.json",
    "link-previews.json",
    "space-relay-trust.json",
    "mirror-spaces.json",
    "mirror-frees.json",
    "syncing-spaces.json",
    "device-book.json",
    "device-cleanup.json",
    "dm-call-log.json",
    "backup-preferences.json",
    "backup-settings.json",
    "voice-settings.json",
    "voice-peer-volumes.json",
    "screen-share-settings.json",
    "mailbox-settings.json",
    "short-codes.v1",
    "deadhand.bin",
    "deadhand.activity",
    "deadhand.armed",
    "deadhand.bin.tmp",
    "deadhand.activity.tmp",
    "pairing-attempt.current",
    "paired-identity.pending",
];
const OLD_MOBILE_ROOT_DIRECTORIES: &[&str] = &[
    "content-blobs",
    "scoped-content-staging",
    "pasted-attachments",
];

/// T3: the app root the mobile build used before the store moved into a folder of its own:
/// `<root>/files/yappers` on Android, `<root>/yappers` on iOS. `None` for any other layout.
pub fn old_mobile_store_root(data_dir: &Path) -> Option<PathBuf> {
    let name = data_dir.file_name()?;
    if name != "yappers" {
        return None;
    }
    let parent = data_dir.parent()?;
    if parent.file_name()? == "files" {
        parent.parent().map(Path::to_path_buf)
    } else {
        Some(parent.to_path_buf())
    }
}

/// T3: deletes the known store entries left in the mobile app's old data root. Only literal,
/// app-created names are touched, and a link is never followed. Called at every mobile start and
/// by the wipe; a missing root is already clean.
pub fn remove_old_mobile_store(data_dir: &Path) -> std::io::Result<()> {
    let Some(root) = old_mobile_store_root(data_dir) else {
        return Ok(());
    };
    let mut failure = None;
    for name in OLD_MOBILE_ROOT_FILES {
        if let Err(error) = remove_real_file(&root.join(name)) {
            failure.get_or_insert(error);
        }
    }
    for name in OLD_MOBILE_ROOT_DIRECTORIES {
        if let Err(error) = remove_real_directory(&root.join(name)) {
            failure.get_or_insert(error);
        }
    }
    for name in ["app.log", "app.1.log", "app.2.log"] {
        if let Err(error) = remove_real_file(&root.join("logs").join(name)) {
            failure.get_or_insert(error);
        }
    }
    if let Err(error) = remove_vault_files_in(&root.join("vault")) {
        failure.get_or_insert(error);
    }
    failure.map_or(Ok(()), Err)
}

fn remove_vault_files_in(directory: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) if is_real_directory(&metadata) => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let entries = fs::read_dir(directory)?;
    for entry in entries {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.ends_with(".vault") || name.ends_with(".vault.tmp") {
            remove_real_file(&entry.path())?;
        }
    }
    Ok(())
}

fn remove_real_file(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => fs::remove_file(path),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn remove_real_directory(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if is_real_directory(&metadata) => fs::remove_dir_all(path),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// A real directory, never a symlink or a Windows junction.
fn is_real_directory(metadata: &fs::Metadata) -> bool {
    let file_type = metadata.file_type();
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        file_type.is_dir() && !file_type.is_symlink() && !file_type.is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        file_type.is_dir() && !file_type.is_symlink()
    }
}

/// Whether `candidate` names a folder Start fresh moved aside from a data
/// directory named `data_dir_name`: exactly `<data_dir_name>.moved-<stamp>`,/// where the stamp is digits in one to three dash-separated groups (the
/// desktop's `20261006-141320`, the mobile builds' Unix seconds, and a `-2`,
/// `-3` for a taken name). Anything else beside the data directory is not ours.
pub fn is_moved_aside_name(data_dir_name: &OsStr, candidate: &OsStr) -> bool {
    let Some(stamp) = candidate
        .as_encoded_bytes()
        .strip_prefix(data_dir_name.as_encoded_bytes())
        .and_then(|rest| rest.strip_prefix(MOVED_ASIDE_INFIX))
    else {
        return false;
    };
    let mut groups = 0;
    for group in stamp.split(|byte| *byte == b'-') {
        groups += 1;
        if groups > 3 || group.is_empty() || !group.iter().all(u8::is_ascii_digit) {
            return false;
        }
    }
    groups > 0
}

/// The folders Start fresh moved aside from `data_dir`: real directories
/// beside it whose names [`is_moved_aside_name`] accepts. A symlink or a
/// junction with such a name is left alone, and never followed.
fn moved_aside_siblings(data_dir: &Path) -> Result<Vec<PathBuf>, DeadhandError> {
    let (Some(parent), Some(name)) = (data_dir.parent(), data_dir.file_name()) else {
        return Ok(Vec::new());
    };
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        // A parent the app may not list may hold a moved-aside folder this wipe must delete:
        // it is unfinished, never "no folder of ours" (T3).
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error("read directory", parent, source)),
    };
    let mut siblings = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| io_error("read directory", parent, source))?;
        if !is_moved_aside_name(name, &entry.file_name()) {
            continue;
        }
        let path = parent.join(entry.file_name());
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_dir() => siblings.push(path),
            Ok(_) => tracing::warn!("the deadhand wipe left a moved-aside name that is no folder"),
            Err(source) if source.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(io_error("read metadata", &path, source)),
        }
    }
    Ok(siblings)
}

/// Destroys a moved-aside folder's keys as [`destroy_keys`] does the live
/// ones. A vault that does not read is still deleted with its folder.
async fn destroy_moved_aside_keys(sibling: &Path) {
    if let Err(error) = destroy_keys(sibling).await {
        tracing::warn!(%error, "a moved-aside vault is deleted with its folder");
    }
}

/// Deletes every moved-aside folder, going on past a failure, and reports the first one.
fn delete_moved_aside(siblings: &[PathBuf]) -> Result<(), DeadhandError> {
    let mut failure = None;
    for sibling in siblings {
        match fs::remove_dir_all(sibling) {
            Ok(()) => {}
            Err(source) if source.kind() == ErrorKind::NotFound => {}
            Err(source) => {
                failure.get_or_insert_with(|| io_error("delete", sibling, source));
            }
        }
    }
    if let Some(parent) = siblings.first().and_then(|sibling| sibling.parent()) {
        sync_directory(parent).map_err(|source| io_error("sync directory", parent, source))?;
    }
    failure.map_or(Ok(()), Err)
}

/// One pass over `data_dir`: deletes every entry but the wipe markers and
/// `keep`, going on past a failure, and reports the first one. S7: an entry
/// that cannot be deleted is renamed among the leftovers so its live name
/// never opens again.
fn delete_data(data_dir: &Path, keep: &[&str]) -> Result<(), DeadhandError> {
    let entries =
        fs::read_dir(data_dir).map_err(|source| io_error("read directory", data_dir, source))?;
    let mut failure = None;
    for entry in entries {
        let entry = entry.map_err(|source| io_error("read directory", data_dir, source))?;
        let name = entry.file_name();
        let name = name.as_os_str();
        if name == WIPE_MARKER_FILE
            || name == WIPE_INCOMPLETE_FILE
            || name == WEBVIEW_PROFILE_PENDING_FILE
            || keep.iter().any(|kept| name == *kept)
        {
            continue;
        }
        let path = entry.path();
        let removed = match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(error) => Err(error),
        };
        match removed {
            Ok(()) => {}
            Err(source) if source.kind() == ErrorKind::NotFound => {}
            Err(source) => {
                let name = name.to_os_string();
                if !name.to_string_lossy().starts_with(WIPE_LEFTOVER_PREFIX) {
                    let leftover = leftover_path(data_dir, &name);
                    match fs::rename(&path, &leftover) {
                        Ok(()) => tracing::warn!(
                            %source,
                            path = %leftover.display(),
                            "an entry a wipe cannot delete was moved among the leftovers"
                        ),
                        Err(error) => tracing::warn!(
                            %error,
                            path = %path.display(),
                            "an entry a wipe cannot delete or move aside stays"
                        ),
                    }
                }
                failure.get_or_insert_with(|| io_error("delete", &path, source));
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

/// S7: where an entry that survives a wipe is kept: `wipe-leftover.<name>`, with `-2`, `-3` and on
/// for a taken name. A rename that still fails leaves the live name, which only the incomplete
/// start's quarantine may then refuse.
fn leftover_path(data_dir: &Path, name: &OsStr) -> PathBuf {
    let mut base = OsString::from(WIPE_LEFTOVER_PREFIX);
    base.push(name);
    let candidate = data_dir.join(&base);
    if fs::symlink_metadata(&candidate).is_err() {
        return candidate;
    }
    for attempt in 2..=100 {
        let mut unique = base.clone();
        unique.push(format!("-{attempt}"));
        let candidate = data_dir.join(unique);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    data_dir.join(base)
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// A stage is disposable. Unlink it first, then refuse any entry planted before open;
/// `create_new` never follows a symlink. Directories remain errors unless explicitly repaired.
fn write_staged_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = File::options().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Has the disk hold a rename or deletion in `directory` too.
#[cfg(unix)]
fn sync_directory(directory: &Path) -> std::io::Result<()> {
    File::open(directory)?.sync_all()
}

/// Windows offers no directory sync through `std`; NTFS journals the rename
/// or deletion itself.
#[cfg(not(unix))]
fn sync_directory(_directory: &Path) -> std::io::Result<()> {
    Ok(())
}

fn io_error(operation: &'static str, path: &Path, source: std::io::Error) -> DeadhandError {
    DeadhandError::Io {
        operation,
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests;
