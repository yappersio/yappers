//! The messages this device's user sent that are not committed yet (FE-02):
//! the composer keeps each send's intent here before it clears, so a quit or a
//! crash loses nothing. Each intent is the app's own description of the send
//! (its target, text, mentions and the message it answers), opaque here,
//! sealed to this device's own key the way the outbox seals a DM's plaintext
//! source (`hub_crypto::seal_outbox_payload`, bound to the account and to the
//! request id), and kept by `hub_store` under this account, device and device
//! generation. The send that commits the message names its request id and
//! drops the row in the same write (`scoped_send_text`, `send_direct_message`).

use hub_core::ids::DeliveryId;
use hub_crypto::{OsEntropy, SealedOutboxPayload, open_outbox_payload, seal_outbox_payload};
use hub_store::{PendingSendError, PendingSendOwner, PendingSendState, SendRequestId};
use serde::Serialize;

use super::{DesktopState, DesktopStateError, StartupAccount, now_ms};

/// The most bytes one send intent may take: a Space message's longest text,
/// its mentions and its quoted answer, with room for the encoding.
pub const PENDING_SEND_INTENT_MAX_BYTES: usize = 64 * 1024;

/// One unsent message as the app gets it back.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSendSnapshot {
    request_id: String,
    intent: String,
    /// `queued` or `failed`.
    state: &'static str,
    error_code: Option<String>,
    created_at_ms: u64,
}

/// A send request id as the app writes it: 16 bytes, lowercase hex.
pub(super) fn parse_send_request_id(value: &str) -> Result<SendRequestId, DesktopStateError> {
    if value.len() != 32 {
        return Err(DesktopStateError::InvalidSendRequest);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::InvalidSendRequest)?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::InvalidSendRequest)?;
    if bytes == [0; 16] {
        return Err(DesktopStateError::InvalidSendRequest);
    }
    Ok(SendRequestId::from_bytes(bytes))
}

pub(super) fn map_pending_send_error(error: PendingSendError) -> DesktopStateError {
    match error {
        PendingSendError::QuotaExceeded => DesktopStateError::PendingSendsFull,
        PendingSendError::Invalid(_) => DesktopStateError::InvalidSendRequest,
        PendingSendError::AlreadySent(_)
        | PendingSendError::Store(_)
        | PendingSendError::Corrupt(_) => DesktopStateError::PendingSendStorage,
    }
}

/// The seal's selector: the request id, so a sealed intent opens only under
/// the request it was kept for.
const fn seal_selector(request_id: SendRequestId) -> DeliveryId {
    DeliveryId::from_bytes(*request_id.as_bytes())
}

impl DesktopState {
    /// The owner of this device's unsent messages: the ready account on this
    /// device generation.
    pub(super) fn pending_send_owner(&self) -> Result<PendingSendOwner, DesktopStateError> {
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        Ok(PendingSendOwner {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        })
    }

    /// Keeps `intent` for the send request `request_id` after this device's
    /// other unsent messages, sealed to the device's own key; the composer
    /// clears only once this answers. A request kept or sent already changes
    /// nothing.
    pub async fn pending_sends_put(
        &self,
        request_id: String,
        intent: String,
    ) -> Result<(), DesktopStateError> {
        let request_id = parse_send_request_id(&request_id)?;
        if intent.is_empty() || intent.len() > PENDING_SEND_INTENT_MAX_BYTES {
            return Err(DesktopStateError::InvalidSendRequest);
        }
        let created_at_ms = now_ms();
        let device = self
            .bind_device_for_write(DesktopStateError::PendingSendStorage, || {
                DesktopStateError::PendingSendStorage
            })
            .await?;
        let owner = self.pending_send_owner();
        let sealed = owner.and_then(|owner| {
            seal_outbox_payload(
                device.signing_device(),
                owner.account_id,
                seal_selector(request_id),
                intent.as_bytes(),
                &mut OsEntropy,
            )
            .and_then(|sealed| sealed.encode())
            .map(|sealed| (owner, sealed))
            .map_err(|_| DesktopStateError::PendingSendStorage)
        });
        let (owner, sealed) = sealed?;
        hub_app::run_store_work(|| {
            self.app
                .store()
                .put_pending_send(owner, request_id, created_at_ms, &sealed)
        })
        .map_err(map_pending_send_error)?;
        Ok(())
    }

    /// This device's unsent messages for the ready account, in the order they
    /// were written, each with its intent opened and whether its last try
    /// failed. An unreadable seal returns its ID without plaintext. The app asks
    /// at every start and account switch, which first drops the rows and
    /// receipts this account keeps under another device or device generation
    /// (`hub_store::Store::drop_pending_sends_of_other_devices`).
    pub async fn pending_sends_list(&self) -> Result<Vec<PendingSendSnapshot>, DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::PendingSendStorage)
            .await?;
        let rows = {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::PendingSendStorage);
            }
            self.pending_send_owner().and_then(|owner| {
                hub_app::run_store_work(|| {
                    // What an older generation of this device, or another
                    // device, sealed for this account can never be opened here.
                    let store = self.app.store();
                    store.drop_pending_sends_of_other_devices(owner)?;
                    store.pending_sends(owner)
                })
                .map(|rows| (owner, rows))
                .map_err(map_pending_send_error)
            })
        };
        let opened = rows.map(|(owner, rows)| {
            rows.into_iter()
                .map(|row| {
                    let intent = SealedOutboxPayload::decode(&row.sealed)
                        .ok()
                        .and_then(|payload| {
                            open_outbox_payload(
                                device.signing_device(),
                                owner.account_id,
                                seal_selector(row.request_id),
                                &payload,
                            )
                            .ok()
                        })
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                        .unwrap_or_default();
                    let (state, error_code) = if intent.is_empty() {
                        ("failed", Some("send_unreadable".to_owned()))
                    } else {
                        match row.state {
                            PendingSendState::Queued => ("queued", None),
                            PendingSendState::Failed => ("failed", row.error_code),
                        }
                    };
                    PendingSendSnapshot {
                        request_id: data_encoding::HEXLOWER.encode(row.request_id.as_bytes()),
                        intent,
                        state,
                        error_code,
                        created_at_ms: row.created_at_ms,
                    }
                })
                .collect()
        });
        device.lock();
        opened
    }

    /// Records whether this device's unsent `request_id` waits (`failed`
    /// false) or failed, and why: whether it is kept.
    pub async fn pending_sends_mark(
        &self,
        request_id: String,
        failed: bool,
        error_code: Option<String>,
    ) -> Result<bool, DesktopStateError> {
        let request_id = parse_send_request_id(&request_id)?;
        let (state, error_code) = if failed {
            // An unknown or malformed code is kept as none rather than refused.
            let code = error_code.filter(|code| {
                !code.is_empty()
                    && code.len() <= hub_store::MAX_PENDING_SEND_ERROR_CODE_BYTES
                    && code.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                    })
            });
            (PendingSendState::Failed, code)
        } else {
            (PendingSendState::Queued, None)
        };
        let _operation = self.operations.write().await;
        let owner = self.pending_send_owner()?;
        hub_app::run_store_work(|| {
            self.app
                .store()
                .mark_pending_send(owner, request_id, state, error_code.as_deref())
        })
        .map_err(map_pending_send_error)
    }

    /// Drops this device's unsent `request_id`, which the user discarded:
    /// whether it was kept.
    pub async fn pending_sends_discard(
        &self,
        request_id: String,
    ) -> Result<bool, DesktopStateError> {
        let request_id = parse_send_request_id(&request_id)?;
        let _operation = self.operations.write().await;
        let owner = self.pending_send_owner()?;
        hub_app::run_store_work(|| self.app.store().discard_pending_send(owner, request_id))
            .map_err(map_pending_send_error)
    }
}

#[cfg(test)]
mod tests;
