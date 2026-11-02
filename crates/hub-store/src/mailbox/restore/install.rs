//! One durable recovery install applies validated independent owner components and exact evidence.
use super::*;
use crate::mailbox::control::{
    PreparedAuthority, PreparedControlImage, apply_authority_in_write, apply_control_sequence,
};
use hub_core::{
    mailbox::records::{RecoveryContactSummary, RecoveryMetadata, RecoveryStart, RetiredContact},
    wire::Ed25519PublicKey,
};
use hub_viewbase::ValidatedMailboxAuthority;

struct Source {
    job: ClientRestoreJob,
    contacts: Vec<CanonicalBytes<RecoveryContactSummary, 688>>,
    retired: Vec<CanonicalBytes<RetiredContact, 104>>,
}
/// Fully checked recovery effects tied to complete staged records and exact current CAS state.
pub struct PreparedRecoveryInstall {
    account: AccountId,
    generation: u64,
    authority: PreparedAuthority,
    images: Vec<PreparedControlImage>,
    sources: Vec<Source>,
}
impl MailboxRepository<'_> {
    /// Prepares already completely opened recovery streams against the gathered current authority.
    /// The caller must verify plaintext/record framing before supplying each signed start.
    pub fn prepare_recovery_install(
        &self,
        account: AccountId,
        starts: Vec<([u8; 16], RecoveryStart)>,
        gathered: ValidatedMailboxAuthority,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedRecoveryInstall> {
        if starts.is_empty() || starts.len() > 3 || gathered.account() != account {
            return Err(MailboxError::InvalidInput("recovery source set"));
        }
        let generation = self.store.database_generation();
        let authority = self.prepare_control_authority(account, gathered)?;
        let manifest = authority
            .authority()
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        let mut images = Vec::new();
        let mut sources = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (id, start) in starts {
            if !seen.insert(id) {
                return Err(MailboxError::InvalidInput("duplicate recovery source"));
            }
            let progress = self
                .record_progress(account, id)?
                .ok_or(MailboxError::NotFound)?;
            let job = progress.row().clone();
            let head = job.head.decode()?;
            if !progress.complete() || job.peer != account || head.kind != RecordKind::RECOVERY {
                return Err(MailboxError::StateChanged);
            }
            hub_crypto::mailbox::verify_recovery_start(account, job.store, &head, &start)?;
            let publisher = start.publisher.decode()?;
            if authority
                .authority()
                .known_revoked(publisher.device_id, publisher.device_generation)
                || !manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|device| {
                        device.device_id == publisher.device_id
                            && device.device_generation == publisher.device_generation
                            && device.signing_public_key.as_bytes() == &publisher.signing_key
                            && device.encryption_public_key.as_bytes() == &publisher.encryption_key
                    })
            {
                return Err(MailboxError::PendingAuthority);
            }
            let metadata = decode_canonical_body::<RecoveryMetadata>(start.metadata.as_slice())?;
            let image = self.prepare_control_image(account, metadata.mailbox.decode()?, &pins)?;
            if image.database_generation() != generation {
                return Err(MailboxError::StateChanged);
            }
            images.push(image);
            sources.push(Source {
                job,
                contacts: metadata.contacts.into_inner(),
                retired: metadata.retired.into_inner(),
            });
        }
        if authority.database_generation() != generation
            || self.store.database_generation() != generation
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(PreparedRecoveryInstall {
            account,
            generation,
            authority,
            images,
            sources,
        })
    }
    /// Installs owner/current-governance state and recovery evidence together; no partial candidate becomes current.
    pub fn install_recovery(&self, mut prepared: PreparedRecoveryInstall) -> MailboxResult<()> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        for source in &prepared.sources {
            if load_job_write(&tx, prepared.account, source.job.job)?.as_ref() != Some(&source.job)
            {
                return Err(MailboxError::StateChanged);
            }
        }
        apply_authority_in_write(&tx, &prepared.authority)?;
        apply_control_sequence(&tx, &mut prepared.images)?;
        for source in &mut prepared.sources {
            evidence::retain_metadata(&tx, prepared.account, &source.contacts, &source.retired)?;
            source.job.state = RecordDownloadState::INSTALLED;
            storage::put(
                &tx,
                schema::MAILBOX_RESTORE_JOBS,
                &job_key(prepared.account, source.job.job),
                &encode_canonical_body(&source.job)?,
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
