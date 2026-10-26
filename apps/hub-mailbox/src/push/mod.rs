//! R5, the content-free wake push, mailbox side; purely additive. A device
//! leaves a registration sealed to the push gateway (`PUSH_REGISTER`); when a
//! packet for it is stored, the mailbox asks the gateway to wake it, at most
//! once per few seconds. The registrations live in their own `push.redb`.
//!
//! Without a gateway (none configured, `--no-push`, or one that does not
//! start) nothing here runs and no file is created: `PUSH_REGISTER` answers
//! `RETRY_LATER` and the mailbox serves exactly as it does without push. A
//! gateway that is down costs wakes only, never mail.

pub(crate) mod gateway;
mod store;
mod waker;

use std::{path::Path, sync::Arc};

use hub_core::{
    codec::encode_canonical_body,
    ids::{DeviceId, MailboxInboxId},
    mailbox::DecodedMailboxIntent,
    push::PushWakeClass,
    wire::MailboxOutcome,
};

use store::{DeviceKey, PushStore, RegisterOutcome};
use waker::{WakeRequest, Waker};

/// The push gateway this build calls unless told otherwise; none until ours
/// is deployed, so a default build runs without push.
pub const DEFAULT_PUSH_GATEWAY_URL: Option<&str> = None;

/// Whether the service wakes devices through a push gateway, and which.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxPushSettings {
    gateway_url: Option<String>,
}

impl Default for MailboxPushSettings {
    /// The build's default gateway, if it has one.
    fn default() -> Self {
        Self::from_flags(None, false)
    }
}

impl MailboxPushSettings {
    /// No push at all.
    #[must_use]
    pub const fn off() -> Self {
        Self { gateway_url: None }
    }

    /// `--push-gateway <URL>` and `--no-push`: off wins, then the URL, then
    /// the build's default.
    #[must_use]
    pub fn from_flags(gateway_url: Option<String>, no_push: bool) -> Self {
        if no_push {
            return Self::off();
        }
        Self {
            gateway_url: gateway_url.or(DEFAULT_PUSH_GATEWAY_URL.map(str::to_owned)),
        }
    }

    #[must_use]
    pub fn gateway_url(&self) -> Option<&str> {
        self.gateway_url.as_deref()
    }
}

/// The running push: its registrations and its waker.
#[derive(Debug)]
pub(crate) struct MailboxPush {
    store: Arc<PushStore>,
    waker: Waker,
}

impl MailboxPush {
    /// Starts push for the mailbox in `data_dir` signing as `signer`, if the
    /// settings name a gateway. Never fails the service's start: a problem is
    /// logged and the service runs without push.
    pub(crate) fn start(
        settings: &MailboxPushSettings,
        data_dir: &Path,
        signer: iroh::SecretKey,
        now_ms: u64,
    ) -> Option<Arc<Self>> {
        let url = settings.gateway_url()?;
        let client = match gateway::GatewayClient::new(url, signer) {
            Ok(client) => client,
            Err(error) => {
                eprintln!("mailbox push is off: {error}");
                return None;
            }
        };
        let store = match PushStore::open(data_dir, now_ms) {
            Ok(store) => Arc::new(store),
            Err(error) => {
                eprintln!("mailbox push is off: its store did not open: {error}");
                return None;
            }
        };
        println!("mailbox_push_gateway={url}");
        Some(Arc::new(Self {
            waker: Waker::spawn(Arc::clone(&store), client),
            store,
        }))
    }

    /// Keeps or removes the registration a validated `PUSH_REGISTER` command
    /// carries.
    pub(crate) fn register(
        &self,
        command: &hub_core::mailbox::MailboxDeviceCommandUnsigned,
        intent: &DecodedMailboxIntent,
        now_ms: u64,
    ) -> MailboxOutcome {
        let DecodedMailboxIntent::PushRegister(intent) = intent else {
            return MailboxOutcome::REJECTED;
        };
        let result = match &intent.registration {
            None => self
                .store
                .remove_device(command.mailbox_inbox_id, command.device_id)
                .map(|_| MailboxOutcome::ACCEPTED),
            Some(registration) => {
                let Ok(sealed) = encode_canonical_body(registration) else {
                    return MailboxOutcome::REJECTED;
                };
                let key = DeviceKey {
                    inbox: command.mailbox_inbox_id,
                    device: command.device_id,
                    generation: command.device_generation,
                };
                self.store
                    .register(key, command.issued_at_ms, sealed, now_ms)
                    .map(|outcome| match outcome {
                        RegisterOutcome::Stored | RegisterOutcome::Stale => {
                            MailboxOutcome::ACCEPTED
                        }
                        RegisterOutcome::Full => MailboxOutcome::RETRY_LATER,
                    })
            }
        };
        result.unwrap_or_else(|error| {
            eprintln!("mailbox push registration failed: {error}");
            MailboxOutcome::RETRY_LATER
        })
    }

    /// Uses the already validated inbox-owner command. Target lookup cannot cross inboxes.
    pub(crate) fn wake_sibling(
        &self,
        command: &hub_core::mailbox::MailboxDeviceCommandUnsigned,
        intent: &DecodedMailboxIntent,
        now_ms: u64,
    ) -> MailboxOutcome {
        let DecodedMailboxIntent::WakeSibling(intent) = intent else {
            return MailboxOutcome::REJECTED;
        };
        if intent.device_id == command.device_id {
            return MailboxOutcome::REJECTED;
        }
        let key = DeviceKey {
            inbox: command.mailbox_inbox_id,
            device: intent.device_id,
            generation: intent.device_generation,
        };
        match self.store.sealed_for([key], now_ms) {
            Ok(devices) if devices.is_empty() => MailboxOutcome::ACCEPTED,
            Ok(devices) => {
                if self.waker.wake(WakeRequest {
                    devices,
                    class: PushWakeClass::MESSAGE,
                    sibling: true,
                }) {
                    MailboxOutcome::ACCEPTED
                } else {
                    MailboxOutcome::RETRY_LATER
                }
            }
            _ => MailboxOutcome::RETRY_LATER,
        }
    }

    /// A packet for `inbox`, sealed to `slots`, was stored: wakes those of
    /// its devices that registered. A stranger's call wakes as a message, so
    /// a stranger never rings a phone.
    pub(crate) fn packet_stored(
        &self,
        inbox: MailboxInboxId,
        slots: impl IntoIterator<Item = (DeviceId, u32)>,
        class: Option<PushWakeClass>,
        stranger: bool,
        now_ms: u64,
    ) {
        let class = match class.unwrap_or(PushWakeClass::MESSAGE) {
            PushWakeClass::NONE => return,
            PushWakeClass::CALL if !stranger => PushWakeClass::CALL,
            _ => PushWakeClass::MESSAGE,
        };
        let keys = slots.into_iter().map(|(device, generation)| DeviceKey {
            inbox,
            device,
            generation,
        });
        let devices = match self.store.sealed_for(keys, now_ms) {
            Ok(devices) if devices.is_empty() => return,
            Ok(devices) => devices,
            Err(error) => {
                eprintln!("mailbox push could not read registrations: {error}");
                return;
            }
        };
        if !self.waker.wake(WakeRequest {
            devices,
            class,
            sibling: false,
        }) {
            eprintln!("mailbox push dropped a wake: its queue is full");
        }
    }

    /// Ends the waker; the store closes with the last handle.
    pub(crate) async fn stop(&self) {
        self.waker.stop().await;
    }
}
