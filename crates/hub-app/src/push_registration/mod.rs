//! Durable, event-driven push registration. Mail delivery does not depend on push.
use hub_core::push::PushRegistrationPlain;
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

mod registration;
mod sibling;
mod space_wake;
mod state;
pub use space_wake::*;
pub use state::*;
pub(crate) mod transport;
pub use transport::{PushNetwork, PushWakeOutcome};

pub const PUSH_REFRESH: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const PUSH_MAX_ATTEMPTS: u8 = 8;
pub type PushFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushAttemptError {
    Retry,
    Unsupported(PushUnsupported),
}

/// Native and network adapters. The runtime serializes native enable/disable calls.
pub trait PushHost: Send + Sync {
    /// `Retry`: the native side answered late (a permission prompt still open, a slow token);
    /// the enable is retried, and a token that arrives meanwhile registers.
    fn native_enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>>;
    fn native_disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>>;
    fn register(
        &self,
        tokens: Option<PushRegistrationPlain>,
        decision_version: u64,
    ) -> PushFuture<'_, Result<Option<LastPushRegistration>, PushAttemptError>>;
    fn changed(&self, snapshot: PushSnapshot);
}

pub fn push_retry_delay(attempts: u8) -> Duration {
    crate::backoff::capped_doubling(
        u32::from(attempts),
        Duration::from_secs(60),
        16,
        Duration::from_secs(6 * 60 * 60),
    )
}

#[derive(Clone)]
struct Machine {
    record: PushRecord,
    mobile: bool,
    privacy: bool,
    /// This device's presentation policy; never overwrites its saved push choice.
    notifications_allowed: bool,
    native: bool,
    revision: u64,
    generation: u64,
    intent_generation: u64,
    attempts: u8,
    enable: bool,
    /// The last native enable answered late: it is retried after a backoff and on every rearm.
    native_retry: bool,
    waiting_token: bool,
    disable: bool,
    retry_at: Option<Instant>,
    refresh_at: Option<Instant>,
}

impl Machine {
    fn enabled(&self) -> bool {
        self.notifications_allowed
            && effective_push_setting(self.record.push_choice, self.mobile, self.privacy)
    }
    fn snapshot(&self) -> PushSnapshot {
        PushSnapshot {
            enabled: self.enabled(),
            explicit: self.record.push_choice,
            default_reason: if !self.mobile {
                PushDefaultReason::Desktop
            } else if self.privacy {
                PushDefaultReason::Privacy
            } else {
                PushDefaultReason::None
            },
            state: self.record.state,
            revision: self.revision,
        }
    }
    fn rearm(&mut self, fresh_token: bool) {
        self.generation += 1;
        self.attempts = 0;
        self.retry_at = None;
        self.refresh_at = None;
        if !self.mobile || !self.native {
            self.enable = false;
            self.native_retry = false;
            self.record.state = PushState::Unsupported(PushUnsupported::NoNativePush);
            return;
        }
        if self.enabled() {
            self.record.unregister_pending = false;
            self.disable = false;
            self.enable |= fresh_token || self.native_retry;
            self.waiting_token |= fresh_token || self.enable;
        } else {
            self.enable = false;
            self.native_retry = false;
            self.waiting_token = false;
        }
        // Unsupported capability/permission results do not turn into retries on token or route events.
        if matches!(self.record.state, PushState::Unsupported(_)) {
            self.disable = self.record.unregister_pending;
        } else {
            self.record.state = if self.enabled() || self.record.unregister_pending {
                PushState::Pending
            } else {
                PushState::Off
            };
        }
    }
}

enum Action {
    Enable,
    Disable,
    Register(Option<PushRegistrationPlain>, u64),
}

pub struct PushRegistration {
    machine: Mutex<Machine>,
    storage: Arc<dyn PushSettingsStorage>,
    changes: watch::Sender<u64>,
}

impl PushRegistration {
    pub fn open(
        storage: Arc<dyn PushSettingsStorage>,
        mobile: bool,
        privacy: bool,
        notifications_allowed: Option<bool>,
    ) -> io::Result<Self> {
        // Never-brick D02: a record that does not decode (damaged, an impossible state) never
        // disables push for good, and never turns it on by itself either: it opens with push off
        // and an unregister owed (a registration it named may still be live), and the person's
        // next choice rewrites it. Only a newer app's record (`Unsupported`) is refused: its
        // data is good and an update reads it.
        let record = match storage.load()?.map(|bytes| PushRecord::decode(&bytes)) {
            None => PushRecord::default(),
            Some(Ok(record)) => record,
            Some(Err(error)) if error.kind() == io::ErrorKind::Unsupported => return Err(error),
            Some(Err(error)) => {
                tracing::warn!(%error, "push settings are damaged; push stays off until chosen");
                PushRecord::damaged()
            }
        };
        // A cold native wake has no WebView policy yet. The existing durable
        // off/unregister state retains suppression without a settings-schema change.
        let notifications_allowed = notifications_allowed
            .unwrap_or(!record.unregister_pending && record.state != PushState::Off);
        let mut machine = Machine {
            record,
            mobile,
            privacy,
            notifications_allowed,
            native: false,
            revision: 0,
            generation: 0,
            intent_generation: 0,
            attempts: 0,
            enable: false,
            native_retry: false,
            waiting_token: false,
            disable: false,
            retry_at: None,
            refresh_at: None,
        };
        machine.record.state = PushState::Unsupported(PushUnsupported::NoNativePush);
        Ok(Self {
            machine: Mutex::new(machine),
            storage,
            changes: watch::channel(0).0,
        })
    }

    pub fn snapshot(&self) -> PushSnapshot {
        self.machine
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot()
    }

    /// Whether the mailbox answered the last unregister (`Ok(None)`): the device may cut the
    /// network without losing a mailbox registration that would wake it again.
    pub fn unregister_acknowledged(&self) -> bool {
        let machine = self.machine.lock().unwrap_or_else(PoisonError::into_inner);
        machine.record.state == PushState::Off
            && machine.record.last_registered.is_none()
            && !machine.record.unregister_pending
    }

    /// Whether no unregister is owed, whatever the push state: no live registration is named
    /// and none is pending. A timed-out unregister leaves this false so its caller retries it.
    pub fn unregister_settled(&self) -> bool {
        let machine = self.machine.lock().unwrap_or_else(PoisonError::into_inner);
        machine.record.last_registered.is_none() && !machine.record.unregister_pending
    }

    fn change(&self, update: impl FnOnce(&mut Machine), notify: bool) -> io::Result<PushSnapshot> {
        let mut current = self.machine.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = current.clone();
        update(&mut next);
        next.revision += 1;
        crate::run_store_work(|| self.storage.save(&next.record.encode()?))?;
        *current = next;
        if notify {
            self.changes.send_replace(current.revision);
        }
        Ok(current.snapshot())
    }

    /// One process start, including re-sealing to the build's current pinned key.
    pub fn start(&self, privacy: bool, native_available: bool) -> io::Result<PushSnapshot> {
        self.change(
            |m| {
                m.intent_generation += 1;
                let was_enabled = m.enabled();
                m.privacy = privacy;
                m.native = native_available;
                if !m.enabled()
                    && (was_enabled
                        || m.record.last_registered.is_some()
                        || m.record.platform_tokens.is_some())
                {
                    m.record.unregister_pending = true;
                }
                m.record.state = PushState::Off;
                m.waiting_token = false;
                m.rearm(m.enabled());
            },
            true,
        )
    }

    pub fn set_choice(&self, enabled: bool) -> io::Result<PushSnapshot> {
        self.change(
            |m| {
                m.intent_generation += 1;
                m.record.push_choice = Some(enabled);
                if m.record.state != PushState::Unsupported(PushUnsupported::MailboxNoPush) {
                    m.record.state = PushState::Off;
                }
                m.record.unregister_pending = !enabled || !m.notifications_allowed;
                m.rearm(enabled);
            },
            true,
        )
    }

    /// Reconciles remote delivery with notification enable/DND without changing
    /// the durable push choice or its privacy default. Uses the normal off/on path.
    pub fn set_notifications_allowed(&self, allowed: bool) -> io::Result<PushSnapshot> {
        self.change(
            |m| {
                let before = m.enabled();
                m.notifications_allowed = allowed;
                if before == m.enabled() {
                    return;
                }
                m.intent_generation += 1;
                if m.record.state != PushState::Unsupported(PushUnsupported::MailboxNoPush) {
                    m.record.state = PushState::Off;
                }
                m.record.unregister_pending = !m.enabled();
                m.rearm(m.enabled());
            },
            true,
        )
    }

    /// Network-up, home-mailbox change or a privacy-mode change; never a ticker.
    pub fn network_changed(&self, privacy: bool) -> io::Result<PushSnapshot> {
        self.change(
            |m| {
                let before = m.enabled();
                m.privacy = privacy;
                if before != m.enabled() {
                    m.intent_generation += 1;
                }
                if before && !m.enabled() {
                    m.record.unregister_pending = true;
                }
                m.rearm(!before && m.enabled());
            },
            true,
        )
    }

    pub fn token_updated(&self, tokens: PushRegistrationPlain) -> io::Result<PushSnapshot> {
        tokens.validate_shape().map_err(io::Error::other)?;
        self.change(
            |m| {
                m.record.platform_tokens = Some(tokens);
                m.waiting_token = false;
                m.native_retry = false;
                m.rearm(false);
            },
            true,
        )
    }

    fn next_action(
        &self,
        changes: &mut watch::Receiver<u64>,
        now: Instant,
    ) -> io::Result<Option<(u64, Action)>> {
        let mut m = self.machine.lock().unwrap_or_else(PoisonError::into_inner);
        // Observe the wake under the same lock as the state it describes.
        changes.borrow_and_update();
        if !m.mobile || !m.native {
            return Ok(None);
        }
        let action = if m.enable {
            m.enable = false;
            Action::Enable
        } else if m.disable {
            m.disable = false;
            Action::Disable
        } else if m.native_retry
            && m.record.state == PushState::Pending
            && m.retry_at.is_some_and(|at| at <= now)
        {
            m.retry_at = None;
            Action::Enable
        } else {
            if matches!(
                m.record.state,
                PushState::Off | PushState::Unsupported(_) | PushState::Failed(_)
            ) || m.retry_at.or(m.refresh_at).is_some_and(|at| at > now)
                || (!m.record.unregister_pending
                    && (m.waiting_token || m.record.platform_tokens.is_none()))
            {
                return Ok(None);
            }
            let mut next = m.clone();
            next.attempts += 1;
            next.revision += 1;
            next.record.state = PushState::Pending;
            next.retry_at = None;
            next.refresh_at = None;
            next.record.decision_version = next
                .record
                .decision_version
                .checked_add(1)
                .ok_or_else(|| io::Error::other("push decision version exhausted"))?;
            crate::run_store_work(|| self.storage.save(&next.record.encode()?))?;
            *m = next;
            Action::Register(
                if m.record.unregister_pending {
                    None
                } else {
                    m.record.platform_tokens.clone()
                },
                m.record.decision_version,
            )
        };
        let generation = if matches!(action, Action::Enable | Action::Disable) {
            m.intent_generation
        } else {
            m.generation
        };
        Ok(Some((generation, action)))
    }

    fn native_completed(
        &self,
        generation: u64,
        enabling: bool,
        result: Result<(), PushAttemptError>,
        now: Instant,
    ) -> io::Result<()> {
        self.change(
            |m| {
                if m.intent_generation != generation {
                    return;
                }
                if enabling {
                    m.native_retry = false;
                    match result {
                        Ok(()) => {}
                        Err(_)
                            if m.record.state
                                == PushState::Unsupported(PushUnsupported::MailboxNoPush) => {}
                        Err(PushAttemptError::Unsupported(reason)) => {
                            m.record.state = PushState::Unsupported(reason);
                        }
                        // A token that already arrived registers now; nothing to ask again.
                        Err(PushAttemptError::Retry)
                            if m.record.state != PushState::Pending || !m.waiting_token => {}
                        // A late answer is not a missing capability: the token may still come.
                        Err(PushAttemptError::Retry) => {
                            m.native_retry = true;
                            m.attempts = m.attempts.saturating_add(1);
                            if m.attempts >= PUSH_MAX_ATTEMPTS {
                                m.record.state = PushState::Failed(m.attempts);
                            } else {
                                m.retry_at = Some(now + push_retry_delay(m.attempts));
                            }
                        }
                    }
                } else if result.is_ok() {
                    m.record.platform_tokens = None;
                } else if let Err(PushAttemptError::Unsupported(reason)) = result {
                    tracing::debug!(
                        reason = reason.reason(),
                        "native push disable was unavailable; tokens retained for next start"
                    );
                }
            },
            false,
        )
        .map(|_| ())
    }

    fn completed(
        &self,
        generation: u64,
        result: Result<Option<LastPushRegistration>, PushAttemptError>,
        now: Instant,
    ) -> io::Result<()> {
        self.change(
            |m| {
                if m.generation != generation {
                    return;
                }
                match result {
                    Ok(Some(registered)) => {
                        m.record.last_registered = Some(registered);
                        m.record.state = PushState::Registered;
                        m.attempts = 0;
                        let due_ms = registered
                            .at_ms
                            .saturating_add(PUSH_REFRESH.as_millis() as u64);
                        m.refresh_at = Some(
                            now + Duration::from_millis(
                                due_ms.saturating_sub(transport::wall_ms()),
                            ),
                        );
                    }
                    Ok(None) => {
                        m.record.last_registered = None;
                        m.record.unregister_pending = false;
                        m.record.state = PushState::Off;
                        m.disable = true;
                    }
                    Err(PushAttemptError::Unsupported(reason)) => {
                        m.record.state = PushState::Unsupported(reason);
                        m.disable = m.record.unregister_pending;
                    }
                    Err(PushAttemptError::Retry) if m.attempts >= PUSH_MAX_ATTEMPTS => {
                        m.record.state = PushState::Failed(m.attempts);
                        m.disable = m.record.unregister_pending;
                    }
                    Err(PushAttemptError::Retry) => {
                        m.retry_at = Some(now + push_retry_delay(m.attempts))
                    }
                }
            },
            false,
        )
        .map(|_| ())
    }

    fn deadline(&self) -> Option<Instant> {
        let m = self.machine.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(m.record.state, PushState::Pending | PushState::Registered) {
            m.retry_at.or(m.refresh_at)
        } else {
            None
        }
    }

    /// The owner cancels this future at shutdown. Only a real trigger or deadline wakes it.
    pub async fn run(&self, host: &dyn PushHost) -> io::Result<()> {
        let mut changes = self.changes.subscribe();
        let mut published = None;
        loop {
            let snapshot = self.snapshot();
            if published != Some(snapshot.revision) {
                host.changed(snapshot);
                published = Some(snapshot.revision);
            }
            match self.next_action(&mut changes, Instant::now())? {
                Some((generation, Action::Enable)) => {
                    let result = host.native_enable().await;
                    self.native_completed(generation, true, result, Instant::now())?
                }
                Some((generation, Action::Disable)) => {
                    let result = host
                        .native_disable()
                        .await
                        .map_err(PushAttemptError::Unsupported);
                    self.native_completed(generation, false, result, Instant::now())?
                }
                Some((generation, Action::Register(tokens, decision_version))) => {
                    tokio::select! {
                        biased;
                        _ = changes.changed() => continue,
                        result = host.register(tokens, decision_version) => self.completed(generation, result, Instant::now())?,
                    }
                }
                None => {
                    let deadline = self.deadline();
                    tokio::select! {
                        _ = changes.changed() => {},
                        _ = async { match deadline { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending::<()>().await } } => {},
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
