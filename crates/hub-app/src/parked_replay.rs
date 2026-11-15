//! P-FORWARD-COMPAT D9: the DMs an older build parked because it did not
//! know their content (`crate::friend_packet_ingress`,
//! `hub_store::ParkedUnknown`) run through this build's handlers once, as
//! the account network starts. A DM this build archives is archived as
//! received, and an edit or delete applied; one it still does not know stays parked, raised to this
//! build's [`hub_core::FORMAT_LEVEL`]; any other is a live signal long past,
//! or content no build accepts any more, and goes.

use hub_core::{codec::decode_canonical_body, packet::PacketEnvelope};
use hub_crypto::{DeviceKeyBundle, OsEntropy, open_kept_packet};
use hub_store::{MessageArchiveStoreError, ParkedUnknown, StoreError};

use crate::{
    HubApp, StateInvalidationScope, supported_friend_content::SupportedFriendPacketContent,
};

/// Runs every DM parked below this build's format level once, then marks the
/// parked table settled at it; at a start with nothing below it, reads one
/// row. A store failure leaves the rest for the next start.
pub(crate) fn replay_parked_unknown(app: &HubApp, device: &DeviceKeyBundle) {
    let level = hub_core::FORMAT_LEVEL;
    let rows = match app.store().parked_unknown_below(level) {
        Ok(Some(rows)) => rows,
        Ok(None) => return,
        Err(error) => {
            tracing::debug!(?error, "parked replay: the parked rows were not read");
            return;
        }
    };
    for row in &rows {
        if let Err(error) = replay(app, device, row) {
            tracing::debug!(?error, "parked replay: a parked DM was not run again");
            return;
        }
    }
    if let Err(error) = app.store().settle_parked_unknown(level) {
        tracing::debug!(?error, "parked replay: the parked rows were not settled");
    }
}

/// Runs `row` through this build's handler (see the module doc).
#[derive(Debug, thiserror::Error)]
enum ReplayError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("parked message needs fresh prepared state; original retained")]
    Retry(#[source] MessageArchiveStoreError),
}
fn replay(app: &HubApp, device: &DeviceKeyBundle, row: &ParkedUnknown) -> Result<(), ReplayError> {
    // Mailbox replay keeps portable proof and uses its own exact-row CAS path.
    // The legacy friend-content classifier must never retire an own-history carrier.
    if row.key.category == hub_store::ParkedUnknownCategory::MailboxContent {
        return Ok(());
    }
    // An envelope this build cannot read stays parked for one that can.
    let Ok(envelope) = decode_canonical_body::<PacketEnvelope>(&row.bytes) else {
        return Ok(());
    };
    let content = SupportedFriendPacketContent::validate(
        envelope.content_type.as_str(),
        envelope.schema_version,
        envelope.payload_class,
    );
    match content {
        Ok(SupportedFriendPacketContent::Unknown) => Ok(()),
        Ok(
            known @ (SupportedFriendPacketContent::DirectMessage
            | SupportedFriendPacketContent::DirectMessageAttachments
            | SupportedFriendPacketContent::DirectMessageEdit
            | SupportedFriendPacketContent::DirectMessageDelete
            | SupportedFriendPacketContent::DirectMessageReaction
            | SupportedFriendPacketContent::DirectMessagePin),
        ) => {
            // A packet this device's key no longer opens, or a message the
            // archive refuses, never runs: it goes.
            let Ok(plaintext) = open_kept_packet(device, &envelope) else {
                return app
                    .store()
                    .remove_parked_unknown(&row.key)
                    .map_err(ReplayError::Store);
            };
            match app.store().archive_parked_message(
                &row.key,
                device,
                &envelope,
                &plaintext,
                row.key.parked_at_ms,
                &mut OsEntropy,
            ) {
                Ok(()) => {}
                Err(
                    error @ (MessageArchiveStoreError::PreparedStateChanged
                    | MessageArchiveStoreError::Entropy(_)
                    | MessageArchiveStoreError::LocalMessage(
                        hub_crypto::LocalMessageError::EntropyUnavailable,
                    )),
                ) => return Err(ReplayError::Retry(error)),
                Err(MessageArchiveStoreError::Store(error)) => {
                    return Err(ReplayError::Store(error));
                }
                Err(_) => {
                    return app
                        .store()
                        .remove_parked_unknown(&row.key)
                        .map_err(ReplayError::Store);
                }
            }
            if known == SupportedFriendPacketContent::DirectMessageDelete {
                app.request_dm_pin_cleanup();
            }
            let _ = app.publish_state_invalidation(
                envelope.to_account,
                [StateInvalidationScope::Conversation {
                    peer_account_id: envelope.from_account,
                }],
            );
            Ok(())
        }
        Ok(_) | Err(_) => app
            .store()
            .remove_parked_unknown(&row.key)
            .map_err(ReplayError::Store),
    }
}
