//! Own-history composition reuses the live history encoder and seals once before the source commit.

use hub_core::{
    codec::encode_canonical_body,
    dm_history::{DM_SIBLING_COPY_CONTENT_TYPE, DmSiblingCopy},
    manifest::DeviceManifest,
    wire::{ContentType, PacketKind, PacketNonce, PayloadClass, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata,
    encrypt_mailbox_packet_for_devices,
};
use hub_store::{
    DmSiblingCarrierIntent, MessageArchiveHistoryEntry,
    mailbox::{
        MailboxError, MailboxResult,
        send_intent::{AuthoredPacket, ComposedOwnCarrier, OwnHistoryComposer},
    },
};
use std::sync::Mutex;
use zeroize::Zeroizing;

// One bounded tape covers payload-key and every sibling HPKE encapsulation,
// nonce and independent intent seed. It is sampled before taking a DB writer.
const SEAL_ENTROPY_BYTES: usize = 4096;
struct EntropyTape {
    bytes: Zeroizing<Vec<u8>>,
    position: usize,
}
impl EntropySource for EntropyTape {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let end = self
            .position
            .checked_add(destination.len())
            .ok_or(EntropyError::Unavailable)?;
        let bytes = self
            .bytes
            .get(self.position..end)
            .ok_or(EntropyError::Unavailable)?;
        destination.copy_from_slice(bytes);
        self.position = end;
        Ok(())
    }
}
/// One-use own carrier composer. Device/root secrets and plaintext never enter Debug or tracing.
pub struct OwnCarrierComposer<'a> {
    app: &'a crate::HubApp,
    device: &'a DeviceKeyBundle,
    entropy: Mutex<Option<EntropyTape>>,
}
impl<'a> OwnCarrierComposer<'a> {
    /// Samples bounded entropy outside the writer. A composer cannot reseal a
    /// second packet under the first packet's random inputs after a retry.
    pub fn new(
        app: &'a crate::HubApp,
        device: &'a DeviceKeyBundle,
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<Self> {
        let mut bytes = Zeroizing::new(vec![0; SEAL_ENTROPY_BYTES]);
        entropy.fill(&mut bytes)?;
        Ok(Self {
            app,
            device,
            entropy: Mutex::new(Some(EntropyTape { bytes, position: 0 })),
        })
    }
}
impl OwnHistoryComposer for OwnCarrierComposer<'_> {
    fn compose(
        &self,
        manifest: &DeviceManifest,
        intent: &DmSiblingCarrierIntent,
        entry: &MessageArchiveHistoryEntry,
    ) -> MailboxResult<ComposedOwnCarrier> {
        let mut entropy = self
            .entropy
            .lock()
            .map_err(|_| MailboxError::StateChanged)?
            .take()
            .ok_or(MailboxError::StateChanged)?;
        let entry = self
            .app
            .message_history()
            .history_entry(self.device, entry)
            .map_err(|_| MailboxError::InvalidInput("own history entry cannot be encoded"))?;
        if entry.seq != intent.history_seq {
            return Err(MailboxError::ImmutableConflict);
        }
        let payload = encode_canonical_body(&DmSiblingCopy {
            version: WireVersion::new(),
            entry,
            ext: Default::default(),
        })?;
        let targets = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|entry| {
                entry.device_id != self.device.device_id()
                    || entry.device_generation != self.device.generation()
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut nonce = [0; 24];
        let mut seed = [0; 32];
        entropy.fill(&mut nonce)?;
        entropy.fill(&mut seed)?;
        let packet = encrypt_mailbox_packet_for_devices(
            self.device,
            manifest,
            manifest,
            &targets,
            PacketMetadata {
                delivery_id: intent.delivery_id,
                delivery_revision: intent.revision,
                packet_seq: u64::from(intent.revision),
                created_at_ms: intent.created_at_ms,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(DM_SIBLING_COPY_CONTENT_TYPE.to_owned())
                    .map_err(|_| MailboxError::InvalidInput("own history content type"))?,
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            PacketNonce::from_bytes(nonce),
            &payload,
            &mut entropy,
        )?;
        Ok(ComposedOwnCarrier {
            packet,
            intent_seed: seed,
        })
    }
}

/// Authoring adapter for current outbound friend paths. The existing outbox
/// allocator/history reducer and this own carrier share one durable transaction.
pub fn author_and_enqueue<E, F>(
    app: &crate::HubApp,
    input: AuthoredPacket<'_>,
    entropy: &mut E,
    build: F,
) -> MailboxResult<hub_store::OutboxDelivery>
where
    E: EntropySource,
    F: FnMut(
        hub_store::OutboxAllocation,
        &mut E,
    )
        -> Result<(hub_core::packet::PacketEnvelope, Vec<u8>), hub_store::OutboxStoreError>,
{
    if !input.carry_to_siblings {
        return app
            .store()
            .mailbox()
            .author_and_enqueue(input, entropy, build);
    }
    let composer = OwnCarrierComposer::new(app, input.local_device, entropy)?;
    app.store()
        .mailbox()
        .author_and_enqueue_with_own_history(input, &composer, entropy, build)
}

#[cfg(test)]
mod tests;
