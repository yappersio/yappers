//! Recovery publication hashes and seals bounded canonical chunks, then freezes every page and seed durably.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        ids::AllocationId,
        record_stream::{GovernancePageBytes, governance_summary, write_recovery_stream},
        records::RecordHead,
        ticket::DeviceCertificate,
    },
    wire::{Ed25519Signature, X25519PublicKey},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource,
    mailbox::{
        MailboxSigningKey, RECOVERY_CHUNK_BYTES, RecordPageContext, record_digest,
        seal_recovery_page, slot_id,
    },
};
use zeroize::Zeroizing;
#[cfg(test)]
mod tests;
/// Exact immutable inputs from the current own account/control snapshot.
pub struct RecoveryPublication<'a> {
    /// Closed current local identity/authority/control source captured before sealing.
    pub ownership: &'a hub_store::mailbox::restore::PublicationAuthority,
    /// Owning account whose gathered current governance is included.
    pub account: AccountId,
    /// Exact complete mailbox/contact/retirement metadata.
    pub metadata: &'a RecoveryMetadata,
    /// Complete bounded accepted governance pages.
    pub governance: &'a [GovernancePageBytes],
    /// Root-certified current publishing device.
    pub certificate: CanonicalBytes<DeviceCertificate, 262>,
    /// Originally selected service.
    pub store: StoreId,
    /// Certified owner allocation.
    pub allocation: AllocationId,
    /// Existing pinned service key used to validate the included root roster.
    pub service_pin: Ed25519PublicKey,
    /// Fresh immutable candidate identity persisted with its seed/pages.
    pub record_id: [u8; 32],
    /// Publisher revision; retries preserve this value.
    pub revision: u64,
    /// Original current-record CAS predecessor.
    pub expected_current: Option<[u8; 32]>,
    /// Active per-store slot signer already named by the root roster.
    pub slot: &'a MailboxSigningKey,
    /// Seed-public recovery key from that exact certified roster.
    pub recipient: X25519PublicKey,
}
/// Complete frozen recovery pages; secret entropy is never formatted or regenerated on retry.
pub struct PreparedRecoveryPublication {
    ownership: hub_store::mailbox::restore::PublicationAuthority,
    head: RecordHead,
    pages: Vec<Vec<u8>>,
    seed: Zeroizing<[u8; 32]>,
}
impl PreparedRecoveryPublication {
    /// Exact signed candidate commitment.
    #[cfg(test)]
    pub(crate) fn head(&self) -> &RecordHead {
        &self.head
    }
    /// Exact encrypted pages; this does not itself authorize network publication.
    #[cfg(test)]
    pub(crate) fn pages(&self) -> &[Vec<u8>] {
        &self.pages
    }
    /// Commits the candidate seed/head/pages before returning the closed outgoing publication capability.
    pub fn persist(
        &self,
        store: &hub_store::Store,
        account: AccountId,
        service: StoreId,
        job: [u8; 16],
        now_ms: u64,
        predecessor: Option<&hub_store::mailbox::restore::DurablePublication>,
    ) -> Result<hub_store::mailbox::restore::DurablePublication, AuthorityError> {
        if account != self.ownership.account() || service != self.ownership.store() {
            return Err(AuthorityError::Binding);
        }
        let input = hub_store::mailbox::restore::PublicationInput {
            ownership: &self.ownership,
            account,
            store: service,
            job,
            head: CanonicalBytes::from_value(&self.head)?,
            recovery_seed: Some(*self.seed),
            pages: &self.pages,
            retire_previous_day: 0,
            now_ms,
        };
        Ok(if let Some(previous) = predecessor {
            store
                .mailbox()
                .persist_publication_replacement(input, previous)?
        } else {
            store.mailbox().persist_publication(input)?
        })
    }
}
/// Signs, measures and seals a complete recovery candidate without concatenating the plaintext stream.
pub fn prepare_recovery_publication(
    input: RecoveryPublication<'_>,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
) -> Result<PreparedRecoveryPublication, AuthorityError> {
    let source_manifest =
        decode_canonical_body::<DeviceManifest>(input.metadata.manifest.as_slice())?;
    if input.ownership.kind() != RecordKind::RECOVERY
        || !input.ownership.permits(
            input.account,
            input.store,
            device.device_id(),
            device.generation(),
            slot_id(input.slot.public_key(), input.store)?,
            source_manifest.manifest_id.into_bytes(),
        )
    {
        return Err(AuthorityError::Binding);
    }
    let summary = governance_summary(input.governance).map_err(|error| {
        AuthorityError::Stream(hub_core::mailbox::record_stream::RecordStreamError::Framing(error))
    })?;
    let mailbox = input.metadata.mailbox.decode()?;
    if mailbox.account != input.account {
        return Err(AuthorityError::Binding);
    }
    let roster = mailbox
        .rosters
        .as_slice()
        .iter()
        .map(|v| v.decode())
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|v| v.store_id == input.store)
        .ok_or(AuthorityError::Binding)?;
    drop(mailbox);
    verify_roster(&roster, input.service_pin, input.store, input.allocation)?;
    let publisher_slot = slot_id(input.slot.public_key(), input.store)?;
    // A reader refuses a record whose publisher slot is still pending in the record's own
    // roster (`read_recovery_staged_with_root`), so a newly paired device publishes nothing
    // until its slot is confirmed: such a record would make the account unrestorable from
    // its words until another device replaced it (0.0.1 test #80).
    if roster.recovery_encryption_key != input.recipient.into_bytes()
        || !roster.slots.as_slice().iter().any(|v| {
            v.decode().is_ok_and(|slot| {
                slot.slot == publisher_slot
                    && slot.slot_key == input.slot.public_key().into_bytes()
                    && !slot.pending
            })
        })
    {
        tracing::info!(
            "mailbox: no recovery record is published while this device's slot is pending or missing"
        );
        return Err(AuthorityError::Binding);
    }
    let mut operations = Vec::new();
    for page in input.governance {
        for operation in page.decode()?.operations.as_slice() {
            operations.push(operation.decode()?);
        }
    }
    let authority = ValidatedMailboxAuthority::validate(input.account, operations)?
        .with_manifest(source_manifest)?;
    if input.metadata.governance_heads.as_slice()
        != authority
            .governance_heads()
            .iter()
            .map(|id| id.into_bytes())
            .collect::<Vec<_>>()
            .as_slice()
    {
        return Err(AuthorityError::Binding);
    }
    let certificate = input.certificate.decode()?;
    let manifest = authority.manifest().map_err(|_| AuthorityError::Binding)?;
    if authority.known_revoked(certificate.device_id, certificate.device_generation)
        || !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == certificate.device_id
                    && entry.device_generation == certificate.device_generation
                    && entry.signing_public_key.as_bytes() == &certificate.signing_key
                    && entry.encryption_public_key.as_bytes() == &certificate.encryption_key
            })
    {
        return Err(AuthorityError::Binding);
    }
    drop(authority);
    let mut head = RecordHead {
        kind: RecordKind::RECOVERY,
        revision: input.revision,
        record_id: input.record_id,
        page_count: 1,
        total_bytes: 1,
        digest: [0; 32],
        plaintext_hash: [0; 32],
        publisher_slot,
        expected_current: input.expected_current,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let start = device.sign_mailbox_recovery_start(
        input.account,
        input.store,
        &head,
        RecoveryStart {
            metadata: BoundedBytes::new(encode_canonical_body(input.metadata)?)
                .map_err(|_| AuthorityError::Capacity)?,
            governance_pages: summary.pages,
            governance_bytes: summary.bytes,
            governance_digest: summary.digest,
            publisher: input.certificate,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        },
    )?;
    let measured = super::super::authority::publish_stream::measure(128 * 1024 * 1024, |sink| {
        write_recovery_stream(&start, input.governance, sink)
    })?;
    let count = measured.bytes.div_ceil(RECOVERY_CHUNK_BYTES);
    let total = measured
        .bytes
        .checked_add(count.checked_mul(48).ok_or(AuthorityError::Capacity)?)
        .filter(|n| *n <= 128 * 1024 * 1024)
        .ok_or(AuthorityError::Capacity)?;
    head.page_count = u32::try_from(count).map_err(|_| AuthorityError::Capacity)?;
    head.total_bytes = u32::try_from(total).map_err(|_| AuthorityError::Capacity)?;
    head.plaintext_hash = measured.hash;
    let mut seed = Zeroizing::new([0; 32]);
    entropy
        .fill(seed.as_mut())
        .map_err(hub_crypto::CryptoError::from)?;
    let pages = super::super::authority::publish_stream::seal(
        &measured,
        RECOVERY_CHUNK_BYTES,
        128 * 1024 * 1024,
        |index, plaintext| {
            Ok(seal_recovery_page(
                input.recipient,
                &seed,
                &RecordPageContext {
                    store: input.store,
                    record_id: &head.record_id,
                    index,
                    count: head.page_count,
                    plaintext_hash: &head.plaintext_hash,
                },
                plaintext,
            )?)
        },
        |sink| write_recovery_stream(&start, input.governance, sink),
    )?;
    head.digest = record_digest(pages.iter().map(Vec::as_slice))?;
    let head = input
        .slot
        .sign_record_head(input.store, input.allocation, head)?;
    Ok(PreparedRecoveryPublication {
        ownership: input.ownership.clone(),
        head,
        pages,
        seed,
    })
}
