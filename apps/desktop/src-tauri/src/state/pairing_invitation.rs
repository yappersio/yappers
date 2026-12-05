//! #79: the existing device's shown `hubjoin:` code in the desktop snapshot.

use std::fmt;

use hub_app::{PairingInvitationEnd, PairingInvitationHandle};
use hub_core::ids::PairingSessionId;
use hub_core::sync::LockExt;
use serde::Serialize;
use zeroize::Zeroizing;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairingInvitationState {
    Shown,
    Connecting,
    Approved,
    Failed,
}

impl PairingInvitationState {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Shown => "shown",
            Self::Connecting => "connecting",
            Self::Approved => "approved",
            Self::Failed => "failed",
        }
    }
}

pub(crate) struct ShownPairingInvitation {
    pub(super) session_id: hub_core::ids::PairingSessionId,
    pub(super) expires_at_ms: u64,
    pub(super) pairing_code: Option<Zeroizing<String>>,
    pub(super) state: PairingInvitationState,
    pub(super) error_code: Option<&'static str>,
    pub(super) handle: PairingInvitationHandle,
    /// UX-2: the short code standing for `pairing_code`, retired once the code is claimed or
    /// ends (single use).
    pub(super) short_code: Option<hub_app::PublishedPairingShortCode>,
}

impl ShownPairingInvitation {
    /// Retires the short code, once: the code is used or over.
    fn retire_short_code(&mut self) {
        if let Some(short) = self.short_code.take() {
            short.retire_in_background();
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInvitationSnapshot {
    pub session_id: String,
    pub state: &'static str,
    pub pairing_code: Option<String>,
    /// UX-2: the ten-character `XXXXX-XXXXX` standing for `pairing_code`, while it is shown
    /// and a registry took it; null otherwise.
    pub short_code: Option<String>,
    pub expires_at_ms: u64,
    pub error_code: Option<&'static str>,
}

impl fmt::Debug for PairingInvitationSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingInvitationSnapshot")
            .field("session_id", &"[REDACTED]")
            .field("state", &self.state)
            .field("pairing_code", &"[REDACTED]")
            .field("short_code", &"[REDACTED]")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("error_code", &self.error_code)
            .finish()
    }
}

/// A progress step of a shown code's approval, with the revision the snapshot changed at.
pub(crate) enum PairingInvitationUpdate {
    /// X0 claimed the code; the QR left the snapshot.
    Claimed(u64),
    /// The approval finished, whatever the outcome.
    Finished(u64),
}

impl PairingInvitationUpdate {
    pub(crate) const fn revision(&self) -> u64 {
        match self {
            Self::Claimed(revision) | Self::Finished(revision) => *revision,
        }
    }
}

impl DesktopState {
    pub(super) fn pairing_invitation_snapshot(&self) -> Option<PairingInvitationSnapshot> {
        self.pairing_invitation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|shown| PairingInvitationSnapshot {
                session_id: encode_id(shown.session_id.as_bytes()),
                state: shown.state.as_str(),
                pairing_code: shown
                    .pairing_code
                    .as_ref()
                    .map(|code| code.as_str().to_owned()),
                short_code: shown
                    .pairing_code
                    .as_ref()
                    .and(shown.short_code.as_ref())
                    .map(hub_app::PublishedPairingShortCode::display),
                expires_at_ms: shown.expires_at_ms,
                error_code: shown.error_code,
            })
    }

    /// Opens the code and stores its shown state; the caller spawns the X0 wait.
    #[cfg(any(test, feature = "swarm-hooks"))]
    pub async fn begin_pairing_invitation(
        &self,
    ) -> Result<
        (
            AppSnapshot,
            PairingInvitationHandle,
            hub_core::ids::PairingSessionId,
        ),
        DesktopStateError,
    > {
        let (snapshot, handle, session_id, _root_opened) =
            self.begin_pairing_invitation_with_password(None).await?;
        Ok((snapshot, handle, session_id))
    }

    /// Shows a pairing code, opening a password-sealed root for the approval
    /// that follows the claim. The caller closes it with `close_root_action`.
    pub async fn begin_pairing_invitation_with_password(
        &self,
        root_password: Option<String>,
    ) -> Result<
        (
            AppSnapshot,
            PairingInvitationHandle,
            hub_core::ids::PairingSessionId,
            bool,
        ),
        DesktopStateError,
    > {
        let root_opened = self.open_root_for_action(root_password).await?;
        let mut root_guard = RootActionGuard {
            state: self,
            armed: root_opened,
        };
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(self.pairing_context_unavailable("invitation_shutdown"));
        }
        let mut context = self
            .capture_network_operation_context(DesktopStateError::PairingUnavailable)
            .await
            .map_err(|error| match error {
                DesktopStateError::StateUnavailable => error,
                _ => self.pairing_context_unavailable("invitation_capture"),
            })?;
        self.open_network_content().await;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            let current = NetworkOperationContext {
                network_generation: self.network_generation_value.load(Ordering::Acquire),
                ..context
            };
            if self.network_operation_is_current(current) && self.require_app_unlocked().is_ok() {
                context = current;
            }
            if !self.network_operation_is_current(context) || self.require_app_unlocked().is_err() {
                return Err(self.pairing_context_unavailable("invitation_before_transport"));
            }
            let result = network.open_pairing_invitation(Arc::clone(&self.app)).await;
            let failure = pairing_network_failure(result.as_ref().err());
            let registry = result
                .as_ref()
                .ok()
                .and_then(|_| network.pairing_short_code_registry());
            (
                result.map(|invitation| (invitation, registry)),
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        let (invitation, registry) = match result {
            Ok(opened) => opened,
            Err(error) => {
                self.set_runtime_network_status_for_generation(
                    context.network_generation,
                    configured,
                    running,
                    failure,
                );
                return Err(map_invitation_error(error));
            }
        };
        // UX-2: the short code is published outside the network lock and before the operation
        // lock, bounded so a slow relay only leaves the long code shown alone.
        let short_code = match registry {
            Some(registry) => {
                match tokio::time::timeout(
                    hub_app::PAIRING_SHORT_CODE_PUBLISH_WAIT,
                    hub_app::publish_pairing_short_code(
                        registry,
                        invitation.code(),
                        invitation.expires_at_ms,
                    ),
                )
                .await
                {
                    Ok(Ok(published)) => Some(published),
                    Ok(Err(error)) => {
                        tracing::info!(%error, "pairing code: no short code; the long code stands");
                        None
                    }
                    Err(_) => {
                        tracing::info!(
                            "pairing code: the short code timed out; the long code stands"
                        );
                        None
                    }
                }
            }
            None => None,
        };
        let _operation = self.operations.write().await;
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let session_id = invitation.session_id;
        let expires_at_ms = invitation.expires_at_ms;
        let handle = invitation.handle.clone();
        let code = Zeroizing::new(invitation.code().to_owned());
        self.cancel_pairing_invitation_task();
        *self
            .pairing_invitation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ShownPairingInvitation {
            session_id,
            expires_at_ms,
            pairing_code: Some(code),
            state: PairingInvitationState::Shown,
            error_code: None,
            handle: handle.clone(),
            short_code,
        });
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let snapshot = self.snapshot_for(StartupAccount::Ready(context.identity), revision)?;
        root_guard.armed = false;
        Ok((snapshot, handle, session_id, root_opened))
    }

    /// The X0 was accepted: the code is no longer shown.
    pub(crate) fn note_pairing_invitation_claimed(
        &self,
        session_id: PairingSessionId,
    ) -> Option<u64> {
        let mut shown = self.pairing_invitation.lock().ok()?;
        let current = shown.as_mut()?;
        if current.session_id != session_id {
            return None;
        }
        current.pairing_code = None;
        current.retire_short_code();
        current.state = PairingInvitationState::Connecting;
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    pub(crate) fn finish_pairing_invitation(
        &self,
        session_id: PairingSessionId,
        result: Result<(), &'static str>,
    ) -> Option<u64> {
        let mut shown = self.pairing_invitation.lock().ok()?;
        let current = shown.as_mut()?;
        if current.session_id != session_id {
            return None;
        }
        current.pairing_code = None;
        current.retire_short_code();
        match result {
            Ok(()) => {
                current.state = PairingInvitationState::Approved;
                current.error_code = None;
            }
            Err(code) => {
                current.state = PairingInvitationState::Failed;
                current.error_code = Some(code);
            }
        }
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// `cancel_pairing_code`: ends the code and any approval in flight under it.
    pub fn cancel_pairing_invitation(
        &self,
        session_id: PairingSessionId,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let mut shown = self
            .pairing_invitation
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let Some(current) = shown.as_ref() else {
            return Err(DesktopStateError::PairingNotActive);
        };
        if current.session_id != session_id {
            return Err(DesktopStateError::PairingNotActive);
        }
        current.handle.cancel();
        if let Some(mut ended) = shown.take() {
            ended.retire_short_code();
        }
        drop(shown);
        let account = *self.account.lock_unpoisoned();
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(account, revision)
    }

    /// App lock and shutdown end a shown code and any approval using it.
    pub(super) fn cancel_open_pairing_invitation(&self) {
        if let Ok(mut shown) = self.pairing_invitation.lock()
            && let Some(mut shown) = shown.take()
        {
            shown.handle.cancel();
            shown.retire_short_code();
        }
    }

    pub(crate) fn cancel_pairing_invitation_task(&self) {
        if let Ok(mut task) = self.pairing_invitation_task.lock()
            && let Some(task) = task.take()
        {
            // Dropping the stop signal ends the task's wait.
            drop(task);
        }
    }

    pub(crate) fn set_pairing_invitation_task(&self, task: tokio::sync::oneshot::Sender<()>) {
        if let Ok(mut slot) = self.pairing_invitation_task.lock()
            && let Some(previous) = slot.replace(task)
        {
            // Dropping the stop signal ends the previous task's wait.
            drop(previous);
        }
    }

    /// Waits for the claim, then runs the unchanged approval. Used by the swarm's
    /// `show_pairing_code` command and the desktop command, which passes a revision emitter.
    pub(crate) async fn drive_pairing_invitation<F>(
        &self,
        handle: PairingInvitationHandle,
        session_id: hub_core::ids::PairingSessionId,
        mut on_update: F,
    ) -> Result<ApprovedPairingResponse, DesktopStateError>
    where
        F: FnMut(PairingInvitationUpdate),
    {
        let claimed = match handle.claimed().await {
            Ok(claimed) => claimed,
            Err(end) => {
                if let Some(revision) = self
                    .finish_pairing_invitation(session_id, Err(Self::invitation_ended_error(end)))
                {
                    on_update(PairingInvitationUpdate::Finished(revision));
                }
                return Err(DesktopStateError::PairingApproval);
            }
        };
        if let Some(revision) = self.note_pairing_invitation_claimed(session_id) {
            on_update(PairingInvitationUpdate::Claimed(revision));
        }
        let result = self
            .approve_pairing_payload(claimed.qr(), hub_app::PairingOrigin::OwnInvitation(handle))
            .await;
        let failure = result.as_ref().err().map(invitation_failure_code);
        if let Some(revision) =
            self.finish_pairing_invitation(session_id, failure.map_or(Ok(()), Err))
        {
            on_update(PairingInvitationUpdate::Finished(revision));
        }
        result
    }
}

fn map_invitation_error(error: DesktopPairingNetworkError) -> DesktopStateError {
    match error {
        DesktopPairingNetworkError::Unconfigured => DesktopStateError::PairingUnavailable,
        DesktopPairingNetworkError::Invitation(
            hub_app::PairingInvitationError::NetworkNotReady,
        ) => DesktopStateError::PairingNetworkNotReady,
        DesktopPairingNetworkError::Invitation(_) => DesktopStateError::PairingStart,
        _ => DesktopStateError::PairingApproval,
    }
}

pub(crate) fn invitation_failure_code(error: &DesktopStateError) -> &'static str {
    match error {
        DesktopStateError::PairingNetworkNotReady => "pairing_network_not_ready",
        DesktopStateError::PairingCodeUsed => "pairing_code_used",
        DesktopStateError::PairingJoinerKeystore => "pairing_joiner_keystore_unavailable",
        DesktopStateError::PairingDeviceLimit => "pairing_device_limit",
        DesktopStateError::PairingCodeExpired => "pairing_code_expired",
        DesktopStateError::PairingDeviceUnreachable => "pairing_device_unreachable",
        DesktopStateError::PairingClockSkew => "pairing_clock_skew",
        DesktopStateError::PairingWordsMismatch => "pairing_words_mismatch",
        DesktopStateError::PairingWordsRejected => "pairing_words_rejected",
        DesktopStateError::PairingWordsTimedOut => "pairing_words_timed_out",
        DesktopStateError::PairingStart => "pairing_start_failed",
        DesktopStateError::PairingUnavailable => "pairing_unavailable",
        _ => "pairing_approval_failed",
    }
}

/// Closes the root one invitation opened if starting it fails; the caller
/// owns it after a successful start.
struct RootActionGuard<'a> {
    state: &'a super::DesktopState,
    armed: bool,
}

impl Drop for RootActionGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.state.close_root_action();
        }
    }
}

impl super::DesktopState {
    pub(crate) fn invitation_ended_error(end: PairingInvitationEnd) -> &'static str {
        match end {
            PairingInvitationEnd::Cancelled => "pairing_invitation_ended",
            PairingInvitationEnd::Expired => "pairing_invitation_expired",
            PairingInvitationEnd::Rejected | PairingInvitationEnd::Replaced => {
                "pairing_invitation_ended"
            }
            PairingInvitationEnd::ClockSkew => "pairing_clock_skew",
        }
    }
}
