//! Files of direct messages that wait for a holder. They wait in the one book of waiting
//! downloads, beside the Space files, and are fetched again by its one runtime
//! (`crate::scoped_room`'s attachment retries: its bounds, backoff, maximum age and
//! foreground-first rule, unchanged). This module is what is particular to a direct message:
//!
//! - **What waits** ([`waits_for_holder`]). A fetch no device could serve for a reason that can
//!   pass: every device was out of reach, one refused or was busy, or a transfer broke or
//!   stalled. The blob protocol does not say why a holder refused, and a holder whose own view is
//!   being rebuilt refuses like one without the file, so a refusal waits too, on the slower
//!   schedule. The sender being no contact, a deleted message, a used-up budget, a peer that
//!   needs an update and every local fault end the wait, as they end a first fetch.
//! - **Every rule again.** Each retry is the ordinary fetch, which resolves the archived message
//!   and checks the sender, the size limit and the automatic budget afresh, before a device is
//!   dialed and before the copy is kept. The rules the host keeps -- which photos the reader lets
//!   download by themselves, and whether the chat is locked -- are asked of it before each
//!   automatic retry ([`DmAutomaticDownload`]); until the host installed them no automatic retry
//!   runs. A sticker is fetched whatever the photo choice says, as its first fetch is.
//! - **Early wake.** A device of the friend answering this one directly after a silence, or coming
//!   online in a shared Space, makes the friend's files due at once; an own device coming back
//!   makes every one due, as it may hold any, and so does this device's own network changing.
//!   Each wake reads the book only, at most its bound, and only when something waits.
//! - **An unfriended or blocked sender** ends the waits at once: the change being announced makes
//!   them due, and their next check, which dials nobody, refuses them ([`contacts_changed`]).

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::ids::{AccountId, ContentId, DeliveryId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection};
use hub_net::{BlobFetchInterruption, BlobStoreError};
use tokio::time::Instant;

use crate::{
    AttachmentFetchIntent, AttachmentFetchPhase, ContentContactError, DirectMessageAttachmentError,
    DirectMessageAttachmentFetchError, HubApp, ScopedAttachmentWait, StateInvalidationScope,
    dm_attachments::{is_sticker_message, resolve_attachment},
    scoped_room::{DmRetryFile, RetryFile, RetryRequest, WaitProgress, begin_waiting, read_again},
};

/// Whether an automatic download of a direct message's file may run now, as the host answers it
/// ([`HubApp::set_dm_automatic_download_rule`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmAutomaticDownload {
    Allowed,
    /// Not at this moment (the phone is off Wi-Fi, the chat is locked): it goes on waiting.
    NotNow,
    /// The reader does not want it: it waits no more.
    Never,
}

/// The host's rule for the photos of the conversation with an account.
type Rule = Arc<dyn Fn(AccountId) -> DmAutomaticDownload + Send + Sync>;

/// The rule the host installed, none until then.
#[derive(Default)]
pub(crate) struct DmAutomaticDownloads(Mutex<Option<Rule>>);

/// Whether `error`, the end of a fetch, is one that can pass (see the module doc).
pub(crate) fn waits_for_holder(error: &DirectMessageAttachmentFetchError) -> bool {
    use DirectMessageAttachmentFetchError as E;
    match error {
        E::ProviderUnknown | E::ProviderUnreachable | E::Endpoint(_) => true,
        E::Stalled(phase) => matches!(
            phase,
            AttachmentFetchPhase::Connect | AttachmentFetchPhase::Transfer
        ),
        E::Transfer(error) => matches!(
            error,
            BlobStoreError::IncompleteDownload
                | BlobStoreError::SpaceBlobFetchIdleTimeout
                | BlobStoreError::SpaceBlobFetchInterrupted(_)
        ),
        // This account's own view is being rebuilt: whether the sender is a contact is not known.
        E::Attachment(error) => matches!(
            **error,
            DirectMessageAttachmentError::LocalAuthority(
                ContentContactError::AccountViewUnavailable
            )
        ),
        _ => false,
    }
}

/// Whether `error`, one [`waits_for_holder`], came after a device had begun to serve the file or
/// asked to try again: the book's short schedule applies.
pub(crate) fn interrupted(error: &DirectMessageAttachmentFetchError) -> bool {
    use DirectMessageAttachmentFetchError as E;
    match error {
        E::Stalled(phase) => *phase == AttachmentFetchPhase::Transfer,
        E::Transfer(BlobStoreError::SpaceBlobFetchInterrupted(how)) => {
            *how != BlobFetchInterruption::Refused
        }
        E::Transfer(_) => waits_for_holder(error),
        _ => false,
    }
}

/// Whether the retry of `file`, waiting automatically, may run now.
pub(crate) fn automatic_retry(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    file: &DmRetryFile,
) -> DmAutomaticDownload {
    if is_sticker_message(
        app,
        device,
        local_account,
        file.peer_account_id,
        file.delivery_id,
    ) {
        return DmAutomaticDownload::Allowed;
    }
    let rule = app
        .dm_automatic_downloads
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    rule.map_or(DmAutomaticDownload::NotNow, |rule| {
        rule(file.peer_account_id)
    })
}

/// What a retry of `content_id` of the message archived under `delivery_id` in the conversation
/// with `peer_account_id` needs; `None` when the message or its file is not here.
pub(crate) fn retry_request(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    intent: &AttachmentFetchIntent,
) -> Option<RetryRequest> {
    let resolved = crate::run_store_work(|| {
        resolve_attachment(
            app,
            device,
            local_account,
            peer_account_id,
            delivery_id,
            content_id,
        )
    })
    .ok()?;
    Some(RetryRequest {
        file: RetryFile::DirectMessage(DmRetryFile {
            peer_account_id,
            delivery_id,
            received: resolved.direction == LocalMessageDirection::Incoming,
        }),
        content_id,
        ciphertext_blob_hash: resolved.attachment.ciphertext_blob_hash,
        intent: intent.clone(),
    })
}

/// The conversation with `peer` is read again.
pub(crate) fn read_conversation_again(app: &HubApp, peer_account_id: AccountId) {
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ = app.publish_state_invalidation(
            identity.account_id(),
            [StateInvalidationScope::Conversation { peer_account_id }],
        );
    }
}

fn wake(app: &HubApp, wakes: impl Fn(&DmRetryFile) -> bool) {
    let book = app.scoped_room_runtime.attachment_retries();
    if book.is_empty() {
        return;
    }
    let woken = book.wake_where(Instant::now(), |request| {
        request.direct_message().is_some_and(&wakes)
    });
    if woken > 0 {
        tracing::info!(woken, "DM file: waiting downloads try now");
    }
}

/// A device of `peer` answered this one directly after a silence: the files waiting in that
/// conversation are fetched now.
pub(crate) fn friend_connected(app: &HubApp, peer: AccountId) {
    wake(app, |file| file.peer_account_id == peer);
}

/// One of this account's other devices is back; it may hold any of the files.
pub(crate) fn own_device_connected(app: &HubApp) {
    wake(app, |_| true);
}

/// This device's own network changed: every holder may be in reach again.
pub(crate) fn own_network_changed(app: &HubApp) {
    wake(app, |_| true);
}

/// The contacts of `local_account` may have changed: a file waiting for a sender who is no contact any more
/// is due now, and its retry's own check ends it before any device is dialed. One read per
/// sender waited for, none when nothing waits.
pub(crate) fn contacts_changed(app: &HubApp, local_account: AccountId) {
    let senders = app.scoped_room_runtime.attachment_retries().senders();
    if senders.is_empty() {
        return;
    }
    let views = app.store().account_views();
    let refused: BTreeSet<AccountId> = senders
        .into_iter()
        .filter(|sender| {
            matches!(
                views.accepted_contact_status(local_account, *sender),
                Ok(Some(false))
            )
        })
        .collect();
    if !refused.is_empty() {
        wake(app, |file| {
            file.received && refused.contains(&file.peer_account_id)
        });
    }
}

/// Another fetch holds `content_id` now: its wait ends, and its card is read again.
pub(crate) fn fetched_elsewhere(app: &Arc<HubApp>, content_id: ContentId) {
    if let Some(request) = app
        .scoped_room_runtime
        .attachment_retries()
        .fetched(content_id)
    {
        read_again(app, &request);
    }
}

fn names(request: &RetryRequest, peer: AccountId, delivery: DeliveryId) -> bool {
    request
        .direct_message()
        .is_some_and(|file| file.peer_account_id == peer && file.delivery_id == delivery)
}

impl HubApp {
    /// How the wait of a direct message's file reads, when it waits.
    pub(crate) fn dm_attachment_wait(&self, content_id: ContentId) -> Option<ScopedAttachmentWait> {
        self.scoped_room_runtime
            .attachment_retries()
            .wait_status(content_id)
    }

    /// This device's network was replaced while it fetched `content_id` under `intent`: the file
    /// waits like one whose transfer broke, and the next network's retries fetch it. Whether it
    /// waits.
    #[allow(clippy::too_many_arguments)]
    pub fn keep_direct_message_attachment_waiting(
        self: &Arc<Self>,
        device: &DeviceKeyBundle,
        local_account: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
        intent: &AttachmentFetchIntent,
    ) -> bool {
        retry_request(
            self,
            device,
            local_account,
            peer_account_id,
            delivery_id,
            content_id,
            intent,
        )
        .is_some_and(|request| {
            begin_waiting(
                self,
                request,
                WaitProgress {
                    interrupted: true,
                    received_bytes: 0,
                },
            )
        })
    }

    /// Stops waiting for a holder of `content_id` of the message delivered as `delivery_id` in
    /// the conversation with `peer_account_id`, and ends its retry in flight; the file reads not
    /// downloaded again. Whether it waited.
    pub fn cancel_direct_message_attachment_wait(
        self: &Arc<Self>,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
    ) -> bool {
        let Some(request) = self
            .scoped_room_runtime
            .attachment_retries()
            .cancel_where(content_id, |request| {
                names(request, peer_account_id, delivery_id)
            })
        else {
            return false;
        };
        read_again(self, &request);
        true
    }

    /// Installs the host's rule for automatic downloads in direct messages, asked before every
    /// automatic retry of a file that is no sticker.
    pub fn set_dm_automatic_download_rule(
        &self,
        rule: impl Fn(AccountId) -> DmAutomaticDownload + Send + Sync + 'static,
    ) {
        *self
            .dm_automatic_downloads
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(rule));
        self.dm_automatic_download_rule_changed();
    }

    /// The host's rule may answer otherwise now: every file waiting automatically asks it again.
    pub fn dm_automatic_download_rule_changed(&self) {
        let book = self.scoped_room_runtime.attachment_retries();
        if book.is_empty() {
            return;
        }
        book.wake_where(Instant::now(), |request| {
            request.direct_message().is_some()
                && request.intent.purpose == crate::AttachmentFetchPurpose::Automatic
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Out of reach, refused, busy, broken and stalled can pass; what the fetch refuses on its
    /// own checks, a peer that needs an update and a fault of this device's own cannot.
    #[test]
    fn only_what_can_pass_makes_a_file_wait() {
        use AttachmentFetchPhase as Phase;
        use DirectMessageAttachmentFetchError as E;
        let ended = |how| E::Transfer(BlobStoreError::SpaceBlobFetchInterrupted(how));
        let refused = |error| E::Attachment(Box::new(error));
        for (error, soon) in [
            (E::ProviderUnknown, false),
            (E::ProviderUnreachable, false),
            (ended(BlobFetchInterruption::Refused), false),
            (ended(BlobFetchInterruption::Busy), true),
            (ended(BlobFetchInterruption::Broken), true),
            (E::Transfer(BlobStoreError::SpaceBlobFetchIdleTimeout), true),
            (E::Transfer(BlobStoreError::IncompleteDownload), true),
            (E::Stalled(Phase::Transfer), true),
            (
                refused(DirectMessageAttachmentError::LocalAuthority(
                    ContentContactError::AccountViewUnavailable,
                )),
                false,
            ),
        ] {
            assert!(waits_for_holder(&error), "{error:?} can pass");
            assert_eq!(interrupted(&error), soon, "{error:?}");
        }
        for error in [
            E::ContentUnavailable,
            E::AutomaticDownloadBudget,
            E::OwnCopyMissing,
            E::ProviderDeviceGone,
            E::ProviderNeedsUpdate,
            E::Intent(crate::AttachmentFetchIntentError::MetadataChanged),
            E::Stalled(Phase::Plan),
            E::Stalled(Phase::Persist),
            E::Transfer(BlobStoreError::Upstream {
                operation: "write",
                detail: "the disk is full".into(),
            }),
            refused(DirectMessageAttachmentError::ContactUnavailable),
            refused(DirectMessageAttachmentError::MessageNotFound),
        ] {
            assert!(!waits_for_holder(&error), "{error:?} ends the download");
            assert!(!interrupted(&error));
        }
    }
}
