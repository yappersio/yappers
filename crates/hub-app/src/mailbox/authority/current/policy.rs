//! Root-free request admission publishes the exact signed bootstrap on the existing owner session.
use super::*;
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        error::ErrorCode,
        ids::StoreId,
        records::{RecordHead, RecordKind, RecoveryEnabled, RequestPolicy},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxSecret, record_digest, slot_id};
use hub_net::protocols::mailbox::ClientError;

/// Sends at most one frozen policy page within the original account opportunity.
pub(super) async fn turn(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connection: &crate::mailbox::connections::SlotConnection,
    device: &Arc<DeviceKeyBundle>,
    service: StoreId,
    now: u64,
) -> Result<(bool, usize), AuthorityPublishError> {
    let account = opportunity.account();
    let (db, key) = (Arc::clone(store), Arc::clone(device));
    let source = blocking(resources, opportunity, move || {
        prepare(&db, &key, account, service)
    })
    .await?;
    let job = source.job;
    let db = Arc::clone(store);
    let existing = blocking(resources, opportunity, move || {
        Ok(db.mailbox().durable_publication(account, job)?)
    })
    .await?;
    let publication = if let Some(existing) = existing {
        existing
    } else {
        let mut id = [0; 16];
        OsEntropy.fill(&mut id).map_err(FetchError::from)?;
        let previous = match connection
            .current_owned_record(opportunity, id, RecordKind::REQUEST_POLICY)
            .await
        {
            Ok(reply) => Some(reply.head.decode()?),
            Err(FetchError::Client(ClientError::Refused {
                code: ErrorCode::NOT_FOUND,
                ..
            })) => None,
            Err(error) => return Err(error.into()),
        };
        let db = Arc::clone(store);
        blocking(resources, opportunity, move || {
            source.persist(&db, previous, now)
        })
        .await?
    };
    super::turn(store, resources, opportunity, connection, publication).await
}

struct PolicySource {
    ownership: hub_store::mailbox::restore::PublicationAuthority,
    policy: RequestPolicy,
    allocation: hub_core::mailbox::ids::AllocationId,
    slot: hub_crypto::mailbox::MailboxSigningKey,
    job: [u8; 16],
}
fn prepare(
    db: &Store,
    key: &DeviceKeyBundle,
    account: hub_core::ids::AccountId,
    service: StoreId,
) -> Result<PolicySource, AuthorityPublishError> {
    let roster = db
        .mailbox()
        .store_control(account, service)?
        .ok_or(MailboxError::PendingAuthority)?
        .roster
        .decode()?;
    let slot = key.derive_mailbox_slot(service, roster.allocation)?;
    let ownership = db.mailbox().publication_authority(
        account,
        service,
        key,
        slot_id(slot.public_key(), service)?,
        RecordKind::REQUEST_POLICY,
    )?;
    let owner = db
        .mailbox()
        .current_control_image(account)?
        .ok_or(MailboxError::PendingAuthority)?;
    if !owner.row().discovery_ready {
        return Err(MailboxError::PendingAuthority.into());
    }
    let secret = MailboxSecret::from_bytes(owner.row().request_mrs.into());
    let tag = secret.request_entry_tag(service, owner.row().request_epoch)?;
    let policy = RequestPolicy {
        entry_id: secret.request_entry(service, roster.allocation, owner.row().request_epoch)?,
        bootstrap: owner.row().root_bootstrap.clone(),
        enabled: RecoveryEnabled::ENABLED,
        stranger_per_hour: 6,
        invitation_per_hour: 32,
        ext: AllocationBindingExtensions::new(*tag),
    };
    let mut job = [0; 16];
    job.copy_from_slice(
        ownership
            .source_id()?
            .get(..16)
            .ok_or(MailboxError::Integrity("policy job identity"))?,
    );
    Ok(PolicySource {
        ownership,
        policy,
        allocation: roster.allocation,
        slot,
        job,
    })
}
impl PolicySource {
    fn persist(
        self,
        db: &Store,
        previous: Option<RecordHead>,
        now: u64,
    ) -> Result<DurablePublication, AuthorityPublishError> {
        let Self {
            ownership,
            policy,
            allocation,
            slot,
            job,
        } = self;
        let account = ownership.account();
        let service = ownership.store();
        let page = encode_canonical_body(&policy)?;
        let mut record_id = [0; 32];
        OsEntropy.fill(&mut record_id).map_err(FetchError::from)?;
        let revision = previous
            .as_ref()
            .map_or(Some(1), |head| head.revision.checked_add(1))
            .ok_or(MailboxError::Integrity("request policy revision"))?;
        let head = slot.sign_record_head(
            service,
            allocation,
            RecordHead {
                kind: RecordKind::REQUEST_POLICY,
                revision,
                record_id,
                page_count: 1,
                total_bytes: u32::try_from(page.len())
                    .map_err(|_| MailboxError::Integrity("request policy size"))?,
                digest: record_digest([page.as_slice()])?,
                plaintext_hash: *blake3::hash(&page).as_bytes(),
                publisher_slot: slot_id(slot.public_key(), service)?,
                expected_current: previous.map(|head| head.record_id),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )?;
        Ok(db
            .mailbox()
            .persist_publication(hub_store::mailbox::restore::PublicationInput {
                ownership: &ownership,
                account,
                store: service,
                job,
                head: CanonicalBytes::from_value(&head)?,
                recovery_seed: None,
                pages: &[page],
                retire_previous_day: 0,
                now_ms: now,
            })?)
    }
}
