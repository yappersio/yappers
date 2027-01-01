//! The deadhand pack as the desktop runs it (test round 1, T44); hub-app's
//! `deadhand.rs` holds the triggers, the settings file and the wipe itself.
//!
//! - At process start, before the store opens, [`prepare_deadhand_start`]
//!   finishes a wipe that was begun, or wipes when the inactivity timer's
//!   period passed, before any prompt or content.
//! - While the app runs, `deadhand_commands.rs` ticks every minute
//!   ([`DesktopState::deadhand_tick_now`]): locked (the startup prompt or the
//!   lock screen) past the period, it wipes; unlocked, it records the
//!   presence the timer counts from hourly, or after a clock correction. A lock records it too.
//! - A wipe ([`DesktopState::deadhand_wipe`]) locks the UI, destroys the keys,
//!   then ends calls, voice, transfers and the network (bounded). The command
//!   that asked for it has hidden the window; it then clears the webview's own
//!   storage and restarts the process, whose start deletes the rest and
//!   opens at onboarding.
//! - The settings: each trigger has its own command, needs the app unlocked
//!   and the app password, and turning one on needs a recovery proof: three
//!   recovery words from this device's root vault, or another active device.
//!
//! Every change goes out as the `deadhand-changed` event with the whole
//! [`DeadhandStatusResponse`]; its `seq` orders the statuses the UI hears.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};

use hub_app::{
    AppPasswordError, DEADHAND_INACTIVITY_DAYS, DeadhandError, DeadhandRecoveryProof,
    DeadhandStart, MAX_PANIC_SHORTCUT_BYTES,
};
use hub_store::DataDir;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use super::{
    AppLockErrorKind, DesktopOpenError, DesktopState, DesktopStateError,
    MAX_BACKUP_WORD_INPUT_BYTES,
    app_lock::{app_password_input, map_app_password_error},
    now_ms,
};

/// How often an unlocked app records its presence for the inactivity timer.
const PRESENCE_INTERVAL_MS: u64 = 60 * 60 * 1_000;
/// How long a wipe waits for calls, transfers and the network to end before
/// the process restarts anyway.
const WIPE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// The recovery phrase is 12 or 24 words.
const MAX_RECOVERY_WORD_POSITION: usize = 23;
const SHORTCUT_MODIFIERS: [&str; 4] = ["Control", "Alt", "Shift", "Super"];
const MAX_SHORTCUT_KEY_BYTES: usize = 24;

/// Files this process holds while it starts, which a wipe at start keeps.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const HELD_AT_START: &[&str] = &[crate::single_instance::STARTUP_LOCK_FILE];
#[cfg(any(target_os = "android", target_os = "ios"))]
const HELD_AT_START: &[&str] = &[];

/// The deadhand's process state: the order of its statuses, the one wipe a
/// process runs, and the last presence recorded.
pub(super) struct DesktopDeadhand {
    seq: AtomicU64,
    wiping: AtomicBool,
    wiped_at_start: bool,
    /// The last focus, resume or switch the timer has not looked at yet; 0 for none.
    foreground_ms: AtomicU64,
    /// Use of this account the other accounts have not heard of yet; 0 for none.
    device_presence_ms: AtomicU64,
    last_presence_ms: AtomicU64,
    /// Wakes the inactivity timer: its settings, the app password or the lock changed.
    wake: tokio::sync::Notify,
}

impl DesktopDeadhand {
    pub(super) fn new(wiped_at_start: bool) -> Self {
        Self {
            seq: AtomicU64::new(0),
            wiping: AtomicBool::new(false),
            wiped_at_start,
            foreground_ms: AtomicU64::new(0),
            device_presence_ms: AtomicU64::new(0),
            last_presence_ms: AtomicU64::new(0),
            wake: tokio::sync::Notify::new(),
        }
    }
}

/// The longest the inactivity timer sleeps at once: its deadlines are wall-clock times and the
/// monotonic clock it sleeps on stops while the system sleeps (code review P5 #7).
const MAX_DEADHAND_WAIT: Duration = Duration::from_secs(60 * 60);
/// The shortest: a deadline already past that did not act (a presence that could not be
/// recorded) is looked at again after this, never in a busy loop.
const MIN_DEADHAND_WAIT: Duration = Duration::from_secs(60);

/// How long the inactivity timer sleeps at `now_ms`; `None` until a change wakes it. Unlocked,
/// it next records presence; locked, it next looks at the wipe deadline; with the timer off or
/// no account, it waits for a change.
fn next_deadhand_wait(
    now_ms: u64,
    locked: Option<bool>,
    timer_on: bool,
    wipe_due_at_ms: Option<u64>,
    last_presence_ms: u64,
) -> Option<Duration> {
    if !timer_on {
        return None;
    }
    let due_ms = match locked? {
        true => wipe_due_at_ms?,
        false => last_presence_ms.saturating_add(PRESENCE_INTERVAL_MS),
    };
    Some(
        Duration::from_millis(due_ms.saturating_sub(now_ms))
            .clamp(MIN_DEADHAND_WAIT, MAX_DEADHAND_WAIT),
    )
}

/// Runs before the store in `data_dir` opens: finishes a begun wipe, or runs
/// the inactivity timer. `true` when this start wiped the data directory.
pub(super) async fn prepare_deadhand_start(
    data_dir: Option<&Path>,
    now_ms: u64,
) -> Result<bool, DesktopOpenError> {
    let data_dir = DataDir::resolve(data_dir)?;
    let webview_profile = crate::webview_profile::current();
    let start = hub_app::deadhand_start(
        data_dir.path(),
        now_ms,
        HELD_AT_START,
        webview_profile.as_deref(),
    )
    .await?;
    Ok(start != DeadhandStart::Continue)
}

/// The deadhand as the settings screen shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeadhandStatusResponse {
    /// An app password is set: the triggers can be turned on. Without one
    /// every trigger is off.
    available: bool,
    /// The system-wide shortcut that opens the panic prompt; `null` while the
    /// panic trigger is off.
    panic_shortcut: Option<String>,
    /// A duress password is set.
    duress_set: bool,
    /// The inactivity timer's period; `null` while it is off.
    inactivity_days: Option<u16>,
    /// While the timer is on: the last time the app was known unlocked, which
    /// it counts from (Unix ms).
    last_unlocked_at_ms: Option<u64>,
    /// While the timer is on: when it wipes unless the app is unlocked before.
    wipe_due_at_ms: Option<u64>,
    /// This device holds the account's recovery words, so a words proof can
    /// turn a trigger on; without them only another device can.
    recovery_words_available: bool,
    /// Grows with every change in this process: of two statuses, the one with
    /// the higher `seq` is newer.
    seq: u64,
}

/// What proves that the account outlives a wipe, as a command takes it:
/// `{ "kind": "otherDevice" }`, or `{ "kind": "words", "positions": [..3],
/// "words": [..3] }` with zero-based positions in the recovery phrase.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeadhandProofInput {
    OtherDevice,
    Words {
        positions: [usize; hub_app::BACKUP_VERIFICATION_WORDS],
        words: [String; hub_app::BACKUP_VERIFICATION_WORDS],
    },
}

impl DeadhandProofInput {
    fn validate(&self) -> Result<(), DesktopStateError> {
        let Self::Words { positions, words } = self else {
            return Ok(());
        };
        let valid = positions
            .iter()
            .all(|position| *position <= MAX_RECOVERY_WORD_POSITION)
            && words
                .iter()
                .all(|word| !word.trim().is_empty() && word.len() <= MAX_BACKUP_WORD_INPUT_BYTES);
        if valid {
            Ok(())
        } else {
            Err(deadhand_refusal(DeadhandErrorKind::RecoveryWordsWrong))
        }
    }

    fn as_proof(&self) -> DeadhandRecoveryProof<'_> {
        match self {
            Self::OtherDevice => DeadhandRecoveryProof::OtherDevice,
            Self::Words { positions, words } => DeadhandRecoveryProof::Words([
                (positions[0], words[0].as_str()),
                (positions[1], words[1].as_str()),
                (positions[2], words[2].as_str()),
            ]),
        }
    }
}

impl Drop for DeadhandProofInput {
    fn drop(&mut self) {
        if let Self::Words { words, .. } = self {
            words.iter_mut().for_each(Zeroize::zeroize);
        }
    }
}

/// Why a deadhand command was refused, beside the app password's own
/// refusals (`app_password_wrong` and the others, see `app_lock.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeadhandErrorKind {
    /// Turning a trigger on needs a recovery proof.
    RecoveryProofRequired,
    RecoveryWordsWrong,
    /// This device holds no recovery words: prove another device instead.
    RecoveryWordsUnavailable,
    NoOtherDevice,
    DuressSameAsPassword,
    ShortcutInvalid,
    PeriodInvalid,
    /// The panic trigger is off: the panic prompt wipes nothing.
    PanicOff,
    /// A wipe is under way: the app restarts in a moment.
    Wiping,
    Failed,
}

impl DeadhandErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::RecoveryProofRequired => "deadhand_recovery_proof_required",
            Self::RecoveryWordsWrong => "deadhand_recovery_words_wrong",
            Self::RecoveryWordsUnavailable => "deadhand_recovery_words_unavailable",
            Self::NoOtherDevice => "deadhand_no_other_device",
            Self::DuressSameAsPassword => "deadhand_duress_same_as_password",
            Self::ShortcutInvalid => "deadhand_shortcut_invalid",
            Self::PeriodInvalid => "deadhand_period_invalid",
            Self::PanicOff => "deadhand_panic_off",
            Self::Wiping => "deadhand_wiping",
            Self::Failed => "deadhand_failed",
        }
    }
}

/// What a tick of the running timer found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeadhandTick {
    Idle,
    /// Locked past the inactivity period: wipe now.
    Wipe,
}

impl DesktopState {
    pub fn deadhand_status(&self) -> Result<DeadhandStatusResponse, DesktopStateError> {
        // Read before the settings: a change racing this read shows up in a
        // later status with a higher `seq`.
        let seq = self.deadhand.seq.load(Ordering::Acquire);
        let (available, identity) = match self.app.app_password_status() {
            Ok(status) => (
                status.password_set(),
                self.app
                    .store()
                    .local_identity()
                    .map_err(|_| DesktopStateError::StateUnavailable)?,
            ),
            Err(AppPasswordError::AccountNotInitialized) => (false, None),
            Err(error) => return Err(map_app_password_error(error)),
        };
        let settings = self.app.deadhand_settings().map_err(map_deadhand_error)?;
        let recovery_words_available = match identity {
            Some(identity) => self
                .app
                .has_local_root(identity.account_id())
                .map_err(|_| DesktopStateError::StateUnavailable)?,
            None => false,
        };
        Ok(DeadhandStatusResponse {
            available,
            panic_shortcut: settings.panic_shortcut().map(str::to_owned),
            duress_set: settings.duress_set(),
            inactivity_days: settings.inactivity_days(),
            last_unlocked_at_ms: settings.last_unlocked_ms(),
            wipe_due_at_ms: settings.wipe_due_at_ms(),
            recovery_words_available,
            seq,
        })
    }

    /// Turns the panic trigger on with `shortcut`, changes the shortcut, or
    /// turns it off (`None`).
    pub async fn deadhand_set_panic(
        &self,
        password: String,
        shortcut: Option<String>,
        proof: Option<DeadhandProofInput>,
    ) -> Result<DeadhandStatusResponse, DesktopStateError> {
        let password = app_password_input(password)?;
        if let Some(shortcut) = &shortcut {
            validate_panic_shortcut(shortcut)?;
        }
        self.require_deadhand_change(proof.as_ref())?;
        self.app
            .set_deadhand_panic(
                password,
                shortcut,
                proof.as_ref().map(DeadhandProofInput::as_proof),
                now_ms(),
            )
            .await
            .map_err(map_deadhand_error)?;
        self.deadhand_changed()
    }

    /// Sets the duress password, changes it, or turns it off (`None`).
    pub async fn deadhand_set_duress(
        &self,
        password: String,
        duress_password: Option<String>,
        proof: Option<DeadhandProofInput>,
    ) -> Result<DeadhandStatusResponse, DesktopStateError> {
        let password = app_password_input(password)?;
        let duress_password = duress_password.map(app_password_input).transpose()?;
        self.require_deadhand_change(proof.as_ref())?;
        self.app
            .set_deadhand_duress(
                password,
                duress_password,
                proof.as_ref().map(DeadhandProofInput::as_proof),
                now_ms(),
            )
            .await
            .map_err(map_deadhand_error)?;
        self.deadhand_changed()
    }

    /// Turns the inactivity timer on for `days`, changes its period, or turns
    /// it off (`None`).
    pub async fn deadhand_set_inactivity(
        &self,
        password: String,
        days: Option<u16>,
        proof: Option<DeadhandProofInput>,
    ) -> Result<DeadhandStatusResponse, DesktopStateError> {
        let password = app_password_input(password)?;
        if days.is_some_and(|days| !DEADHAND_INACTIVITY_DAYS.contains(&days)) {
            return Err(deadhand_refusal(DeadhandErrorKind::PeriodInvalid));
        }
        self.require_deadhand_change(proof.as_ref())?;
        self.app
            .set_deadhand_inactivity(
                password,
                days,
                proof.as_ref().map(DeadhandProofInput::as_proof),
                now_ms(),
            )
            .await
            .map_err(map_deadhand_error)?;
        self.deadhand_changed()
    }

    /// The panic prompt's check, locked or not: the right password confirms
    /// the wipe, which the caller runs next ([`Self::deadhand_wipe`]); a wrong
    /// one counts toward the password's backoff.
    pub async fn deadhand_confirm_panic(&self, password: String) -> Result<(), DesktopStateError> {
        let password = app_password_input(password)?;
        self.require_not_wiping()?;
        self.app
            .confirm_deadhand_wipe(password, now_ms())
            .await
            .map_err(map_deadhand_error)
    }

    /// Wipes this device: locks the UI and stops a screen share and a watch,
    /// destroys the keys (hub-app's `begin_deadhand_wipe`), then ends calls,
    /// voice, transfers and the network within [`WIPE_SHUTDOWN_TIMEOUT`]. The
    /// caller restarts the process, whose start deletes the rest. One wipe
    /// runs per process: a second trigger meanwhile is refused as
    /// `deadhand_wiping`.
    pub(crate) async fn deadhand_wipe(&self) -> Result<(), DesktopStateError> {
        if self.deadhand.wiping.swap(true, Ordering::AcqRel) {
            return Err(deadhand_refusal(DeadhandErrorKind::Wiping));
        }
        self.lock_for_wipe();
        self.screen_share_lock_stop().await;
        if let Err(error) = self.app.begin_deadhand_wipe().await {
            // Nothing was destroyed: the marker could not be written.
            self.deadhand.wiping.store(false, Ordering::Release);
            return Err(map_deadhand_error(error));
        }
        let _ = tokio::time::timeout(WIPE_SHUTDOWN_TIMEOUT, self.shutdown_network()).await;
        Ok(())
    }

    /// A focus, resume or deliberate account change. Check the password on the store worker.
    pub(crate) fn account_foreground(&self) {
        self.deadhand
            .foreground_ms
            .store(now_ms(), Ordering::Release);
        self.deadhand_wake();
    }

    /// When the person was last seen using this account, once; 0 for no news. The caller tells
    /// the other accounts, at most once per the returned interval.
    pub(crate) fn take_device_presence(&self) -> (u64, u64) {
        (
            self.deadhand.device_presence_ms.swap(0, Ordering::AcqRel),
            PRESENCE_INTERVAL_MS,
        )
    }

    /// The running inactivity timer: locked past the period it answers
    /// [`DeadhandTick::Wipe`]; unlocked it records the presence the timer
    /// counts from every [`PRESENCE_INTERVAL_MS`], or after a backward clock correction. Its file
    /// reads, writes and write retries run as store work, never holding a runtime worker.
    pub(crate) fn deadhand_tick_now(&self) -> DeadhandTick {
        hub_app::run_store_work(|| self.deadhand_tick(now_ms()))
    }

    fn deadhand_tick(&self, now_ms: u64) -> DeadhandTick {
        if self.deadhand_wiping() {
            return DeadhandTick::Idle;
        }
        let foreground = self.deadhand.foreground_ms.swap(0, Ordering::AcqRel);
        if foreground != 0
            && self
                .app
                .app_password_status()
                .is_ok_and(|status| !status.password_set())
        {
            self.deadhand
                .device_presence_ms
                .store(foreground, Ordering::Release);
            return DeadhandTick::Idle;
        }
        match self.app_locked() {
            Some(true) if self.app.deadhand_inactivity_due(now_ms) => DeadhandTick::Wipe,
            Some(false)
                if now_ms < self.deadhand.last_presence_ms.load(Ordering::Acquire)
                    || now_ms
                        .saturating_sub(self.deadhand.last_presence_ms.load(Ordering::Acquire))
                        >= PRESENCE_INTERVAL_MS =>
            {
                self.record_deadhand_presence(now_ms);
                self.deadhand
                    .device_presence_ms
                    .store(now_ms, Ordering::Release);
                DeadhandTick::Idle
            }
            _ => DeadhandTick::Idle,
        }
    }

    /// True from the moment a wipe began in this process.
    pub(crate) fn deadhand_wiping(&self) -> bool {
        self.deadhand.wiping.load(Ordering::Acquire)
    }

    /// True when this process's start wiped the data directory: the webview's
    /// own storage is cleared once more.
    pub(crate) const fn deadhand_wiped_at_start(&self) -> bool {
        self.deadhand.wiped_at_start
    }

    /// Records that the app is unlocked at `now_ms`, for the inactivity timer.
    /// The core retains failed writes as pending activity and retries them even locked; an
    /// unwritten presence is not the last one, so the timer looks again after
    /// [`MIN_DEADHAND_WAIT`] rather than a whole [`PRESENCE_INTERVAL_MS`].
    pub(super) fn record_deadhand_presence(&self, now_ms: u64) {
        match self.app.record_deadhand_presence(now_ms) {
            Ok(()) => self
                .deadhand
                .last_presence_ms
                .store(now_ms, Ordering::Release),
            Err(error) => tracing::warn!(%error, "the deadhand presence write is pending"),
        }
    }

    pub(crate) fn flush_deadhand_activity(&self) {
        if let Err(error) = self.app.flush_deadhand_activity() {
            tracing::warn!(%error, "the final deadhand activity write did not finish");
        }
    }

    /// An unlock, or the lock of an unlocked app: the person is here, for every account.
    pub(super) fn unlocked_presence(&self) {
        self.deadhand
            .device_presence_ms
            .store(now_ms(), Ordering::Release);
    }

    /// Moves the deadhand status on: triggers changed, the password changed,
    /// or an authenticated unlock renewed activity.
    pub(super) fn deadhand_moved(&self) {
        self.deadhand.seq.fetch_add(1, Ordering::AcqRel);
        self.deadhand_wake();
    }

    /// Wakes the inactivity timer to look at its deadline anew.
    pub(super) fn deadhand_wake(&self) {
        self.deadhand.wake.notify_one();
    }

    /// The inactivity timer's wake: a change of its settings, the password or the lock.
    pub(crate) fn deadhand_woken(&self) -> &tokio::sync::Notify {
        &self.deadhand.wake
    }

    /// How long the inactivity timer sleeps now; `None` until [`Self::deadhand_woken`]. Its
    /// settings read (which may retry a pending activity write) runs as store work.
    pub(crate) fn deadhand_next_wait(&self) -> Option<Duration> {
        hub_app::run_store_work(|| self.deadhand_next_wait_inline())
    }

    fn deadhand_next_wait_inline(&self) -> Option<Duration> {
        let now = now_ms();
        let Ok(settings) = self.app.deadhand_settings() else {
            return Some(MAX_DEADHAND_WAIT);
        };
        let locked = self.app_locked();
        if locked == Some(false) && settings.inactivity_days().is_none() {
            return Some(Duration::from_millis(PRESENCE_INTERVAL_MS));
        }
        next_deadhand_wait(
            now,
            locked,
            settings.inactivity_days().is_some(),
            settings.wipe_due_at_ms(),
            self.deadhand.last_presence_ms.load(Ordering::Acquire),
        )
    }

    fn deadhand_changed(&self) -> Result<DeadhandStatusResponse, DesktopStateError> {
        self.deadhand_moved();
        self.deadhand_status()
    }

    fn require_deadhand_change(
        &self,
        proof: Option<&DeadhandProofInput>,
    ) -> Result<(), DesktopStateError> {
        if let Some(proof) = proof {
            proof.validate()?;
        }
        self.require_not_wiping()?;
        self.require_app_unlocked()
    }

    fn require_not_wiping(&self) -> Result<(), DesktopStateError> {
        if self.deadhand_wiping() {
            Err(deadhand_refusal(DeadhandErrorKind::Wiping))
        } else {
            Ok(())
        }
    }
}

/// A panic shortcut as `tauri-plugin-global-shortcut` parses it and the UI
/// builds it: one to four distinct modifiers (`Control`, `Alt`, `Shift`,
/// `Super`), then one key code (`KeyP`, `F12`...), joined by `+`. At least one
/// modifier: a bare key would be taken from every other app.
fn validate_panic_shortcut(shortcut: &str) -> Result<(), DesktopStateError> {
    let invalid = || deadhand_refusal(DeadhandErrorKind::ShortcutInvalid);
    if shortcut.len() > MAX_PANIC_SHORTCUT_BYTES {
        return Err(invalid());
    }
    let parts = shortcut.split('+').collect::<Vec<_>>();
    let Some((key, modifiers)) = parts.split_last() else {
        return Err(invalid());
    };
    let key_valid = !key.is_empty()
        && key.len() <= MAX_SHORTCUT_KEY_BYTES
        && key.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && !SHORTCUT_MODIFIERS.contains(key);
    let modifiers_valid = !modifiers.is_empty()
        && modifiers
            .iter()
            .all(|modifier| SHORTCUT_MODIFIERS.contains(modifier))
        && modifiers
            .iter()
            .enumerate()
            .all(|(index, modifier)| !modifiers[..index].contains(modifier));
    if key_valid && modifiers_valid {
        Ok(())
    } else {
        Err(invalid())
    }
}

const fn deadhand_refusal(kind: DeadhandErrorKind) -> DesktopStateError {
    DesktopStateError::AppLock(AppLockErrorKind::Deadhand(kind))
}

fn map_deadhand_error(error: DeadhandError) -> DesktopStateError {
    let kind = match error {
        DeadhandError::Password(error) => return map_app_password_error(error),
        DeadhandError::RecoveryProofRequired => DeadhandErrorKind::RecoveryProofRequired,
        DeadhandError::RecoveryWordsWrong => DeadhandErrorKind::RecoveryWordsWrong,
        DeadhandError::RecoveryWordsUnavailable => DeadhandErrorKind::RecoveryWordsUnavailable,
        DeadhandError::NoOtherDevice => DeadhandErrorKind::NoOtherDevice,
        DeadhandError::DuressSameAsPassword => DeadhandErrorKind::DuressSameAsPassword,
        DeadhandError::ShortcutInvalid => DeadhandErrorKind::ShortcutInvalid,
        DeadhandError::PeriodInvalid => DeadhandErrorKind::PeriodInvalid,
        DeadhandError::PanicOff => DeadhandErrorKind::PanicOff,
        DeadhandError::DevicesUnavailable
        | DeadhandError::Corrupt
        | DeadhandError::NeedsNewerApp(_)
        | DeadhandError::Io { .. }
        | DeadhandError::Store(_)
        | DeadhandError::Vault(_) => DeadhandErrorKind::Failed,
    };
    deadhand_refusal(kind)
}

#[cfg(test)]
mod tests;
