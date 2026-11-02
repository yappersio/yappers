//! Frozen complete authority candidates are prepared before the first RecordPut.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalBytes,
    mailbox::{
        ids::AllocationId,
        record_stream::{GovernancePageBytes, governance_summary, write_authority_stream},
        ticket::DeviceCertificate,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource,
    mailbox::{MailboxSigningKey, seal_authority_page, slot_id},
};

/// Explicit immutable inputs for one per-store authority publication.
pub struct AuthorityPublication<'a> {
    /// Closed current local identity/authority/control source captured before sealing.
    pub ownership: &'a hub_store::mailbox::restore::PublicationAuthority,
    /// Account publishing the snapshot.
    pub account: AccountId,
    /// Exact current projected manifest.
    pub manifest: &'a DeviceManifest,
    /// Compact signed account card without an inline proof.
    pub card: &'a HubCard,
    /// Root-certified active publishing device.
    pub certificate: CanonicalBytes<DeviceCertificate, 262>,
    /// Complete bounded governance pages, retaining exact signed bytes.
    pub governance: &'a [GovernancePageBytes],
    /// Stable target service.
    pub store: StoreId,
    /// Owner's admitted allocation at that service.
    pub allocation: AllocationId,
    /// Fresh immutable record identity, selected before sealing.
    pub record_id: [u8; 32],
    /// Per-store CAS counter, independent of the logical snapshot revision.
    pub revision: u64,
    /// Exact current record identity required for activation.
    pub expected_current: Option<[u8; 32]>,
    /// Store-slot signing authority, distinct from the account device key.
    pub slot: &'a MailboxSigningKey,
    /// Owner's current authority sealing key.
    pub seal_key: &'a [u8; 32],
}
/// Frozen signed head and exact encrypted pages, persisted before network publication.
pub struct PreparedAuthorityPublication {
    ownership: hub_store::mailbox::restore::PublicationAuthority,
    head: RecordHead,
    pages: Vec<Vec<u8>>,
    snapshot_revision: u64,
    seal_key: [u8; 32],
}
impl PreparedAuthorityPublication {
    /// Signed per-store publication commitment.
    pub(crate) fn head(&self) -> &RecordHead {
        &self.head
    }
    /// Exact encrypted pages; retries never reseal them with fresh entropy.
    pub(crate) fn pages(&self) -> &[Vec<u8>] {
        &self.pages
    }
    /// Persists the candidate through the same bounded restartable record staging.
    pub fn persist(
        &self,
        store: &hub_store::Store,
        account: AccountId,
        service: StoreId,
        job: [u8; 16],
        now_ms: u64,
    ) -> Result<hub_store::mailbox::restore::DurablePublication, AuthorityError> {
        self.persist_with_retirement(store, account, service, job, now_ms, 0)
    }
    /// Freezes an explicit superseded-snapshot retention horizon alongside all exact encrypted pages.
    pub fn persist_with_retirement(
        &self,
        store: &hub_store::Store,
        account: AccountId,
        service: StoreId,
        job: [u8; 16],
        now_ms: u64,
        retire_previous_day: u32,
    ) -> Result<hub_store::mailbox::restore::DurablePublication, AuthorityError> {
        if account != self.ownership.account() || service != self.ownership.store() {
            return Err(AuthorityError::Binding);
        }
        let authority = store
            .mailbox()
            .load_control_authority(account, account)?
            .ok_or(AuthorityError::Binding)?;
        Ok(store.mailbox().persist_authority_candidate(
            hub_store::mailbox::restore::PublicationInput {
                ownership: &self.ownership,
                account,
                store: service,
                job,
                head: CanonicalBytes::from_value(&self.head)?,
                recovery_seed: None,
                pages: &self.pages,
                retire_previous_day,
                now_ms,
            },
            &authority,
            self.snapshot_revision,
            false,
            None,
            self.seal_key,
        )?)
    }
}
/// Signs, frames and seals one candidate. Persist its result before sending any page.
pub fn prepare_authority_publication(
    input: AuthorityPublication<'_>,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
) -> Result<PreparedAuthorityPublication, AuthorityError> {
    validate_input(&input, device)?;
    let snapshot = signed_snapshot(
        input.account,
        input.manifest,
        input.card,
        input.certificate.clone(),
        input.governance,
        device,
    )?;
    seal(input, snapshot.start().clone(), entropy)
}

pub(super) fn signed_snapshot(
    account: AccountId,
    manifest: &DeviceManifest,
    card: &HubCard,
    certificate: CanonicalBytes<DeviceCertificate, 262>,
    governance: &[GovernancePageBytes],
    device: &DeviceKeyBundle,
) -> Result<super::frozen::FrozenAuthoritySnapshot, AuthorityError> {
    let summary = governance_summary(governance)
        .map_err(|error| AuthorityError::Stream(RecordStreamError::Framing(error)))?;
    let start = AccountAuthorityStart {
        account,
        manifest: BoundedBytes::new(encode_canonical_body(manifest)?)
            .map_err(|_| AuthorityError::Capacity)?,
        card: BoundedBytes::new(encode_canonical_body(card)?)
            .map_err(|_| AuthorityError::Capacity)?,
        publisher: certificate,
        revision: u64::from(manifest.id_body.generation),
        governance_pages: summary.pages,
        governance_bytes: summary.bytes,
        governance_digest: summary.digest,
        signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let start = device.sign_mailbox_account_authority_start(start)?;
    let mut operations = Vec::new();
    for page in governance {
        for operation in page.decode()?.operations.as_slice() {
            operations.push(operation.decode()?);
        }
    }
    let (start, authority) = validate_snapshot(account, start, operations)?;
    Ok(super::frozen::FrozenAuthoritySnapshot::new(
        start,
        governance.to_vec(),
        authority,
    ))
}

fn validate_input(
    input: &AuthorityPublication<'_>,
    device: &DeviceKeyBundle,
) -> Result<(), AuthorityError> {
    validate_owner(input, device)?;
    let certificate = input.certificate.decode()?;
    if certificate.device_id != device.device_id()
        || certificate.device_generation != device.generation()
        || certificate.signing_key != device.signing_key().public_key().into_bytes()
        || certificate.encryption_key != device.encryption_key().public_key().into_bytes()
    {
        return Err(AuthorityError::Binding);
    }
    Ok(())
}
fn validate_owner(
    input: &AuthorityPublication<'_>,
    device: &DeviceKeyBundle,
) -> Result<(), AuthorityError> {
    if input.ownership.kind() != RecordKind::ACCOUNT_AUTHORITY
        || !input.ownership.permits(
            input.account,
            input.store,
            device.device_id(),
            device.generation(),
            slot_id(input.slot.public_key(), input.store)?,
            input.manifest.manifest_id.into_bytes(),
        )
    {
        return Err(AuthorityError::Binding);
    }
    Ok(())
}

/// Reuses the exact signed prefix and page boundaries recovered from a frozen local candidate.
/// This is local publication evidence, never a latest-membership witness for a peer.
pub(crate) fn prepare_retained_authority_publication(
    input: AuthorityPublication<'_>,
    snapshot: &super::frozen::FrozenAuthoritySnapshot,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
) -> Result<PreparedAuthorityPublication, AuthorityError> {
    // The current slot actor may relay an exact already verified prefix signed
    // by another current account device. It does not sign or modify that prefix.
    validate_owner(&input, device)?;
    let start = snapshot.start();
    if input.account != start.account
        || input.certificate != start.publisher
        || encode_canonical_body(input.manifest)?.as_slice() != start.manifest.as_slice()
        || encode_canonical_body(input.card)?.as_slice() != start.card.as_slice()
        || input.governance != snapshot.governance()
    {
        return Err(AuthorityError::Binding);
    }
    seal(input, start.clone(), entropy)
}

fn seal(
    input: AuthorityPublication<'_>,
    start: AccountAuthorityStart,
    entropy: &mut impl EntropySource,
) -> Result<PreparedAuthorityPublication, AuthorityError> {
    let measured = super::publish_stream::measure(65 * 1024 * 1024, |sink| {
        write_authority_stream(&start, input.governance, sink)
    })?;
    let plaintext_hash = measured.hash;
    let count = measured.bytes.div_ceil(262000 - 40);
    let page_count = u32::try_from(count).map_err(|_| AuthorityError::Capacity)?;
    if measured
        .bytes
        .checked_add(count.checked_mul(40).ok_or(AuthorityError::Capacity)?)
        .is_none_or(|n| n > 65 * 1024 * 1024)
    {
        return Err(AuthorityError::Capacity);
    }
    let pages = super::publish_stream::seal(
        &measured,
        262000 - 40,
        65 * 1024 * 1024,
        |index, chunk| {
            Ok(seal_authority_page(
                input.seal_key,
                &RecordPageContext {
                    store: input.store,
                    record_id: &input.record_id,
                    index,
                    count: page_count,
                    plaintext_hash: &plaintext_hash,
                },
                chunk,
                entropy,
            )?)
        },
        |sink| write_authority_stream(&start, input.governance, sink),
    )?;
    let total = pages.iter().try_fold(0_usize, |n, page| {
        n.checked_add(page.len())
            .filter(|n| *n <= 65 * 1024 * 1024)
            .ok_or(AuthorityError::Capacity)
    })?;
    let head = input.slot.sign_record_head(
        input.store,
        input.allocation,
        RecordHead {
            kind: RecordKind::ACCOUNT_AUTHORITY,
            revision: input.revision,
            record_id: input.record_id,
            page_count,
            total_bytes: u32::try_from(total).map_err(|_| AuthorityError::Capacity)?,
            digest: record_digest(pages.iter().map(Vec::as_slice))?,
            plaintext_hash,
            publisher_slot: slot_id(input.slot.public_key(), input.store)?,
            expected_current: input.expected_current,
            signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        },
    )?;
    Ok(PreparedAuthorityPublication {
        ownership: input.ownership.clone(),
        head,
        pages,
        snapshot_revision: start.revision,
        seal_key: *input.seal_key,
    })
}
